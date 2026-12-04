//! The Station's charge and M's charge with a stand-in harness: an Operation's 00 asks a Station
//! for a Theater and its charge answers, a stalled Run's claim is surrendered, a frozen Source poll
//! is flagged on M's board, and a restarted Station resumes both charges. The stand-ins call the
//! real tools over the real endpoints, as a model would.

use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::decides::{Tools, events_of};
use super::*;
use crate::directorates::m::charges::ChargeScope;
use crate::directorates::m::mission::MissionState;
use crate::directorates::registry::reports::{ReportFilter, ReportScope};
use crate::directorates::registry::sources::SourceBatch;
use crate::station::server::head_of_station::tests::{lease_mission, start};
use crate::station::server::resources;
use crate::station::sources::SourceDesk;
use crate::{Source, SourcePoll};

/// Only one test at a time keeps M's charge: its Run name is the same in every Station.
pub(super) static M_CHARGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Every event a stand-in was woken for, with the charge's Run name, and what each tool answered.
pub(super) static HEARD: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());
static ANSWERED: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
pub(super) static TOOL_NAMES: Mutex<BTreeMap<String, Vec<String>>> = Mutex::new(BTreeMap::new());

/// Makes the charge `key` act on each event it is woken for: `handle` is given its tools and the
/// event.
pub(super) fn acting(key: String, handle: impl Fn(&Tools, &Value) + Send + Sync + 'static) {
    let handle = Arc::new(handle);
    let name = key.clone();
    TURNS.lock().unwrap().insert(
        key,
        Arc::new(move |text: &str, environment: &BTreeMap<String, String>| {
            let events = events_of(text);
            if events.is_empty() {
                return;
            }
            let (key, environment, handle) = (name.clone(), environment.clone(), handle.clone());
            std::thread::spawn(move || {
                let tools = Tools::connect(&key, &environment);
                TOOL_NAMES
                    .lock()
                    .unwrap()
                    .insert(key.clone(), tools.names());
                for event in &events {
                    HEARD.lock().unwrap().push((key.clone(), event.clone()));
                    handle(&tools, event);
                }
                let _ = tools.runtime.block_on(tools.client.cancel());
            })
            .join()
            .unwrap();
        }),
    );
}

/// Calls `tool` as the charge `key` and keeps what it answered.
pub(super) fn call(tools: &Tools, key: &str, tool: &str, arguments: Value) -> String {
    let answer = tools.call(tool, arguments);
    ANSWERED
        .lock()
        .unwrap()
        .push((key.to_owned(), tool.to_owned(), answer.clone()));
    answer
}

pub(super) fn heard(key: &str, kind: &str) -> Vec<Value> {
    HEARD
        .lock()
        .unwrap()
        .iter()
        .filter(|(who, event)| who == key && event["kind"] == kind)
        .map(|(_, event)| event["detail"].clone())
        .collect()
}

pub(super) fn answered(key: &str, tool: &str) -> Vec<String> {
    ANSWERED
        .lock()
        .unwrap()
        .iter()
        .filter(|(who, called, _)| who == key && called == tool)
        .map(|(_, _, answer)| answer.clone())
        .collect()
}

pub(super) fn audits(state: &DaemonState, action: &str) -> usize {
    state
        .intake
        .audit_records()
        .unwrap()
        .iter()
        .filter(|record| record.action == action)
        .count()
}

/// A Station `station` whose Operation `TAG` has a charge, whose own charge is kept by Agent
/// `sTAG` and, with `with_m`, whose M's charge by `mTAG`. Agent `M` runs Missions on the
/// recorder; `operation` adds to the Operation's table or follows it with another.
pub(super) fn kit(
    root: &Path,
    tag: &str,
    station: &str,
    (station_settings, with_m): (&str, bool),
    operation: &str,
) -> DaemonState {
    let charge_agent = |id: String| {
        format!(
            "[agent.{id}]\nhandler = \"mock-charge\"\nclearance = \"00\"\n\
             [agent.{id}.env]\nMOCK_CHARGE = \"1\"\n"
        )
    };
    let agents = format!(
        "{}{}[agent.M]\nhandler = \"mock-recorder\"\nclearance = \"field\"\n",
        charge_agent(format!("s{tag}")),
        charge_agent(format!("m{tag}")),
    );
    // The settings land in the Operation's charge table too, which comes first.
    let mut settings = format!(
        "{station_settings}\n[charge.\"station:{station}\"]\nagent = \"s{tag}\"\n\
         wake_every = \"none\"\n{station_settings}\n"
    );
    if with_m {
        settings.push_str(&format!(
            "[charge.m]\nagent = \"m{tag}\"\nwake_every = \"none\"\npoll_frozen_after = 1\n\
             {station_settings}\n"
        ));
    }
    station_with(
        root,
        tag,
        station,
        &settings,
        "",
        &Extra {
            agents: &agents,
            operation,
            ..Extra::default()
        },
    )
}

