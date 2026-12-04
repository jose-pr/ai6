//! A charge's triage Agent looks first, with a stand-in harness for both Agents: a quiet timer wake
//! ends at triage, a `stuck` wake is escalated and the charge's own Agent acts, triage has no
//! tool that acts, and the two Agents' hours are counted apart. The stand-ins call the real tools
//! over the real endpoints, as a model would.

use serde_json::json;

use super::keep::seed_dark;
use super::station::{acting, answered, audits, call, heard};
use super::*;
use crate::directorates::registry::charges::ChargeRecord;

/// The triage Agent of a test's `tag`, a read-only Agent on the stand-in harness.
fn triage_agent(tag: &str) -> String {
    format!("tri{tag}")
}

/// The Run name the triage Agent's Run goes under.
fn triage_key(tag: &str) -> String {
    format!("{}--triage", key(tag))
}

/// A Station whose Operation charge names the triage Agent, with `settings` besides.
fn triaged(root: &Path, tag: &str, settings: &str) -> DaemonState {
    let agent = triage_agent(tag);
    let agents = format!("[agent.{agent}]\nhandler = \"mock-charge\"\nclearance = \"field\"\n");
    station_with(
        root,
        tag,
        "test",
        &format!("triage = \"{agent}\"\n{settings}"),
        "",
        &Extra {
            agents: &agents,
            ..Extra::default()
        },
    )
}

fn logged_by(record: &ChargeRecord, kind: &str) -> Vec<(Option<String>, String)> {
    record
        .logbook
        .iter()
        .filter(|entry| entry.kind == kind)
        .map(|entry| (entry.agent.clone(), entry.text.clone()))
        .collect()
}

