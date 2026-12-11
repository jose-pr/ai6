//! A Run's secret prompts at the gateway: who may claim, who may answer, and that two gateways over
//! one Registry serve one claim. Each test runs over every Registry this build can reach, with two
//! `Gateway`s on handles to it and a Station's relay on a third.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai6::directorates::q::sealing::prompts;
use ai6::directorates::q::sealing::{
    Certificate, DeviceChain, PromptKey, Purpose, Revocation, Signer, SigningKey,
    StationCertificate, Trust, device_proof_message, prompt_answer_message, publish_revocation,
};
use ai6::directorates::registry::runs::{NewRun, RunStatus, RunUpdate};
use ai6::station::limits::SecretPromptLimits;
use ai6::station::server::{PromptRelay, RelayError};
use ai6::wire::secret_prompts::{
    AcpMessage, AnswerRequest, ClaimEnd, ClaimRequest, DeviceNonce, DeviceRequest, PromptKind,
    PromptsView, WantedRun,
};
use base64::Engine as _;
use reqwest::{Method, StatusCode};
use serde::Serialize;

use crate::issue_access_token_record;
use crate::secret_prompts::{ChainError, check_chain};

/// The stand-in secret a device holds and no message, record or row may.
const SECRET: &str = "stand-in-secret-7f3a91c4d2";

/// operator-007 and operator-008 provide on G, ortiz-007 provides and reveals there, viewer-007
/// reads, admin-007 manages access.
const ROLES: &str = r#"
    [role.provider]
    actions = ["secret.provide"]

    [role.both]
    actions = ["secret.provide", "secret.reveal"]

    [role.reader]
    actions = ["mission.read"]

    [role.manager]
    actions = ["access.manage"]

    [[rule]]
    subject = "person:operator-007"
    scope = "operation:G"
    role = "provider"

    [[rule]]
    subject = "person:operator-008"
    scope = "operation:G"
    role = "provider"

    [[rule]]
    subject = "person:ortiz-007"
    scope = "operation:G"
    role = "both"

    [[rule]]
    subject = "person:viewer-007"
    scope = "operation:G"
    role = "reader"

    [[rule]]
    subject = "person:admin-007"
    scope = "operation:G"
    role = "manager"
"#;

const PEOPLE: [&str; 5] = [
    "operator-007",
    "operator-008",
    "ortiz-007",
    "viewer-007",
    "admin-007",
];

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

fn url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

struct Roster;

impl ai6::Authenticator for Roster {
    fn authenticate(
        &self,
        _: ai6::Attempt,
    ) -> Result<ai6::Verdict, ai6::guatiao::library::ProviderError> {
        Ok(ai6::Verdict::Invalid)
    }
}

impl ai6::Directory for Roster {
    fn lookup(
        &self,
        lookup: ai6::Lookup,
    ) -> Result<Option<ai6::Person>, ai6::guatiao::library::ProviderError> {
        Ok(PEOPLE
            .contains(&lookup.value.as_str())
            .then(|| ai6::Person {
                id: lookup.value.clone(),
                name: lookup.value,
                ..ai6::Person::default()
            }))
    }
}

/// The access policy, with actions a test takes away from a person while the gateways run.
struct Switch {
    inner: Arc<dyn ai6::Authorizer>,
    denied: Mutex<BTreeSet<(String, String)>>,
}

impl Switch {
    fn deny(&self, person: &str, action: &str) {
        self.denied
            .lock()
            .unwrap()
            .insert((person.to_owned(), action.to_owned()));
    }
}

impl ai6::Authorizer for Switch {
    fn authorize(
        &self,
        request: ai6::AuthorizationRequest,
    ) -> Result<ai6::AuthorizationDecision, ai6::guatiao::library::ProviderError> {
        let denied = self
            .denied
            .lock()
            .unwrap()
            .contains(&(request.person.id.clone(), request.action.clone()));
        if denied {
            return Ok(ai6::AuthorizationDecision::default());
        }
        self.inner.authorize(request)
    }
}

struct Fleet {
    kind: &'static str,
    registry: Arc<dyn ai6::RegistryBackend>,
    bases: Vec<String>,
    tokens: BTreeMap<&'static str, String>,
    signer: Signer,
    gateway: String,
    switch: Arc<Switch>,
    relay: Arc<PromptRelay>,
    /// The same Station, reading for an answer only every few seconds, so that a test can look at
    /// the Registry while a prompt and its answer are there.
    slow: Arc<PromptRelay>,
    /// Another Station, which posts into this Run's prompts.
    intruder: Arc<PromptRelay>,
    intruder_cert: StationCertificate,
    root: SigningKey,
    /// Where the gateways and the Station keep the revocations they read, when a test breaks it.
    kept: Option<std::path::PathBuf>,
    _kept_dir: Option<tempfile::TempDir>,
    run: String,
    fence: u64,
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
        let _ = prompts::clear_run(self.registry.as_ref(), &self.run);
    }
}

fn quick() -> SecretPromptLimits {
    let mut limits = SecretPromptLimits::default();
    limits.poll = ai6::Seconds(Duration::from_millis(10));
    limits
}

fn trust_of(root: &SigningKey, skew: f64, kept: Option<&std::path::Path>) -> Trust {
    let builder = Trust::builder(vec![root.public_key()])
        .revocation_refresh(0.0)
        .clock_skew(skew);
    match kept {
        Some(path) => builder.revocations_kept(path).unwrap().build(),
        None => builder.build(),
    }
}

/// What a fleet is built with.
#[derive(Clone, Copy)]
struct Opts {
    skew: f64,
    /// Keep the revocations each Trust reads in a file, which a test may then make unwritable.
    kept: bool,
    /// `[unex.secret_prompts] seen_every`, in seconds, when not the default.
    seen_every: Option<u64>,
}

impl Opts {
    fn skew(skew: f64) -> Self {
        Self {
            skew,
            kept: false,
            seen_every: None,
        }
    }
}

