//! The retention purge: what a pass removes, what it audits, how far it goes and which Station
//! runs it.

use crate::TimelineDetailKey;
use std::time::Duration;

use super::super::tests::test_state;
use super::super::*;
use super::*;
use crate::directorates::registry::mission_ids::MissionEntry;
use crate::directorates::registry::runs::{NewRun, RunStatus, RunUpdate};
use crate::directorates::registry::store::DEFAULT_LEASE;
use crate::directorates::registry::suite::{Store, TestRegistry, backend_tests};

backend_tests!(
    old_settled_missions_go_and_newer_or_working_ones_stay,
    an_operation_with_no_retention_loses_nothing,
    a_pass_removes_at_most_the_bound_oldest_first,
    only_headquarters_purges,
);

const AGENTS: &str = "[agent.007]\nhandler = \"mock-agent\"\n";
/// The Station's clock in every case.
const NOW: i64 = 1_800_100_000;
const TTL: Duration = Duration::from_secs(60);

/// A Station named `id` on `registry` with `retention` as the Operation's settings.
fn station(
    root: &Path,
    id: &str,
    registry: Arc<dyn RegistryBackend>,
    retention: &str,
) -> DaemonState {
    let mut state = test_state(root, retention, AGENTS);
    state.intake = registry;
    state.station_id = id.to_owned();
    state.clock = Clock(Arc::new(|| NOW));
    state
}

const ONE_HOUR: &str = "[operation.G.retention]\nsettled_missions = \"1h\"\n";

/// A Mission of Operation G whose one Run closed `ago` seconds before the Station's clock, and
/// whose brief is settled as `state`: `done`, `failed`, or `None` for one still working.
fn settled(registry: &dyn TestRegistry, tag: &str, ago: i64, state: Option<&str>) -> String {
    let brief: Brief = serde_json::from_value(serde_json::json!({
        "title": tag, "id": tag, "operation": "G"
    }))
    .unwrap();
    let uid = registry
        .enter_brief(&brief, &MissionEntry::person(Some("G")))
        .unwrap()
        .key();
    registry
        .claim_with_lease(
            Some(&uid),
            "station-a",
            DEFAULT_LEASE,
            crate::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let at = (NOW - ago) as f64;
    let run = format!("{tag}-run");
    let opened = registry
        .open_run_at(
            NewRun::builder(run.as_str(), &uid, "station-a")
                .operation("G")
                .number(1, None)
                .build(),
            TTL,
            at,
        )
        .unwrap();
    registry
        .write_fenced(
            &run,
            "station-a",
            opened.fence,
            at,
            None,
            RunUpdate::default().status(RunStatus::Ended),
        )
        .unwrap();
    if let Some(state) = state {
        let claimed = registry.read_claimed(&uid).unwrap().unwrap();
        registry
            .finish(
                &claimed,
                &crate::MissionOutcome::bare(state == "done"),
                state == "done",
                None,
                Some("station-a"),
            )
            .unwrap();
    }
    uid
}

fn gone(registry: &dyn RegistryBackend, uid: &str) -> bool {
    registry.filed_brief(uid).unwrap().is_none() && registry.mission_deleted(uid).unwrap()
}

fn passes(registry: &dyn RegistryBackend) -> Vec<AuditRecord> {
    registry
        .audit_records()
        .unwrap()
        .into_iter()
        .filter(|record| record.action == "retention.purge")
        .collect()
}

fn old_settled_missions_go_and_newer_or_working_ones_stay(store: &dyn Store) {
    let root = tempfile::tempdir().unwrap();
    let registry = store.handle();
    let hq = station(root.path(), "hq", store.handle(), ONE_HOUR);
    let done = settled(&*registry, "done", 7_200, Some("done"));
    let failed = settled(&*registry, "failed", 5_000, Some("failed"));
    let recent = settled(&*registry, "recent", 60, Some("done"));
    let working = settled(&*registry, "working", 90_000, None);

    tend(&hq, true);

    assert!(gone(&*registry, &done) && gone(&*registry, &failed));
    for kept in [&recent, &working] {
        assert!(
            registry.filed_brief(kept).unwrap().is_some(),
            "{kept} stays"
        );
    }
    let audit = passes(&*registry);
    assert_eq!(audit.len(), 1, "one record for the pass: {audit:?}");
    assert_eq!(audit[0].actor, "station:hq");
    assert_eq!(audit[0].resource.as_deref(), Some("station:hq"));
    assert_eq!(
        audit[0].target, "G=2",
        "it names the Operation and its count"
    );
    let events: Vec<_> = registry
        .timeline_events("G")
        .unwrap()
        .into_iter()
        .filter(|event| event.action == "retention.done")
        .collect();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].detail[TimelineDetailKey::Missions], "2");
    assert_eq!(events[0].detail[TimelineDetailKey::Pass], audit[0].id);

    // The next pass finds nothing and writes nothing.
    tend(&hq, true);
    assert_eq!(passes(&*registry).len(), 1);
}

fn an_operation_with_no_retention_loses_nothing(store: &dyn Store) {
    let root = tempfile::tempdir().unwrap();
    let registry = store.handle();
    let hq = station(root.path(), "hq", store.handle(), "");
    let old = settled(&*registry, "old", 9_000_000, Some("done"));

    tend(&hq, true);

    assert!(registry.filed_brief(&old).unwrap().is_some());
    assert!(passes(&*registry).is_empty());
}

fn a_pass_removes_at_most_the_bound_oldest_first(store: &dyn Store) {
    let root = tempfile::tempdir().unwrap();
    let registry = store.handle();
    let hq = station(
        root.path(),
        "hq",
        store.handle(),
        &format!("{ONE_HOUR}max_per_pass = 2\n"),
    );
    let ages = [10_000, 50_000, 20_000, 40_000, 30_000];
    let uids: Vec<String> = ages
        .iter()
        .map(|ago| settled(&*registry, &format!("m{ago}"), *ago, Some("done")))
        .collect();
    let left = |uids: &[String]| -> Vec<bool> {
        uids.iter()
            .map(|uid| registry.filed_brief(uid).unwrap().is_some())
            .collect()
    };

    tend(&hq, true);
    // The two oldest (50 000 and 40 000 seconds ago) went.
    assert_eq!(left(&uids), [true, false, true, false, true]);
    tend(&hq, true);
    assert_eq!(left(&uids), [true, false, false, false, false]);
    tend(&hq, true);
    assert_eq!(left(&uids), [false; 5]);
    assert_eq!(passes(&*registry).len(), 3, "one record per pass");
}

fn only_headquarters_purges(store: &dyn Store) {
    let root = tempfile::tempdir().unwrap();
    let registry = store.handle();
    let first = station(
        &root.path().join("a"),
        "station-a",
        store.handle(),
        ONE_HOUR,
    );
    let second = station(
        &root.path().join("b"),
        "station-b",
        store.handle(),
        ONE_HOUR,
    );
    let old = settled(&*registry, "old", 9_000, Some("done"));

    // The Stations elect the way the loop does; the first to ask is Headquarters.
    let first_is = schedule_intake_once(&first);
    let second_is = schedule_intake_once(&second);
    assert!(first_is && !second_is, "{first_is} {second_is}");

    tend(&second, second_is);
    assert!(
        registry.filed_brief(&old).unwrap().is_some(),
        "a Station that is not Headquarters purges nothing"
    );
    assert!(passes(&*registry).is_empty());

    tend(&first, first_is);
    assert!(gone(&*registry, &old));
    assert_eq!(passes(&*registry).len(), 1);
    assert_eq!(passes(&*registry)[0].actor, "station:station-a");
}
