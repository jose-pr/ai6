//! Secret prompts at the gateway: the certificate of the device a person answers prompts on.
//!
//! A frontend trusts a root once; the gateway's key, which the root certified for
//! `secret-frontends`, certifies the P-256 key of each device a person signs in on. A device first
//! proves it holds its key: it asks for a nonce, signs it with the person's ID, and sends the
//! signature. The gateway answers only a person who holds `secret.provide` or `secret.reveal` on
//! some Operation, with a short-lived certificate that a Station or a frontend checks against the
//! root it pins, never against anything the gateway says.
//!
//! The gateway certifies the keys, so a compromised gateway can certify its own key for a person:
//! the limit `docs/agents.md` states.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

use ai6::directorates::q::sealing::prompts::{
    self, Answer, EndError, Holder, StoreError, TakeError,
};
use ai6::directorates::q::sealing::{
    DeviceChain, DeviceIdentity, Marks, PromptPublicKey, Purpose, Trust, device_key_subject,
    device_proof_message, prompt_answer_message, verify_device,
};
use ai6::directorates::registry::backend::RegistryBackend;
use ai6::directorates::registry::sealed::{SealedCopy, SealedExpect};
use ai6::wire::secret_prompts::{
    AnswerRequest, Capability, ClaimEnd, ClaimRequest, ClaimView, DeviceNonce, DeviceRequest,
    EndedView, PromptKind, PromptView, PromptsView, StationCertificateDocument, WantedRun,
    WantedView,
};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine as _;
use ring::rand::{SecureRandom as _, SystemRandom};

use crate::{
    ApiError, Gateway, bearer, known_operations, resolve_sign_in_token, resource_action_allowed,
    unix_timestamp,
};

/// The authorization resource the audit rows name.
const RESOURCE: &str = "config:secret-prompts";
/// The actions that let a person answer an Agent's prompts: to be asked for a secret, and to be
/// shown one.
const ACTIONS: [&str; 2] = ["secret.provide", "secret.reveal"];

/// The serials of the device certificates this gateway signed.
#[derive(Default)]
pub(crate) struct DeviceNonces {
    serial: AtomicU64,
}

impl DeviceNonces {
    /// A serial above every one this gateway handed out and, when the clock allows, the time in
    /// milliseconds, so a restart does not go back.
    fn next_serial(&self, now_millis: u64) -> u64 {
        let mut last = self.serial.load(Ordering::Relaxed);
        loop {
            let next = now_millis.max(last + 1);
            match self
                .serial
                .compare_exchange(last, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return next,
                Err(seen) => last = seen,
            }
        }
    }
}

/// The Registry's name for a nonce: the sealed records of every gateway sharing it hold them.
const NONCE_PREFIX: &str = "secret-device-nonce/";

fn nonce_name(person: &str, nonce: &str) -> String {
    format!("{NONCE_PREFIX}{person}/{nonce}")
}

/// Why a nonce was not issued.
pub(crate) enum NonceRefused {
    /// The person already has as many outstanding as `nonces_per_person` allows.
    Full,
    /// The Registry failed.
    Registry,
}

/// A new nonce for `person`, kept in the Registry with when it ends (`now` plus `wait` seconds,
/// Unix time), so that any gateway sharing it takes the nonce a device signed. Those that ran out
/// are removed here, and a person has at most `nonces_per_person` outstanding.
pub(crate) fn issue_nonce(
    registry: &dyn RegistryBackend,
    person: &str,
    wait: f64,
    nonces_per_person: ai6::Limit,
    now: f64,
) -> Result<String, NonceRefused> {
    let registry_failed = |_: io::Error| NonceRefused::Registry;
    let mut outstanding = 0usize;
    // Only the names under this prefix are listed, and none is read to list it.
    for name in registry
        .sealed_names_with_prefix(NONCE_PREFIX)
        .map_err(registry_failed)?
    {
        // A person's ID may hold a `/`: the holder is all that comes before the nonce, which is
        // the last 32 lowercase hexadecimal digits, so `alice/x` is never counted as `alice`.
        let Some((holder, nonce)) = name[NONCE_PREFIX.len()..].rsplit_once('/') else {
            continue;
        };
        if !is_nonce(nonce) {
            continue;
        }
        match registry.sealed_value(&name) {
            Ok(Some(record)) if !ended(&record, now) => {
                if holder == person {
                    outstanding += 1;
                }
            }
            Ok(Some(_)) => {
                registry.remove_sealed(&name).map_err(registry_failed)?;
            }
            Ok(None) => {}
            // A record that cannot be read blocks nobody: it is removed.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                registry.remove_sealed(&name).map_err(registry_failed)?;
            }
            Err(_) => return Err(NonceRefused::Registry),
        }
    }
    if !nonces_per_person.allows(outstanding + 1) {
        return Err(NonceRefused::Full);
    }
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| NonceRefused::Registry)?;
    let nonce: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let copies = std::collections::BTreeMap::from([(
        "ends".to_owned(),
        SealedCopy {
            key: format!("{:?}", now + wait),
            sealed: String::new(),
        },
    )]);
    registry
        .store_sealed(
            &nonce_name(person, &nonce),
            &copies,
            person,
            SealedExpect::Absent,
            now,
        )
        .map_err(|_| NonceRefused::Registry)?;
    Ok(nonce)
}

