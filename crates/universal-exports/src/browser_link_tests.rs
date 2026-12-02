use super::*;
use crate::tests::{Leaving, test_limits};
use ai6::FileRegistry;
use ai6_diptel::{FrameReceiver, IncomingFrame};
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
    let mut unex = ai6::UnexLimits::default();
    unex.attach.recheck_every = ai6::Seconds(Duration::from_millis(50));
    let config = GatewayConfig::new(ORIGIN_URL, STATION, test_limits(), WAIT, WAIT)
        .unwrap()
        .with_unex_limits(unex);
    let directory = Arc::new(Leaving {
        gone: Arc::default(),
    });
    let roles = ai6::access_from_toml(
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
    Gateway::with_access(
        config,
        registry,
        AccessProviders::new(directory.clone(), directory, Arc::new(roles)),
    )
    .with_assistant(AssistantConfig::default())
    .with_browser_links(&root.join("gateway-key"), webtransport)
    .unwrap()
}

async fn listen(gateway: Gateway) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, gateway.router()).await.unwrap();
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
    Dialer::builder()
        .frames(Frames::Binary)
        .headers(vec![
            ("origin".into(), ORIGIN_URL.into()),
            ("x-forwarded-proto".into(), "https".into()),
        ])
        .build()
        .unwrap()
        .dial(
            Kind::WebSocket,
            &format!("ws://{address}{PATH}").parse().unwrap(),
            WAIT,
        )
        .unwrap()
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
    let token = login.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let identity = Identity::generate(Method::Noise).unwrap();
    let pairing =
        || post("/v1/user/link-keys").json(&json!({"peer":identity.peer_id().to_string()}));
    assert_eq!(
        pairing().send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let paired = pairing().bearer_auth(&token).send().await.unwrap();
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
        pairing().bearer_auth(&token).send().await.unwrap().status(),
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
