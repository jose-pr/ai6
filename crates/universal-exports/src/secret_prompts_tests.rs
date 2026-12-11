//! The gateway's certificate of a device: who may ask, the nonce, the proof and the certificate.

use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::q::sealing::{
    Certificate, DeviceChain, Marks, PromptKey, Purpose, Revocation, Signer, SigningKey, Trust,
    device_key_subject, device_proof_message, publish_revocation, verify_device,
};
use ai6::directorates::registry::backend::*;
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
            nonce: nonce.to_owned(),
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
            nonce: "00".repeat(16),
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
    let given = nonce(&rig, &token).await;
    let junk = DeviceRequest {
        nonce: given.nonce,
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

    // Asking again leaves the first nonce outstanding: each serves once.
    let old = nonce(&rig, &token).await;
    let new = nonce(&rig, &token).await;
    assert_ne!(old.nonce, new.nonce);
    for given in [&old, &new] {
        let body = rig.proof(&device, &given.nonce, "operator-007");
        let first = call(&rig, Some(&token), Method::POST, Some(&body)).await;
        assert_eq!(first.status(), StatusCode::OK);
        let again = call(&rig, Some(&token), Method::POST, Some(&body)).await;
        assert_eq!(again.status(), StatusCode::FORBIDDEN);
    }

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
        let given = nonce(&rig, &token).await;
        let response = call(
            &rig,
            Some(&token),
            Method::POST,
            Some(&DeviceRequest {
                nonce: given.nonce,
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
        nonce: given.nonce.clone(),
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

// Nonces live in the Registry, so a nonce one gateway gave is taken by another sharing it.

/// People known to a gateway built for these tests: the two the roles name.
struct People;

impl ai6::Authenticator for People {
    fn authenticate(
        &self,
        _: ai6::Attempt,
    ) -> Result<ai6::Verdict, ai6::guatiao::library::ProviderError> {
        Ok(ai6::Verdict::Invalid)
    }
}

impl ai6::Directory for People {
    fn lookup(
        &self,
        lookup: ai6::Lookup,
    ) -> Result<Option<ai6::Person>, ai6::guatiao::library::ProviderError> {
        Ok(["operator-007", "ortiz-007"]
            .contains(&lookup.value.as_str())
            .then(|| ai6::Person {
                id: lookup.value.clone(),
                name: lookup.value,
                ..ai6::Person::default()
            }))
    }
}

/// Gateways over handles on one Registry, each its own `Gateway` with the same certified key.
struct Fleet {
    kind: &'static str,
    registry: Arc<dyn ai6::RegistryBackend>,
    bases: Vec<String>,
    token: String,
    gateway: String,
    servers: Vec<tokio::task::JoinHandle<()>>,
    _directory: Option<tempfile::TempDir>,
    /// What the Registry lives in, kept until the test ends (a PostgreSQL schema).
    _keep: Option<Box<dyn std::any::Any + Send + Sync>>,
}

impl Fleet {
    /// Keeps `held` until this fleet is dropped, after its Registry.
    fn keeping(mut self, held: impl std::any::Any + Send + Sync) -> Self {
        self._keep = Some(Box::new(held));
        self
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        for server in &self.servers {
            server.abort();
        }
        // What a shared server keeps after the test is only what ended.
        for name in self
            .registry
            .sealed_revisions()
            .unwrap_or_default()
            .into_keys()
        {
            if name.starts_with("secret-device-nonce/operator-007/") {
                let _ = self.registry.remove_sealed(&name);
            }
        }
    }
}

impl Fleet {
    fn nonces(&self) -> Vec<String> {
        self.registry
            .sealed_revisions()
            .unwrap()
            .into_keys()
            .filter(|name| name.starts_with("secret-device-nonce/"))
            .collect()
    }

    async fn get(&self, gateway: usize) -> reqwest::Response {
        reqwest::Client::new()
            .get(format!(
                "{}/v1/user/secret-prompts/device",
                self.bases[gateway]
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap()
    }

    async fn nonce(&self, gateway: usize) -> String {
        let response = self.get(gateway).await;
        assert_eq!(response.status(), StatusCode::OK, "{}", self.kind);
        response.json::<DeviceNonce>().await.unwrap().nonce
    }

    fn proof(&self, device: &PromptKey, nonce: &str) -> DeviceRequest {
        DeviceRequest {
            nonce: nonce.to_owned(),
            device: device.public_key().to_base64url(),
            proof: url(&device
                .sign(&device_proof_message(
                    nonce,
                    "operator-007",
                    &self.gateway,
                    device.public_key(),
                ))
                .unwrap()),
        }
    }

    async fn post(&self, gateway: usize, body: &DeviceRequest) -> StatusCode {
        reqwest::Client::new()
            .post(format!(
                "{}/v1/user/secret-prompts/device",
                self.bases[gateway]
            ))
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await
            .unwrap()
            .status()
    }
}

/// Two gateways over the Registries `open` makes (one handle for each).
async fn fleet(
    kind: &'static str,
    open: impl Fn() -> Arc<dyn ai6::RegistryBackend>,
    unex: Option<ai6::UnexLimits>,
    directory: Option<tempfile::TempDir>,
) -> Fleet {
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
    let gateway = key.public_key().to_text();
    let signer = Signer::new(key, certificate);
    let handles = [open(), open()];
    for (station, operations) in [("hq", vec![]), ("worker", vec!["G", "L"])] {
        handles[0]
            .check_in(
                station,
                serde_json::from_value(serde_json::json!({ "operations": operations })).unwrap(),
            )
            .unwrap();
    }
    handles[0].elect("hq", Duration::from_secs(120)).unwrap();
    let mut bases = Vec::new();
    let mut servers = Vec::new();
    for registry in &handles {
        let authorizer = ai6::access_from_text(
            ai6::bootstrap::format::Format::Toml,
            ROLES,
            ai6::Limit::UNBOUNDED,
        )
        .unwrap();
        let gateway = crate::Gateway::with_registry(
            crate::GatewayConfig::new(
                "https://localhost",
                "m-token-that-is-long-enough-for-testing",
                crate::GatewayLimits::default(),
                Duration::from_secs(30),
                Duration::from_secs(30),
            )
            .unwrap()
            .unex_limits(unex.clone().unwrap_or_default()),
            registry.clone(),
        )
        .access_providers(crate::AccessProviders::new(
            Arc::new(People),
            Arc::new(People),
            Arc::new(authorizer),
        ))
        .secret_trust(trust_of(&root))
        .secret_requester(signer.clone(), 300.0);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        bases.push(format!("http://{}", listener.local_addr().unwrap()));
        let router = gateway.router();
        servers.push(tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        }));
    }
    let token = issue_access_token_record(
        handles[0].clone(),
        "operator-007".to_owned(),
        Duration::from_secs(600),
        ai6::TimeLimit::UNBOUNDED,
    )
    .await
    .ok()
    .unwrap()
    .token;
    let [registry, _] = handles;
    Fleet {
        kind,
        registry,
        bases,
        token,
        gateway,
        servers,
        _directory: directory,
        _keep: None,
    }
}

/// A fleet over each Registry this build can reach: the file Registry, SQLite, and the
/// PostgreSQL server `AI6_TEST_POSTGRES_URL` names, if any (in its default schema, where only the
/// nonce records are removed afterwards).
async fn fleets(unex: Option<ai6::UnexLimits>) -> Vec<Fleet> {
    let mut all = Vec::new();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().to_path_buf();
    all.push(
        fleet(
            "file",
            move || Arc::new(ai6::FileRegistry::open(&path)),
            unex.clone(),
            Some(directory),
        )
        .await,
    );
    let directory = tempfile::tempdir().unwrap();
    let location = format!("sqlite:{}", directory.path().join("registry.db").display());
    all.push(
        fleet(
            "sqlite",
            move || Arc::new(ai6::SqlRegistry::open(&location).unwrap()),
            unex.clone(),
            Some(directory),
        )
        .await,
    );
    if let Some(server) = std::env::var("AI6_TEST_POSTGRES_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
    {
        // A schema of its own, so that what another test leaves, or is doing, is not counted.
        let schema = ai6::PostgresTestSchema::create(&server)
            .unwrap_or_else(|error| panic!("AI6_TEST_POSTGRES_URL cannot be used: {error}"));
        let location = schema.location();
        all.push(
            fleet(
                "postgres",
                move || Arc::new(ai6::SqlRegistry::open(&location).unwrap()),
                unex,
                None,
            )
            .await
            .keeping(schema),
        );
    }
    all
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nonce_one_gateway_gave_another_gateway_takes() {
    for fleet in fleets(None).await {
        let device = PromptKey::generate();
        let nonce = fleet.nonce(0).await;
        assert_eq!(
            fleet.post(1, &fleet.proof(&device, &nonce)).await,
            StatusCode::OK,
            "{}: A's nonce at B",
            fleet.kind
        );
        // And the other way about.
        let nonce = fleet.nonce(1).await;
        assert_eq!(
            fleet.post(0, &fleet.proof(&device, &nonce)).await,
            StatusCode::OK,
            "{}: B's nonce at A",
            fleet.kind
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nonce_is_used_once_across_gateways_even_when_posts_race() {
    for fleet in fleets(None).await {
        let device = PromptKey::generate();
        let nonce = fleet.nonce(0).await;
        let body = fleet.proof(&device, &nonce);
        assert_eq!(fleet.post(1, &body).await, StatusCode::OK, "{}", fleet.kind);
        assert_eq!(
            fleet.post(0, &body).await,
            StatusCode::FORBIDDEN,
            "{}: the same nonce again at the other gateway",
            fleet.kind
        );
        assert_eq!(
            fleet.post(1, &body).await,
            StatusCode::FORBIDDEN,
            "{}",
            fleet.kind
        );

        // Eight POSTs of one nonce at once, over both gateways: exactly one is certified.
        let nonce = fleet.nonce(0).await;
        let body = fleet.proof(&device, &nonce);
        let fleet = Arc::new(fleet);
        let mut racers = Vec::new();
        for turn in 0..8 {
            let (fleet, body) = (fleet.clone(), body.clone());
            racers.push(tokio::spawn(
                async move { fleet.post(turn % 2, &body).await },
            ));
        }
        let mut accepted = 0;
        for racer in racers {
            if racer.await.unwrap() == StatusCode::OK {
                accepted += 1;
            }
        }
        assert_eq!(
            accepted, 1,
            "{}: one of eight racing POSTs wins",
            fleet.kind
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_nonce_is_refused_and_swept() {
    let mut unex = ai6::UnexLimits::default();
    unex.secret_prompts.nonce_wait = ai6::Seconds(Duration::from_millis(400));
    for fleet in fleets(Some(unex)).await {
        let device = PromptKey::generate();
        let late = fleet.nonce(0).await;
        let swept = fleet.nonce(0).await;
        assert_eq!(fleet.nonces().len(), 2, "{}", fleet.kind);
        tokio::time::sleep(Duration::from_millis(700)).await;
        // Taking an ended nonce refuses it and removes it, on whichever gateway.
        assert_eq!(
            fleet.post(1, &fleet.proof(&device, &late)).await,
            StatusCode::FORBIDDEN,
            "{}",
            fleet.kind
        );
        assert_eq!(
            fleet.nonces().len(),
            1,
            "{}: the refused one is gone",
            fleet.kind
        );
        // Issuing the next one removes the ones that ended.
        let fresh = fleet.nonce(1).await;
        assert_eq!(
            fleet.nonces().len(),
            1,
            "{}: {swept} was swept when {fresh} was issued",
            fleet.kind
        );
        assert_eq!(
            fleet.post(0, &fleet.proof(&device, &fresh)).await,
            StatusCode::OK,
            "{}",
            fleet.kind
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_of_one_person_enrol_at_the_same_time() {
    for fleet in fleets(None).await {
        let (laptop, phone) = (PromptKey::generate(), PromptKey::generate());
        let (first, second) = (fleet.nonce(0).await, fleet.nonce(1).await);
        assert_ne!(first, second);
        assert_eq!(fleet.nonces().len(), 2, "{}", fleet.kind);
        let fleet = Arc::new(fleet);
        let (a, b) = {
            let (one, two) = (fleet.clone(), fleet.clone());
            let (for_laptop, for_phone) =
                (fleet.proof(&laptop, &first), fleet.proof(&phone, &second));
            (
                tokio::spawn(async move { one.post(1, &for_laptop).await }),
                tokio::spawn(async move { two.post(0, &for_phone).await }),
            )
        };
        assert_eq!(a.await.unwrap(), StatusCode::OK, "{}: laptop", fleet.kind);
        assert_eq!(b.await.unwrap(), StatusCode::OK, "{}: phone", fleet.kind);
        assert!(fleet.nonces().is_empty(), "{}", fleet.kind);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_holds_only_as_many_nonces_as_the_setting_allows() {
    let mut unex = ai6::UnexLimits::default();
    unex.secret_prompts.nonces_per_person = ai6::Limit::at(2);
    for fleet in fleets(Some(unex)).await {
        let device = PromptKey::generate();
        let first = fleet.nonce(0).await;
        let _second = fleet.nonce(1).await;
        // The limit counts what every gateway holds.
        assert_eq!(
            fleet.get(0).await.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "{}",
            fleet.kind
        );
        assert_eq!(
            fleet.post(1, &fleet.proof(&device, &first)).await,
            StatusCode::OK
        );
        assert_eq!(
            fleet.get(1).await.status(),
            StatusCode::OK,
            "{}",
            fleet.kind
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_whose_id_holds_a_slash_is_not_counted_against_the_person_before_it() {
    use crate::secret_prompts::{NonceRefused, issue_nonce, take_nonce};
    for fleet in fleets(None).await {
        let registry = fleet.registry.as_ref();
        let one = ai6::Limit::at(1);
        // `alice/x` first: its records begin with `alice`'s prefix, and are not hers.
        let x = issue_nonce(registry, "alice/x", 60.0, one, now())
            .ok()
            .unwrap();
        let alice = issue_nonce(registry, "alice", 60.0, one, now())
            .ok()
            .unwrap();
        // Each is full at one, by its own count.
        for person in ["alice", "alice/x"] {
            assert!(
                matches!(
                    issue_nonce(registry, person, 60.0, one, now()),
                    Err(NonceRefused::Full)
                ),
                "{}: {person}",
                fleet.kind
            );
        }
        // And a nonce is taken by the person it was issued to, and by nobody else.
        assert!(
            !take_nonce(registry, "alice", &x, now()).unwrap(),
            "{}",
            fleet.kind
        );
        assert!(
            take_nonce(registry, "alice/x", &x, now()).unwrap(),
            "{}",
            fleet.kind
        );
        assert!(
            take_nonce(registry, "alice", &alice, now()).unwrap(),
            "{}",
            fleet.kind
        );
        for name in registry
            .sealed_names_with_prefix("secret-device-nonce/")
            .unwrap()
        {
            let _ = registry.remove_sealed(&name);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nonce_record_nobody_can_read_blocks_no_other_persons_get() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().to_path_buf();
    let fleet = fleet(
        "file",
        move || Arc::new(ai6::FileRegistry::open(&path)),
        None,
        Some(directory),
    )
    .await;
    let sealed = fleet._directory.as_ref().unwrap().path().join("sealed");
    std::fs::create_dir_all(&sealed).unwrap();
    // A record of another person that is no record: `/` is spelled `%2F` in a file name.
    let broken = sealed.join(format!(
        "secret-device-nonce%2Fortiz-007%2F{}.json",
        "ab".repeat(16)
    ));
    std::fs::write(&broken, "not a sealed record").unwrap();
    // The scan of the others goes on past it (it is not what stops a nonce being issued).
    assert!(
        fleet.registry.sealed_revisions().is_ok(),
        "one record nobody can read does not stop the table being read"
    );
    let nonce = fleet.nonce(0).await;
    assert_eq!(nonce.len(), 32);
    assert!(!broken.exists(), "the unreadable record was removed");
    // A request to take one that is not readable is refused, not an error, and removes it.
    let broken = sealed.join(format!(
        "secret-device-nonce%2Foperator-007%2F{}.json",
        "ab".repeat(16)
    ));
    std::fs::write(&broken, "not a sealed record").unwrap();
    let device = PromptKey::generate();
    let mut body = fleet.proof(&device, &"ab".repeat(16));
    body.nonce = "ab".repeat(16);
    assert_eq!(fleet.post(1, &body).await, StatusCode::FORBIDDEN);
    assert!(!broken.exists());
    assert_eq!(
        fleet.post(0, &fleet.proof(&device, &nonce)).await,
        StatusCode::OK
    );
}
