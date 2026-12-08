use super::*;
use crate::tests::{Leaving, test_limits};
use ai6::FileRegistry;
use ai6_diptel::{FrameReceiver, IncomingFrame};
use cabuya::auth::Identity;
use cabuya::mux::{Mux, StreamEnd};
use coqui_transport_web::websocket::{Dialer, Frames};
use coqui_transport_web::{Dialer as _, Kind};
use serde_json::{Value, json};

const ORIGIN_URL: &str = "https://localhost";
const PATH: &str = "/v1/socket/browser/link";
const STATION: &str = "test-station-channel-token-long-enough";
const WAIT: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "multi_thread")]
async fn browser_link_pair_authorize_resume_and_revoke_on_file() {
    let root = tempfile::tempdir().unwrap();
    exercise(Arc::new(FileRegistry::open(root.path())), root.path()).await;
}

#[cfg(feature = "cli")]
#[tokio::test(flavor = "multi_thread")]
async fn browser_link_pair_authorize_resume_and_revoke_on_sqlite() {
    let root = tempfile::tempdir().unwrap();
    let path = format!("sqlite:{}", root.path().join("registry.db").display());
    exercise(
        Arc::new(ai6::SqlRegistry::open(&path).unwrap()),
        root.path(),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_link_webtransport_requires_opt_in_and_carries_diptel() {
    use coqui_transport_web::{CertificatePin, webtransport};
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir().unwrap();
    let registry = Arc::new(FileRegistry::open(root.path()));
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(vec!["localhost".into()]).unwrap();
    params.not_before = time::OffsetDateTime::now_utc() - time::Duration::minutes(1);
    params.not_after = params.not_before + time::Duration::days(1);
    let certificate = params.self_signed(&key).unwrap();
    let pin = CertificatePin::from_bytes(Sha256::digest(certificate.der()).into());
    let tls = Arc::new(
        crate::tls_server_config(certificate.pem().as_bytes(), key.serialize_pem().as_bytes())
            .unwrap(),
    );
    let address = "127.0.0.1:0".parse().unwrap();
    let default = application(registry.clone(), root.path(), false);
    assert!(
        default
            .start_browser_webtransport(address, tls.clone())
            .is_err()
    );
    let gateway = application(registry.clone(), root.path(), true);
    publish(&gateway, "G", "allowed").await;
    let listener = gateway.start_browser_webtransport(address, tls).unwrap();
    let expected = gateway
        .browser_links
        .as_ref()
        .unwrap()
        .proof
        .peer_id()
        .to_string();
    let peer = Identity::generate(Method::Noise).unwrap();
    let sign_in = Uuid::new_v4().to_string();
    let now = unix_timestamp().unwrap_or_else(|_| panic!("test clock is unavailable"));
    registry
        .store_access_token(
            &AccessTokenRecord::try_new(
                &sign_in,
                access_token_digest(&new_secret()),
                "alice-id",
                now,
                now + 60.0,
                None,
            )
            .unwrap(),
        )
        .unwrap();
    assert!(
        registry
            .pair_browser_key(&sign_in, &peer.peer_id().to_string(), 1)
            .unwrap()
            .is_some()
    );
    tokio::task::spawn_blocking(move || {
        let address = listener.local_addr();
        let channel = webtransport::Dialer::builder(vec![pin])
            .build()
            .unwrap()
            .dial(
                Kind::WebTransport,
                &format!("https://{address}{PATH}").parse().unwrap(),
                WAIT,
            )
            .unwrap();
        let proof = sealed(&channel, peer, &expected, &sign_in);
        assert_eq!(proof.receive(Some(WAIT)).unwrap().unwrap(), b"ok");
        Mux::run(
            &proof,
            Side::Dialed,
            cabuya::mux::Limits::default(),
            None,
            |mux| {
                let run = terminal(mux, "allowed", 1, false);
                assert_terminal_output(&run);
            },
        );
        proof.close();
    })
    .await
    .unwrap();
}

fn application(registry: Arc<dyn RegistryBackend>, root: &Path, webtransport: bool) -> Gateway {
    application_with(registry, root, webtransport, |_| {})
}

fn application_with(
    registry: Arc<dyn RegistryBackend>,
    root: &Path,
    webtransport: bool,
    tweak: impl FnOnce(&mut ai6::UnexLimits),
) -> Gateway {
    let mut unex = ai6::UnexLimits::default();
    unex.attach.recheck_every = ai6::Seconds(Duration::from_millis(50));
    tweak(&mut unex);
    let config = GatewayConfig::new(ORIGIN_URL, STATION, test_limits(), WAIT, WAIT)
        .unwrap()
        .unex_limits(unex);
    let directory = Arc::new(Leaving {
        gone: Arc::default(),
    });
    let roles = ai6::access_from_text(
        ai6::bootstrap::format::Format::Toml,
        r#"
        [role.viewer]
        actions = ["run.read"]

        [role.input_only]
        actions = ["run.input"]

        [[rule]]
        subject = "person:alice-id"
        scope = "operation:G"
        role = "viewer"

        [[rule]]
        subject = "person:alice-id"
        scope = "operation:InputOnly"
        role = "input_only"
        "#,
        ai6::Limit::UNBOUNDED,
    )
    .unwrap();
    Gateway::with_registry(config, registry)
        .access_providers(AccessProviders::new(
            directory.clone(),
            directory,
            Arc::new(roles),
        ))
        .assistant_config(AssistantConfig::default())
        .browser_links(&root.join("gateway-key"), webtransport)
        .unwrap()
}

/// A gateway that counts a link's address from `x-forwarded-for`, as one behind a proxy does.
fn behind_proxy(gateway: Gateway) -> Gateway {
    gateway.set_login_limits(&crate::login_limit::LoginLimits {
        address_header: Some(HeaderName::from_static("x-forwarded-for")),
        ..Default::default()
    });
    gateway
}

async fn listen(gateway: Gateway) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            gateway
                .router()
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (address, server)
}

async fn publish(gateway: &Gateway, operation: &str, name: &str) {
    let run = RunId::new(name).unwrap();
    gateway
        .register_run(
            STATION,
            OperationId::new(operation).unwrap(),
            MissionId::new("mission").unwrap(),
            run.clone(),
        )
        .await
        .unwrap();
    for (sequence, bytes) in [(1, b"old".as_slice()), (2, b"missed".as_slice())] {
        gateway
            .publish_terminal_output(STATION, run.clone(), sequence, bytes.to_vec())
            .await
            .unwrap();
    }
}

fn ws(address: SocketAddr) -> coqui_transport_web::websocket::Channel {
    dial_from(address, None).unwrap()
}

/// Dials the link as a client the proxy says is at `client`.
fn dial_from(
    address: SocketAddr,
    client: Option<&str>,
) -> Result<coqui_transport_web::websocket::Channel, Failure> {
    let mut headers = vec![
        ("origin".into(), ORIGIN_URL.into()),
        ("x-forwarded-proto".into(), "https".into()),
    ];
    if let Some(client) = client {
        headers.push(("x-forwarded-for".into(), client.into()));
    }
    Dialer::builder()
        .frames(Frames::Binary)
        .headers(headers)
        .build()
        .unwrap()
        .dial(
            Kind::WebSocket,
            &format!("ws://{address}{PATH}").parse().unwrap(),
            WAIT,
        )
}

fn sealed<'a, C: Channel>(
    channel: &'a C,
    identity: Identity,
    expected: &str,
    sign_in: &str,
) -> Sealed<'a, C> {
    let proof = Proof::builder(identity)
        .responders(Trust::pinned([expected.parse().unwrap()]))
        .build()
        .unwrap();
    let established = auth::prove_out(&proof, channel, WAIT, mux_record_bytes()).unwrap();
    let sealed = Sealed::new(channel, established.session);
    sealed.send(sign_in.as_bytes()).unwrap();
    sealed
}

