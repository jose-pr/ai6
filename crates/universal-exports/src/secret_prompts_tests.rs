//! The gateway's certificate of a device: who may ask, the nonce, the proof and the certificate.

use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::q::sealing::{
    Certificate, DeviceChain, Marks, PromptKey, Purpose, Revocation, Signer, SigningKey, Trust,
    device_key_subject, device_proof_message, publish_revocation, verify_device,
};
use ai6::directorates::registry::backend::AuditStore as _;
use ai6::wire::secret_prompts::{DeviceNonce, DeviceRequest};
use base64::Engine as _;
use reqwest::{Method, StatusCode};

use crate::controls::tests::{Served, served_configured};
use crate::issue_access_token_record;

/// operator-007 provides secrets on G, ortiz-007 reveals them on L, viewer-007 holds neither.
const ROLES: &str = r#"
    [role.provider]
    actions = ["secret.provide"]

    [role.revealer]
    actions = ["secret.reveal"]

    [role.reader]
    actions = ["mission.read"]

    [[rule]]
    subject = "person:operator-007"
    scope = "operation:G"
    role = "provider"

    [[rule]]
    subject = "person:ortiz-007"
    scope = "operation:L"
    role = "revealer"

    [[rule]]
    subject = "person:viewer-007"
    scope = "operation:G"
    role = "reader"
"#;

/// What a host pins of `root`, and reads revocations of at once.
fn trust_of(root: &SigningKey) -> Trust {
    Trust::builder(vec![root.public_key()])
        .revocation_refresh(0.0)
        .build()
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

struct Rig {
    served: Served,
    root: SigningKey,
    ortiz: String,
    /// The `ed25519:` key text of the gateway that certifies devices.
    gateway: String,
}

impl Rig {
    /// What `device` sends to prove it holds its key as `person` against `nonce`, for this gateway.
    fn proof(&self, device: &PromptKey, nonce: &str, person: &str) -> DeviceRequest {
        DeviceRequest {
            device: device.public_key().to_base64url(),
            proof: url(&device
                .sign(&device_proof_message(
                    nonce,
                    person,
                    &self.gateway,
                    device.public_key(),
                ))
                .unwrap()),
        }
    }
}

/// A gateway whose key `purposes` certify, under a root, for `lifetime` seconds more than now;
/// with `unex` when given.
async fn rig(purposes: &[Purpose], certified: bool, unex: Option<ai6::UnexLimits>) -> Rig {
    let root = SigningKey::generate();
    let key = Arc::new(SigningKey::generate());
    let certificate = Certificate::issue(
        &root,
        "gateway",
        &key.public_key(),
        purposes.iter().copied().collect(),
        1,
        (now() - 100.0, now() + 86_400.0),
    );
    let pinned = trust_of(&root);
    let gateway = key.public_key().to_text();
    let signer = Signer::new(key, certificate);
    let served = served_configured(ROLES, None, unex, move |gateway| {
        let gateway = gateway.secret_trust(pinned);
        if certified {
            gateway.secret_requester(signer, 300.0)
        } else {
            gateway
        }
    })
    .await;
    let ortiz = issue_access_token_record(
        Arc::new(served.registry.clone()),
        "ortiz-007".to_owned(),
        Duration::from_secs(600),
        ai6::TimeLimit::UNBOUNDED,
    )
    .await
    .ok()
    .unwrap()
    .token;
    Rig {
        served,
        root,
        ortiz,
        gateway,
    }
}

async fn certified() -> Rig {
    rig(
        &[Purpose::SecretRequests, Purpose::SecretFrontends],
        true,
        None,
    )
    .await
}

async fn call(
    rig: &Rig,
    token: Option<&str>,
    method: Method,
    body: Option<&DeviceRequest>,
) -> reqwest::Response {
    let mut request = reqwest::Client::new().request(
        method,
        format!("{}/v1/user/secret-prompts/device", rig.served.base),
    );
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(body);
    }
    request.send().await.unwrap()
}

