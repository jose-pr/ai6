//! Deleting Missions and Runs through the gateway: each route needs its action, a Mission that
//! is not settled is refused, the audit is written before the effect, and what goes is gone
//! from the Registry and from the board.

use ai6::TimelineDetailKey;
use std::time::Duration;

use ai6::directorates::registry::backend::*;
use ai6::{Brief, MissionEntry, NewRun, RunStatus, RunUpdate, new_uid};
use serde_json::{Value, json};

use crate::controls::tests::{STATION_TOKEN, Served, served_with};

/// Operator 007 may delete in G; clerk 007 may control it but not delete; viewer 007 reads.
const ROLES: &str = r#"
    [role.deleter]
    actions = ["mission.read", "mission.delete", "run.delete", "audit.read"]

    [role.clerk]
    actions = ["mission.read", "mission.control"]

    [role.viewer]
    actions = ["mission.read"]

    [[rule]]
    subject = "person:operator-007"
    scope = "operation:G"
    role = "deleter"

    [[rule]]
    subject = "person:viewer-007"
    scope = "operation:G"
    role = "clerk"
"#;

fn brief(title: &str, operation: &str) -> Brief {
    serde_json::from_value(json!({"title": title, "id": title, "operation": operation})).unwrap()
}

async fn call(
    served: &Served,
    token: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> reqwest::Response {
    let mut request = reqwest::Client::new()
        .request(method, format!("{}{path}", served.base))
        .bearer_auth(token);
    if let Some(body) = body {
        request = request.json(&body);
    }
    request.send().await.unwrap()
}

/// A Mission of `operation` whose brief is filed `done` (or `failed`), with a Run that ended and
/// one the gateway knows live, as a Station registers it.
struct Settled {
    uid: String,
    handle: String,
    run: String,
}

async fn settled(served: &Served, title: &str, operation: &str, ok: bool) -> Settled {
    let entered = served
        .registry
        .enter_brief(
            &brief(title, operation),
            &MissionEntry::person(Some(operation)),
        )
        .unwrap();
    let (uid, handle) = (entered.key(), entered.handle.clone().unwrap());
    served
        .registry
        .claim_with_lease(
            Some(&uid),
            "worker",
            Duration::from_secs(60),
            ai6::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let run = new_uid();
    let opened = served
        .registry
        .open_run(
            NewRun::builder(run.as_str(), &uid, "worker")
                .operation(operation)
                .handle(&handle)
                .provider_id(format!("provider-{title}"))
                .build(),
            Duration::from_secs(60),
        )
        .unwrap();
    let registered = call(
        served,
        STATION_TOKEN,
        reqwest::Method::POST,
        "/v1/station/runs",
        Some(json!({"operation_id": operation, "mission_id": uid,
                    "run_id": format!("provider-{title}")})),
    )
    .await;
    assert!(registered.status().is_success(), "{}", registered.status());
    served
        .registry
        .update_run(
            &run,
            "worker",
            opened.fence,
            RunUpdate::default().status(RunStatus::Ended),
        )
        .unwrap();
    let claimed = served.registry.read_claimed(&uid).unwrap().unwrap();
    served
        .registry
        .finish(
            &claimed,
            &ai6::MissionOutcome::bare(ok),
            ok,
            None,
            Some("worker"),
        )
        .unwrap();
    Settled { uid, handle, run }
}

fn audits(served: &Served, action: &str) -> Vec<ai6::AuditRecord> {
    served
        .registry
        .list_audit(500)
        .unwrap()
        .into_iter()
        .filter(|record| record.action == action)
        .collect()
}

fn delete_path(operation: &str, mission: &str) -> String {
    format!("/v1/user/operations/{operation}/missions/{mission}")
}

#[tokio::test]
async fn each_route_is_refused_without_its_action_and_nothing_is_audited() {
    let served = served_with(ROLES).await;
    let mission = settled(&served, "refused", "G", true).await;
    // Viewer 007 holds only `mission.control`, which deleting does not come with.
    for (method, path, body) in [
        (
            reqwest::Method::DELETE,
            delete_path("G", &mission.handle),
            None,
        ),
        (
            reqwest::Method::POST,
            "/v1/user/operations/G/missions/delete".to_owned(),
            Some(json!({"missions": [mission.handle]})),
        ),
        (
            reqwest::Method::DELETE,
            format!("/v1/user/runs/{}", mission.run),
            None,
        ),
    ] {
        let refused = call(&served, &served.viewer, method.clone(), &path, body.clone()).await;
        assert_eq!(refused.status(), 403, "{method} {path}");
    }
    assert!(served.registry.filed_brief(&mission.uid).unwrap().is_some());
    assert!(served.registry.run(&mission.run).unwrap().is_some());
    for action in ["mission.delete", "run.delete"] {
        assert!(audits(&served, action).is_empty(), "{action}");
    }
}

#[tokio::test]
async fn a_settled_mission_is_deleted_audited_and_gone_from_the_board() {
    let served = served_with(ROLES).await;
    let mission = settled(&served, "gone", "G", false).await;
    let board = |served: &Served| {
        let (base, token) = (served.base.clone(), served.operator.clone());
        async move {
            reqwest::Client::new()
                .get(format!("{base}/v1/board"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        }
    };
    assert!(
        board(&served).await.contains(&mission.uid),
        "the gateway lists the Mission before"
    );

    let deleted = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &delete_path("G", &mission.handle),
        None,
    )
    .await;
    assert_eq!(deleted.status(), 200);
    let deleted: Value = deleted.json().await.unwrap();
    assert_eq!(deleted["mission_id"], mission.uid.as_str());
    assert_eq!(deleted["handle"], mission.handle.as_str());
    assert_eq!(deleted["removed"]["briefs"], 1);
    assert_eq!(deleted["removed"]["runs"], 1);
    assert_eq!(deleted["removed"]["tombstones"], 1);

    assert!(served.registry.filed_brief(&mission.uid).unwrap().is_none());
    assert!(served.registry.run(&mission.run).unwrap().is_none());
    assert!(
        !board(&served).await.contains(&mission.uid),
        "the gateway no longer lists it"
    );
    let audited = audits(&served, "mission.delete");
    assert_eq!(audited.len(), 1);
    assert_eq!(audited[0].actor, "operator-007");
    assert_eq!(
        audited[0].resource.as_deref(),
        Some(format!("mission:{}", mission.uid).as_str())
    );
    let events: Vec<_> = served
        .registry
        .timeline_events("G")
        .unwrap()
        .into_iter()
        .filter(|event| event.action == "delete.done")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].detail[TimelineDetailKey::Handle],
        mission.handle.as_str()
    );
    assert!(
        events[0].detail[TimelineDetailKey::Removed].contains("runs=1"),
        "{events:?}"
    );
}

#[tokio::test]
async fn a_working_mission_is_refused_but_the_attempt_is_audited_first() {
    let served = served_with(ROLES).await;
    let entered = served
        .registry
        .enter_brief(&brief("working", "G"), &MissionEntry::person(Some("G")))
        .unwrap();
    let uid = entered.key();
    served
        .registry
        .claim_with_lease(
            Some(&uid),
            "worker",
            Duration::from_secs(60),
            ai6::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let refused = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &delete_path("G", &uid),
        None,
    )
    .await;
    assert_eq!(refused.status(), 409);
    let refused: Value = refused.json().await.unwrap();
    assert!(
        refused["error"].as_str().unwrap().contains("claimed"),
        "{refused}"
    );
    assert!(served.registry.filed_brief(&uid).unwrap().is_some());
    assert_eq!(
        audits(&served, "mission.delete").len(),
        1,
        "the audit is written before the Registry is asked"
    );
    assert!(
        served
            .registry
            .timeline_events("G")
            .unwrap()
            .iter()
            .all(|event| event.action != "delete.done")
    );
}

#[tokio::test]
async fn a_stale_revision_and_another_operations_mission_are_refused() {
    let served = served_with(ROLES).await;
    let mission = settled(&served, "stale", "G", true).await;
    let other = settled(&served, "other", "L", true).await;

    let detail: Value = call(
        &served,
        &served.operator,
        reqwest::Method::GET,
        &format!("/v1/operations/G/missions/{}", mission.uid),
        None,
    )
    .await
    .json()
    .await
    .unwrap();
    let revision = detail["revision"]
        .as_u64()
        .expect("the Mission names its revision");

    let stale = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &format!(
            "{}?if_revision={}",
            delete_path("G", &mission.uid),
            revision + 1
        ),
        None,
    )
    .await;
    assert_eq!(stale.status(), 409);
    let stale: Value = stale.json().await.unwrap();
    assert_eq!(stale["revision"], revision);
    assert!(served.registry.filed_brief(&mission.uid).unwrap().is_some());

    // A Mission of Operation L is not found under G, whatever the person may do in G.
    let elsewhere = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &delete_path("G", &other.uid),
        None,
    )
    .await;
    assert_eq!(elsewhere.status(), 404);
    assert!(served.registry.filed_brief(&other.uid).unwrap().is_some());

    let named = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &format!("{}?if_revision={revision}", delete_path("G", &mission.uid)),
        None,
    )
    .await;
    assert_eq!(named.status(), 200);
}