async fn fleet(
    kind: &'static str,
    open: impl Fn() -> Arc<dyn ai6::RegistryBackend>,
    opts: Opts,
    directory: Option<tempfile::TempDir>,
) -> Fleet {
    let kept_dir = opts.kept.then(|| tempfile::tempdir().unwrap());
    let kept = kept_dir
        .as_ref()
        .map(|directory| directory.path().join("revoked.json"));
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
    let handles = [open(), open(), open()];
    for (station, operations) in [("hq", vec![]), ("worker", vec!["G"])] {
        handles[0]
            .check_in(
                station,
                serde_json::from_value(serde_json::json!({ "operations": operations })).unwrap(),
            )
            .unwrap();
    }
    handles[0].elect("hq", Duration::from_secs(120)).unwrap();
    let run = format!("run-{}", uuid::Uuid::new_v4());
    let opened = handles[0]
        .open_run(
            NewRun::builder(&run, format!("mission-{run}"), "worker")
                .operation("G")
                .build(),
            Duration::from_secs(600),
        )
        .unwrap();
    let authorizer: Arc<dyn ai6::Authorizer> = Arc::new(
        ai6::access_from_text(
            ai6::bootstrap::format::Format::Toml,
            ROLES,
            ai6::Limit::UNBOUNDED,
        )
        .unwrap(),
    );
    let switch = Arc::new(Switch {
        inner: authorizer,
        denied: Mutex::default(),
    });
    let mut bases = Vec::new();
    let mut servers = Vec::new();
    for registry in &handles[..2] {
        let gateway = crate::Gateway::with_registry(
            crate::GatewayConfig::new(
                "https://localhost",
                "m-token-that-is-long-enough-for-testing",
                crate::GatewayLimits::default(),
                Duration::from_secs(30),
                Duration::from_secs(30),
            )
            .unwrap()
            .unex_limits({
                let mut unex = ai6::UnexLimits::default();
                if let Some(seconds) = opts.seen_every {
                    unex.secret_prompts.seen_every = ai6::Seconds::new(seconds);
                }
                unex
            }),
            registry.clone(),
        )
        .access_providers(crate::AccessProviders::new(
            Arc::new(Roster),
            Arc::new(Roster),
            switch.clone(),
        ))
        .secret_trust(trust_of(&root, opts.skew, kept.as_deref()))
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
    let mut tokens = BTreeMap::new();
    for person in PEOPLE {
        let token = issue_access_token_record(
            handles[0].clone(),
            person.to_owned(),
            Duration::from_secs(600),
            ai6::TimeLimit::UNBOUNDED,
        )
        .await
        .ok()
        .unwrap()
        .token;
        tokens.insert(person, token);
    }
    // A Station, on a handle of its own.
    let station_key = SigningKey::generate();
    let station = StationCertificate {
        certificate: Certificate::issue(
            &root,
            "station:worker",
            &station_key.public_key(),
            [Purpose::SecretPrompts].into_iter().collect(),
            1,
            (now() - 100.0, now() + 86_400.0),
        ),
        issuer: None,
    };
    let intruder_cert = StationCertificate {
        certificate: Certificate::issue(
            &root,
            "station:intruder",
            &SigningKey::generate().public_key(),
            [Purpose::SecretPrompts].into_iter().collect(),
            1,
            (now() - 100.0, now() + 86_400.0),
        ),
        issuer: None,
    };
    let relay_for = |name: &str, certificate: &StationCertificate, limits: SecretPromptLimits| {
        Arc::new(
            PromptRelay::builder(
                handles[2].clone(),
                Arc::new(trust_of(&root, opts.skew, kept.as_deref())),
                name,
                certificate.clone(),
            )
            .limits(limits)
            .build(),
        )
    };
    let relay_of = |limits: SecretPromptLimits| relay_for("worker", &station, limits);
    let intruder = relay_for("intruder", &intruder_cert, quick());
    let mut slow_limits = quick();
    slow_limits.poll = ai6::Seconds(Duration::from_secs(3));
    let (relay, slow) = (relay_of(quick()), relay_of(slow_limits));
    let [registry, _, _] = handles;
    Fleet {
        kind,
        registry,
        bases,
        tokens,
        signer,
        gateway,
        switch,
        relay,
        slow,
        intruder,
        intruder_cert,
        root,
        kept,
        _kept_dir: kept_dir,
        run,
        fence: opened.fence,
        servers,
        _directory: directory,
        _keep: None,
    }
}

/// A fleet over each Registry this build can reach: the file Registry, SQLite, and the PostgreSQL
/// server `AI6_TEST_POSTGRES_URL` names, if any.
async fn fleets(skew: f64) -> Vec<Fleet> {
    fleets_with(Opts::skew(skew)).await
}

async fn fleets_with(opts: Opts) -> Vec<Fleet> {
    let mut all = Vec::new();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().to_path_buf();
    all.push(
        fleet(
            "file",
            move || Arc::new(ai6::FileRegistry::open(&path)),
            opts,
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
            opts,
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
                opts,
                None,
            )
            .await
            .keeping(schema),
        );
    }
    all
}

fn message(text: &str) -> AcpMessage {
    AcpMessage::from_text(text).unwrap()
}

type Posted = std::thread::JoinHandle<Result<Option<AcpMessage>, RelayError>>;

/// What a Station's post came to, once it does.
async fn ended(post: Posted) -> Result<Option<AcpMessage>, RelayError> {
    tokio::task::spawn_blocking(move || post.join().unwrap())
        .await
        .unwrap()
}

