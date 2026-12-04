//! What a charge is woken with, recorded byte for byte: each kind of event as its Agent is shown
//! it, and the area summary, the stuck detail and the report duty a wake is built from.

use serde_json::json;

use super::keep::seed;
use super::station::{kit, names_of};
use super::*;
use crate::directorates::m::charges::ChargeScope;
use crate::directorates::m::mission::MissionState;
use crate::directorates::registry::store::Brief;
use crate::station::server::head_of_station::tests::{lease_mission, start};

/// The members a clock, a counter or a generator sets.
const CLOCK: &[&str] = &[
    "at",
    "since",
    "asked_at",
    "stuck_for_secs",
    "quiet_secs",
    "last_check_in",
];

fn masked(text: &str) -> String {
    crate::golden::calm(&crate::golden::mask(text, CLOCK))
}

fn brief(operation: &str, id: &str, body: &str) -> Brief {
    serde_json::from_value(json!({
        "title": format!("title of {id}"), "id": id, "source": "test",
        "operation": operation, "body": body,
    }))
    .unwrap()
}

/// A Source item the Operation's Reports hold, open.
fn item(id: &str) -> crate::SourceItem {
    crate::SourceItem {
        id: id.to_owned(),
        title: format!("title of {id}"),
        body: "It fails.".to_owned(),
        url: Some("https://example.invalid/1".to_owned()),
        labels: vec!["bug".to_owned()],
        author: Some("reporter".to_owned()),
        updated: "2026-01-01T00:00:00Z".to_owned(),
        code: None,
        code_tag: None,
        event: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_operations_charge_is_woken_with_its_events_as_recorded() {
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("e1", "stn-e1");
    let state = kit(
        root.path(),
        tag,
        station,
        ("stuck_run_lost_after = 0\n", false),
        "",
    );
    let operation = names_of(tag);
    let scope = scope(tag);
    state
        .intake
        .claim_charge(
            &scope,
            &format!("k{tag}"),
            station,
            Duration::from_secs(600),
        )
        .unwrap();
    control(&state, tag, "look at the board");
    state.intake.restart_charge(&scope, "person-2").unwrap();
    seed(&state, &operation, station, "lost-e1", "lost");
    let judged = brief(&operation, "ver-e1", "the brief of ver-e1");
    state.intake.submit_brief(&judged).unwrap();
    seed(&state, &operation, station, &judged.key(), "verifying");
    crate::directorates::registry::source_items::offer(
        state.intake.as_ref(),
        &operation,
        "github",
        &item("o/r#1"),
        100.0,
    )
    .unwrap();

    let mut text = String::new();
    text.push_str(&format!(
        "== wake\n{}\n",
        masked(&charges::wake_text(&state, &scope).await)
    ));

    let charge = state.roster.charges().get(&scope).cloned().unwrap();
    let (looking, asked) = (state.clone(), charge.clone());
    let survey = tokio::task::spawn_blocking(move || {
        charges::area::survey(&looking, &asked, &mut BTreeMap::new(), unix_now())
    })
    .await
    .unwrap();
    text.push_str(&format!(
        "== summary\n{}\n",
        masked(&serde_json::to_string_pretty(&survey.summary()).unwrap())
    ));
    let (looking, asked) = (state.clone(), charge);
    let duty = tokio::task::spawn_blocking(move || charges::area::report_duty(&looking, &asked))
        .await
        .unwrap();
    text.push_str(&format!(
        "== duty\n{}\n",
        masked(&serde_json::to_string_pretty(&duty).unwrap())
    ));
    crate::golden::check("charge_events_operation.txt", &text);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stations_charge_is_woken_with_its_health_events_as_recorded() {
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("e2", "stn-e2");
    let sources = "sources = { gh = { provider = \"github\", repo = \"o/r\", token_env = \"AI6_TEST_NONE\" } }\n";
    let state = kit(root.path(), tag, station, ("", false), sources);
    let operation = names_of(tag);
    for id in ["stall-stuck-e2", "stall-working-e2"] {
        lease_mission(&state, &operation, id);
        start(&state, id).await;
        state
            .missions
            .lock()
            .unwrap()
            .transition(id, MissionState::Working)
            .unwrap();
    }
    state.runs.lock().unwrap()["stall-stuck-e2"]
        .watchdog
        .backdate(Duration::from_secs(3_600));
    let refuse = |_: &str,
                  _: &crate::station::sources::SourceSettings|
     -> Result<Box<dyn crate::Tracker>, String> {
        Err("401 bad credentials".to_owned())
    };
    crate::station::server::health::run_canaries_with(&state, 1_000.0, &refuse);

    let scope = ChargeScope::Station(station.to_owned()).to_string();
    let text = charges::wake_text(&state, &scope).await;
    assert!(text.contains("run-stalled"), "{text}");
    assert!(text.contains("source-write-failing"), "{text}");
    crate::golden::check("charge_events_station.txt", &masked(&text));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ms_charge_is_woken_with_its_health_events_as_recorded() {
    use crate::directorates::registry::quarantine::Quarantine;
    use crate::directorates::registry::sleepers::SleeperMark;
    let _only = super::station::M_CHARGE.lock().await;
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("e3", "stn-e3");
    let operation = names_of(tag);
    let extra = format!(
        "sources = {{ tracker = {{ provider = \"tracker\", interval_secs = 3600 }} }}\n\
         [operation.{operation}.sleepers.deps]\nschedule = \"0 3 * * *\"\n\
         title = \"Update dependencies\"\nprompt = \"Update the lockfile.\"\n"
    );
    let state = kit(
        root.path(),
        tag,
        station,
        (
            "stuck_charge_after = 0\nsleeper_unsettled_after = 0\n",
            true,
        ),
        &extra,
    );
    // A standing order whose window did not fire.
    let order = state.roster.operation(&operation).unwrap().sleepers["deps"].clone();
    state
        .intake
        .authorize_sleeper(&operation, "deps", &order, "operator", 1_000)
        .unwrap();
    let mark = SleeperMark {
        since: 1_000,
        window: 90_000,
        settled: false,
        why: Some("the last run was in flight".to_owned()),
    };
    assert!(
        state
            .intake
            .mark_sleeper(&operation, "deps", &mark)
            .unwrap()
    );
    // An Agent quarantined, with a Mission held in its lane.
    lease_mission(&state, &operation, "held-e3");
    start(&state, "held-e3").await;
    state
        .missions
        .lock()
        .unwrap()
        .transition("held-e3", MissionState::Quarantined)
        .unwrap();
    state
        .intake
        .quarantine_agent(&Quarantine::new(
            "M",
            Some(operation.clone()),
            "it kept failing",
            "operator",
            50.0,
        ))
        .unwrap();

    // The Operation's charge was claimed by a Station that then went dark.
    state
        .intake
        .claim_charge(
            &scope(tag),
            &format!("k{tag}"),
            "gone-station",
            Duration::from_millis(1),
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(30));
    // A poll that began long ago and never ended.
    state.charges.polls.begin(
        &format!("{operation}/tracker"),
        Duration::from_secs(3_600),
        unix_now() - 1_000.0,
    );
    let text = charges::wake_text(&state, "m").await;
    for wanted in [
        "source-poll-frozen",
        "sleeper-unsettled",
        "quarantine",
        "charge-lapsed",
    ] {
        assert!(text.contains(wanted), "{wanted}: {text}");
    }
    let mut recorded = format!("== wake\n{}\n", masked(&text));

    // The stuck detail of a charge that is itself stuck.
    let m = state.roster.charges().get("m").cloned().unwrap();
    let looking = state.clone();
    let survey = tokio::task::spawn_blocking(move || {
        charges::area::survey(&looking, &m, &mut BTreeMap::new(), unix_now())
    })
    .await
    .unwrap();
    for stuck in &survey.stuck {
        recorded.push_str(&format!(
            "== stuck {}\n{}\n",
            stuck.condition,
            masked(
                &serde_json::to_string_pretty(&charges::area::stuck_detail(stuck, unix_now()))
                    .unwrap()
            )
        ));
    }
    crate::golden::check("charge_events_m.txt", &recorded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timer_wake_carries_the_summary_of_the_area_as_recorded() {
    let root = tempfile::tempdir().unwrap();
    let tag = "e4";
    let state = station(root.path(), tag, "test", "wake_every = 1\n", "");
    let operation = names_of(tag);
    seed(&state, &operation, "test", "work-e4", "working");
    charges::tend(&state, false, true).await;
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    tend_until(&state, "the timer wake", || {
        calls(&key(tag))
            .iter()
            .any(|call| call.text.contains("\"timer\""))
    })
    .await;
    let timed = calls(&key(tag))
        .into_iter()
        .find(|call| call.text.contains("\"timer\""))
        .unwrap();
    charges::close_all(&state).await;
    crate::golden::check("charge_event_timer.txt", &masked(&timed.text));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verifying_mission_with_no_brief_is_shown_as_recorded() {
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("e5", "stn-e5");
    let state = kit(root.path(), tag, station, ("", false), "");
    let operation = names_of(tag);
    seed(&state, &operation, station, "ver-e5", "verifying");
    let text = charges::wake_text(&state, &scope(tag)).await;
    assert!(text.contains("\"brief\": null"), "{text}");
    crate::golden::check("charge_events_verifying_bare.txt", &masked(&text));
}