#[tokio::test]
async fn a_refused_delete_answers_its_reason_and_a_stale_one_its_revision_too() {
    let served = served_with(ROLES).await;
    let mission = settled(&served, "reasons", "G", true).await;
    let other = settled(&served, "elsewhere", "L", true).await;
    let revision = {
        let detail: Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            &format!("/v1/operations/G/missions/{}", mission.uid),
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        detail["revision"].as_u64().unwrap()
    };
    let stale = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &format!(
            "{}?if_revision={}",
            delete_path("G", &mission.uid),
            revision + 1
        ),
        None,
    )
    .await;
    assert_eq!(stale.status(), 409);
    let stale: Value = stale.json().await.unwrap();
    assert_eq!(
        stale,
        json!({"error": format!("the record has moved on to revision {revision}"), "revision": revision})
    );
    let elsewhere = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &delete_path("G", &other.uid),
        None,
    )
    .await;
    assert_eq!(elsewhere.status(), 404);
    let elsewhere: Value = elsewhere.json().await.unwrap();
    assert_eq!(
        elsewhere,
        json!({"error": "the Operation has no such Mission"})
    );

    // The batch answers each Mission with the status and reason its single route gave.
    let batch = call(
        &served,
        &served.operator,
        reqwest::Method::POST,
        "/v1/user/operations/G/missions/delete",
        Some(json!({"missions": [other.uid, mission.uid]})),
    )
    .await;
    assert_eq!(batch.status(), 200);
    let batch: Value = batch.json().await.unwrap();
    assert_eq!(batch[0]["status"], 404, "{batch}");
    assert_eq!(
        batch[0]["error"], "the Operation has no such Mission",
        "{batch}"
    );
    assert_eq!(batch[1]["status"], 200, "{batch}");
    assert!(batch[1].get("error").is_none(), "{batch}");
}