impl Fleet {
    async fn call(
        &self,
        gateway: usize,
        who: &str,
        method: Method,
        path: &str,
        body: Option<&(impl Serialize + ?Sized)>,
    ) -> (StatusCode, String) {
        let mut request = reqwest::Client::new()
            .request(method, format!("{}{path}", self.bases[gateway]))
            .bearer_auth(&self.tokens[who]);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.unwrap();
        (response.status(), response.text().await.unwrap_or_default())
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        gateway: usize,
        who: &str,
        path: &str,
    ) -> T {
        let (status, text) = self
            .call(gateway, who, Method::GET, path, None::<&()>)
            .await;
        assert_eq!(status, StatusCode::OK, "{}: {path}: {text}", self.kind);
        serde_json::from_str(&text).unwrap()
    }

    /// The generation of the Run's claim now: 0 before the first.
    fn generation(&self) -> u64 {
        prompts::read_claim(self.registry.as_ref(), &self.run)
            .unwrap()
            .map_or(0, |held| held.value.generation)
    }

    fn prompts_path(&self, tail: &str) -> String {
        format!("/v1/user/runs/{}/secret-prompts{tail}", self.run)
    }

    async fn status_of_view(&self, gateway: usize, who: &str) -> StatusCode {
        self.call(
            gateway,
            who,
            Method::GET,
            &self.prompts_path(""),
            None::<&()>,
        )
        .await
        .0
    }

    async fn view(&self, gateway: usize, who: &str) -> PromptsView {
        self.get(gateway, who, &self.prompts_path("")).await
    }

