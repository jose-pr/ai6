//! Registered Operations and the Agents posted to them.
//!
//! A [`Roster`] comes from the `operations` and `agents` records of a configuration provider
//! (`FileProvider` reads them from a directory in any format) or from typed records built in
//! code ([`Roster::from_parts`], [`Roster::builder`]). Either way, an Operation's
//! `.ai6/agents` file is considered only after that Operation is found in the roster.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use guatiao::{FromValue, Schema, ToValue};
use guatiao_intake::Form;
use serde::{Deserialize, Serialize};

use crate::bounds::{Limit, Seconds};
use crate::directorates::m::approvals::{GreenInkDefinition, GreenInkPolicy};
use crate::directorates::m::assistant::AssistantSettings;
use crate::directorates::m::charges::{Charge, charges_from_records};
use crate::directorates::m::config::StoredRecord;
use crate::directorates::m::cover::{Cover, CoverError, Covers};
use crate::directorates::m::harness::HarnessPolicy;
use crate::directorates::m::inherit;
use crate::directorates::m::intake::SourceIntake;
use crate::directorates::m::issues::IssuePolicy;
use crate::directorates::m::limits::{DEFAULT_LIMIT_FALLBACK_SECS, OnLimit};
use crate::directorates::m::locks;
use crate::directorates::m::placement::PlacementStrategy;
use crate::directorates::m::promotion::{PromotionDefinition, PromotionPolicy};
use crate::directorates::m::records;
use crate::directorates::m::recovery::DEFAULT_LOST_AFTER_SECS;
use crate::directorates::m::reports::ReportSettings;
use crate::directorates::m::retention::{RetentionDefinition, RetentionPolicy};
use crate::directorates::m::review::{ReviewChoice, ReviewPolicy, policies_from_records};
use crate::directorates::m::scorecard::{ScorecardDefinition, ScorecardPolicy};
use crate::directorates::m::source_instance::SourceInstance;
use crate::directorates::m::stewardship::StewardshipPolicy;
use crate::directorates::m::subtree::{SubtreeCaps, SubtreeDefinition};
use crate::directorates::m::vetting::{VettingPolicy, VettingSetting, policy_of};
use crate::directorates::medical::exposure::{ExposureDefinition, ExposurePolicy};
use crate::directorates::medical::quarantine::{QuarantineDefinition, QuarantinePolicy};
use crate::directorates::medical::usage::{Budget, BudgetDefinition, utc_day};
use crate::directorates::medical::watchdog::WatchdogOverrides;
use crate::directorates::q::{PoolStrategy, RunEnv};
use crate::directorates::registry::clearance::ClearanceGrant;
use crate::directorates::registry::sleepers::Sleeper;
use crate::directorates::registry::store::validate_station_id;
use crate::provider_settings::ChosenSettings;

/// An Operation's own agents file, without its extension.
const AGENTS_STEM: &str = "agents";
/// The clearances, lowest first.
pub(crate) const CLEARANCES: &[&str] = &["desk", "field", "00"];

/// A clearance as a person chooses it, lowest first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ToValue, FromValue, Schema)]
pub(crate) enum ClearanceLevel {
    /// Reads and reports.
    #[map(rename = "desk")]
    #[schema(label = "Desk: reads and reports")]
    Desk,
    /// Works on its Mission.
    #[default]
    #[map(rename = "field")]
    #[schema(label = "Field: does the work")]
    Field,
    /// Acts unattended where the Operation allows.
    #[map(rename = "00")]
    #[schema(label = "00: acts unattended where the Operation allows")]
    DoubleO,
}

impl ClearanceLevel {
    /// The name used in configuration.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Desk => "desk",
            Self::Field => "field",
            Self::DoubleO => "00",
        }
    }
}

/// A resolved Agent configuration.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The configured codename used by Missions.
    pub id: String,
    /// Human-readable purpose.
    pub description: String,
    /// Other names that resolve to this Agent.
    pub aliases: Vec<String>,
    /// Guatiao AgentHandler provider ID.
    pub handler: Option<String>,
    /// Settings for the handler provider, as its documentation describes them (`handler_settings`
    /// in the roster); the provider validates them and refuses unknown keys. Empty takes the
    /// provider's defaults.
    pub handler_settings: ChosenSettings,
    /// Preferred model, when configured.
    pub model: Option<String>,
    /// Preferred reasoning effort, when configured.
    pub effort: Option<String>,
    /// The ways it reaches its model when it has several (`[[agent.<id>.route]]`); empty for one
    /// `handler`. What a route leaves out comes from the fields above ([`Agent::route_list`]).
    pub routes: Vec<AgentRoute>,
    /// How it chooses among its routes.
    pub balance: RouteBalance,
    /// Mission roles this Agent can perform.
    pub roles: Vec<String>,
    /// Labels used when selecting an Agent for a Mission.
    pub tags: Vec<String>,
    /// Highest authority this Agent may exercise.
    pub clearance: String,
    /// Priority used when choosing among suitable Agents.
    pub priority: i64,
    /// Context established before the Mission prompt.
    pub context: String,
    /// Environment additions resolved from the roster hierarchy.
    pub env: BTreeMap<String, String>,
    /// Watchdog limits layered over the daemon settings.
    pub limits: WatchdogOverrides,
    /// Spending limits for this Agent's Runs, layered over its Operation's.
    pub budget: Budget,
    /// Optional concurrent operation limit.
    pub max_concurrent: Option<usize>,
    /// The one account pool this Agent's Runs draw from, when it is pinned to one.
    pub pool: Option<String>,
    /// The UTC date (`YYYY-MM-DD`) its model reaches end of life; from that day the Agent
    /// goes to desk duty or retires, as `on_retire` says.
    pub retire_on: Option<String>,
    /// What retirement does to it.
    pub on_retire: OnRetire,
    /// Days before `retire_on` that the Station warns of it; `0` does not warn.
    pub retire_warning_days: u32,
    /// Whether a Cable to a Run of it that is between turns starts a turn with the Cable as
    /// its input; when not, the Cable waits for the Agent's own `read_cables`.
    pub wake_on_cable: bool,
    /// How many Cables may wake its Runs in an hour, counted across Stations; `0` wakes none.
    pub wakes_per_hour: u32,
}

/// Days before an Agent's `retire_on` date that the Station warns of it, by default.
pub const DEFAULT_RETIRE_WARNING_DAYS: u32 = 14;

/// The Cables that may wake an Agent's Runs in an hour, by default.
pub const DEFAULT_WAKES_PER_HOUR: u32 = 60;

/// One way an Agent reaches its model: a handler, the name this source knows the model by, and an
/// account source (`[[agent.<id>.route]]`). Identity stays the Agent's; routes of one Agent are
/// meant to be one model, which AI6 does not check.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
pub struct AgentRoute {
    /// The harness this route runs, from those the Stations report.
    #[schema(title = "Handler", format = "provider:ai6_agent_handler")]
    pub handler: String,
    /// What this source calls the model; the Agent's model when empty.
    #[schema(title = "Model", format = "used:model")]
    pub model: Option<String>,
    /// How hard the model thinks on this route; the Agent's effort when empty.
    #[schema(title = "Reasoning effort", format = "used:effort", advanced)]
    pub effort: Option<String>,
    /// Settings for this route's handler; the Agent's when empty.
    #[schema(
        title = "Handler settings",
        format = "settings-of:handler#agent",
        advanced
    )]
    #[map(default)]
    pub handler_settings: ChosenSettings,
    /// The account pool this route draws from; the Agent's when empty.
    #[schema(title = "Account pool")]
    pub pool: Option<String>,
    /// Values this route's Runs get in their environment, over the Agent's, such as where the
    /// source is. Anyone who reads the roster reads them: no credential here.
    #[schema(title = "Environment", advanced)]
    #[map(default)]
    pub env: RunEnv,
    /// The loadout secrets (`[secret.<name>]`) this route's Runs reach their model with,
    /// leased per Run whatever the Run has read.
    #[schema(title = "Secrets", advanced)]
    #[map(default)]
    pub secrets: Vec<String>,
    /// Among routes with room, the highest goes first where `balance` compares priority.
    #[schema(title = "Priority", advanced)]
    #[map(default = 0)]
    pub priority: i64,
    /// Tokens one request to this route may hold, when its gateway refuses more; empty when it
    /// states none. Long-lived conversations compact before it, and the models listing shows it.
    #[schema(title = "Token cap", advanced)]
    pub token_cap: Option<u64>,
    /// Whether the source of this route may train on what it is sent (a free tier's terms
    /// often say so). A private Operation, or a Run carrying a private overlay, is never placed
    /// on a route marked so; an Operation that is not `private` and no private overlay can use it.
    #[schema(title = "Trains on its input", advanced)]
    #[map(default)]
    pub trains_on_input: bool,
}

impl AgentRoute {
    /// A route through `handler`, taking everything else from its Agent.
    pub fn new(handler: impl Into<String>) -> Self {
        Self {
            handler: handler.into(),
            ..Self::default()
        }
    }

    /// This route under the name a Run record, a timeline and a conversation know it by.
    pub fn reference(&self) -> RouteRef {
        RouteRef {
            handler: self.handler.clone(),
            model: self.model.clone(),
            pool: self.pool.clone(),
        }
    }
}

/// Which route of an Agent ran: its handler, model and pool.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(guatiao::Schema)]
pub struct RouteRef {
    /// The AgentHandler provider.
    pub handler: String,
    /// The model, when the route or its Agent names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The pool the route names, when it names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
}

impl RouteRef {
    /// The route through `handler` to `model` from `pool`.
    pub fn new(handler: impl Into<String>, model: Option<String>, pool: Option<String>) -> Self {
        Self {
            handler: handler.into(),
            model,
            pool,
        }
    }
}

impl fmt::Display for RouteRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.handler)?;
        if let Some(model) = &self.model {
            write!(f, " {model}")?;
        }
        if let Some(pool) = &self.pool {
            write!(f, " (pool {pool})")?;
        }
        Ok(())
    }
}

/// How an Agent chooses among its routes (`balance`): the words of a pool's `strategy`.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(rename_all = "snake_case")]
pub enum RouteBalance {
    /// The route whose best account has the most quota left.
    #[default]
    #[schema(label = "Headroom: the route with the most quota left")]
    Headroom,
    /// The route that waited longest.
    #[schema(label = "Round robin: the route that waited longest")]
    RoundRobin,
    /// The highest `priority` with room, in the order they are listed when equal.
    #[schema(label = "Priority: the first route with room, in order")]
    Priority,
}

impl RouteBalance {
    /// The pool strategy that compares the same way.
    pub fn strategy(self) -> PoolStrategy {
        match self {
            Self::Headroom => PoolStrategy::Headroom,
            Self::RoundRobin => PoolStrategy::RoundRobin,
            Self::Priority => PoolStrategy::Priority,
        }
    }
}

/// What happens to an Agent on its `retire_on` date (`on_retire`).
#[non_exhaustive]
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, ToValue, FromValue, Schema,
)]
#[serde(rename_all = "snake_case")]
#[map(rename_all = "snake_case")]
pub enum OnRetire {
    /// Its clearance is capped at `desk`; it is still chosen for work.
    #[default]
    #[schema(label = "Keep it on desk duty: still chosen, at desk clearance")]
    Desk,
    /// It is never chosen again; its running Missions finish and queued ones go to the
    /// next qualified Agent.
    #[schema(label = "Retire it: its running Missions finish and queued ones go to the next Agent")]
    Retired,
}

impl OnRetire {
    /// The name used in configuration and on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desk => "desk",
            Self::Retired => "retired",
        }
    }
}

/// Where an Agent stands against its `retire_on` date.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Retirement {
    /// No date, or the date is further off than the warning window.
    Serving,
    /// The date is within the warning window.
    Retiring,
    /// The date has come and the Agent works at `desk`.
    DeskDuty,
    /// The date has come and the Agent is never chosen.
    Retired,
}

impl Retirement {
    /// The name used on the wire: `serving`, `retiring`, `desk_duty` or `retired`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Serving => "serving",
            Self::Retiring => "retiring",
            Self::DeskDuty => "desk_duty",
            Self::Retired => "retired",
        }
    }
}

impl Agent {
    /// Whether it lists routes rather than one `handler`.
    pub fn is_routed(&self) -> bool {
        !self.routes.is_empty()
    }

    /// Each way it reaches its model, complete: what a route leaves out filled in from the Agent.
    /// An Agent with one `handler` is one route; one with neither has none. A route's `env` is
    /// its own: [`Agent::on_route`] lays it over the Agent's.
    pub fn route_list(&self) -> Vec<AgentRoute> {
        if self.routes.is_empty() {
            return self
                .handler
                .iter()
                .map(|handler| AgentRoute {
                    handler: handler.clone(),
                    model: self.model.clone(),
                    effort: self.effort.clone(),
                    handler_settings: self.handler_settings.clone(),
                    pool: self.pool.clone(),
                    ..AgentRoute::default()
                })
                .collect();
        }
        self.routes
            .iter()
            .cloned()
            .map(|route| AgentRoute {
                model: route.model.or_else(|| self.model.clone()),
                effort: route.effort.or_else(|| self.effort.clone()),
                handler_settings: if route.handler_settings.is_empty() {
                    self.handler_settings.clone()
                } else {
                    route.handler_settings
                },
                pool: route.pool.or_else(|| self.pool.clone()),
                ..route
            })
            .collect()
    }

    /// Whether any of its routes runs one of `handlers`.
    pub fn runs_on(&self, handlers: &[String]) -> bool {
        self.route_list()
            .iter()
            .any(|route| handlers.contains(&route.handler))
    }

    /// This Agent as a Run on `route` works: `route` from [`Agent::route_list`] in place of
    /// its own handler, model, effort, settings and pool, and `route`'s `env` over its own.
    #[must_use]
    pub fn on_route(&self, route: &AgentRoute) -> Self {
        let mut agent = self.clone();
        agent.handler = Some(route.handler.clone());
        agent.model = route.model.clone();
        agent.effort = route.effort.clone();
        agent.handler_settings = route.handler_settings.clone();
        agent.pool = route.pool.clone();
        agent.env.extend(route.env.values().clone());
        agent.routes = Vec::new();
        agent
    }

    /// The route of [`Agent::route_list`] that `reference` names, by handler, model and pool.
    pub fn route_named(&self, reference: &RouteRef) -> Option<AgentRoute> {
        self.route_list()
            .into_iter()
            .find(|route| route.reference() == *reference)
    }

    /// What occupies the codename, for what is granted to an occupant: its model, or for routes
    /// every model they name, so changing what it runs on ends such a grant.
    pub fn occupant_model(&self) -> Option<String> {
        if self.routes.is_empty() {
            return self.model.clone();
        }
        let mut models: Vec<String> = self
            .route_list()
            .into_iter()
            .filter_map(|route| route.model)
            .collect();
        models.sort();
        models.dedup();
        (!models.is_empty()).then(|| models.join(" | "))
    }

    /// Where the Agent stands against its `retire_on` date at `now` (Unix seconds, UTC
    /// days): retired from the start of that day, retiring from `retire_warning_days`
    /// before it.
    pub fn retirement(&self, now: i64) -> Retirement {
        let Some(date) = &self.retire_on else {
            return Retirement::Serving;
        };
        if utc_day(now).as_str() >= date.as_str() {
            return match self.on_retire {
                OnRetire::Desk => Retirement::DeskDuty,
                OnRetire::Retired => Retirement::Retired,
            };
        }
        let warned = now.saturating_add(i64::from(self.retire_warning_days) * 86_400);
        if self.retire_warning_days > 0 && utc_day(warned).as_str() >= date.as_str() {
            Retirement::Retiring
        } else {
            Retirement::Serving
        }
    }

    /// Whether the Agent is never chosen at `now`.
    pub fn is_retired(&self, now: i64) -> bool {
        self.retirement(now) == Retirement::Retired
    }

    /// The clearance it works at in `operation` at `now`: its configured clearance, or the
    /// grant's, never above the Operation's, and `desk` once retired.
    ///
    /// A live grant that names its green ink request (a raise) replaces the configured
    /// clearance while the Agent keeps the model and configured clearance it was signed for
    /// ([`ClearanceGrant::applies_to`]); any other live grant only lowers it. A grant for
    /// another Agent or Operation, or a raise for another occupant, is ignored.
    pub fn effective_clearance(
        &self,
        operation: &Operation,
        grant: Option<&ClearanceGrant>,
        now: i64,
    ) -> String {
        let rank = |clearance: &str| clearance_rank(clearance).unwrap_or(0);
        let mut effective = rank(&self.clearance);
        if let Some(grant) = grant.filter(|grant| {
            grant.agent == self.id
                && grant.operation == operation.id
                && grant.is_live(now as f64)
                && grant.applies_to(self.occupant_model().as_deref(), &self.clearance)
        }) {
            effective = if grant.raises() {
                rank(&grant.clearance)
            } else {
                effective.min(rank(&grant.clearance))
            };
        }
        effective = effective.min(rank(&operation.clearance));
        if matches!(
            self.retirement(now),
            Retirement::DeskDuty | Retirement::Retired
        ) {
            effective = 0;
        }
        CLEARANCES[effective].to_owned()
    }
}

impl Agent {
    /// An Agent with every setting at the default a configuration file gives it: no
    /// handler or roles, clearance `field`, priority 0 and no limits beyond the daemon's.
    ///
    /// Set its public fields, then add it to a [`Roster`]. An Agent built in code inherits
    /// nothing: it is complete as given.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            description: String::new(),
            aliases: Vec::new(),
            handler: None,
            handler_settings: ChosenSettings::new(),
            model: None,
            effort: None,
            routes: Vec::new(),
            balance: RouteBalance::default(),
            roles: Vec::new(),
            tags: Vec::new(),
            clearance: "field".to_owned(),
            priority: 0,
            context: String::new(),
            env: BTreeMap::new(),
            limits: WatchdogOverrides::default(),
            budget: Budget::default(),
            max_concurrent: None,
            pool: None,
            retire_on: None,
            on_retire: OnRetire::Desk,
            retire_warning_days: DEFAULT_RETIRE_WARNING_DAYS,
            wake_on_cable: true,
            wakes_per_hour: DEFAULT_WAKES_PER_HOUR,
        }
    }

    /// Whether the Agent holds `role`: the role itself or a parent of it (`review` holds
    /// `review/security`).
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|held| {
            role == held || role.starts_with(&format!("{}/", held.trim_end_matches('/')))
        })
    }
}

/// An Agent a standing order, brief or Mission names that cannot take it, and why.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PinProblem {
    /// The Operation the holder belongs to.
    pub operation: String,
    /// Who holds the pin: `sleeper <name>`, `brief <key>` or `mission <id>`.
    pub holder: String,
    /// The Agent it names.
    pub agent: String,
    /// Why the Agent cannot take it.
    pub reason: String,
}

impl PinProblem {
    /// A problem of `holder` in `operation` pinned to `agent`.
    pub fn new(
        operation: impl Into<String>,
        holder: impl Into<String>,
        agent: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            operation: operation.into(),
            holder: holder.into(),
            agent: agent.into(),
            reason: reason.into(),
        }
    }

    /// The problem as one line: `Agent 007 does not hold role intake: sleeper nightly of G`.
    pub fn line(&self) -> String {
        format!(
            "Agent {} {}: {} of {}",
            self.agent, self.reason, self.holder, self.operation
        )
    }
}

/// A job an Agent can be qualified for: its purpose and the policy it works under.
///
/// A role carries no model settings. The Agent (codename) holds its harness, model and
/// effort; a role's backups are the other Agents qualified for it, chosen by priority.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Schema, Form)]
#[serde(deny_unknown_fields)]
pub struct AgentRole {
    /// Stable role identifier, such as `case-officer`.
    #[schema(title = "Role ID")]
    pub id: String,
    /// Human-readable description of the work suited to this role.
    #[schema(title = "Purpose")]
    pub purpose: String,
    /// Instructions for performing this role. These do not grant permissions.
    #[schema(title = "Policy instructions")]
    #[form(widget = "textarea")]
    pub policy: String,
    /// Which review policy applies to this role's Missions at each gate, before the Operation's.
    #[serde(default, skip_serializing_if = "review_choice_is_empty")]
    #[map(default)]
    pub review: ReviewChoice,
    /// Whether a Run of this role that ends done with no green ink request decided in that
    /// run is held for a person's verdict instead of being `done`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[map(default)]
    pub require_approval_before_done: bool,
    /// What every Mission of this role is to deliver, each `kind` or `kind:target` (see
    /// [`Deliverable`](crate::directorates::m::deliverables::Deliverable)); a brief may add more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[map(default)]
    pub deliverables: Vec<String>,
}

fn review_choice_is_empty(choice: &ReviewChoice) -> bool {
    *choice == ReviewChoice::default()
}

impl AgentRole {
    /// A role with this identifier, purpose and policy; check it with
    /// [`AgentRole::validate`].
    pub fn new(
        id: impl Into<String>,
        purpose: impl Into<String>,
        policy: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            purpose: purpose.into(),
            policy: policy.into(),
            review: ReviewChoice::default(),
            require_approval_before_done: false,
            deliverables: Vec::new(),
        }
    }

    /// This role with the deliverables its Missions owe.
    #[must_use]
    pub fn deliverables(mut self, deliverables: Vec<String>) -> Self {
        self.deliverables = deliverables;
        self
    }

    /// This role with a `done` needing a decided green ink request, or held otherwise.
    #[must_use]
    pub fn requiring_approval_before_done(mut self, required: bool) -> Self {
        self.require_approval_before_done = required;
        self
    }

    /// This role with `review` choosing its Missions' review policies.
    #[must_use]
    pub fn review(mut self, review: ReviewChoice) -> Self {
        self.review = review;
        self
    }

    /// Validates a role configuration before it is persisted or used to start a Mission.
    pub fn validate(&self) -> Result<(), RosterError> {
        if !valid_role_id(&self.id) {
            return Err(error(
                "Agent role ID must use letters, digits, '.', '_' or '-'",
            ));
        }
        if !valid_role_text(&self.purpose, 4096) || !valid_role_text(&self.policy, 16_384) {
            return Err(error(
                "Agent role purpose or policy is empty or exceeds its limit",
            ));
        }
        crate::directorates::m::deliverables::parse_all(&self.deliverables)
            .map_err(|invalid| error(format!("Agent role {}: {invalid}", self.id)))?;
        Ok(())
    }
}