#[tokio::test]
async fn a_run_is_deleted_on_its_own_and_a_live_one_is_refused() {
    let served = served_with(ROLES).await;
    let mission = settled(&served, "runs", "G", true).await;
    let live = new_uid();
    served
        .registry
        .open_run(
            NewRun::builder(live.as_str(), &mission.uid, "worker")
                .operation("G")
                .number(2, Some(mission.run.clone()))
                .build(),
            Duration::from_secs(60),
        )
        .unwrap();
    let refused = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &format!("/v1/user/runs/{live}"),
        None,
    )
    .await;
    assert_eq!(refused.status(), 409);
    assert!(served.registry.run(&live).unwrap().is_some());

    let deleted = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        &format!("/v1/user/runs/{}", mission.run),
        None,
    )
    .await;
    assert_eq!(deleted.status(), 200);
    let deleted: Value = deleted.json().await.unwrap();
    assert_eq!(deleted["run_id"], mission.run.as_str());
    assert_eq!(deleted["removed"]["runs"], 1);
    assert!(served.registry.run(&mission.run).unwrap().is_none());
    assert!(
        served.registry.filed_brief(&mission.uid).unwrap().is_some(),
        "its Mission stays"
    );
    let audited = audits(&served, "run.delete");
    assert_eq!(audited.len(), 2);
    assert!(audited.iter().any(|record| {
        record.target == mission.run
            && record.resource.as_deref() == Some(format!("mission:{}", mission.uid).as_str())
    }));

    let unknown = call(
        &served,
        &served.operator,
        reqwest::Method::DELETE,
        "/v1/user/runs/nothing",
        None,
    )
    .await;
    assert_eq!(unknown.status(), 404);
}