    /// A device enrolled for `who` through the device route of gateway `gateway`.
    async fn device(&self, gateway: usize, who: &str) -> (PromptKey, DeviceChain) {
        let device = PromptKey::generate();
        let given: DeviceNonce = self
            .get(gateway, who, "/v1/user/secret-prompts/device")
            .await;
        let proof = device
            .sign(&device_proof_message(
                &given.nonce,
                who,
                &self.gateway,
                device.public_key(),
            ))
            .unwrap();
        let (status, text) = self
            .call(
                gateway,
                who,
                Method::POST,
                "/v1/user/secret-prompts/device",
                Some(&DeviceRequest {
                    nonce: given.nonce,
                    device: device.public_key().to_base64url(),
                    proof: url(&proof),
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{}: {text}", self.kind);
        (device, serde_json::from_str(&text).unwrap())
    }

    async fn claim(&self, gateway: usize, who: &str, chain: &DeviceChain) -> (StatusCode, String) {
        self.call(
            gateway,
            who,
            Method::POST,
            &self.prompts_path("/claim"),
            Some(&ClaimRequest::new(chain)),
        )
        .await
    }

    async fn claimed(&self, gateway: usize, who: &str) -> PromptKey {
        let (device, chain) = self.device(gateway, who).await;
        let (status, text) = self.claim(gateway, who, &chain).await;
        assert_eq!(status, StatusCode::OK, "{}: {text}", self.kind);
        device
    }

    async fn release(&self, gateway: usize, who: &str) -> StatusCode {
        self.call(
            gateway,
            who,
            Method::POST,
            &self.prompts_path("/release"),
            None::<&()>,
        )
        .await
        .0
    }

    async fn answer(
        &self,
        gateway: usize,
        who: &str,
        device: &PromptKey,
        request: &str,
        text: &str,
    ) -> StatusCode {
        self.answer_signing(gateway, who, device, request, (text, text))
            .await
    }

    /// Sends `sent`, signed as an answer saying `signed`.
    async fn answer_signing(
        &self,
        gateway: usize,
        who: &str,
        device: &PromptKey,
        request: &str,
        (sent, signed): (&str, &str),
    ) -> StatusCode {
        let signature = device
            .sign(&prompt_answer_message(
                &self.run,
                request,
                self.generation(),
                signed,
            ))
            .unwrap();
        self.call(
            gateway,
            who,
            Method::POST,
            &self.prompts_path(&format!("/{request}/answer")),
            Some(&AnswerRequest {
                answer: message(sent),
                signature: url(&signature),
            }),
        )
        .await
        .0
    }

    /// The Station posts `kind` and waits for its answer, on a thread of its own.
    fn post(&self, kind: PromptKind, wait: Duration) -> Posted {
        let (relay, run) = (self.relay.clone(), self.run.clone());
        std::thread::spawn(move || {
            relay.post(&run, kind, message(r#"{"schema":{"type":"object"}}"#), wait)
        })
    }

    /// The requests the Station has posted, once there are `count`.
    async fn waiting_for(&self, count: usize) -> Vec<(String, prompts::Prompt)> {
        for _ in 0..500 {
            let found = prompts::list_prompts(self.registry.as_ref(), &self.run, now()).unwrap();
            if found.len() >= count {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{}: {count} prompts were not posted", self.kind);
    }

    async fn waiting(&self) -> String {
        self.waiting_for(1).await.remove(0).0
    }

    fn end_run(&self) {
        self.registry
            .update_run(
                &self.run,
                "worker",
                self.fence,
                RunUpdate::default().status(RunStatus::Ended),
            )
            .unwrap();
    }

    fn audit(&self, action: &str) -> Vec<ai6::AuditRecord> {
        self.registry
            .list_audit(500)
            .unwrap()
            .into_iter()
            .filter(|row| row.action == action && row.target.starts_with(&self.run))
            .collect()
    }

    /// Whether `needle`, as written or as base64 of it, is in any record or audit row.
    fn holds(&self, needle: &str) -> bool {
        let encoded = [
            base64::engine::general_purpose::STANDARD.encode(needle),
            url(needle.as_bytes()),
            needle.to_owned(),
        ];
        let mut texts = Vec::new();
        for name in self.registry.sealed_names_with_prefix("").unwrap() {
            if let Ok(Some(record)) = self.registry.sealed_value(&name) {
                texts.push(serde_json::to_string(&record).unwrap());
                for copy in record.copies.values() {
                    let decoded = base64::engine::general_purpose::STANDARD
                        .decode(&copy.sealed)
                        .unwrap_or_default();
                    texts.push(String::from_utf8_lossy(&decoded).into_owned());
                }
            }
        }
        texts.push(format!("{:?}", self.registry.list_audit(500).unwrap()));
        texts
            .iter()
            .any(|text| encoded.iter().any(|needle| text.contains(needle.as_str())))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claimed_prompt_is_answered_through_another_gateway_and_no_secret_is_kept() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        // Enrolled at gateway 1, claimed at 0, read at 1, answered at 0: one claim in the Registry.
        let (device, chain) = fleet.device(1, "operator-007").await;
        let (status, text) = fleet.claim(0, "operator-007", &chain).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {text}");
        let view = fleet.view(1, "operator-007").await;
        let claim = view.claim.unwrap();
        assert!(claim.yours && claim.generation == 1 && claim.capability.request);
        assert!(!claim.capability.show);
        let posted = fleet.post(PromptKind::Request, Duration::from_secs(30));
        let request = fleet.waiting().await;
        let view = fleet.view(1, "operator-007").await;
        assert_eq!((view.pending, view.prompts.len()), (1, 1), "{kind}");
        assert_eq!(view.prompts[0].request_id, request);
        assert_eq!(view.prompts[0].kind, PromptKind::Request);
        // The device seals the value to the receiver's key and answers with the ciphertext only.
        let sealed: String = SECRET
            .bytes()
            .map(|byte| format!("{:02x}", byte ^ 0x5a))
            .collect();
        let text = format!(r#"{{"sealed":"{sealed}"}}"#);
        let status = fleet
            .answer(0, "operator-007", &device, &request, &text)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{kind}");
        let answered = ended(posted).await.unwrap().unwrap();
        assert_eq!(answered.as_str(), text, "{kind}");
        // Another answer to a prompt that is gone is refused.
        let again = fleet
            .answer(1, "operator-007", &device, &request, &text)
            .await;
        assert_eq!(again, StatusCode::NOT_FOUND, "{kind}");
        // Nothing of the stand-in secret is anywhere.
        assert!(!fleet.holds(SECRET), "{kind}");
        assert!(!fleet.holds(&url(SECRET.as_bytes())), "{kind}");
        let rows = fleet.audit("secret.answer");
        assert_eq!(rows.len(), 1, "{kind}: {rows:?}");
        assert_eq!(rows[0].actor, "operator-007");
        assert!(rows[0].target.contains(&request) && rows[0].target.ends_with("request"));
        // The search finds what is there: the claim record holds the device's key.
        assert!(fleet.holds(&chain.certificate.device), "{kind}");
        assert_eq!(fleet.audit("secret.claim").len(), 1, "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_with_neither_action_can_neither_list_nor_claim() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        // A certificate that names the viewer, as a gateway would sign it for someone who may ask
        // for none: the claim is refused for the viewer's actions, not for the name.
        let chain = fleet
            .signer
            .certify_device(
                "viewer-007",
                PromptKey::generate().public_key(),
                1,
                (now() - 1.0, now() + 600.0),
            )
            .unwrap();
        for gateway in [0, 1] {
            let (status, _) = fleet
                .call(
                    gateway,
                    "viewer-007",
                    Method::GET,
                    "/v1/user/secret-prompts",
                    None::<&()>,
                )
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
            assert_eq!(
                fleet.status_of_view(gateway, "viewer-007").await,
                StatusCode::FORBIDDEN,
                "{kind}"
            );
            let (status, _) = fleet.claim(gateway, "viewer-007", &chain).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
        }
        assert!(fleet.audit("secret.claim").is_empty(), "{kind}");
        assert!(
            prompts::read_claim(fleet.registry.as_ref(), &fleet.run)
                .unwrap()
                .is_none(),
            "{kind}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_needs_a_device_certificate_that_names_the_signed_in_person() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let (_, operator_chain) = fleet.device(0, "operator-007").await;
        // Another person's certificate, presented by a person who holds the action.
        let (status, text) = fleet.claim(1, "operator-008", &operator_chain).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
        assert!(text.contains("another person"), "{kind}: {text}");
        // A chain that is none.
        let (status, _) = fleet
            .call(
                0,
                "operator-007",
                Method::POST,
                &fleet.prompts_path("/claim"),
                Some(&serde_json::json!({ "chain": { "certificate": 1 } })),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{kind}");
        // A certificate altered to name the caller no longer verifies.
        let mut forged = operator_chain.clone();
        forged.certificate.person = "operator-008".to_owned();
        let (status, text) = fleet.claim(0, "operator-008", &forged).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
        assert!(text.contains("refused"), "{kind}: {text}");
        assert!(
            prompts::read_claim(fleet.registry.as_ref(), &fleet.run)
                .unwrap()
                .is_none(),
            "{kind}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn another_devices_answer_is_refused_and_a_takeover_ends_the_claim_and_is_audited() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let first = fleet.claimed(0, "operator-007").await;
        let posted = fleet.post(PromptKind::Request, Duration::from_secs(30));
        let request = fleet.waiting().await;
        // B holds the action, has a device and is no claimant: refused, and the prompt waits.
        let (second, second_chain) = fleet.device(1, "operator-008").await;
        let status = fleet
            .answer(1, "operator-008", &second, &request, r#"{"sealed":"b"}"#)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
        // The claimant's name with B's device does not hold either.
        let status = fleet
            .answer(1, "operator-007", &second, &request, r#"{"sealed":"b"}"#)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
        assert_eq!(
            fleet.view(0, "operator-007").await.prompts.len(),
            1,
            "{kind}"
        );
        // B is shown no prompt, only who holds them.
        let seen_by_b = fleet.view(0, "operator-008").await;
        assert!(
            seen_by_b.prompts.is_empty() && seen_by_b.pending == 1,
            "{kind}"
        );
        assert!(!seen_by_b.claim.unwrap().yours);
        // B takes the Run over, which needs secret.provide: the generation goes up, the prompt of
        // the first claim goes with it.
        let (status, text) = fleet.claim(1, "operator-008", &second_chain).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {text}");
        let view = fleet.view(0, "operator-008").await;
        assert_eq!(view.generation, 2, "{kind}");
        assert!(view.claim.unwrap().yours && view.prompts.is_empty());
        assert!(
            matches!(ended(posted).await, Err(RelayError::ClaimEnded)),
            "{kind}"
        );
        let takeover = fleet.audit("secret.takeover");
        assert_eq!(takeover.len(), 1, "{kind}: {takeover:?}");
        assert_eq!(takeover[0].actor, "operator-008");
        assert!(
            takeover[0].target.contains("operator-007"),
            "{}",
            takeover[0].target
        );
        // A's old claim is dead: A may not answer and sees B hold the Run.
        let status = fleet
            .answer(0, "operator-007", &first, &request, r#"{"sealed":"a"}"#)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
        assert!(!fleet.view(1, "operator-007").await.claim.unwrap().yours);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_takeover_needs_secret_provide() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        fleet.claimed(0, "operator-007").await;
        let (_, chain) = fleet.device(1, "ortiz-007").await;
        // Ortiz holds both here, so take away the right to provide: a revealer cannot take over.
        fleet.switch.deny("ortiz-007", "secret.provide");
        let (status, text) = fleet.claim(1, "ortiz-007", &chain).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind}: {text}");
        assert!(text.contains("secret.provide"), "{kind}: {text}");
        assert!(
            fleet.view(0, "operator-007").await.claim.unwrap().yours,
            "{kind}"
        );
        assert!(fleet.audit("secret.takeover").is_empty(), "{kind}");
        // With no claim in the way, a revealer claims, with the capability to be shown only.
        fleet.release(0, "operator-007").await;
        let (status, text) = fleet.claim(1, "ortiz-007", &chain).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {text}");
        let capability = fleet.view(0, "ortiz-007").await.claim.unwrap().capability;
        assert!(!capability.request && capability.show, "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_ends_a_claim_for_the_claimant_or_a_manager_only() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        // No claim: nothing to release.
        assert_eq!(
            fleet.release(0, "operator-007").await,
            StatusCode::CONFLICT,
            "{kind}"
        );
        fleet.claimed(0, "operator-007").await;
        let posted = fleet.post(PromptKind::Request, Duration::from_secs(30));
        fleet.waiting().await;
        assert_eq!(
            fleet.release(1, "operator-008").await,
            StatusCode::FORBIDDEN,
            "{kind}"
        );
        assert_eq!(
            fleet.release(1, "viewer-007").await,
            StatusCode::FORBIDDEN,
            "{kind}"
        );
        assert!(
            fleet.view(0, "operator-007").await.claim.is_some(),
            "{kind}"
        );
        assert_eq!(
            fleet.release(1, "operator-007").await,
            StatusCode::OK,
            "{kind}"
        );
        let view = fleet.view(0, "operator-007").await;
        assert!(
            view.claim.is_none() && view.generation == 2 && view.pending == 0,
            "{kind}"
        );
        assert!(matches!(ended(posted).await, Err(RelayError::ClaimEnded)));
        // A person with access.manage ends another's claim.
        fleet.claimed(0, "operator-008").await;
        assert_eq!(
            fleet.release(0, "admin-007").await,
            StatusCode::OK,
            "{kind}"
        );
        assert!(
            fleet.view(1, "operator-008").await.claim.is_none(),
            "{kind}"
        );
        assert_eq!(fleet.audit("secret.release").len(), 2, "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_device_certificate_ends_the_claim_at_the_next_read() {
    // No clock skew, so a certificate of two seconds runs out in two.
    for fleet in fleets(0.0).await {
        let kind = fleet.kind;
        let device = PromptKey::generate();
        let chain = fleet
            .signer
            .certify_device(
                "operator-007",
                device.public_key(),
                1,
                (now() - 1.0, now() + 2.0),
            )
            .unwrap();
        let (status, text) = fleet.claim(0, "operator-007", &chain).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {text}");
        assert!(
            fleet.view(1, "operator-007").await.claim.is_some(),
            "{kind}"
        );
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        let view = fleet.view(1, "operator-007").await;
        assert!(view.claim.is_none(), "{kind}");
        assert_eq!(view.generation, 2, "{kind}");
        // The claimant is told, and the end is audited once, whichever gateway read it first.
        assert_eq!(view.ended.unwrap().reason, ClaimEnd::Expired, "{kind}");
        fleet.view(0, "operator-007").await;
        let rows = fleet.audit("secret.lapse");
        assert_eq!(rows.len(), 1, "{kind}: {rows:?}");
        assert!(rows[0].target.contains("operator-007"), "{kind}");
        // Nor may it answer.
        let status = fleet
            .answer(0, "operator-007", &device, "any-request", "{}")
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_is_wanted_until_someone_claims_it() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let asked = message(r#"{"asked":"a key"}"#);
        let relay = fleet.relay.clone();
        let (run, text) = (fleet.run.clone(), asked.clone());
        tokio::task::spawn_blocking(move || relay.wanted(&run, text))
            .await
            .unwrap()
            .unwrap();
        let listed: Vec<WantedRun> = fleet
            .get(1, "operator-007", "/v1/user/secret-prompts")
            .await;
        assert_eq!(listed.len(), 1, "{kind}");
        assert_eq!(listed[0].run_id, fleet.run);
        assert_eq!(listed[0].operation, "G");
        let view = fleet.view(0, "operator-008").await;
        assert_eq!(view.wanted.unwrap().message, asked, "{kind}");
        fleet.claimed(0, "operator-007").await;
        let listed: Vec<WantedRun> = fleet
            .get(1, "operator-007", "/v1/user/secret-prompts")
            .await;
        assert!(listed.is_empty(), "{kind}");
        assert!(
            fleet.view(1, "operator-008").await.wanted.is_none(),
            "{kind}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_actions_are_checked_again_at_each_answer_and_each_show_delivery() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        // Ortiz holds both actions and claims.
        let device = fleet.claimed(0, "ortiz-007").await;
        let capability = fleet.view(0, "ortiz-007").await.claim.unwrap().capability;
        assert!(capability.request && capability.show, "{kind}");
        let delivery = fleet.post(PromptKind::ShowDeliver, Duration::from_secs(30));
        let request_post = fleet.post(PromptKind::Request, Duration::from_secs(30));
        let ids = fleet.waiting_for(2).await;
        let of = |wanted: PromptKind| {
            ids.iter()
                .find(|(_, prompt)| prompt.kind == wanted)
                .unwrap()
                .0
                .clone()
        };
        let (deliver_id, request_id) = (of(PromptKind::ShowDeliver), of(PromptKind::Request));
        assert_eq!(fleet.view(0, "ortiz-007").await.prompts.len(), 2, "{kind}");
        // The right to be shown goes: the delivery is no longer read out, and not answered.
        fleet.switch.deny("ortiz-007", "secret.reveal");
        let view = fleet.view(1, "ortiz-007").await;
        assert_eq!(view.pending, 2, "{kind}");
        assert_eq!(view.prompts.len(), 1, "{kind}");
        assert_eq!(view.prompts[0].kind, PromptKind::Request);
        assert!(!view.claim.unwrap().capability.show);
        assert_eq!(
            fleet
                .answer(1, "ortiz-007", &device, &deliver_id, "{}")
                .await,
            StatusCode::FORBIDDEN,
            "{kind}"
        );
        // The right to provide goes as well: nothing is answered, the claim ends, the prompts go.
        fleet.switch.deny("ortiz-007", "secret.provide");
        assert_eq!(
            fleet
                .answer(0, "ortiz-007", &device, &request_id, "{}")
                .await,
            StatusCode::FORBIDDEN,
            "{kind}"
        );
        assert!(
            fleet.view(0, "operator-007").await.claim.is_none(),
            "{kind}"
        );
        for post in [delivery, request_post] {
            let result = ended(post).await;
            assert!(
                matches!(result, Err(RelayError::ClaimEnded)),
                "{kind}: {result:?}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_is_bound_to_its_text_and_stays_pending_when_refused() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let device = fleet.claimed(0, "operator-007").await;
        let posted = fleet.post(PromptKind::Request, Duration::from_secs(30));
        let request = fleet.waiting().await;
        // Signed for one text and sent with another.
        let status = fleet
            .answer_signing(
                0,
                "operator-007",
                &device,
                &request,
                (r#"{"sealed":"x"}"#, r#"{"sealed":"y"}"#),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind}");
        assert_eq!(
            fleet.view(0, "operator-007").await.prompts.len(),
            1,
            "{kind}"
        );
        // A request that does not exist, and a name that would run into the Run's own records.
        for name in ["no-such-request", "claim", "wanted"] {
            assert_eq!(
                fleet.answer(0, "operator-007", &device, name, "{}").await,
                StatusCode::NOT_FOUND,
                "{kind}: {name}"
            );
        }
        assert_eq!(
            fleet
                .answer(0, "operator-007", &device, &request, "{}")
                .await,
            StatusCode::NO_CONTENT,
            "{kind}"
        );
        assert_eq!(
            ended(posted).await.unwrap().unwrap().as_str(),
            "{}",
            "{kind}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_past_the_limit_is_refused_and_a_run_that_ended_has_nothing() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let device = fleet.claimed(0, "operator-007").await;
        let posted = fleet.post(PromptKind::Request, Duration::from_secs(30));
        let request = fleet.waiting().await;
        let big = format!(r#"{{"sealed":"{}"}}"#, "x".repeat(81 * 1024));
        assert_eq!(
            fleet
                .answer(0, "operator-007", &device, &request, &big)
                .await,
            StatusCode::PAYLOAD_TOO_LARGE,
            "{kind}"
        );
        fleet.end_run();
        assert!(
            matches!(ended(posted).await, Err(RelayError::RunEnded)),
            "{kind}"
        );
        // The Run's records went with it, and a read of them says why there are none.
        assert_eq!(
            fleet.status_of_view(1, "operator-007").await,
            StatusCode::CONFLICT,
            "{kind}"
        );
        assert!(
            fleet
                .registry
                .sealed_names_with_prefix(prompts::PREFIX)
                .unwrap()
                .is_empty(),
            "{kind}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn while_a_prompt_and_its_answer_wait_the_registry_holds_the_ciphertext_and_no_secret() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let device = fleet.claimed(0, "operator-007").await;
        let (slow, run) = (fleet.slow.clone(), fleet.run.clone());
        let posted = std::thread::spawn(move || {
            slow.post(
                &run,
                PromptKind::Request,
                message(r#"{"schema":{"type":"object"}}"#),
                Duration::from_secs(30),
            )
        });
        let request = fleet.waiting().await;
        // The device seals the value and answers with the ciphertext only.
        let sealed: String = SECRET
            .bytes()
            .map(|byte| format!("{:02x}", byte ^ 0x5a))
            .collect();
        let text = format!(r#"{{"sealed":"{sealed}"}}"#);
        assert_eq!(
            fleet
                .answer(1, "operator-007", &device, &request, &text)
                .await,
            StatusCode::NO_CONTENT,
            "{kind}"
        );
        // The answer and its prompt are in the Registry now, and the search finds the ciphertext.
        assert!(
            prompts::read_answer(fleet.registry.as_ref(), &fleet.run, &request)
                .unwrap()
                .is_some(),
            "{kind}"
        );
        assert!(
            fleet.holds(&sealed),
            "{kind}: the search finds what is there"
        );
        assert!(!fleet.holds(SECRET), "{kind}");
        assert!(!fleet.holds(&url(SECRET.as_bytes())), "{kind}");
        let answered = ended(posted).await.unwrap().unwrap();
        assert_eq!(answered.as_str(), text, "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_another_station_posted_is_neither_shown_nor_answered() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let device = fleet.claimed(0, "operator-007").await;
        // A Station that does not hold the Run posts into it, as itself.
        let (intruder, run) = (fleet.intruder.clone(), fleet.run.clone());
        let posted = std::thread::spawn(move || {
            intruder.post(
                &run,
                PromptKind::Request,
                message("{}"),
                Duration::from_secs(3),
            )
        });
        let foreign = fleet.waiting().await;
        // And a prompt that names the Run's Station but carries the other Station's certificate.
        let forged = "forged-request";
        prompts::store_prompt(
            fleet.registry.as_ref(),
            &fleet.run,
            forged,
            &prompts::Prompt {
                kind: PromptKind::Request,
                station: "worker".to_owned(),
                certificate: fleet.intruder_cert.clone(),
                message: message("{}"),
                generation: 1,
                posted: now(),
                until: now() + 60.0,
            },
            now(),
        )
        .unwrap();
        let view = fleet.view(1, "operator-007").await;
        assert_eq!((view.pending, view.prompts.len()), (0, 0), "{kind}");
        for request in [foreign.as_str(), forged] {
            assert_eq!(
                fleet
                    .answer(0, "operator-007", &device, request, "{}")
                    .await,
                StatusCode::NOT_FOUND,
                "{kind}"
            );
            assert!(
                prompts::read_answer(fleet.registry.as_ref(), &fleet.run, request)
                    .unwrap()
                    .is_none(),
                "{kind}"
            );
        }
        // The Run's own Station is shown, and answered.
        let own = fleet.post(PromptKind::Request, Duration::from_secs(20));
        let mut shown = Vec::new();
        for _ in 0..300 {
            shown = fleet.view(0, "operator-007").await.prompts;
            if !shown.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(shown.len(), 1, "{kind}");
        assert_eq!(shown[0].station, "worker");
        let request = shown[0].request_id.clone();
        assert_eq!(
            fleet
                .answer(0, "operator-007", &device, &request, "{}")
                .await,
            StatusCode::NO_CONTENT,
            "{kind}"
        );
        assert!(ended(own).await.unwrap().is_some(), "{kind}");
        assert!(ended(posted).await.unwrap().is_none(), "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gateway_that_cannot_check_a_certificate_ends_no_claim_and_changes_nothing() {
    for fleet in fleets_with(Opts {
        kept: true,
        ..Opts::skew(60.0)
    })
    .await
    {
        let kind = fleet.kind;
        fleet.claimed(0, "operator-007").await;
        let (_, ortiz_chain) = fleet.device(1, "ortiz-007").await;
        // The file the revocations are kept in becomes a directory, so reading them fails.
        let kept = fleet.kept.clone().unwrap();
        std::fs::create_dir_all(&kept).unwrap();
        // Each new revocation is one the Trust must write down before it goes on, so each of the
        // reads below meets the failure (a Trust that has written one down once does not again).
        let mut n = 0;
        let mut poison = || {
            n += 1;
            publish_revocation(
                fleet.registry.as_ref(),
                &Revocation::issue(&fleet.root, &format!("device:sha256:other-{n}"), 0, now()),
                "root",
                now(),
            )
            .unwrap();
        };
        for gateway in [0, 1] {
            poison();
            assert_eq!(
                fleet.status_of_view(gateway, "operator-007").await,
                StatusCode::SERVICE_UNAVAILABLE,
                "{kind}"
            );
        }
        // A revealer who may not take over is refused, and the claim is not theirs.
        fleet.switch.deny("ortiz-007", "secret.provide");
        poison();
        let (status, _) = fleet.claim(1, "ortiz-007", &ortiz_chain).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{kind}");
        // The Station says it could not check, and ends nothing either.
        poison();
        assert!(fleet.relay.claim(&fleet.run).is_err(), "{kind}");
        let held = prompts::read_claim(fleet.registry.as_ref(), &fleet.run)
            .unwrap()
            .unwrap();
        assert_eq!(held.value.generation, 1, "{kind}");
        assert_eq!(held.value.holder.unwrap().person, "operator-007", "{kind}");
        assert!(fleet.audit("secret.lapse").is_empty(), "{kind}");
        // Once it can check again the same claim stands.
        std::fs::remove_dir_all(&kept).unwrap();
        let view = fleet.view(0, "operator-007").await;
        assert!(view.claim.unwrap().yours && view.generation == 1, "{kind}");
        assert!(fleet.relay.claim(&fleet.run).unwrap().is_some(), "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gateway_with_no_root_pinned_or_the_wrong_one_says_which() {
    let fleet = fleets(60.0).await.remove(0);
    let chain = fleet
        .signer
        .certify_device(
            "operator-007",
            PromptKey::generate().public_key(),
            1,
            (now() - 1.0, now() + 600.0),
        )
        .unwrap();
    let blind = check_chain(&Trust::default(), fleet.registry.as_ref(), &chain, now());
    assert!(
        matches!(blind, Err(ChainError::Unavailable(_))),
        "{blind:?}"
    );
    let other = trust_of(&SigningKey::generate(), 60.0, None);
    let wrong = check_chain(&other, fleet.registry.as_ref(), &chain, now());
    assert!(matches!(wrong, Err(ChainError::Refused(_))), "{wrong:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claimants_reads_are_recorded_at_most_every_seen_every() {
    for fleet in fleets_with(Opts {
        seen_every: Some(1),
        ..Opts::skew(60.0)
    })
    .await
    {
        let kind = fleet.kind;
        fleet.claimed(0, "operator-007").await;
        let revision = || {
            prompts::read_claim(fleet.registry.as_ref(), &fleet.run)
                .unwrap()
                .unwrap()
                .revision
        };
        let first = revision();
        fleet.view(0, "operator-007").await;
        fleet.view(1, "operator-007").await;
        assert_eq!(revision(), first, "{kind}: two quick reads wrote");
        tokio::time::sleep(Duration::from_millis(1_300)).await;
        let view = fleet.view(0, "operator-007").await;
        assert!(
            revision() > first,
            "{kind}: a read after the interval is recorded"
        );
        assert!(view.claim.unwrap().seen > now() - 5.0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_end_of_a_claim_is_audited_and_the_claimant_is_told_how() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        fleet.claimed(0, "operator-007").await;
        fleet.claimed(1, "operator-008").await;
        // The one displaced is told at their next read; the one who took over is told nothing.
        let ended = fleet.view(0, "operator-007").await.ended.unwrap();
        assert_eq!(ended.reason, ClaimEnd::TakenOver, "{kind}");
        assert_eq!(ended.by.as_deref(), Some("operator-008"), "{kind}");
        assert!(
            fleet.view(0, "operator-008").await.ended.is_none(),
            "{kind}"
        );
        // A manager releases the second; they are told by whom.
        assert_eq!(
            fleet.release(0, "admin-007").await,
            StatusCode::OK,
            "{kind}"
        );
        let ended = fleet.view(1, "operator-008").await.ended.unwrap();
        assert_eq!(ended.reason, ClaimEnd::Released, "{kind}");
        assert_eq!(ended.by.as_deref(), Some("admin-007"), "{kind}");
        assert_eq!(fleet.audit("secret.release").len(), 1, "{kind}");
        // A claimant who loses the actions they claimed with loses the claim, audited.
        fleet.claimed(0, "ortiz-007").await;
        fleet.switch.deny("ortiz-007", "secret.provide");
        fleet.switch.deny("ortiz-007", "secret.reveal");
        assert_eq!(
            fleet.status_of_view(1, "ortiz-007").await,
            StatusCode::FORBIDDEN,
            "{kind}"
        );
        let rows = fleet.audit("secret.rights_lost");
        assert_eq!(rows.len(), 1, "{kind}: {rows:?}");
        assert!(rows[0].target.contains("ortiz-007"), "{kind}");
        let held = prompts::read_claim(fleet.registry.as_ref(), &fleet.run)
            .unwrap()
            .unwrap();
        assert!(held.value.holder.is_none(), "{kind}");
        assert_eq!(
            held.value.ended.unwrap().reason,
            ClaimEnd::RightsLost,
            "{kind}"
        );
        assert_eq!(fleet.audit("secret.takeover").len(), 1, "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_whose_signature_does_not_hold_is_replaced_by_the_real_one() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let device = fleet.claimed(0, "operator-007").await;
        let (slow, run) = (fleet.slow.clone(), fleet.run.clone());
        let posted = std::thread::spawn(move || {
            slow.post(
                &run,
                PromptKind::Request,
                message("{}"),
                Duration::from_secs(30),
            )
        });
        let request = fleet.waiting().await;
        // A writer of the Registry puts an answer in the real one's place.
        let forged_text = r#"{"sealed":"forged"}"#;
        let forger = PromptKey::generate();
        let forged = prompts::Answer {
            answer: message(forged_text),
            generation: 1,
            signature: url(&forger
                .sign(&prompt_answer_message(&fleet.run, &request, 1, forged_text))
                .unwrap()),
            answered: now(),
        };
        prompts::store_answer(
            fleet.registry.as_ref(),
            &fleet.run,
            &request,
            &forged,
            ("intruder", now()),
            &|_| false,
        )
        .unwrap();
        let genuine = r#"{"sealed":"genuine"}"#;
        assert_eq!(
            fleet
                .answer(1, "operator-007", &device, &request, genuine)
                .await,
            StatusCode::NO_CONTENT,
            "{kind}"
        );
        let kept = prompts::read_answer(fleet.registry.as_ref(), &fleet.run, &request)
            .unwrap()
            .unwrap();
        assert_eq!(kept.answer.as_str(), genuine, "{kind}");
        // One that holds stands: a second answer is refused.
        assert_eq!(
            fleet
                .answer(0, "operator-007", &device, &request, genuine)
                .await,
            StatusCode::CONFLICT,
            "{kind}"
        );
        assert_eq!(
            ended(posted).await.unwrap().unwrap().as_str(),
            genuine,
            "{kind}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_with_no_rights_is_told_the_same_of_a_run_that_exists_or_not() {
    for fleet in fleets(60.0).await {
        let kind = fleet.kind;
        let missing = "/v1/user/runs/no-such-run/secret-prompts";
        let chain = fleet
            .signer
            .certify_device(
                "viewer-007",
                PromptKey::generate().public_key(),
                1,
                (now() - 1.0, now() + 600.0),
            )
            .unwrap();
        let there = fleet.prompts_path("");
        for (method, tail, body) in [
            (Method::GET, "", None),
            (Method::POST, "/claim", Some(ClaimRequest::new(&chain))),
            (Method::POST, "/release", None),
        ] {
            let of = |path: String| {
                let (method, body) = (method.clone(), body.clone());
                let fleet = &fleet;
                async move {
                    fleet
                        .call(0, "viewer-007", method, &path, body.as_ref())
                        .await
                }
            };
            let real = of(format!("{there}{tail}")).await;
            let none = of(format!("{missing}{tail}")).await;
            assert_eq!(real.0, StatusCode::FORBIDDEN, "{kind}: {tail}");
            assert_eq!(real, none, "{kind}: {tail}");
        }
        // A person who holds an action somewhere is told the Run is not there.
        let (status, _) = fleet
            .call(0, "operator-007", Method::GET, missing, None::<&()>)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{kind}");
        // And after it ended: the one with rights hears so, the one without hears nothing more.
        fleet.end_run();
        assert_eq!(
            fleet.status_of_view(0, "operator-007").await,
            StatusCode::CONFLICT,
            "{kind}"
        );
        assert_eq!(
            fleet.status_of_view(0, "viewer-007").await,
            StatusCode::FORBIDDEN,
            "{kind}"
        );
    }
}
