//! Authorization, audit, relay and `peers_weakened` visibility for `/v1/user/stations/pairing/*`
//! and `/v1/station/pairing/*`.

use std::sync::Arc;
use std::time::Duration;

use ai6::{AuditStore as _, StationStore as _};
use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::SharedStationToken;
use crate::controls::tests::{STATION_TOKEN, Served, served_configured};

const ROLES: &str = r#"
    [role.reader]
    actions = ["station.read"]

    [role.enroller]
    actions = ["station.read", "station.enroll"]

    [[rule]]
    subject = "person:viewer-007"
    scope = "station:hq"
    role = "reader"

    [[rule]]
    subject = "person:operator-007"
    scope = "station:hq"
    role = "enroller"
"#;

async fn served(shared: SharedStationToken) -> Served {
    let served = served_configured(ROLES, None, None, |gateway| {
        gateway.with_station_auth(shared, crate::DEFAULT_REPLAY_ENTRIES)
    })
    .await;
    served
        .registry
        .check_in(
            "hq",
            serde_json::from_value(
                serde_json::json!({ "peers_weakened": ["station.peers.pin = true"] }),
            )
            .unwrap(),
        )
        .unwrap();
    assert!(
        served
            .registry
            .elect("hq", Duration::from_secs(600))
            .unwrap()
    );
    served
}

fn audits(served: &Served, action: &str) -> Vec<ai6::AuditRecord> {
    served
        .registry
        .list_audit(200)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.action == action)
        .collect()
}

#[tokio::test]
async fn a_person_without_station_enroll_is_refused_403_on_every_pairing_route() {
    let served = served(SharedStationToken::Auto).await;
    let client = reqwest::Client::new();
    let cases = [
        (reqwest::Method::GET, "/v1/user/stations/pairing", None),
        (
            reqwest::Method::POST,
            "/v1/user/stations/pairing/invite",
            Some(json!({})),
        ),
        (reqwest::Method::POST, "/v1/user/stations/pairing/pin", None),
        (
            reqwest::Method::DELETE,
            "/v1/user/stations/pairing/pin",
            None,
        ),
        (
            reqwest::Method::POST,
            "/v1/user/stations/pairing/submit",
            Some(json!({"pin": "123456"})),
        ),
        (
            reqwest::Method::POST,
            "/v1/user/stations/pairing/devices/inspect",
            Some(json!({"code": "ABCD"})),
        ),
        (
            reqwest::Method::POST,
            "/v1/user/stations/pairing/devices/approve",
            Some(json!({"code": "ABCD", "expected_peer_id": "sha256:0000"})),
        ),
        (
            reqwest::Method::POST,
            "/v1/user/stations/pairing/devices/deny",
            Some(json!({"code": "ABCD"})),
        ),
    ];
    for (method, path, body) in cases {
        let mut req = client
            .request(method.clone(), format!("{}{path}", served.base))
            .bearer_auth(&served.viewer);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let response = req.send().await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "{method} {path} must refuse viewer without station.enroll"
        );
    }
    let refused = audits(&served, "station.enroll.refused");
    assert_eq!(refused.len(), 8);
    assert!(refused.iter().all(|entry| entry.actor == "viewer-007"));
    assert!(
        !refused
            .iter()
            .any(|entry| entry.target.contains("123456") || entry.target.contains("ABCD"))
    );
}

