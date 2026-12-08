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

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ai6::directorates::q::sealing::{
    DeviceChain, PromptPublicKey, Purpose, device_key_subject, device_proof_message,
};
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

/// The nonce each person was last given, and the serials of the certificates signed.
#[derive(Default)]
pub(crate) struct DeviceNonces {
    held: Mutex<HashMap<String, (String, Instant)>>,
    serial: AtomicU64,
}

impl DeviceNonces {
    /// A new nonce for `person`, replacing the one they had; the ones that ran out are dropped.
    fn issue(&self, person: &str, wait: Duration, now: Instant) -> Result<String, ApiError> {
        let mut bytes = [0u8; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| ApiError::internal())?;
        let nonce: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held.retain(|_, (_, expires)| *expires > now);
        // A wait too long for the clock to hold is no wait: it is refused where the setting is read.
        let expires = now.checked_add(wait).ok_or_else(ApiError::internal)?;
        held.insert(person.to_owned(), (nonce.clone(), expires));
        Ok(nonce)
    }

    /// The nonce `person` holds, if it has not run out; it is gone either way.
    fn take(&self, person: &str, now: Instant) -> Option<String> {
        let (nonce, expires) = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(person)?;
        (expires > now).then_some(nonce)
    }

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

/// `GET /v1/user/secret-prompts/device`: the nonce a device signs to prove it holds its key. One
/// per person: asking again replaces it, and the first `POST` that follows uses it up.
pub(crate) async fn device_nonce(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Json<DeviceNonce>, ApiError> {
    let person = require(&gateway, &headers).await?;
    let wait = gateway.config.unex().secret_prompts.nonce_wait.0;
    let nonce = gateway
        .device_nonces
        .issue(&person.id, wait, Instant::now())?;
    Ok(Json(DeviceNonce {
        nonce,
        expires_in: wait.as_secs_f64(),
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
    // Every try uses the nonce up, whatever it answers.
    let nonce = gateway
        .device_nonces
        .take(&person.id, Instant::now())
        .ok_or_else(|| {
            ApiError::refused(
                StatusCode::FORBIDDEN,
                "no nonce waits for you: GET /v1/user/secret-prompts/device first, and sign it \
                 before it runs out"
                    .to_owned(),
            )
        })?;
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
