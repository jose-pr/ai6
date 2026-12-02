//! What a Run's loadout hands its harness: decided here, applied by the handler.
//!
//! A part the handler cannot apply refuses the Run with the reason, and the Mission waits until
//! an operator's change lets it go on; the loadout may accept a part as unenforced, which is
//! reported as a weakening, never done quietly.

use super::DaemonState;
use crate::TimelineDetailKey;
use crate::directorates::registry::timeline::TimelineEvent;
use crate::directorates::section_00::agent::{AgentHandler, clearance_runs_commands};
use crate::directorates::section_00::loadout::{LoadoutSupport, RunLoadout};

/// What the Station decided: the loadout to hand over and the weakenings to report.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Decided {
    pub(super) loadout: RunLoadout,
    pub(super) weakened: Vec<String>,
}

/// Decides one Run's loadout from the catalog's, the clearance it works at, whether it works
/// through a Theater's tools from the Station, and what its handler declares (`None` when the
/// harness is a runner's, which holds the same check at its own start).
///
/// A Run below `field` runs no command, and a loadout's servers are commands, so it is handed
/// nothing.
pub(super) fn decide(
    declared: RunLoadout,
    clearance: &str,
    remote_hands: bool,
    support: Option<&LoadoutSupport>,
) -> Result<Decided, String> {
    if declared.is_empty() || !clearance_runs_commands(clearance) {
        return Ok(Decided::default());
    }
    let weakened = match support {
        Some(support) => declared.check(support, remote_hands)?,
        None => Vec::new(),
    };
    Ok(Decided {
        loadout: declared,
        weakened,
    })
}

/// The loadout of a Run of `agent`, refused with the reason when its handler cannot apply a part
/// the loadout does not accept as unenforced. Reports each weakening to the log and the timeline.
pub(super) fn issue(
    state: &DaemonState,
    mission_id: &str,
    operation: Option<&str>,
    agent: &str,
    clearance: &str,
    remote_hands: bool,
    handler: Option<&dyn AgentHandler>,
) -> Result<RunLoadout, String> {
    let Some(catalog) = state.station.credentials.catalog() else {
        return Ok(RunLoadout::default());
    };
    let Ok(loadout) = catalog.for_agent(agent) else {
        return Ok(RunLoadout::default());
    };
    let declared = catalog
        .run_loadout(loadout)
        .map_err(|error| format!("the loadout of Agent {agent:?}: {error}"))?;
    let support = handler
        .map(|handler| handler.loadout_support())
        .transpose()
        .map_err(|error| {
            format!("the handler of Agent {agent:?} did not declare its loadout support: {error}")
        })?;
    let wanted = !declared.is_empty();
    let decided = decide(declared, clearance, remote_hands, support.as_ref())
        .map_err(|reason| format!("the loadout of Agent {agent:?}: {reason}"))?;
    if wanted && decided.loadout.is_empty() {
        eprintln!(
            "ai6: warning: Mission {mission_id:?} works at clearance {clearance:?}, which runs no command, \
             so it gets none of its Agent's loadout (MCP servers and sandbox profile)"
        );
    }
    for line in &decided.weakened {
        eprintln!("ai6: warning: Mission {mission_id:?} loadout: {line}");
        if let Some(operation) = operation {
            let event = TimelineEvent::new(
                "mission",
                "loadout_weakened",
                operation,
                state.clock.now() as f64,
            )
            .station(state.station_id.clone())
            .mission(mission_id)
            .detail(TimelineDetailKey::Reason, line.clone());
            if let Err(error) = state.intake.record_event(&event) {
                eprintln!("ai6: timeline event of Mission {mission_id:?} was not written: {error}");
            }
        }
    }
    Ok(decided.loadout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::section_00::loadout::{ACCEPT_MCP_DENY, LoadoutMcp, LoadoutSandbox};

    fn declared(deny: &[&str], accepted: &[&str]) -> RunLoadout {
        RunLoadout {
            mcp_servers: vec![LoadoutMcp {
                name: "files".to_owned(),
                command: vec!["server".to_owned()],
                deny: deny.iter().map(|tool| (*tool).to_owned()).collect(),
            }],
            sandbox: Some(LoadoutSandbox {
                name: "tight".to_owned(),
                read_write: vec!["$WORKTREE".to_owned()],
                read_only: Vec::new(),
                network: Vec::new(),
            }),
            accepted: accepted.iter().map(|part| (*part).to_owned()).collect(),
        }
    }

    #[test]
    fn a_run_that_runs_commands_is_handed_the_whole_loadout() {
        let decided = decide(
            declared(&[], &[]),
            "field",
            false,
            Some(&LoadoutSupport::full()),
        )
        .unwrap();
        assert_eq!(decided.loadout, declared(&[], &[]));
        assert!(decided.weakened.is_empty());
    }

    #[test]
    fn a_run_below_field_is_handed_none_of_it() {
        for clearance in ["desk", "read", "unknown"] {
            let decided = decide(
                declared(&[], &[]),
                clearance,
                false,
                Some(&LoadoutSupport::full()),
            )
            .unwrap();
            assert!(decided.loadout.is_empty(), "{clearance}");
        }
    }

    #[test]
    fn a_handler_that_cannot_apply_a_part_refuses_the_run_unless_the_loadout_accepts_it() {
        let support = LoadoutSupport {
            mcp_deny: Some("it has no tool filter".to_owned()),
            ..LoadoutSupport::full()
        };
        let refused =
            decide(declared(&["delete"], &[]), "field", false, Some(&support)).unwrap_err();
        assert!(refused.contains("no tool filter"), "{refused}");
        let decided = decide(
            declared(&["delete"], &[ACCEPT_MCP_DENY]),
            "field",
            false,
            Some(&support),
        )
        .unwrap();
        assert_eq!(decided.weakened.len(), 1);
        assert!(
            decided.weakened[0].contains("delete"),
            "{:?}",
            decided.weakened
        );
    }

    #[test]
    fn a_runners_harness_is_checked_where_it_starts() {
        let decided = decide(declared(&["delete"], &[]), "field", false, None).unwrap();
        assert_eq!(decided.loadout, declared(&["delete"], &[]));
    }
}
