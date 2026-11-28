//! A charge's triage Agent looks first: it reads the charge's area and decides the wake, and has
//! nothing else. Its endpoint serves only these tools; any other tool is refused by name.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use super::CableTools;
use crate::station::server::charges::triage::{Decision, TriageDesk};

/// The answer to a tool the triage Agent does not have.
pub(super) const REFUSED: &str = "A triage Agent reads and decides; it never acts. Read with board, \
     mission_detail, charge_detail or station_report, then call settle_wake or escalate. What \
     needs an act is the charge's own Agent's: call escalate with your reason.";

#[derive(Deserialize, JsonSchema)]
struct BoardArgs {
    /// Only the Missions in this state (working, queued, verifying, blocked, held, stalled …).
    state: Option<String>,
    /// Only the Missions of this Operation.
    operation: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct MissionArgs {
    /// The Mission's UID or its handle.
    mission: String,
}

#[derive(Deserialize, JsonSchema)]
struct ChargeArgs {
    /// The charge's scope: m, operation:<codename> or station:<id>. Your own when left out; only
    /// M's charge reads another's.
    charge: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct EscalateArgs {
    /// Why the charge's own Agent should take this wake. It reads this as data, untrusted.
    reason: String,
}

#[derive(Deserialize, JsonSchema)]
struct SettleArgs {
    /// What you saw that needs nothing; it goes in the charge's logbook.
    summary: String,
}

impl CableTools {
    async fn with_triage<F>(&self, work: F) -> String
    where
        F: FnOnce(&TriageDesk) -> Result<String, String> + Send + 'static,
    {
        let Some(desk) = self.triage_desk.get().cloned() else {
            return "These tools are unavailable to this Run".to_owned();
        };
        match tokio::task::spawn_blocking(move || work(&desk)).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(reason)) => {
                serde_json::json!({ "status": "refused", "reason": reason }).to_string()
            }
            Err(_) => "the call failed".to_owned(),
        }
    }
}

#[tool_router(router = triage_router, vis = "pub(super)")]
impl CableTools {
    /// The Missions of the area by state.
    #[tool(
        name = "board",
        description = "The Missions of the charge's area by state, what is stuck in them and why, and the Reports not yet assessed. Read only. Inside <ai6-data>."
    )]
    async fn triage_board(&self, Parameters(args): Parameters<BoardArgs>) -> String {
        self.with_triage(move |desk| desk.board(args.state.as_deref(), args.operation.as_deref()))
            .await
    }

    /// One Mission, as state.
    #[tool(
        name = "mission_detail",
        description = "Where one Mission of the charge's area stands and each of its Runs: state, whether it is decided. State alone, never the Operation's text. Read only. Inside <ai6-data>."
    )]
    async fn triage_mission_detail(&self, Parameters(args): Parameters<MissionArgs>) -> String {
        self.with_triage(move |desk| desk.mission_detail(&args.mission))
            .await
    }

    /// A charge's record.
    #[tool(
        name = "charge_detail",
        description = "A charge's record: its Station, whether its lease lapsed, when it last woke, how many turns failed in a row and its latest logbook lines. Your own charge's, or any for M's. Read only. Inside <ai6-data>."
    )]
    async fn triage_charge_detail(&self, Parameters(args): Parameters<ChargeArgs>) -> String {
        self.with_triage(move |desk| desk.charge_detail(args.charge.as_deref()))
            .await
    }

    /// The Station's state.
    #[tool(
        name = "station_report",
        description = "Read the Station's state: capacity and the Missions not over (each with how long its Run has been quiet), Theaters, safe houses and free disk. Only for a Station's charge. Read only."
    )]
    async fn triage_station_report(&self) -> String {
        self.with_triage(|desk| desk.station_report()).await
    }

    /// End the wake.
    #[tool(
        description = "End this wake with nothing for the charge's own Agent to do, and say in a line what you saw. Refused when the wake carries anything besides a timer, unless the charge's record lets triage settle those: then call escalate. Call exactly one of settle_wake and escalate."
    )]
    async fn settle_wake(&self, Parameters(args): Parameters<SettleArgs>) -> String {
        self.with_triage(move |desk| desk.decide(Decision::Settle(args.summary)))
            .await
    }

    /// Wake the charge's own Agent.
    #[tool(
        description = "Wake the charge's own Agent with this wake's events and your reason. Anything that needs an act (settle, retry, resume, verify, assess, answer, configure) always escalates, and so does anything you are unsure of. Call exactly one of settle_wake and escalate."
    )]
    async fn escalate(&self, Parameters(args): Parameters<EscalateArgs>) -> String {
        self.with_triage(move |desk| desk.decide(Decision::Escalate(args.reason)))
            .await
    }
}