/// One globally registered project and its Operation policy.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    /// Operation codename.
    pub id: String,
    /// The codename of the Operation it is subordinate to; `None` for a root.
    pub parent: Option<String>,
    /// Whether its definition is layered over its ancestors' (`inherit`, true unless
    /// configured). `false` takes no policy from them; the tree still counts for access, pools
    /// and Cables.
    pub inherit: bool,
    /// Project name, also accepted as a lookup key.
    pub name: Option<String>,
    /// Human-readable project purpose.
    pub description: String,
    /// Local checkout path. A remote Operation has no local path.
    pub path: Option<PathBuf>,
    /// Remote Theater name, when the Operation is elsewhere.
    pub theater: Option<String>,
    /// The ephemeral Theater template trials use instead of `theater`.
    pub trial_theater: Option<String>,
    /// Alternate local location for this Operation's trusted `.ai6` config.
    pub config: Option<PathBuf>,
    /// Whether its work stays off routes whose source may train on what it is sent
    /// ([`AgentRoute::trains_on_input`]).
    pub private: bool,
    /// Allowed Agent codenames or aliases; empty allows every Agent.
    pub roster: Vec<String>,
    /// Highest Agent clearance allowed at this Operation.
    pub clearance: String,
    /// Optional concurrent operation limit.
    pub max_concurrent: Option<usize>,
    /// Where Missions work: the safe-house provider and its settings.
    pub workspace: Workspace,
    /// Station labels required before a Station may run this Operation's Missions.
    pub station_labels: BTreeMap<String, String>,
    /// Stations allowed to run this Operation's Missions; empty allows every Station. A
    /// Mission may narrow this list but never widen it.
    pub stations: Vec<String>,
    /// Cover policy used when work is committed.
    pub cover: String,
    /// Optional Git author the Operation's Agents commit under (their cover).
    pub cover_identity: Option<CoverIdentity>,
    /// Response when a commit violates the cover policy.
    pub on_blown: String,
    /// Response when a provider usage limit stops a Run.
    pub on_limit: OnLimit,
    /// Seconds to park when a limit reports no reset time.
    pub limit_fallback_secs: u64,
    /// Response when a Run is lost: with its Station when no other Station can adopt it,
    /// or when its runner or wrapped harness stays out of reach past `lost_after_secs`.
    pub on_lost: OnLost,
    /// Whether Missions go to the least-loaded place (`spread`, the default) or fill the
    /// busiest place that still has room (`pack`).
    pub placement: PlacementStrategy,
    /// Seconds a Run's runner, or its wrapped harness, may stay out of reach before its
    /// Station probes it once more and, if it is still gone, marks the Run lost.
    pub lost_after_secs: u64,
    /// Spending limits for this Operation's Missions; none is set unless configured.
    pub budget: Budget,
    /// What this Operation caps across itself and everything under it; none is set unless
    /// configured.
    pub subtree: SubtreeCaps,
    /// Keys whose value here is a ceiling for every Operation under it ([`locks::LOCKABLE`]); a
    /// child may set one tighter, never looser. None unless configured.
    pub locked: Vec<String>,
    /// What a Run may do once it has read untrusted input; strict unless configured.
    pub exposure: ExposurePolicy,
    /// When an Agent working here is quarantined.
    pub quarantine: QuarantinePolicy,
    /// Which irreversible steps need a person's approval; strict unless configured.
    pub green_ink: GreenInkPolicy,
    /// What AI6 writes on a Mission's linked issues and how; strict unless configured.
    pub issues: IssuePolicy,
    /// The clearance from which an Agent changes this Operation's memory at once; below it, or with
    /// none, its change is a proposal a person decides.
    pub memory_write: Option<String>,
    /// How briefs are vetted before they are placed; every check on unless configured.
    pub vetting: VettingPolicy,
    /// Which review policy applies to its Missions at each gate; none unless configured.
    pub review: ReviewChoice,
    /// Work sources (trackers, CI) this Operation takes briefs from.
    pub sources: BTreeMap<String, SourceInstance>,
    /// Who decides what a Source item becomes; the Operation's charge unless configured.
    pub intake: SourceIntake,
    /// The Agent role the first run of a Source item takes when nothing else names one: its
    /// assessment's, or one an earlier queued brief has come first.
    pub intake_role: Option<String>,
    /// Standing orders that queue a brief on a schedule, once an operator authorizes them.
    pub sleepers: BTreeMap<String, Sleeper>,
    /// The account pools its Missions may draw from; `None` (the default) is every pool
    /// whose own `operations` admit the Operation.
    pub pools: Option<Vec<String>>,
    /// The overlays its Missions' Runs get after their Agent's loadout's, by
    /// `[overlay.<name>]` name: it only adds to what the loadout issues.
    pub overlays: Vec<String>,
    /// Whether a harness may load the settings its working directory carries; `ignore`
    /// unless configured.
    pub harness: HarnessPolicy,
    /// When M asks a person to raise an Agent's clearance here.
    pub promotion: PromotionPolicy,
    /// What its scorecard covers.
    pub scorecard: ScorecardPolicy,
    /// What M may do from the scorecard.
    pub stewardship: StewardshipPolicy,
    /// How long its settled Missions are kept before a Station purges them; none unless configured.
    pub retention: RetentionPolicy,
    /// Each key its definition was resolved with, dotted, and the Operation that wrote it.
    origins: BTreeMap<String, String>,
    /// The definition it was resolved from, its ancestors' keys layered in.
    definition: Definition,
}

/// The keys of an Operation's definition as one guatiao value, shown as the JSON a record holds.
#[derive(Clone, Default, PartialEq, Eq)]
struct Definition(guatiao::Map);

impl fmt::Debug for Definition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = guatiao::Value::from(self.0.clone());
        match serde_json::to_string(&guatiao_serde::Serializable::from(&value)) {
            Ok(json) => f.write_str(&json),
            Err(_) => f.write_str("{..}"),
        }
    }
}

/// How an Operation's Missions get their working directory (`workspace = { .. }`).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// The safe-house provider ID. `None` picks `git` when the Operation's path is a Git
    /// checkout, and otherwise works in the Operation's directory with no safe house.
    pub provider: Option<String>,
    /// Where the work comes from; defaults to the Operation's `path`.
    pub source: Option<PathBuf>,
    /// Revision a safe house starts from.
    pub base: String,
    /// Branch name template; `{id}`, `{slug}` and `{operation}` are filled in.
    pub branch: String,
    /// Whether each Mission gets its own copy. `false` works in the source in place.
    pub isolate: bool,
    /// The Git remote, by name or URL, a Mission's safe house is checkpointed to, so a
    /// later run on another Station starts from its work. `None` (the default) pushes
    /// nothing.
    pub checkpoint_remote: Option<String>,
    /// Seconds between checkpoints while a Run runs.
    pub checkpoint_secs: u64,
}

/// Seconds between safe-house checkpoints when an Operation does not say.
pub const DEFAULT_CHECKPOINT_SECS: u64 = 300;

impl Default for Workspace {
    /// Isolated copies from `HEAD` on branch `{id}-{slug}`, checkpointed nowhere, every
    /// [`DEFAULT_CHECKPOINT_SECS`].
    fn default() -> Self {
        Self {
            provider: None,
            source: None,
            base: "HEAD".to_owned(),
            branch: "{id}-{slug}".to_owned(),
            isolate: true,
            checkpoint_remote: None,
            checkpoint_secs: DEFAULT_CHECKPOINT_SECS,
        }
    }
}

/// What happens to a Mission whose Run is lost with its Station (`on_lost`).
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Deserialize,
    serde::Serialize,
    ToValue,
    FromValue,
    Schema,
)]
#[serde(rename_all = "snake_case")]
#[map(rename_all = "snake_case")]
pub enum OnLost {
    /// Try again as a new run on another eligible Station, with a hand-off brief, until
    /// the Registry's run limit.
    #[default]
    #[schema(label = "Try again on another Station, with a hand-off")]
    Retry,
    /// File the Mission as failed.
    #[schema(label = "File the Mission as failed")]
    Fail,
}

impl Operation {
    /// This Operation, subordinate to the Operation `parent`.
    #[must_use]
    pub fn parent(mut self, parent: impl Into<String>) -> Self {
        self.parent = Some(parent.into());
        self
    }

    /// Each key its definition was resolved with, dotted (`green_ink.kinds`), and the codename
    /// of the Operation that wrote it: this one, or the ancestor it was inherited from. A key
    /// no definition wrote has its default and no entry; an Operation built in code has none.
    pub fn origins(&self) -> &BTreeMap<String, String> {
        &self.origins
    }

    /// The definition it was resolved from, as the keys of an `[operation.<id>]` table with
    /// its ancestors' keys layered in, before presets and defaults; [`origins`](Self::origins)
    /// names the writer of each. Empty for an Operation built in code.
    pub fn definition(&self) -> &guatiao::Map {
        &self.definition.0
    }

    /// Whether a Mission of this Operation has no place to work: no `path`, `theater` or
    /// `workspace.source`. Such an Operation only groups others; intake refuses its briefs.
    pub fn has_nowhere_to_work(&self) -> bool {
        self.path.is_none() && self.theater.is_none() && self.workspace.source.is_none()
    }

    /// The provider that makes this Operation's safe houses, or `None` when Missions work
    /// in the Operation's directory without one.
    pub fn safe_house_provider(&self) -> Option<String> {
        if let Some(provider) = &self.workspace.provider {
            return Some(provider.clone());
        }
        let source = self.workspace.source.as_ref().or(self.path.as_ref())?;
        source.join(".git").exists().then(|| "git".to_owned())
    }
}

/// Git author identity configured by an Operation.
#[derive(
    Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize, ToValue, FromValue, Schema, Form,
)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct CoverIdentity {
    /// The name on its commits.
    #[schema(title = "Author name")]
    pub name: String,
    /// The email address on its commits.
    #[schema(title = "Author email", format = "email")]
    pub email: String,
}

/// Loaded global Operation registry and Agent roster.
#[derive(Debug, Clone, Default)]
pub struct Roster {
    operations: BTreeMap<String, Operation>,
    agents: BTreeMap<String, AgentEntry>,
    roles: BTreeMap<String, AgentRole>,
    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    covers: Covers,
    assistant: AssistantSettings,
    settings: RosterSettings,
    reviews: BTreeMap<String, ReviewPolicy>,
    charges: BTreeMap<String, Charge>,
}

/// How deep an Operation may sit in the tree of Operations by default: 64 levels, a root
/// being the first.
pub const DEFAULT_MAX_OPERATION_DEPTH: usize = 64;

/// How many read-in and cover pairs one compartment may have by default.
pub const DEFAULT_MAX_COMPARTMENT_RULES: usize = 10_000;

/// Settings that apply to the whole roster: the `roster` record (a `[roster]` table in the
/// global `operations` file).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
pub struct RosterSettings {
    /// How many levels the tree of Operations may have, a root being the first. A missing
    /// parent or a cycle is refused whatever this says.
    #[schema(title = "Deepest Operation tree")]
    #[map(default = RosterSettings::default().max_operation_depth)]
    pub max_operation_depth: Limit,
    /// How many read-in and cover pairs one compartment may have.
    #[schema(title = "Largest compartment")]
    #[map(default = RosterSettings::default().max_compartment_rules)]
    pub max_compartment_rules: Limit,
    /// `[roster.reports]`: the lists Reports are marked and prioritised from.
    #[schema(title = "Reports")]
    #[map(default)]
    pub reports: ReportSettings,
    /// `[roster.usage]`: how long a reading of a pool account's usage stands.
    #[schema(title = "Account usage")]
    #[map(default)]
    pub usage: UsageSettings,
}

/// How long a reading of a pool account's usage stands: the `usage` table of the `roster` record.
/// A Station reads an account only when something asks (a person, an Agent, or an event such as a
/// route about to choose an account), and never on a timer.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
pub struct UsageSettings {
    /// Seconds a reading of an account's usage stands: a request for the same account within it
    /// is answered from the reading, so a burst of asks reaches the provider once. 0 reads at
    /// every ask.
    #[schema(title = "Keep a reading of an account's usage for")]
    #[map(default = UsageSettings::default().keep)]
    pub keep: Seconds,
}

impl Default for UsageSettings {
    fn default() -> Self {
        Self {
            keep: Seconds::new(60),
        }
    }
}

impl Default for RosterSettings {
    /// [`DEFAULT_MAX_OPERATION_DEPTH`] levels.
    fn default() -> Self {
        Self {
            max_operation_depth: Limit::at(DEFAULT_MAX_OPERATION_DEPTH as u64),
            max_compartment_rules: Limit::at(DEFAULT_MAX_COMPARTMENT_RULES as u64),
            reports: ReportSettings::default(),
            usage: UsageSettings::default(),
        }
    }
}

impl RosterSettings {
    /// Settings with every value at its default.
    pub fn new() -> Self {
        Self::default()
    }

    /// These settings with `max_operation_depth` set.
    #[must_use]
    pub fn max_operation_depth(mut self, depth: Limit) -> Self {
        self.max_operation_depth = depth;
        self
    }

    /// These settings with the Report lists `reports`.
    #[must_use]
    pub fn reports(mut self, reports: ReportSettings) -> Self {
        self.reports = reports;
        self
    }

    /// These settings with `max_compartment_rules` set.
    #[must_use]
    pub fn max_compartment_rules(mut self, rules: Limit) -> Self {
        self.max_compartment_rules = rules;
        self
    }

    /// Checks every value: a depth bound of at least 1.
    ///
    /// # Errors
    ///
    /// Names the first key that is not acceptable.
    pub fn validate(&self) -> Result<(), RosterError> {
        if self.max_operation_depth == Limit::at(0) {
            return Err(error(
                "roster.max_operation_depth must be at least 1, or \"none\"",
            ));
        }
        Ok(())
    }

    /// Each value looser than its default, worded for a log line.
    pub fn weakenings(&self) -> Vec<String> {
        let mut weakened = Vec::new();
        if self
            .max_operation_depth
            .get()
            .is_none_or(|depth| depth > DEFAULT_MAX_OPERATION_DEPTH as u64)
        {
            weakened.push(format!(
                "roster.max_operation_depth {} is looser than the default \
                 {DEFAULT_MAX_OPERATION_DEPTH}",
                self.max_operation_depth
            ));
        }
        if self
            .max_compartment_rules
            .get()
            .is_none_or(|rules| rules > DEFAULT_MAX_COMPARTMENT_RULES as u64)
        {
            weakened.push(format!(
                "roster.max_compartment_rules {} is looser than the default \
                 {DEFAULT_MAX_COMPARTMENT_RULES}",
                self.max_compartment_rules
            ));
        }
        weakened
    }
}

/// Configuration could not be read or resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterError {
    message: String,
    kind: RosterErrorKind,
}

/// What kind of failure a [`RosterError`] is.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RosterErrorKind {
    /// The configuration is not acceptable: the change or file is refused as it stands.
    Invalid,
    /// The configuration could not be read or written; trying again may succeed.
    Unavailable,
    /// The source does not take changes ([`ConfigProvider::put`](crate::ConfigProvider::put)).
    ReadOnly,
    /// A change that named the record it expected ([`ConfigProvider::put_if`](crate::ConfigProvider::put_if))
    /// found another: it was changed meanwhile.
    Conflict,
}

impl RosterError {
    /// A failure to read or write the configuration, for a provider built outside this crate.
    pub fn unavailable(message: impl Into<String>) -> Self {
        error_of(RosterErrorKind::Unavailable, message)
    }

    /// What kind of failure this is.
    pub fn kind(&self) -> RosterErrorKind {
        self.kind
    }
}

impl std::fmt::Display for RosterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RosterError {}

/// One Agent of a [`Roster`]: as a configuration file defines it, where unset settings come
/// from the Agent it extends, or complete as built in code.
#[derive(Debug, Clone)]
enum AgentEntry {
    Defined(AgentDefinition),
    Built(Agent),
}

impl AgentEntry {
    fn aliases(&self) -> &[String] {
        match self {
            Self::Defined(definition) => &definition.aliases,
            Self::Built(agent) => &agent.aliases,
        }
    }

    fn clearance(&self) -> &str {
        match self {
            Self::Defined(definition) => definition.clearance.unwrap_or_default().as_str(),
            Self::Built(agent) => &agent.clearance,
        }
    }
}

/// Collects the typed records of a [`Roster`]; [`RosterBuilder::build`] checks them.
#[derive(Debug, Clone, Default)]
#[must_use]
pub struct RosterBuilder {
    operations: Vec<Operation>,
    agents: Vec<Agent>,
    roles: Vec<AgentRole>,
    covers: Covers,
    assistant: AssistantSettings,
    settings: RosterSettings,
    reviews: BTreeMap<String, ReviewPolicy>,
    charges: Vec<Charge>,
}

impl RosterBuilder {
    /// Registers an Operation.
    pub fn operation(mut self, operation: Operation) -> Self {
        self.operations.push(operation);
        self
    }

    /// Adds an Agent.
    pub fn agent(mut self, agent: Agent) -> Self {
        self.agents.push(agent);
        self
    }

    /// Adds an Agent role.
    pub fn role(mut self, role: AgentRole) -> Self {
        self.roles.push(role);
        self
    }

    /// Adds a review policy; [`RosterBuilder::build`] checks it and what names it.
    pub fn review(mut self, name: impl Into<String>, policy: ReviewPolicy) -> Self {
        self.reviews.insert(name.into(), policy);
        self
    }

    /// Adds a charge; [`RosterBuilder::build`] checks its Agent and scope.
    pub fn charge(mut self, charge: Charge) -> Self {
        self.charges.push(charge);
        self
    }

    /// Adds a cover policy, replacing a built-in or earlier one with the same name.
    pub fn cover(mut self, cover: Cover) -> Self {
        self.covers.insert(cover);
        self
    }

    /// Sets Moneypenny's `[assistant]` settings.
    pub fn assistant(mut self, settings: AssistantSettings) -> Self {
        self.assistant = settings;
        self
    }

    /// Sets the roster-wide settings (the `roster` record).
    pub fn settings(mut self, settings: RosterSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Sets how many levels the tree of Operations may have. The default
    /// is [`DEFAULT_MAX_OPERATION_DEPTH`].
    pub fn max_operation_depth(mut self, depth: Limit) -> Self {
        self.settings.max_operation_depth = depth;
        self
    }

    /// Sets how many read-in and cover pairs one compartment may have. The default is
    /// [`DEFAULT_MAX_COMPARTMENT_RULES`].
    pub fn max_compartment_rules(mut self, rules: Limit) -> Self {
        self.settings.max_compartment_rules = rules;
        self
    }

    /// The roster of these records, checked as [`Roster::from_parts`] checks them, with the
    /// assistant settings checked by [`AssistantSettings::validate`] and the tree of
    /// Operations by these roster settings.
    ///
    /// # Errors
    ///
    /// As [`Roster::from_parts`], or assistant or roster settings that are not acceptable.
    pub fn build(self) -> Result<Roster, RosterError> {
        self.assistant.validate().map_err(error)?;
        let mut roster = Roster::from_parts_with(
            self.settings,
            self.operations,
            self.agents,
            self.roles,
            self.covers,
        )?;
        roster.assistant = self.assistant;
        for (name, policy) in &self.reviews {
            policy
                .validate()
                .map_err(|reason| error(format!("review {name:?}: {reason}")))?;
        }
        roster.reviews = self.reviews;
        roster.check_reviews()?;
        roster.check_intake_roles()?;
        roster.charges = self
            .charges
            .into_iter()
            .map(|charge| (charge.scope.to_string(), charge))
            .collect();
        roster.check_charges()?;
        Ok(roster)
    }
}

/// What [`Roster::select_agent`] looks for. The default asks for any Agent of the global
/// roster, whatever its handler or retirement date.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default)]
#[must_use]
pub struct AgentQuery<'a> {
    /// The Operation the Agent must be posted to; `None` is the global roster.
    pub operation: Option<&'a str>,
    /// The role it must be qualified for, or a qualified role name such as `analyst/deep`.
    pub role: Option<&'a str>,
    /// Tags it must carry, all of them.
    pub tags: &'a [String],
    /// The handlers that can run now; `None` takes any handler.
    pub available_handlers: Option<&'a [String]>,
    /// Agents to pass over, such as quarantined ones.
    pub excluded: &'a [String],
    /// Unix seconds to judge retirement at; `None` ignores retirement.
    pub now: Option<i64>,
}

impl<'a> AgentQuery<'a> {
    /// Any Agent of the global roster.
    pub fn new() -> Self {
        Self::default()
    }

    /// Posted to `operation`.
    pub fn operation(mut self, operation: Option<&'a str>) -> Self {
        self.operation = operation;
        self
    }

    /// Qualified for `role`.
    pub fn role(mut self, role: Option<&'a str>) -> Self {
        self.role = role;
        self
    }

    /// Carrying every one of `tags`.
    pub fn tags(mut self, tags: &'a [String]) -> Self {
        self.tags = tags;
        self
    }

    /// With a handler among `handlers`, when given.
    pub fn handlers(mut self, handlers: Option<&'a [String]>) -> Self {
        self.available_handlers = handlers;
        self
    }

    /// Not one of `agents`.
    pub fn excluding(mut self, agents: &'a [String]) -> Self {
        self.excluded = agents;
        self
    }

    /// Not retired at `now` (Unix seconds).
    pub fn at(mut self, now: i64) -> Self {
        self.now = Some(now);
        self
    }
}

impl Roster {
    /// The review policies there are, by name.
    pub fn reviews(&self) -> &BTreeMap<String, ReviewPolicy> {
        &self.reviews
    }

    /// The charges there are, by scope (`m`, `operation:<codename>`, `station:<id>`).
    pub fn charges(&self) -> &BTreeMap<String, Charge> {
        &self.charges
    }

