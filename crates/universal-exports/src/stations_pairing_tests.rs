//! Authorization, audit, relay and `peers_weakened` visibility for `/v1/user/stations/pairing/*`
//! and `/v1/station/pairing/*`.

use std::collections::BTreeMap;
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
            BTreeMap::from([(
                "peers_weakened".to_owned(),
                json!(["station.peers.pin = true"]),
            )]),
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
            Some(json!({"code": "ABCD"})),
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