/// The tools a stand-in was listed, sorted.
fn tools_of(key: &str) -> Vec<String> {
    let mut names = super::station::TOOL_NAMES.lock().unwrap()[key].clone();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timer_wake_with_nothing_wrong_ends_at_triage_and_the_charge_s_agent_takes_no_turn() {
    let root = tempfile::tempdir().unwrap();
    let tag = "y1";
    let state = triaged(root.path(), tag, "wake_every = 1\nwake_every_idle = 1\n");
    let (charge, triage) = (key(tag), triage_key(tag));
    acting(charge.clone(), |_, _| {});
    let settling = triage.clone();
    acting(triage.clone(), move |tools, event| {
        if event["kind"] == "timer" {
            call(
                tools,
                &settling,
                "settle_wake",
                json!({ "summary": "nothing open, nothing stuck" }),
            );
        }
    });

    tend_until(&state, "triage settles a timer wake", || {
        state
            .intake
            .charge(&scope(tag))
            .unwrap()
            .is_some_and(|record| !logged_by(&record, "triage").is_empty())
    })
    .await;
    tend_for(&state, 10).await;

    let kept = record(&state, tag);
    let settled = logged_by(&kept, "triage");
    assert_eq!(settled[0].0.as_deref(), Some(triage_agent(tag).as_str()));
    assert!(
        settled[0]
            .1
            .contains("triage settled it: nothing open, nothing stuck"),
        "{settled:?}"
    );
    assert!(
        answered(&triage, "settle_wake")[0].contains("settled"),
        "{:?}",
        answered(&triage, "settle_wake")
    );
    assert!(
        calls(&charge).is_empty(),
        "the charge's own Agent took a turn: {:?}",
        calls(&charge)
    );
    assert!(logged_by(&kept, "turn").is_empty());
    assert!(kept.turns.is_empty(), "no turn of the charge's own hour");
    assert!(
        !kept.triage.turns.is_empty(),
        "triage turns have their own count"
    );
    assert_eq!(
        kept.triage.agent.as_deref(),
        Some(triage_agent(tag).as_str())
    );
    assert_no_mission(&state, tag);
    charges::close_all(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_wake_escalates_and_the_charge_s_agent_acts_with_each_turn_logged_by_its_agent() {
    let root = tempfile::tempdir().unwrap();
    let tag = "y2";
    let state = triaged(root.path(), tag, "stuck_run_lost_after = 0\n");
    let (charge, triage) = (key(tag), triage_key(tag));
    let escalating = triage.clone();
    acting(triage.clone(), move |tools, event| {
        if event["kind"] == "stuck" {
            call(
                tools,
                &escalating,
                "escalate",
                json!({ "reason": "a Mission lost its Run" }),
            );
        }
    });
    let settling = charge.clone();
    acting(charge.clone(), move |tools, event| {
        if event["kind"] == "stuck" {
            call(
                tools,
                &settling,
                "settle_mission",
                json!({
                    "mission": event["detail"]["mission"],
                    "outcome": "failed",
                    "reason": "its Station went dark",
                }),
            );
        }
    });
    let operation = names(tag).0;
    let mission = seed_dark(&state, &operation, "y2-a");

    tend_until(&state, "the charge's Agent settles it", || {
        !answered(&charge, "settle_mission").is_empty()
    })
    .await;
    tend_until(&state, "the turn is logged", || turns(&state, tag) == 1).await;

    assert!(answered(&charge, "settle_mission")[0].contains("\"settled\":\"failed\""));
    assert_eq!(
        state.intake.filed_brief(&mission).unwrap().unwrap().state,
        "failed"
    );
    assert_eq!(audits(&state, "mission.settle"), 1);
    // The charge's Agent was told why, in an untrusted event of its own.
    let told = heard(&charge, "triage");
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["why"], "a Mission lost its Run");
    assert_eq!(told[0]["agent"], triage_agent(tag));
    assert!(!heard(&charge, "stuck").is_empty(), "with the same events");
    crate::golden::check(
        "charge_event_triage.txt",
        &format!(
            "{}
",
            serde_json::to_string_pretty(&told[0]).unwrap()
        ),
    );

    let kept = record(&state, tag);
    let by_triage = logged_by(&kept, "triage");
    assert_eq!(by_triage.len(), 1, "{by_triage:?}");
    assert_eq!(by_triage[0].0.as_deref(), Some(triage_agent(tag).as_str()));
    assert!(by_triage[0].1.contains("escalated"), "{by_triage:?}");
    let by_charge = logged_by(&kept, "turn");
    assert_eq!(by_charge.len(), 1, "{by_charge:?}");
    assert_eq!(by_charge[0].0.as_deref(), Some(names(tag).1.as_str()));
    // One turn in each Agent's own hour.
    assert_eq!((kept.turns.len(), kept.triage.turns.len()), (1, 1));
    // Two Runs, each under its own name.
    assert_eq!(
        calls(&triage).iter().filter(|c| c.how == "start").count(),
        1
    );
    assert_eq!(
        calls(&charge).iter().filter(|c| c.how == "start").count(),
        1
    );
    charges::close_all(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn triage_calling_a_tool_that_acts_is_refused_and_nothing_changes() {
    let root = tempfile::tempdir().unwrap();
    let tag = "y3";
    let state = triaged(root.path(), tag, "stuck_run_lost_after = 0\n");
    let (charge, triage) = (key(tag), triage_key(tag));
    let trying = triage.clone();
    acting(triage.clone(), move |tools, event| {
        if event["kind"] != "stuck" {
            return;
        }
        let mission = event["detail"]["mission"].clone();
        for (tool, arguments) in [
            (
                "settle_mission",
                json!({ "mission": mission, "outcome": "failed", "reason": "triage tried" }),
            ),
            ("retry_mission", json!({ "mission": mission })),
            (
                "cancel_mission",
                json!({ "mission": mission, "reason": "triage tried" }),
            ),
            (
                "send_cable",
                json!({
                    "scope": "agent", "target": "007", "body": "hello",
                    "idempotency_key": "triage-1",
                }),
            ),
            ("notify_person", json!({ "title": "t", "text": "x" })),
        ] {
            call(tools, &trying, tool, arguments);
        }
        // A wake that carries a stuck Mission is the charge's own Agent's to settle.
        call(
            tools,
            &trying,
            "settle_wake",
            json!({ "summary": "all well" }),
        );
        call(
            tools,
            &trying,
            "escalate",
            json!({ "reason": "a lost Run" }),
        );
        // A decision is made once.
        call(
            tools,
            &trying,
            "settle_wake",
            json!({ "summary": "changed my mind" }),
        );
    });
    acting(charge.clone(), |_, _| {});
    let operation = names(tag).0;
    let mission = seed_dark(&state, &operation, "y3-a");

    tend_until(&state, "the charge's Agent is woken", || {
        !heard(&charge, "triage").is_empty()
    })
    .await;

    for tool in [
        "settle_mission",
        "retry_mission",
        "cancel_mission",
        "send_cable",
        "notify_person",
    ] {
        let answer = &answered(&triage, tool)[0];
        assert!(
            answer.contains("never acts") && answer.contains("escalate"),
            "{tool}: {answer}"
        );
    }
    let settle = answered(&triage, "settle_wake");
    assert!(
        settle[0].contains("refused") && settle[0].contains("stuck"),
        "{settle:?}"
    );
    assert!(settle[1].contains("refused"), "{settle:?}");
    assert!(answered(&triage, "escalate")[0].contains("escalated"));
    // What it can use is what it reads and decides with.
    assert_eq!(
        tools_of(&triage),
        [
            "board",
            "charge_detail",
            "escalate",
            "mission_detail",
            "settle_wake",
            "station_report"
        ]
    );
    // Nothing was acted on: the Mission is as it was, no act was audited, no Cable was sent.
    assert_eq!(audits(&state, "mission.settle"), 0);
    assert_eq!(audits(&state, "mission.retry"), 0);
    let filed = state.intake.filed_brief(&mission).unwrap().unwrap();
    assert_ne!(filed.state, "failed");
    charges::close_all(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_two_agents_hours_are_separate_settings_and_triage_waits_for_its_own() {
    let root = tempfile::tempdir().unwrap();
    let tag = "y4";
    // The charge's own Agent may take no turn at all; triage may take one an hour.
    let state = triaged(
        root.path(),
        tag,
        "wake_every = 1\nwake_every_idle = 1\nmax_turns_per_hour = 0\ntriage_turns_per_hour = 1\n",
    );
    let (charge, triage) = (key(tag), triage_key(tag));
    acting(charge.clone(), |_, _| {});
    let settling = triage.clone();
    acting(triage.clone(), move |tools, event| {
        if event["kind"] == "timer" {
            call(
                tools,
                &settling,
                "settle_wake",
                json!({ "summary": "quiet" }),
            );
        }
    });

    tend_until(&state, "triage settles once and the hour is spent", || {
        state
            .intake
            .charge(&scope(tag))
            .unwrap()
            .is_some_and(|record| {
                record.logbook.iter().any(|entry| {
                    entry.kind == "quota" && entry.text.contains("triage_turns_per_hour")
                })
            })
    })
    .await;
    tend_for(&state, 60).await;
    let kept = record(&state, tag);
    assert_eq!(kept.triage.turns.len(), 1, "one triage turn in the hour");
    assert_eq!(logged_by(&kept, "triage").len(), 1);
    assert!(kept.turns.is_empty());
    assert!(calls(&charge).is_empty());
    assert!(
        !kept
            .logbook
            .iter()
            .any(|entry| entry.text.contains("max_turns_per_hour")),
        "the charge's own hour was never the one spent"
    );
    charges::close_all(&state).await;
}