    /// Checks that each charge names an Agent of the global roster, and Operations the roster has:
    /// an Operation's charge its own, and the Operation its Cables go in.
    fn check_charges(&self) -> Result<(), RosterError> {
        for (scope, charge) in &self.charges {
            charge
                .settings
                .validate(&charge.scope)
                .map_err(|reason| error(format!("charge {scope:?} {reason}")))?;
            let agent = &charge.settings.agent;
            let roster = &self.agents;
            let aliased = |entry: &AgentEntry| entry.aliases().iter().any(|alias| alias == agent);
            let Some(entry) = roster
                .get(agent)
                .or_else(|| roster.values().find(|entry| aliased(entry)))
            else {
                return Err(error(format!(
                    "charge {scope:?}: its Agent {agent:?} is not on the roster"
                )));
            };
            // Its triage Agent only reads, so it holds no clearance in particular.
            if let Some(triage) = &charge.settings.triage
                && !roster.contains_key(triage)
                && !roster
                    .values()
                    .any(|entry| entry.aliases().iter().any(|alias| alias == triage))
            {
                return Err(error(format!(
                    "charge {scope:?}: its triage Agent {triage:?} is not on the roster"
                )));
            }
            // An Operation's charge is its 00 Agent in charge: it decides whether the Operation's
            // Missions are done.
            if charge.scope.operation().is_some() && entry.clearance() != "00" {
                return Err(error(format!(
                    "charge {scope:?}: its Agent {agent:?} holds clearance {:?}, and an Operation's \
                     charge is kept by an Agent that holds 00",
                    entry.clearance()
                )));
            }
            if let Some(operation) = charge.settings.cable_operation(&charge.scope)
                && self.operation(operation).is_err()
            {
                return Err(error(format!(
                    "charge {scope:?}: Operation {operation:?} is not on the roster"
                )));
            }
        }
        Ok(())
    }

    /// Checks that what names a review policy names one that exists, and that a panel's seats name
    /// Agents and roles the global roster has: a review takes neither from a checkout's files.
    /// Checks that each Operation's `intake_role` is a role of the roster.
    fn check_intake_roles(&self) -> Result<(), RosterError> {
        for operation in self.operations.values() {
            if let Some(role) = &operation.intake_role
                && self.role(role).is_err()
            {
                return Err(error(format!(
                    "Operation {:?}: intake_role names role {role:?}, which does not exist; \
                     the roles are {}",
                    operation.id,
                    self.roles()
                        .map(|role| role.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
        Ok(())
    }

    fn check_reviews(&self) -> Result<(), RosterError> {
        for (name, policy) in &self.reviews {
            for seat in &policy.panel {
                if let Some(agent) = &seat.agent
                    && !self.agents.contains_key(agent)
                {
                    return Err(error(format!(
                        "review {name:?}: its panel names Agent {agent:?}, which is not on the \
                         roster"
                    )));
                }
                if let Some(role) = &seat.role
                    && self.role(role).is_err()
                {
                    return Err(error(format!(
                        "review {name:?}: its panel names role {role:?}, which does not exist"
                    )));
                }
            }
        }
        let choosers = self
            .operations
            .values()
            .map(|operation| (format!("Operation {:?}", operation.id), &operation.review))
            .chain(
                self.roles
                    .values()
                    .map(|role| (format!("role {:?}", role.id), &role.review)),
            );
        for (who, choice) in choosers {
            if let Some(name) = choice
                .named()
                .find(|name| !self.reviews.contains_key(*name))
            {
                return Err(error(format!(
                    "{who} names review policy {name:?}, which does not exist"
                )));
            }
        }
        Ok(())
    }

    /// Moneypenny's settings, the `[assistant]` table of the global `agents` file; the default
    /// when it has none.
    pub fn assistant(&self) -> &AssistantSettings {
        &self.assistant
    }

    /// Builds a roster from typed records, with no configuration files: the way in for
    /// configuration kept anywhere else.
    ///
    /// Each Operation and role is checked as a configuration file is; each Agent's codename
    /// and clearance are checked here rather than when it is first resolved. `covers` holds
    /// the cover policies, built-in ones included ([`Covers::default`]).
    ///
    /// # Errors
    ///
    /// Returns an error naming the first record that is not acceptable, or an Operation key,
    /// Agent codename or role ID given twice; a `parent` that is not registered, a cycle of
    /// parents, or a tree of Operations deeper than [`DEFAULT_MAX_OPERATION_DEPTH`] levels.
    pub fn from_parts(
        operations: impl IntoIterator<Item = Operation>,
        agents: impl IntoIterator<Item = Agent>,
        roles: impl IntoIterator<Item = AgentRole>,
        covers: Covers,
    ) -> Result<Self, RosterError> {
        Self::from_parts_with(RosterSettings::default(), operations, agents, roles, covers)
    }

    /// As [`Roster::from_parts`], with the tree of Operations checked against `settings`.
    fn from_parts_with(
        settings: RosterSettings,
        operations: impl IntoIterator<Item = Operation>,
        agents: impl IntoIterator<Item = Agent>,
        roles: impl IntoIterator<Item = AgentRole>,
        covers: Covers,
    ) -> Result<Self, RosterError> {
        settings.validate()?;
        let mut roster = Self {
            covers,
            settings,
            ..Self::default()
        };
        for operation in operations {
            operation.validate()?;
            roster.register(operation)?;
        }
        roster.check_tree()?;
        locks::check(roster.operations.values())?;
        for agent in agents {
            validate_codename(&agent.id)?;
            validate_clearance(&agent.clearance)
                .map_err(|reason| error(format!("Agent {:?}: {reason}", agent.id)))?;
            validate_retire_on(&agent)?;
            validate_routes(&agent)?;
            let id = agent.id.clone();
            if roster.agents.contains_key(&id) {
                return Err(error(format!("Agent {id:?} is given twice")));
            }
            roster.agents.insert(id, AgentEntry::Built(agent));
        }
        for role in roles {
            role.validate()?;
            if roster.roles.contains_key(&role.id) {
                return Err(error(format!("Agent role {:?} is given twice", role.id)));
            }
            roster.roles.insert(role.id.clone(), role);
        }
        Ok(roster)
    }

    /// Starts a roster from typed records; see [`Roster::from_parts`].
    pub fn builder() -> RosterBuilder {
        RosterBuilder::default()
    }

    /// Adds an Operation whose codename and project name are both still unused.
    fn register(&mut self, operation: Operation) -> Result<(), RosterError> {
        for key in operation.name.iter().chain(std::iter::once(&operation.id)) {
            if self
                .operations
                .values()
                .any(|other| other.id == *key || other.name.as_deref() == Some(key.as_str()))
            {
                return Err(error(format!(
                    "Operation key {key:?} is already registered"
                )));
            }
        }
        self.operations.insert(operation.id.clone(), operation);
        Ok(())
    }

    #[cfg_attr(
        not(feature = "daemon"),
        allow(dead_code, reason = "used only by the daemon")
    )]
    pub(crate) fn cover(&self, name: &str) -> Result<&Cover, CoverError> {
        self.covers.get(name)
    }

    /// Finds a configured role by its canonical identifier or a qualified role name.
    pub fn role(&self, key: &str) -> Result<&AgentRole, RosterError> {
        self.roles
            .get(key)
            .or_else(|| {
                self.roles
                    .iter()
                    .filter(|(id, _)| key.starts_with(&format!("{id}/")))
                    .max_by_key(|(id, _)| id.len())
                    .map(|(_, role)| role)
            })
            .ok_or_else(|| error(format!("no configured Agent role {key:?}")))
    }

    /// The codenames of the global roster's Agents, in order.
    pub fn agent_ids(&self) -> impl Iterator<Item = &str> {
        self.agents.keys().map(String::as_str)
    }

    /// Lists configured Agent roles in stable identifier order.
    pub fn roles(&self) -> impl Iterator<Item = &AgentRole> {
        self.roles.values()
    }

    /// Finds an Operation by codename or project name.
    pub fn operation(&self, key: &str) -> Result<&Operation, RosterError> {
        self.operations
            .get(key)
            .or_else(|| {
                self.operations
                    .values()
                    .find(|operation| operation.name.as_deref() == Some(key))
            })
            .ok_or_else(|| error(format!("no registered Operation {key:?}")))
    }

    /// Resolves a global Agent and, for a registered Operation, its trusted local override.
    pub fn agent(
        &self,
        operation_key: Option<&str>,
        agent_key: &str,
    ) -> Result<Agent, RosterError> {
        let operation = operation_key.map(|key| self.operation(key)).transpose()?;
        let mut definitions = self.agents.clone();
        if let Some(operation) = operation
            && let Some(path) = self.operation_agent_file(operation)?
        {
            let local = parse_operation_agents(&path)?;
            definitions.extend(
                local
                    .agent
                    .into_iter()
                    .map(|(id, definition)| (id, AgentEntry::Defined(definition))),
            );
        }
        let agent = resolve_agent(agent_key, &definitions, &mut BTreeSet::new())?;
        if let Some(operation) = operation {
            if !operation.roster.is_empty()
                && !operation.roster.iter().any(|member| {
                    member == &agent.id || agent.aliases.iter().any(|alias| alias == member)
                })
            {
                return Err(error(format!(
                    "Agent {:?} is not posted to Operation {:?}",
                    agent.id, operation.id
                )));
            }
            if clearance_rank(&agent.clearance)? > clearance_rank(&operation.clearance)? {
                return Err(error(format!(
                    "Agent {:?} clearance {:?} exceeds Operation {:?} clearance {:?}",
                    agent.id, agent.clearance, operation.id, operation.clearance
                )));
            }
        }
        Ok(agent)
    }

    /// Selects the highest-priority Agent posted to the query's Operation that is qualified
    /// for its role and carries every tag.
    ///
    /// An Agent whose handler is not among `available_handlers`, that is `excluded` (a
    /// quarantined one) or that is retired at `now` is skipped, so the next qualified Agent
    /// (its backup) is chosen instead. When only retired Agents qualify, the error names
    /// them and their dates.
    ///
    /// # Errors
    ///
    /// No Agent qualifies, or the Operation is not registered or its checkout's
    /// `.ai6/agents` cannot be read.
    pub fn select_agent(&self, query: &AgentQuery<'_>) -> Result<Agent, RosterError> {
        let AgentQuery {
            operation: operation_key,
            role,
            tags,
            available_handlers,
            excluded,
            now,
        } = *query;
        let mut keys: BTreeSet<String> = self.agents.keys().cloned().collect();
        if let Some(operation) = operation_key.map(|key| self.operation(key)).transpose()?
            && let Some(path) = self.operation_agent_file(operation)?
        {
            let local = parse_operation_agents(&path)?;
            keys.extend(local.agent.into_keys());
        }

        let mut candidates = BTreeMap::new();
        let mut retired = Vec::new();
        for key in keys {
            let Ok(agent) = self.agent(operation_key, &key) else {
                continue;
            };
            let role_matches = role.is_none_or(|requested| agent.has_role(requested));
            let tags_match = tags.iter().all(|tag| agent.tags.contains(tag));
            if !role_matches || !tags_match || excluded.contains(&agent.id) {
                continue;
            }
            if now.is_some_and(|now| agent.is_retired(now)) {
                retired.push(format!(
                    "{} retired on {}",
                    agent.id,
                    agent.retire_on.as_deref().unwrap_or_default()
                ));
                continue;
            }
            let available = available_handlers.is_none_or(|handlers| agent.runs_on(handlers));
            if available {
                candidates.insert(agent.id.clone(), agent);
            }
        }
        candidates
            .into_values()
            .max_by(|left, right| {
                left.priority
                    .cmp(&right.priority)
                    .then_with(|| right.id.cmp(&left.id))
            })
            .ok_or_else(|| {
                let wanted = role.unwrap_or("any role");
                if retired.is_empty() {
                    error(format!(
                        "no available Agent matches role {wanted:?} and tags {}",
                        tags.join(", ")
                    ))
                } else {
                    error(format!(
                        "no qualified Agent for role {wanted:?}; {}",
                        retired.join(", ")
                    ))
                }
            })
    }

    /// Resolves every global Agent, `extends` and clearance included, as a SQL roster does
    /// when it is read: an Agent that cannot be resolved is an error here rather than missing
    /// when it is first wanted. An Operation's trusted `.ai6/agents` file is not read.
    ///
    /// # Errors
    ///
    /// Returns an error naming the first Agent that cannot be resolved.
    pub fn check_agents(&self) -> Result<(), RosterError> {
        for key in self.agents.keys() {
            resolve_agent(key, &self.agents, &mut BTreeSet::new())?;
        }
        Ok(())
    }

    /// Lists the Agents posted to a registered Operation after applying its roster policy.
    pub fn agents_for_operation(&self, operation_key: &str) -> Result<Vec<Agent>, RosterError> {
        let operation = self.operation(operation_key)?;
        let mut keys: BTreeSet<String> = self.agents.keys().cloned().collect();
        if let Some(path) = self.operation_agent_file(operation)? {
            let local = parse_operation_agents(&path)?;
            keys.extend(local.agent.into_keys());
        }

        let mut agents = BTreeMap::new();
        for key in keys {
            if let Ok(agent) = self.agent(Some(operation_key), &key) {
                agents.insert(agent.id.clone(), agent);
            }
        }
        Ok(agents.into_values().collect())
    }

    /// Reads every Operation's relative `path`, `config` and `workspace.source` from `base`
    /// instead of the working directory, as one Station's `[ops] base` says. A path with a root
    /// or a drive is kept as written.
    pub fn rebase_operations(&mut self, base: &Path) {
        let rebase = |path: &mut PathBuf| {
            if !path.is_absolute() && !path.has_root() {
                *path = base.join(&*path);
            }
        };
        for operation in self.operations.values_mut() {
            for path in [
                operation.path.as_mut(),
                operation.config.as_mut(),
                operation.workspace.source.as_mut(),
            ]
            .into_iter()
            .flatten()
            {
                rebase(path);
            }
        }
    }

    /// Why `agent` cannot take work of `operation` that asks for `role` at `now`, or `None`
    /// when it can: it does not resolve, is not posted to the Operation, is retired, or lacks
    /// the role (the reason names what it holds).
    pub fn pin_problem(
        &self,
        operation: &str,
        agent: &str,
        role: Option<&str>,
        now: i64,
    ) -> Option<String> {
        let found = match self.agent(Some(operation), agent) {
            Ok(found) => found,
            Err(failure) => return Some(format!("is not available: {failure}")),
        };
        if found.is_retired(now) {
            return Some(format!(
                "is retired (on {})",
                found.retire_on.as_deref().unwrap_or_default()
            ));
        }
        let role = role?;
        (!found.has_role(role)).then(|| {
            format!(
                "does not hold role {role} (it holds: {})",
                if found.roles.is_empty() {
                    "none".to_owned()
                } else {
                    found.roles.join(", ")
                }
            )
        })
    }

    /// The pins of every Operation's sleepers that name an Agent that cannot take them.
    /// A sleeper with a role and no Agent has no pin to check.
    pub fn pin_problems(&self, now: i64) -> Vec<PinProblem> {
        let mut problems = Vec::new();
        for operation in self.operations.values() {
            for (name, sleeper) in &operation.sleepers {
                let Some(agent) = sleeper.agent.as_deref() else {
                    continue;
                };
                if let Some(reason) =
                    self.pin_problem(&operation.id, agent, sleeper.role.as_deref(), now)
                {
                    problems.push(PinProblem::new(
                        &operation.id,
                        format!("sleeper {name}"),
                        agent,
                        reason,
                    ));
                }
            }
        }
        problems
    }

    /// Lists registered Operations in stable codename order.
    pub fn operations(&self) -> impl Iterator<Item = &Operation> {
        self.operations.values()
    }

    /// The roster-wide settings (the `roster` record).
    pub fn settings(&self) -> &RosterSettings {
        &self.settings
    }

    /// The codename of the Operation `key` (codename or project name) is subordinate to;
    /// `None` for a root or an Operation that is not registered.
    pub fn parent(&self, key: &str) -> Option<&str> {
        self.operation(key).ok()?.parent.as_deref()
    }

    /// The codenames of the Operations directly subordinate to `key`, in codename order.
    pub fn children(&self, key: &str) -> Vec<&str> {
        let Ok(operation) = self.operation(key) else {
            return Vec::new();
        };
        self.operations
            .values()
            .filter(|child| child.parent.as_deref() == Some(operation.id.as_str()))
            .map(|child| child.id.as_str())
            .collect()
    }

    /// The codenames of the Operations `key` is subordinate to, nearest first: its parent,
    /// that one's parent, and so on to its root. Empty for a root or an Operation that is not
    /// registered.
    pub fn lineage(&self, key: &str) -> Vec<&str> {
        let mut lineage = Vec::new();
        let Ok(mut operation) = self.operation(key) else {
            return lineage;
        };
        // The tree was checked when the roster was built; the bound only guards the loop.
        while lineage.len() < self.operations.len()
            && let Some(parent) = operation
                .parent
                .as_deref()
                .and_then(|parent| self.operations.get(parent))
        {
            lineage.push(parent.id.as_str());
            operation = parent;
        }
        lineage
    }

    /// The codename of `key` and of every Operation under it, depth first, children in
    /// codename order. Empty for an Operation that is not registered.
    pub fn subtree(&self, key: &str) -> Vec<&str> {
        let Ok(operation) = self.operation(key) else {
            return Vec::new();
        };
        let mut subtree = Vec::new();
        let mut pending = vec![operation.id.as_str()];
        while let Some(id) = pending.pop() {
            if subtree.len() >= self.operations.len() {
                break;
            }
            subtree.push(id);
            let mut children = self.children(id);
            children.reverse();
            pending.extend(children);
        }
        subtree
    }

    /// Refuses a parent that is not registered, a cycle of parents, or a tree deeper than
    /// the roster settings allow.
    fn check_tree(&self) -> Result<(), RosterError> {
        let parents = self
            .operations
            .values()
            .map(|operation| (operation.id.as_str(), operation.parent.as_deref()))
            .collect();
        check_tree(&parents, self.settings.max_operation_depth)
    }

    /// The Operation's own agents file in its trusted `.ai6` directory: `agents.cfg`,
    /// `.toml`, `.json`, `.yaml` or `.yml`; `None` when there is none.
    fn operation_agent_file(&self, operation: &Operation) -> Result<Option<PathBuf>, RosterError> {
        let Some(directory) = operation.config.clone().or_else(|| {
            if operation.theater.is_none() {
                operation.path.as_ref().map(|path| path.join(".ai6"))
            } else {
                None
            }
        }) else {
            return Ok(None);
        };
        let found: Vec<PathBuf> = crate::bootstrap::format::EXTENSIONS
            .iter()
            .map(|extension| directory.join(format!("{AGENTS_STEM}.{extension}")))
            .filter(|path| path.is_file())
            .collect();
        match found.as_slice() {
            [] => Ok(None),
            [path] => Ok(Some(path.clone())),
            _ => Err(error(format!(
                "{} are the same file; keep one of them",
                found
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" and ")
            ))),
        }
    }
}

/// Checks the tree that `parents` (each Operation's codename and its parent's) make: every
/// parent registered, no cycle, and no Operation more than `max_depth` levels deep.
fn check_tree(parents: &BTreeMap<&str, Option<&str>>, max_depth: Limit) -> Result<(), RosterError> {
    for (&id, &parent) in parents {
        let mut chain = vec![id];
        let mut next = parent;
        while let Some(parent) = next {
            let Some(&grandparent) = parents.get(parent) else {
                let child = chain.last().copied().unwrap_or(id);
                return Err(error(format!(
                    "Operation {child:?}: parent {parent:?} is not a registered Operation"
                )));
            };
            let cycle = chain.contains(&parent);
            chain.push(parent);
            if cycle {
                return Err(error(format!(
                    "Operation parents form a cycle: {}",
                    chain.join(" -> ")
                )));
            }
            if let Some(max_depth) = max_depth.get()
                && !Limit::at(max_depth).allows(chain.len())
            {
                return Err(error(format!(
                    "Operation {id:?} is more than {max_depth} levels deep \
                     (roster.max_operation_depth)"
                )));
            }
            next = grandparent;
        }
    }
    Ok(())
}

/// The Operations of `definitions`, each the keys of its `[operation.<id>]` table, resolved
/// and checked; `source` names where they came from in error messages.
///
/// The tree is checked against `settings` first; then each definition is layered over its
/// ancestors' ([`inherit::layer`]) up to the nearest one that does not inherit, and read
/// with its presets and defaults.
fn resolve_operations(
    definitions: impl IntoIterator<Item = (String, StoredRecord)>,
    settings: &RosterSettings,
    source: &dyn fmt::Display,
) -> Result<Vec<Operation>, RosterError> {
    let invalid = |id: &str, reason: &dyn fmt::Display| {
        error(format!("{source}: Operation {id:?}: {reason}"))
    };
    let mut tables = BTreeMap::new();
    for (id, definition) in definitions {
        let Some(table) = definition.map().cloned() else {
            return Err(invalid(&id, &"the definition is not a table"));
        };
        tables.insert(id, table);
    }
    let mut parents = BTreeMap::new();
    let mut inherits = BTreeMap::new();
    for (id, table) in &tables {
        let parent = match table.get("parent") {
            None => None,
            Some(value) => match <&str>::try_from(value) {
                Ok(parent) => Some(parent),
                Err(_) => return Err(invalid(id, &"parent must be an Operation's codename")),
            },
        };
        let inherit = match table.get("inherit") {
            None => true,
            Some(value) => match bool::from_value(value) {
                Ok(inherit) => inherit,
                Err(_) => return Err(invalid(id, &"inherit must be true or false")),
            },
        };
        parents.insert(id.as_str(), parent);
        inherits.insert(id.as_str(), inherit);
    }
    check_tree(&parents, settings.max_operation_depth)
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    let mut operations = Vec::new();
    for (id, table) in &tables {
        let mut chain = vec![(id.as_str(), table)];
        let mut current = id.as_str();
        while inherits[current]
            && let Some(parent) = parents[current]
        {
            chain.push((parent, &tables[parent]));
            current = parent;
        }
        chain.reverse();
        let layered = inherit::layer(&chain);
        let definition: OperationDefinition =
            records::from_value(&guatiao::Value::from(layered.definition.clone()))
                .map_err(|reason| invalid(id, &reason))?;
        let mut operation = definition.resolve(id.clone(), source)?;
        operation.origins = layered.origins;
        operation.definition = Definition(layered.definition);
        operations.push(operation);
    }
    locks::check(&operations).map_err(|reason| error(format!("{source}: {reason}")))?;
    Ok(operations)
}

/// The `roster` record's settings, every unset one at its default.
pub(crate) fn roster_settings(
    definition: Option<&StoredRecord>,
    source: &dyn fmt::Display,
) -> Result<RosterSettings, RosterError> {
    let Some(definition) = definition else {
        return Ok(RosterSettings::default());
    };
    let settings: RosterSettings = definition
        .read()
        .map_err(|reason| error(format!("{source}: roster: {reason}")))?;
    settings
        .validate()
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    Ok(settings)
}

/// The Operation records that cannot be read, each with why. An Operation is probed with the
/// ancestors it inherits from, so one whose parent is unreadable is unreadable too.
pub(crate) fn unreadable_operations(
    definitions: &[(String, StoredRecord)],
    settings: &RosterSettings,
    source: &dyn fmt::Display,
) -> Vec<(String, String)> {
    let by_id: BTreeMap<&str, &StoredRecord> = definitions
        .iter()
        .map(|(id, definition)| (id.as_str(), definition))
        .collect();
    let mut unreadable = Vec::new();
    for (id, definition) in definitions {
        let mut chain = vec![(id.clone(), definition.clone())];
        let mut seen = BTreeSet::from([id.as_str()]);
        let mut current = definition;
        while let Some(parent) = current.get_str("parent")
            && seen.insert(parent)
            && let Some(next) = by_id.get(parent)
        {
            chain.push((parent.to_owned(), (*next).clone()));
            current = next;
        }
        if let Err(reason) = resolve_operations(chain, settings, source) {
            unreadable.push((id.clone(), reason.to_string()));
        }
    }
    unreadable
}

/// The Agent records that cannot be read as an Agent, each with why.
pub(crate) fn unreadable_agents(definitions: &[(String, StoredRecord)]) -> Vec<(String, String)> {
    definitions
        .iter()
        .filter_map(|(id, definition)| {
            let read = definition.read::<AgentDefinition>().and_then(|definition| {
                definition
                    .budget
                    .resolve()
                    .map(|_| ())
                    .map_err(|message| message.to_string())
            });
            read.err().map(|reason| (id.clone(), reason))
        })
        .collect()
}

/// The role records that cannot be read, each with why.
pub(crate) fn unreadable_roles(
    definitions: &[(String, StoredRecord)],
    fragments: &BTreeMap<String, String>,
    source: &dyn fmt::Display,
) -> Vec<(String, String)> {
    definitions
        .iter()
        .filter_map(|(id, definition)| {
            let read = definition
                .read::<AgentRoleDefinition>()
                .and_then(|definition| {
                    definition
                        .resolve(id.clone(), fragments, source)
                        .map(|_| ())
                        .map_err(|reason| reason.to_string())
                });
            read.err().map(|reason| (id.clone(), reason))
        })
        .collect()
}

#[derive(Debug, Default, FromValue)]
#[map(deny_unknown_fields)]
struct AgentsDocument {
    #[map(default)]
    agent: BTreeMap<String, AgentDefinition>,
    #[map(default)]
    role: BTreeMap<String, AgentRoleDefinition>,
    #[map(default)]
    fragment: BTreeMap<String, FragmentDefinition>,
    assistant: Option<AssistantSettings>,
}

/// What an Operation's commits that blow their cover do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(rename_all = "snake_case")]
enum OnBlown {
    /// Record it and keep the work.
    #[default]
    #[schema(label = "Record it and keep the work")]
    Flag,
    /// File the Mission as failed.
    #[schema(label = "File the Mission as failed")]
    Fail,
}

impl OnBlown {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Fail => "fail",
        }
    }
}

/// An Operation: a project and how Missions work on it.
#[derive(Debug, Clone, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
#[form(
    section(id = "about", label = "About"),
    section(
        id = "checkout",
        label = "Where the work is",
        help = "A Mission works in this checkout, or on this Theater. An Operation with neither only groups others."
    ),
    section(
        id = "roster",
        label = "Who works here",
        help = "Which Agents and Stations take this Operation's Missions."
    ),
    section(id = "cover", label = "Cover"),
    section(id = "limits", label = "Limits and spending"),
    section(id = "safety", label = "Safety and approvals"),
    section(id = "sources", label = "Sources and standing orders")
)]
pub(crate) struct OperationDefinition {
    /// A longer name for the project; it finds this Operation as its codename does.
    #[schema(title = "Project name", section = "about")]
    name: Option<String>,
    /// What this project is, for the people and Agents working on it.
    #[schema(title = "Description", section = "about")]
    #[map(default)]
    #[form(widget = "textarea")]
    description: String,
    /// The Operation this one sits under. It takes its parent's settings unless told not to.
    #[schema(
        title = "Parent Operation",
        section = "about",
        format = "record:operations"
    )]
    parent: Option<String>,
    /// Layer this Operation's settings over its parent's. Off, it takes no settings from them;
    /// access, account pools and Cables still follow the tree.
    #[schema(title = "Take settings from the parent", section = "about", advanced)]
    #[map(default = OperationDefinition::default().inherit)]
    inherit: bool,

    /// The project's checkout on the Station, such as /srv/projects/alpha. Leave it empty for
    /// work on a Theater.
    #[schema(title = "Checkout path", section = "checkout")]
    path: Option<String>,
    /// The Theater where the project is, when it is not on the Station.
    #[schema(title = "Theater", section = "checkout", format = "reported:theaters")]
    theater: Option<String>,
    /// The ephemeral Theater template a trial runs in instead of the one above. Without it a
    /// trial uses that one, and is refused when its container options mount a volume or pass
    /// an environment variable (`-v`, `-e`, `--mount`), which would reach the Operation's own
    /// files or secrets.
    #[schema(
        title = "Trial Theater",
        section = "checkout",
        format = "reported:theaters"
    )]
    trial_theater: Option<String>,
    /// How each Mission gets its working directory.
    #[schema(title = "Mission workspace", section = "checkout")]
    #[map(default)]
    #[form(form)]
    workspace: WorkspaceDefinition,
    /// Where this project's own settings are, when they are not in its checkout's `.ai6`.
    #[schema(title = "Project settings directory", section = "checkout", advanced)]
    config: Option<String>,

    /// Keep this Operation's work off any route whose source may train on what it is sent. Set it
    /// for a project whose text must not reach such a source; unset, its Runs may use those routes.
    #[schema(title = "Private", section = "roster", advanced)]
    #[map(default)]
    private: bool,
    /// The Agents allowed to work here, by codename. Empty allows every Agent.
    #[schema(title = "Agents", section = "roster", format = "record:agents")]
    #[map(default)]
    roster: Vec<String>,
    /// The highest clearance any Agent has while working here.
    #[schema(title = "Highest clearance", section = "roster")]
    #[map(default)]
    clearance: ClearanceLevel,
    /// The Stations allowed to run these Missions. Empty allows every Station.
    #[schema(
        title = "Stations",
        section = "roster",
        format = "reported:stations",
        advanced
    )]
    #[map(default)]
    stations: Vec<String>,
    /// Labels a Station needs before it takes these Missions, such as os = linux.
    #[schema(title = "Station labels", section = "roster", advanced)]
    #[map(default)]
    station_labels: BTreeMap<String, String>,
    /// Whether Missions go to the least busy place, or fill the busiest place with room.
    #[schema(title = "Placement", section = "roster", advanced)]
    #[map(default)]
    placement: PlacementStrategy,
    /// The account pools its Missions may draw from. Leave it unset for every pool that admits
    /// this Operation.
    #[schema(title = "Account pools", section = "roster", advanced)]
    pools: Option<Vec<String>>,
    /// The overlays its Missions' Runs get after their Agent's loadout's, each an
    /// `[overlay.<name>]`. They add to what the loadout issues and never take any of it away.
    #[schema(title = "Overlays", section = "roster", advanced)]
    #[map(default)]
    overlays: Vec<String>,

    /// The rule its commits follow about naming Agents and models.
    #[schema(
        title = "Cover policy",
        section = "cover",
        format = "record:covers",
        examples("covert".to_owned(), "partial".to_owned(), "overt".to_owned())
    )]
    #[map(default = OperationDefinition::default().cover)]
    cover: String,
    /// The author its Agents commit as.
    #[schema(title = "Commit author", section = "cover", advanced)]
    #[form(form = CoverIdentity)]
    cover_identity: Option<CoverIdentity>,
    /// What happens when a commit breaks the cover policy.
    #[schema(title = "When a cover is blown", section = "cover", advanced)]
    #[map(default)]
    on_blown: OnBlown,

    /// How many of its Missions may run at once. Leave it empty for no limit of its own.
    #[schema(title = "Missions at once", section = "limits", advanced)]
    max_concurrent: Option<usize>,
    /// What happens when a provider's usage limit stops a Run.
    #[schema(title = "When a usage limit is hit", section = "limits", advanced)]
    #[map(default)]
    on_limit: OnLimit,
    /// How long a Run waits when a provider reports a limit but no reset time.
    #[schema(
        title = "Wait when no reset time is given",
        section = "limits",
        format = "seconds",
        advanced
    )]
    #[map(default = OperationDefinition::default().limit_fallback_secs)]
    limit_fallback_secs: u64,
    /// What happens when a Run is lost with its Station.
    #[schema(title = "When a Run is lost", section = "limits", advanced)]
    #[map(default)]
    on_lost: OnLost,
    /// How long a Run's runner may stay out of reach before its Station gives it up as lost.
    #[schema(title = "Lost after", section = "limits", format = "seconds", advanced)]
    #[map(default = OperationDefinition::default().lost_after_secs)]
    lost_after_secs: u64,
    /// What its Missions may spend.
    #[schema(title = "Budget", section = "limits", advanced)]
    #[map(default)]
    #[form(form)]
    budget: BudgetDefinition,
    /// What its whole subtree, itself and every Operation under it, may run and spend.
    #[schema(title = "Whole subtree", section = "limits", advanced)]
    #[map(default)]
    #[form(form)]
    subtree: SubtreeDefinition,
    /// Keys whose value here is a ceiling for every Operation under it: a child may set one
    /// tighter, never looser, and `inherit = false` is no way out. Leave it empty to lock none.
    #[schema(title = "Locked keys", section = "limits", advanced)]
    #[map(default)]
    locked: Vec<String>,

    /// What a Run may do once it has read outside text.
    #[schema(title = "After reading outside text", section = "safety", advanced)]
    #[map(default)]
    #[form(form)]
    exposure: ExposureDefinition,
    /// When an Agent working here is taken off work.
    #[schema(title = "Quarantine", section = "safety", advanced)]
    #[map(default)]
    #[form(form)]
    quarantine: QuarantineDefinition,
    /// Which irreversible steps wait for a person's approval.
    #[schema(title = "Green ink", section = "safety", advanced)]
    #[map(default)]
    #[form(form)]
    green_ink: GreenInkDefinition,
    /// What AI6 writes on the issues its Missions are linked to, and what Agents may ask for there.
    #[schema(title = "Linked issues", section = "safety", advanced)]
    #[map(default)]
    #[form(form)]
    issues: IssuePolicy,
    /// The clearance from which an Agent changes this Operation's memory at once, `field` or `00`.
    /// Below it, or with none, its change is a proposal a person decides. Default: none.
    #[schema(
        title = "Agents who write its memory at once",
        section = "safety",
        advanced
    )]
    memory_write: Option<ClearanceLevel>,
    /// How briefs are checked before they are placed.
    #[schema(title = "Vetting", section = "safety", advanced)]
    vetting: Option<VettingSetting>,
    /// Which review policy checks the plan and the output of its Missions.
    #[schema(title = "Review", section = "safety", advanced)]
    #[map(default)]
    #[form(form)]
    review: ReviewChoice,
    /// When its Agents may load settings their working directory carries.
    #[schema(
        title = "Harness settings in the checkout",
        section = "safety",
        advanced
    )]
    #[map(default)]
    #[form(form)]
    harness: HarnessPolicy,
    /// When M asks a person to raise an Agent's clearance here.
    #[schema(title = "Promotion", section = "safety", advanced)]
    #[map(default)]
    #[form(form)]
    promotion: PromotionDefinition,
    /// What the scorecard of its Agents, routes and models covers.
    #[schema(title = "Scorecard", section = "safety", advanced)]
    #[map(default)]
    #[form(form)]
    scorecard: ScorecardDefinition,
    /// How long its done and failed Missions are kept before they are purged.
    #[schema(title = "Retention", section = "limits", advanced)]
    #[map(default)]
    #[form(form)]
    retention: RetentionDefinition,

    /// Trackers and CI this Operation takes briefs from; each source's settings are its own.
    #[schema(title = "Work sources", section = "sources", advanced)]
    #[map(default)]
    #[form(form = crate::directorates::m::family_forms::SourceInstanceForm)]
    sources: BTreeMap<String, SourceInstance>,
    /// Whether Source items are reported to the charge, which decides what each becomes, or
    /// queued as briefs at once.
    #[schema(title = "Source intake", section = "sources", advanced)]
    #[map(default)]
    intake: SourceIntake,
    /// The Agent role the first run of a Source item takes when nothing else names one: the role
    /// its assessment gives comes first, then one the queued brief already has. It must be a role
    /// of the roster. Unset, the run takes none.
    #[schema(
        title = "Role an intake brief takes when nothing names one",
        section = "sources",
        advanced
    )]
    intake_role: Option<String>,
    /// Briefs queued on a schedule, once an operator authorizes them.
    #[schema(title = "Standing orders", section = "sources", advanced)]
    #[map(default)]
    #[form(form = Sleeper)]
    sleepers: BTreeMap<String, Sleeper>,
}

