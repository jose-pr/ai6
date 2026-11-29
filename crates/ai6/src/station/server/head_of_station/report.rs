//! `station_report`: everything the Station charge may read about its Station, and nothing secret.
//!
//! No environment values, tokens, loadouts, Cable bodies or brief text: Missions appear by
//! ID, Operation, Agent, role and state; Theaters as they are published at check-in.

use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::safe_houses::{self, KeptSafeHouse};
use crate::directorates::m::placement::{self, Resources};
use crate::directorates::m::theaters::TheaterSummary;

use super::super::health::{self, FailingWrite};
use super::super::{DaemonState, StationRole, station_terminal};
use crate::directorates::q::terminal::HarnessStdio;

/// What the Station tells its charge about itself.
#[derive(Debug, Clone, Serialize)]
pub(in super::super) struct StationState {
    station: String,
    /// When it was read, as Unix seconds.
    at: i64,
    /// Missions it may run at once; 0 for a Station without the execution role.
    capacity: usize,
    /// Its Missions that are not over, with their Runs.
    missions: Vec<LiveMission>,
    /// Briefs leased to this Station that wait here for a Run, and briefs no Station has taken.
    queue: Queue,
    /// Free and total space where its state and safe houses are.
    #[serde(skip_serializing_if = "Option::is_none")]
    disk: Option<Disk>,
    resources: Resources,
    theaters: Vec<TheaterState>,
    safe_houses: Vec<KeptSafeHouse>,
    /// Tracker instances whose last write check failed, with why and since when; none when every
    /// instance takes writes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    source_writes: Vec<FailingWrite>,
    /// Provider libraries loaded although no pin or publisher accepts them.
    plugins_weakened: Vec<String>,
    /// What the charge may do here, as the Station enforces it.
    limits: Limits,
}

#[derive(Debug, Clone, Serialize)]
struct Queue {
    /// Missions this Station holds the claim on that have no Run here yet.
    waiting_here: Vec<String>,
    /// Briefs queued in the Registry that no Station has claimed.
    unclaimed: usize,
}

#[derive(Debug, Clone, Serialize)]
struct LiveMission {
    mission: String,
    operation: Option<String>,
    agent: Option<String>,
    role: Option<String>,
    state: String,
    /// Whether a Run of it runs on this Station now.
    run: bool,
    /// Seconds its Run has made no progress; absent without a Run here, or while it waits on a
    /// person.
    #[serde(skip_serializing_if = "Option::is_none")]
    quiet_secs: Option<u64>,
    /// Whether the Run counts as stalled: quiet past the charge's `stall_after`, or judged so by
    /// its own watchdog. A stalled claim may be surrendered.
    stalled: bool,
}

#[derive(Debug, Clone, Serialize)]
struct Disk {
    path: String,
    free_mb: u64,
    total_mb: u64,
}

#[derive(Debug, Clone, Serialize)]
struct TheaterState {
    #[serde(flatten)]
    summary: TheaterSummary,
    /// Why placement would not run a Run there now, if it would not.
    #[serde(skip_serializing_if = "Option::is_none")]
    unfit: Option<String>,
}

/// The fixed limits, so the charge knows them before it asks.
#[derive(Debug, Clone, Serialize)]
pub(super) struct Limits {
    pub(super) cache_dirs: Vec<String>,
    pub(super) cache_age_secs: u64,
    pub(super) unattended: [&'static str; 5],
    pub(super) green_ink: [&'static str; 1],
    pub(super) never: [&'static str; 4],
}

pub(super) fn limits(state: &DaemonState) -> Limits {
    let hygiene = &state.station.hygiene;
    Limits {
        cache_dirs: hygiene.caches().to_vec(),
        cache_age_secs: hygiene.cache_age().as_secs(),
        unattended: [
            "read everything station_report shows",
            "remove the safe house of a Mission that is over when everything in it exists elsewhere",
            "remove the cache directories named in cache_dirs from the safe house of a Mission over for at least cache_age_secs",
            "run the provisioning steps a Theater's operator declared for it (provision_theater with apply)",
            "surrender the claim on a Mission of this Station whose Run is stalled (surrender_claim)",
        ],
        green_ink: [
            "remove the safe house of a Mission that is over while it holds work that exists nowhere else (kind delete)",
        ],
        never: [
            "change configuration, the roster or policy",
            "read a secret",
            "act on another Station",
            "touch the safe house of a Mission that is not over",
        ],
    }
}

/// Reads the Station's state; `quiet_after` is the charge's `stall_after`. Blocks on the
/// filesystem and safe-house providers; call it from `spawn_blocking`.
pub(in super::super) fn station_state(
    state: &DaemonState,
    quiet_after: Option<Duration>,
) -> StationState {
    let now = SystemTime::now();
    let runs = state
        .runs
        .lock()
        .map(|runs| runs.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let missions = state
        .missions
        .lock()
        .map(|missions| missions.list())
        .unwrap_or_default()
        .into_iter()
        .filter(|mission| !safe_houses::is_over(state, mission))
        .map(|mission| {
            let (quiet, stalled) = super::quiet_of(
                state,
                mission.mission_id.as_str(),
                mission.state,
                quiet_after,
            );
            LiveMission {
                run: runs.contains(&mission.mission_id.to_string()),
                mission: mission.mission_id.to_string(),
                operation: mission.operation_id,
                agent: mission.agent_id,
                role: mission.role_id,
                state: format!("{:?}", mission.state).to_lowercase(),
                quiet_secs: quiet.map(|quiet| quiet.as_secs()),
                stalled,
            }
        })
        .collect();
    let queue = Queue {
        waiting_here: state
            .intake
            .leases()
            .unwrap_or_default()
            .into_iter()
            .filter(|lease| lease.station() == state.station_id)
            .filter_map(|lease| {
                lease
                    .meta()
                    .get("mission_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .filter(|mission| !runs.contains(mission))
            .collect(),
        unclaimed: state.intake.list_new().map_or(0, |briefs| briefs.len()),
    };
    let disk = state.station.state_dir().ok().and_then(|path| {
        let free = fs2::available_space(&path).ok()?;
        let total = fs2::total_space(&path).ok()?;
        Some(Disk {
            path: path.to_string_lossy().into_owned(),
            free_mb: free / (1024 * 1024),
            total_mb: total / (1024 * 1024),
        })
    });
    let theaters = state
        .transports
        .summaries(station_terminal(state, HarnessStdio::Terminal).is_ok())
        .into_iter()
        .map(|summary| TheaterState {
            unfit: summary
                .unavailable
                .clone()
                .or_else(|| placement::fitness(&summary).err()),
            summary,
        })
        .collect();
    let safe_houses = safe_houses::kept(state)
        .iter()
        .map(|mission| safe_houses::describe(state, mission, now))
        .collect();
    StationState {
        station: state.station_id.clone(),
        at: state.clock.now(),
        capacity: if state.station.roles.contains(&StationRole::Execution) {
            state.mission_capacity()
        } else {
            0
        },
        missions,
        queue,
        disk,
        resources: crate::station::resources::sample(),
        theaters,
        safe_houses,
        source_writes: health::failing_writes(state),
        plugins_weakened: state.plugins.scan_summary().weakened.clone(),
        limits: limits(state),
    }
}