#[tokio::test]
async fn pairing_relays_to_headquarters_by_default_and_never_audits_secrets() {
    let served = served(SharedStationToken::Allowed).await;
    let client = Arc::new(reqwest::Client::new());

    // Fake Station worker polling /v1/station/pairing/next and answering /result.
    let worker_client = client.clone();
    let worker_base = served.base.clone();
    let station_task = tokio::spawn(async move {
        let response = worker_client
            .get(format!(
                "{worker_base}/v1/station/pairing/next?station=hq&wait_ms=2000"
            ))
            .bearer_auth(STATION_TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        let request: Value = response.json().await.unwrap();
        let id = request["id"].as_str().unwrap().to_owned();
        assert_eq!(request["station"], "hq");
        assert_eq!(request["action"]["kind"], "invite");
        let answer = json!({
            "id": id,
            "station_id": "hq",
            "status": 200,
            "payload": {
                "station_id": "hq",
                "id": "inv-1",
                "link": "ai6-join:sha256:00/SECRETBASE32TOKEN@127.0.0.1:7443",
                "uses": 1,
                "valid_for": "1h"
            },
            "error": null
        });
        let mut mismatched = answer.clone();
        mismatched["id"] = json!("another-request");
        assert_eq!(
            worker_client
                .post(format!(
                    "{worker_base}/v1/station/pairing/{id}/result?station=hq"
                ))
                .bearer_auth(STATION_TOKEN)
                .json(&mismatched)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        let posted = worker_client
            .post(format!(
                "{worker_base}/v1/station/pairing/{id}/result?station=hq"
            ))
            .bearer_auth(STATION_TOKEN)
            .json(&answer)
            .send()
            .await
            .unwrap();
        assert_eq!(posted.status(), StatusCode::NO_CONTENT);
    });

    let response = client
        .post(format!("{}/v1/user/stations/pairing/invite", served.base))
        .bearer_auth(&served.operator)
        .json(&json!({"uses": 1, "valid_for": "1h", "label": "lab"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["station_id"], "hq");
    assert_eq!(
        body["link"],
        "ai6-join:sha256:00/SECRETBASE32TOKEN@127.0.0.1:7443"
    );
    station_task.await.unwrap();

    let records = audits(&served, "station.enroll");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].actor, "operator-007");
    assert_eq!(records[0].resource.as_deref(), Some("station:hq"));
    assert!(!records[0].target.contains("SECRETBASE32TOKEN"));
    for action in ["station.enroll.deliver", "station.enroll.result"] {
        let entries = audits(&served, action);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].actor, "shared-station-token");
        assert_eq!(entries[0].resource.as_deref(), Some("station:hq"));
        assert!(!entries[0].target.contains("SECRETBASE32TOKEN"));
    }
    let result_entries = audits(&served, "station.enroll.result");
    assert!(result_entries[0].target.contains("invite"));
    assert!(result_entries[0].target.contains("invitation=inv-1"));
    assert!(result_entries[0].target.contains("status=200"));
}

#[tokio::test]