impl Default for OperationDefinition {
    fn default() -> Self {
        Self {
            name: None,
            description: String::new(),
            parent: None,
            inherit: true,
            path: None,
            theater: None,
            trial_theater: None,
            workspace: WorkspaceDefinition::default(),
            config: None,
            private: false,
            roster: Vec::new(),
            clearance: ClearanceLevel::default(),
            stations: Vec::new(),
            station_labels: BTreeMap::new(),
            placement: PlacementStrategy::default(),
            pools: None,
            overlays: Vec::new(),
            cover: "covert".to_owned(),
            cover_identity: None,
            on_blown: OnBlown::default(),
            max_concurrent: None,
            on_limit: OnLimit::default(),
            limit_fallback_secs: DEFAULT_LIMIT_FALLBACK_SECS,
            on_lost: OnLost::default(),
            lost_after_secs: DEFAULT_LOST_AFTER_SECS,
            budget: BudgetDefinition::default(),
            subtree: SubtreeDefinition::default(),
            locked: Vec::new(),
            exposure: ExposureDefinition::default(),
            quarantine: QuarantineDefinition::default(),
            green_ink: GreenInkDefinition::default(),
            issues: IssuePolicy::default(),
            memory_write: None,
            vetting: None,
            review: ReviewChoice::default(),
            harness: HarnessPolicy::default(),
            promotion: PromotionDefinition::default(),
            scorecard: ScorecardDefinition::default(),
            retention: RetentionDefinition::default(),
            sources: BTreeMap::new(),
            intake: SourceIntake::default(),
            intake_role: None,
            sleepers: BTreeMap::new(),
        }
    }
}

/// How an Operation's Missions get their working directory.
///
/// The safe house is a provider the Stations report, and what it takes is that provider's own
/// configuration: the keys of its schema marked for the Operation (`x-section = "operation"`).
/// Those of a safe house that cuts copies are `base`, `branch`, `isolate`, `checkpoint_remote`
/// and `checkpoint_secs`, which the Station's placement reads (see [`Workspace`]).
#[derive(Debug, Clone, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
struct WorkspaceDefinition {
    /// The safe house that makes each Mission's copy. Leave it empty to use git when the
    /// checkout is a git repository.
    #[schema(title = "Safe house", format = "provider:ai6_safehouse")]
    provider: Option<String>,
    /// Where the work comes from, when it is not the checkout path.
    #[schema(title = "Source", advanced)]
    source: Option<String>,
    /// The chosen safe house's own settings for this Operation.
    #[schema(
        title = "Safe house settings",
        format = "settings-of:provider#operation"
    )]
    #[map(default)]
    settings: ChosenSettings,
}

impl Default for WorkspaceDefinition {
    fn default() -> Self {
        Self {
            provider: None,
            source: None,
            settings: ChosenSettings::new(),
        }
    }
}

impl WorkspaceDefinition {
    /// The workspace these settings describe, every unset key at its default. The settings a safe
    /// house shares with the Station's placement are read here by name and type.
    fn resolve(self, id: &str) -> Result<Workspace, RosterError> {
        let mut workspace = Workspace {
            provider: self.provider,
            source: self.source.map(|path| expand_path(&path)),
            ..Workspace::default()
        };
        let bad = |key: &str, wanted: &str| {
            error(format!(
                "Operation {id:?}: workspace.settings.{key} must be {wanted}"
            ))
        };
        for (key, value) in self.settings.iter() {
            match key {
                "base" => {
                    workspace.base = <&str>::try_from(value)
                        .map_err(|_| bad(key, "text"))?
                        .to_owned();
                }
                "branch" => {
                    workspace.branch = <&str>::try_from(value)
                        .map_err(|_| bad(key, "text"))?
                        .to_owned();
                }
                "isolate" => {
                    workspace.isolate =
                        bool::from_value(value).map_err(|_| bad(key, "true or false"))?;
                }
                "checkpoint_remote" => {
                    workspace.checkpoint_remote =
                        Option::<String>::from_value(value).map_err(|_| bad(key, "text"))?;
                }
                "checkpoint_secs" => {
                    workspace.checkpoint_secs = u64::from_value(value)
                        .map_err(|_| bad(key, "a whole number of seconds"))?;
                }
                // Another key is the safe house's own; its schema judges it where it is loaded.
                _ => {}
            }
        }
        Ok(workspace)
    }
}

impl OperationDefinition {
    #[cfg(test)]
    pub(crate) fn cover(&self) -> &str {
        &self.cover
    }

    fn resolve(self, id: String, source: &dyn fmt::Display) -> Result<Operation, RosterError> {
        let in_file = |reason: RosterError| error(format!("{source}: {reason}"));
        let operation = self.into_operation(id).map_err(in_file)?;
        operation.validate().map_err(in_file)?;
        Ok(operation)
    }

    /// The Operation these settings describe, with every unset key at its default.
    fn into_operation(self, id: String) -> Result<Operation, RosterError> {
        let path = self.path.map(|path| expand_path(&path));
        let config = self.config.map(|path| expand_path(&path));
        let budget = self
            .budget
            .resolve()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        let subtree = self
            .subtree
            .resolve()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        locks::validate(&self.locked)
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        let exposure = self
            .exposure
            .resolve()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        let quarantine = self
            .quarantine
            .resolve()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        self.harness
            .validate()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        if self.memory_write == Some(ClearanceLevel::Desk) {
            return Err(error(format!(
                "Operation {id:?}: memory_write is field or 00: a desk Agent only proposes"
            )));
        }
        let memory_write = self.memory_write.map(|level| level.as_str().to_owned());
        let green_ink = self
            .green_ink
            .resolve()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        self.issues
            .validate()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        let issues = self.issues.clone();
        let vetting = policy_of(self.vetting.as_ref())
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        let promotion = self
            .promotion
            .resolve()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        let stewardship = self
            .scorecard
            .rules()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        crate::directorates::q::check_overlay_list(&self.overlays, None)
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        let retention = self
            .retention
            .resolve()
            .map_err(|message| error(format!("Operation {id:?}: {message}")))?;
        let workspace = self.workspace.resolve(&id)?;
        Ok(Operation {
            id,
            parent: self.parent,
            inherit: self.inherit,
            name: self.name,
            description: self.description,
            path,
            theater: self.theater,
            trial_theater: self.trial_theater,
            config,
            private: self.private,
            roster: self.roster,
            clearance: self.clearance.as_str().to_owned(),
            max_concurrent: self.max_concurrent,
            workspace,
            station_labels: self.station_labels,
            stations: self.stations,
            cover: self.cover,
            cover_identity: self.cover_identity,
            on_blown: self.on_blown.as_str().to_owned(),
            on_limit: self.on_limit,
            limit_fallback_secs: self.limit_fallback_secs,
            on_lost: self.on_lost,
            placement: self.placement,
            lost_after_secs: self.lost_after_secs,
            budget,
            subtree,
            locked: self.locked,
            exposure,
            quarantine,
            green_ink,
            issues,
            memory_write,
            vetting,
            review: self.review,
            sources: self.sources,
            intake: self.intake,
            intake_role: self.intake_role,
            sleepers: self.sleepers,
            pools: self.pools,
            overlays: self.overlays,
            harness: self.harness,
            promotion,
            scorecard: self.scorecard.resolve(),
            stewardship,
            retention,
            origins: BTreeMap::new(),
            definition: Definition::default(),
        })
    }
}

impl Operation {
    /// An Operation with every setting at the default a configuration file gives it: no
    /// path, clearance `field`, the `covert` cover, strict exposure and green ink.
    ///
    /// Set its public fields, then check it with [`Operation::validate`] or build a
    /// [`Roster`] from it.
    pub fn new(id: impl Into<String>) -> Self {
        OperationDefinition::default()
            .into_operation(id.into())
            .expect("the default Operation settings resolve")
    }

