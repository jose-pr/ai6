//! A Mission deleted from the Registry leaves the book, the board and the check-in of the
//! Station that held it, without a restart, whichever Station deleted it.

use std::time::Duration;

use super::tests::test_state;
use super::*;
use crate::directorates::registry::suite::{Store, backend_tests};

backend_tests!(
    a_deleted_mission_leaves_the_station_that_held_it,
    a_registry_that_answers_empty_drops_nothing,
);

const AGENTS: &str = "[agent.007]\nhandler = \"mock-agent\"\n";

/// A Station named `id` on `registry`, with an empty book.
fn station(root: &Path, id: &str, registry: Arc<dyn RegistryBackend>) -> DaemonState {
    let mut state = test_state(root, "", AGENTS);
    state.intake = registry;
    state.station_id = id.to_owned();
    state.missions = Arc::new(Mutex::new(MissionStore::default()));
    state
}

/// A Mission that failed before its harness started on `held`'s book, with its brief filed
/// failed in the Registry, as an intake pass leaves one.
fn failed_start(held: &DaemonState, id: &str) -> String {
    let brief: Brief = serde_json::from_value(serde_json::json!({
        "title": format!("Work {id}"), "id": id, "source": "manual", "operation": "G"
    }))
    .unwrap();
    held.intake.submit_brief(&brief).unwrap();
    let key = brief.key();
    held.intake
        .claim_with_lease(
            Some(&key),
            &held.station_id,
            Duration::from_secs(60),
            crate::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let claimed = held.intake.read_claimed(&key).unwrap().unwrap();
    held.intake
        .finish(
            &claimed,
            &crate::MissionOutcome::bare(false),
            false,
            None,
            Some(&held.station_id),
        )
        .unwrap();
    let mut missions = held.missions.lock().unwrap();
    missions
        .create(
            MissionId::try_new(key.as_str()).unwrap(),
            Some("G".to_owned()),
            format!("work for {id}"),
            Some("007".to_owned()),
            None,
        )
        .unwrap();
    missions.record_brief_digest(&key, "digest").unwrap();
    missions
        .fail_for(&key, "no terminal provider fits the handler")
        .unwrap();
    key
}

/// The Missions `station`'s latest check-in lists as failed before they started.
fn listed_failed_starts(registry: &dyn RegistryBackend, station: &str) -> Vec<String> {
    let records = registry.stations(Duration::MAX).unwrap();
    let record = records
        .iter()
        .find(|record| record.station() == station)
        .expect("the Station checked in");
    let mut listed: Vec<String> = record.info()["failed_starts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["mission_id"].as_str().map(str::to_owned))
        .collect();
    listed.sort();
    listed
}

fn on_the_board(state: &DaemonState) -> Vec<String> {
    state
        .missions
        .lock()
        .unwrap()
        .list()
        .into_iter()
        .map(|mission| mission.mission_id.as_str().to_owned())
        .collect()
}

fn a_deleted_mission_leaves_the_station_that_held_it(store: &dyn Store) {
    let root = tempfile::tempdir().unwrap();
    let holder = station(&root.path().join("a"), "station-a", store.handle());
    let other = station(&root.path().join("b"), "station-b", store.handle());
    let gone = failed_start(&holder, "gone");
    let kept = failed_start(&holder, "kept");
    let mut both = vec![gone.clone(), kept.clone()];
    both.sort();

    check_in_round(&holder);
    assert_eq!(listed_failed_starts(&*holder.intake, "station-a"), both);

    // Another Station deletes the Mission from the shared Registry.
    other.intake.delete_mission(&gone, None).unwrap();
    assert!(
        holder.missions.lock().unwrap().get(&gone).is_some(),
        "nothing is dropped until the holder's next check-in"
    );
    check_in_round(&holder);

    assert_eq!(on_the_board(&holder), std::slice::from_ref(&kept));
    assert_eq!(
        listed_failed_starts(&*holder.intake, "station-a"),
        std::slice::from_ref(&kept)
    );
    let events: Vec<_> = holder
        .intake
        .timeline_events("G")
        .unwrap()
        .into_iter()
        .filter(|event| event.action == "dropped")
        .collect();
    assert_eq!(events.len(), 1, "{events:?}");

    // A Mission that came from no brief is never dropped.
    holder
        .missions
        .lock()
        .unwrap()
        .create(
            MissionId::try_new("no-brief").unwrap(),
            Some("G".to_owned()),
            "work".to_owned(),
            Some("007".to_owned()),
            None,
        )
        .unwrap();
    holder
        .missions
        .lock()
        .unwrap()
        .fail_for("no-brief", "cannot start")
        .unwrap();
    check_in_round(&holder);
    assert!(on_the_board(&holder).contains(&"no-brief".to_owned()));
}

/// A Station pointed at a new or wrong Registry, which has no brief for anything and no
/// tombstone either, keeps its finished Missions.
fn a_registry_that_answers_empty_drops_nothing(store: &dyn Store) {
    let root = tempfile::tempdir().unwrap();
    let mut holder = station(&root.path().join("a"), "station-a", store.handle());
    let kept = failed_start(&holder, "kept");
    holder.intake = crate::directorates::registry::suite::FileStore::new().handle();
    check_in_round(&holder);
    check_in_round(&holder);
    assert_eq!(on_the_board(&holder), [kept]);
}

/// A Registry that cannot read the Mission's tombstone drops nothing, even though it has no
/// brief for it.
#[test]
fn a_registry_read_error_drops_nothing() {
    let root = tempfile::tempdir().unwrap();
    let registry = Arc::new(crate::directorates::registry::store::FileRegistry::open(
        root.path().join("registry"),
    ));
    let holder = station(&root.path().join("a"), "station-a", registry.clone());
    let gone = failed_start(&holder, "gone");
    holder.intake.delete_mission(&gone, None).unwrap();
    let tombstone = root
        .path()
        .join("registry")
        .join("mission-ids")
        .join("deleted")
        .join(format!("{gone}.json"));
    std::fs::write(&tombstone, b"{ not json").unwrap();
    check_in_round(&holder);
    assert_eq!(
        on_the_board(&holder),
        std::slice::from_ref(&gone),
        "an unreadable answer drops nothing"
    );

    std::fs::write(&tombstone, b"{}").unwrap();
    check_in_round(&holder);
    assert!(
        on_the_board(&holder).is_empty(),
        "a definite answer drops it"
    );
}
