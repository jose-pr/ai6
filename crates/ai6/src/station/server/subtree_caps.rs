//! The Station's side of an Operation's subtree caps: the guard a lease claim holds, and the
//! day's spend of a subtree. Both read the Registry, so every Station agrees.

use super::{DaemonState, waiting_everywhere};
use crate::directorates::medical::usage::usd_text;
use crate::directorates::registry::subtree::{SubtreeCap, SubtreeGuard};

/// The operation and its ancestors, nearest first.
fn chain<'a>(state: &'a DaemonState, operation_id: &'a str) -> Vec<&'a str> {
    let mut chain = vec![operation_id];
    chain.extend(state.roster.lineage(operation_id));
    chain
}

/// The subtree `max_concurrent` caps of `operation_id` and each ancestor that sets one, nearest
/// first; empty when none is set, in which case no Registry read is made.
pub(super) fn guard(state: &DaemonState, operation_id: &str) -> SubtreeGuard {
    let caps: Vec<SubtreeCap> = chain(state, operation_id)
        .into_iter()
        .filter_map(|id| {
            let limit = state.roster.operation(id).ok()?.subtree.max_concurrent?;
            Some(SubtreeCap {
                ancestor: id.to_owned(),
                operations: state
                    .roster
                    .subtree(id)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                limit,
            })
        })
        .collect();
    if caps.is_empty() {
        return SubtreeGuard::default();
    }
    SubtreeGuard {
        caps,
        // A Mission waiting for a person has no harness running: it takes no place.
        waiting: waiting_everywhere(state),
    }
}