async fn nonce(rig: &Rig, token: &str) -> DeviceNonce {
    let response = call(rig, Some(token), Method::GET, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

fn url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn trust(rig: &Rig) -> Trust {
    trust_of(&rig.root)
}

#[tokio::test]
async fn a_person_with_an_action_gets_a_certificate_for_a_device_that_proves_its_key() {
    let rig = certified().await;
    for (token, person) in [
        (rig.served.operator.clone(), "operator-007"),
        (rig.ortiz.clone(), "ortiz-007"),
    ] {
        let device = PromptKey::generate();
        let given = nonce(&rig, &token).await;
        assert_eq!(given.nonce.len(), 32);
        assert!(given.nonce.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(given.expires_in, 60.0, "the default");
        let response = call(
            &rig,
            Some(&token),
            Method::POST,
            Some(&rig.proof(&device, &given.nonce, person)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let chain: DeviceChain = response.json().await.unwrap();
        // What a Station or a frontend would check, against the root alone.
        let identity = verify_device(&trust(&rig), &Marks::in_memory(), &chain, now()).unwrap();
        assert_eq!(identity.person, person);
        assert_eq!(&identity.key, device.public_key());
        let held = chain.certificate.not_after - chain.certificate.not_before;
        assert!((held - 28_800.0).abs() < 5.0, "{held}");
        assert!(chain.certificate.serial > 0);
    }

    // The audit says who, which device and until when, and holds no key or proof.
    let rows: Vec<_> = rig
        .served
        .registry
        .list_audit(100)
        .unwrap()
        .into_iter()
        .filter(|record| record.action == "secret.device")
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let mut actors: Vec<&str> = rows.iter().map(|row| row.actor.as_str()).collect();
    actors.sort_unstable();
    assert_eq!(actors, ["operator-007", "ortiz-007"]);
    for row in &rows {
        assert!(row.target.starts_with("sha256:"), "{}", row.target);
        assert!(row.target.contains(" until "), "{}", row.target);
    }
}

#[tokio::test]
async fn a_person_with_neither_action_and_a_caller_with_no_sign_in_get_nothing() {
    let rig = certified().await;
    let viewer = rig.served.viewer.clone();
    for method in [Method::GET, Method::POST] {
        let body = (method == Method::POST).then(|| DeviceRequest {
            device: PromptKey::generate().public_key().to_base64url(),
            proof: url(&[0; 64]),
        });
        let refused = call(&rig, Some(&viewer), method.clone(), body.as_ref()).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{method}");
        let anonymous = call(&rig, None, method.clone(), body.as_ref()).await;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED, "{method}");
    }
    assert!(
        rig.served
            .registry
            .list_audit(100)
            .unwrap()
            .iter()
            .all(|record| record.action != "secret.device")
    );
}

#[tokio::test]
async fn a_proof_that_does_not_hold_is_refused_and_uses_the_nonce_up() {
    let rig = certified().await;
    let token = rig.served.operator.clone();
    let (device, thief) = (PromptKey::generate(), PromptKey::generate());

    // Signed by another key than the one named.
    let given = nonce(&rig, &token).await;
    let mut forged = rig.proof(&thief, &given.nonce, "operator-007");
    forged.device = device.public_key().to_base64url();
    let response = call(&rig, Some(&token), Method::POST, Some(&forged)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    // The nonce is gone: the right proof of it is refused now.
    let right = rig.proof(&device, &given.nonce, "operator-007");
    let response = call(&rig, Some(&token), Method::POST, Some(&right)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // Signed over another nonce, or over another person.
    for other_nonce in [true, false] {
        let given = self::nonce(&rig, &token).await;
        let wrong = if other_nonce {
            rig.proof(&device, &"00".repeat(16), "operator-007")
        } else {
            rig.proof(&device, &given.nonce, "ortiz-007")
        };
        let response = call(&rig, Some(&token), Method::POST, Some(&wrong)).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{other_nonce}");
    }

    // A signature that is not one at all.
    let _given = nonce(&rig, &token).await;
    let junk = DeviceRequest {
        device: device.public_key().to_base64url(),
        proof: url(&[7; 64]),
    };
    let response = call(&rig, Some(&token), Method::POST, Some(&junk)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(
        rig.served
            .registry
            .list_audit(100)
            .unwrap()
            .iter()
            .all(|record| record.action != "secret.device")
    );
}

#[tokio::test]
async fn a_nonce_serves_once_and_a_proof_without_one_is_refused() {
    let rig = certified().await;
    let token = rig.served.operator.clone();
    let device = PromptKey::generate();

    let first = call(
        &rig,
        Some(&token),
        Method::POST,
        Some(&rig.proof(&device, &"ab".repeat(16), "operator-007")),
    )
    .await;
    assert_eq!(
        first.status(),
        StatusCode::FORBIDDEN,
        "no nonce was asked for"
    );

    let given = nonce(&rig, &token).await;
    let body = rig.proof(&device, &given.nonce, "operator-007");
    assert_eq!(
        call(&rig, Some(&token), Method::POST, Some(&body))
            .await
            .status(),
        StatusCode::OK
    );
    // The same proof again is a reused nonce.
    assert_eq!(
        call(&rig, Some(&token), Method::POST, Some(&body))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // Asking again replaces the nonce: the first one no longer serves.
    let old = nonce(&rig, &token).await;
    let new = nonce(&rig, &token).await;
    assert_ne!(old.nonce, new.nonce);
    assert_eq!(
        call(
            &rig,
            Some(&token),
            Method::POST,
            Some(&rig.proof(&device, &old.nonce, "operator-007"))
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // One person's nonce is not another's.
    let theirs = nonce(&rig, &token).await;
    let other = call(
        &rig,
        Some(&rig.ortiz),
        Method::POST,
        Some(&rig.proof(&device, &theirs.nonce, "ortiz-007")),
    )
    .await;
    assert_eq!(other.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_nonce_that_ran_out_is_refused() {
    let mut unex = ai6::UnexLimits::default();
    unex.secret_prompts.nonce_wait = ai6::Seconds(Duration::from_millis(200));
    let rig = rig(
        &[Purpose::SecretRequests, Purpose::SecretFrontends],
        true,
        Some(unex),
    )
    .await;
    let token = rig.served.operator.clone();
    let device = PromptKey::generate();
    let given = nonce(&rig, &token).await;
    assert!(given.expires_in < 1.0, "{}", given.expires_in);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let late = call(
        &rig,
        Some(&token),
        Method::POST,
        Some(&rig.proof(&device, &given.nonce, "operator-007")),
    )
    .await;
    assert_eq!(late.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_gateway_whose_key_is_not_certified_for_devices_says_which_command_to_run() {
    let device = PromptKey::generate();
    for rig in [
        rig(&[Purpose::SecretRequests], true, None).await,
        rig(
            &[Purpose::SecretRequests, Purpose::SecretFrontends],
            false,
            None,
        )
        .await,
    ] {
        let token = rig.served.operator.clone();
        let given = nonce(&rig, &token).await;
        let response = call(
            &rig,
            Some(&token),
            Method::POST,
            Some(&rig.proof(&device, &given.nonce, "operator-007")),
        )
        .await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let said = response.text().await.unwrap();
        assert!(said.contains("--purpose secret-frontends"), "{said}");
    }
}

#[tokio::test]
async fn the_certificate_lifetime_is_a_setting() {
    let mut unex = ai6::UnexLimits::default();
    unex.secret_prompts.device_certificate_lifetime = ai6::Seconds::new(600);
    let rig = rig(
        &[Purpose::SecretRequests, Purpose::SecretFrontends],
        true,
        Some(unex),
    )
    .await;
    let token = rig.served.operator.clone();
    let device = PromptKey::generate();
    let given = nonce(&rig, &token).await;
    let chain: DeviceChain = call(
        &rig,
        Some(&token),
        Method::POST,
        Some(&rig.proof(&device, &given.nonce, "operator-007")),
    )
    .await
    .json()
    .await
    .unwrap();
    let held = chain.certificate.not_after - chain.certificate.not_before;
    assert!((held - 600.0).abs() < 5.0, "{held}");
}

#[tokio::test]
async fn a_certificate_never_outlasts_the_gateways_own() {
    let device = PromptKey::generate();
    let mut unex = ai6::UnexLimits::default();
    unex.secret_prompts.device_certificate_lifetime = ai6::Seconds::new(10 * 86_400);
    let rig = rig_with_short_certificate(unex).await;
    let token = rig.served.operator.clone();
    let given = nonce(&rig, &token).await;
    let chain: DeviceChain = call(
        &rig,
        Some(&token),
        Method::POST,
        Some(&rig.proof(&device, &given.nonce, "operator-007")),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(chain.certificate.not_after, chain.issuer.not_after);
    assert!(verify_device(&trust(&rig), &Marks::in_memory(), &chain, now()).is_ok());
}

/// As [`rig`], with a gateway certificate that lasts only an hour.
async fn rig_with_short_certificate(unex: ai6::UnexLimits) -> Rig {
    let root = SigningKey::generate();
    let key = Arc::new(SigningKey::generate());
    let certificate = Certificate::issue(
        &root,
        "gateway",
        &key.public_key(),
        [Purpose::SecretRequests, Purpose::SecretFrontends]
            .into_iter()
            .collect(),
        1,
        (now() - 100.0, now() + 3_600.0),
    );
    let pinned = trust_of(&root);
    let gateway = key.public_key().to_text();
    let signer = Signer::new(key, certificate);
    let served = served_configured(ROLES, None, Some(unex), move |gateway| {
        gateway.secret_trust(pinned).secret_requester(signer, 300.0)
    })
    .await;
    let ortiz = served.operator.clone();
    Rig {
        served,
        root,
        ortiz,
        gateway,
    }
}

#[tokio::test]
async fn a_malformed_key_or_proof_is_a_bad_request() {
    let rig = certified().await;
    let token = rig.served.operator.clone();
    let device = PromptKey::generate();
    for (key, signature) in [
        ("AAAA".to_owned(), url(&[0; 64])),
        (device.public_key().to_base64url(), "not base64!".to_owned()),
    ] {
        let _ = nonce(&rig, &token).await;
        let response = call(
            &rig,
            Some(&token),
            Method::POST,
            Some(&DeviceRequest {
                device: key,
                proof: signature,
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

/// A nonce and a proof of it by `device`, as `token`'s person.
async fn ask_device(rig: &Rig, token: &str, device: &PromptKey) -> reqwest::Response {
    let given = nonce(rig, token).await;
    call(
        rig,
        Some(token),
        Method::POST,
        Some(&rig.proof(device, &given.nonce, "operator-007")),
    )
    .await
}

#[tokio::test]
async fn a_device_key_a_root_revoked_is_certified_for_nobody() {
    let rig = certified().await;
    let token = rig.served.operator.clone();
    let device = PromptKey::generate();
    assert_eq!(
        ask_device(&rig, &token, &device).await.status(),
        StatusCode::OK
    );

    // The root revokes the key for every serial, and the gateway reads it from the Registry.
    let revocation = Revocation::issue(
        &rig.root,
        &device_key_subject(&device.public_key().identity()),
        0,
        now(),
    );
    publish_revocation(&rig.served.registry, &revocation, "root", now()).unwrap();
    let refused = ask_device(&rig, &token, &device).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(refused.text().await.unwrap().contains("revoked"));
    // Another device of the same person is certified as before.
    let other = PromptKey::generate();
    let given = nonce(&rig, &token).await;
    let fine = call(
        &rig,
        Some(&token),
        Method::POST,
        Some(&rig.proof(&other, &given.nonce, "operator-007")),
    )
    .await;
    assert_eq!(fine.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_proof_made_for_another_gateway_or_another_device_does_not_hold() {
    let rig = certified().await;
    let token = rig.served.operator.clone();
    let device = PromptKey::generate();
    let given = nonce(&rig, &token).await;
    let other_gateway = SigningKey::generate().public_key().to_text();
    let for_another = DeviceRequest {
        device: device.public_key().to_base64url(),
        proof: url(&device
            .sign(&device_proof_message(
                &given.nonce,
                "operator-007",
                &other_gateway,
                device.public_key(),
            ))
            .unwrap()),
    };
    let response = call(&rig, Some(&token), Method::POST, Some(&for_another)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// A key provider whose keys begin `ck_` and act as the account `operator-007`: a service
/// account's key, with the account's own grants.
struct ServiceKeys;

impl ai6::Authenticator for ServiceKeys {
    fn authenticate(
        &self,
        attempt: ai6::Attempt,
    ) -> Result<ai6::Verdict, ai6::guatiao::library::ProviderError> {
        Ok(match attempt.secret {
            Some(secret) if secret == "ck_service" => ai6::Verdict::Valid(ai6::Lookup {
                by: "name".to_owned(),
                value: "operator-007".to_owned(),
                ..ai6::Lookup::default()
            }),
            _ => ai6::Verdict::Unknown,
        })
    }
}

impl ai6::Directory for ServiceKeys {
    fn lookup(
        &self,
        lookup: ai6::Lookup,
    ) -> Result<Option<ai6::Person>, ai6::guatiao::library::ProviderError> {
        Ok(Some(ai6::Person {
            id: lookup.value.clone(),
            name: lookup.value,
            ..ai6::Person::default()
        }))
    }
}

impl ai6::Accounts for ServiceKeys {
    fn accounts(&self) -> Result<Vec<ai6::AccountInfo>, ai6::guatiao::library::ProviderError> {
        Ok(Vec::new())
    }

    fn put(
        &self,
        _: ai6::AccountPut,
    ) -> Result<ai6::PutOutcome, ai6::guatiao::library::ProviderError> {
        Ok(ai6::PutOutcome::default())
    }

    fn remove(&self, _: String) -> Result<(), ai6::guatiao::library::ProviderError> {
        Ok(())
    }
}

#[tokio::test]
async fn no_api_key_is_answered_at_either_route() {
    let root = SigningKey::generate();
    let key = Arc::new(SigningKey::generate());
    let certificate = Certificate::issue(
        &root,
        "gateway",
        &key.public_key(),
        [Purpose::SecretRequests, Purpose::SecretFrontends]
            .into_iter()
            .collect(),
        1,
        (now() - 100.0, now() + 86_400.0),
    );
    let pinned = trust_of(&root);
    let gateway = key.public_key().to_text();
    let signer = Signer::new(key, certificate);
    let served = served_configured(ROLES, None, None, move |mut gateway| {
        let keys = Arc::new(ServiceKeys);
        gateway.access = gateway
            .access
            .take()
            .map(|access| access.keys(crate::KeyProvider::new(keys.clone(), keys.clone(), keys)));
        gateway.secret_trust(pinned).secret_requester(signer, 300.0)
    })
    .await;
    let rig = Rig {
        ortiz: served.operator.clone(),
        served,
        root,
        gateway,
    };
    // The service account's key is a real credential here, as the account that holds
    // `secret.provide`: a route that asks for more than that account has answers 403, where a key
    // nobody knew would answer 401...
    let known = reqwest::Client::new()
        .get(format!("{}/v1/user/secrets", rig.served.base))
        .bearer_auth("ck_service")
        .send()
        .await
        .unwrap();
    assert_eq!(known.status(), StatusCode::FORBIDDEN);
    // ...but neither device route answers it.
    let device = PromptKey::generate();
    let body = rig.proof(&device, &"00".repeat(16), "operator-007");
    for (method, body) in [(Method::GET, None), (Method::POST, Some(&body))] {
        let refused = call(&rig, Some("ck_service"), method.clone(), body).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{method}");
    }
    // The person's own sign-in still is.
    let token = rig.served.operator.clone();
    assert_eq!(nonce(&rig, &token).await.nonce.len(), 32);
}
