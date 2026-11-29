//! Sleepers through the gateway: the list, authorize, revoke and run now.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::m::roster::{Operation, Roster};
use ai6::directorates::registry::backend::*;
use ai6::{MemoryProvider, Sleeper};
use serde_json::{Value, json};

use crate::controls::tests::{Served, served_with_roster};

fn nightly() -> Sleeper {
    Sleeper {
        schedule: "0 3 * * *".to_owned(),
        title: "Update dependencies".to_owned(),
        prompt: "Update the lockfile.".to_owned(),
        agent: None,
        role: Some("maintenance".to_owned()),
        priority: 0,
        stations: Vec::new(),
        standing: false,
        resume: false,
        on: None,
    }
}

fn roster(sleepers: &[(&str, Sleeper)]) -> Roster {
    let mut operation = Operation::new("G");
    for (name, sleeper) in sleepers {
        operation
            .sleepers
            .insert((*name).to_owned(), sleeper.clone());
    }
    Roster::builder().operation(operation).build().unwrap()
}

struct Fixture {
    served: Served,
    source: Arc<MemoryProvider>,
}

async fn fixture(sleepers: &[(&str, Sleeper)]) -> Fixture {
    let source = Arc::new(MemoryProvider::new(roster(sleepers)));
    let served = served_with_roster(crate::controls::tests::ROLES, Some(source.clone())).await;
    Fixture { served, source }
}

impl Fixture {
    async fn send(&self, token: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let client = reqwest::Client::new();
        let url = format!("{}/v1/user/operations/{path}", self.served.base);
        let request = match method {
            "GET" => client.get(url),
            _ => client.post(url).json(&body),
        };
        let response = request.bearer_auth(token).send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.send(&self.served.operator, "POST", path, body).await
    }

    async fn list(&self) -> Value {
        let (status, body) = self
            .send(&self.served.viewer, "GET", "G/sleepers", Value::Null)
            .await;
        assert_eq!(status, 200, "{body}");
        body["sleepers"][0].clone()
    }

    fn audited(&self, action: &str) -> bool {
        self.served
            .registry
            .audit_records()
            .unwrap()
            .iter()
            .any(|record| record.action == action)
    }
}