    /// Checks the settings a configuration file is checked for: the parent's codename,
    /// Sleeper names and schedules, Station IDs, clearance, workspace, `on_blown`, the
    /// checkpoint, limit and `lost_after_secs` intervals and the cover identity. Whether the
    /// parent is registered is checked with the roster.
    ///
    /// # Errors
    ///
    /// Names the Operation and the first setting that is not acceptable.
    pub fn validate(&self) -> Result<(), RosterError> {
        let id = &self.id;
        if let Some(parent) = &self.parent
            && (parent.trim().is_empty() || parent.trim() != parent)
        {
            return Err(error(format!(
                "Operation {id:?}: parent must be an Operation's codename"
            )));
        }
        for (name, sleeper) in &self.sleepers {
            let valid_name = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
            if !valid_name {
                return Err(error(format!(
                    "Operation {id:?}: sleeper name {name:?} may use only letters, digits, '-' and '_'"
                )));
            }
            sleeper
                .validate()
                .map_err(|e| error(format!("Operation {id:?}: sleeper {name:?}: {e}")))?;
        }
        if let Some(station) = self
            .stations
            .iter()
            .find(|station| validate_station_id(station).is_err())
        {
            return Err(error(format!(
                "Operation {id:?}: stations entry {station:?} is not a valid Station ID"
            )));
        }
        validate_clearance(&self.clearance).map_err(|e| error(format!("Operation {id:?}: {e}")))?;
        if self
            .workspace
            .provider
            .as_deref()
            .is_some_and(|provider| provider.trim().is_empty())
        {
            return Err(error(format!(
                "Operation {id:?}: workspace.provider must not be empty"
            )));
        }
        if !matches!(self.on_blown.as_str(), "flag" | "fail") {
            return Err(error(format!(
                "Operation {id:?}: on_blown must be flag or fail"
            )));
        }
        if self.workspace.checkpoint_secs == 0
            || self
                .workspace
                .checkpoint_remote
                .as_deref()
                .is_some_and(|remote| remote.trim().is_empty())
        {
            return Err(error(format!(
                "Operation {id:?}: workspace.checkpoint_secs must be greater than zero and \
                 workspace.checkpoint_remote must not be empty"
            )));
        }
        if self.limit_fallback_secs == 0 {
            return Err(error(format!(
                "Operation {id:?}: limit_fallback_secs must be greater than zero"
            )));
        }
        if self.lost_after_secs == 0 {
            return Err(error(format!(
                "Operation {id:?}: lost_after_secs must be greater than zero"
            )));
        }
        if let Some(identity) = &self.cover_identity
            && (identity.name.trim().is_empty() || identity.email.trim().is_empty())
        {
            return Err(error(format!(
                "Operation {id:?}: cover_identity needs name and email"
            )));
        }
        Ok(())
    }
}

/// An Agent: a codename, the harness and model it runs on, and the work it is qualified for.
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
#[form(
    section(id = "about", label = "About"),
    section(
        id = "harness",
        label = "Harness and model",
        help = "What runs this Agent's Runs."
    ),
    section(id = "duties", label = "Duties"),
    section(id = "limits", label = "Limits and spending"),
    section(id = "cables", label = "Cables"),
    section(id = "retire", label = "Retirement")
)]
pub(crate) struct AgentDefinition {
    /// What this Agent is for.
    #[schema(title = "Description", section = "about")]
    #[map(default)]
    #[form(widget = "textarea")]
    description: String,
    /// Other names that find this Agent.
    #[schema(title = "Other names", section = "about", advanced)]
    #[map(default)]
    aliases: Vec<String>,
    /// Another Agent whose settings this one starts from; what is set here wins.
    #[schema(
        title = "Based on",
        section = "about",
        format = "record:agents",
        advanced
    )]
    extends: Option<String>,

    /// The harness that runs its Runs, from those the Stations report.
    #[schema(
        title = "Handler",
        section = "harness",
        format = "provider:ai6_agent_handler"
    )]
    handler: Option<String>,
    /// The model it asks for; the harness's default when empty.
    #[schema(title = "Model", section = "harness", format = "used:model")]
    model: Option<String>,
    /// Several models it may run on, by the one handler: each Run takes the model whose account
    /// has the most quota left (see `balance`). One model is the same as `model`. Give it or
    /// `route`, not both; it needs a `handler`.
    #[schema(title = "Models", section = "harness", format = "used:model", advanced)]
    #[map(default)]
    models: Vec<String>,
    /// How hard the model thinks, in the harness's own words, such as high.
    #[schema(
        title = "Reasoning effort",
        section = "harness",
        format = "used:effort"
    )]
    effort: Option<String>,
    /// Settings for the handler, as its documentation describes them. Most handlers take none.
    #[schema(
        title = "Handler settings",
        section = "harness",
        format = "settings-of:handler#agent",
        advanced
    )]
    #[map(default)]
    handler_settings: ChosenSettings,
    /// Several ways to reach the model, each a handler, what that source calls the model and an
    /// account source, in place of the handler above. What a route leaves out it takes from
    /// here. Routes of one Agent are meant to be one model; AI6 does not check it.
    #[schema(title = "Routes", section = "harness", advanced)]
    #[map(default)]
    #[form(form = AgentRoute)]
    route: Vec<AgentRoute>,
    /// How it chooses among its routes.
    #[schema(
        title = "Balance between routes",
        section = "harness",
        advanced,
        default = Some(RouteBalance::default())
    )]
    balance: Option<RouteBalance>,

    /// The Mission roles it can take.
    #[schema(title = "Roles", section = "duties", format = "record:roles")]
    #[map(default)]
    roles: Vec<String>,
    /// The most it may do on its own.
    #[schema(
        title = "Clearance",
        section = "duties",
        default = Some(ClearanceLevel::default())
    )]
    clearance: Option<ClearanceLevel>,
    /// Among Agents that suit a Mission, the highest goes first.
    #[schema(title = "Priority", section = "duties", default = Some(Agent::new("").priority))]
    priority: Option<i64>,
    /// Labels a Mission can ask for.
    #[schema(title = "Tags", section = "duties", advanced)]
    #[map(default)]
    tags: Vec<String>,
    /// What it is told before every Mission's prompt.
    #[schema(title = "Standing instructions", section = "duties", advanced)]
    #[form(widget = "textarea")]
    context: Option<String>,
    /// Environment variables its Runs get. Keep secrets out of here: a loadout hands them
    /// out.
    #[schema(title = "Environment", section = "duties", advanced)]
    #[map(default)]
    env: BTreeMap<String, String>,

    /// How many Runs it may run at once. Leave it empty for no limit of its own.
    #[schema(title = "Runs at once", section = "limits", advanced)]
    max_concurrent: Option<usize>,
    /// The one account pool its Runs draw from, when it is tied to one.
    #[schema(title = "Account pool", section = "limits", advanced)]
    pool: Option<String>,
    /// When its Runs count as stuck.
    #[schema(title = "Watchdog", section = "limits", advanced)]
    #[map(default)]
    #[form(form)]
    limits: WatchdogOverrides,
    /// What its Runs may spend, on top of its Operation's budget.
    #[schema(title = "Budget", section = "limits", advanced)]
    #[map(default)]
    #[form(form)]
    budget: BudgetDefinition,

    /// Whether a Cable to a Run of it that is between turns starts a turn with the Cable as
    /// its input. When not, the Cable waits for the Agent's own read.
    #[schema(
        title = "Wake on a Cable",
        section = "cables",
        advanced,
        default = Some(true)
    )]
    wake_on_cable: Option<bool>,
    /// How many Cables may wake its Runs in an hour; 0 wakes none.
    #[schema(
        title = "Wakes per hour",
        section = "cables",
        advanced,
        default = Some(DEFAULT_WAKES_PER_HOUR)
    )]
    wakes_per_hour: Option<u32>,

    /// The day its model reaches end of life, as YYYY-MM-DD (UTC).
    #[schema(title = "Retire on", section = "retire", format = "date", advanced)]
    retire_on: Option<String>,
    /// What happens to it on that day.
    #[schema(
        title = "On that day",
        section = "retire",
        advanced,
        default = Some(OnRetire::default())
    )]
    on_retire: Option<OnRetire>,
    /// How many days before then the Station warns; 0 does not warn.
    #[schema(
        title = "Warn this many days before",
        section = "retire",
        advanced,
        default = Some(DEFAULT_RETIRE_WARNING_DAYS)
    )]
    retire_warning_days: Option<u32>,
}

/// An Agent role: a job an Agent can be qualified for.
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
pub(crate) struct AgentRoleDefinition {
    /// The work this role suits, in a sentence.
    #[schema(title = "Purpose")]
    #[map(default)]
    #[form(widget = "textarea")]
    purpose: String,
    /// Instructions for doing this job. They do not grant permissions.
    #[schema(title = "Instructions")]
    #[map(default)]
    #[form(widget = "textarea")]
    policy: String,
    /// Which review policy checks the plan and the output of this role's Missions, before what
    /// the Operation says.
    #[schema(title = "Review", advanced)]
    #[map(default)]
    #[form(form)]
    review: ReviewChoice,
    /// Whether a Run of this role that ends done with no green ink request decided in that
    /// run is held for a person's verdict instead of being done.
    #[schema(title = "Require a decision before done", advanced)]
    #[map(default)]
    require_approval_before_done: bool,
    /// What every Mission of this role is to deliver, each a kind or `kind:target`: `branch`,
    /// `commit_on:BRANCH`, `comment:TEXT`, `artifact:URL`, `approval` or `file:PATH`. A Run
    /// that ends done leaves its Mission to be verified against them.
    #[schema(title = "Deliverables", advanced)]
    #[map(default)]
    deliverables: Vec<String>,
}

/// Text several roles' policies share: a `[fragment.<name>]` table. A policy takes it in where
/// it writes `{{fragment.<name>}}`.
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
pub(crate) struct FragmentDefinition {
    /// What every policy that names this fragment holds at that place. It may not name another
    /// fragment.
    #[schema(title = "Text")]
    #[map(default)]
    #[form(widget = "textarea")]
    text: String,
}

/// What a role's policy writes to take a fragment in: `{{fragment.NAME}}`.
const FRAGMENT_OPEN: &str = "{{fragment.";

impl FragmentDefinition {
    fn check(&self) -> Result<(), String> {
        if self.text.contains(FRAGMENT_OPEN) {
            return Err("a fragment cannot name another fragment".to_owned());
        }
        if self
            .text
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
        {
            return Err("a fragment holds a control character".to_owned());
        }
        Ok(())
    }
}

/// `policy` with each `{{fragment.NAME}}` replaced by that fragment's text, trimmed. A name no
/// fragment has, or a reference never closed, is refused. What is inserted is not read again,
/// so expansion ends.
fn expand_fragments(policy: &str, fragments: &BTreeMap<String, String>) -> Result<String, String> {
    let mut expanded = String::with_capacity(policy.len());
    let mut rest = policy;
    while let Some(start) = rest.find(FRAGMENT_OPEN) {
        expanded.push_str(&rest[..start]);
        let after = &rest[start + FRAGMENT_OPEN.len()..];
        let Some(end) = after.find("}}") else {
            return Err("the policy opens a fragment reference it never closes".to_owned());
        };
        let name = after[..end].trim();
        let text = fragments
            .get(name)
            .ok_or_else(|| format!("the policy names fragment {name:?}, which does not exist"))?;
        expanded.push_str(text.trim());
        rest = &after[end + 2..];
    }
    expanded.push_str(rest);
    Ok(expanded)
}

/// The text of each fragment among `definitions` that can be read, by name.
pub(crate) fn fragment_texts(definitions: &[(String, StoredRecord)]) -> BTreeMap<String, String> {
    definitions
        .iter()
        .filter_map(|(name, definition)| {
            let read = definition.read::<FragmentDefinition>().ok()?;
            read.check().ok()?;
            Some((name.clone(), read.text))
        })
        .collect()
}

/// The fragment records that cannot be read, each with why.
pub(crate) fn unreadable_fragments(
    definitions: &[(String, StoredRecord)],
) -> Vec<(String, String)> {
    definitions
        .iter()
        .filter_map(|(name, definition)| {
            let read = definition
                .read::<FragmentDefinition>()
                .and_then(|read| read.check());
            read.err().map(|reason| (name.clone(), reason))
        })
        .collect()
}

impl AgentRoleDefinition {
    fn resolve(
        self,
        id: String,
        fragments: &BTreeMap<String, String>,
        source: &dyn fmt::Display,
    ) -> Result<AgentRole, RosterError> {
        let policy = expand_fragments(&self.policy, fragments)
            .map_err(|reason| error(format!("{source}: Agent role {id}: {reason}")))?;
        let role = AgentRole {
            id,
            purpose: self.purpose,
            policy,
            review: self.review,
            require_approval_before_done: self.require_approval_before_done,
            deliverables: self.deliverables,
        };
        role.validate()
            .map_err(|validation| error(format!("{source}: {validation}")))?;
        Ok(role)
    }
}

/// The definitions of one roster kept somewhere other than configuration files, each record's
/// as the keys of its table in the `operations` or `agents` file, keyed by its ID.
pub(crate) struct RosterDefinitions {
    /// `[operation.<id>]` tables.
    pub(crate) operations: Vec<(String, StoredRecord)>,
    /// `[agent.<codename>]` tables.
    pub(crate) agents: Vec<(String, StoredRecord)>,
    /// `[role.<id>]` tables.
    pub(crate) roles: Vec<(String, StoredRecord)>,
    /// `[fragment.<name>]` tables.
    pub(crate) fragments: Vec<(String, StoredRecord)>,
    /// `[review.<name>]` tables.
    pub(crate) reviews: Vec<(String, StoredRecord)>,
    /// `[charge.<scope>]` tables.
    pub(crate) charges: Vec<(String, StoredRecord)>,
    /// The `[assistant]` table; `None` is the default settings.
    pub(crate) assistant: Option<StoredRecord>,
    /// The `[roster]` table; `None` is the default settings.
    pub(crate) settings: Option<StoredRecord>,
}

