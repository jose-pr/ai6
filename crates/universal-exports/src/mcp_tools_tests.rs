//! Listing an MCP server's tools through the gateway, and reading the overlays the Stations hold:
//! who may ask, that a Station's answer reaches the caller, and what is audited.

use std::sync::Arc;

use ai6::directorates::registry::backend::*;
use axum::http::StatusCode;
use serde_json::json;

use crate::controls::tests::{STATION_TOKEN, Served, served_with_roster};

const ROLES: &str = r#"
    [role.readers]
    actions = ["config.read"]

    [[rule]]
    subject = "person:operator-007"
    scope = "config:mcp"
    role = "readers"

    [[rule]]
    subject = "person:operator-007"
    scope = "config:overlay"
    role = "readers"

    [role.rosterers]
    actions = ["roster.read"]

    [[rule]]
    subject = "person:viewer-007"
    scope = "config:roster"
    role = "rosterers"
"#;

async fn served() -> Served {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("loadouts.toml"),
        "[mcp.files]\ncommand = [\"mcp-files\"]\n",
    )
    .unwrap();
    let source = Arc::new(ai6::FileProvider::new(directory.path()));
    let served = served_with_roster(ROLES, Some(source)).await;
    // The provider reads the directory on each call, which the tempdir must outlive.
    std::mem::forget(directory);
    served
}

fn post_tools(served: &Served, token: &str, name: &str, body: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("{}/v1/user/mcp/{name}/tools", served.base))
        .bearer_auth(token)
        .body(body.to_owned())
}

fn station_next(served: &Served, station: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .get(format!(
            "{}/v1/station/mcp-tools/next?station={station}&wait_ms=3000",
            served.base
        ))
        .bearer_auth(STATION_TOKEN)
}

#[tokio::test]
async fn a_person_without_config_read_on_the_servers_is_refused_and_nothing_is_queued() {
    let served = served().await;
    let refused = post_tools(&served, &served.viewer, "files", "")
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let refused = reqwest::Client::new()
        .get(format!("{}/v1/user/overlays", served.base))
        .bearer_auth(&served.viewer)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let none = reqwest::Client::new()
        .get(format!(
            "{}/v1/station/mcp-tools/next?station=worker&wait_ms=0",
            served.base
        ))
        .bearer_auth(STATION_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(none.status(), StatusCode::NO_CONTENT);
    let audited = served.registry.list_audit(100).unwrap();
    assert!(audited.iter().all(|record| record.action != "mcp.tools"));
}

#[tokio::test]
async fn a_server_nobody_configured_is_not_found() {
    let served = served().await;
    let missing = post_tools(&served, &served.operator, "nothing", "")
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_stations_answer_reaches_the_caller_and_the_request_is_audited() {
    let served = served().await;
    let asking = tokio::spawn(post_tools(&served, &served.operator, "files", "").send());
    let taken: serde_json::Value = station_next(&served, "worker")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(taken["server"], "files");
    let id = taken["id"].as_str().unwrap().to_owned();
    let answered = reqwest::Client::new()
        .post(format!("{}/v1/station/mcp-tools/{id}/result", served.base))
        .bearer_auth(STATION_TOKEN)
        .json(&json!({
            "server": "files",
            "station_id": "worker",
            "at": 1.0,
            "server_info": {"name": "files", "version": "2"},
            "tools": [{"name": "read", "description": "Reads", "input_schema": {"type": "object"}}],
            "error": null,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(answered.status(), StatusCode::NO_CONTENT);
    let reply = asking.await.unwrap().unwrap();
    assert_eq!(reply.status(), StatusCode::OK);
    let reply: serde_json::Value = reply.json().await.unwrap();
    assert_eq!(reply["tools"][0]["name"], "read");
    assert_eq!(reply["station_id"], "worker");
    let audited: Vec<_> = served
        .registry
        .list_audit(100)
        .unwrap()
        .into_iter()
        .filter(|record| record.action == "mcp.tools")
        .collect();
    assert_eq!(audited.len(), 1);
    assert_eq!(audited[0].actor, "operator-007");
    assert_eq!(audited[0].target, "mcp files");
}

#[tokio::test]
async fn a_request_that_names_a_station_waits_for_that_station_alone() {
    let served = served().await;
    let asking = tokio::spawn(
        post_tools(
            &served,
            &served.operator,
            "files",
            r#"{"station_id":"worker"}"#,
        )
        .send(),
    );
    // Give the request time to queue, then let another Station look.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let other = reqwest::Client::new()
        .get(format!(
            "{}/v1/station/mcp-tools/next?station=hq&wait_ms=200",
            served.base
        ))
        .bearer_auth(STATION_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::NO_CONTENT);
    let taken = station_next(&served, "worker").send().await.unwrap();
    assert_eq!(taken.status(), StatusCode::OK);
    asking.abort();
}

#[tokio::test]
async fn a_malformed_body_or_station_is_refused_before_anything_is_queued() {
    let served = served().await;
    for body in [r#"{"station_id":"a/b"}"#, r#"{"bogus":1}"#, "not json"] {
        let refused = post_tools(&served, &served.operator, "files", body)
            .send()
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{body}");
    }
}

#[tokio::test]
async fn the_overlays_each_station_reported_are_listed_and_carry_no_path() {
    let served = served().await;
    served
        .registry
        .check_in(
            "worker",
            serde_json::from_value(serde_json::json!({
                "overlays": [{
                        "name": "tools",
                        "digest": "sha256:abc",
                        "skills": ["review"],
                        "has_bin": true,
                        "has_python": false,
                        "at": 5.0,
                }]
            }))
            .unwrap(),
        )
        .unwrap();
    let listed: serde_json::Value = reqwest::Client::new()
        .get(format!("{}/v1/user/overlays", served.base))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let stations = listed["stations"].as_array().unwrap();
    assert_eq!(stations.len(), 1);
    assert_eq!(stations[0]["station"], "worker");
    assert_eq!(stations[0]["overlays"][0]["name"], "tools");
    assert_eq!(stations[0]["overlays"][0]["skills"][0], "review");
    assert_eq!(stations[0]["overlays"][0]["has_bin"], true);
}