#[tokio::test]
async fn a_batch_deletes_each_mission_and_reports_each_refusal() {
    let served = served_with(ROLES).await;
    let first = settled(&served, "batch-1", "G", true).await;
    let second = settled(&served, "batch-2", "G", false).await;
    let entered = served
        .registry
        .enter_brief(
            &brief("batch-queued", "G"),
            &MissionEntry::person(Some("G")),
        )
        .unwrap();
    let answer: Value = call(
        &served,
        &served.operator,
        reqwest::Method::POST,
        "/v1/user/operations/G/missions/delete",
        Some(json!({"missions": [first.handle, entered.key(), second.uid]})),
    )
    .await
    .json()
    .await
    .unwrap();
    let statuses: Vec<_> = answer
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["status"].as_u64().unwrap())
        .collect();
    assert_eq!(statuses, [200, 409, 200], "{answer}");
    assert!(served.registry.filed_brief(&first.uid).unwrap().is_none());
    assert!(served.registry.filed_brief(&second.uid).unwrap().is_none());
    assert!(
        served
            .registry
            .filed_brief(&entered.key())
            .unwrap()
            .is_some()
    );
    assert_eq!(
        audits(&served, "mission.delete").len(),
        3,
        "each is audited"
    );
}

/// Tells the gateway, as the Headquarters Station's check-in does, that G keeps its settled
/// Missions for `kept` and lets one pass take `most`.
fn keeps(served: &Served, kept: Duration, most: ai6::Limit) {
    let policy = ai6::RetentionPolicy::keeping(kept, most);
    served
        .registry
        .check_in(
            "hq",
            serde_json::from_value(serde_json::json!({ "operation_policies": {"G": {"operation": "G", "retention": policy}} }))
            .unwrap(),
        )
        .unwrap();
}

#[tokio::test]
async fn a_purge_by_hand_lists_what_is_due_and_deletes_only_when_told() {
    let served = served_with(ROLES).await;
    let path = "/v1/user/operations/G/missions/purge";
    let old = settled(&served, "old", "G", true).await;
    let older = settled(&served, "older", "G", false).await;

    let none = call(
        &served,
        &served.operator,
        reqwest::Method::POST,
        path,
        Some(json!({})),
    )
    .await;
    assert_eq!(
        none.status(),
        409,
        "an Operation with no retention has nothing due"
    );

    keeps(&served, Duration::from_millis(1), ai6::Limit::at(1));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let working = served
        .registry
        .enter_brief(&brief("queued", "G"), &MissionEntry::person(Some("G")))
        .unwrap()
        .key();

    let refused = call(
        &served,
        &served.viewer,
        reqwest::Method::POST,
        path,
        Some(json!({})),
    )
    .await;
    assert_eq!(
        refused.status(),
        403,
        "mission.delete is needed even to list"
    );

    // Nothing is deleted unless the request says so.
    let listed: Value = call(
        &served,
        &served.operator,
        reqwest::Method::POST,
        path,
        Some(json!({})),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(listed["dry_run"], true);
    assert_eq!(
        listed["due"].as_array().unwrap().len(),
        1,
        "the maximum holds: {listed}"
    );
    assert_eq!(listed["more"], true);
    assert!(served.registry.filed_brief(&old.uid).unwrap().is_some());
    assert!(served.registry.filed_brief(&older.uid).unwrap().is_some());
    assert!(audits(&served, "retention.purge").is_empty());

    let run: Value = call(
        &served,
        &served.operator,
        reqwest::Method::POST,
        path,
        Some(json!({"dry_run": false})),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(run["attempts"].as_array().unwrap().len(), 1, "{run}");
    assert_eq!(run["attempts"][0]["status"], 200);
    let gone = [&old.uid, &older.uid]
        .into_iter()
        .filter(|uid| served.registry.filed_brief(uid).unwrap().is_none())
        .count();
    assert_eq!(gone, 1, "the one the maximum allowed");
    assert!(served.registry.filed_brief(&working).unwrap().is_some());
    assert_eq!(audits(&served, "retention.purge").len(), 1);
    assert_eq!(audits(&served, "mission.delete").len(), 1);
}
