//! How a Station proves itself on `/v1/station/*`: its certificate, never another Station's, and
//! the shared token only while the gateway says so.

use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::q::sealing::{
    Certificate, Revocation, STATION_PROOF_HEADER, SealingKey, SigningKey, StationCertificate,
    StationCredential, Trust,
};
use ai6::directorates::registry::backend::AuditStore;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use universal_exports::{Gateway, GatewayConfig, GatewayLimits, SharedStationToken};

const TOKEN: &str = "exports-test-credential-with-more-than-32-bytes";

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

/// A Station's credential: its own answers key under a certificate `root` signed, valid between
/// `window`.
fn certified(
    root: &SigningKey,
    station: &str,
    serial: u64,
    window: (f64, f64),
) -> StationCredential {
    let answers = Arc::new(SigningKey::generate());
    let sealing = SealingKey::generate().public_key().to_text();
    let held = StationCertificate {
        certificate: Certificate::issue_station(
            root,
            station,
            &sealing,
            &answers.public_key(),
            false,
            serial,
            window,
        ),
        issuer: None,
    };
    StationCredential::new(answers, move |_| Ok(held.clone()))
}

fn current() -> (f64, f64) {
    (now() - 60.0, now() + 3600.0)
}

struct Rig {
    base: String,
    trust: Trust,
    gateway: Gateway,
    registry: Arc<ai6::FileRegistry>,
    _directory: tempfile::TempDir,
    _shutdown: oneshot::Sender<()>,
}

/// A gateway that pins `root` (or no root), with the shared token set to `shared`.
async fn serve(root: Option<&SigningKey>, shared: SharedStationToken) -> Rig {
    let trust = Trust::builder(root.map(SigningKey::public_key).into_iter().collect())
        .revocation_refresh(0.0)
        .build();
    let directory = tempfile::tempdir().unwrap();
    let registry = Arc::new(ai6::FileRegistry::open(directory.path()));
    let gateway = Gateway::with_registry(
        GatewayConfig::new(
            "https://exports.example",
            TOKEN,
            GatewayLimits::default(),
            Duration::from_secs(60),
            Duration::from_secs(30),
        )
        .unwrap(),
        registry.clone(),
    )
    .secret_trust(trust.clone())
    .station_auth(shared, 1_000);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown, stopped) = oneshot::channel();
    let router = gateway.clone().router();
    tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    Rig {
        base: format!("http://{address}"),
        trust,
        gateway,
        registry,
        _directory: directory,
        _shutdown: shutdown,
    }
}

/// What a Station sends: a proof, the shared token, both or neither.
enum Credential<'a> {
    Proof(&'a StationCredential),
    Token,
    None,
}