/// Why `operation_id` may start no new work today: the nearest Operation, itself included, whose
/// subtree `cost_usd_per_day` the day's spend of its whole subtree has reached. `None` when no
/// cap is set or reached, and when the spend cannot be read (measuring never stops work).
pub(super) fn spend_stop(state: &DaemonState, operation_id: &str) -> Option<String> {
    for id in chain(state, operation_id) {
        let Some(limit) = state
            .roster
            .operation(id)
            .ok()
            .and_then(|operation| operation.subtree.cost_micro_usd_per_day)
        else {
            continue;
        };
        let members: Vec<&str> = state.roster.subtree(id);
        let spent = match state
            .intake
            .operations_cost_on_day(&members, state.clock.now())
        {
            Ok(spent) => spent,
            Err(error) => {
                tracing::warn!(%error, "subtree spend of Operation {id:?} was not read");
                continue;
            }
        };
        if spent >= limit {
            return Some(format!(
                "Operation {id:?} reached its subtree cost_usd_per_day: ${} of ${} spent today under it",
                usd_text(spent),
                usd_text(limit)
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use super::super::tests::{control_only_state, worker_check_in};
    use super::super::{DaemonState, schedule_intake_once};
    use crate::directorates::m::roster::Roster;
    use crate::directorates::medical::usage::UsageTotals;
    use crate::directorates::registry::store::Brief;

    /// Operation `P` over `A` and `B`, with `A1` under `A`; `parent_settings` go on `P`.
    fn tree(root: &Path, parent_settings: &str) -> DaemonState {
        let mut state = control_only_state(root, "remote-harness");
        let operation = |id: &str, parent: Option<&str>, extra: &str| {
            let parent = parent.map_or(String::new(), |parent| format!("parent = {parent:?}\n"));
            format!("[operation.{id}]\nworkspace = {{ source = \"/srv/{id}\" }}\n{parent}{extra}\n")
        };
        fs::write(
            root.join("operations.toml"),
            [
                operation("P", None, parent_settings),
                operation("A", Some("P"), ""),
                operation("B", Some("P"), ""),
                operation("A1", Some("A"), ""),
            ]
            .concat(),
        )
        .unwrap();
        state.roster = Arc::new(Roster::read_dir(root).unwrap());
        super::super::publish_station_check_in(&state);
        worker_check_in(&state, "worker-b", (0, 8), &["remote-harness"]);
        state
    }

    fn queue(state: &DaemonState, id: &str, operation: &str) -> String {
        let brief: Brief = serde_json::from_value(serde_json::json!({
            "title": format!("Work {id}"), "id": id, "source": "manual",
            "operation": operation, "agent": "007",
        }))
        .unwrap();
        state.intake.submit_brief(&brief).unwrap();
        brief.key()
    }

    fn placed(state: &DaemonState, key: &str) -> bool {
        state.intake.lease(key).unwrap().is_some()
    }

    /// Everything the Operation's timeline says about why `key` waits.
    fn why_waiting(state: &DaemonState, operation: &str, key: &str) -> String {
        state
            .intake
            .timeline_events(operation)
            .unwrap()
            .iter()
            .filter_map(|event| serde_json::to_string(event).ok())
            .filter(|event| event.contains(key))
            .collect()
    }

    #[test]
    fn a_parent_cap_of_two_refuses_the_third_running_mission_in_either_child_naming_the_parent() {
        let root = tempfile::tempdir().unwrap();
        let state = tree(root.path(), "[operation.P.subtree]\nmax_concurrent = 2\n");
        let first = queue(&state, "one", "A1");
        let second = queue(&state, "two", "B");
        assert!(schedule_intake_once(&state));
        assert!(placed(&state, &first) && placed(&state, &second));

        let third = queue(&state, "three", "A");
        let fourth = queue(&state, "four", "B");
        assert!(schedule_intake_once(&state));
        for (key, operation) in [(&third, "A"), (&fourth, "B")] {
            assert!(!placed(&state, key), "{key} waits under the parent's cap");
            let why = why_waiting(&state, operation, key);
            assert!(
                why.contains("Operation \\\"P\\\" is at its subtree max_concurrent"),
                "{why}"
            );
            assert!(why.contains("2 of 2 Missions"), "{why}");
        }
    }

    #[test]
    fn with_no_subtree_cap_every_brief_is_placed_as_before() {
        let root = tempfile::tempdir().unwrap();
        let state = tree(root.path(), "");
        let keys: Vec<String> = [("one", "A1"), ("two", "B"), ("three", "A"), ("four", "B")]
            .iter()
            .map(|(id, operation)| queue(&state, id, operation))
            .collect();
        assert!(schedule_intake_once(&state));
        assert!(keys.iter().all(|key| placed(&state, key)));
    }

    #[test]
    fn a_child_cap_counts_only_its_own_subtree() {
        let root = tempfile::tempdir().unwrap();
        let state = tree(root.path(), "");
        let mut operations = fs::read_to_string(root.path().join("operations.toml")).unwrap();
        operations = operations.replace(
            "[operation.A]\n",
            "[operation.A]\nsubtree = { max_concurrent = 1 }\n",
        );
        fs::write(root.path().join("operations.toml"), operations).unwrap();
        let mut state = state;
        state.roster = Arc::new(Roster::read_dir(root.path()).unwrap());
        let under_a = queue(&state, "one", "A1");
        let also_under_a = queue(&state, "two", "A");
        let elsewhere = queue(&state, "three", "B");
        assert!(schedule_intake_once(&state));
        assert!(placed(&state, &under_a) ^ placed(&state, &also_under_a));
        assert!(placed(&state, &elsewhere), "B is outside A's subtree");
    }

    #[test]
    fn a_subtree_spend_cap_stops_new_work_for_the_day() {
        let root = tempfile::tempdir().unwrap();
        let state = tree(
            root.path(),
            "[operation.P.subtree]\ncost_usd_per_day = 0.001\n",
        );
        let spend = |operation: &str, mission: &str, micro: u64| {
            state
                .intake
                .record_usage(
                    Some(operation),
                    mission,
                    "run",
                    &UsageTotals {
                        cost_micro_usd: micro,
                        ..UsageTotals::default()
                    },
                    state.clock.now(),
                )
                .unwrap();
        };
        let before = queue(&state, "before", "A1");
        spend("A", "earlier", 600);
        assert!(schedule_intake_once(&state));
        assert!(placed(&state, &before), "under the cap, work is placed");

        spend("B", "later", 600);
        let after = queue(&state, "after", "A1");
        assert!(schedule_intake_once(&state));
        assert!(!placed(&state, &after), "the subtree has spent its day");
        let why = why_waiting(&state, "A1", &after);
        assert!(why.contains("subtree cost_usd_per_day"), "{why}");
        assert!(why.contains("\\\"P\\\""), "{why}");
        assert!(super::spend_stop(&state, "B").is_some());
    }

    #[test]
    fn a_negative_subtree_spend_is_refused_naming_its_key() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("operations.toml"),
            "[operation.P]\nsubtree = { cost_usd_per_day = -1 }\n",
        )
        .unwrap();
        let error = Roster::read_dir(root.path()).unwrap_err().to_string();
        assert!(error.contains("subtree cost_usd_per_day"), "{error}");
    }
}