/// The roster of `definitions`, built into typed records and checked by
/// [`Roster::from_parts`]; the assistant settings are checked by
/// [`AssistantSettings::validate`] and the roster settings by [`RosterSettings::validate`].
/// `source` names where they came from in error messages.
///
/// Agents are resolved here, `extends` included, so the roster holds them complete.
pub(crate) fn roster_from_definitions(
    definitions: RosterDefinitions,
    covers: Covers,
    source: &dyn fmt::Display,
) -> Result<Roster, RosterError> {
    let RosterDefinitions {
        operations,
        agents,
        roles,
        fragments,
        reviews,
        charges,
        assistant,
        settings,
    } = definitions;
    let invalid = |what: &str, id: &str, reason: &dyn fmt::Display| {
        error(format!("{source}: {what} {id:?}: {reason}"))
    };
    let settings = match settings {
        Some(definition) => {
            let settings: RosterSettings = definition
                .read()
                .map_err(|reason| error(format!("{source}: roster: {reason}")))?;
            settings
                .validate()
                .map_err(|reason| error(format!("{source}: {reason}")))?;
            settings
        }
        None => RosterSettings::default(),
    };
    let parsed = resolve_operations(operations, &settings, source)?;
    let mut definitions = BTreeMap::new();
    for (id, definition) in agents {
        let definition: AgentDefinition = definition
            .read()
            .map_err(|reason| invalid("Agent", &id, &reason))?;
        definition
            .budget
            .resolve()
            .map_err(|message| invalid("Agent", &id, &message))?;
        definitions.insert(id, AgentEntry::Defined(definition));
    }
    let resolved = definitions
        .keys()
        .map(|id| {
            resolve_agent(id, &definitions, &mut BTreeSet::new())
                .map_err(|reason| error(format!("{source}: {reason}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut fragment_texts = BTreeMap::new();
    for (name, definition) in fragments {
        let definition: FragmentDefinition = definition
            .read()
            .map_err(|reason| invalid("fragment", &name, &reason))?;
        definition
            .check()
            .map_err(|reason| invalid("fragment", &name, &reason))?;
        fragment_texts.insert(name, definition.text);
    }
    let mut typed_roles = Vec::new();
    for (id, definition) in roles {
        let definition: AgentRoleDefinition = definition
            .read()
            .map_err(|reason| invalid("Agent role", &id, &reason))?;
        typed_roles.push(definition.resolve(id, &fragment_texts, source)?);
    }
    let assistant = match assistant {
        Some(definition) => {
            let settings: AssistantSettings = definition
                .read()
                .map_err(|reason| error(format!("{source}: assistant: {reason}")))?;
            settings
                .validate()
                .map_err(|reason| error(format!("{source}: {reason}")))?;
            settings
        }
        None => AssistantSettings::default(),
    };
    let mut roster = Roster::from_parts_with(settings, parsed, resolved, typed_roles, covers)
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    roster.assistant = assistant;
    roster.reviews =
        policies_from_records(reviews).map_err(|reason| error(format!("{source}: {reason}")))?;
    roster
        .check_reviews()
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    roster.charges =
        charges_from_records(charges).map_err(|reason| error(format!("{source}: {reason}")))?;
    roster
        .check_charges()
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    Ok(roster)
}

fn valid_role_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn valid_role_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && value.trim() == value
        && value
            .chars()
            .all(|character| !character.is_control() || matches!(character, '\n' | '\t'))
}

fn resolve_agent(
    key: &str,
    definitions: &BTreeMap<String, AgentEntry>,
    seen: &mut BTreeSet<String>,
) -> Result<Agent, RosterError> {
    let id = if definitions.contains_key(key) {
        key.to_owned()
    } else {
        let mut matches = definitions
            .iter()
            .filter(|(_, value)| value.aliases().iter().any(|alias| alias == key))
            .map(|(id, _)| id.clone());
        let id = matches
            .next()
            .ok_or_else(|| error(format!("no configured Agent or alias {key:?}")))?;
        if matches.next().is_some() {
            return Err(error(format!("Agent alias {key:?} is ambiguous")));
        }
        id
    };
    validate_codename(&id)?;
    if !seen.insert(id.clone()) {
        return Err(error(format!("Agent inheritance cycle at {id:?}")));
    }
    let definition = match &definitions[&id] {
        AgentEntry::Built(agent) => {
            seen.remove(&id);
            return Ok(agent.clone());
        }
        AgentEntry::Defined(definition) => definition,
    };
    let base = definition
        .extends
        .as_deref()
        .map(|parent| resolve_agent(parent, definitions, seen))
        .transpose()?;
    let mut env = base
        .as_ref()
        .map(|agent| agent.env.clone())
        .unwrap_or_default();
    env.extend(definition.env.clone());
    let own_budget = definition
        .budget
        .resolve()
        .map_err(|message| error(format!("Agent {id:?}: {message}")))?;
    if definition.handler.is_some() && !definition.route.is_empty() {
        return Err(error(format!(
            "Agent {id:?} gives both `handler` and routes: give one or the other"
        )));
    }
    let mut agent = Agent {
        id,
        description: if definition.description.is_empty() {
            base.as_ref()
                .map(|agent| agent.description.clone())
                .unwrap_or_default()
        } else {
            definition.description.clone()
        },
        aliases: definition.aliases.clone(),
        // What this record sets replaces the other form of what it extends.
        handler: definition.handler.clone().or_else(|| {
            base.as_ref()
                .filter(|_| definition.route.is_empty())
                .and_then(|agent| agent.handler.clone())
        }),
        routes: if definition.handler.is_some() {
            Vec::new()
        } else if definition.route.is_empty() {
            base.as_ref()
                .map(|agent| agent.routes.clone())
                .unwrap_or_default()
        } else {
            definition.route.clone()
        },
        balance: definition
            .balance
            .or_else(|| base.as_ref().map(|agent| agent.balance))
            .unwrap_or_default(),
        handler_settings: if definition.handler_settings.is_empty() {
            base.as_ref()
                .map(|agent| agent.handler_settings.clone())
                .unwrap_or_default()
        } else {
            definition.handler_settings.clone()
        },
        model: definition
            .model
            .clone()
            .or_else(|| base.as_ref().and_then(|agent| agent.model.clone())),
        effort: definition
            .effort
            .clone()
            .or_else(|| base.as_ref().and_then(|agent| agent.effort.clone())),
        roles: if definition.roles.is_empty() {
            base.as_ref()
                .map(|agent| agent.roles.clone())
                .unwrap_or_default()
        } else {
            definition.roles.clone()
        },
        tags: if definition.tags.is_empty() {
            base.as_ref()
                .map(|agent| agent.tags.clone())
                .unwrap_or_default()
        } else {
            definition.tags.clone()
        },
        clearance: definition
            .clearance
            .map(|clearance| clearance.as_str().to_owned())
            .or_else(|| base.as_ref().map(|agent| agent.clearance.clone()))
            .unwrap_or_else(|| ClearanceLevel::default().as_str().to_owned()),
        priority: definition
            .priority
            .or_else(|| base.as_ref().map(|agent| agent.priority))
            .unwrap_or_default(),
        context: definition
            .context
            .clone()
            .or_else(|| base.as_ref().map(|agent| agent.context.clone()))
            .unwrap_or_default(),
        env,
        limits: base
            .as_ref()
            .map(|agent| agent.limits.merge(&definition.limits))
            .unwrap_or_else(|| definition.limits.clone()),
        budget: base
            .as_ref()
            .map_or(own_budget, |agent| agent.budget.merge(&own_budget)),
        max_concurrent: definition
            .max_concurrent
            .or_else(|| base.as_ref().and_then(|agent| agent.max_concurrent)),
        pool: definition
            .pool
            .clone()
            .or_else(|| base.as_ref().and_then(|agent| agent.pool.clone())),
        retire_on: definition
            .retire_on
            .clone()
            .or_else(|| base.as_ref().and_then(|agent| agent.retire_on.clone())),
        on_retire: definition
            .on_retire
            .or_else(|| base.as_ref().map(|agent| agent.on_retire))
            .unwrap_or_default(),
        retire_warning_days: definition
            .retire_warning_days
            .or_else(|| base.as_ref().map(|agent| agent.retire_warning_days))
            .unwrap_or(DEFAULT_RETIRE_WARNING_DAYS),
        wake_on_cable: definition
            .wake_on_cable
            .or_else(|| base.as_ref().map(|agent| agent.wake_on_cable))
            .unwrap_or(true),
        wakes_per_hour: definition
            .wakes_per_hour
            .or_else(|| base.as_ref().map(|agent| agent.wakes_per_hour))
            .unwrap_or(DEFAULT_WAKES_PER_HOUR),
    };
    expand_models(&mut agent, &definition.models, !definition.route.is_empty())?;
    validate_clearance(&agent.clearance)?;
    validate_retire_on(&agent)?;
    validate_routes(&agent)?;
    seen.remove(&agent.id);
    Ok(agent)
}

/// Turns an Agent's `models` into what the Station already balances: one model is its `model`;
/// several are one route each through its handler, so a Run takes the model whose account has the
/// most quota left, as `balance` says. What a route leaves out comes from the Agent.
fn expand_models(
    agent: &mut Agent,
    models: &[String],
    has_routes: bool,
) -> Result<(), RosterError> {
    if models.is_empty() {
        return Ok(());
    }
    if has_routes {
        return Err(error(format!(
            "Agent {:?} gives both `models` and routes: give one or the other",
            agent.id
        )));
    }
    if models.iter().any(|model| model.trim().is_empty()) {
        return Err(error(format!(
            "Agent {:?}: `models` has an empty name",
            agent.id
        )));
    }
    let Some(handler) = agent.handler.take() else {
        return Err(error(format!(
            "Agent {:?} gives `models` with no `handler` to run them",
            agent.id
        )));
    };
    if let [only] = models {
        agent.handler = Some(handler);
        agent.model = Some(only.clone());
        return Ok(());
    }
    agent.routes = models
        .iter()
        .map(|model| AgentRoute {
            model: Some(model.clone()),
            ..AgentRoute::new(handler.clone())
        })
        .collect();
    Ok(())
}

/// Refuses an Agent with both a `handler` and routes, a route with no handler, or a route's `env`
/// naming a credential's variable or one of AI6's own.
fn validate_routes(agent: &Agent) -> Result<(), RosterError> {
    if agent.handler.is_some() && !agent.routes.is_empty() {
        return Err(error(format!(
            "Agent {:?} gives both `handler` and routes: give one or the other",
            agent.id
        )));
    }
    for route in &agent.routes {
        if route.handler.trim().is_empty() {
            return Err(error(format!(
                "Agent {:?}: a route has no handler",
                agent.id
            )));
        }
        route.env.check_on_roster().map_err(|reason| {
            error(format!(
                "Agent {:?}: route {}: {reason}",
                agent.id,
                route.reference()
            ))
        })?;
    }
    // A Run record, a conversation and a route's own account know a route by these names.
    let mut named = BTreeSet::new();
    for route in agent.route_list() {
        let reference = route.reference();
        if !named.insert(reference.to_string()) {
            return Err(error(format!(
                "Agent {:?} gives route {reference} twice: handler, model and pool tell routes apart",
                agent.id
            )));
        }
    }
    Ok(())
}

fn parse_file<T: FromValue>(path: &Path) -> Result<T, RosterError> {
    let text = fs::read_to_string(path).map_err(|e| {
        let kind = if e.kind() == std::io::ErrorKind::InvalidData {
            RosterErrorKind::Invalid
        } else {
            RosterErrorKind::Unavailable
        };
        error_of(kind, format!("{}: {e}", path.display()))
    })?;
    crate::bootstrap::format::read(path, &text)
        .map_err(|e| error(format!("{}: {e}", path.display())))
}

fn parse_operation_agents(path: &Path) -> Result<AgentsDocument, RosterError> {
    let document: AgentsDocument = parse_file(path)?;
    if !document.role.is_empty() || !document.fragment.is_empty() {
        return Err(error(format!(
            "{}: Agent roles and fragments must be configured in the global agents file",
            path.display()
        )));
    }
    if document.assistant.is_some() {
        return Err(error(format!(
            "{}: [assistant] must be configured in the global agents file",
            path.display()
        )));
    }
    Ok(document)
}

fn expand_path(path: &str) -> PathBuf {
    if path == "~" {
        return std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(path));
    }
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

fn validate_codename(id: &str) -> Result<(), RosterError> {
    if id.trim().is_empty() || id.trim() != id || id.chars().any(char::is_control) {
        return Err(error(
            "Agent codename must be non-empty and contain no control characters",
        ));
    }
    Ok(())
}

pub(crate) fn clearance_rank(clearance: &str) -> Result<usize, RosterError> {
    CLEARANCES
        .iter()
        .position(|known| *known == clearance)
        .ok_or_else(|| error(format!("unknown clearance {clearance:?}")))
}

fn validate_clearance(clearance: &str) -> Result<(), RosterError> {
    clearance_rank(clearance).map(|_| ())
}

/// Checks that `retire_on`, when set, is a calendar date written `YYYY-MM-DD`.
fn validate_retire_on(agent: &Agent) -> Result<(), RosterError> {
    let Some(date) = &agent.retire_on else {
        return Ok(());
    };
    let parts: Vec<&str> = date.split('-').collect();
    let number = |text: &str, digits: usize| {
        (text.len() == digits && text.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| text.parse::<u32>().ok())
            .flatten()
    };
    let valid = match parts.as_slice() {
        [year, month, day] => match (number(year, 4), number(month, 2), number(day, 2)) {
            (Some(year), Some(month @ 1..=12), Some(day)) => {
                let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
                let days = match month {
                    2 if leap => 29,
                    2 => 28,
                    4 | 6 | 9 | 11 => 30,
                    _ => 31,
                };
                (1..=days).contains(&day)
            }
            _ => false,
        },
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(error(format!(
            "Agent {:?}: retire_on {date:?} is not a date written YYYY-MM-DD",
            agent.id
        )))
    }
}

pub(crate) fn error(message: impl Into<String>) -> RosterError {
    RosterError {
        message: message.into(),
        kind: RosterErrorKind::Invalid,
    }
}

/// A [`RosterError`] of another kind than [`RosterErrorKind::Invalid`].
pub(crate) fn error_of(kind: RosterErrorKind, message: impl Into<String>) -> RosterError {
    RosterError {
        message: message.into(),
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "ai6-roster-{}-{}",
                std::process::id(),
                TEST_DIRECTORY_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, path: impl AsRef<Path>, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    static TEST_DIRECTORY_ID: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn an_operation_may_list_the_stations_allowed_to_run_it() {
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.G]\nstations = [\"hq-1\", \"lab-gpu\"]\n[operation.H]\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        assert_eq!(roster.operation("G").unwrap().stations, ["hq-1", "lab-gpu"]);
        assert!(roster.operation("H").unwrap().stations.is_empty());

        directory.write("operations.toml", "[operation.G]\nstations = [\"\"]\n");
        assert!(Roster::read_dir(&directory.0).is_err());
    }

    const ROUTED: &str = r#"
[agent.007]
roles = ["case-officer"]
effort = "high"
balance = "priority"

[[agent.007.route]]
handler = "claude"
model = "claude-opus-5-5"
pool = "claude-team"

[[agent.007.route]]
handler = "claude"
model = "anthropic/claude-opus-5-5"
pool = "litellm-team"
secrets = ["litellm"]
priority = 1
env = { ANTHROPIC_BASE_URL = "https://llm.example" }

[[agent.007.route]]
handler = "codex"
effort = "low"
"#;

    fn routed_roster(agents: &str) -> Result<Roster, RosterError> {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("agents.toml"), agents).unwrap();
        let roster = Roster::read_dir(root.path())?;
        roster.check_agents()?;
        Ok(roster)
    }

    #[test]
    fn routes_take_what_they_leave_out_from_the_agent_and_keep_its_identity() {
        let agent = routed_roster(ROUTED).unwrap().agent(None, "007").unwrap();
        assert!(agent.is_routed());
        assert_eq!(agent.handler, None);
        assert_eq!(agent.balance, RouteBalance::Priority);
        let routes = agent.route_list();
        assert_eq!(routes.len(), 3);
        assert_eq!(routes[0].effort.as_deref(), Some("high"));
        assert_eq!(
            routes[1].model.as_deref(),
            Some("anthropic/claude-opus-5-5")
        );
        assert_eq!(routes[1].priority, 1);
        assert_eq!(routes[2].effort.as_deref(), Some("low"));
        assert_eq!(routes[2].model, None);

        let on_gateway = agent.on_route(&routes[1]);
        assert_eq!(on_gateway.id, "007");
        assert_eq!(on_gateway.roles, ["case-officer"]);
        assert_eq!(on_gateway.handler.as_deref(), Some("claude"));
        assert_eq!(on_gateway.pool.as_deref(), Some("litellm-team"));
        assert_eq!(
            on_gateway.env["ANTHROPIC_BASE_URL"], "https://llm.example",
            "the route's env reaches the Run"
        );
        assert!(!on_gateway.is_routed());
        assert_eq!(
            agent.route_named(&routes[1].reference()),
            Some(routes[1].clone())
        );
        assert!(agent.runs_on(&["codex".to_owned()]));
        assert!(!agent.runs_on(&["acp".to_owned()]));
    }

    #[test]
    fn the_plain_form_is_one_route() {
        let roster = routed_roster(
            "[agent.009]\nhandler = \"claude\"\nmodel = \"haiku\"\npool = \"team\"\n\
             [agent.none]\nroles = []\n",
        )
        .unwrap();
        let agent = roster.agent(None, "009").unwrap();
        assert!(!agent.is_routed());
        let routes = agent.route_list();
        assert_eq!(routes.len(), 1);
        assert_eq!(
            routes[0].reference(),
            RouteRef::new("claude", Some("haiku".to_owned()), Some("team".to_owned()))
        );
        assert_eq!(agent.on_route(&routes[0]), agent, "nothing changes");
        assert!(roster.agent(None, "none").unwrap().route_list().is_empty());
    }

    #[test]
    fn both_forms_together_are_refused_and_extends_takes_one_or_the_other() {
        let both = routed_roster(
            "[agent.x]\nhandler = \"claude\"\n[[agent.x.route]]\nhandler = \"codex\"\n",
        )
        .unwrap_err()
        .to_string();
        assert!(both.contains("both `handler` and routes"), "{both}");
        assert!(
            Agent::new("x").routes.is_empty(),
            "an Agent built in code starts plain"
        );
        let mut built = Agent::new("x");
        built.handler = Some("claude".to_owned());
        built.routes = vec![AgentRoute::new("codex")];
        let refused = Roster::from_parts([], [built], [], Covers::default()).unwrap_err();
        assert!(refused.to_string().contains("both `handler` and routes"));

        let roster = routed_roster(&format!(
            "{ROUTED}[agent.child]\nextends = \"007\"\n\
             [agent.plain]\nextends = \"007\"\nhandler = \"acp\"\n\
             [agent.base]\nhandler = \"claude\"\n\
             [agent.moved]\nextends = \"base\"\n[[agent.moved.route]]\nhandler = \"codex\"\n"
        ))
        .unwrap();
        assert_eq!(roster.agent(None, "child").unwrap().route_list().len(), 3);
        let plain = roster.agent(None, "plain").unwrap();
        assert!(!plain.is_routed(), "its own handler replaces the routes");
        assert_eq!(plain.handler.as_deref(), Some("acp"));
        let moved = roster.agent(None, "moved").unwrap();
        assert_eq!(moved.handler, None, "its routes replace the handler");
        assert_eq!(moved.route_list()[0].handler, "codex");
    }

    #[test]
    fn an_agents_models_are_one_route_each_through_its_handler() {
        let agent = routed_roster(
            "[agent.x]
handler = \"claude\"
effort = \"high\"
pool = \"team\"
             models = [\"opus\", \"sonnet\"]
",
        )
        .unwrap()
        .agent(None, "x")
        .unwrap();
        assert!(agent.is_routed());
        assert_eq!(agent.handler, None, "the routes carry the handler");
        let routes = agent.route_list();
        let models: Vec<_> = routes.iter().map(|route| route.model.as_deref()).collect();
        assert_eq!(models, [Some("opus"), Some("sonnet")]);
        for route in &routes {
            assert_eq!(route.handler, "claude");
            assert_eq!(route.effort.as_deref(), Some("high"));
            assert_eq!(route.pool.as_deref(), Some("team"));
        }

        let one = routed_roster(
            "[agent.x]
handler = \"claude\"
models = [\"opus\"]
",
        )
        .unwrap()
        .agent(None, "x")
        .unwrap();
        assert!(!one.is_routed(), "one model is the plain `model`");
        assert_eq!(one.handler.as_deref(), Some("claude"));
        assert_eq!(one.model.as_deref(), Some("opus"));
    }

    #[test]
    fn models_need_a_handler_and_do_not_mix_with_routes_or_repeat() {
        for (text, wanted) in [
            (
                "[agent.x]
models = [\"a\", \"b\"]
",
                "no `handler`",
            ),
            (
                "[agent.x]
handler = \"h\"
models = [\"a\", \"\"]
",
                "empty name",
            ),
            (
                "[agent.x]
handler = \"h\"
models = [\"a\", \"a\"]
",
                "twice",
            ),
            (
                "[agent.x]
models = [\"a\"]
[[agent.x.route]]
handler = \"h\"
",
                "both `models` and routes",
            ),
        ] {
            let reason = routed_roster(text).unwrap_err().to_string();
            assert!(reason.contains(wanted), "{text}: {reason}");
        }
    }

    #[test]
    fn two_routes_with_the_same_handler_model_and_pool_are_refused() {
        let reason = routed_roster(
            "[agent.x]\nmodel = \"m\"\n[[agent.x.route]]\nhandler = \"h\"\n\
             [[agent.x.route]]\nhandler = \"h\"\nmodel = \"m\"\nsecrets = [\"s\"]\n",
        )
        .unwrap_err()
        .to_string();
        assert!(reason.contains("route h m twice"), "{reason}");
        assert!(
            routed_roster(
                "[agent.x]\n[[agent.x.route]]\nhandler = \"h\"\nmodel = \"m\"\n\
                 [[agent.x.route]]\nhandler = \"h\"\nmodel = \"m\"\npool = \"p\"\n",
            )
            .is_ok(),
            "a pool tells them apart"
        );
    }

    #[test]
    fn a_routes_env_may_not_name_a_credential_or_ai6s_own_variable() {
        for (name, expected) in [
            ("ANTHROPIC_AUTH_TOKEN", "a credential's variable"),
            ("anthropic_api_key", "a credential's variable"),
            ("CODEX_API_KEY", "a credential's variable"),
            ("AWS_SECRET_ACCESS_KEY", "a credential's variable"),
            ("CODEX_HOME", "a credential's variable"),
            ("AI6_ANYTHING", "AI6's own"),
            ("not a name", "not a variable name"),
        ] {
            let reason = routed_roster(&format!(
                "[agent.x]\n[[agent.x.route]]\nhandler = \"claude\"\n\
                 env = {{ \"{name}\" = \"value-not-shown\" }}\n"
            ))
            .unwrap_err()
            .to_string();
            assert!(reason.contains(expected), "{reason}");
            assert!(!reason.contains("value-not-shown"), "{reason}");
        }
    }

    #[test]
    fn a_routes_env_may_name_an_endpoint_a_cloud_switch_or_a_region() {
        for name in [
            "ANTHROPIC_BASE_URL",
            "OPENAI_BASE_URL",
            "CLAUDE_CODE_USE_BEDROCK",
            "ANTHROPIC_VERTEX_PROJECT_ID",
            "AWS_PROFILE",
            "CLOUD_ML_REGION",
        ] {
            assert!(
                routed_roster(&format!(
                    "[agent.x]\n[[agent.x.route]]\nhandler = \"claude\"\n\
                     env = {{ \"{name}\" = \"a-value\" }}\n"
                ))
                .is_ok(),
                "{name} is not a credential"
            );
        }
    }

    #[test]
    fn a_grant_to_an_occupant_ends_when_its_routes_change_models() {
        let agent = routed_roster(ROUTED).unwrap().agent(None, "007").unwrap();
        assert_eq!(
            agent.occupant_model().as_deref(),
            Some("anthropic/claude-opus-5-5 | claude-opus-5-5")
        );
        let plain = routed_roster("[agent.p]\nhandler = \"h\"\nmodel = \"m\"\n")
            .unwrap()
            .agent(None, "p")
            .unwrap();
        assert_eq!(plain.occupant_model().as_deref(), Some("m"));
    }

    #[test]
    fn select_agent_counts_a_routed_agent_when_any_route_can_run() {
        let roster = routed_roster(ROUTED).unwrap();
        let query = |handlers: &'static [&'static str]| {
            let handlers: Vec<String> = handlers.iter().map(|h| (*h).to_owned()).collect();
            roster
                .select_agent(&AgentQuery::new().handlers(Some(&handlers)))
                .map(|agent| agent.id)
        };
        assert_eq!(query(&["codex"]).unwrap(), "007");
        assert!(query(&["acp"]).is_err());
    }

    #[test]
    fn an_operation_may_list_its_pools_and_an_agent_may_pin_one_it_passes_on() {
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.G]\npools = [\"claude-team\"]\n[operation.H]\n",
        );
        directory.write(
            "agents.toml",
            "[agent.007]\npool = \"claude-team\"\n[agent.008]\nextends = \"007\"\n[agent.009]\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        assert_eq!(
            roster.operation("G").unwrap().pools.as_deref(),
            Some(&["claude-team".to_owned()][..])
        );
        assert_eq!(roster.operation("H").unwrap().pools, None, "every pool");
        assert_eq!(
            roster.agent(None, "008").unwrap().pool.as_deref(),
            Some("claude-team")
        );
        assert_eq!(roster.agent(None, "009").unwrap().pool, None);
    }

    #[test]
    fn records_built_in_code_default_as_configuration_files_do() {
        let directory = TestDirectory::new();
        directory.write("operations.toml", "[operation.G]\n");
        directory.write("agents.toml", "[agent.007]\n");
        let from_files = Roster::read_dir(&directory.0).unwrap();
        let built = Roster::builder()
            .operation(Operation::new("G"))
            .agent(Agent::new("007"))
            .build()
            .unwrap();
        assert_eq!(built.operation("G"), from_files.operation("G"));
        assert_eq!(built.agent(None, "007"), from_files.agent(None, "007"));
        assert_eq!(built.cover("covert").unwrap().name(), "covert");
    }

    #[test]
    fn records_built_in_code_are_checked_like_configuration_files() {
        let mut blown = Operation::new("G");
        blown.on_blown = "shrug".to_owned();
        let refused = Roster::builder().operation(blown).build().unwrap_err();
        assert_eq!(
            refused.to_string(),
            "Operation \"G\": on_blown must be flag or fail"
        );

        let mut named = Operation::new("G");
        named.name = Some("H".to_owned());
        assert!(
            Roster::builder()
                .operation(named)
                .operation(Operation::new("H"))
                .build()
                .is_err(),
            "a project name may not reuse another Operation's codename"
        );

        let mut cleared = Agent::new("007");
        cleared.clearance = "cosmic".to_owned();
        assert!(Roster::builder().agent(cleared).build().is_err());
        assert!(
            Roster::builder()
                .agent(Agent::new("007"))
                .agent(Agent::new("007"))
                .build()
                .is_err()
        );
        assert!(
            Roster::builder()
                .role(AgentRole::new("case officer", "Runs Missions.", "Report."))
                .build()
                .is_err()
        );
    }

    #[test]
    fn an_operation_checkout_may_extend_an_agent_built_in_code() {
        let directory = TestDirectory::new();
        directory.write(
            "project/.ai6/agents.toml",
            "[agent.008]\nextends = \"007\"\nmodel = \"local-model\"\n",
        );
        let mut operation = Operation::new("G");
        operation.path = Some(directory.0.join("project"));
        let mut agent = Agent::new("007");
        agent.handler = Some("claude".to_owned());
        agent.roles = vec!["plan".to_owned()];
        let roster = Roster::builder()
            .operation(operation)
            .agent(agent)
            .cover(Cover::new("plain", "Says nothing."))
            .build()
            .unwrap();

        let local = roster.agent(Some("G"), "008").unwrap();
        assert_eq!(local.handler.as_deref(), Some("claude"));
        assert_eq!(local.model.as_deref(), Some("local-model"));
        assert_eq!(local.roles, ["plan"]);
        assert!(roster.agent(None, "008").is_err());
        assert_eq!(roster.cover("plain").unwrap().name(), "plain");
    }

    #[test]
    fn resolves_agent_alias_inheritance_and_registered_operation_override() {
        let directory = TestDirectory::new();
        let checkout = directory.0.join("project");
        directory.write(
            "operations.toml",
            &format!(
                "[operation.G]\nname = \"project\"\npath = {:?}\nworkspace = {{ provider = \"git\", source = \"/srv/project\", settings = {{ base = \"main\", branch = \"ai6/{{id}}\", isolate = false }} }}\nroster = [\"JamesBond\"]\nclearance = \"00\"
station_labels = {{ station = \"dev\" }}
cover_identity = {{ name = \"Station\", email = \"station@example.invalid\" }}
sources = {{ jira = \"GUA\" }}\n",
                checkout.to_string_lossy()
            ),
        );
        directory.write(
            "agents.toml",
            "[agent.007]\naliases = [\"JamesBond\"]\nhandler = \"claude\"\nmodel = \"opus\"\nroles = [\"plan\"]\nclearance = \"00\"\nenv = { A = \"global\", B = \"base\" }\n[agent.q]\nextends = \"007\"\neffort = \"high\"\nenv = { B = \"child\" }\n",
        );
        directory.write(
            "project/.ai6/agents.toml",
            "[agent.007]\naliases = [\"JamesBond\"]\nhandler = \"codex\"\nmodel = \"local-model\"\nroles = [\"review\"]\nclearance = \"field\"\n",
        );

        let roster = Roster::read_dir(&directory.0).unwrap();
        let operation = roster.operation("G").unwrap();
        assert_eq!(operation.workspace.provider.as_deref(), Some("git"));
        assert_eq!(
            operation.workspace.source.as_deref(),
            Some(Path::new("/srv/project"))
        );
        assert_eq!(operation.workspace.base, "main");
        assert_eq!(operation.workspace.branch, "ai6/{id}");
        assert!(!operation.workspace.isolate);
        assert_eq!(operation.cover_identity.as_ref().unwrap().name, "Station");
        assert_eq!(
            operation.sources["jira"].settings.get_str("target"),
            Some("GUA")
        );
        let agent = roster.agent(Some("project"), "JamesBond").unwrap();
        assert_eq!(agent.id, "007");
        assert_eq!(agent.handler.as_deref(), Some("codex"));
        assert_eq!(agent.model.as_deref(), Some("local-model"));
        assert_eq!(agent.roles, ["review"]);
        assert_eq!(
            roster
                .agents_for_operation("G")
                .unwrap()
                .iter()
                .map(|agent| agent.id.as_str())
                .collect::<Vec<_>>(),
            ["007"]
        );

        let inherited = roster.agent(None, "q").unwrap();
        assert_eq!(inherited.handler.as_deref(), Some("claude"));
        assert_eq!(inherited.effort.as_deref(), Some("high"));
        assert_eq!(inherited.env.get("A").map(String::as_str), Some("global"));
        assert_eq!(inherited.env.get("B").map(String::as_str), Some("child"));
    }

    #[test]
    fn agent_watchdog_limits_merge_through_inheritance() {
        let directory = TestDirectory::new();
        directory.write(
            "agents.toml",
            "[agent.base]\n[agent.base.limits]\nstall_timeout = 45.5\nloop_min_lines = 7\nnormalize_digits = true\n[agent.child]\nextends = \"base\"\n[agent.child.limits]\nblocked_after = 1.25\nnormalize_digits = false\n",
        );

        let roster = Roster::read_dir(&directory.0).unwrap();
        let agent = roster.agent(None, "child").unwrap();
        let defaults = crate::directorates::medical::watchdog::WatchdogConfig::default();
        let config = agent.limits.apply_to(&defaults);

        assert_eq!(
            config.stall_timeout(),
            std::time::Duration::from_millis(45_500)
        );
        assert_eq!(config.loop_min_lines(), 7);
        assert_eq!(
            config.blocked_after(),
            std::time::Duration::from_millis(1_250)
        );
        assert!(!config.normalize_digits());
    }

    #[test]
    fn role_backups_are_the_next_qualified_agent_with_an_available_handler() {
        let directory = TestDirectory::new();
        directory.write(
            "agents.toml",
            "[role.case-officer]\npurpose = \"Coordinate a bounded assignment\"\npolicy = \"Follow the brief and request authorization for restricted actions\"\n[agent.007]\nhandler = \"claude\"\nmodel = \"model-a\"\nroles = [\"case-officer\"]\npriority = 10\n[agent.008]\nhandler = \"codex\"\nmodel = \"model-b\"\nroles = [\"case-officer\"]\npriority = 5\n",
        );

        let roster = Roster::read_dir(&directory.0).unwrap();
        let role = roster.role("case-officer/implementation").unwrap();
        assert_eq!(role.id, "case-officer");
        let first = roster
            .select_agent(&AgentQuery::new().role(Some("case-officer")))
            .unwrap();
        assert_eq!(first.id, "007");
        let backup = roster
            .select_agent(
                &AgentQuery::new()
                    .role(Some("case-officer"))
                    .handlers(Some(&["codex".to_owned()])),
            )
            .unwrap();
        assert_eq!(
            (backup.id.as_str(), backup.model.as_deref()),
            ("008", Some("model-b"))
        );
        assert!(
            roster
                .select_agent(
                    &AgentQuery::new()
                        .role(Some("case-officer"))
                        .handlers(Some(&["unavailable".to_owned()]))
                )
                .unwrap_err()
                .to_string()
                .contains("no available Agent")
        );
    }

    /// 2027-01-31T00:00:00Z.
    const RETIRE_DAY: i64 = 1_801_353_600;
    const DAY: i64 = 86_400;

    #[test]
    fn an_agent_retires_on_its_date_to_desk_duty_or_out_of_selection() {
        assert_eq!(utc_day(RETIRE_DAY), "2027-01-31");
        let directory = TestDirectory::new();
        directory.write("operations.toml", "[operation.G]\nclearance = \"00\"\n");
        directory.write(
            "agents.toml",
            "[agent.007]\nhandler = \"claude\"\nroles = [\"case-officer\"]\nclearance = \"00\"\npriority = 10\nretire_on = \"2027-01-31\"\n[agent.008]\nextends = \"007\"\non_retire = \"retired\"\nretire_warning_days = 3\n[agent.009]\nhandler = \"codex\"\nroles = [\"analyst\"]\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        let operation = roster.operation("G").unwrap();
        let desk = roster.agent(Some("G"), "007").unwrap();
        let retired = roster.agent(Some("G"), "008").unwrap();
        assert_eq!(
            (desk.on_retire, desk.retire_warning_days),
            (OnRetire::Desk, DEFAULT_RETIRE_WARNING_DAYS)
        );
        assert_eq!(
            retired.retire_on.as_deref(),
            Some("2027-01-31"),
            "inherited"
        );

        let long_before = RETIRE_DAY - 20 * DAY;
        assert_eq!(desk.retirement(long_before), Retirement::Serving);
        assert_eq!(desk.effective_clearance(operation, None, long_before), "00");
        let warned = RETIRE_DAY - 10 * DAY;
        assert_eq!(desk.retirement(warned), Retirement::Retiring);
        assert_eq!(
            retired.retirement(warned),
            Retirement::Serving,
            "3-day window"
        );
        assert_eq!(retired.retirement(RETIRE_DAY - DAY), Retirement::Retiring);
        assert_eq!(desk.effective_clearance(operation, None, warned), "00");

        let after = RETIRE_DAY + 60;
        assert_eq!(desk.retirement(after), Retirement::DeskDuty);
        assert_eq!(desk.effective_clearance(operation, None, after), "desk");
        assert_eq!(retired.retirement(after), Retirement::Retired);

        let query = AgentQuery::new()
            .operation(Some("G"))
            .role(Some("case-officer"));
        assert_eq!(roster.select_agent(&query.at(warned)).unwrap().id, "007");
        let only_desk = query.excluding(std::slice::from_ref(&desk.id));
        assert_eq!(
            roster.select_agent(&only_desk.at(warned)).unwrap().id,
            "008"
        );
        assert_eq!(
            roster
                .select_agent(&only_desk.at(after))
                .unwrap_err()
                .to_string(),
            "no qualified Agent for role \"case-officer\"; 008 retired on 2027-01-31"
        );
        assert_eq!(
            roster.select_agent(&only_desk).unwrap().id,
            "008",
            "without a time, retirement is not judged"
        );
        assert_eq!(roster.select_agent(&query.at(after)).unwrap().id, "007");

        for bad in ["2027-02-30", "2027-1-31", "31-01-2027", "2027-13-01", ""] {
            directory.write(
                "agents.toml",
                &format!("[agent.007]\nretire_on = {bad:?}\n"),
            );
            assert!(Roster::read_dir(&directory.0).is_err(), "{bad}");
        }
        directory.write("agents.toml", "[agent.007]\nretire_on = \"2028-02-29\"\n");
        assert!(
            Roster::read_dir(&directory.0)
                .unwrap()
                .agent(None, "007")
                .is_ok()
        );
        directory.write("agents.toml", "[agent.007]\non_retire = \"fired\"\n");
        assert!(Roster::read_dir(&directory.0).is_err());
        let mut built = Agent::new("007");
        built.retire_on = Some("tomorrow".to_owned());
        assert!(Roster::builder().agent(built).build().is_err());
    }

    #[test]
    fn a_grant_raises_within_the_operations_ceiling_and_a_lower_one_only_lowers() {
        let mut operation = Operation::new("G");
        operation.clearance = "field".to_owned();
        let mut agent = Agent::new("007");
        agent.clearance = "desk".to_owned();
        let raise = |clearance: &str| {
            ClearanceGrant::raise("007", "G", clearance, "gi-1", "m", 10.0)
                .for_occupant(None, "desk")
        };
        assert_eq!(agent.effective_clearance(&operation, None, 20), "desk");
        assert_eq!(
            agent.effective_clearance(&operation, Some(&raise("field")), 20),
            "field"
        );
        assert_eq!(
            agent.effective_clearance(&operation, Some(&raise("00")), 20),
            "field",
            "never above the Operation's clearance"
        );
        let elsewhere = ClearanceGrant::raise("007", "L", "field", "gi-2", "m", 10.0)
            .for_occupant(None, "desk");
        assert_eq!(
            agent.effective_clearance(&operation, Some(&elsewhere), 20),
            "desk"
        );
        let lapsed = raise("field").expiring(15.0);
        assert_eq!(
            agent.effective_clearance(&operation, Some(&lapsed), 20),
            "desk"
        );
        // A new occupant, or a lower configured clearance, does not inherit the raise.
        agent.model = Some("next-model".to_owned());
        assert_eq!(
            agent.effective_clearance(&operation, Some(&raise("field")), 20),
            "desk"
        );
        agent.model = None;
        let mut higher = operation.clone();
        higher.clearance = "00".to_owned();
        let from_field =
            ClearanceGrant::raise("007", "G", "00", "gi-3", "m", 10.0).for_occupant(None, "field");
        agent.clearance = "field".to_owned();
        assert_eq!(
            agent.effective_clearance(&higher, Some(&from_field), 20),
            "00"
        );
        agent.clearance = "desk".to_owned();
        assert_eq!(
            agent.effective_clearance(&higher, Some(&from_field), 20),
            "desk",
            "lowering the configured clearance takes the raise away"
        );

        agent.clearance = "field".to_owned();
        let lower = |clearance: &str| ClearanceGrant::lower("007", "G", clearance, "ops", 10.0);
        assert_eq!(
            agent.effective_clearance(&operation, Some(&lower("desk")), 20),
            "desk"
        );
        assert_eq!(
            agent.effective_clearance(&operation, Some(&lower("00")), 20),
            "field"
        );
    }

    #[test]
    fn example_roster_loads_roles_and_their_agents() {
        let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/config");
        let roster = Roster::read_dir(config).unwrap();
        let roles = roster
            .roles()
            .map(|role| role.id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(
            roles,
            [
                "analyst",
                "case-officer",
                "chief-of-staff",
                "reports-officer",
                "senior-analyst",
                "targeter",
                "technical-officer",
            ]
        );
        for role in roles {
            assert!(
                roster
                    .select_agent(&AgentQuery::new().operation(Some("G")).role(Some(role)))
                    .is_ok(),
                "no example Agent is qualified for {role}"
            );
        }
    }

    #[test]
    fn rejects_roles_without_a_purpose_and_policy() {
        let directory = TestDirectory::new();
        directory.write(
            "agents.toml",
            "[role.case-officer]\npurpose = \"\"\npolicy = \"\"\n",
        );

        assert!(Roster::read_dir(&directory.0).is_err());
    }

    #[test]
    fn a_role_that_names_a_fragment_carries_its_text() {
        let directory = TestDirectory::new();
        directory.write(
            "agents.toml",
            "[fragment.brief]\ntext = \"File requests with a brief.\\n\"\n\
             [role.a]\npurpose = \"p\"\npolicy = \"Start. {{fragment.brief}} End.\"\n\
             [role.b]\npurpose = \"p\"\npolicy = \"{{fragment.brief}}\"\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        assert_eq!(
            roster.roles["a"].policy,
            "Start. File requests with a brief. End."
        );
        assert_eq!(roster.roles["b"].policy, "File requests with a brief.");
    }

    #[test]
    fn a_role_naming_an_unknown_fragment_is_refused_by_name_and_fragments_do_not_nest() {
        let directory = TestDirectory::new();
        directory.write(
            "agents.toml",
            "[role.a]\npurpose = \"p\"\npolicy = \"x {{fragment.missing}}\"\n",
        );
        let refused = Roster::read_dir(&directory.0).unwrap_err().to_string();
        assert!(
            refused.contains("role a") && refused.contains("\"missing\""),
            "{refused}"
        );

        directory.write(
            "agents.toml",
            "[fragment.outer]\ntext = \"see {{fragment.inner}}\"\n[fragment.inner]\ntext = \"i\"\n\
             [role.a]\npurpose = \"p\"\npolicy = \"{{fragment.outer}}\"\n",
        );
        let refused = Roster::read_dir(&directory.0).unwrap_err().to_string();
        assert!(refused.contains("another fragment"), "{refused}");

        // A stored record set: the role is refused alone, naming the fragment.
        let fragments = vec![(
            "ok".to_owned(),
            crate::directorates::m::config::stored::json!({"text": "shared"}),
        )];
        let roles = vec![
            (
                "good".to_owned(),
                crate::directorates::m::config::stored::json!({"purpose": "p", "policy": "{{fragment.ok}}"}),
            ),
            (
                "bad".to_owned(),
                crate::directorates::m::config::stored::json!({"purpose": "p", "policy": "{{fragment.gone}}"}),
            ),
        ];
        let refused = unreadable_roles(&roles, &fragment_texts(&fragments), &"test");
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].0, "bad");
        assert!(refused[0].1.contains("\"gone\""), "{refused:?}");
    }

    #[test]
    fn roster_rejects_invalid_agent_watchdog_values() {
        let directory = TestDirectory::new();
        directory.write("agents.toml", "[agent.007.limits]\nstall_timeout = -1.0\n");

        assert!(Roster::read_dir(&directory.0).is_err());
    }

    #[test]
    fn an_operation_rotates_accounts_on_a_provider_limit_unless_it_asks_otherwise() {
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.A]\n[operation.B]\non_limit = \"backup\"\nlimit_fallback_secs = 90\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        let rotate = roster.operation("A").unwrap();
        assert_eq!(rotate.on_limit, OnLimit::Rotate);
        assert_eq!(rotate.limit_fallback_secs, DEFAULT_LIMIT_FALLBACK_SECS);
        let backup = roster.operation("B").unwrap();
        assert_eq!(backup.on_limit, OnLimit::Backup);
        assert_eq!(backup.limit_fallback_secs, 90);

        for invalid in ["on_limit = \"retry\"", "limit_fallback_secs = 0"] {
            directory.write("operations.toml", &format!("[operation.C]\n{invalid}\n"));
            assert!(Roster::read_dir(&directory.0).is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_lost_run_is_retried_and_checkpoints_push_nothing_unless_configured() {
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.A]\n[operation.B]\non_lost = \"fail\"\nplacement = \"pack\"\nlost_after_secs = 10\nworkspace = { settings = { checkpoint_remote = \"origin\", checkpoint_secs = 60 } }\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        let defaults = roster.operation("A").unwrap();
        assert_eq!(defaults.on_lost, OnLost::Retry);
        assert_eq!(defaults.placement, PlacementStrategy::Spread);
        assert_eq!(
            roster.operation("B").unwrap().placement,
            PlacementStrategy::Pack
        );
        assert_eq!(defaults.lost_after_secs, DEFAULT_LOST_AFTER_SECS);
        assert_eq!(defaults.workspace.checkpoint_remote, None);
        assert_eq!(defaults.workspace.checkpoint_secs, DEFAULT_CHECKPOINT_SECS);
        let set = roster.operation("B").unwrap();
        assert_eq!(set.on_lost, OnLost::Fail);
        assert_eq!(set.lost_after_secs, 10);
        assert_eq!(set.workspace.checkpoint_remote.as_deref(), Some("origin"));
        assert_eq!(set.workspace.checkpoint_secs, 60);

        for invalid in [
            "on_lost = \"ignore\"",
            "placement = \"random\"",
            "lost_after_secs = 0",
            "workspace = { settings = { checkpoint_secs = 0 } }",
            "workspace = { settings = { checkpoint_remote = \" \" } }",
        ] {
            directory.write("operations.toml", &format!("[operation.C]\n{invalid}\n"));
            assert!(Roster::read_dir(&directory.0).is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_workspace_setting_of_the_wrong_type_is_refused_naming_the_key_and_the_type() {
        let directory = TestDirectory::new();
        for (setting, wanted) in [
            ("base = 3", "workspace.settings.base must be text"),
            ("branch = true", "workspace.settings.branch must be text"),
            ("isolate = \"yes\"", "must be true or false"),
            (
                "checkpoint_remote = 4",
                "workspace.settings.checkpoint_remote must be text",
            ),
            ("checkpoint_secs = 1.5", "must be a whole number of seconds"),
        ] {
            directory.write(
                "operations.toml",
                &format!("[operation.C]\nworkspace = {{ settings = {{ {setting} }} }}\n"),
            );
            let refused = Roster::read_dir(&directory.0).unwrap_err().to_string();
            assert!(refused.contains(wanted), "{setting}: {refused}");
        }
        directory.write(
            "operations.toml",
            "[operation.C]\nworkspace = { settings = { base = \"main\", isolate = true, theirs = [1] } }\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        let workspace = &roster.operation("C").unwrap().workspace;
        assert_eq!(workspace.base, "main");
        assert!(workspace.isolate);
    }

    #[test]
    fn budgets_are_unset_by_default_and_layer_from_preset_to_agent() {
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.A]\n[operation.B.budget]\npreset = \"strict\"\nmission_cost_usd = 3\n",
        );
        directory.write(
            "agents.toml",
            "[agent.base.budget]\nrun_tokens = 1000\n[agent.child]\nextends = \"base\"\n[agent.child.budget]\nwarn_at = 0.5\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        assert!(!roster.operation("A").unwrap().budget.is_limited());
        let strict = roster.operation("B").unwrap().budget;
        assert_eq!(strict.mission_cost_micro_usd, Some(3_000_000));
        assert!(strict.run_tokens.is_some());
        let child = roster.agent(None, "child").unwrap().budget;
        assert_eq!(child.run_tokens, Some(1000));
        assert_eq!(child.warn_at_permille, Some(500));
    }

    #[test]
    fn a_negative_or_non_numeric_budget_is_refused_naming_its_key() {
        let directory = TestDirectory::new();
        for (file, text, key) in [
            (
                "operations.toml",
                "[operation.A.budget]\nmission_tokens = -5\n",
                "mission_tokens",
            ),
            (
                "operations.toml",
                "[operation.A.budget]\nmission_cost_usd = \"lots\"\n",
                "mission_cost_usd",
            ),
            (
                "agents.toml",
                "[agent.007.budget]\nrun_tokens = 1.5\n",
                "run_tokens",
            ),
            (
                "agents.toml",
                "[agent.007.budget]\nwarn_at = 2\n",
                "warn_at",
            ),
        ] {
            directory.write(file, text);
            let message = Roster::read_dir(&directory.0).unwrap_err().to_string();
            assert!(message.contains(key), "{text}: {message}");
            directory.write(file, "");
        }
    }

    /// Reads `operations` as the roster's operations file, or says why it is refused.
    fn read_operations(text: &str) -> Result<Roster, String> {
        let directory = TestDirectory::new();
        directory.write("operations.toml", text);
        Roster::read_dir(&directory.0).map_err(|error| error.to_string())
    }

    const LOCKING_PARENT: &str = "[operation.P]\nlocked = [\"budget.mission_cost_usd\", \"clearance\", \"max_concurrent\"]\nclearance = \"field\"\nmax_concurrent = 4\n[operation.P.budget]\nmission_cost_usd = 5\n";

    #[test]
    fn a_child_that_loosens_a_locked_key_is_refused_naming_the_key_and_both_operations() {
        for (child, key, ceiling) in [
            (
                "[operation.C.budget]\nmission_cost_usd = 9\n",
                "budget.mission_cost_usd",
                "$5.00",
            ),
            ("clearance = \"00\"\n", "clearance", "field"),
            ("max_concurrent = 9\n", "max_concurrent", "4"),
        ] {
            let text = format!("{LOCKING_PARENT}[operation.C]\nparent = \"P\"\n{child}");
            let message = read_operations(&text).unwrap_err();
            for named in ["\"C\"", "\"P\"", key, ceiling] {
                assert!(
                    message.contains(named),
                    "{key}: {named} missing from {message}"
                );
            }
        }
    }

    #[test]
    fn a_tighter_or_equal_value_and_an_inherited_one_are_accepted() {
        let roster = read_operations(&format!(
            "{LOCKING_PARENT}[operation.C]\nparent = \"P\"\nmax_concurrent = 2\nclearance = \"desk\"\n\
             [operation.C.budget]\nmission_cost_usd = 5\n[operation.D]\nparent = \"C\"\n"
        ))
        .unwrap();
        assert_eq!(roster.operation("C").unwrap().max_concurrent, Some(2));
        assert_eq!(
            roster.operation("D").unwrap().budget.mission_cost_micro_usd,
            Some(5_000_000),
            "a grandchild that sets nothing inherits the ceiling"
        );
    }

    #[test]
    fn inherit_false_does_not_escape_a_lock_and_a_grandchild_is_held_by_the_grandparent() {
        // Taking nothing from above leaves the key unset, which is looser than the ceiling.
        let message = read_operations(&format!(
            "{LOCKING_PARENT}[operation.C]\nparent = \"P\"\ninherit = false\n"
        ))
        .unwrap_err();
        assert!(
            message.contains("\"C\"") && message.contains("\"P\""),
            "{message}"
        );
        // Setting it tighter while taking nothing else is accepted.
        read_operations(&format!(
            "{LOCKING_PARENT}[operation.C]\nparent = \"P\"\ninherit = false\nmax_concurrent = 1\nclearance = \"desk\"\n\
             [operation.C.budget]\nmission_cost_usd = 1\n"
        ))
        .unwrap();
        // A loose value under a middle Operation that locks nothing is still held by P.
        let message = read_operations(&format!(
            "{LOCKING_PARENT}[operation.C]\nparent = \"P\"\n[operation.D]\nparent = \"C\"\nmax_concurrent = 8\n"
        ))
        .unwrap_err();
        assert!(
            message.contains("\"D\"") && message.contains("\"P\""),
            "{message}"
        );
    }

    #[test]
    fn a_lock_is_off_unless_listed_and_only_ordered_keys_can_be_listed() {
        read_operations("[operation.P]\nmax_concurrent = 1\n[operation.C]\nparent = \"P\"\nmax_concurrent = 9\n")
            .unwrap();
        let message = read_operations("[operation.P]\nlocked = [\"cover\"]\n").unwrap_err();
        assert!(message.contains("\"cover\""), "{message}");
        // A key with no value on the parent is no ceiling.
        read_operations("[operation.P]\nlocked = [\"max_concurrent\"]\n[operation.C]\nparent = \"P\"\nmax_concurrent = 9\n")
            .unwrap();
    }

    #[test]
    fn rejects_unregistered_operation_and_operation_policy_violations() {
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.G]\nname = \"project\"\nroster = [\"007\"]\nclearance = \"field\"\n",
        );
        directory.write(
            "agents.toml",
            "[agent.007]\nhandler = \"claude\"\nclearance = \"00\"\n[agent.006]\nhandler = \"claude\"\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        assert!(roster.agent(Some("not-registered"), "007").is_err());
        assert!(roster.agent(Some("G"), "007").is_err());
        assert!(roster.agent(Some("G"), "006").is_err());
    }

    #[test]
    fn workspace_defaults_to_git_only_for_a_git_checkout() {
        let directory = TestDirectory::new();
        let checkout = directory.0.join("checkout");
        let plain = directory.0.join("plain");
        fs::create_dir_all(checkout.join(".git")).unwrap();
        fs::create_dir_all(&plain).unwrap();
        directory.write(
            "operations.toml",
            &format!(
                "[operation.A]\npath = {:?}\n[operation.B]\npath = {:?}\n[operation.C]\npath = {:?}\nworkspace = {{ provider = \"copy\" }}\n[operation.D]\npath = {:?}\nworkspace = {{ isolat = true }}\n",
                checkout.to_string_lossy(),
                plain.to_string_lossy(),
                plain.to_string_lossy(),
                plain.to_string_lossy()
            ),
        );
        assert!(Roster::read_dir(&directory.0).is_err(), "misspelled key");
        directory.write(
            "operations.toml",
            &format!(
                "[operation.A]\npath = {:?}\n[operation.B]\npath = {:?}\n[operation.C]\npath = {:?}\nworkspace = {{ provider = \"copy\" }}\n",
                checkout.to_string_lossy(),
                plain.to_string_lossy(),
                plain.to_string_lossy()
            ),
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        let a = roster.operation("A").unwrap();
        assert_eq!(a.safe_house_provider().as_deref(), Some("git"));
        assert!(a.workspace.isolate);
        assert_eq!(
            (a.workspace.base.as_str(), a.workspace.branch.as_str()),
            ("HEAD", "{id}-{slug}")
        );
        assert_eq!(roster.operation("B").unwrap().safe_house_provider(), None);
        assert_eq!(
            roster
                .operation("C")
                .unwrap()
                .safe_house_provider()
                .as_deref(),
            Some("copy")
        );
    }

    #[test]
    fn green_ink_is_strict_by_default_and_an_operation_may_choose_licensed() {
        use crate::directorates::m::approvals::{ActionScope, Requirement};
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.A]\n[operation.B.green_ink]\npreset = \"licensed\"\nrequest_ttl_secs = 60\n\
             [operation.C.green_ink]\nunattended = { field = [\"nuke\"] }\n",
        );
        let push = ActionScope::try_new("push", "origin:main").unwrap();
        let roster = Roster::read_dir(&directory.0);
        let message = roster.as_ref().unwrap_err().to_string();
        assert!(
            message.contains("Operation \"C\"") && message.contains("nuke"),
            "{message}"
        );

        directory.write(
            "operations.toml",
            "[operation.A]\n[operation.B.green_ink]\npreset = \"licensed\"\nrequest_ttl_secs = 60\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        let strict = &roster.operation("A").unwrap().green_ink;
        assert_eq!(strict.requirement("00", &push), Requirement::GreenInk);
        assert!(strict.weakenings().is_empty());
        let licensed = &roster.operation("B").unwrap().green_ink;
        assert_eq!(licensed.requirement("00", &push), Requirement::NotRequired);
        assert_eq!(licensed.requirement("field", &push), Requirement::GreenInk);
        assert_eq!(licensed.request_ttl(), std::time::Duration::from_secs(60));
    }

    #[test]
    fn the_assistant_table_lives_in_the_global_agents_file_only() {
        let directory = TestDirectory::new();
        assert_eq!(
            Roster::read_dir(&directory.0).unwrap().assistant(),
            &AssistantSettings::default()
        );
        directory.write(
            "agents.toml",
            "[agent.moneypenny]\nhandler = \"claude\"\n[assistant]\npersonal_repo = \"/srv/mp/{person}.git\"\n[assistant.shared.ops]\nrepo = \"/srv/ops.git\"\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        assert_eq!(
            roster
                .assistant()
                .personal_repo_for("007")
                .unwrap()
                .as_deref(),
            Some("/srv/mp/007.git")
        );
        assert_eq!(roster.assistant().shared()["ops"].repo(), "/srv/ops.git");

        directory.write("agents.toml", "[assistant]\npersonal_repo = \"ext::sh\"\n");
        let refused = Roster::read_dir(&directory.0).unwrap_err().to_string();
        assert!(refused.contains("assistant.personal_repo"), "{refused}");

        let checkout = directory.0.join("project");
        directory.write(
            "operations.toml",
            &format!("[operation.G]\npath = {:?}\n", checkout.to_string_lossy()),
        );
        directory.write("agents.toml", "[agent.007]\nhandler = \"claude\"\n");
        directory.write(
            "project/.ai6/agents.toml",
            "[assistant]\nallow_elevated = true\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        let refused = roster.agent(Some("G"), "007").unwrap_err().to_string();
        assert!(refused.contains("[assistant]"), "{refused}");

        let built = Roster::builder()
            .assistant(AssistantSettings::builder().allow_elevated(true).build())
            .build()
            .unwrap();
        assert!(built.assistant().allow_elevated());
        assert!(
            Roster::builder()
                .assistant(AssistantSettings::builder().personal_repo("fd::3").build())
                .build()
                .is_err()
        );
    }

    /// An Operation's own agents file may be written in any format, so a refusal names the global
    /// file by its family and never by an extension that is only one of the ways to write it.
    #[test]
    fn an_operations_own_agents_file_is_told_where_roles_and_assistant_settings_belong() {
        let directory = TestDirectory::new();
        let checkout = directory.0.join("project");
        directory.write(
            "operations.toml",
            &format!("[operation.G]\npath = {:?}\n", checkout.to_string_lossy()),
        );
        directory.write("agents.toml", "[agent.007]\nhandler = \"claude\"\n");
        for (local, belongs) in [
            ("assistant:\n  allow_elevated: true\n", "[assistant]"),
            (
                "role:\n  r:\n    purpose: p\n    policy: p\n",
                "roles and fragments",
            ),
        ] {
            directory.write("project/.ai6/agents.yaml", local);
            let roster = Roster::read_dir(&directory.0).unwrap();
            let refused = roster.agent(Some("G"), "007").unwrap_err().to_string();
            assert!(refused.contains(belongs), "{refused}");
            assert!(refused.contains("the global agents file"), "{refused}");
            assert!(!refused.contains(".toml"), "{refused}");
        }
    }

    #[test]
    fn a_skill_in_agents_toml_is_an_overlay_and_a_skill_name() {
        let directory = TestDirectory::new();
        directory.write(
            "agents.toml",
            "[assistant]\nskills = [\"engineering/charts\"]\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        assert_eq!(roster.assistant().skills(), ["engineering/charts"]);
        for bad in ["charts", "engineering/Charts", "a/b/c"] {
            directory.write(
                "agents.toml",
                &format!("[assistant]\nskills = [\"{bad}\"]\n"),
            );
            let refused = Roster::read_dir(&directory.0).unwrap_err().to_string();
            assert!(refused.contains("assistant.skills"), "{bad}: {refused}");
        }
    }

    /// A chain of `levels` Operations, `L1` the root and each next one its child.
    fn chain(levels: usize) -> Vec<Operation> {
        (1..=levels)
            .map(|level| {
                let operation = Operation::new(format!("L{level}"));
                if level == 1 {
                    operation
                } else {
                    operation.parent(format!("L{}", level - 1))
                }
            })
            .collect()
    }

    fn built(operations: Vec<Operation>, depth: Option<usize>) -> Result<Roster, RosterError> {
        operations
            .into_iter()
            .fold(Roster::builder(), RosterBuilder::operation)
            .max_operation_depth(depth.map_or(Limit::UNBOUNDED, |depth| Limit::at(depth as u64)))
            .build()
    }

    #[test]
    fn the_tree_refuses_a_cycle_a_missing_parent_and_more_levels_than_allowed() {
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.A]\nparent = \"C\"\n[operation.B]\nparent = \"A\"\n\
             [operation.C]\nparent = \"B\"\n",
        );
        let cycle = Roster::read_dir(&directory.0).unwrap_err().to_string();
        assert!(cycle.contains("cycle: A -> C -> B -> A"), "{cycle}");
        let alone = built(vec![Operation::new("G").parent("G")], None).unwrap_err();
        assert!(alone.to_string().contains("cycle: G -> G"), "{alone}");

        directory.write("operations.toml", "[operation.G]\nparent = \"P\"\n");
        let missing = Roster::read_dir(&directory.0).unwrap_err().to_string();
        assert!(
            missing.contains("Operation \"G\": parent \"P\" is not a registered Operation"),
            "{missing}"
        );
        assert!(Roster::from_parts(chain(3).split_off(1), [], [], Covers::default()).is_err());

        assert_eq!(DEFAULT_MAX_OPERATION_DEPTH, 64);
        assert!(built(chain(64), Some(64)).is_ok());
        let deep = Roster::from_parts(chain(65), [], [], Covers::default()).unwrap_err();
        assert!(
            deep.to_string()
                .contains("\"L65\" is more than 64 levels deep"),
            "{deep}"
        );
        assert!(built(chain(65), Some(DEFAULT_MAX_OPERATION_DEPTH)).is_err());
        let unbounded = built(chain(65), None).unwrap();
        assert_eq!(unbounded.lineage("L65").len(), 64);
        assert_eq!(
            unbounded.settings().weakenings(),
            ["roster.max_operation_depth none is looser than the default 64"]
        );
        assert!(built(chain(1), Some(0)).is_err(), "zero levels is nonsense");

        let file = |depth: &str| {
            let mut text = format!("[roster]\nmax_operation_depth = {depth}\n");
            for level in 1..=3 {
                text.push_str(&format!("[operation.L{level}]\n"));
                if level > 1 {
                    text.push_str(&format!("parent = \"L{}\"\n", level - 1));
                }
            }
            text
        };
        directory.write("operations.toml", &file("2"));
        assert!(Roster::read_dir(&directory.0).is_err());
        directory.write("operations.toml", &file("\"none\""));
        let roster = Roster::read_dir(&directory.0).unwrap();
        assert_eq!(roster.settings().max_operation_depth, Limit::UNBOUNDED);
        directory.write("operations.toml", &file("\"deep\""));
        assert!(Roster::read_dir(&directory.0).is_err());
    }

    #[test]
    fn lineage_is_nearest_first_and_a_subtree_holds_every_level_below() {
        let roster = built(
            vec![
                Operation::new("BODYGUARD"),
                Operation::new("FORTITUDE").parent("BODYGUARD"),
                Operation::new("NORTH").parent("FORTITUDE"),
                Operation::new("SOUTH").parent("FORTITUDE"),
                Operation::new("ZEPPELIN").parent("BODYGUARD"),
                Operation::new("OTHER"),
            ],
            Some(DEFAULT_MAX_OPERATION_DEPTH),
        )
        .unwrap();
        assert_eq!(roster.lineage("SOUTH"), ["FORTITUDE", "BODYGUARD"]);
        assert!(roster.lineage("BODYGUARD").is_empty());
        assert_eq!(roster.parent("NORTH"), Some("FORTITUDE"));
        assert_eq!(roster.parent("OTHER"), None);
        assert_eq!(roster.children("BODYGUARD"), ["FORTITUDE", "ZEPPELIN"]);
        assert_eq!(
            roster.subtree("BODYGUARD"),
            ["BODYGUARD", "FORTITUDE", "NORTH", "SOUTH", "ZEPPELIN"]
        );
        assert_eq!(roster.subtree("NORTH"), ["NORTH"]);
        assert!(roster.subtree("missing").is_empty());
        assert!(roster.operation("FORTITUDE").unwrap().has_nowhere_to_work());
    }

    /// One Operation's Sources, written in each format a configuration file may have.
    fn sources_in(extension: &str, text: &str) -> BTreeMap<String, SourceInstance> {
        let directory = TestDirectory::new();
        let name = format!("operations.{extension}");
        directory.write(&name, text);
        Roster::read_dir(&directory.0)
            .unwrap()
            .operation("G")
            .unwrap()
            .sources
            .clone()
    }

    #[test]
    fn an_operations_sources_read_the_same_from_toml_yaml_json_and_cfg() {
        let toml = "[operation.G]\npath = \"/srv/g\"\n\
            [operation.G.sources]\n\
            jira = \"GUA\"\n\
            [operation.G.sources.board]\n\
            provider = \"github\"\n\
            repo = \"o/board\"\n\
            labels = [\"ai6:ready\", \"triage\"]\n\
            interval_secs = 120\n\
            intake = false\n\
            retakes = 2\n\
            reopen = \"comment\"\n\
            agent_labels = [\"ai6:working\"]\n\
            status_labels = { working = \"ai6:working\", done = \"ai6:done\" }\n\
            decisions = { approvers = [\"7\"], approval_secs = 600 }\n";
        let yaml = "operation:\n  G:\n    path: /srv/g\n    sources:\n      jira: GUA\n      board:\n        \
            provider: github\n        repo: o/board\n        labels: [\"ai6:ready\", triage]\n        \
            interval_secs: 120\n        intake: false\n        retakes: 2\n        reopen: comment\n        \
            agent_labels: [\"ai6:working\"]\n        status_labels: { working: \"ai6:working\", done: \"ai6:done\" }\n        \
            decisions: { approvers: [\"7\"], approval_secs: 600 }\n";
        let json = r#"{"operation": {"G": {"path": "/srv/g", "sources": {
            "jira": "GUA",
            "board": {"provider": "github", "repo": "o/board", "labels": ["ai6:ready", "triage"],
                "interval_secs": 120, "intake": false, "retakes": 2, "reopen": "comment",
                "agent_labels": ["ai6:working"],
                "status_labels": {"working": "ai6:working", "done": "ai6:done"},
                "decisions": {"approvers": ["7"], "approval_secs": 600}}}}}}"#;
        let read = sources_in("toml", toml);
        for (extension, text) in [("yaml", yaml), ("json", json)] {
            assert_eq!(sources_in(extension, text), read, "{extension}");
        }
        assert_eq!(
            sources_in("cfg", &format!("#!yaml\n{yaml}")),
            read,
            "a .cfg document in YAML"
        );
        let board = &read["board"];
        assert_eq!(board.provider.as_deref(), Some("github"));
        assert_eq!(board.intake, Some(false));
        assert_eq!(board.interval_secs, Some(120));
        assert_eq!(board.keys.retakes, 2);
        assert_eq!(
            board.keys.status_labels.working.as_deref(),
            Some("ai6:working")
        );
        assert_eq!(board.keys.decisions.approvers, ["7"]);
        assert_eq!(board.settings.get_str("repo"), Some("o/board"));
        assert_eq!(
            serde_json::to_value(&board.settings).unwrap()["labels"],
            serde_json::json!(["ai6:ready", "triage"])
        );
        assert!(!board.settings.contains_key("retakes"), "a desk key");
        assert_eq!(read["jira"].settings.get_str("target"), Some("GUA"));
    }

    #[test]
    fn a_yaml_source_may_leave_a_setting_null() {
        let sources = sources_in(
            "yaml",
            "operation:\n  G:\n    path: /srv/g\n    sources:\n      gh: { provider: github, repo: o/n, assignee: null }\n",
        );
        assert_eq!(
            serde_json::to_value(&sources["gh"].settings).unwrap()["assignee"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn a_source_the_station_could_not_use_is_refused_with_the_operation_naming_the_key() {
        for (instance, key) in [
            ("{ provider = \"\" }", "provider"),
            ("{ interval_secs = 0 }", "interval_secs"),
            ("{ intake = \"yes\" }", "intake"),
            ("{ reopen = \"sometimes\" }", "reopen"),
            ("{ status_labels = { working = 1 } }", "working"),
            ("7", "sources"),
        ] {
            let directory = TestDirectory::new();
            directory.write(
                "operations.toml",
                &format!("[operation.G]\npath = \"/srv/g\"\nsources = {{ gh = {instance} }}\n"),
            );
            let reason = Roster::read_dir(&directory.0).unwrap_err().to_string();
            assert!(reason.contains(key), "{instance}: {reason}");
        }
    }

    #[test]
    fn a_subordinate_operation_layers_its_keys_over_its_parents() {
        use crate::directorates::m::approvals::{ActionScope, Requirement};
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.BODYGUARD]\ndescription = \"The deception plan\"\npath = \"/srv/lcs\"\n\
             stations = [\"hq-1\"]\nstation_labels = { site = \"london\" }\n\
             workspace = { source = \"/srv/plans\", settings = { base = \"main\" } }\n\
             sources = { jira = \"LCS\" }\n\
             [operation.BODYGUARD.green_ink]\npreset = \"licensed\"\n\
             [operation.BODYGUARD.sleepers.weekly]\nschedule = \"0 3 * * 0\"\ntitle = \"Review\"\n\
             [operation.FORTITUDE]\nparent = \"BODYGUARD\"\nstation_labels = { gpu = \"yes\" }\n\
             green_ink = { kinds = [\"deploy\"] }\n\
             [operation.SOUTH]\nparent = \"FORTITUDE\"\npath = \"/srv/south\"\n\
             stations = [\"lab\"]\n\
             [operation.ZEPPELIN]\nparent = \"BODYGUARD\"\ninherit = false\npath = \"/srv/z\"\n",
        );
        let roster = Roster::read_dir(&directory.0).unwrap();
        let push = ActionScope::try_new("push", "origin:main").unwrap();
        let south = roster.operation("SOUTH").unwrap();
        assert_eq!(
            south.green_ink.requirement("00", &push),
            Requirement::NotRequired,
            "the root's licensed preset reaches a grandchild"
        );
        assert!(south.green_ink.kinds().any(|kind| kind == "deploy"));
        assert_eq!(
            south.station_labels,
            BTreeMap::from([
                ("gpu".to_owned(), "yes".to_owned()),
                ("site".to_owned(), "london".to_owned()),
            ])
        );
        assert_eq!(south.stations, ["lab"], "an array replaces");
        assert_eq!(south.workspace.base, "main");
        assert_eq!(
            south.workspace.source, None,
            "workspace.source is never inherited"
        );
        assert!(south.sources.is_empty() && south.sleepers.is_empty());
        assert_eq!(south.description, "");
        assert_eq!(south.path.as_deref(), Some(Path::new("/srv/south")));

        let origin = |operation: &Operation, key: &str| operation.origins().get(key).cloned();
        assert_eq!(
            origin(south, "green_ink.preset").as_deref(),
            Some("BODYGUARD")
        );
        assert_eq!(
            origin(south, "green_ink.kinds").as_deref(),
            Some("FORTITUDE")
        );
        assert_eq!(
            origin(south, "station_labels.gpu").as_deref(),
            Some("FORTITUDE")
        );
        assert_eq!(origin(south, "stations").as_deref(), Some("SOUTH"));
        assert_eq!(origin(south, "path").as_deref(), Some("SOUTH"));
        assert_eq!(origin(south, "sources"), None);
        assert_eq!(origin(south, "clearance"), None, "a default has no writer");

        let zeppelin = roster.operation("ZEPPELIN").unwrap();
        assert!(!zeppelin.inherit);
        assert_eq!(
            roster.lineage("ZEPPELIN"),
            ["BODYGUARD"],
            "still in the tree"
        );
        let mut defaults = Operation::new("ZEPPELIN").parent("BODYGUARD");
        defaults.inherit = false;
        defaults.path = Some(PathBuf::from("/srv/z"));
        assert_eq!(
            zeppelin.green_ink, defaults.green_ink,
            "strict, its own default"
        );
        assert_eq!(zeppelin.station_labels, defaults.station_labels);
        assert_eq!(zeppelin.stations, defaults.stations);

        let built = Roster::builder()
            .operation(Operation::new("P").parent("Q"))
            .operation({
                let mut parent = Operation::new("Q");
                parent.stations = vec!["hq-1".to_owned()];
                parent
            })
            .build()
            .unwrap();
        let child = built.operation("P").unwrap();
        assert!(
            child.stations.is_empty(),
            "a record built in code takes nothing"
        );
        assert!(child.origins().is_empty());

        directory.write(
            "operations.toml",
            "[operation.A]\n[operation.B]\nparent = \"A\"\ninherit = \"no\"\n",
        );
        let refused = Roster::read_dir(&directory.0).unwrap_err().to_string();
        assert!(
            refused.contains("inherit must be true or false"),
            "{refused}"
        );
        directory.write(
            "operations.toml",
            "[operation.A]\nclearance = \"cosmic\"\n[operation.B]\nparent = \"A\"\n",
        );
        assert!(Roster::read_dir(&directory.0).is_err());
    }

    #[test]
    fn rejects_bad_clearance_and_inheritance_cycles() {
        let directory = TestDirectory::new();
        directory.write(
            "operations.toml",
            "[operation.G]\nclearance = \"unlimited\"\n",
        );
        assert!(Roster::read_dir(&directory.0).is_err());

        directory.write("operations.toml", "");
        directory.write(
            "agents.toml",
            "[agent.a]\nextends = \"b\"\n[agent.b]\nextends = \"a\"\n",
        );
        // A Station refuses a roster with a cycle whole, as it refuses any Agent it cannot resolve.
        let refused = Roster::read_dir(&directory.0).unwrap_err().to_string();
        assert!(refused.contains("cycle"), "{refused}");
    }
}