#[tokio::test]
async fn the_list_shows_what_recurs_when_it_fires_next_and_the_last_mission() {
    let fixture = fixture(&[("deps", nightly())]).await;
    let waiting = fixture.list().await;
    assert_eq!(waiting["name"], "deps");
    assert_eq!(waiting["trigger"], "schedule");
    assert_eq!(waiting["schedule"], "0 3 * * *");
    assert_eq!(waiting["authorization"], "waiting");
    assert_eq!(waiting["enabled"], true);
    assert!(waiting["next_window"].as_i64().unwrap() > 0);
    assert!(waiting["last"].is_null());

    let registry = &fixture.served.registry;
    registry
        .authorize_sleeper("G", "deps", &nightly(), "operator", 1)
        .unwrap();
    assert_eq!(fixture.list().await["authorization"], "authorized");
    let window = ai6::window_of;
    let _ = window;
    registry
        .fire_sleeper("G", "deps", &nightly(), 1_792_897_200, "hq")
        .unwrap();
    let fired = fixture.list().await;
    assert_eq!(fired["last"]["window"], "20261025T0300Z");
    assert_eq!(fired["last"]["state"], "new");
    assert!(
        fired["last"]["mission_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    assert!(
        fired["last"]["handle"]
            .as_str()
            .unwrap()
            .starts_with("G-deps")
    );

    // An edit shows as unauthorized, and an operator's stop as disabled.
    let edited = Sleeper {
        title: "Update everything".to_owned(),
        ..nightly()
    };
    fixture.source.replace(roster(&[("deps", edited)]));
    assert_eq!(fixture.list().await["authorization"], "changed");
    registry
        .set_sleeper_disabled("G", "deps", true, "operator", 2)
        .unwrap();
    assert_eq!(fixture.list().await["enabled"], false);
}

#[tokio::test]
async fn an_event_sleeper_shows_its_trigger_and_no_next_window() {
    let on_event = Sleeper {
        schedule: String::new(),
        on: Some("source:github:check_failed".to_owned()),
        ..nightly()
    };
    let fixture = fixture(&[("ci", on_event)]).await;
    let view = fixture.list().await;
    assert_eq!(view["trigger"], "event");
    assert_eq!(view["on"], "source:github:check_failed");
    assert!(view["next_window"].is_null());
}

#[tokio::test]
async fn authorize_and_revoke_need_control_and_are_audited() {
    let fixture = fixture(&[("deps", nightly())]).await;
    let viewer = &fixture.served.viewer;
    for verb in ["authorize", "revoke", "fire"] {
        let (status, _) = fixture
            .send(
                viewer,
                "POST",
                &format!("G/sleepers/deps/{verb}"),
                json!({}),
            )
            .await;
        assert_eq!(status, 403, "{verb}");
    }
    assert!(
        fixture
            .served
            .registry
            .sleeper_authorization("G", "deps")
            .unwrap()
            .is_none(),
        "a refused verb changed nothing"
    );
    assert_eq!(
        fixture.post("G/sleepers/none/authorize", json!({})).await.0,
        404
    );

    let (status, body) = fixture.post("G/sleepers/deps/authorize", json!({})).await;
    assert_eq!(
        (status, &body["state"]),
        (200, &json!("authorized")),
        "{body}"
    );
    let stored = fixture
        .served
        .registry
        .sleeper_authorization("G", "deps")
        .unwrap()
        .unwrap();
    assert_eq!(stored.fingerprint, nightly().fingerprint());
    assert!(fixture.audited("sleeper.authorize"));

    assert_eq!(
        fixture.post("G/sleepers/deps/revoke", json!({})).await.0,
        200
    );
    assert!(fixture.audited("sleeper.revoke"));
    assert_eq!(
        fixture.post("G/sleepers/deps/revoke", json!({})).await.0,
        404,
        "nothing left to revoke"
    );
}

#[tokio::test]
async fn run_now_queues_a_one_shot_sleeper_and_its_next_scheduled_window_still_fires() {
    let fixture = fixture(&[("deps", nightly())]).await;
    let registry = &fixture.served.registry;
    let (status, body) = fixture.post("G/sleepers/deps/fire", json!({})).await;
    assert_eq!(status, 409, "not authorized yet: {body}");
    assert!(
        body["error"].to_string().contains("not authorized"),
        "{body}"
    );

    registry
        .authorize_sleeper("G", "deps", &nightly(), "operator", 1)
        .unwrap();
    // Disabled, it may still be run by hand.
    registry
        .set_sleeper_disabled("G", "deps", true, "operator", 2)
        .unwrap();
    let (status, body) = fixture.post("G/sleepers/deps/fire", json!({})).await;
    assert_eq!((status, &body["state"]), (200, &json!("fired")), "{body}");
    let window = body["window"].as_str().unwrap();
    assert!(window.starts_with("manual-"), "{window}");
    let queued = registry.list_new().unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(ai6::window_of(&queued[0]), Some(window));
    assert!(fixture.audited("sleeper.fire"));

    assert_eq!(
        registry
            .fire_sleeper("G", "deps", &nightly(), 1_792_897_200, "hq")
            .unwrap(),
        ai6::Fire::Queued,
        "the scheduled window is its own Mission"
    );
    assert_eq!(registry.list_new().unwrap().len(), 2);

    // An edit withdraws the approval, so the new definition does not run until it is authorized.
    let edited = Sleeper {
        title: "Update everything".to_owned(),
        ..nightly()
    };
    fixture.source.replace(roster(&[("deps", edited)]));
    let (status, body) = fixture.post("G/sleepers/deps/fire", json!({})).await;
    assert_eq!(status, 409);
    assert!(body["error"].to_string().contains("edited"), "{body}");
    assert_eq!(registry.list_new().unwrap().len(), 2);
}

#[tokio::test]
async fn run_now_on_a_standing_sleeper_with_a_run_in_flight_is_refused_unless_it_supersedes() {
    let standing = Sleeper {
        standing: true,
        ..nightly()
    };
    let fixture = fixture(&[("deps", standing.clone())]).await;
    let registry = &fixture.served.registry;
    registry
        .authorize_sleeper("G", "deps", &standing, "operator", 1)
        .unwrap();
    let (status, _) = fixture.post("G/sleepers/deps/fire", json!({})).await;
    assert_eq!(status, 200, "the first Run");
    // A manual window is labelled to the second; the same second is the same window.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let mission = registry.list_new().unwrap().remove(0).key();

    let (status, body) = fixture.post("G/sleepers/deps/fire", json!({})).await;
    assert_eq!(status, 409);
    assert!(
        body["error"].to_string().contains(&mission),
        "names the Run in flight: {body}"
    );
    let (status, body) = fixture
        .post("G/sleepers/deps/fire", json!({"supersede": true}))
        .await;
    assert_eq!(
        status, 409,
        "a Run no Station holds cannot be superseded: {body}"
    );

    registry
        .claim_with_lease(
            Some(&mission),
            "worker",
            Duration::from_secs(60),
            BTreeMap::new(),
        )
        .unwrap()
        .unwrap();
    let (status, body) = fixture
        .post("G/sleepers/deps/fire", json!({"supersede": true}))
        .await;
    assert_eq!((status, &body["state"]), (202, &json!("waiting")), "{body}");
    let approval = registry
        .sleeper_authorization("G", "deps")
        .unwrap()
        .unwrap();
    let request = approval
        .fire_request
        .expect("the request waits on the approval");
    assert!(request.supersede);
    assert_eq!(request.label, body["window"].as_str().unwrap());
    assert!(fixture.list().await["run_now_waiting"].as_bool().unwrap());
    assert!(
        registry
            .audit_records()
            .unwrap()
            .iter()
            .any(|record| record.action == "sleeper.fire" && record.target.contains("supersede"))
    );
}