/// Whether `text` is a nonce this module issues: 32 lowercase hexadecimal digits.
fn is_nonce(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether a nonce record ends at or before `now`; one that says nothing of its end has ended.
fn ended(record: &ai6::directorates::registry::sealed::SealedRecord, now: f64) -> bool {
    record
        .copies
        .get("ends")
        .and_then(|copy| copy.key.parse::<f64>().ok())
        .is_none_or(|ends| now >= ends)
}

/// Uses up `person`'s `nonce`: true for exactly one caller, among every gateway sharing the
/// Registry, and only while it has not ended. The delete that answers true is the compare and
/// swap: of two takers racing for a record, one deletes it and the other finds it gone. A nonce
/// that ended is removed and refused.
pub(crate) fn take_nonce(
    registry: &dyn RegistryBackend,
    person: &str,
    nonce: &str,
    now: f64,
) -> io::Result<bool> {
    // Only a nonce this gateway's own kind made is a name to look up.
    if !is_nonce(nonce) {
        return Ok(false);
    }
    let name = nonce_name(person, nonce);
    let record = match registry.sealed_value(&name) {
        Ok(Some(record)) => record,
        Ok(None) => return Ok(false),
        // A record that cannot be read is no nonce: it is removed, and refused.
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            registry.remove_sealed(&name)?;
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    let removed = registry.remove_sealed(&name)?;
    Ok(removed && !ended(&record, now))
}

/// The signed-in person, when they hold `secret.provide` or `secret.reveal` on some Operation.
async fn require(gateway: &Gateway, headers: &HeaderMap) -> Result<ai6::Person, ApiError> {
    // Only the person's own sign-in: no API key stands in for it, a personal one or a service
    // account's, narrowed or not.
    let person = resolve_sign_in_token(gateway, bearer(headers)?).await?;
    if holds_any(gateway, &person).await? {
        Ok(person)
    } else {
        Err(ApiError::forbidden())
    }
}

fn unready(why: &str) -> ApiError {
    ApiError::refused(StatusCode::CONFLICT, why.to_owned())
}

/// `GET /v1/user/secret-prompts/device`: a nonce a device signs to prove it holds its key. Several may
/// be outstanding for a person (up to `nonces_per_person`, 429 past it), each kept in the Registry
/// so that any gateway sharing it takes it, and each used once.
pub(crate) async fn device_nonce(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Json<DeviceNonce>, ApiError> {
    let person = require(&gateway, &headers).await?;
    let limits = gateway.config.unex().secret_prompts.clone();
    let wait = limits.nonce_wait.0.as_secs_f64();
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let (now, id) = (unix_timestamp()?, person.id.clone());
    let nonce = tokio::task::spawn_blocking(move || {
        issue_nonce(registry.as_ref(), &id, wait, limits.nonces_per_person, now)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|refused| match refused {
        NonceRefused::Full => ApiError::refused(
            StatusCode::TOO_MANY_REQUESTS,
            "too many nonces wait for you: use one or let one run out".to_owned(),
        ),
        NonceRefused::Registry => ApiError::unavailable(),
    })?;
    Ok(Json(DeviceNonce {
        nonce,
        expires_in: wait,
    }))
}

/// `POST /v1/user/secret-prompts/device`: the certificate of a device. The body names the device's
/// key and its signature of the nonce `GET` gave and the person. 403 for a person with neither
/// action, a missing, used or expired nonce and a signature that does not hold; 409 when this
/// gateway's key is not certified for devices.
pub(crate) async fn certify_device(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Json(request): Json<DeviceRequest>,
) -> Result<Json<DeviceChain>, ApiError> {
    let person = require(&gateway, &headers).await?;
    // Every try uses its nonce up, whatever it answers, here or on another gateway.
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let nonce = request.nonce.clone();
    let (now_unix, id, wanted) = (unix_timestamp()?, person.id.clone(), nonce.clone());
    let taken =
        tokio::task::spawn_blocking(move || take_nonce(registry.as_ref(), &id, &wanted, now_unix))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|_| ApiError::unavailable())?;
    if !taken {
        return Err(ApiError::refused(
            StatusCode::FORBIDDEN,
            "no such nonce waits for you (a nonce is used once and runs out): GET \
             /v1/user/secret-prompts/device for one, and sign it before it ends"
                .to_owned(),
        ));
    }
    let device = PromptPublicKey::from_base64url(&request.device).ok_or_else(|| {
        ApiError::invalid(
            "device is no P-256 key (an unpadded base64url SubjectPublicKeyInfo)".to_owned(),
        )
    })?;
    let proof = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&request.proof)
        .map_err(|_| ApiError::invalid("proof is no unpadded base64url signature".to_owned()))?;
    let (signer, _) = gateway.secret_requester.as_ref().ok_or_else(|| {
        unready(
            "this gateway has no certified key for devices: set AI6_EXPORTS_SECRET_REQUESTER to \
             a key certified with `ai6 secret-trust certify --purpose secret-frontends`",
        )
    })?;
    let held = signer.certificate();
    if !held.purposes.contains(&Purpose::SecretFrontends) {
        return Err(unready(
            "this gateway's key is not certified for devices: run `ai6 secret-trust certify \
             --purpose secret-frontends` for it",
        ));
    }
    // The proof binds the gateway that will certify the device, so it is checked against this one.
    if !device.verify(
        &device_proof_message(&nonce, &person.id, &held.key, &device),
        &proof,
    ) {
        return Err(ApiError::refused(
            StatusCode::FORBIDDEN,
            "the proof does not hold: sign the nonce, your ID, this gateway's key and the device's key with the device's key"
                .to_owned(),
        ));
    }
    let now = unix_timestamp()?;
    if now < held.not_before || now >= held.not_after {
        return Err(unready(
            "this gateway's certificate is not current: certify its key again",
        ));
    }
    // A device key a root revoked is certified for nobody, whatever certificate it had.
    let (trust, registry) = (gateway.secret_trust.clone(), gateway.registry.clone());
    let subject = device_key_subject(&device.identity());
    let revoked = tokio::task::spawn_blocking(move || -> Result<bool, ()> {
        if let Some(registry) = registry {
            trust
                .refresh_revocations(registry.as_ref(), now)
                .map_err(|_| ())?;
        }
        Ok(trust.is_revoked(&subject, 0))
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|()| ApiError::unavailable())?;
    if revoked {
        return Err(ApiError::refused(
            StatusCode::FORBIDDEN,
            "this device key is revoked".to_owned(),
        ));
    }
    let lifetime = gateway
        .config
        .unex()
        .secret_prompts
        .device_certificate_lifetime
        .0
        .as_secs_f64();
    // Never past the certificate it is signed under.
    let not_after = (now + lifetime).min(held.not_after);
    let serial = gateway.device_nonces.next_serial((now * 1000.0) as u64);
    let chain = signer
        .certify_device(&person.id, &device, serial, (now, not_after))
        .map_err(|why| unready(&why))?;
    let target = format!("{} until {}", device.identity(), not_after as u64);
    crate::roster::audit(&gateway, &person, RESOURCE, "secret.device", &target).await?;
    Ok(Json(chain))
}

// The relay: who holds a Run's prompts, the prompts a Station posted to them and their answers.
//
// Every fact lives in the Registry (`ai6::directorates::q::sealing::prompts`), so any gateway
// sharing it serves any request, and a restart loses nothing. The gateway carries the messages as
// the text they were sent as; it reads none, and it verifies what a pipe could forge: the device
// certificate of the claimant and the device's signature on each answer.

/// An audit row about a Run's prompts, with the Operation it belongs to; the target starts with the
/// Run's ID.
fn audit_row(
    gateway: &Gateway,
    actor: String,
    operation: &str,
    action: &str,
    target: &str,
) -> Result<ai6::AuditRecord, ApiError> {
    Ok(ai6::AuditRecord {
        id: uuid::Uuid::new_v4().to_string(),
        actor,
        action: action.to_owned(),
        operation: operation.to_owned(),
        resource: None,
        target: crate::roster::bounded(target, gateway.config.unex().text.roster_target_bytes),
        at: unix_timestamp()?,
    })
}

async fn audit_run(
    gateway: &Gateway,
    person: &ai6::Person,
    operation: &str,
    action: &str,
    target: &str,
) -> Result<(), ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let record = audit_row(gateway, crate::actor_of(person), operation, action, target)?;
    tokio::task::spawn_blocking(move || registry.record_audit(&record))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())
}

/// The signed-in person (a sign-in only: no key of any kind stands in for it).
async fn caller(gateway: &Gateway, headers: &HeaderMap) -> Result<ai6::Person, ApiError> {
    resolve_sign_in_token(gateway, bearer(headers)?).await
}

/// A Run that is live, as far as prompts go.
#[derive(Clone)]
struct RunInfo {
    operation: String,
    /// The Station that holds the Run: the only one whose prompts are shown or answered.
    station: String,
}

/// What the Registry says of a Run.
enum Found {
    Live(RunInfo),
    Missing,
    /// It ended, and everything the Registry kept of its prompts was removed.
    Ended,
    NoOperation,
}

async fn find_run(gateway: &Gateway, run: &str) -> Result<Found, ApiError> {
    if !prompts::valid_run(run) {
        return Ok(Found::Missing);
    }
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let wanted = run.to_owned();
    tokio::task::spawn_blocking(move || -> io::Result<Found> {
        let Some(record) = registry.run(&wanted)? else {
            return Ok(Found::Missing);
        };
        if record.status.is_closed() {
            prompts::clear_run(registry.as_ref(), &wanted)?;
            return Ok(Found::Ended);
        }
        let operation = match record.operation.clone() {
            Some(operation) => Some(operation),
            None => registry
                .filed_brief(&record.mission_id)?
                .and_then(|filed| filed.brief.operation.clone()),
        };
        Ok(match operation.filter(|operation| !operation.is_empty()) {
            Some(operation) => Found::Live(RunInfo {
                operation,
                station: record.station,
            }),
            None => Found::NoOperation,
        })
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::unavailable())
}

/// Whether `person` holds either action on some Operation.
async fn holds_any(gateway: &Gateway, person: &ai6::Person) -> Result<bool, ApiError> {
    for operation in known_operations(gateway).await {
        for action in ACTIONS {
            if resource_action_allowed(
                gateway,
                person.clone(),
                format!("operation:{operation}"),
                action,
            )
            .await?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The Run `run` as `person` may see it, and what they may answer there. A person who holds
/// neither action anywhere gets the same `403` whether the Run exists or not; one who holds an
/// action somewhere is told when it does not (`404`), has ended (`409`) or names no Operation.
async fn run_for(
    gateway: &Gateway,
    person: &ai6::Person,
    run: &str,
) -> Result<(RunInfo, Capability), ApiError> {
    match find_run(gateway, run).await? {
        Found::Live(info) => {
            let capability = capability_of(gateway, person, &info.operation).await?;
            Ok((info, capability))
        }
        other => {
            if !holds_any(gateway, person).await? {
                return Err(ApiError::forbidden());
            }
            Err(match other {
                Found::Ended => {
                    ApiError::refused(StatusCode::CONFLICT, "the Run has ended".to_owned())
                }
                Found::NoOperation => {
                    unready("the Run names no Operation, so no one's actions on it can be checked")
                }
                _ => ApiError::not_found(),
            })
        }
    }
}

/// What `person` may answer for a Run of `operation`, checked against the access policy now.
async fn capability_of(
    gateway: &Gateway,
    person: &ai6::Person,
    operation: &str,
) -> Result<Capability, ApiError> {
    let held = |action: &'static str| {
        resource_action_allowed(
            gateway,
            person.clone(),
            format!("operation:{operation}"),
            action,
        )
    };
    Ok(Capability {
        request: held("secret.provide").await?,
        show: held("secret.reveal").await?,
    })
}

/// Why a device chain was not taken.
#[derive(Debug)]
pub(crate) enum ChainError {
    /// The chain does not hold: it ran out, was revoked, or its signatures do not verify.
    Refused(String),
    /// This gateway could not check it: no root is pinned, or the revocations could not be read.
    /// Nothing is said of the chain, and nothing held on the strength of it is ended.
    Unavailable(String),
}

/// The device `chain` names, when it holds at `now` against the roots this gateway pins and the
/// revocations the Registry holds. The gateway keeps no floor of serials: a gateway that restarts,
/// or another one, would not share it, and a renewed certificate of a device is no reason to end
/// a claim made with an earlier one.
pub(crate) fn check_chain(
    trust: &Trust,
    registry: &dyn RegistryBackend,
    chain: &DeviceChain,
    now: f64,
) -> Result<DeviceIdentity, ChainError> {
    if !trust.can_verify() {
        return Err(ChainError::Unavailable(
            "no root is pinned: set AI6_EXPORTS_SECRET_TRUST".to_owned(),
        ));
    }
    trust
        .refresh_revocations(registry, now)
        .map_err(|error| ChainError::Unavailable(error.to_string()))?;
    verify_device(trust, &Marks::in_memory(), chain, now).map_err(ChainError::Refused)
}

/// The holder of a Run's claim, when its device certificate holds at `now`. A claim whose
/// certificate ran out, was revoked or names another person is ended here, as a Station ends it,
/// and audited `secret.lapse`. A chain this gateway cannot check ends nothing: it is an error.
fn live_holder(
    gateway: &Gateway,
    registry: &dyn RegistryBackend,
    (run, operation): (&str, &str),
    now: f64,
) -> io::Result<Option<(u64, Holder, DeviceIdentity)>> {
    let Some(held) = prompts::read_claim(registry, run)? else {
        return Ok(None);
    };
    let generation = held.value.generation;
    let Some(holder) = held.value.holder else {
        return Ok(None);
    };
    match check_chain(&gateway.secret_trust, registry, &holder.chain, now) {
        Ok(device) if device.person == holder.person => Ok(Some((generation, holder, device))),
        Err(ChainError::Unavailable(why)) => Err(io::Error::other(why)),
        _ => {
            if let Some(ended) = prompts::lapse_claim(registry, run, generation, now)? {
                let target = format!("{run} {} expired", ended.person);
                let record = audit_row(
                    gateway,
                    "gateway".to_owned(),
                    operation,
                    "secret.lapse",
                    &target,
                )
                .map_err(|_| io::Error::other("the audit row could not be made"))?;
                registry.record_audit(&record)?;
            }
            Ok(None)
        }
    }
}

fn claim_view(
    generation: u64,
    holder: &Holder,
    device: &DeviceIdentity,
    person: &str,
) -> ClaimView {
    ClaimView {
        generation,
        person: holder.person.clone(),
        device: device.id.clone(),
        since: holder.since,
        seen: holder.seen,
        not_after: device.not_after,
        capability: holder.capability,
        yours: holder.person == person,
    }
}

/// What `person` sees of `run`'s prompts, with `capability` on its Operation now. A claimant's read
/// is a sign they are there (`seen`, written at most every `seen_every` seconds), updates what they
/// may answer, and shows them the prompts they may answer now: a delivery is shown to a person who
/// holds `secret.reveal` at this read. Only prompts of the Station the Run runs on count or show.
fn view_of(
    gateway: &Gateway,
    registry: &dyn RegistryBackend,
    (run, info): (&str, &RunInfo),
    person: &str,
    capability: Capability,
    now: f64,
) -> io::Result<PromptsView> {
    let seen_every = gateway
        .config
        .unex()
        .secret_prompts
        .seen_every
        .0
        .as_secs_f64();
    let mut claim = None;
    let mut generation = 0;
    let mut prompts_of_claim = false;
    match live_holder(gateway, registry, (run, &info.operation), now)? {
        Some((standing, holder, device)) => {
            generation = standing;
            let yours = holder.person == person;
            let mut shown = holder.clone();
            if yours {
                prompts::refresh_holder(registry, run, &holder, capability, (now, seen_every))?;
                shown.capability = capability;
                shown.seen = now;
                prompts_of_claim = true;
            }
            claim = Some(claim_view(standing, &shown, &device, person));
        }
        None => {
            generation = prompts::read_claim(registry, run)?
                .map_or(generation, |held| held.value.generation);
        }
    }
    // A claim that ended is told to the person who held it, until they claim again.
    let ended = prompts::read_claim(registry, run)?
        .and_then(|held| held.value.ended)
        .filter(|ended| ended.person == person && !claim.as_ref().is_some_and(|c| c.yours))
        .map(|ended| EndedView {
            reason: ended.reason,
            by: ended.by,
            at: ended.at,
        });
    let wanted = if claim.is_none() {
        prompts::read_wanted(registry, run, now)?.map(|wanted| WantedView {
            at: wanted.at,
            message: wanted.message,
        })
    } else {
        None
    };
    let waiting: Vec<_> = prompts::list_prompts(registry, run, now)?
        .into_iter()
        .filter(|(_, prompt)| prompt.is_from(&info.station))
        .collect();
    let pending = waiting.len();
    let prompts = if prompts_of_claim {
        waiting
            .into_iter()
            .filter(|(_, prompt)| prompt.generation == generation && capability.allows(prompt.kind))
            .map(|(request_id, prompt)| PromptView {
                request_id,
                kind: prompt.kind,
                station: prompt.station,
                certificate: StationCertificateDocument::of(&prompt.certificate),
                generation: prompt.generation,
                message: prompt.message,
                posted: prompt.posted,
                until: prompt.until,
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(PromptsView {
        run_id: run.to_owned(),
        operation: info.operation.clone(),
        generation,
        claim,
        wanted,
        ended,
        pending,
        prompts,
    })
}

async fn view_for(
    gateway: &Gateway,
    person: &ai6::Person,
    run: &str,
    info: &RunInfo,
    capability: Capability,
) -> Result<PromptsView, ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let (gateway, id) = (gateway.clone(), person.id.clone());
    let (run, info) = (run.to_owned(), info.clone());
    let now = unix_timestamp()?;
    tokio::task::spawn_blocking(move || {
        view_of(
            &gateway,
            registry.as_ref(),
            (&run, &info),
            &id,
            capability,
            now,
        )
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::unavailable())
}

/// What a person holding neither action gets, and what ends the claim of one who held them: a
/// claimant who lost the actions they claimed with is removed at once, and that is audited.
async fn nothing_to_answer(
    gateway: &Gateway,
    person: &ai6::Person,
    run: &str,
    operation: &str,
) -> Result<ApiError, ApiError> {
    if let Some(registry) = gateway.registry.clone() {
        let (id, wanted, now) = (person.id.clone(), run.to_owned(), unix_timestamp()?);
        let ended = tokio::task::spawn_blocking(move || {
            prompts::end_claim(
                registry.as_ref(),
                &wanted,
                &|holder| holder.person == id,
                (ClaimEnd::RightsLost, None),
                now,
            )
        })
        .await
        .map_err(|_| ApiError::internal())?;
        if ended.is_ok() {
            let target = format!("{run} {} rights_lost", person.id);
            audit_run(gateway, person, operation, "secret.rights_lost", &target).await?;
        }
    }
    Ok(ApiError::forbidden())
}

/// `GET /v1/user/secret-prompts`: the Runs an Agent waits on a person for, with no one holding
/// them, that the signed-in person holds `secret.provide` or `secret.reveal` on.
pub(crate) async fn wanted(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Json<Vec<WantedRun>>, ApiError> {
    // A person with neither action on any Operation has nothing to list.
    let person = require(&gateway, &headers).await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let now = unix_timestamp()?;
    let listed = tokio::task::spawn_blocking(move || prompts::wanted_runs(registry.as_ref(), now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::unavailable())?;
    let mut runs = Vec::new();
    for (run, wanted) in listed {
        let Found::Live(info) = find_run(&gateway, &run).await? else {
            continue;
        };
        if capability_of(&gateway, &person, &info.operation)
            .await?
            .is_empty()
        {
            continue;
        }
        runs.push(WantedRun {
            run_id: run,
            operation: info.operation,
            at: wanted.at,
        });
    }
    Ok(Json(runs))
}

/// `GET /v1/user/runs/{run_id}/secret-prompts`: who holds the Run's prompts, what was asked while
/// no one did and, for the claimant only, the prompts waiting. The claimant's read says they are
/// there. A person whose claim ended is told how. Needs `secret.provide` or `secret.reveal` on the
/// Run's Operation.
pub(crate) async fn view(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(run): Path<String>,
) -> Result<Json<PromptsView>, ApiError> {
    let person = caller(&gateway, &headers).await?;
    let (info, capability) = run_for(&gateway, &person, &run).await?;
    if capability.is_empty() {
        return Err(nothing_to_answer(&gateway, &person, &run, &info.operation).await?);
    }
    Ok(Json(
        view_for(&gateway, &person, &run, &info, capability).await?,
    ))
}

/// `POST /v1/user/runs/{run_id}/secret-prompts/claim`: the signed-in person claims the Run's
/// prompts with a device chain from `POST /v1/user/secret-prompts/device`, checked again here
/// against the root this gateway pins and the revocations (a gateway that cannot check says `503`
/// and changes nothing). The chain must name the person, who must hold `secret.provide` or
/// `secret.reveal` on the Run's Operation. Over another's live claim it needs `secret.provide`,
/// ends that claim and is audited `secret.takeover`.
pub(crate) async fn claim(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(run): Path<String>,
    Json(request): Json<ClaimRequest>,
) -> Result<Json<PromptsView>, ApiError> {
    let person = caller(&gateway, &headers).await?;
    let (info, capability) = run_for(&gateway, &person, &run).await?;
    let operation = info.operation.clone();
    if capability.is_empty() {
        return Err(ApiError::forbidden());
    }
    let chain = request.chain.chain().ok_or_else(|| {
        ApiError::invalid("chain is no device chain: use what the device route answered".to_owned())
    })?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let now = unix_timestamp()?;
    let (trust, held_by) = (gateway.secret_trust.clone(), person.id.clone());
    let device = {
        let (registry, chain) = (registry.clone(), chain.clone());
        let trust = trust.clone();
        tokio::task::spawn_blocking(move || check_chain(&trust, registry.as_ref(), &chain, now))
            .await
            .map_err(|_| ApiError::internal())?
    }
    .map_err(|error| match error {
        ChainError::Refused(why) => ApiError::refused(
            StatusCode::FORBIDDEN,
            format!("the device certificate is refused: {why}"),
        ),
        ChainError::Unavailable(_) => ApiError::unavailable(),
    })?;
    if device.person != person.id {
        return Err(ApiError::refused(
            StatusCode::FORBIDDEN,
            "the device certificate names another person than the one signed in".to_owned(),
        ));
    }
    let holder = Holder {
        person: held_by,
        chain,
        capability,
        since: now,
        seen: now,
    };
    let taken = {
        let (registry, run, holder) = (registry.clone(), run.clone(), holder.clone());
        tokio::task::spawn_blocking(move || {
            // A holder this gateway cannot check is not "not live": the claim is left alone.
            let live = |had: &Holder| match check_chain(&trust, registry.as_ref(), &had.chain, now)
            {
                Ok(device) => Ok(device.person == had.person),
                Err(ChainError::Refused(_)) => Ok(false),
                Err(ChainError::Unavailable(why)) => Err(io::Error::other(why)),
            };
            prompts::take_claim(
                registry.as_ref(),
                &run,
                &holder,
                capability.request,
                &live,
                now,
            )
        })
        .await
        .map_err(|_| ApiError::internal())?
    }
    .map_err(|error| match error {
        TakeError::Held { person } => ApiError::refused(
            StatusCode::FORBIDDEN,
            format!("{person} holds this Run's prompts: taking them over needs secret.provide"),
        ),
        TakeError::Busy => unready("the claim kept changing: try again"),
        _ => ApiError::unavailable(),
    })?;
    match &taken.took_over_from {
        Some(had) => {
            let target = format!(
                "{run} from {} on {}",
                had.person, had.chain.certificate.device
            );
            audit_run(&gateway, &person, &operation, "secret.takeover", &target).await?;
        }
        None => {
            let target = format!("{run} {}", device.id);
            audit_run(&gateway, &person, &operation, "secret.claim", &target).await?;
        }
    }
    Ok(Json(
        view_for(&gateway, &person, &run, &info, capability).await?,
    ))
}

/// `POST /v1/user/runs/{run_id}/secret-prompts/release`: ends the claim, which the claimant or a
/// person with `access.manage` on the Run's Operation may do. The prompts of the claim go with it.
pub(crate) async fn release(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(run): Path<String>,
) -> Result<Json<PromptsView>, ApiError> {
    let person = caller(&gateway, &headers).await?;
    let (info, held) = run_for(&gateway, &person, &run).await?;
    let operation = info.operation.clone();
    let manages = resource_action_allowed(
        &gateway,
        person.clone(),
        format!("operation:{operation}"),
        "access.manage",
    )
    .await?;
    // Someone with no say over this Run's prompts is told no, whether or not anyone holds them.
    if !manages && held.is_empty() {
        return Err(ApiError::forbidden());
    }
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let (id, wanted, now) = (person.id.clone(), run.clone(), unix_timestamp()?);
    let gone = {
        let registry = registry.clone();
        tokio::task::spawn_blocking(move || {
            prompts::end_claim(
                registry.as_ref(),
                &wanted,
                &|holder| manages || holder.person == id,
                (ClaimEnd::Released, Some(&id)),
                now,
            )
        })
        .await
        .map_err(|_| ApiError::internal())?
    }
    .map_err(|error| match error {
        EndError::NotHeld => ApiError::refused(
            StatusCode::CONFLICT,
            "no one holds this Run's prompts".to_owned(),
        ),
        EndError::Refused => ApiError::forbidden(),
        EndError::Busy => unready("the claim kept changing: try again"),
        _ => ApiError::unavailable(),
    })?;
    let target = format!("{run} {}", gone.person);
    audit_run(&gateway, &person, &operation, "secret.release", &target).await?;
    let capability = capability_of(&gateway, &person, &operation).await?;
    Ok(Json(
        view_for(&gateway, &person, &run, &info, capability).await?,
    ))
}

/// Why an answer was not taken.
enum Refused {
    Forbidden(String),
    Gone(String),
    Missing(String),
    Registry,
}

/// `POST /v1/user/runs/{run_id}/secret-prompts/{request_id}/answer`: the claimant's device answers
/// a prompt, signing the Run, the request, the claim's generation and the answer. Taken only from
/// the claimant, on the device they claimed with, while its certificate holds, for a prompt of the
/// Run's own Station posted under the claim that stands, and only while the person holds the
/// action that answers a prompt of its kind on the Run's Operation. Anything else is refused and
/// the prompt stays pending. An answer already there whose signature does not hold is replaced.
pub(crate) async fn answer(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((run, request_id)): Path<(String, String)>,
    Json(body): Json<AnswerRequest>,
) -> Result<StatusCode, ApiError> {
    let person = caller(&gateway, &headers).await?;
    let (info, capability) = run_for(&gateway, &person, &run).await?;
    let operation = info.operation.clone();
    if !prompts::valid_request(&request_id) {
        return Err(ApiError::not_found());
    }
    if capability.is_empty() {
        return Err(nothing_to_answer(&gateway, &person, &run, &operation).await?);
    }
    if !gateway
        .config
        .unex()
        .secret_prompts
        .message_bytes
        .allows(body.answer.len())
    {
        return Err(ApiError::payload_too_large());
    }
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&body.signature)
        .map_err(|_| ApiError::invalid("signature is no unpadded base64url".to_owned()))?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let (id, now) = (person.id.clone(), unix_timestamp()?);
    let (wanted_run, wanted_request, message) = (run.clone(), request_id.clone(), body.answer);
    let station = info.station.clone();
    let for_blocking = gateway.clone();
    let operation_of = operation.clone();
    let kind = tokio::task::spawn_blocking(move || -> Result<PromptKind, Refused> {
        let registry = registry.as_ref();
        let io = |_: io::Error| Refused::Registry;
        let standing =
            live_holder(&for_blocking, registry, (&wanted_run, &operation_of), now).map_err(io)?;
        // Only the claimant may answer, and the prompt stays whatever else is found.
        let Some((generation, holder, device)) =
            standing.filter(|(_, holder, _)| holder.person == id)
        else {
            return Err(Refused::Forbidden(
                "you do not hold this Run's prompts: claim them with a current device first"
                    .to_owned(),
            ));
        };
        let Some(prompt) =
            prompts::read_prompt(registry, &wanted_run, &wanted_request).map_err(io)?
        else {
            return Err(Refused::Missing(
                "no such prompt waits on this Run".to_owned(),
            ));
        };
        // A prompt another Station posted into this Run is not this Run's to answer.
        if !prompt.is_from(&station) {
            return Err(Refused::Missing(
                "no such prompt waits on this Run".to_owned(),
            ));
        }
        if prompt.generation != generation {
            prompts::remove_prompt(registry, &wanted_run, &wanted_request).map_err(io)?;
            return Err(Refused::Gone(
                "that prompt was posted under a claim that ended".to_owned(),
            ));
        }
        if now >= prompt.until {
            prompts::remove_prompt(registry, &wanted_run, &wanted_request).map_err(io)?;
            return Err(Refused::Gone("that prompt is no longer asked".to_owned()));
        }
        if !capability.allows(prompt.kind) {
            return Err(Refused::Forbidden(format!(
                "answering this prompt needs {} on the Run's Operation",
                prompt.kind.action()
            )));
        }
        let signed =
            prompt_answer_message(&wanted_run, &wanted_request, generation, message.as_str());
        if !device.key.verify(&signed, &signature) {
            return Err(Refused::Forbidden(
                "the signature does not hold: sign the Run, the request, the claim's generation \
                 and the answer with the device the claim was made with"
                    .to_owned(),
            ));
        }
        let answer = Answer {
            answer: message,
            generation,
            signature: body.signature,
            answered: now,
        };
        // An answer already there stands only when its own signature holds.
        let stands = |existing: &Answer| {
            let Ok(sig) =
                base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&existing.signature)
            else {
                return false;
            };
            existing.generation == generation
                && device.key.verify(
                    &prompt_answer_message(
                        &wanted_run,
                        &wanted_request,
                        existing.generation,
                        existing.answer.as_str(),
                    ),
                    &sig,
                )
        };
        match prompts::store_answer(
            registry,
            &wanted_run,
            &wanted_request,
            &answer,
            (&holder.person, now),
            &stands,
        ) {
            Ok(()) => Ok(prompt.kind),
            Err(StoreError::Conflict) => {
                Err(Refused::Gone("that prompt is already answered".to_owned()))
            }
            Err(StoreError::Gone) => {
                Err(Refused::Gone("that prompt is no longer asked".to_owned()))
            }
            Err(_) => Err(Refused::Registry),
        }
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|refused| match refused {
        Refused::Forbidden(why) => ApiError::refused(StatusCode::FORBIDDEN, why),
        Refused::Gone(why) => ApiError::refused(StatusCode::CONFLICT, why),
        Refused::Missing(why) => ApiError::refused(StatusCode::NOT_FOUND, why),
        Refused::Registry => ApiError::unavailable(),
    })?;
    let target = format!("{run} {request_id} {}", kind.as_str());
    audit_run(&gateway, &person, &operation, "secret.answer", &target).await?;
    Ok(StatusCode::NO_CONTENT)
}