fn terminal<'c, C: Channel>(
    mux: &Mux<'c, C>,
    run: &str,
    after: u64,
    write: bool,
) -> cabuya::mux::Stream<'c, C> {
    let open = json!({"run_id": run, "after": after, "write": write});
    mux.open_with(DIPTEL, &serde_json::to_vec(&open).unwrap())
        .unwrap()
}

async fn exercise(registry: Arc<dyn RegistryBackend>, root: &Path) {
    let gateway = application(registry.clone(), root, false);
    publish(&gateway, "G", "allowed").await;
    publish(&gateway, "Closed", "forbidden").await;
    publish(&gateway, "InputOnly", "input-only").await;
    let (address, server) = listen(gateway.clone()).await;
    let base = format!("http://{address}");
    let client = reqwest::Client::new();
    let post = |path: &str| {
        client
            .post(format!("{base}{path}"))
            .header(ORIGIN, ORIGIN_URL)
            .header("x-forwarded-proto", "https")
    };
    let login = post("/v1/auth/login")
        .json(&json!({"name":"alice","secret":"right"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::CREATED);
    let cookie = cookie_of(&login);
    let token = login.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let identity = Identity::generate(Method::Noise).unwrap();
    let pairing =
        || post("/v1/auth/link-keys").json(&json!({"peer":identity.peer_id().to_string()}));
    assert_eq!(
        pairing().send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let paired = pairing()
        .bearer_auth(&token)
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), StatusCode::OK);
    let paired = paired.json::<Value>().await.unwrap();
    let sign_in = paired["sign_in"].as_str().unwrap().to_owned();
    let expected = paired["peer"].as_str().unwrap().to_owned();
    assert_eq!(paired["webtransport"], false);
    assert!(
        registry
            .login_by_id(&sign_in)
            .unwrap()
            .unwrap()
            .has_browser_key(&identity.peer_id().to_string())
    );
    assert_eq!(
        pairing()
            .bearer_auth(&token)
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Recreate the gateway from the same key and Registry. The Station republishes these frames.
    server.abort();
    let gateway = application(registry, root, false);
    publish(&gateway, "G", "allowed").await;
    publish(&gateway, "Closed", "forbidden").await;
    publish(&gateway, "InputOnly", "input-only").await;
    let (address, server) = listen(gateway).await;
    let (peer, who, key, bearer) = (
        expected.clone(),
        sign_in.clone(),
        identity.clone(),
        token.clone(),
    );
    tokio::task::spawn_blocking(move || {
        let stranger = ws(address);
        let unpaired = sealed(
            &stranger,
            Identity::generate(Method::Noise).unwrap(),
            &peer,
            &who,
        );
        assert!(
            !matches!(unpaired.receive(Some(WAIT)), Ok(Some(_))),
            "an unpaired key must be refused"
        );

        let channel = ws(address);
        let sealed = sealed(&channel, key, &peer, &who);
        assert_eq!(sealed.receive(Some(WAIT)).unwrap().unwrap(), b"ok");
        Mux::run(
            &sealed,
            Side::Dialed,
            cabuya::mux::Limits::default(),
            None,
            |mux| {
                let run = terminal(mux, "allowed", 1, false);
                assert_terminal_output(&run);

                for denied in [
                    terminal(mux, "forbidden", 0, false),
                    terminal(mux, "allowed", 0, true),
                    terminal(mux, "input-only", 0, true),
                ] {
                    assert!(denied.receive(Some(WAIT)).is_err());
                    assert!(
                        matches!(denied.end(), Some(StreamEnd::Refused(_))),
                        "an unauthorized Run stream must be refused"
                    );
                }
                let hello = |conversation: Value| {
                    serde_json::to_vec(&json!({
                        "type": "hello", "token": bearer, "conversation": conversation,
                    }))
                    .unwrap()
                };
                let chat = mux.open(MONEYPENNY).unwrap();
                chat.send(&hello(Value::Null)).unwrap();
                let opened: Value =
                    serde_json::from_slice(&chat.receive(Some(WAIT)).unwrap().unwrap()).unwrap();
                let conversation = opened["conversation"].clone();
                assert!(conversation.is_string(), "{opened}");
                chat.close();
                let again = mux.open(MONEYPENNY).unwrap();
                again.send(&hello(conversation.clone())).unwrap();
                let reopened: Value =
                    serde_json::from_slice(&again.receive(Some(WAIT)).unwrap().unwrap()).unwrap();
                assert_eq!(reopened["conversation"], conversation);
            },
        );
        channel.close();
    })
    .await
    .unwrap();

    let logout = client
        .post(format!("http://{address}/v1/auth/logout"))
        .header(ORIGIN, ORIGIN_URL)
        .header("x-forwarded-proto", "https")
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    tokio::task::spawn_blocking(move || {
        let channel = ws(address);
        let revoked = sealed(&channel, identity, &expected, &sign_in);
        assert!(
            !matches!(revoked.receive(Some(WAIT)), Ok(Some(_))),
            "a revoked key must be refused"
        );
    })
    .await
    .unwrap();
    server.abort();
}

fn assert_terminal_output(run: &impl Channel) {
    let mut receiver = FrameReceiver::new();
    let output = loop {
        let data = run.receive(Some(WAIT)).unwrap().unwrap();
        if let Some(IncomingFrame::Terminal(output)) = receiver.accept(&data).unwrap() {
            break output;
        }
    };
    assert_eq!(
        output.sequence(),
        2,
        "only output past the resume cursor is replayed"
    );
    assert_eq!(output.bytes(), b"missed");
}

/// The session cookie a page sign-in set, as a browser sends it back.
fn cookie_of(login: &reqwest::Response) -> String {
    login
        .headers()
        .get(SET_COOKIE)
        .expect("a page sign-in gets a cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

struct Signed {
    base: String,
    token: String,
    cookie: String,
}

impl Signed {
    async fn start(address: SocketAddr) -> Self {
        let base = format!("http://{address}");
        let login = reqwest::Client::new()
            .post(format!("{base}/v1/auth/login"))
            .header(ORIGIN, ORIGIN_URL)
            .header("x-forwarded-proto", "https")
            .json(&json!({"name":"alice","secret":"right"}))
            .send()
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::CREATED);
        let cookie = cookie_of(&login);
        let token = login.json::<Value>().await.unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        Self {
            base,
            token,
            cookie,
        }
    }

    fn pair(&self, key: &Identity) -> reqwest::RequestBuilder {
        reqwest::Client::new()
            .post(format!("{}/v1/auth/link-keys", self.base))
            .header(ORIGIN, ORIGIN_URL)
            .header("x-forwarded-proto", "https")
            .json(&json!({"peer": key.peer_id().to_string()}))
    }

    async fn paired(&self, key: &Identity) -> Value {
        let paired = self
            .pair(key)
            .bearer_auth(&self.token)
            .header(COOKIE, &self.cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(paired.status(), StatusCode::OK);
        paired.json().await.unwrap()
    }
}

fn audit_of(registry: &Arc<dyn RegistryBackend>, action: &str) -> Vec<ai6::AuditRecord> {
    registry
        .list_audit(100)
        .unwrap()
        .into_iter()
        .filter(|record| record.action == action)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bearer_alone_cannot_pair_a_cookie_sign_in_and_each_new_key_is_audited() {
    let root = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
    let (address, server) = listen(application(registry.clone(), root.path(), false)).await;
    let signed = Signed::start(address).await;
    let key = Identity::generate(Method::Noise).unwrap();

    let stolen = signed.pair(&key).bearer_auth(&signed.token).send().await;
    assert_eq!(stolen.unwrap().status(), StatusCode::UNAUTHORIZED);
    let other = signed
        .pair(&key)
        .bearer_auth(&signed.token)
        .header(COOKIE, "ai6_session=not-this-sign-ins-cookie")
        .send()
        .await;
    assert_eq!(other.unwrap().status(), StatusCode::UNAUTHORIZED);
    assert!(audit_of(&registry, "browser_link.pair").is_empty());

    let paired = signed.paired(&key).await;
    let sign_in = paired["sign_in"].as_str().unwrap();
    let audits = audit_of(&registry, "browser_link.pair");
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].actor, "alice-id");
    assert_eq!(
        audits[0].resource.as_deref(),
        Some(format!("sign-in:{sign_in}").as_str())
    );
    assert_eq!(audits[0].target, key.peer_id().to_string());
    signed.paired(&key).await;
    assert_eq!(
        audit_of(&registry, "browser_link.pair").len(),
        1,
        "a key already paired is not paired again"
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_past_its_key_limit_drops_its_oldest_key_and_audits_it() {
    let root = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
    let gateway = application_with(registry.clone(), root.path(), false, |unex| {
        unex.gateway.browser_keys_per_sign_in = ai6::Limit::at(2);
    });
    let (address, server) = listen(gateway).await;
    let signed = Signed::start(address).await;
    let keys: Vec<_> = (0..3)
        .map(|_| Identity::generate(Method::Noise).unwrap())
        .collect();
    let mut sign_in = String::new();
    for key in &keys {
        sign_in = signed.paired(key).await["sign_in"]
            .as_str()
            .unwrap()
            .to_owned();
    }
    let record = registry.login_by_id(&sign_in).unwrap().unwrap();
    assert!(!record.has_browser_key(&keys[0].peer_id().to_string()));
    assert!(record.has_browser_key(&keys[1].peer_id().to_string()));
    assert!(record.has_browser_key(&keys[2].peer_id().to_string()));
    let dropped = audit_of(&registry, "browser_link.evict");
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].target, keys[0].peer_id().to_string());
    server.abort();
}

/// A paired key and the selector and gateway peer a link proves with.
struct Link {
    key: Identity,
    sign_in: String,
    expected: String,
}

async fn paired_link(signed: &Signed) -> Link {
    let key = Identity::generate(Method::Noise).unwrap();
    let paired = signed.paired(&key).await;
    Link {
        key,
        sign_in: paired["sign_in"].as_str().unwrap().to_owned(),
        expected: paired["peer"].as_str().unwrap().to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_address_cannot_take_the_unproven_budget() {
    let root = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
    let gateway = behind_proxy(application_with(registry, root.path(), false, |unex| {
        unex.gateway.browser_unproven_links = ai6::Limit::at(3);
        unex.gateway.browser_unproven_per_address = ai6::Limit::at(1);
        unex.gateway.browser_proof_wait = ai6::Seconds(Duration::from_secs(30));
    }));
    let (address, server) = listen(gateway).await;
    tokio::task::spawn_blocking(move || {
        let first = dial_from(address, Some("10.0.0.1")).unwrap();
        assert!(
            dial_from(address, Some("10.0.0.1")).is_err(),
            "one address holds one unproven link"
        );
        let second = dial_from(address, Some("10.0.0.2")).unwrap();
        let third = dial_from(address, Some("10.0.0.3")).unwrap();
        assert!(
            dial_from(address, Some("10.0.0.4")).is_err(),
            "the budget is three"
        );
        for held in [first, second, third] {
            held.close();
        }
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn unproven_links_never_take_a_proven_links_place() {
    let root = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
    let gateway = application_with(registry, root.path(), false, |unex| {
        unex.gateway.browser_links = ai6::Limit::at(1);
        unex.gateway.browser_unproven_links = ai6::Limit::at(5);
        unex.gateway.browser_unproven_per_address = ai6::Limit::at(5);
        unex.gateway.browser_proof_wait = ai6::Seconds(Duration::from_secs(30));
    });
    let (address, server) = listen(gateway.clone()).await;
    publish(&gateway, "G", "allowed").await;
    let signed = Signed::start(address).await;
    let link = paired_link(&signed).await;
    tokio::task::spawn_blocking(move || {
        // Three strangers hold places that a shared budget of one proven link would not have.
        let strangers: Vec<_> = (0..3).map(|_| ws(address)).collect();
        let channel = ws(address);
        let proof = sealed(&channel, link.key, &link.expected, &link.sign_in);
        assert_eq!(proof.receive(Some(WAIT)).unwrap().unwrap(), b"ok");
        Mux::run(
            &proof,
            Side::Dialed,
            cabuya::mux::Limits::default(),
            None,
            |mux| assert_terminal_output(&terminal(mux, "allowed", 1, false)),
        );
        channel.close();
        for stranger in strangers {
            stranger.close();
        }
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_holds_no_more_links_than_it_may() {
    let root = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
    let gateway = application_with(registry, root.path(), false, |unex| {
        unex.gateway.browser_links_per_sign_in = ai6::Limit::at(1);
    });
    let (address, server) = listen(gateway).await;
    let signed = Signed::start(address).await;
    let link = paired_link(&signed).await;
    tokio::task::spawn_blocking(move || {
        let first = ws(address);
        let open = sealed(&first, link.key.clone(), &link.expected, &link.sign_in);
        assert_eq!(open.receive(Some(WAIT)).unwrap().unwrap(), b"ok");
        let second = ws(address);
        let refused = sealed(&second, link.key.clone(), &link.expected, &link.sign_in);
        assert!(
            !matches!(refused.receive(Some(WAIT)), Ok(Some(_))),
            "a second link of one sign-in is past its limit"
        );
        first.close();
        // The place is free again once the first link is gone.
        let deadline = Instant::now() + WAIT;
        loop {
            let again = ws(address);
            let retried = sealed(&again, link.key.clone(), &link.expected, &link.sign_in);
            if matches!(retried.receive(Some(WAIT)), Ok(Some(_))) {
                break;
            }
            assert!(Instant::now() < deadline, "the place was never freed");
            std::thread::sleep(Duration::from_millis(50));
        }
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_whole_pre_auth_phase_has_one_deadline() {
    let root = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
    let gateway = application_with(registry, root.path(), false, |unex| {
        unex.gateway.browser_proof_wait = ai6::Seconds(Duration::from_secs(2));
    });
    let (address, server) = listen(gateway).await;
    let signed = Signed::start(address).await;
    let link = paired_link(&signed).await;
    let elapsed = tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let channel = ws(address);
        // A slow client: most of the deadline goes before the proof, and it never names its
        // sign-in. Waiting a full proof time at each step would hold the link past 3 seconds.
        std::thread::sleep(Duration::from_millis(1_200));
        let proof = Proof::builder(link.key)
            .responders(Trust::pinned([link.expected.parse().unwrap()]))
            .build()
            .unwrap();
        let established = auth::prove_out(&proof, &channel, WAIT, mux_record_bytes()).unwrap();
        let sealed = Sealed::new(&channel, established.session);
        while matches!(sealed.receive(Some(WAIT)), Ok(Some(_))) {}
        started.elapsed()
    })
    .await
    .unwrap();
    assert!(
        elapsed < Duration::from_millis(3_000),
        "the link outlived its one deadline: {elapsed:?}"
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_link_carries_the_largest_message_a_protocol_needs_and_each_stream_its_own() {
    let root = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
    let gateway = application(registry, root.path(), false);
    let expected = [
        gateway.config.unex().attach.socket_bytes.or_max(),
        gateway.config.limits.max_frame_bytes,
        moneypenny::socket_limit(&gateway),
    ]
    .into_iter()
    .max()
    .unwrap();
    assert_eq!(message_bytes(&gateway), expected);
    assert!(expected < 32 * 1024 * 1024);
    let (address, server) = listen(gateway.clone()).await;
    publish(&gateway, "G", "allowed").await;
    let signed = Signed::start(address).await;
    let key = Identity::generate(Method::Noise).unwrap();
    let paired = signed.paired(&key).await;
    assert_eq!(paired["max_message"], expected);
    let (who, peer) = (
        paired["sign_in"].as_str().unwrap().to_owned(),
        paired["peer"].as_str().unwrap().to_owned(),
    );
    tokio::task::spawn_blocking(move || {
        let channel = ws(address);
        let proof = sealed(&channel, key, &peer, &who);
        assert_eq!(proof.receive(Some(WAIT)).unwrap().unwrap(), b"ok");
        Mux::run(
            &proof,
            Side::Dialed,
            cabuya::mux::Limits::default(),
            None,
            |mux| {
                let run = terminal(mux, "allowed", 1, false);
                assert_terminal_output(&run);
                // Under the link's size and over what a Run stream may carry.
                run.send(&vec![b'x'; 4096]).unwrap();
                while run
                    .receive(Some(WAIT))
                    .is_ok_and(|message| message.is_some())
                {}
                assert!(
                    matches!(run.end(), Some(StreamEnd::Broken)),
                    "a message over its protocol's limit breaks only its stream: {:?}",
                    run.end()
                );
                assert_terminal_output(&terminal(mux, "allowed", 1, false));
            },
        );
        channel.close();
    })
    .await
    .unwrap();
    server.abort();
}