pub(super) fn station_key(station: &str) -> String {
    charges::run_key(&ChargeScope::Station(station.to_owned()))
}

pub(super) fn wake(state: &DaemonState, scope: &str, note: &str) {
    state
        .intake
        .request_charge_wake(scope, "person-1", note)
        .unwrap();
}

pub(super) fn turns_of(state: &DaemonState, scope: &str) -> usize {
    state.intake.charge(scope).unwrap().map_or(0, |record| {
        record
            .logbook
            .iter()
            .filter(|entry| entry.kind == "turn" && !entry.text.contains("took no turn"))
            .count()
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_00_asks_the_station_for_a_theater_and_its_charge_answers_with_the_theater_or_the_reason()
{
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("r1", "stn-r1");
    let operation = "[operation.OUT]\nstations = [\"elsewhere\"]\n";
    let state = kit(root.path(), tag, station, ("", false), operation);
    crate::station::server::publish_station_check_in(&state);
    let (op_key, st_key) = (key(tag), station_key(station));

    // The 00 asks when a person's word says what to ask; the Station's charge provides what the
    // Station's own check says it can, and gives the check's reason for what it cannot.
    let asker = op_key.clone();
    acting(op_key.clone(), move |tools, event| {
        if event["kind"] != "control" {
            return;
        }
        let note = event["detail"]["note"].as_str().unwrap_or_default();
        if let Some(spec) = note.strip_prefix("ask ") {
            call(
                tools,
                &asker,
                "request_resources",
                serde_json::from_str(spec).unwrap(),
            );
        }
    });
    let answerer = st_key.clone();
    acting(st_key.clone(), move |tools, event| {
        if event["kind"] != "request" {
            return;
        }
        let (request, check) = (
            &event["detail"]["request"],
            &event["detail"]["station_check"],
        );
        let provide = check.get("can_provide").is_some();
        call(
            tools,
            &answerer,
            "answer_request",
            json!({
                "request": request["id"], "operation": request["operation"],
                "kind": request["kind"], "name": request["name"],
                "decision": if provide { "provide" } else { "refuse" },
                "reason": check["cannot_provide"],
            }),
        );
    });

    charges::tend(&state, false, true).await;
    assert!(
        state.charges.is_live(&scope(tag)) && state.charges.is_live(&format!("station:{station}"))
    );
    wake(
        &state,
        &scope(tag),
        r#"ask {"kind":"theater","name":"local","detail":"to build","idempotency_key":"ask-1"}"#,
    );
    tend_until(&state, "the 00 is told the Theater", || {
        !heard(&op_key, "resources").is_empty()
    })
    .await;
    let told = &heard(&op_key, "resources")[0]["answer"];
    assert_eq!(told["answer"], "provided", "{told}");
    assert_eq!(told["provided"]["theater"], "local", "{told}");
    assert_eq!(told["request"], "ask-1");
    assert_eq!(told["station"], station);

    // A Theater the Station does not reach is refused, with why.
    wake(
        &state,
        &scope(tag),
        r#"ask {"kind":"theater","name":"gpu-box","detail":"to train","idempotency_key":"ask-2"}"#,
    );
    tend_until(&state, "the 00 is told why not", || {
        heard(&op_key, "resources").len() == 2
    })
    .await;
    let told = &heard(&op_key, "resources")[1]["answer"];
    assert_eq!(told["answer"], "refused", "{told}");
    assert!(
        told["reason"].as_str().unwrap().contains("not fitted"),
        "{told}"
    );
    assert_eq!(told["request"], "ask-2");

    // Both are audited, and each tool exists only for its own charge.
    assert_eq!(audits(&state, "resources.requested"), 2);
    assert_eq!(audits(&state, "resources.answered"), 2);
    let names = |key: &str| TOOL_NAMES.lock().unwrap()[key].clone();
    assert!(names(&op_key).contains(&"request_resources".to_owned()));
    assert!(!names(&op_key).contains(&"answer_request".to_owned()));
    for tool in ["answer_request", "surrender_claim", "station_report"] {
        assert!(names(&st_key).contains(&tool.to_owned()), "{tool}");
    }
    assert!(!names(&st_key).contains(&"request_resources".to_owned()));
    assert_no_mission(&state, tag);

    // What the Station cannot give, it says so before it promises: outside the Operation's
    // allowance, an account no pool serves, and no place at all.
    let outside = resources::check(&state, "OUT", "theater", None).unwrap_err();
    assert!(
        outside.contains("outside the Operation's allowance"),
        "{outside}"
    );
    let agent = format!("k{tag}");
    let account = resources::check(&state, &names_of(tag), "account", Some(&agent)).unwrap();
    let account = serde_json::to_value(&account).unwrap();
    assert_eq!(account["pools"], json!([]), "{account}");
    let unknown = resources::check(&state, "NOPE", "capacity", None).unwrap_err();
    assert!(unknown.contains("not on the roster"), "{unknown}");
    let mut recorded = String::new();
    for (name, events) in [
        ("request events", heard(&st_key, "request")),
        ("resource events", heard(&op_key, "resources")),
    ] {
        for event in events {
            recorded.push_str(&format!(
                "== {name}\n{}\n",
                serde_json::to_string_pretty(&event).unwrap()
            ));
        }
    }
    for (key, tool) in [(&op_key, "request_resources"), (&st_key, "answer_request")] {
        for answer in answered(key, tool) {
            recorded.push_str(&format!("== {tool} replied\n{answer}\n"));
        }
    }
    fn shown<T: serde::Serialize>(answer: Result<T, String>) -> String {
        match answer {
            Ok(value) => serde_json::to_string_pretty(&value).unwrap(),
            Err(reason) => format!("refused: {reason}"),
        }
    }
    let operation = names_of(tag);
    for (kind, name) in [
        ("theater", Some("local")),
        ("theater", None),
        ("theater", Some("nowhere")),
        ("agent", Some(agent.as_str())),
        ("agent", None),
        ("capacity", None),
        ("account", Some(agent.as_str())),
        ("account", None),
        ("bogus", None),
    ] {
        recorded.push_str(&format!(
            "== check {kind} {name:?}\n{}\n",
            shown(resources::check(&state, &operation, kind, name))
        ));
    }
    crate::golden::check("resources_replies.txt", &recorded);
    charges::close_all(&state).await;
}

/// [`tend_until`] on the Headquarters Station, which keeps M's charge.
pub(super) async fn headquarters_until(
    state: &DaemonState,
    what: &str,
    mut done: impl FnMut() -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(90);
    while !done() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        charges::tend(state, true, true).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub(super) fn names_of(tag: &str) -> String {
    names(tag).0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_with_no_room_says_busy_and_a_charge_that_promises_more_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("r5", "stn-r5");
    let mut state = kit(root.path(), tag, station, ("", false), "");
    state.max_concurrent_missions = 0;
    crate::station::server::publish_station_check_in(&state);
    let busy = resources::check(&state, &names_of(tag), "capacity", None).unwrap_err();
    assert!(!busy.is_empty());

    // The charge says "provide"; the Station checks and answers a refusal with its own reason.
    charges::tend(&state, false, true).await;
    let asking = resources::ResourceDesk::new(
        state.clone(),
        ChargeScope::Operation(names_of(tag)),
        format!("k{tag}"),
    );
    let asked = tokio::task::spawn_blocking(move || {
        asking.ask(resources::Asked {
            kind: "capacity".to_owned(),
            name: None,
            detail: None,
            station: None,
            key: Some("r".to_owned()),
        })
    })
    .await
    .unwrap();
    asked.unwrap();
    let desk = crate::station::server::head_of_station::Desk::new(state.clone(), format!("s{tag}"));
    let answered = tokio::task::spawn_blocking({
        let operation = names_of(tag);
        move || {
            desk.answer(resources::Answering {
                request: "r".to_owned(),
                operation,
                kind: "capacity".to_owned(),
                name: None,
                decision: "provide".to_owned(),
                reason: Some("sure".to_owned()),
            })
        }
    })
    .await
    .unwrap();
    // The Operation's charge has run, so the answer is left for it.
    let answered = answered.unwrap();
    assert_eq!(answered.answer, "refused", "{answered:?}");
    assert_eq!(answered.reason, Some(busy));
    charges::close_all(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_to_a_request_nobody_made_is_refused_and_audited() {
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("r8", "stn-r8");
    let state = kit(root.path(), tag, station, ("", false), "");
    charges::tend(&state, false, true).await;
    let answer = |request: &str, operation: String| {
        let desk =
            crate::station::server::head_of_station::Desk::new(state.clone(), format!("s{tag}"));
        let request = request.to_owned();
        async move {
            tokio::task::spawn_blocking(move || {
                desk.answer(resources::Answering {
                    request,
                    operation,
                    kind: "capacity".to_owned(),
                    name: None,
                    decision: "refuse".to_owned(),
                    reason: Some("no".to_owned()),
                })
            })
            .await
            .unwrap()
        }
    };

    // Nothing was asked, so nothing is answered: the Operation's charge is left alone.
    let refused = answer("made-up", names_of(tag)).await.unwrap_err();
    assert!(refused.contains("was not asked"), "{refused}");
    assert_eq!(audits(&state, "resources.answer_refused"), 1);
    assert_eq!(audits(&state, "resources.answered"), 0);
    assert!(
        state
            .intake
            .charge(&scope(tag))
            .unwrap()
            .is_none_or(|record| record.controls.is_empty()),
        "no wake reached the Operation's charge"
    );

    // Another Operation's request of this Station is not this Operation's.
    let asking = resources::ResourceDesk::new(
        state.clone(),
        ChargeScope::Operation(names_of(tag)),
        format!("k{tag}"),
    );
    tokio::task::spawn_blocking(move || {
        asking.ask(resources::Asked {
            kind: "capacity".to_owned(),
            name: None,
            detail: None,
            station: None,
            key: Some("real".to_owned()),
        })
    })
    .await
    .unwrap()
    .unwrap();
    let other = answer("real", "OTHER".to_owned()).await.unwrap_err();
    assert!(other.contains("was not asked"), "{other}");
    assert_eq!(audits(&state, "resources.answer_refused"), 2);

    // The request that was made is answered.
    answer("real", names_of(tag)).await.unwrap();
    assert_eq!(audits(&state, "resources.answered"), 1);
    charges::close_all(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_planted_stall_is_surrendered_by_the_station_charge() {
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("r2", "stn-r2");
    let state = kit(root.path(), tag, station, ("", false), "");
    let st_key = station_key(station);
    let acting_key = st_key.clone();
    acting(st_key.clone(), move |tools, event| {
        if event["kind"] == "health" && event["detail"]["flag"] == "run-stalled" {
            call(
                tools,
                &acting_key,
                "surrender_claim",
                json!({ "mission": event["detail"]["mission"], "reason": "no output for an hour" }),
            );
        }
    });
    let operation = names_of(tag);
    let (stuck, working) = ("stall-stuck-r2", "stall-working-r2");
    for id in [stuck, working] {
        lease_mission(&state, &operation, id);
        start(&state, id).await;
        state
            .missions
            .lock()
            .unwrap()
            .transition(id, MissionState::Working)
            .unwrap();
    }
    // One Run has made no progress for an hour; the other has just spoken.
    state.runs.lock().unwrap()[stuck]
        .watchdog
        .backdate(Duration::from_secs(3_600));

    charges::tend(&state, false, true).await;
    tend_until(&state, "the stall is surrendered", || {
        !answered(&st_key, "surrender_claim").is_empty()
    })
    .await;
    let said = answered(&st_key, "surrender_claim").remove(0);
    assert!(said.contains(stuck) && !said.contains("refused"), "{said}");
    // The seconds it had been quiet are a clock's.
    let shown = said
        .split_once("\"quiet_secs\":")
        .map(|(head, tail)| {
            format!(
                "{head}\"quiet_secs\":<n>{}",
                tail.trim_start_matches(|c: char| c.is_ascii_digit())
            )
        })
        .unwrap_or_else(|| said.clone());
    crate::golden::check(
        "station_surrender_reply.txt",
        &format!(
            "{shown}
"
        ),
    );
    assert!(
        !state.runs.lock().unwrap().contains_key(stuck),
        "its Run stopped"
    );
    let after = state.missions.lock().unwrap().get(stuck).unwrap().state;
    assert_eq!(
        after,
        MissionState::Abandoned,
        "its brief goes back to the queue"
    );
    assert!(
        state
            .intake
            .list_new()
            .unwrap()
            .iter()
            .any(|brief| brief.id == stuck),
        "queued again for placement"
    );
    assert_eq!(audits(&state, "head_of_station.surrendered"), 1);
    // The Run that made progress was never told of, and the Station refuses to end it.
    assert!(
        heard(&st_key, "health")
            .iter()
            .all(|event| event["mission"] != working)
    );
    let desk = crate::station::server::head_of_station::Desk::new(state.clone(), format!("s{tag}"));
    let refused = tokio::task::spawn_blocking(move || desk.surrender(working, None))
        .await
        .unwrap()
        .unwrap_err();
    assert!(refused.contains("made progress"), "{refused}");
    assert!(state.runs.lock().unwrap().contains_key(working));
    state.stopping.store(true, Ordering::Release);
    charges::close_all(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_write_check_reaches_the_station_charge_once_and_station_report_lists_it() {
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("r6", "stn-r6");
    let sources = "sources = { gh = { provider = \"github\", repo = \"o/r\", token_env = \"AI6_TEST_NONE\" } }
";
    let state = kit(root.path(), tag, station, ("", false), sources);
    let st_key = station_key(station);
    let reading = st_key.clone();
    acting(st_key.clone(), move |tools, event| {
        if event["kind"] == "health" && event["detail"]["flag"] == "source-write-failing" {
            call(tools, &reading, "station_report", json!({}));
        }
    });
    let refuse = |_: &str,
                  _: &crate::station::sources::SourceSettings|
     -> Result<Box<dyn crate::Tracker>, String> {
        Err("401 bad credentials".to_owned())
    };
    let now = unix_now();
    crate::station::server::health::run_canaries_with(&state, now, &refuse);

    charges::tend(&state, false, true).await;
    tend_until(&state, "the charge is told the write check failed", || {
        !heard(&st_key, "health").is_empty()
    })
    .await;
    let told = heard(&st_key, "health");
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["flag"], "source-write-failing");
    assert_eq!(told[0]["source"], format!("{}/gh", names_of(tag)));
    assert!(told[0]["why"].as_str().unwrap().contains("401"), "{told:?}");
    tend_until(&state, "the report is read", || {
        !answered(&st_key, "station_report").is_empty()
    })
    .await;
    let report = answered(&st_key, "station_report").remove(0);
    assert!(
        report.contains("source_writes") && report.contains("401"),
        "{report}"
    );

    // The next check, an interval later, fails the same way: the charge is not told again.
    crate::station::server::health::run_canaries_with(&state, now + 3_600.0, &refuse);
    for _ in 0..5 {
        charges::tend(&state, false, true).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(heard(&st_key, "health").len(), 1);
    state.stopping.store(true, Ordering::Release);
    charges::close_all(&state).await;
}

/// A Source that does not answer until it is let go.
struct Frozen(Arc<AtomicBool>);

impl Source for Frozen {
    fn poll(&self, _request: SourcePoll) -> Result<SourceBatch, ProviderError> {
        while !self.0.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(SourceBatch {
            items: Vec::new(),
            cursor: None,
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frozen_source_poll_is_flagged_on_ms_board_by_its_charge() {
    let _only = M_CHARGE.lock().await;
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("r3", "stn-r3");
    let sources = "sources = { tracker = { provider = \"tracker\", interval_secs = 3600 } }\n";
    let state = kit(root.path(), tag, station, ("", true), sources);
    let m_key = charges::run_key(&ChargeScope::M);
    let flagging = m_key.clone();
    acting(m_key.clone(), move |tools, event| {
        if event["kind"] == "health" && event["detail"]["flag"] == "source-poll-frozen" {
            call(
                tools,
                &flagging,
                "raise_flag",
                json!({
                    "title": format!("Source {} is not polling", event["detail"]["source"]),
                    "text": event["detail"]["why"],
                    "severity": "warning",
                }),
            );
        }
    });

    // A poll that never returns holds up the desk, as a hung tracker does.
    let release = Arc::new(AtomicBool::new(false));
    let polling = {
        let (state, release) = (state.clone(), release.clone());
        std::thread::spawn(move || {
            let desk =
                SourceDesk::new("test", Default::default()).with_board(state.charges.polls.clone());
            let source = release.clone();
            let build = move |_: &str,
                              _: &crate::station::sources::SourceSettings|
                  -> Result<Box<dyn Source>, String> {
                Ok(Box::new(Frozen(source.clone())))
            };
            let no_tracker =
                |_: &str, _: &crate::station::sources::SourceSettings| Err("no tracker".to_owned());
            desk.run_with(&state.roster, state.intake.as_ref(), &build, &no_tracker);
        })
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while state
        .charges
        .polls
        .frozen(unix_now() + 3.0, Duration::from_secs(1))
        .is_empty()
    {
        assert!(Instant::now() < deadline, "the poll never began");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    charges::tend(&state, true, true).await;
    assert!(
        state.charges.is_live("m"),
        "M's charge runs on the Headquarters Station"
    );
    headquarters_until(&state, "M's charge flags the poll", || {
        !answered(&m_key, "raise_flag").is_empty()
    })
    .await;
    let flags = state
        .intake
        .reports(&ReportFilter::all().in_scope(ReportScope::M))
        .unwrap();
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert!(flags[0].title.contains("R3/tracker"), "{}", flags[0].title);
    assert!(TOOL_NAMES.lock().unwrap()[&m_key].contains(&"raise_flag".to_owned()));
    assert_eq!(audits(&state, "flag.raised"), 1);
    // It acts through the flag alone: no Mission, brief or placement came of it.
    assert!(state.intake.list_new().unwrap().is_empty());

    release.store(true, Ordering::Release);
    polling.join().unwrap();
    assert!(
        state
            .charges
            .polls
            .frozen(unix_now(), Duration::from_secs(1))
            .is_empty(),
        "a poll that returned is not frozen"
    );
    charges::close_all(&state).await;
}

/// What `key` was told of Operation `operation`'s standing orders not firing.
fn told_of_sleepers(key: &str, operation: &str) -> Vec<Value> {
    heard(key, "health")
        .into_iter()
        .filter(|detail| detail["flag"] == "sleeper-unsettled" && detail["operation"] == operation)
        .collect()
}

/// A Station whose Operation has a standing order `deps` that was approved and whose window has
/// not fired, with M's charge told after `after` (a setting's value).
fn stuck_sleeper(root: &Path, tag: &str, station: &str, after: &str) -> DaemonState {
    use crate::directorates::registry::sleepers::SleeperMark;
    let sleepers = "[operation.__.sleepers.deps]\nschedule = \"0 3 * * *\"\n\
                    title = \"Update dependencies\"\nprompt = \"Update the lockfile.\"\n"
        .replace("__", &names_of(tag));
    let settings = format!("sleeper_unsettled_after = {after}\n");
    let state = kit(root, tag, station, (&settings, true), &sleepers);
    let operation = names_of(tag);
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
    state
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_standing_order_that_stopped_firing_wakes_ms_charge_once() {
    let _only = M_CHARGE.lock().await;
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("r9", "stn-r9");
    let state = stuck_sleeper(root.path(), tag, station, "1");
    let m_key = charges::run_key(&ChargeScope::M);
    let flagging = m_key.clone();
    acting(m_key.clone(), move |tools, event| {
        if event["kind"] == "health" && event["detail"]["flag"] == "sleeper-unsettled" {
            call(
                tools,
                &flagging,
                "raise_flag",
                json!({
                    "title": format!("Sleeper {} is not firing", event["detail"]["sleeper"]),
                    "text": event["detail"]["why"],
                    "severity": "warning",
                }),
            );
        }
    });
    charges::tend(&state, true, true).await;
    headquarters_until(&state, "M's charge flags the order", || {
        audits(&state, "flag.raised") == 1
    })
    .await;
    let told = told_of_sleepers(&m_key, &names_of(tag));
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["sleeper"], "deps");
    assert_eq!(told[0]["why"], "the last run was in flight");
    assert_eq!(audits(&state, "flag.raised"), 1);

    // Still stuck, but it has been told: no second wake for the same stretch.
    for _ in 0..5 {
        charges::tend(&state, true, true).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(told_of_sleepers(&m_key, &names_of(tag)).len(), 1);
    state.stopping.store(true, Ordering::Release);
    charges::close_all(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_standing_order_is_not_flagged_when_the_setting_is_none_or_it_has_settled() {
    use crate::directorates::registry::sleepers::SleeperMark;
    let _only = M_CHARGE.lock().await;
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("ra", "stn-ra");
    let state = stuck_sleeper(root.path(), tag, station, "\"none\"");
    let m_key = charges::run_key(&ChargeScope::M);
    acting(m_key.clone(), |_, _| {});
    for _ in 0..4 {
        charges::tend(&state, true, true).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        told_of_sleepers(&m_key, &names_of(tag)).is_empty(),
        "none turns it off"
    );
    state.stopping.store(true, Ordering::Release);
    charges::close_all(&state).await;

    // A settled window is not flagged whatever the threshold.
    let root = tempfile::tempdir().unwrap();
    let state = stuck_sleeper(root.path(), "rb", "stn-rb", "0");
    let mark = SleeperMark {
        since: 1_000,
        window: 90_000,
        settled: true,
        why: None,
    };
    state
        .intake
        .mark_sleeper(&names_of("rb"), "deps", &mark)
        .unwrap();
    for _ in 0..4 {
        charges::tend(&state, true, true).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(told_of_sleepers(&m_key, &names_of("rb")).is_empty());
    state.stopping.store(true, Ordering::Release);
    charges::close_all(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_station_resumes_both_charges() {
    let _only = M_CHARGE.lock().await;
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("r4", "stn-r4");
    let (st_scope, st_key) = (format!("station:{station}"), station_key(station));
    let m_key = charges::run_key(&ChargeScope::M);

    let before = kit(root.path(), tag, station, ("", true), "");
    charges::tend(&before, true, true).await;
    wake(&before, &st_scope, "first");
    wake(&before, "m", "first");
    headquarters_until(&before, "a turn of each", || {
        turns_of(&before, &st_scope) == 1 && turns_of(&before, "m") == 1
    })
    .await;
    let station_run = before
        .intake
        .charge(&st_scope)
        .unwrap()
        .unwrap()
        .provider_id
        .unwrap();
    let m_run = before
        .intake
        .charge("m")
        .unwrap()
        .unwrap()
        .provider_id
        .unwrap();
    drop(before);

    let after = kit(root.path(), tag, station, ("", true), "");
    charges::tend(&after, true, true).await;
    wake(&after, &st_scope, "after the restart");
    wake(&after, "m", "after the restart");
    headquarters_until(&after, "a turn of each after the restart", || {
        turns_of(&after, &st_scope) == 2 && turns_of(&after, "m") == 2
    })
    .await;
    for (key, run) in [(&st_key, &station_run), (&m_key, &m_run)] {
        let resumed: Vec<Call> = calls(key)
            .into_iter()
            .filter(|call| call.how == "resume")
            .collect();
        assert_eq!(resumed.len(), 1, "{key}: {resumed:?}");
        assert_eq!(&resumed[0].run, run, "{key} resumes its own Run");
        assert!(resumed[0].text.contains("after the restart"));
    }
    for scope in [&st_scope, "m"] {
        let kept = after.intake.charge(scope).unwrap().unwrap();
        assert_eq!(kept.fence, 1, "the same Station renews under its own token");
        assert!(kept.logbook.iter().any(|entry| entry.kind == "resumed"));
    }
    charges::close_all(&after).await;
}

/// A Station whose only Theater beyond `local` is a remote one labelled `os = freebsd`, running
/// Operation `TAG`, which wants `station_labels` and is bound to `bound` when given.
fn claim_state(root: &Path, tag: &str, station_labels: &str, bound: Option<&str>) -> DaemonState {
    let mut state = station_with(
        root,
        tag,
        &format!("stn-{tag}"),
        "",
        "",
        &Extra {
            operation: &format!(
                "station_labels = {station_labels}\n{}",
                bound.map_or(String::new(), |id| format!("theater = \"{id}\"\n"))
            ),
            ..Extra::default()
        },
    );
    state.station.theaters = Theaters::parse(
        "[theater.bsd]\naccess = { ssh = { host = \"bsd.example\" } }\nlabels = { os = \"freebsd\" }\n",
    )
    .unwrap();
    state
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_claims_an_operations_charge_when_one_of_its_theaters_meets_the_labels() {
    let root = tempfile::tempdir().unwrap();

    // The label is the Theater's, and the Operation is bound to that Theater.
    let state = claim_state(root.path(), "c1", "{ os = \"freebsd\" }", Some("bsd"));
    charges::tend(&state, false, true).await;
    assert!(state.charges.is_live(&scope("c1")));
    charges::close_all(&state).await;

    // Unbound, any Theater of the Station will do.
    let other = tempfile::tempdir().unwrap();
    let state = claim_state(other.path(), "c2", "{ os = \"freebsd\" }", None);
    charges::tend(&state, false, true).await;
    assert!(state.charges.is_live(&scope("c2")));
    charges::close_all(&state).await;

    // No Theater of this Station is a macOS one.
    let third = tempfile::tempdir().unwrap();
    let state = claim_state(third.path(), "c3", "{ os = \"macos\" }", None);
    charges::tend(&state, false, true).await;
    assert!(!state.charges.is_live(&scope("c3")));

    // A Theater the Station does not have is not one it can run through.
    let fourth = tempfile::tempdir().unwrap();
    let state = claim_state(fourth.path(), "c4", "{}", Some("nowhere"));
    charges::tend(&state, false, true).await;
    assert!(!state.charges.is_live(&scope("c4")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_charge_turn_after_a_roster_apply_spawns_on_the_new_roster() {
    use crate::directorates::m::config::{ConfigProvider, FileProvider};
    use crate::station::server::reload::LiveConfig;

    let root = tempfile::tempdir().unwrap();
    let tag = "rv";
    let mut state = station_with(
        root.path(),
        tag,
        "stn-rv",
        "",
        "MARK = \"old\"",
        &Extra::default(),
    );
    let source: Arc<dyn ConfigProvider> = Arc::new(FileProvider::new(root.path()));
    let snapshot = source.load(&state.station_id).unwrap();
    state.roster = Arc::new(snapshot.roster.clone());
    state.config = Arc::new(LiveConfig::new(
        source,
        &state.station_id,
        snapshot,
        state.roster.clone(),
        None,
    ));
    let before = state.config.status().revision;
    assert!(before.is_some());

    let marks = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = marks.clone();
    TURNS.lock().unwrap().insert(
        key(tag),
        Arc::new(move |_: &str, environment: &BTreeMap<String, String>| {
            seen.lock()
                .unwrap()
                .push(environment.get("MARK").cloned().unwrap_or_default());
        }),
    );
    let scope = scope(tag);
    charges::tend(&state, false, true).await;
    assert!(state.charges.is_live(&scope));
    wake(&state, &scope, "first");
    headquarters_until(&state, "the first turn", || turns_of(&state, &scope) == 1).await;

    let agents = root.path().join("agents.toml");
    let text = std::fs::read_to_string(&agents).unwrap();
    std::fs::write(&agents, text.replace("MARK = \"old\"", "MARK = \"new\"")).unwrap();
    assert!(
        crate::station::server::reload::poll(&state),
        "a revision applied"
    );
    let after = state.config.status().revision;
    assert_ne!(before, after, "the revision moved with the apply");

    // The warm session keeps the environment it started with; the next spawn is what the
    // revision changes.
    charges::close_all(&state).await;
    assert!(!state.charges.is_live(&scope));
    charges::tend(&state, false, true).await;
    wake(&state, &scope, "second");
    headquarters_until(&state, "the second turn", || turns_of(&state, &scope) == 2).await;
    assert_eq!(
        *marks.lock().unwrap(),
        ["old", "new"],
        "the revision {after:?} is the one spawned on"
    );
    TURNS.lock().unwrap().remove(&key(tag));
    charges::close_all(&state).await;
}

/// The Queued Cables waiting for `agent` as a whole, with no Run named.
fn queued_for(state: &DaemonState, agent: &str) -> Vec<String> {
    state
        .intake
        .cable_inbox(agent, None, 100, None)
        .unwrap()
        .into_iter()
        .filter(|cable| {
            cable.recipients().iter().any(|recipient| {
                recipient.agent() == agent
                    && recipient.run_id().is_none()
                    && recipient.state()
                        == crate::directorates::registry::cables::CableState::Queued
            })
        })
        .map(|cable| cable.id().to_owned())
        .collect()
}

#[cfg(feature = "cables-mcp")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_to_a_charge_that_never_took_a_turn_is_stored_pending_and_delivered_at_its_first_wake()
 {
    use crate::directorates::registry::cables::{
        CablePrincipal, CableScope, CableSendRequest, CableTarget,
    };
    let _only = M_CHARGE.lock().await;
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("p1", "stn-p1");
    // M's charge is kept by Agent `kp1`, which its Operation does not post, and sends and receives
    // its Cables in that Operation: with no Run yet, nothing but the roster says where it waits.
    let state = super::station_with(
        root.path(),
        tag,
        station,
        "wake_every = \"none\"\n\n[charge.m]\nagent = \"kp1\"\nwake_every = \"none\"\noperation = \"P1\"\n",
        "",
        &super::Extra {
            operation: "roster = [\"007\"]\n",
            ..super::Extra::default()
        },
    );
    let (operation, agent) = names(tag);
    let (key, scope) = (charges::run_key(&ChargeScope::M), "m".to_owned());
    acting(key.clone(), |_, _| {});
    charges::tend(&state, true, true).await;
    assert!(state.charges.is_live(&scope));
    let before = state.intake.charge(&scope).unwrap().unwrap();
    assert!(before.provider_id.is_none(), "the charge took no turn");

    // A person's assistant sends it a message, as the conversation does.
    let from = CablePrincipal::try_new(
        "007".to_owned(),
        operation.clone(),
        None,
        station.to_owned(),
        None,
        None,
    )
    .unwrap()
    .with_on_behalf_of("person-1".to_owned())
    .unwrap();
    state
        .cables
        .send(
            &from,
            CableSendRequest::new(
                CableTarget::try_new(CableScope::Agent, Some(agent.clone())).unwrap(),
                "please look at the build".to_owned(),
                "msg-1".to_owned(),
            ),
        )
        .expect("a configured charge's Agent is reachable before its first turn");
    assert_eq!(queued_for(&state, &agent).len(), 1, "stored Queued");
    assert!(
        state
            .intake
            .charge(&scope)
            .unwrap()
            .unwrap()
            .provider_id
            .is_none()
    );

    // The first wake hands it over as a cable event, and nothing is pending after.
    headquarters_until(&state, "the first turn", || turns_of(&state, &scope) == 1).await;
    let told = heard(&key, "cable");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].to_string().contains("please look at the build"));
    assert!(queued_for(&state, &agent).is_empty());
    charges::close_all(&state).await;
}