async fn an_automatic_shared_token_cannot_access_the_pairing_relay() {
    let served = served(SharedStationToken::Auto).await;
    let client = reqwest::Client::new();
    let url = format!("{}/v1/station/pairing", served.base);
    let poll = client
        .get(format!("{url}/next?station=hq"))
        .bearer_auth(STATION_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(poll.status(), StatusCode::UNAUTHORIZED);
    let result = client
        .post(format!("{url}/request/result?station=hq"))
        .bearer_auth(STATION_TOKEN)
        .json(&json!({"id": "request", "station_id": "hq", "status": 204}))
        .send()
        .await
        .unwrap();
    assert_eq!(result.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn stations_board_exposes_peers_weakened_only_to_station_read() {
    let served = served(SharedStationToken::Auto).await;
    let client = reqwest::Client::new();

    // viewer-007 holds station.read on station:hq -> sees peers_weakened.
    let board: Value = client
        .get(format!("{}/v1/stations", served.base))
        .bearer_auth(&served.viewer)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let hq = board["stations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|station| station["station_id"] == "hq")
        .unwrap();
    assert_eq!(hq["peers_weakened"], json!(["station.peers.pin = true"]));
}

#[tokio::test]
async fn pairing_status_projects_only_the_non_secret_fields_for_moneypenny() {
    let served = served(SharedStationToken::Allowed).await;
    let client = reqwest::Client::new();
    let poll =
        async {
            let request: Value = client
                .get(format!(
                    "{}/v1/station/pairing/next?station=hq&wait_ms=2000",
                    served.base
                ))
                .bearer_auth(STATION_TOKEN)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let id = request["id"].as_str().unwrap();
            assert_eq!(request["action"]["kind"], "status");
            let posted = client
            .post(format!("{}/v1/station/pairing/{id}/result?station=hq", served.base))
            .bearer_auth(STATION_TOKEN)
            .json(&json!({
                "id": id,
                "station_id": "hq",
                "status": 200,
                "payload": {
                    "station_id": "hq",
                    "listening": true,
                    "options": {"invitation": true, "device": true, "pin": true, "pin_attempts": 1},
                    "pin": {"expires": 2000000000, "secret": "test-pin"},
                    "slots": [],
                    "device_code": "test-device-code",
                    "invite": "test-invitation"
                }
            }))
            .send().await.unwrap();
            assert_eq!(posted.status(), StatusCode::NO_CONTENT);
        };
    let status = async {
        let response = client
            .get(format!("{}/v1/user/stations/pairing", served.base))
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.json::<Value>().await.unwrap()
    };
    let ((), status) = tokio::join!(poll, status);
    assert_eq!(status["pin"], json!({"expires": 2000000000.0}));
    assert!(status.get("device_code").is_none());
    assert!(status.get("invite").is_none());
}

#[tokio::test]
async fn absent_and_stale_stations_are_refused_with_404_and_409() {
    struct OperatorOnly;
    impl ai6::Authenticator for OperatorOnly {
        fn authenticate(
            &self,
            attempt: ai6::Attempt,
        ) -> Result<ai6::Verdict, ai6::guatiao::library::ProviderError> {
            Ok(ai6::Verdict::Valid(ai6::Lookup {
                by: "id".to_owned(),
                value: attempt.name.unwrap_or_default(),
                ..Default::default()
            }))
        }
    }
    impl ai6::Directory for OperatorOnly {
        fn lookup(
            &self,
            lookup: ai6::Lookup,
        ) -> Result<Option<ai6::Person>, ai6::guatiao::library::ProviderError> {
            Ok((lookup.value == "operator-007").then(|| ai6::Person {
                id: "operator-007".to_owned(),
                name: "operator-007".to_owned(),
                ..Default::default()
            }))
        }
    }

    let client = reqwest::Client::new();

    // Grant operator-007 station.enroll on missing and stale Stations too.
    let roles = r#"
        [role.enroller]
        actions = ["station.read", "station.enroll"]

        [[rule]]
        subject = "person:operator-007"
        scope = "*"
        role = "enroller"
    "#;
    let mut reg_limits = ai6::directorates::registry::limits::RegistryLimits::default();
    reg_limits.stations.gone_dark_after = ai6::Seconds(Duration::from_millis(50));
    let dir = tempfile::tempdir().unwrap();
    let registry = ai6::FileRegistry::open(dir.path()).with_limits(reg_limits);
    registry.check_in("stale", Default::default()).unwrap();
    std::thread::sleep(Duration::from_millis(80));
    registry.check_in("hq", Default::default()).unwrap();
    assert!(registry.elect("hq", Duration::from_secs(600)).unwrap());

    let authorizer = ai6::access_from_text(
        ai6::bootstrap::format::Format::Toml,
        roles,
        ai6::Limit::UNBOUNDED,
    )
    .unwrap();
    let gateway = crate::Gateway::with_access(
        crate::GatewayConfig::new(
            "https://localhost",
            STATION_TOKEN,
            crate::GatewayLimits::default(),
            Duration::from_secs(30),
            Duration::from_secs(30),
        )
        .unwrap(),
        Arc::new(registry),
        crate::AccessProviders::new(
            Arc::new(OperatorOnly),
            Arc::new(OperatorOnly),
            Arc::new(authorizer),
        ),
    )
    .with_station_auth(SharedStationToken::Allowed, crate::DEFAULT_REPLAY_ENTRIES);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, gateway.router()).await;
    });
    let base = format!("http://{addr}");
    let login: Value = client
        .post(format!("{base}/v1/auth/login"))
        .header("origin", "https://localhost")
        .header("x-forwarded-proto", "https")
        .json(&json!({"name": "operator-007", "secret": "pw"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = login["token"].as_str().unwrap();

    let missing = client
        .get(format!("{base}/v1/user/stations/pairing?station=missing"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    let stale = client
        .get(format!("{base}/v1/user/stations/pairing?station=stale"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    server.abort();
}

#[tokio::test]
async fn thirty_two_plus_waiters_on_an_offline_station_do_not_block_polling_hq() {
    let roles = r#"
        [role.enroller]
        actions = ["station.read", "station.enroll"]

        [[rule]]
        subject = "person:operator-007"
        scope = "station:hq"
        role = "enroller"

        [[rule]]
        subject = "person:ortiz-007"
        scope = "station:worker"
        role = "enroller"
    "#;
    let mut unex = ai6::UnexLimits::default();
    unex.pairing.pending_per_station = ai6::Limit::at(64);
    unex.pairing.pending_per_person = ai6::Limit::at(64);
    unex.pairing.wait = ai6::Seconds(Duration::from_secs(2));
    let served = served_configured(roles, None, Some(unex), |gateway| {
        gateway.with_station_auth(SharedStationToken::Allowed, crate::DEFAULT_REPLAY_ENTRIES)
    })
    .await;
    assert!(
        served
            .registry
            .elect("hq", Duration::from_secs(600))
            .unwrap()
    );

    let client = Arc::new(reqwest::Client::new());
    let ortiz = crate::issue_access_token_record(
        Arc::new(served.registry.clone()),
        "ortiz-007".to_owned(),
        Duration::from_secs(600),
        ai6::TimeLimit::UNBOUNDED,
    )
    .await
    .ok()
    .unwrap()
    .token;

    // Launch 35 waiting requests targeting `worker`, which checked in recently but is not polling.
    let mut waiters = Vec::new();
    for _ in 0..35 {
        let client = client.clone();
        let base = served.base.clone();
        let ortiz = ortiz.clone();
        waiters.push(tokio::spawn(async move {
            client
                .get(format!("{base}/v1/user/stations/pairing?station=worker"))
                .bearer_auth(ortiz)
                .send()
                .await
                .unwrap()
                .status()
        }));
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    // HQ is polling and answers the operator despite 35 waiting requests on `worker`.
    let hq_client = client.clone();
    let hq_base = served.base.clone();
    let hq_worker = tokio::spawn(async move {
        let req: Value = hq_client
            .get(format!(
                "{hq_base}/v1/station/pairing/next?station=hq&wait_ms=2000"
            ))
            .bearer_auth(STATION_TOKEN)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let id = req["id"].as_str().unwrap();
        let posted = hq_client
            .post(format!("{hq_base}/v1/station/pairing/{id}/result?station=hq"))
            .bearer_auth(STATION_TOKEN)
            .json(&json!({
                "id": id,
                "station_id": "hq",
                "status": 200,
                "payload": {
                    "station_id": "hq",
                    "listening": true,
                    "options": {"invitation": true, "device": true, "pin": false, "pin_attempts": 1},
                    "pin": null,
                    "slots": []
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(posted.status(), StatusCode::NO_CONTENT);
    });

    let hq_resp = client
        .get(format!("{}/v1/user/stations/pairing", served.base))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(hq_resp.status(), StatusCode::OK);
    hq_worker.await.unwrap();

    for waiter in waiters {
        assert_eq!(waiter.await.unwrap(), StatusCode::GATEWAY_TIMEOUT);
    }

    // Strict defaults cap a single person/Station at 4/8 waiters with 429 Too Many Requests.
    let mut strict_unex = ai6::UnexLimits::default();
    strict_unex.pairing.wait = ai6::Seconds(Duration::from_secs(2));
    let strict = served_configured(roles, None, Some(strict_unex), |gateway| {
        gateway.with_station_auth(SharedStationToken::Allowed, crate::DEFAULT_REPLAY_ENTRIES)
    })
    .await;
    let ortiz_strict = crate::issue_access_token_record(
        Arc::new(strict.registry.clone()),
        "ortiz-007".to_owned(),
        Duration::from_secs(600),
        ai6::TimeLimit::UNBOUNDED,
    )
    .await
    .ok()
    .unwrap()
    .token;
    let mut strict_waiters = Vec::new();
    for _ in 0..6 {
        let client = client.clone();
        let base = strict.base.clone();
        let token = ortiz_strict.clone();
        strict_waiters.push(tokio::spawn(async move {
            client
                .get(format!("{base}/v1/user/stations/pairing?station=worker"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status()
        }));
    }
    let mut statuses = Vec::new();
    for waiter in strict_waiters {
        statuses.push(waiter.await.unwrap());
    }
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::TOO_MANY_REQUESTS)
            .count(),
        2,
        "{statuses:?}"
    );
}

#[tokio::test]
async fn device_flow_relay_audits_non_secret_result_forwards_actor_and_requires_expected_peer_id() {
    let served = served(SharedStationToken::Allowed).await;
    let client = Arc::new(reqwest::Client::new());

    // Approve without expected_peer_id is refused before reaching the Station queue.
    let missing = client
        .post(format!(
            "{}/v1/user/stations/pairing/devices/approve",
            served.base
        ))
        .bearer_auth(&served.operator)
        .json(&json!({"code": "ABCD-EFGH"}))
        .send()
        .await
        .unwrap();
    assert!(missing.status().is_client_error(), "{}", missing.status());

    let worker_client = client.clone();
    let worker_base = served.base.clone();
    let responder = tokio::spawn(async move {
        for (expected_kind, peer_id) in [
            ("approve", "sha256:joiner-approved"),
            ("deny", "sha256:joiner-denied"),
        ] {
            let request: Value = worker_client
                .get(format!(
                    "{worker_base}/v1/station/pairing/next?station=hq&wait_ms=2000"
                ))
                .bearer_auth(STATION_TOKEN)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let id = request["id"].as_str().unwrap().to_owned();
            assert_eq!(request["actor"], "operator-007");
            assert_eq!(request["action"]["kind"], expected_kind);
            if expected_kind == "approve" {
                assert_eq!(request["action"]["expected_peer_id"], peer_id);
            }
            let posted = worker_client
                .post(format!(
                    "{worker_base}/v1/station/pairing/{id}/result?station=hq"
                ))
                .bearer_auth(STATION_TOKEN)
                .json(&json!({
                    "id": id,
                    "station_id": "hq",
                    "status": 200,
                    "payload": {
                        "station_id": "hq",
                        "id": peer_id,
                        "source": "10.0.0.2:4444",
                        "label": "lab-worker",
                        "expires": 2000000000.0
                    },
                    "error": null
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(posted.status(), StatusCode::NO_CONTENT);
        }
    });

    let approved = client
        .post(format!(
            "{}/v1/user/stations/pairing/devices/approve",
            served.base
        ))
        .bearer_auth(&served.operator)
        .json(&json!({
            "code": "ABCD-EFGH",
            "expected_peer_id": "sha256:joiner-approved"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(approved.status(), StatusCode::OK);
    let relayed: Value = approved.json().await.unwrap();
    assert_eq!(relayed["id"], "sha256:joiner-approved");
    assert_eq!(relayed["label"], "lab-worker");
    assert_eq!(relayed["expires"], 2000000000.0);

    let denied = client
        .post(format!(
            "{}/v1/user/stations/pairing/devices/deny",
            served.base
        ))
        .bearer_auth(&served.operator)
        .json(&json!({"code": "WXYZ-1234"}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::OK);
    responder.await.unwrap();

    let results = audits(&served, "station.enroll.result");
    assert_eq!(results.len(), 2, "{results:?}");
    let targets: Vec<&str> = results.iter().map(|r| r.target.as_str()).collect();
    assert!(
        targets
            .iter()
            .any(|t| t.contains("device.approve") && t.contains("peer=sha256:joiner-approved")),
        "{targets:?}"
    );
    assert!(
        targets
            .iter()
            .any(|t| t.contains("device.deny") && t.contains("peer=sha256:joiner-denied")),
        "{targets:?}"
    );
    assert!(
        !targets
            .iter()
            .any(|t| t.contains("ABCD-EFGH") || t.contains("WXYZ-1234")),
        "device codes must never appear in audit targets: {targets:?}"
    );
}

#[tokio::test]
async fn pending_requests_are_capped_per_station_apart_from_the_per_person_cap() {
    let roles = r#"
        [role.enroller]
        actions = ["station.read", "station.enroll"]

        [[rule]]
        subject = "person:ortiz-007"
        scope = "station:worker"
        role = "enroller"
    "#;
    // The person cap (4) is above the Station cap (2), so only the Station cap can refuse the
    // third of three requests from one person.
    let mut unex = ai6::UnexLimits::default();
    unex.pairing.pending_per_station = ai6::Limit::at(2);
    unex.pairing.wait = ai6::Seconds(Duration::from_secs(2));
    let served = served_configured(roles, None, Some(unex), |gateway| {
        gateway.with_station_auth(SharedStationToken::Allowed, crate::DEFAULT_REPLAY_ENTRIES)
    })
    .await;
    let client = Arc::new(reqwest::Client::new());
    let ortiz = crate::issue_access_token_record(
        Arc::new(served.registry.clone()),
        "ortiz-007".to_owned(),
        Duration::from_secs(600),
        ai6::TimeLimit::UNBOUNDED,
    )
    .await
    .ok()
    .unwrap()
    .token;
    let mut waiters = Vec::new();
    for _ in 0..3 {
        let client = client.clone();
        let base = served.base.clone();
        let token = ortiz.clone();
        waiters.push(tokio::spawn(async move {
            let answer = client
                .get(format!("{base}/v1/user/stations/pairing?station=worker"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap();
            let status = answer.status();
            (status, answer.text().await.unwrap())
        }));
    }
    let mut refused = Vec::new();
    let mut timed_out = Vec::new();
    for waiter in waiters {
        let (status, body) = waiter.await.unwrap();
        if status == StatusCode::TOO_MANY_REQUESTS {
            refused.push(body);
        } else if status == StatusCode::GATEWAY_TIMEOUT {
            timed_out.push(body);
        }
    }
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(
        refused[0],
        r#"{"error":"too many pairing requests are already waiting for this Station"}"#
    );
    assert_eq!(timed_out.len(), 2, "{timed_out:?}");
    for body in timed_out {
        assert_eq!(
            body,
            r#"{"error":"the Station did not answer the pairing request in time"}"#
        );
    }
}

#[tokio::test]
async fn the_v1_stations_response_keeps_the_same_json() {
    let served = served_configured(
        r#"
        [role.reader]
        actions = ["station.read", "mission.read"]
        [[rule]]
        subject = "person:operator-007"
        scope = "*"
        role = "reader"
        "#,
        None,
        None,
        |gateway| gateway,
    )
    .await;
    let path = served.registry.root().join("stations");
    std::fs::remove_file(path.join("worker.json")).unwrap();
    let row = include_str!("../../ai6/src/directorates/registry/fixtures/station-full.json");
    std::fs::write(path.join("hq.json"), row).unwrap();

    let read = || async {
        reqwest::Client::new()
            .get(format!("{}/v1/stations", served.base))
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap()
    };
    let expected = include_str!("../tests/fixtures/station-board.json").trim_end();
    assert_eq!(read().await, expected);
    let wrong_shape =
        include_str!("../../ai6/src/directorates/registry/fixtures/station-malformed.json");
    std::fs::write(path.join("hq.json"), wrong_shape).unwrap();
    assert_eq!(
        read().await,
        expected.replace(r#""capacity":2"#, r#""capacity":0"#)
    );
}

#[tokio::test]
async fn a_stations_refusal_is_relayed_with_its_reason_or_a_default() {
    let served = served(SharedStationToken::Allowed).await;
    let client = Arc::new(reqwest::Client::new());
    let worker_client = client.clone();
    let worker_base = served.base.clone();
    let responder = tokio::spawn(async move {
        for (status, error) in [(409, json!("taken")), (500, Value::Null)] {
            let request: Value = worker_client
                .get(format!(
                    "{worker_base}/v1/station/pairing/next?station=hq&wait_ms=2000"
                ))
                .bearer_auth(STATION_TOKEN)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let id = request["id"].as_str().unwrap().to_owned();
            let posted = worker_client
                .post(format!(
                    "{worker_base}/v1/station/pairing/{id}/result?station=hq"
                ))
                .bearer_auth(STATION_TOKEN)
                .json(&json!({
                    "id": id,
                    "station_id": "hq",
                    "status": status,
                    "payload": null,
                    "error": error
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(posted.status(), StatusCode::NO_CONTENT);
        }
    });
    for (code, body) in [
        (StatusCode::CONFLICT, r#"{"error":"taken"}"#),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            r#"{"error":"pairing failed"}"#,
        ),
    ] {
        let answer = client
            .post(format!(
                "{}/v1/user/stations/pairing/devices/deny",
                served.base
            ))
            .bearer_auth(&served.operator)
            .json(&json!({"code": "WXYZ-1234"}))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), code);
        assert_eq!(answer.text().await.unwrap(), body);
    }
    responder.await.unwrap();
}