async fn call(
    rig: &Rig,
    method: Method,
    target: &str,
    credential: Credential<'_>,
    body: Option<Value>,
) -> StatusCode {
    let mut request =
        reqwest::Client::new().request(method.clone(), format!("{}{target}", rig.base));
    match credential {
        Credential::Proof(credential) => {
            let value = credential
                .header_value(method.as_str(), target, now())
                .unwrap();
            request = request.header(STATION_PROOF_HEADER, value);
        }
        Credential::Token => request = request.bearer_auth(TOKEN),
        Credential::None => {}
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    request.send().await.unwrap().status()
}

/// Every `/v1/station/*` route that names a Station, once by query and once by body, with the
/// Station named filled in.
fn naming(station: &str) -> Vec<(Method, String, Option<Value>)> {
    vec![
        (
            Method::GET,
            format!("/v1/station/controls/next?station={station}&wait_ms=1"),
            None,
        ),
        (
            Method::POST,
            "/v1/station/controls/c1/result".to_owned(),
            Some(json!({"station": station, "outcome": "applied"})),
        ),
        (
            Method::GET,
            format!("/v1/station/assistant/next?station={station}&wait_ms=1"),
            None,
        ),
        (
            Method::GET,
            format!("/v1/station/assistant/cables?station={station}&conversation=c&operation=o"),
            None,
        ),
        (
            Method::GET,
            format!("/v1/station/assistant/images/abc?station={station}&conversation=c"),
            None,
        ),
        (
            Method::POST,
            "/v1/station/assistant/reports".to_owned(),
            Some(json!({"station_id": station, "conversation_id": "c", "events": []})),
        ),
        (
            Method::PUT,
            format!("/v1/station/assistant/pages/dig/index.html?station={station}&conversation=c"),
            None,
        ),
        (
            Method::POST,
            format!("/v1/station/assistant/pages/dig/done?station={station}&conversation=c"),
            Some(json!({"refused": "no"})),
        ),
        (
            Method::GET,
            format!("/v1/station/hub/next?station={station}&wait_ms=1"),
            None,
        ),
        (
            Method::POST,
            "/v1/station/hub/frames".to_owned(),
            Some(json!({
                "station": station,
                "target": {"kind": "charge", "scope": "m"},
                "frames": []
            })),
        ),
        (
            Method::GET,
            format!("/v1/station/pairing/next?station={station}&wait_ms=1"),
            None,
        ),
        (
            Method::POST,
            format!("/v1/station/pairing/req-1/result?station={station}"),
            Some(json!({
                "id": "req-1",
                "station_id": station,
                "status": 204,
                "payload": null,
                "error": null
            })),
        ),
    ]
}

#[tokio::test]
async fn a_certified_station_is_itself_on_every_route_and_cannot_speak_for_another() {
    let root = SigningKey::generate();
    let rig = serve(Some(&root), SharedStationToken::Auto).await;
    let alpha = certified(&root, "alpha", 1, current());
    for (method, target, body) in naming("alpha") {
        let status = call(
            &rig,
            method.clone(),
            &target,
            Credential::Proof(&alpha),
            body,
        )
        .await;
        assert!(
            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
            "{method} {target}: its own name is let through, got {status}"
        );
    }
    for (method, target, body) in naming("beta") {
        let status = call(
            &rig,
            method.clone(),
            &target,
            Credential::Proof(&alpha),
            body,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{method} {target}: another Station's name is refused"
        );
    }
}

#[tokio::test]
async fn a_route_that_names_no_station_still_knows_who_asks() {
    let root = SigningKey::generate();
    let rig = serve(Some(&root), SharedStationToken::Auto).await;
    let alpha = certified(&root, "alpha", 1, current());
    let status = call(
        &rig,
        Method::GET,
        "/v1/station/inputs/next?wait_ms=1",
        Credential::Proof(&alpha),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let status = call(
        &rig,
        Method::GET,
        "/v1/station/inputs/next?wait_ms=1",
        Credential::None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_shared_token_is_refused_once_a_root_is_pinned_unless_the_operator_allows_it() {
    let root = SigningKey::generate();
    let target = "/v1/station/inputs/next?wait_ms=1";

    let auto = serve(Some(&root), SharedStationToken::Auto).await;
    assert_eq!(
        call(&auto, Method::GET, target, Credential::Token, None).await,
        StatusCode::UNAUTHORIZED,
        "a pinned root turns the shared token off"
    );
    assert!(auto.gateway.station_auth_weakenings().is_empty());

    let allowed = serve(Some(&root), SharedStationToken::Allowed).await;
    assert_eq!(
        call(&allowed, Method::GET, target, Credential::Token, None).await,
        StatusCode::NO_CONTENT
    );
    let weakened = allowed.gateway.station_auth_weakenings();
    assert_eq!(weakened.len(), 1, "{weakened:?}");
    assert!(
        weakened[0].contains("AI6_EXPORTS_SHARED_STATION_TOKEN=on"),
        "{weakened:?}"
    );

    let refused = serve(None, SharedStationToken::Refused).await;
    assert_eq!(
        call(&refused, Method::GET, target, Credential::Token, None).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_gateway_with_no_root_keeps_taking_the_shared_token_and_says_so() {
    let rig = serve(None, SharedStationToken::Auto).await;
    assert_eq!(
        call(
            &rig,
            Method::GET,
            "/v1/station/inputs/next?wait_ms=1",
            Credential::Token,
            None
        )
        .await,
        StatusCode::NO_CONTENT
    );
    let weakened = rig.gateway.station_auth_weakenings();
    assert_eq!(weakened.len(), 1, "{weakened:?}");
    assert!(weakened[0].contains("pins no root"), "{weakened:?}");
    // A wrong token is refused all the same.
    let status = reqwest::Client::new()
        .get(format!("{}/v1/station/inputs/next?wait_ms=1", rig.base))
        .bearer_auth("not-the-token")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_proof_that_does_not_hold_is_refused() {
    let root = SigningKey::generate();
    let rig = serve(Some(&root), SharedStationToken::Auto).await;
    let target = "/v1/station/inputs/next?wait_ms=1";

    // A certificate another root signed.
    let stranger = SigningKey::generate();
    let foreign = certified(&stranger, "alpha", 1, current());
    assert_eq!(
        call(&rig, Method::GET, target, Credential::Proof(&foreign), None).await,
        StatusCode::UNAUTHORIZED
    );

    // A certificate whose time has passed, and one not yet begun.
    let expired = certified(&root, "alpha", 1, (now() - 7200.0, now() - 3600.0));
    assert_eq!(
        call(&rig, Method::GET, target, Credential::Proof(&expired), None).await,
        StatusCode::UNAUTHORIZED
    );
    let early = certified(&root, "alpha", 1, (now() + 3600.0, now() + 7200.0));
    assert_eq!(
        call(&rig, Method::GET, target, Credential::Proof(&early), None).await,
        StatusCode::UNAUTHORIZED
    );

    // A proof signed for one request, sent with another's target, or sent twice.
    let alpha = certified(&root, "alpha", 2, current());
    let value = alpha.header_value("GET", target, now()).unwrap();
    let send = |method: Method, path: &'static str, value: String| {
        let client = reqwest::Client::new();
        let url = format!("{}{path}", rig.base);
        async move {
            client
                .request(method, url)
                .header(STATION_PROOF_HEADER, value)
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(
        send(
            Method::GET,
            "/v1/station/controls/next?station=alpha&wait_ms=1",
            value.clone()
        )
        .await,
        StatusCode::UNAUTHORIZED,
        "the target is signed"
    );
    assert_eq!(
        send(
            Method::GET,
            "/v1/station/inputs/next?wait_ms=1",
            value.clone()
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(Method::GET, "/v1/station/inputs/next?wait_ms=1", value).await,
        StatusCode::UNAUTHORIZED,
        "a proof is used once"
    );
}

#[tokio::test]
async fn a_revoked_certificate_stops_working_and_its_successor_does_not() {
    let root = SigningKey::generate();
    let rig = serve(Some(&root), SharedStationToken::Auto).await;
    let target = "/v1/station/inputs/next?wait_ms=1";
    let first = certified(&root, "alpha", 1, current());
    let second = certified(&root, "alpha", 2, current());
    assert_eq!(
        call(&rig, Method::GET, target, Credential::Proof(&first), None).await,
        StatusCode::NO_CONTENT
    );
    // The root revokes serial 1; the gateway's Trust reads it from its Registry or its file, and
    // here is handed it directly.
    assert!(
        rig.trust
            .revoke(&Revocation::issue(&root, "station:alpha", 1, now()))
            .unwrap()
    );
    assert_eq!(
        call(&rig, Method::GET, target, Credential::Proof(&first), None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&rig, Method::GET, target, Credential::Proof(&second), None).await,
        StatusCode::NO_CONTENT
    );
    // Another subject's revocation, or one a stranger signed, revokes nothing.
    let stranger = SigningKey::generate();
    assert!(
        !rig.trust
            .revoke(&Revocation::issue(&stranger, "station:alpha", 2, now()))
            .unwrap()
    );
    assert_eq!(
        call(&rig, Method::GET, target, Credential::Proof(&second), None).await,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn rotation_verifies_and_audits_the_successor_before_retirement() {
    use ai6::directorates::q::sealing::publish_revocation;

    let root = SigningKey::generate();
    let rig = serve(Some(&root), SharedStationToken::Allowed).await;
    let first = certified(&root, "alpha", 1, current());
    let next = certified(&root, "alpha", 2, current());
    let target = "/v1/station/credential";
    assert_eq!(
        call(&rig, Method::GET, target, Credential::Token, None).await,
        StatusCode::UNAUTHORIZED
    );
    let proof = next.header_value("GET", target, now()).unwrap();
    let response = reqwest::Client::new()
        .get(format!("{}{target}", rig.base))
        .header(STATION_PROOF_HEADER, proof)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"station_id": "alpha", "serial": 2})
    );
    // Repeated calls with fresh proofs for the same Station and serial add no extra audits.
    for _ in 0..3 {
        let again_proof = next.header_value("GET", target, now()).unwrap();
        let again = reqwest::Client::new()
            .get(format!("{}{target}", rig.base))
            .header(STATION_PROOF_HEADER, again_proof)
            .send()
            .await
            .unwrap();
        assert_eq!(again.status(), StatusCode::OK);
    }
    let audit = rig.registry.list_audit(10).unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].action, "station.certificate.verified");
    assert_eq!(audit[0].actor, "station:alpha");
    assert_eq!(audit[0].target, "serial 2");

    let inputs = "/v1/station/inputs/next?wait_ms=1";
    for proof in [&first, &next] {
        assert_eq!(
            call(&rig, Method::GET, inputs, Credential::Proof(proof), None).await,
            StatusCode::NO_CONTENT
        );
    }
    let retirement = Revocation::issue(&root, "station:alpha", 1, now() - 1.0);
    publish_revocation(rig.registry.as_ref(), &retirement, "alpha", now()).unwrap();
    assert_eq!(
        call(&rig, Method::GET, inputs, Credential::Proof(&first), None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&rig, Method::GET, inputs, Credential::Proof(&next), None).await,
        StatusCode::NO_CONTENT
    );
}
