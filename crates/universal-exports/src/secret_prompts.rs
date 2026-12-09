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

use ai6::directorates::q::sealing::{
    DeviceChain, PromptPublicKey, Purpose, device_key_subject, device_proof_message,
};
use ai6::directorates::registry::backend::RegistryBackend;
use ai6::directorates::registry::sealed::{SealedCopy, SealedExpect};
use ai6::wire::secret_prompts::{DeviceNonce, DeviceRequest};
use axum::Json;
use axum::extract::State;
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
                return Ok(person);
            }
        }
    }
    Err(ApiError::forbidden())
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
