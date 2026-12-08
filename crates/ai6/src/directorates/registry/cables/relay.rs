//! Scope authorization, audience expansion and quota enforcement for Cables.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use guatiao::{FromValue, Schema, ToValue};
use serde::Deserialize;
use serde::Serialize;

use crate::bounds::{Limit, Seconds, TimeLimit};
use crate::directorates::m::compartments::{
    CompartmentAction, CompartmentLimits, CompartmentResource, CompiledCompartments, FieldPrincipal,
};

use crate::directorates::registry::backend::*;

use super::{Cable, CableDraft, CableError, CableRecipient, CableScope, CableState, CableTarget};

/// Maximum number of Agent Runs one broadcast may reach unless the `cables` record says
/// otherwise.
pub const MAX_CABLE_FANOUT: usize = 100;
const DEFAULT_SENDER_RATE: f64 = 2.0;
const DEFAULT_SENDER_BURST: u32 = 20;
const DEFAULT_SCOPE_RATE: f64 = 10.0;
const DEFAULT_SCOPE_BURST: u32 = 50;

/// The prefix of an Agent name that is a Liaison peer: `a2a:<peer>`, or `a2a:<peer>/<addressee>`
/// for one of that peer's own addressees. Universal Exports' Liaison carries what is sent to one
/// over A2A, and a peer's Cables carry `a2a:<peer>` as their sender.
pub const LIAISON_PREFIX: &str = "a2a:";

/// The Station a Liaison peer's Cables are stamped with: it runs in none.
pub const LIAISON_STATION: &str = "liaison";

/// The peer an Agent name reaches through Liaison (`a2a:<peer>` or `a2a:<peer>/<addressee>`), and
/// the addressee when it names one; `None` for any other name.
pub fn liaison_peer(name: &str) -> Option<(&str, Option<&str>)> {
    let rest = name.strip_prefix(LIAISON_PREFIX)?;
    let (peer, addressee) = match rest.split_once('/') {
        Some((peer, addressee)) if !addressee.is_empty() => (peer, Some(addressee)),
        Some(_) => return None,
        None => (rest, None),
    };
    (!peer.is_empty()
        && peer.len() <= 64
        && peer
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then_some((peer, addressee))
}

fn default_max_fanout() -> usize {
    MAX_CABLE_FANOUT
}

fn default_sender_rate() -> f64 {
    DEFAULT_SENDER_RATE
}

fn default_sender_burst() -> u32 {
    DEFAULT_SENDER_BURST
}

fn default_scope_rate() -> f64 {
    DEFAULT_SCOPE_RATE
}

fn default_scope_burst() -> u32 {
    DEFAULT_SCOPE_BURST
}

fn default_body_bytes() -> Limit {
    Limit::at(16 * 1024)
}

fn default_max_ttl() -> TimeLimit {
    TimeLimit::secs(24 * 60 * 60)
}

fn default_default_ttl() -> Seconds {
    Seconds::new(15 * 60)
}

/// Why the relay denied a Cable request; protected recipient details are omitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CableRelayError {
    /// The target is unavailable or not authorized.
    Unavailable,
    /// The request is invalid.
    InvalidRequest,
    /// The Registry or quota store could not be reached.
    RegistryUnavailable,
}

impl fmt::Display for CableRelayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unavailable => "Cable target is unavailable or not authorized",
            Self::InvalidRequest => "Cable request is invalid",
            Self::RegistryUnavailable => "Cable relay is unavailable",
        })
    }
}

impl Error for CableRelayError {}

/// Relay action controlled by an explicit grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToValue, FromValue, Schema)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
#[map(rename_all = "snake_case")]
pub enum CableAction {
    /// Send a Cable to this scope.
    Send,
    /// Receive a Cable addressed to this scope.
    Receive,
    /// Discover peers in this scope.
    Discover,
    /// List and release held Cables addressed to this scope.
    Release,
}

/// What it takes for a Cable to reach an Agent of another Operation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, ToValue, FromValue, Schema)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
#[map(rename_all = "snake_case")]
pub enum CrossOperation {
    /// A compartment giving the sender `cable.send` there, as well as the Cable grants.
    #[default]
    Compartments,
    /// The Cable grants alone, so a Station grant crosses every Operation on the Station. A
    /// weakening: it is logged and reported at check-in.
    StationGrants,
}

/// What a relay asks about compartments. A Station answers from its configuration provider at
/// each call, so nothing is remembered across Cables.
pub trait CableCompartments: Send + Sync {
    /// What is granted now.
    ///
    /// # Errors
    ///
    /// When it cannot be read: the Cable is not sent or not delivered.
    fn current(&self) -> Result<CompiledCompartments, String>;

    /// The clearance `agent` works at in `operation` now; `None` when it no longer does.
    fn clearance(&self, agent: &str, operation: &str) -> Option<String>;
}

/// An Agent reached through a compartment, as discovery shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CablePeer {
    /// Its codename.
    pub agent: String,
    /// Its Operation.
    pub operation: String,
    /// Its Mission, when it has one.
    pub mission_id: Option<String>,
    /// The compartment that reaches it.
    pub compartment: String,
}

/// Policy applied to one recipient before the Cable is persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToValue, FromValue, Schema)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
#[map(rename_all = "snake_case")]
pub enum CableInboundMode {
    /// Place the Cable in the recipient's inbox.
    Deliver,
    /// Hold the Cable for an authorized release path.
    Hold,
    /// Refuse the Cable without revealing the recipient's policy.
    Refuse,
}

/// Identity bound by the managed-operation adapter; senders cannot supply it in a request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CablePrincipal {
    agent: String,
    operation: String,
    theater: Option<String>,
    station: String,
    run_id: Option<String>,
    mission_id: Option<String>,
    on_behalf_of: Option<String>,
    peer: Option<String>,
}

impl CablePrincipal {
    /// Constructs a validated principal from trusted Run binding data.
    pub fn try_new(
        agent: String,
        operation: String,
        theater: Option<String>,
        station: String,
        run_id: Option<String>,
        mission_id: Option<String>,
    ) -> Result<Self, CableError> {
        super::validate_text("Cable principal agent", Some(&agent), 256, true)?;
        super::validate_text("Cable principal operation", Some(&operation), 256, true)?;
        super::validate_text("Cable principal station", Some(&station), 256, true)?;
        if let Some(value) = theater.as_deref() {
            super::validate_text("Cable principal theater", Some(value), 256, true)?;
        }
        if let Some(value) = run_id.as_deref() {
            super::validate_text("Cable principal run_id", Some(value), 512, true)?;
        }
        if let Some(value) = mission_id.as_deref() {
            super::validate_text("Cable principal mission_id", Some(value), 512, true)?;
        }
        Ok(Self {
            agent,
            operation,
            theater,
            station,
            run_id,
            mission_id,
            on_behalf_of: None,
            peer: None,
        })
    }

    /// Returns the person this principal acts for, when it is an assistant's.
    pub fn on_behalf_of(&self) -> Option<&str> {
        self.on_behalf_of.as_deref()
    }

    /// Returns the Liaison peer this principal sends for, when it is one.
    pub fn peer(&self) -> Option<&str> {
        self.peer.as_deref()
    }

    /// Returns the bound Agent identity.
    pub fn agent(&self) -> &str {
        &self.agent
    }

    /// Returns the bound Operation identity.
    pub fn operation(&self) -> &str {
        &self.operation
    }

    /// Returns the bound Theater identity, when present.
    pub fn theater(&self) -> Option<&str> {
        self.theater.as_deref()
    }

    /// Returns the AI6 station identity.
    pub fn station(&self) -> &str {
        &self.station
    }

    /// Returns the Run identity, when bound.
    pub fn run_id(&self) -> Option<&str> {
        self.run_id.as_deref()
    }

    /// Returns the AI6 Mission identity, when bound.
    pub fn mission_id(&self) -> Option<&str> {
        self.mission_id.as_deref()
    }
}
/// Builds a [`CablePrincipal`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub struct CablePrincipalBuilder(CablePrincipal);

impl CablePrincipal {
    /// A builder over what [`CablePrincipal::try_new`] makes.
    pub fn try_builder(
        agent: String,
        operation: String,
        theater: Option<String>,
        station: String,
        run_id: Option<String>,
        mission_id: Option<String>,
    ) -> Result<CablePrincipalBuilder, CableError> {
        Self::try_new(agent, operation, theater, station, run_id, mission_id)
            .map(CablePrincipalBuilder)
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> CablePrincipalBuilder {
        CablePrincipalBuilder(self)
    }
}

impl CablePrincipalBuilder {
    /// The finished [`CablePrincipal`].
    #[must_use]
    pub fn build(self) -> CablePrincipal {
        self.0
    }

    /// Binds the person an assistant acts for. Its Cables carry the person, reach only
    /// Agents of the principal's Operation other than itself, and replies to them reach only
    /// the sending Run.
    ///
    /// # Errors
    ///
    /// Returns an error when `person` is empty, over 256 characters or has control
    /// characters.
    pub fn on_behalf_of(mut self, person: String) -> Result<Self, CableError> {
        super::validate_text("Cable principal on_behalf_of", Some(&person), 256, true)?;
        self.0.on_behalf_of = Some(person);
        Ok(self)
    }

    /// Binds the proven key of the Liaison peer this principal sends for: its Cables carry it,
    /// and a reply to one goes back to the sending Run as it was stamped, wherever it runs.
    ///
    /// # Errors
    ///
    /// Returns an error when `peer` is empty, over 256 characters or has control characters.
    pub fn peer(mut self, peer: String) -> Result<Self, CableError> {
        super::validate_text("Cable principal peer", Some(&peer), 256, true)?;
        self.0.peer = Some(peer);
        Ok(self)
    }
}

/// A configured Agent identity, optionally attached to a live managed Run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CableEndpoint {
    agent: String,
    operation: String,
    theater: Option<String>,
    station: String,
    run_id: Option<String>,
    mission_id: Option<String>,
    conversation_only: bool,
}

impl CableEndpoint {
    /// Whether only replies to its own Cables reach this endpoint.
    pub fn conversation_only(&self) -> bool {
        self.conversation_only
    }

    /// Constructs a validated directory endpoint.
    pub fn try_new(
        agent: String,
        operation: String,
        theater: Option<String>,
        station: String,
        run_id: Option<String>,
        mission_id: Option<String>,
    ) -> Result<Self, CableError> {
        let principal =
            CablePrincipal::try_new(agent, operation, theater, station, run_id, mission_id)?;
        Ok(Self {
            agent: principal.agent,
            operation: principal.operation,
            theater: principal.theater,
            station: principal.station,
            run_id: principal.run_id,
            mission_id: principal.mission_id,
            conversation_only: false,
        })
    }

    /// Returns the Agent identity.
    pub fn agent(&self) -> &str {
        &self.agent
    }

    /// Returns the Operation identity.
    pub fn operation(&self) -> &str {
        &self.operation
    }

    /// Returns the Theater identity, when present.
    pub fn theater(&self) -> Option<&str> {
        self.theater.as_deref()
    }

    /// Returns the station identity.
    pub fn station(&self) -> &str {
        &self.station
    }

    /// Returns the live Run identity, or `None` for offline delivery.
    pub fn run_id(&self) -> Option<&str> {
        self.run_id.as_deref()
    }

    /// Returns the active AI6 Mission identity, when present.
    pub fn mission_id(&self) -> Option<&str> {
        self.mission_id.as_deref()
    }
}
/// Builds a [`CableEndpoint`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub struct CableEndpointBuilder(CableEndpoint);

impl CableEndpoint {
    /// A builder over what [`CableEndpoint::try_new`] makes.
    pub fn try_builder(
        agent: String,
        operation: String,
        theater: Option<String>,
        station: String,
        run_id: Option<String>,
        mission_id: Option<String>,
    ) -> Result<CableEndpointBuilder, CableError> {
        Self::try_new(agent, operation, theater, station, run_id, mission_id)
            .map(CableEndpointBuilder)
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> CableEndpointBuilder {
        CableEndpointBuilder(self)
    }
}

impl CableEndpointBuilder {
    /// The finished [`CableEndpoint`].
    #[must_use]
    pub fn build(self) -> CableEndpoint {
        self.0
    }

    /// Marks this endpoint as one conversation of an assistant that acts for a person: it is
    /// never discovered and never in the audience of a Cable addressed to an Agent, a Station,
    /// a Theater, a channel or everyone; only a reply to a Cable it sent reaches it.
    pub fn conversation_only(mut self) -> Self {
        self.0.conversation_only = true;
        self
    }
}

/// One explicit permission for an Agent to send, receive or discover a scope.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CableGrant {
    agent: String,
    action: CableAction,
    target: CableTarget,
}

impl CableGrant {
    /// Constructs a grant; `*` applies to every Agent identity.
    pub fn try_new(
        agent: String,
        action: CableAction,
        target: CableTarget,
    ) -> Result<Self, CableError> {
        if agent != "*" {
            super::validate_text("Cable grant agent", Some(&agent), 256, true)?;
        }
        // Being covered is the receiving side's consent and cable.send comes from the
        // compartment, so the only grant left to name is who releases what was held.
        if target.scope() == CableScope::Compartment && action != CableAction::Release {
            return Err(CableError::new(
                "a Cable grant may name scope compartment only with action release",
            ));
        }
        Ok(Self {
            agent,
            action,
            target,
        })
    }
}

/// Explicit grants and receiver-side delivery choices; there are no implicit grants.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct CablePolicy {
    grants: Vec<CableGrant>,
    inbound: BTreeMap<String, CableInboundMode>,
}

/// Strict configuration for the daemon Cable relay.
#[derive(Debug, Clone, PartialEq, Deserialize, FromValue, Schema)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct CableConfig {
    #[serde(default)]
    #[map(default)]
    grants: Vec<CableGrantConfig>,
    #[serde(default)]
    #[map(default)]
    inbound: BTreeMap<String, CableInboundMode>,
    #[serde(default)]
    #[map(default, with = channel_members)]
    channels: BTreeMap<String, BTreeSet<String>>,
    #[serde(default = "default_max_fanout")]
    #[map(default = default_max_fanout())]
    max_fanout: usize,
    #[serde(default = "default_sender_rate")]
    #[map(default = default_sender_rate())]
    sender_rate: f64,
    #[serde(default = "default_sender_burst")]
    #[map(default = default_sender_burst())]
    sender_burst: u32,
    #[serde(default = "default_scope_rate")]
    #[map(default = default_scope_rate())]
    scope_rate: f64,
    #[serde(default = "default_scope_burst")]
    #[map(default = default_scope_burst())]
    scope_burst: u32,
    #[serde(default = "default_body_bytes")]
    #[map(default = default_body_bytes())]
    body_bytes: Limit,
    #[serde(default = "default_max_ttl")]
    #[map(default = default_max_ttl())]
    max_ttl: TimeLimit,
    #[serde(default = "default_default_ttl")]
    #[map(default = default_default_ttl())]
    default_ttl: Seconds,
    #[serde(default)]
    #[map(default)]
    cross_operation: CrossOperation,
}

// Channel membership has always collapsed repeated names.
mod channel_members {
    pub(super) use guatiao_serde::adapt::{from_value, to_value_in};

    pub(super) fn kind(alloc: guatiao::Alloc) -> guatiao::schema::KindBuilder {
        <std::collections::BTreeMap<String, Vec<String>> as guatiao::Schema>::kind(alloc)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, ToValue, FromValue, Schema)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
struct CableGrantConfig {
    agent: String,
    action: CableAction,
    scope: CableScope,
    #[serde(default)]
    name: Option<String>,
}

impl Default for CableConfig {
    fn default() -> Self {
        Self {
            grants: Vec::new(),
            inbound: BTreeMap::new(),
            channels: BTreeMap::new(),
            max_fanout: MAX_CABLE_FANOUT,
            sender_rate: DEFAULT_SENDER_RATE,
            sender_burst: DEFAULT_SENDER_BURST,
            scope_rate: DEFAULT_SCOPE_RATE,
            scope_burst: DEFAULT_SCOPE_BURST,
            body_bytes: default_body_bytes(),
            max_ttl: default_max_ttl(),
            default_ttl: default_default_ttl(),
            cross_operation: CrossOperation::default(),
        }
    }
}

impl CableConfig {
    /// Parses strict relay configuration written in `format`.
    pub fn from_text(
        format: crate::bootstrap::format::Format,
        source: &str,
    ) -> Result<Self, CableError> {
        let config: Self = crate::bootstrap::format::from_str(format, source)
            .map_err(|error| CableError::new(format!("invalid Cable config: {error}")))?;
        config.validate()?;
        Ok(config)
    }

    pub(crate) fn validate(&self) -> Result<(), CableError> {
        self.policy()?;
        if self.max_fanout == 0
            || !self.sender_rate.is_finite()
            || self.sender_rate <= 0.0
            || self.sender_burst == 0
            || !self.scope_rate.is_finite()
            || self.scope_rate <= 0.0
            || self.scope_burst == 0
            || self.default_ttl.0.is_zero()
            || !self.max_ttl.allows(self.default_ttl.0)
        {
            return Err(CableError::new(
                "Cable config limits must be positive, with default_ttl within max_ttl",
            ));
        }
        for (channel, members) in &self.channels {
            CableTarget::try_new(CableScope::Channel, Some(channel.clone()))?;
            for member in members {
                super::validate_text("Cable channel Agent", Some(member), 256, true)?;
            }
        }
        Ok(())
    }

    /// Returns the deny-by-default policy described by this configuration.
    pub fn policy(&self) -> Result<CablePolicy, CableError> {
        let grants = self
            .grants
            .iter()
            .map(|grant| {
                CableGrant::try_new(
                    grant.agent.clone(),
                    grant.action,
                    CableTarget::try_new(grant.scope, grant.name.clone())?,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        CablePolicy::try_new(grants, self.inbound.clone())
    }

    /// Returns configured custom channel membership.
    pub fn channels(&self) -> &BTreeMap<String, BTreeSet<String>> {
        &self.channels
    }

    /// Returns the configured fan-out limit.
    pub fn max_fanout(&self) -> usize {
        self.max_fanout
    }

    /// Returns the persistent sender and scope token-bucket limits.
    pub fn quota_limits(&self) -> (f64, u32, f64, u32) {
        (
            self.sender_rate,
            self.sender_burst,
            self.scope_rate,
            self.scope_burst,
        )
    }

    /// What it takes for a Cable to reach another Operation.
    pub fn cross_operation(&self) -> CrossOperation {
        self.cross_operation
    }

    /// Each setting that gives up a default check, worded for a log line.
    pub fn weakenings(&self) -> Vec<String> {
        if self.cross_operation == CrossOperation::StationGrants {
            vec!["weakening: cables.cross_operation = \"station_grants\"".to_owned()]
        } else {
            Vec::new()
        }
    }

    /// Returns the UTF-8 bytes a Cable's body may have (`body_bytes`, default 16 KiB), the
    /// longest lifetime a sender may ask for (`max_ttl`, default a day) and the lifetime of a
    /// Cable that asks for none (`default_ttl`, default 15 minutes).
    pub fn message_limits(&self) -> (Limit, TimeLimit, Seconds) {
        (self.body_bytes, self.max_ttl, self.default_ttl)
    }
}

impl CablePolicy {
    /// Creates a policy with only the supplied grants and receiver choices.
    pub fn try_new(
        grants: Vec<CableGrant>,
        inbound: BTreeMap<String, CableInboundMode>,
    ) -> Result<Self, CableError> {
        for agent in inbound.keys() {
            super::validate_text("Cable inbound Agent", Some(agent), 256, true)?;
        }
        Ok(Self { grants, inbound })
    }

    /// Whether a grant lets `agent` take `action` on `target`. A grant on an Operation also
    /// covers each Operation under it, named by `ancestors` (the target's, nearest first).
    fn allows(
        &self,
        agent: &str,
        action: CableAction,
        target: &CableTarget,
        ancestors: &[String],
    ) -> bool {
        self.grants.iter().any(|grant| {
            let covers = grant.target == *target
                || (target.scope() == CableScope::Operation
                    && grant.target.scope() == CableScope::Operation
                    && grant
                        .target
                        .name()
                        .is_some_and(|name| ancestors.iter().any(|ancestor| ancestor == name)));
            grant.action == action && covers && (grant.agent == "*" || grant.agent == agent)
        })
    }

    fn inbound_mode(&self, agent: &str) -> CableInboundMode {
        self.inbound
            .get(agent)
            .copied()
            .unwrap_or(CableInboundMode::Deliver)
    }
}

/// Metadata-only audit record; it never contains message body bytes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CableAuditRecord {
    /// Event kind, such as `cable_send` or `cable_retry`.
    pub event: &'static str,
    /// Authenticated sender Agent.
    pub agent: String,
    /// Authenticated sender Operation.
    pub operation: String,
    /// Authenticated sender Theater.
    pub theater: Option<String>,
    /// Authenticated sender station.
    pub station: String,
    /// Bound Mission identity.
    pub mission_id: Option<String>,
    /// Bound Run identity.
    pub run_id: Option<String>,
    /// Requested target scope.
    pub target_scope: CableScope,
    /// Requested target name, when present.
    pub target_name: Option<String>,
    /// Relay decision.
    pub decision: &'static str,
    /// Decision time as Unix seconds.
    pub at: f64,
    /// Accepted Cable ID, when present.
    pub cable_id: Option<String>,
    /// The person the sender acted for, when it is an assistant acting for one.
    pub on_behalf_of: Option<String>,
    /// The Liaison peer the sender stands for, when it is one.
    pub peer: Option<String>,
    /// The Operation boundary this Cable crosses, when it crosses one.
    pub crossing: Option<CableCrossing>,
}

/// One Operation boundary a Cable crosses.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CableCrossing {
    /// The Operation on the other side: the recipient's on a send, the sender's on a read.
    pub operation: String,
    /// The compartment that allowed it; `None` under [`CrossOperation::StationGrants`].
    pub compartment: Option<String>,
}

/// Recipient identity shown to an authorized Cable approver without the message body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CableHeldRecipient {
    /// Resolved Agent identity.
    pub agent: String,
    /// Run the Cable was addressed to, if one was active at send time.
    pub run_id: Option<String>,
}

/// Metadata for a held Cable visible to an Agent with a matching release grant.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct CableHeldDelivery {
    /// Relay-generated Cable identity.
    pub cable_id: String,
    /// Authenticated sender Agent.
    pub from_agent: String,
    /// Original explicit audience.
    pub target: CableTarget,
    /// Recipients still held for approval.
    pub recipients: Vec<CableHeldRecipient>,
    /// Expiration time as Unix seconds.
    pub expires_at: f64,
}

/// Outcome of releasing one held Cable to its still-authorized recipients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CableRelease {
    /// Recipients moved to delivered.
    pub delivered: usize,
    /// Recipients whose receive grant was revoked before release.
    pub refused: usize,
}

/// Explicit send request; authenticated sender identity is never included.
#[derive(Clone)]
#[non_exhaustive]
pub struct CableSendRequest {
    target: CableTarget,
    body: String,
    idempotency_key: String,
    /// Seconds; `None` takes the relay's default lifetime.
    ttl: Option<f64>,
    conversation_id: Option<String>,
    reply_to: Option<String>,
    /// For a reply to a Cable sent for a person: only the Run that sent it.
    to_run: Option<String>,
    /// Narrows a compartment Cable to one Operation it covers.
    operation: Option<String>,
    /// The Run the thread is bound to.
    affinity: Option<String>,
}

impl fmt::Debug for CableSendRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CableSendRequest")
            .field("target", &self.target)
            .field("body", &"[redacted]")
            .field("idempotency_key", &self.idempotency_key)
            .field("ttl", &self.ttl)
            .field("conversation_id", &self.conversation_id)
            .field("reply_to", &self.reply_to)
            .field("to_run", &self.to_run)
            .finish()
    }
}

/// Agent-facing view of one delivered Cable; recipient lists and retry keys are omitted.
#[derive(Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct CableDelivery {
    /// Relay-generated Cable identity.
    pub cable_id: String,
    /// Authenticated sender Agent.
    pub from_agent: String,
    /// Authenticated sender Operation.
    pub from_operation: String,
    /// Authenticated sender Theater, when present.
    pub from_theater: Option<String>,
    /// Authenticated sender Station.
    pub from_station: String,
    /// AI6 Mission identity, when present.
    pub mission_id: Option<String>,
    /// Run identity, when present.
    pub run_id: Option<String>,
    /// Explicit audience from the accepted Cable.
    pub target: CableTarget,
    /// Message body; treat as untrusted input.
    pub body: String,
    /// Conversation identity, when present.
    pub conversation_id: Option<String>,
    /// Parent Cable identity, when this is a reply.
    pub reply_to: Option<String>,
    /// The person an assistant sent this Cable for, when it acted for one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<String>,
    /// The proven key of the Liaison peer that sent it, when an agent outside AI6 did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
    /// How the sender is shown: `<from_agent> for <on_behalf_of>`, when sent for a person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_as: Option<String>,
    /// Creation time as Unix seconds.
    pub created_at: f64,
    /// Expiration time as Unix seconds.
    pub expires_at: f64,
    /// This Agent's delivery state.
    pub state: CableState,
}

impl fmt::Debug for CableDelivery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CableDelivery")
            .field("cable_id", &self.cable_id)
            .field("from_agent", &self.from_agent)
            .field("from_operation", &self.from_operation)
            .field("from_theater", &self.from_theater)
            .field("from_station", &self.from_station)
            .field("mission_id", &self.mission_id)
            .field("run_id", &self.run_id)
            .field("target", &self.target)
            .field("body", &"[redacted]")
            .field("conversation_id", &self.conversation_id)
            .field("reply_to", &self.reply_to)
            .field("on_behalf_of", &self.on_behalf_of)
            .field("peer", &self.peer)
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .field("state", &self.state)
            .finish()
    }
}

impl CableSendRequest {
    /// Creates a request with the relay's default lifetime.
    pub fn new(target: CableTarget, body: String, idempotency_key: String) -> Self {
        Self {
            target,
            body,
            idempotency_key,
            ttl: None,
            conversation_id: None,
            reply_to: None,
            to_run: None,
            operation: None,
            affinity: None,
        }
    }

    /// Binds the Cable to the Run its thread is with: only that Run reads it,
    /// or, once that Run has ended, the next Run of the Agent opened after it ended.
    #[must_use]
    pub fn affinity(mut self, run: impl Into<String>) -> Self {
        self.affinity = Some(run.into());
        self
    }

    /// Narrows a compartment Cable to one Operation it covers.
    #[must_use]
    pub fn operation(mut self, operation: impl Into<String>) -> Self {
        self.operation = Some(operation.into());
        self
    }

    /// Sets a requested lifetime in seconds, validated when the relay accepts the request.
    pub fn ttl(mut self, ttl: f64) -> Self {
        self.ttl = Some(ttl);
        self
    }

    /// Groups this request with a Cable conversation.
    pub fn conversation(mut self, conversation_id: impl Into<String>) -> Self {
        self.conversation_id = Some(conversation_id.into());
        self
    }

    /// Marks this request as a reply to an existing Cable.
    pub fn reply_to(mut self, cable_id: impl Into<String>) -> Self {
        self.reply_to = Some(cable_id.into());
        self
    }
}

type EndpointSource = dyn Fn() -> Vec<CableEndpoint> + Send + Sync;
type LineageSource = dyn Fn(&str) -> Vec<String> + Send + Sync;
type ResidentSource = dyn Fn(&CableTarget) -> Vec<CableEndpoint> + Send + Sync;
type AuditSink = dyn Fn(&CableAuditRecord) + Send + Sync;
type DurableAudit = dyn Fn(&CableAuditRecord) -> Result<(), String> + Send + Sync;
type EndpointKey = (String, String, Option<String>, Option<String>);

#[derive(Clone)]
struct Tuning {
    channels: BTreeMap<String, BTreeSet<String>>,
    max_fanout: usize,
    sender_rate: f64,
    sender_burst: u32,
    scope_rate: f64,
    scope_burst: u32,
    body_bytes: Limit,
    max_ttl: TimeLimit,
    default_ttl: Seconds,
    cross_operation: CrossOperation,
}

/// Authorizes sends and receives, snapshots broadcast audiences and stores accepted Cables.
pub struct CableRelay {
    registry: Arc<dyn RegistryBackend>,
    policy: RwLock<CablePolicy>,
    endpoints: Arc<EndpointSource>,
    lineage: Arc<LineageSource>,
    residents: Option<Arc<ResidentSource>>,
    tuning: RwLock<Arc<Tuning>>,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    audit: Option<Arc<AuditSink>>,
    durable_audit: Option<Arc<DurableAudit>>,
    live_endpoints: Mutex<BTreeMap<EndpointKey, CableEndpoint>>,
    compartments: OnceLock<Arc<dyn CableCompartments>>,
}

impl CableRelay {
    /// The limits of the Registry the relay stores Cables in.
    pub fn limits(&self) -> Arc<crate::directorates::registry::limits::RegistryLimits> {
        self.registry.limits()
    }

    /// Creates a relay over the file Registry and an authoritative Agent directory.
    pub fn new(
        registry: Arc<dyn RegistryBackend>,
        policy: CablePolicy,
        endpoints: impl Fn() -> Vec<CableEndpoint> + Send + Sync + 'static,
        channels: BTreeMap<String, BTreeSet<String>>,
    ) -> Self {
        Self {
            registry,
            policy: RwLock::new(policy),
            endpoints: Arc::new(endpoints),
            lineage: Arc::new(|_: &str| Vec::new()),
            residents: None,
            tuning: RwLock::new(Arc::new(Tuning {
                channels,
                max_fanout: MAX_CABLE_FANOUT,
                sender_rate: DEFAULT_SENDER_RATE,
                sender_burst: DEFAULT_SENDER_BURST,
                scope_rate: DEFAULT_SCOPE_RATE,
                scope_burst: DEFAULT_SCOPE_BURST,
                body_bytes: default_body_bytes(),
                max_ttl: default_max_ttl(),
                default_ttl: default_default_ttl(),
                cross_operation: CrossOperation::default(),
            })),
            now: Arc::new(system_time),
            audit: None,
            durable_audit: None,
            live_endpoints: Mutex::new(BTreeMap::new()),
            compartments: OnceLock::new(),
        }
    }

    /// What it takes for a Cable to reach another Operation.
    pub fn cross_operation(&self) -> CrossOperation {
        self.tuning().cross_operation
    }

    /// Gives the relay what compartments are asked of; until then none grants anything. It is
    /// set once, after the Station that answers has been built around this relay.
    pub fn set_compartments(&self, compartments: Arc<dyn CableCompartments>) {
        let _ = self.compartments.set(compartments);
    }

    /// Whether `policy` lets `agent` take `action` on `target`, a grant on an Operation
    /// covering the Operations under it.
    fn allows(
        &self,
        policy: &CablePolicy,
        agent: &str,
        action: CableAction,
        target: &CableTarget,
    ) -> bool {
        let ancestors = match (target.scope(), target.name()) {
            (CableScope::Operation, Some(operation)) => (self.lineage)(operation),
            _ => Vec::new(),
        };
        if policy.allows(agent, action, target, &ancestors) {
            return true;
        }
        // A grant naming a Liaison peer covers the addressees it serves.
        target.scope() == CableScope::Agent
            && target
                .name()
                .and_then(liaison_peer)
                .is_some_and(|(peer, addressee)| {
                    addressee.is_some()
                        && CableTarget::try_new(
                            CableScope::Agent,
                            Some(format!("{LIAISON_PREFIX}{peer}")),
                        )
                        .is_ok_and(|peer| policy.allows(agent, action, &peer, &[]))
                })
    }

    /// The UTF-8 bytes a Cable's body may have, as the `cables` record says.
    pub fn body_bytes(&self) -> Limit {
        self.tuning().body_bytes
    }

    /// What is granted now; `None` when it cannot be read, which refuses whatever asked.
    fn compartments_now(&self) -> Option<CompiledCompartments> {
        match self.compartments.get() {
            Some(compartments) => compartments.current().ok(),
            None => Some(CompiledCompartments::default()),
        }
    }

    /// `agent` of `operation` on `mission` as compartments ask about it, at its clearance now.
    fn field_principal(
        &self,
        agent: &str,
        operation: &str,
        mission: Option<&str>,
    ) -> Option<FieldPrincipal> {
        let clearance = self.compartments.get()?.clearance(agent, operation)?;
        Some(FieldPrincipal::new(
            agent,
            operation,
            mission.map(str::to_owned),
            clearance,
        ))
    }

    /// The compartment that lets a Cable go from one side to the other: the sender holding
    /// `cable.send` on the recipient, or, for a reply, the recipient holding it on the sender,
    /// whose Cable opened the conversation. With `only`, that compartment alone counts.
    fn crossing_allowed(
        &self,
        compiled: &CompiledCompartments,
        sender: (&str, &str, Option<&str>),
        recipient: (&str, &str, Option<&str>),
        replying: bool,
        only: Option<&str>,
    ) -> Option<String> {
        let ask = |from: (&str, &str, Option<&str>), to: (&str, &str, Option<&str>)| {
            let principal = self.field_principal(from.0, from.1, from.2)?;
            let resource = match to.2 {
                Some(mission) => CompartmentResource::Mission {
                    id: mission.to_owned(),
                    operation: to.1.to_owned(),
                },
                None => CompartmentResource::Operation(to.1.to_owned()),
            };
            match only {
                Some(id) => compiled
                    .field_allows_in(id, &principal, CompartmentAction::CableSend, &resource)
                    .then(|| id.to_owned()),
                None => compiled
                    .field_allows(&principal, CompartmentAction::CableSend, &resource)
                    .map(str::to_owned),
            }
        };
        ask(sender, recipient).or_else(|| {
            if replying {
                ask(recipient, sender)
            } else {
                None
            }
        })
    }

    /// Whether `cable` truly replies to one `agent` of `operation` sent to its sender, which is
    /// what lets a reply lean on the grant that opened the conversation.
    fn replies_to(
        &self,
        reply_to: Option<&str>,
        sender: &str,
        agent: &str,
        operation: &str,
    ) -> bool {
        let Some(id) = reply_to else {
            return false;
        };
        self.registry
            .get_cable(id)
            .ok()
            .flatten()
            .is_some_and(|original| {
                original.sender_agent() == agent
                    && original.sender_operation() == operation
                    && original
                        .recipients()
                        .iter()
                        .any(|recipient| recipient.agent() == sender)
            })
    }

    /// Whether `cable`, sent across an Operation, may still reach `principal`: the grant that let
    /// it go is asked again. `None` when what is granted cannot be read; the compartment that
    /// allows it otherwise.
    fn delivery_allowed(
        &self,
        cable: &Cable,
        principal: &CablePrincipal,
    ) -> Option<Result<Option<String>, ()>> {
        let crosses = cable.sender_operation() != principal.operation;
        let in_compartment = cable.target().scope() == CableScope::Compartment;
        if !crosses && !in_compartment {
            return Some(Ok(None));
        }
        if !in_compartment && self.tuning().cross_operation == CrossOperation::StationGrants {
            return Some(Ok(None));
        }
        let compiled = self.compartments_now()?;
        let replying = self.replies_to(
            cable.reply_to(),
            cable.sender_agent(),
            &principal.agent,
            &principal.operation,
        );
        let allowed = self.crossing_allowed(
            &compiled,
            (
                cable.sender_agent(),
                cable.sender_operation(),
                cable.mission_id(),
            ),
            (
                &principal.agent,
                &principal.operation,
                principal.mission_id.as_deref(),
            ),
            replying,
            in_compartment.then(|| cable.target().name().unwrap_or_default()),
        );
        Some(allowed.map(Some).ok_or(()))
    }

    /// Writes that `principal` read `cable` from another Operation. A compartment Cable from its
    /// own Operation crosses nothing and is not written.
    fn audit_crossing_read(
        &self,
        principal: &CablePrincipal,
        cable: &Cable,
        compartment: Option<String>,
    ) -> Result<(), CableRelayError> {
        if cable.sender_operation() == principal.operation {
            return Ok(());
        }
        let mut record = self.audit_record(
            "cable_read",
            principal,
            cable.target(),
            "accepted",
            Some(cable),
        );
        record.crossing = Some(CableCrossing {
            operation: cable.sender_operation().to_owned(),
            compartment,
        });
        self.write_durably(&record)
    }

    fn write_durably(&self, record: &CableAuditRecord) -> Result<(), CableRelayError> {
        match &self.durable_audit {
            Some(write) if write(record).is_ok() => Ok(()),
            _ => Err(CableRelayError::Unavailable),
        }
    }

    /// The relay's limits and channels as the `cables` record sets them now.
    fn tuning(&self) -> Arc<Tuning> {
        self.tuning
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn retune(&self, change: impl FnOnce(&mut Tuning)) {
        let mut guard = self.tuning.write().unwrap_or_else(PoisonError::into_inner);
        let mut next = (**guard).clone();
        change(&mut next);
        *guard = Arc::new(next);
    }

    /// Makes the relay follow `config`: its grants, receive choices, channels, fan-out, rates,
    /// message limits and cross-Operation rule, for the sends and deliveries that follow.
    ///
    /// # Errors
    ///
    /// When `config` holds a policy or a limit the relay refuses; nothing changes.
    pub fn apply_config(&self, config: &CableConfig) -> Result<(), CableError> {
        let policy = config.policy()?;
        let (sender_rate, sender_burst, scope_rate, scope_burst) = config.quota_limits();
        let (body_bytes, max_ttl, default_ttl) = config.message_limits();
        if config.max_fanout() == 0
            || !sender_rate.is_finite()
            || sender_rate <= 0.0
            || sender_burst == 0
            || !scope_rate.is_finite()
            || scope_rate <= 0.0
            || scope_burst == 0
        {
            return Err(CableError::new("Cable relay limits must be positive"));
        }
        if default_ttl.0.is_zero() || !max_ttl.allows(default_ttl.0) {
            return Err(CableError::new(
                "a Cable's default lifetime must be positive and within its maximum",
            ));
        }
        *self.policy.write().unwrap_or_else(PoisonError::into_inner) = policy;
        self.retune(|tuning| {
            *tuning = Tuning {
                channels: config.channels().clone(),
                max_fanout: config.max_fanout(),
                sender_rate,
                sender_burst,
                scope_rate,
                scope_burst,
                body_bytes,
                max_ttl,
                default_ttl,
                cross_operation: config.cross_operation(),
            };
        });
        Ok(())
    }

    /// Replaces relay policy; new send and delivery checks use the updated rules.
    pub fn update_policy(&self, policy: CablePolicy) -> Result<(), CableRelayError> {
        *self
            .policy
            .write()
            .map_err(|_| CableRelayError::RegistryUnavailable)? = policy;
        Ok(())
    }

    /// Publishes one trusted, currently managed Agent Run.
    pub fn register_endpoint(&self, endpoint: CableEndpoint) -> Result<(), CableRelayError> {
        let key = endpoint_key(&endpoint);
        self.live_endpoints
            .lock()
            .map_err(|_| CableRelayError::RegistryUnavailable)?
            .insert(key, endpoint);
        Ok(())
    }

    /// Removes one managed Run without changing the configured Agent directory.
    pub fn unregister_endpoint(&self, endpoint: &CableEndpoint) -> Result<(), CableRelayError> {
        self.live_endpoints
            .lock()
            .map_err(|_| CableRelayError::RegistryUnavailable)?
            .remove(&endpoint_key(endpoint));
        Ok(())
    }

    /// Lists peers discoverable by a principal within its own Station.
    pub fn discover(
        &self,
        principal: &CablePrincipal,
    ) -> Result<Vec<CableEndpoint>, CableRelayError> {
        let station = CableTarget::try_new(CableScope::Station, Some(principal.station.clone()))
            .map_err(|_| CableRelayError::InvalidRequest)?;
        let policy = self
            .policy
            .read()
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        if !self.allows(&policy, &principal.agent, CableAction::Discover, &station) {
            return Ok(Vec::new());
        }
        let mut visible = self
            .all_endpoints()?
            .into_iter()
            .filter(|endpoint| {
                endpoint.agent != principal.agent
                    && !endpoint.conversation_only
                    && endpoint.station == principal.station
                    && (endpoint.operation == principal.operation
                        || self.tuning().cross_operation == CrossOperation::StationGrants)
                    && self.allows(&policy, &endpoint.agent, CableAction::Receive, &station)
            })
            .collect::<Vec<_>>();
        visible.sort_by(|left, right| {
            left.agent
                .cmp(&right.agent)
                .then_with(|| left.run_id.cmp(&right.run_id))
        });
        Ok(visible)
    }

    /// The live Agents `principal` reaches with `cable.send` through a compartment: who they are
    /// and in what Operation and Mission, never where they run.
    pub fn discover_through_compartments(
        &self,
        principal: &CablePrincipal,
    ) -> Result<Vec<CablePeer>, CableRelayError> {
        let Some(compiled) = self.compartments_now() else {
            return Err(CableRelayError::RegistryUnavailable);
        };
        let Some(sender) = self.field_principal(
            &principal.agent,
            &principal.operation,
            principal.mission_id.as_deref(),
        ) else {
            return Ok(Vec::new());
        };
        let mut peers = Vec::new();
        for endpoint in self.all_endpoints()? {
            if endpoint.conversation_only || endpoint.run_id == principal.run_id {
                continue;
            }
            let resource = endpoint_resource(&endpoint);
            if let Some(compartment) =
                compiled.field_allows(&sender, CompartmentAction::CableSend, &resource)
            {
                peers.push(CablePeer {
                    agent: endpoint.agent,
                    operation: endpoint.operation,
                    mission_id: endpoint.mission_id,
                    compartment: compartment.to_owned(),
                });
            }
        }
        peers.sort_by(|left, right| {
            (&left.agent, &left.operation, &left.mission_id).cmp(&(
                &right.agent,
                &right.operation,
                &right.mission_id,
            ))
        });
        Ok(peers)
    }

    /// Applies current receive policy, marks accepted queued items delivered and reads an inbox.
    pub fn inbox(
        &self,
        principal: &CablePrincipal,
        limit: usize,
    ) -> Result<Vec<CableDelivery>, CableRelayError> {
        self.read_inbox(principal, None, limit, None)
    }

    /// As [`inbox`](Self::inbox), but only for what is newly queued, and `permit` is asked once,
    /// before the first of it is delivered: when it says no, nothing is delivered and what waits
    /// stays queued. What was delivered before is not returned again. A brief takes the Cables
    /// that waited for its Agent's next Run this way.
    pub fn deliver_new(
        &self,
        principal: &CablePrincipal,
        limit: usize,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<CableDelivery>, CableRelayError> {
        self.read_inbox(principal, None, limit, Some(permit))
    }

    /// Delivers what is newly queued for a Run that is between turns, so that it can be woken
    /// by it: at most `wakes_per_hour` wakes an hour for the Agent, counted across Stations and
    /// against the Agent's Cable quota, none when it is `0`. Grants and compartments are asked
    /// again, as for any delivery; a wake the quota refuses leaves the Cables queued, for the
    /// Run's own `read_cables`.
    pub fn wake(
        &self,
        principal: &CablePrincipal,
        limit: usize,
        wakes_per_hour: u32,
    ) -> Result<Vec<CableDelivery>, CableRelayError> {
        if wakes_per_hour == 0 {
            return Ok(Vec::new());
        }
        let now = (self.now)();
        let (agent_scope, wakes) = (
            format!("scope:agent:{}", principal.agent),
            format!("wake:{}", principal.agent),
        );
        let mut permit = || {
            let buckets = [
                (
                    wakes.as_str(),
                    f64::from(wakes_per_hour) / 3600.0,
                    wakes_per_hour,
                ),
                (
                    agent_scope.as_str(),
                    self.tuning().scope_rate,
                    self.tuning().scope_burst,
                ),
            ];
            self.registry.take_quotas(&buckets, now).unwrap_or(false)
        };
        self.read_inbox(principal, None, limit, Some(&mut permit))
    }

    /// As [`inbox`](Self::inbox), for the Cables sent in `operation` only: the others are left
    /// as they are, neither delivered nor counted against `limit`.
    pub fn inbox_from(
        &self,
        principal: &CablePrincipal,
        operation: &str,
        limit: usize,
    ) -> Result<Vec<CableDelivery>, CableRelayError> {
        self.read_inbox(principal, Some(operation), limit, None)
    }

    fn read_inbox(
        &self,
        principal: &CablePrincipal,
        operation: Option<&str>,
        limit: usize,
        mut permit: Option<&mut dyn FnMut() -> bool>,
    ) -> Result<Vec<CableDelivery>, CableRelayError> {
        let mut permitted = None;
        let now = (self.now)();
        if !now.is_finite() || now <= 0.0 {
            return Err(CableRelayError::RegistryUnavailable);
        }
        let policy = self
            .policy
            .read()
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        let queued = self
            .registry
            .cable_inbox(
                &principal.agent,
                principal.run_id.as_deref(),
                if operation.is_some() {
                    self.registry.limits().cables.page.or_max()
                } else {
                    limit
                },
                Some(now),
            )
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        let mut deliveries = Vec::with_capacity(queued.len().min(limit));
        for listed in queued {
            if deliveries.len() >= limit {
                break;
            }
            let Some(cable) = self
                .registry
                .get_cable(listed.id())
                .map_err(|_| CableRelayError::RegistryUnavailable)?
            else {
                continue;
            };
            if operation.is_some_and(|operation| cable.sender_operation() != operation) {
                continue;
            }
            let Some(recipient) = recipient_for(&cable, principal) else {
                continue;
            };
            if !self.bound_to(&cable, principal) {
                continue;
            }
            let in_compartment = cable.target().scope() == CableScope::Compartment;
            // What was granted when the Cable went is asked again now. Unreadable, it stays
            // where it is; a grant that is gone refuses it.
            let Some(crossing) = self.delivery_allowed(&cable, principal) else {
                continue;
            };
            if recipient.state() == CableState::Queued {
                let receiver_target = receiver_target(&cable, principal)?;
                if crossing.is_err()
                    || (!in_compartment
                        && !self.allows(
                            &policy,
                            &principal.agent,
                            CableAction::Receive,
                            &receiver_target,
                        ))
                {
                    self.set_delivery_state(&cable, recipient, CableState::Refused, now)?;
                    self.record_event(
                        "cable_delivery",
                        principal,
                        cable.target(),
                        "refused",
                        Some(&cable),
                    );
                    continue;
                }
                let state = match policy.inbound_mode(&principal.agent) {
                    CableInboundMode::Deliver => CableState::Delivered,
                    CableInboundMode::Hold => CableState::Held,
                    CableInboundMode::Refuse => CableState::Refused,
                };
                if state == CableState::Delivered
                    && let Some(permit) = permit.as_deref_mut()
                    && !*permitted.get_or_insert_with(permit)
                {
                    break;
                }
                // Nothing is delivered across an Operation that the log does not hold first.
                if state == CableState::Delivered
                    && self
                        .audit_crossing_read(principal, &cable, crossing.clone().unwrap_or(None))
                        .is_err()
                {
                    continue;
                }
                // A peer's Cable to the Agent as a whole belongs, once taken, to the Run that
                // took it: its thread follows that Run.
                let taken_by = (cable.peer().is_some() && recipient.run_id().is_none())
                    .then_some(principal.run_id.as_deref())
                    .flatten();
                let Some(updated) = self
                    .registry
                    .update_cable_delivery(
                        cable.id(),
                        recipient.agent(),
                        recipient.run_id(),
                        state,
                        taken_by,
                        Some(now),
                    )
                    .map_err(|_| CableRelayError::Unavailable)?
                else {
                    continue;
                };
                if state != CableState::Delivered {
                    self.record_event(
                        "cable_delivery",
                        principal,
                        cable.target(),
                        "held_or_refused",
                        Some(&updated),
                    );
                    continue;
                }
                let Some(recipient) = recipient_for(&updated, principal) else {
                    continue;
                };
                deliveries.push(delivery_view(&updated, recipient));
                self.record_event(
                    "cable_delivery",
                    principal,
                    cable.target(),
                    "delivered",
                    Some(&updated),
                );
            } else if permit.is_none()
                && recipient.state() == CableState::Delivered
                && crossing.is_ok()
            {
                deliveries.push(delivery_view(&cable, recipient));
            }
        }
        Ok(deliveries)
    }

    /// Lists held Cable metadata covered by the caller's explicit release grants.
    pub fn held(
        &self,
        principal: &CablePrincipal,
        limit: usize,
    ) -> Result<Vec<CableHeldDelivery>, CableRelayError> {
        if limit == 0 || !self.registry.limits().cables.page.allows(limit) {
            return Err(CableRelayError::InvalidRequest);
        }
        let now = (self.now)();
        if !now.is_finite() || now <= 0.0 {
            return Err(CableRelayError::RegistryUnavailable);
        }
        let policy = self
            .policy
            .read()
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        let cables = self
            .registry
            .held_cables(self.registry.limits().cables.page.or_max(), Some(now))
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        let mut held = Vec::new();
        for cable in cables {
            if !self.allows(
                &policy,
                &principal.agent,
                CableAction::Release,
                cable.target(),
            ) {
                continue;
            }
            let recipients = cable
                .recipients()
                .iter()
                .filter(|recipient| recipient.state() == CableState::Held)
                .map(|recipient| CableHeldRecipient {
                    agent: recipient.agent().to_owned(),
                    run_id: recipient.run_id().map(str::to_owned),
                })
                .collect::<Vec<_>>();
            if !recipients.is_empty() {
                held.push(CableHeldDelivery {
                    cable_id: cable.id().to_owned(),
                    from_agent: cable.sender_agent().to_owned(),
                    target: cable.target().clone(),
                    recipients,
                    expires_at: cable.expires_at(),
                });
            }
            if held.len() == limit {
                break;
            }
        }
        Ok(held)
    }

    /// Releases held recipients covered by the caller's grant and current receive policy.
    pub fn release(
        &self,
        principal: &CablePrincipal,
        cable_id: &str,
    ) -> Result<CableRelease, CableRelayError> {
        let cable = self
            .registry
            .get_cable(cable_id)
            .map_err(|_| CableRelayError::Unavailable)?
            .ok_or(CableRelayError::Unavailable)?;
        let policy = self
            .policy
            .read()
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        if !self.allows(
            &policy,
            &principal.agent,
            CableAction::Release,
            cable.target(),
        ) {
            return Err(CableRelayError::Unavailable);
        }
        let now = (self.now)();
        if !now.is_finite() || now <= 0.0 {
            return Err(CableRelayError::RegistryUnavailable);
        }
        let held = cable
            .recipients()
            .iter()
            .filter(|recipient| recipient.state() == CableState::Held)
            .cloned()
            .collect::<Vec<_>>();
        if held.is_empty() {
            return Err(CableRelayError::Unavailable);
        }
        if cable.expires_at() <= now {
            for recipient in held {
                self.set_delivery_state(&cable, &recipient, CableState::Expired, now)?;
            }
            return Err(CableRelayError::Unavailable);
        }
        let endpoints = self.all_endpoints()?;
        let mut result = CableRelease {
            delivered: 0,
            refused: 0,
        };
        for recipient in held {
            let endpoint = endpoints.iter().find(|endpoint| {
                endpoint.agent == recipient.agent()
                    && recipient
                        .run_id()
                        .is_none_or(|run| endpoint.run_id.as_deref() == Some(run))
            });
            let receive_target =
                endpoint.and_then(|endpoint| receiver_target_for_endpoint(&cable, endpoint).ok());
            let grants_receive = receive_target.is_some_and(|target| {
                cable.target().scope() == CableScope::Compartment
                    || self.allows(&policy, recipient.agent(), CableAction::Receive, &target)
            });
            let held_by = endpoint.map(|endpoint| CablePrincipal {
                agent: endpoint.agent.clone(),
                operation: endpoint.operation.clone(),
                theater: endpoint.theater.clone(),
                station: endpoint.station.clone(),
                run_id: endpoint.run_id.clone(),
                mission_id: endpoint.mission_id.clone(),
                on_behalf_of: None,
                peer: None,
            });
            let crossing = held_by
                .as_ref()
                .map(|held_by| self.delivery_allowed(&cable, held_by));
            // What is granted cannot be read: it stays held for a later release.
            if matches!(crossing, Some(None)) {
                continue;
            }
            let next_state = match (grants_receive, crossing, held_by) {
                (true, Some(Some(Ok(compartment))), Some(held_by)) => {
                    // Nothing is delivered across an Operation that the log does not hold first.
                    if self
                        .audit_crossing_read(&held_by, &cable, compartment)
                        .is_err()
                    {
                        continue;
                    }
                    CableState::Delivered
                }
                _ => CableState::Refused,
            };
            if self
                .set_delivery_state(&cable, &recipient, next_state, now)?
                .is_some()
            {
                match next_state {
                    CableState::Delivered => result.delivered += 1,
                    CableState::Refused => result.refused += 1,
                    _ => unreachable!("release chooses only delivered or refused"),
                }
            }
        }
        self.record_event(
            "cable_release",
            principal,
            cable.target(),
            if result.delivered > 0 {
                "released"
            } else {
                "refused"
            },
            Some(&cable),
        );
        Ok(result)
    }

    /// Acknowledges a delivered Cable addressed to the calling managed Run.
    pub fn acknowledge(
        &self,
        principal: &CablePrincipal,
        cable_id: &str,
    ) -> Result<(), CableRelayError> {
        let cable = self
            .registry
            .get_cable(cable_id)
            .map_err(|_| CableRelayError::Unavailable)?
            .ok_or(CableRelayError::Unavailable)?;
        let recipient = recipient_for(&cable, principal).ok_or(CableRelayError::Unavailable)?;
        if recipient.state() == CableState::Acked {
            return Ok(());
        }
        if recipient.state() != CableState::Delivered {
            return Err(CableRelayError::Unavailable);
        }
        let now = (self.now)();
        if !now.is_finite() || now <= 0.0 {
            return Err(CableRelayError::RegistryUnavailable);
        }
        if cable.expires_at() <= now {
            self.set_delivery_state(&cable, recipient, CableState::Expired, now)?;
            return Err(CableRelayError::Unavailable);
        }
        let updated = self
            .set_delivery_state(&cable, recipient, CableState::Acked, now)?
            .ok_or(CableRelayError::Unavailable)?;
        self.record_event(
            "cable_ack",
            principal,
            cable.target(),
            "accepted",
            Some(&updated),
        );
        Ok(())
    }

    /// Takes back a Cable `principal` sent while none of its recipients has had it: every
    /// recipient still queued or held becomes withdrawn.
    ///
    /// # Errors
    ///
    /// [`CableRelayError::Unavailable`] when it is not this sender's Cable, or a recipient has
    /// already had it.
    pub fn withdraw(
        &self,
        principal: &CablePrincipal,
        cable_id: &str,
    ) -> Result<Cable, CableRelayError> {
        let cable = self
            .registry
            .get_cable(cable_id)
            .map_err(|_| CableRelayError::RegistryUnavailable)?
            .ok_or(CableRelayError::Unavailable)?;
        if cable.sender_agent() != principal.agent || cable.run_id() != principal.run_id.as_deref()
        {
            return Err(CableRelayError::Unavailable);
        }
        if cable
            .recipients()
            .iter()
            .any(|recipient| matches!(recipient.state(), CableState::Delivered | CableState::Acked))
        {
            return Err(CableRelayError::Unavailable);
        }
        let now = (self.now)();
        if !now.is_finite() || now <= 0.0 {
            return Err(CableRelayError::RegistryUnavailable);
        }
        let mut current = cable.clone();
        for recipient in cable.recipients() {
            if matches!(recipient.state(), CableState::Queued | CableState::Held)
                && let Some(updated) =
                    self.set_delivery_state(&current, recipient, CableState::Withdrawn, now)?
            {
                current = updated;
            }
        }
        self.record_event(
            "cable_withdraw",
            principal,
            cable.target(),
            "accepted",
            Some(&current),
        );
        Ok(current)
    }

    /// Replies to a delivered Cable; sender and reply threading come from the stored record.
    pub fn reply(
        &self,
        principal: &CablePrincipal,
        cable_id: &str,
        body: String,
        idempotency_key: String,
    ) -> Result<Cable, CableRelayError> {
        let original = self
            .registry
            .get_cable(cable_id)
            .map_err(|_| CableRelayError::Unavailable)?
            .ok_or(CableRelayError::Unavailable)?;
        let recipient = recipient_for(&original, principal).ok_or(CableRelayError::Unavailable)?;
        if !matches!(recipient.state(), CableState::Delivered | CableState::Acked)
            || original.expires_at() <= (self.now)()
        {
            return Err(CableRelayError::Unavailable);
        }
        // A reply to a compartment Cable stays in that compartment, on the grant that opened it.
        let target = if original.target().scope() == CableScope::Compartment {
            original.target().clone()
        } else {
            CableTarget::try_new(CableScope::Agent, Some(original.sender_agent().to_owned()))
                .map_err(|_| CableRelayError::InvalidRequest)?
        };
        let mut request =
            CableSendRequest::new(target, body, idempotency_key).reply_to(original.id());
        request.conversation_id = Some(
            original
                .conversation_id()
                .map(str::to_owned)
                .unwrap_or_else(|| original.id().to_owned()),
        );
        // A Cable sent for a person came from one conversation of a shared assistant Agent;
        // its reply goes back to that conversation alone, not to the Agent's others. So does a
        // reply to a Liaison peer's Cable, to the thread that sent it.
        if original.on_behalf_of().is_some() || original.peer().is_some() {
            request.to_run = Some(
                original
                    .run_id()
                    .ok_or(CableRelayError::Unavailable)?
                    .to_owned(),
            );
        } else if original.target().scope() == CableScope::Compartment {
            request.to_run = original.run_id().map(str::to_owned);
        }
        self.send(principal, request)
    }

    fn set_delivery_state(
        &self,
        cable: &Cable,
        recipient: &CableRecipient,
        state: CableState,
        now: f64,
    ) -> Result<Option<Cable>, CableRelayError> {
        self.registry
            .update_cable_delivery(
                cable.id(),
                recipient.agent(),
                recipient.run_id(),
                state,
                None,
                Some(now),
            )
            .map_err(|_| CableRelayError::Unavailable)
    }

    /// Whether `principal`'s Run may read `cable` as its thread binds it: the bound Run
    /// itself, or, once that one has ended, a Run of the Agent opened after it ended. A bound
    /// Run the Registry does not know as ended keeps it.
    fn bound_to(&self, cable: &Cable, principal: &CablePrincipal) -> bool {
        let Some(bound) = cable.affinity() else {
            return true;
        };
        let Some(run) = principal.run_id.as_deref() else {
            return false;
        };
        if run == bound {
            return true;
        }
        let Ok(records) = self.registry.runs() else {
            return false;
        };
        let of = |provider: &str| {
            records
                .iter()
                .find(|record| record.provider_id.as_deref() == Some(provider))
        };
        let ended = of(bound)
            .filter(|record| record.status.is_closed())
            .and_then(|record| record.closed_at);
        let opened = of(run).and_then(|record| record.opened_at);
        matches!((ended, opened), (Some(ended), Some(opened)) if opened > ended)
    }

    /// The lifetime `request` asks for, else the relay's default, in seconds.
    fn ttl_of(&self, request: &CableSendRequest) -> f64 {
        request
            .ttl
            .unwrap_or(self.tuning().default_ttl.0.as_secs_f64())
    }

    /// Authorizes, expands and persists one Cable without accepting caller-selected identity.
    pub fn send(
        &self,
        principal: &CablePrincipal,
        request: CableSendRequest,
    ) -> Result<Cable, CableRelayError> {
        if let Some(mission) = principal.mission_id.as_deref()
            && super::super::trials::marked(self.registry.as_ref(), mission)
                .map_err(|_| CableRelayError::RegistryUnavailable)?
        {
            return Err(CableRelayError::Unavailable);
        }
        let ttl = self.ttl_of(&request);
        if !ttl.is_finite() || ttl <= 0.0 || !self.tuning().max_ttl.allows_secs(ttl) {
            return Err(CableRelayError::InvalidRequest);
        }
        if principal.on_behalf_of.is_some() && request.target.scope() == CableScope::Compartment {
            return Err(CableRelayError::Unavailable);
        }
        if request.body.trim().is_empty()
            || !self.tuning().body_bytes.allows(request.body.len())
            || super::validate_text(
                "Cable idempotency_key",
                Some(&request.idempotency_key),
                256,
                true,
            )
            .is_err()
            || request.conversation_id.as_deref().is_some_and(|value| {
                super::validate_text("Cable conversation_id", Some(value), 64, true).is_err()
            })
            || request.reply_to.as_deref().is_some_and(|value| {
                super::validate_text("Cable reply_to", Some(value), 64, true).is_err()
            })
        {
            return Err(CableRelayError::InvalidRequest);
        }
        let now = (self.now)();
        if !now.is_finite() || now <= 0.0 || !(now + ttl).is_finite() {
            return Err(CableRelayError::RegistryUnavailable);
        }

        if let Some(existing) = self
            .registry
            .find_cable(&principal.agent, &request.idempotency_key)
            .map_err(|_| CableRelayError::RegistryUnavailable)?
        {
            let mut retry = self.draft(principal, &request, existing.recipients().to_vec(), now)?;
            retry.id = existing.id().to_owned();
            retry.created_at = existing.created_at();
            retry.expires_at = existing.expires_at();
            let retry = Cable::try_new(retry, &self.registry.limits().cables)
                .map_err(|_| CableRelayError::InvalidRequest)?;
            self.audit_for_person("cable_retry", principal, &request.target, &retry)?;
            let accepted = self
                .registry
                .submit_cable(&retry)
                .map_err(|_| CableRelayError::Unavailable)?;
            self.record_event(
                "cable_retry",
                principal,
                &request.target,
                "accepted",
                Some(&accepted),
            );
            return Ok(accepted);
        }

        let policy = self
            .policy
            .read()
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        let mut candidates = self.candidates(&request.target)?;
        // An Agent with no live Run, or an Operation with none of its Agents live, is
        // reached by the Cable waiting for its next Run, whichever work that is for.
        if let Some(residents) = &self.residents {
            let waits = match request.target.scope() {
                CableScope::Agent => !candidates
                    .iter()
                    .any(|endpoint| Some(endpoint.agent.as_str()) == request.target.name()),
                CableScope::Operation => candidates.is_empty(),
                _ => false,
            };
            if waits {
                let mut waiting = residents(&request.target);
                waiting.sort_by(|left, right| {
                    (left.operation != principal.operation)
                        .cmp(&(right.operation != principal.operation))
                        .then_with(|| left.agent.cmp(&right.agent))
                        .then_with(|| left.operation.cmp(&right.operation))
                });
                candidates.extend(waiting);
            }
        }
        // A Liaison peer named as an Agent is reached through the Registry, where Universal
        // Exports' Liaison reads what waits for it. A peer cannot address another peer.
        if request.target.scope() == CableScope::Agent
            && candidates.is_empty()
            && principal.peer.is_none()
            && let Some((peer, _)) = request.target.name().and_then(liaison_peer)
        {
            candidates.push(CableEndpoint {
                agent: format!("{LIAISON_PREFIX}{peer}"),
                operation: principal.operation.clone(),
                theater: None,
                station: LIAISON_STATION.to_owned(),
                run_id: None,
                mission_id: None,
                conversation_only: false,
            });
        }
        // A Liaison peer runs in no Station, so a reply to its Cable goes to the sender as the
        // Cable stamped it; the grants below still decide whether it may.
        if let Some(original) = self.peer_original(&request)
            && !candidates.iter().any(|endpoint| {
                endpoint.agent == original.sender_agent()
                    && endpoint.run_id.as_deref() == original.run_id()
            })
        {
            candidates.push(CableEndpoint {
                agent: original.sender_agent().to_owned(),
                operation: original.sender_operation().to_owned(),
                theater: None,
                station: original.sender_station().to_owned(),
                run_id: original.run_id().map(str::to_owned),
                mission_id: None,
                conversation_only: true,
            });
        }
        if request.target.scope() == CableScope::Compartment {
            let replying_to = self.compartment_reply_of(principal, &request);
            candidates = match replying_to {
                // A reply goes to the Run that opened the conversation, wherever it works.
                Some(original) => self
                    .all_endpoints()?
                    .into_iter()
                    .filter(|endpoint| {
                        endpoint.agent == original.sender_agent()
                            && endpoint.operation == original.sender_operation()
                            && (original.run_id().is_none()
                                || endpoint.run_id.as_deref() == original.run_id())
                    })
                    .collect(),
                None => candidates,
            };
            if let Some(operation) = request.operation.as_deref() {
                candidates.retain(|endpoint| endpoint.operation == operation);
            }
        }
        if principal.on_behalf_of.is_some() {
            // Acting for a person, an assistant reaches only the Operation it acts in.
            candidates.retain(|endpoint| {
                endpoint.operation == principal.operation && endpoint.agent != principal.agent
            });
        }
        if let Some(run) = request.to_run.as_deref() {
            candidates.retain(|endpoint| endpoint.run_id.as_deref() == Some(run));
        } else {
            // An assistant's conversations, each a different person's, hear only replies.
            candidates.retain(|endpoint| !endpoint.conversation_only);
        }
        let compartment_limits = self.compartment_limits(&request.target);
        let (recipients, crossings) =
            self.authorized_recipients(&policy, principal, &request, candidates)?;
        let fanout = compartment_limits
            .as_ref()
            .map_or(Limit::at(self.tuning().max_fanout as u64), |limits| {
                limits.max_fanout
            });
        if recipients.is_empty() || !fanout.allows(recipients.len()) {
            self.record_event("cable_send", principal, &request.target, "denied", None);
            return Err(CableRelayError::Unavailable);
        }

        let target_name = request.target.name().unwrap_or("");
        let scope = format!("{}:{target_name}", scope_name(request.target.scope()));
        // An assistant shared by many people has a sender bucket per person, so one person's
        // sends do not use up another's.
        let sender = match principal.on_behalf_of.as_deref() {
            Some(person) => format!("sender:{}:person:{person}", principal.agent),
            None => format!("sender:{}", principal.agent),
        };
        let mut buckets = vec![(
            sender,
            self.tuning().sender_rate,
            self.tuning().sender_burst,
        )];
        match &compartment_limits {
            // The compartment's own bounds, counted across every Station on the Registry.
            Some(limits) => {
                if let Some(rate) = limits.rate.get() {
                    buckets.push((
                        format!("compartment:{target_name}"),
                        rate,
                        burst_of(limits.burst),
                    ));
                }
                if let Some(rate) = limits.sender_rate.get() {
                    buckets.push((
                        format!("compartment:{target_name}:sender:{}", principal.agent),
                        rate,
                        burst_of(limits.sender_burst),
                    ));
                }
            }
            None => buckets.push((
                format!("scope:{scope}"),
                self.tuning().scope_rate,
                self.tuning().scope_burst,
            )),
        }
        let borrowed = buckets
            .iter()
            .map(|(key, rate, capacity)| (key.as_str(), *rate, *capacity))
            .collect::<Vec<_>>();
        if !self
            .registry
            .take_quotas(&borrowed, now)
            .map_err(|_| CableRelayError::RegistryUnavailable)?
        {
            self.record_event(
                "cable_send",
                principal,
                &request.target,
                "rate_limited",
                None,
            );
            return Err(CableRelayError::Unavailable);
        }

        let draft = self.draft(principal, &request, recipients, now)?;
        let cable = Cable::try_new(draft, &self.registry.limits().cables)
            .map_err(|_| CableRelayError::InvalidRequest)?;
        self.audit_for_person("cable_send", principal, &request.target, &cable)?;
        for crossing in crossings {
            let mut record = self.audit_record(
                "cable_send",
                principal,
                &request.target,
                "accepted",
                Some(&cable),
            );
            record.crossing = Some(crossing);
            if self.write_durably(&record).is_err() {
                self.record_event(
                    "cable_send",
                    principal,
                    &request.target,
                    "audit_failed",
                    None,
                );
                return Err(CableRelayError::Unavailable);
            }
        }
        let accepted = self
            .registry
            .submit_cable(&cable)
            .map_err(|_| CableRelayError::Unavailable)?;
        self.record_event(
            "cable_send",
            principal,
            &request.target,
            "accepted",
            Some(&accepted),
        );
        Ok(accepted)
    }

    /// Tells `agent`, an Operation's charge, something the Station itself saw, as a Cable from
    /// `from`, a name such as `source:github` that is no Agent: no grant lets it send, so only
    /// the receiver's grant and inbound mode apply, and the notice is audited like any send.
    /// Sent again under the same `key`, it is the Cable already sent.
    ///
    /// # Errors
    ///
    /// `InvalidRequest` for a body or key out of bounds, `Unavailable` when no Agent may receive
    /// it, or an error from the Registry.
    pub fn notice(
        &self,
        from: &CablePrincipal,
        operation: &str,
        agent: &str,
        body: String,
        key: &str,
    ) -> Result<Cable, CableRelayError> {
        let target = CableTarget::try_new(CableScope::Operation, Some(operation.to_owned()))
            .map_err(|_| CableRelayError::InvalidRequest)?;
        let request = CableSendRequest::new(target.clone(), body, key.to_owned());
        if request.body.trim().is_empty()
            || !self.tuning().body_bytes.allows(request.body.len())
            || super::validate_text("Cable idempotency_key", Some(key), 256, true).is_err()
        {
            return Err(CableRelayError::InvalidRequest);
        }
        let now = (self.now)();
        if !now.is_finite() || now <= 0.0 {
            return Err(CableRelayError::RegistryUnavailable);
        }
        if let Some(existing) = self
            .registry
            .find_cable(&from.agent, key)
            .map_err(|_| CableRelayError::RegistryUnavailable)?
        {
            return Ok(existing);
        }
        let policy = self
            .policy
            .read()
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        // Only the charge is told, whichever of the Operation's Runs are live: the Cable
        // waits for its Run between turns or its next one.
        let mut recipients = Vec::new();
        if self.allows(&policy, agent, CableAction::Receive, &target) {
            let state = match policy.inbound_mode(agent) {
                CableInboundMode::Deliver => CableState::Queued,
                CableInboundMode::Hold => CableState::Held,
                CableInboundMode::Refuse => CableState::Refused,
            };
            recipients.push(
                CableRecipient::try_new(agent.to_owned(), None, state)
                    .map_err(|_| CableRelayError::InvalidRequest)?,
            );
        }
        if recipients.is_empty() {
            self.record_event("cable_send", from, &target, "denied", None);
            return Err(CableRelayError::Unavailable);
        }
        let draft = self.draft(from, &request, recipients, now)?;
        let cable = Cable::try_new(draft, &self.registry.limits().cables)
            .map_err(|_| CableRelayError::InvalidRequest)?;
        let accepted = self
            .registry
            .submit_cable(&cable)
            .map_err(|_| CableRelayError::Unavailable)?;
        self.record_event("cable_send", from, &target, "accepted", Some(&accepted));
        Ok(accepted)
    }

    fn draft(
        &self,
        principal: &CablePrincipal,
        request: &CableSendRequest,
        recipients: Vec<CableRecipient>,
        now: f64,
    ) -> Result<CableDraft, CableRelayError> {
        if !self.tuning().body_bytes.allows(request.body.len()) {
            return Err(CableRelayError::InvalidRequest);
        }
        let id = new_cable_id();
        let mut draft = CableDraft::new(
            principal.agent.clone(),
            principal.operation.clone(),
            principal.station.clone(),
            request.target.clone(),
            request.body.clone(),
            recipients,
            request.idempotency_key.clone(),
            id,
            now,
            now + self.ttl_of(request),
        );
        if let Some(theater) = principal.theater.as_deref() {
            draft = draft.sender_theater(theater);
        }
        if let Some(mission) = principal.mission_id.as_deref() {
            draft = draft.mission(mission);
        }
        if let Some(run) = principal.run_id.as_deref() {
            draft = draft.run(run);
        }
        if let Some(conversation) = request.conversation_id.as_deref() {
            draft = draft.conversation(conversation);
        }
        if let Some(reply_to) = request.reply_to.as_deref() {
            draft = draft.reply_to(reply_to);
        }
        if let Some(person) = principal.on_behalf_of.as_deref() {
            draft = draft.on_behalf_of(person);
        }
        if let Some(peer) = principal.peer.as_deref() {
            draft = draft.peer(peer);
        }
        if let Some(run) = request.affinity.as_deref() {
            draft = draft.affinity(run);
        }
        Ok(draft)
    }

    fn candidates(&self, target: &CableTarget) -> Result<Vec<CableEndpoint>, CableRelayError> {
        let endpoints = self.all_endpoints()?;
        let mut candidates = match target.scope() {
            CableScope::Agent => endpoints
                .into_iter()
                .filter(|endpoint| Some(endpoint.agent.as_str()) == target.name())
                .collect(),
            CableScope::Station => endpoints
                .into_iter()
                .filter(|endpoint| Some(endpoint.station.as_str()) == target.name())
                .collect(),
            CableScope::Theater => endpoints
                .into_iter()
                .filter(|endpoint| endpoint.theater.as_deref() == target.name())
                .collect(),
            CableScope::Global => endpoints,
            CableScope::Operation => {
                let operation = target.name().unwrap_or("");
                endpoints
                    .into_iter()
                    .filter(|endpoint| {
                        endpoint.operation == operation
                            || (self.lineage)(&endpoint.operation)
                                .iter()
                                .any(|ancestor| ancestor == operation)
                    })
                    .collect()
            }
            // Who a compartment reaches is decided per endpoint in `authorized_recipients`,
            // from what is granted now.
            CableScope::Compartment => endpoints,
            CableScope::Channel => {
                let tuning = self.tuning();
                let members = tuning.channels.get(target.name().unwrap_or(""));
                endpoints
                    .into_iter()
                    .filter(|endpoint| members.is_some_and(|set| set.contains(&endpoint.agent)))
                    .collect()
            }
        };
        candidates.sort_by(|left, right| {
            left.agent
                .cmp(&right.agent)
                .then_with(|| left.run_id.cmp(&right.run_id))
        });
        Ok(candidates)
    }

    fn all_endpoints(&self) -> Result<Vec<CableEndpoint>, CableRelayError> {
        let mut endpoints = (self.endpoints)();
        endpoints.extend(
            self.live_endpoints
                .lock()
                .map_err(|_| CableRelayError::RegistryUnavailable)?
                .values()
                .cloned(),
        );
        Ok(endpoints)
    }

    /// The Liaison peer's Cable `request` replies to, when it replies to one by its sender.
    fn peer_original(&self, request: &CableSendRequest) -> Option<Cable> {
        if request.target.scope() != CableScope::Agent {
            return None;
        }
        let original = self
            .registry
            .get_cable(request.reply_to.as_deref()?)
            .ok()??;
        (original.peer().is_some() && request.target.name() == Some(original.sender_agent()))
            .then_some(original)
    }

    /// The original a compartment reply answers: a Cable of that compartment sent to `principal`.
    fn compartment_reply_of(
        &self,
        principal: &CablePrincipal,
        request: &CableSendRequest,
    ) -> Option<Cable> {
        let original = self
            .registry
            .get_cable(request.reply_to.as_deref()?)
            .ok()??;
        (*original.target() == request.target && recipient_for(&original, principal).is_some())
            .then_some(original)
    }

    /// The limits of the compartment `target` names; `None` for any other audience, or a
    /// compartment that cannot be read, which then reaches nobody.
    fn compartment_limits(&self, target: &CableTarget) -> Option<CompartmentLimits> {
        if target.scope() != CableScope::Compartment {
            return None;
        }
        self.compartments_now()?
            .get(target.name().unwrap_or_default())
            .map(|compartment| compartment.limits)
    }

    /// Who of `candidates` a send reaches, and the Operation boundaries it crosses getting there.
    fn authorized_recipients(
        &self,
        policy: &CablePolicy,
        sender: &CablePrincipal,
        request: &CableSendRequest,
        candidates: Vec<CableEndpoint>,
    ) -> Result<(Vec<CableRecipient>, Vec<CableCrossing>), CableRelayError> {
        let target = &request.target;
        let in_compartment = target.scope() == CableScope::Compartment;
        if target.scope() != CableScope::Agent
            && !in_compartment
            && !self.allows(policy, &sender.agent, CableAction::Send, target)
        {
            return Err(CableRelayError::Unavailable);
        }
        let crossing_checked = in_compartment
            || (self.tuning().cross_operation == CrossOperation::Compartments
                && candidates
                    .iter()
                    .any(|endpoint| endpoint.operation != sender.operation));
        let compiled = if crossing_checked {
            // What is granted cannot be read: this send crosses nothing.
            match self.compartments_now() {
                Some(compiled) => Some(compiled),
                None => return Err(CableRelayError::RegistryUnavailable),
            }
        } else {
            None
        };
        let original = request
            .reply_to
            .as_deref()
            .and_then(|id| self.registry.get_cable(id).ok().flatten());
        // A quarantined sender's Cables are held for an authorized release, never delivered.
        let sender_quarantined = self
            .registry
            .is_quarantined(&sender.agent, Some(&sender.operation))
            .map_err(|_| CableRelayError::RegistryUnavailable)?;
        let mut selected = Vec::new();
        let mut seen = BTreeSet::new();
        let mut crossings: BTreeMap<String, CableCrossing> = BTreeMap::new();
        for endpoint in candidates {
            // A recipient with no Run would be read by any Run of that Agent, in an
            // Operation the compartment may not cover.
            if in_compartment && (endpoint.run_id.is_none() || endpoint.run_id == sender.run_id) {
                continue;
            }
            let crosses = endpoint.operation != sender.operation;
            let compartment = if in_compartment || (crosses && crossing_checked) {
                let replying = original.as_ref().is_some_and(|original| {
                    original.sender_agent() == endpoint.agent
                        && original.sender_operation() == endpoint.operation
                        && recipient_for(original, sender).is_some()
                });
                let allowed = compiled.as_ref().and_then(|compiled| {
                    self.crossing_allowed(
                        compiled,
                        (
                            &sender.agent,
                            &sender.operation,
                            sender.mission_id.as_deref(),
                        ),
                        (
                            &endpoint.agent,
                            &endpoint.operation,
                            endpoint.mission_id.as_deref(),
                        ),
                        replying,
                        in_compartment.then(|| target.name().unwrap_or_default()),
                    )
                });
                let Some(allowed) = allowed else {
                    continue;
                };
                Some(allowed)
            } else {
                None
            };
            let (sender_target, receiver_target) =
                if target.scope() == CableScope::Agent && endpoint.station == sender.station {
                    (
                        CableTarget::try_new(CableScope::Station, Some(sender.station.clone()))
                            .map_err(|_| CableRelayError::InvalidRequest)?,
                        CableTarget::try_new(CableScope::Station, Some(endpoint.station.clone()))
                            .map_err(|_| CableRelayError::InvalidRequest)?,
                    )
                } else if target.scope() == CableScope::Agent {
                    (
                        target.clone(),
                        CableTarget::try_new(CableScope::Agent, Some(sender.agent.clone()))
                            .map_err(|_| CableRelayError::InvalidRequest)?,
                    )
                } else {
                    (target.clone(), target.clone())
                };
            if !in_compartment
                && (!self.allows(policy, &sender.agent, CableAction::Send, &sender_target)
                    || !self.allows(
                        policy,
                        &endpoint.agent,
                        CableAction::Receive,
                        &receiver_target,
                    ))
            {
                continue;
            }
            let identity = (endpoint.agent.clone(), endpoint.run_id.clone());
            if !seen.insert(identity) {
                continue;
            }
            if crosses {
                // A compartment Cable is one record of the compartment; any other, one per
                // Operation it reaches.
                let key = if in_compartment {
                    String::new()
                } else {
                    endpoint.operation.clone()
                };
                crossings.entry(key).or_insert_with(|| CableCrossing {
                    operation: endpoint.operation.clone(),
                    compartment: compartment.clone(),
                });
            }
            let state = match policy.inbound_mode(&endpoint.agent) {
                CableInboundMode::Deliver if sender_quarantined => CableState::Held,
                CableInboundMode::Deliver => CableState::Queued,
                CableInboundMode::Hold => CableState::Held,
                CableInboundMode::Refuse => CableState::Refused,
            };
            selected.push(
                CableRecipient::try_new(endpoint.agent, endpoint.run_id, state)
                    .map_err(|_| CableRelayError::InvalidRequest)?,
            );
        }
        Ok((selected, crossings.into_values().collect()))
    }

    /// For a principal acting for a person, writes the audit record of `cable` before the
    /// Cable is stored: a relay that cannot write it sends nothing for the person.
    fn audit_for_person(
        &self,
        event: &'static str,
        principal: &CablePrincipal,
        target: &CableTarget,
        cable: &Cable,
    ) -> Result<(), CableRelayError> {
        if principal.on_behalf_of.is_none() {
            return Ok(());
        }
        let record = self.audit_record(event, principal, target, "accepted", Some(cable));
        if self.write_durably(&record).is_err() {
            self.record_event(event, principal, target, "audit_failed", Some(cable));
            return Err(CableRelayError::Unavailable);
        }
        Ok(())
    }

    fn record_event(
        &self,
        event: &'static str,
        principal: &CablePrincipal,
        target: &CableTarget,
        decision: &'static str,
        cable: Option<&Cable>,
    ) {
        let Some(sink) = &self.audit else {
            return;
        };
        sink(&self.audit_record(event, principal, target, decision, cable));
    }

    fn audit_record(
        &self,
        event: &'static str,
        principal: &CablePrincipal,
        target: &CableTarget,
        decision: &'static str,
        cable: Option<&Cable>,
    ) -> CableAuditRecord {
        CableAuditRecord {
            event,
            agent: principal.agent.clone(),
            operation: principal.operation.clone(),
            theater: principal.theater.clone(),
            station: principal.station.clone(),
            mission_id: principal.mission_id.clone(),
            run_id: principal.run_id.clone(),
            target_scope: target.scope(),
            target_name: target.name().map(str::to_owned),
            decision,
            at: (self.now)(),
            cable_id: cable.map(|item| item.id().to_owned()),
            on_behalf_of: principal.on_behalf_of.clone(),
            peer: principal.peer.clone(),
            crossing: None,
        }
    }
}
/// Builds a [`CableRelay`]: set what differs from the defaults, then [`build`](Self::build).
#[must_use]
pub struct CableRelayBuilder(CableRelay);

impl CableRelay {
    /// A builder over what [`CableRelay::new`] makes.
    pub fn builder(
        registry: Arc<dyn RegistryBackend>,
        policy: CablePolicy,
        endpoints: impl Fn() -> Vec<CableEndpoint> + Send + Sync + 'static,
        channels: BTreeMap<String, BTreeSet<String>>,
    ) -> CableRelayBuilder {
        CableRelayBuilder(Self::new(registry, policy, endpoints, channels))
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> CableRelayBuilder {
        CableRelayBuilder(self)
    }
}

impl CableRelayBuilder {
    /// The finished [`CableRelay`].
    #[must_use]
    pub fn build(self) -> CableRelay {
        self.0
    }

    /// Sets what it takes for a Cable to reach another Operation.
    pub fn cross_operation(self, cross_operation: CrossOperation) -> Self {
        self.0
            .retune(|tuning| tuning.cross_operation = cross_operation);
        self
    }

    /// Sets bounded fan-out and persistent sender/scope token-bucket limits.
    pub fn limits(
        self,
        max_fanout: usize,
        sender_rate: f64,
        sender_burst: u32,
        scope_rate: f64,
        scope_burst: u32,
    ) -> Result<Self, CableError> {
        if max_fanout == 0
            || !sender_rate.is_finite()
            || sender_rate <= 0.0
            || sender_burst == 0
            || !scope_rate.is_finite()
            || scope_rate <= 0.0
            || scope_burst == 0
        {
            return Err(CableError::new("Cable relay limits must be positive"));
        }
        self.0.retune(|tuning| {
            tuning.max_fanout = max_fanout;
            tuning.sender_rate = sender_rate;
            tuning.sender_burst = sender_burst;
            tuning.scope_rate = scope_rate;
            tuning.scope_burst = scope_burst;
        });
        Ok(self)
    }

    /// Sets where the tree of Operations comes from: `lineage` names the Operations one is
    /// subordinate to, nearest first. Without it, an `operation` audience is that Operation's
    /// Agents alone and a grant covers only the Operation it names.
    pub fn lineage(
        mut self,
        lineage: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        self.0.lineage = Arc::new(lineage);
        self
    }

    /// Sets who a Cable waits for when its addressee has no live Run: `residents` names, for an
    /// `agent` or `operation` target, an endpoint with no Run for each Agent that Run
    /// would be of (the Agent in each Operation it serves, or the Operation's coordinating
    /// Agents). Such a Cable is delivered to the Agent's next Run, in its brief. Without it,
    /// a Cable to an Agent with no live Run is refused.
    pub fn residents(
        mut self,
        residents: impl Fn(&CableTarget) -> Vec<CableEndpoint> + Send + Sync + 'static,
    ) -> Self {
        self.0.residents = Some(Arc::new(residents));
        self
    }

    /// Sets the UTF-8 bytes a Cable's body may have, the longest lifetime a sender may ask
    /// for, and the lifetime of a Cable that asks for none ([`CableConfig::message_limits`]).
    ///
    /// # Errors
    ///
    /// A zero `default_ttl`, or one longer than `max_ttl`.
    pub fn message_limits(
        self,
        (body_bytes, max_ttl, default_ttl): (Limit, TimeLimit, Seconds),
    ) -> Result<Self, CableError> {
        if default_ttl.0.is_zero() || !max_ttl.allows(default_ttl.0) {
            return Err(CableError::new(
                "a Cable's default lifetime must be positive and within its maximum",
            ));
        }
        self.0.retune(|tuning| {
            tuning.body_bytes = body_bytes;
            tuning.max_ttl = max_ttl;
            tuning.default_ttl = default_ttl;
        });
        Ok(self)
    }

    /// Sets the relay clock, primarily for deterministic operation and tests.
    pub fn clock(mut self, now: impl Fn() -> f64 + Send + Sync + 'static) -> Self {
        self.0.now = Arc::new(now);
        self
    }

    /// Installs a metadata-only audit sink.
    pub fn audit_sink(mut self, sink: impl Fn(&CableAuditRecord) + Send + Sync + 'static) -> Self {
        self.0.audit = Some(Arc::new(sink));
        self
    }

    /// Installs the durable audit log of Cables sent for a person and of those that cross an
    /// Operation: `write` is given the record of each such Cable before it is stored or read,
    /// and the send or the read is refused when it errs. Without one, neither happens.
    pub fn durable_audit(
        mut self,
        write: impl Fn(&CableAuditRecord) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.0.durable_audit = Some(Arc::new(write));
        self
    }
}

fn recipient_for<'a>(cable: &'a Cable, principal: &CablePrincipal) -> Option<&'a CableRecipient> {
    cable.recipients().iter().find(|recipient| {
        recipient.agent() == principal.agent
            && recipient
                .run_id()
                .is_none_or(|run| Some(run) == principal.run_id.as_deref())
            && recipient
                .taken_by()
                .is_none_or(|run| Some(run) == principal.run_id.as_deref())
    })
}

fn receiver_target(
    cable: &Cable,
    principal: &CablePrincipal,
) -> Result<CableTarget, CableRelayError> {
    if cable.target().scope() != CableScope::Agent {
        return Ok(cable.target().clone());
    }
    if cable.sender_station() == principal.station {
        CableTarget::try_new(CableScope::Station, Some(principal.station.clone()))
            .map_err(|_| CableRelayError::InvalidRequest)
    } else {
        CableTarget::try_new(CableScope::Agent, Some(cable.sender_agent().to_owned()))
            .map_err(|_| CableRelayError::InvalidRequest)
    }
}

fn receiver_target_for_endpoint(
    cable: &Cable,
    endpoint: &CableEndpoint,
) -> Result<CableTarget, CableRelayError> {
    if cable.target().scope() != CableScope::Agent {
        return Ok(cable.target().clone());
    }
    if cable.sender_station() == endpoint.station() {
        CableTarget::try_new(CableScope::Station, Some(endpoint.station().to_owned()))
            .map_err(|_| CableRelayError::InvalidRequest)
    } else {
        CableTarget::try_new(CableScope::Agent, Some(cable.sender_agent().to_owned()))
            .map_err(|_| CableRelayError::InvalidRequest)
    }
}

fn delivery_view(cable: &Cable, recipient: &CableRecipient) -> CableDelivery {
    CableDelivery {
        cable_id: cable.id().to_owned(),
        from_agent: cable.sender_agent().to_owned(),
        from_operation: cable.sender_operation().to_owned(),
        from_theater: cable.sender_theater().map(str::to_owned),
        from_station: cable.sender_station().to_owned(),
        mission_id: cable.mission_id().map(str::to_owned),
        run_id: cable.run_id().map(str::to_owned),
        target: cable.target().clone(),
        body: cable.body().to_owned(),
        conversation_id: cable.conversation_id().map(str::to_owned),
        reply_to: cable.reply_to().map(str::to_owned),
        on_behalf_of: cable.on_behalf_of().map(str::to_owned),
        peer: cable.peer().map(str::to_owned),
        sent_as: cable
            .on_behalf_of()
            .map(|person| format!("{} for {person}", cable.sender_agent())),
        created_at: cable.created_at(),
        expires_at: cable.expires_at(),
        state: recipient.state(),
    }
}

fn endpoint_resource(endpoint: &CableEndpoint) -> CompartmentResource {
    match &endpoint.mission_id {
        Some(mission) => CompartmentResource::Mission {
            id: mission.clone(),
            operation: endpoint.operation.clone(),
        },
        None => CompartmentResource::Operation(endpoint.operation.clone()),
    }
}

/// A burst for a token bucket: `none` is as large as a bucket holds.
fn burst_of(limit: Limit) -> u32 {
    limit
        .get()
        .and_then(|burst| u32::try_from(burst).ok())
        .unwrap_or(u32::MAX)
}

fn endpoint_key(endpoint: &CableEndpoint) -> EndpointKey {
    (
        endpoint.agent.clone(),
        endpoint.station.clone(),
        endpoint.run_id.clone(),
        endpoint.mission_id.clone(),
    )
}

fn scope_name(scope: CableScope) -> &'static str {
    match scope {
        CableScope::Agent => "agent",
        CableScope::Station => "station",
        CableScope::Theater => "theater",
        CableScope::Global => "global",
        CableScope::Channel => "channel",
        CableScope::Operation => "operation",
        CableScope::Compartment => "compartment",
    }
}

fn system_time() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(1.0)
}

fn new_cable_id() -> String {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("cable-{nanos:x}-{:x}-{sequence:x}", std::process::id())
}

#[cfg(test)]
#[path = "compartment_tests.rs"]
mod compartment_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::store::FileRegistry;

    fn principal(agent: &str, operation: &str) -> CablePrincipal {
        CablePrincipal::try_new(
            agent.into(),
            operation.into(),
            Some("theater-a".into()),
            "station-a".into(),
            Some(format!("run-{agent}")),
            Some("mission-a".into()),
        )
        .unwrap()
    }

    fn endpoint(agent: &str, operation: &str, run: Option<&str>) -> CableEndpoint {
        endpoint_at(agent, operation, "station-a", run)
    }

    fn endpoint_at(
        agent: &str,
        operation: &str,
        station: &str,
        run: Option<&str>,
    ) -> CableEndpoint {
        CableEndpoint::try_new(
            agent.into(),
            operation.into(),
            Some("theater-a".into()),
            station.into(),
            run.map(str::to_owned),
            None,
        )
        .unwrap()
    }

    fn target(scope: CableScope, name: Option<&str>) -> CableTarget {
        CableTarget::try_new(scope, name.map(str::to_owned)).unwrap()
    }

    fn grant(agent: &str, action: CableAction, target: CableTarget) -> CableGrant {
        CableGrant::try_new(agent.into(), action, target).unwrap()
    }

    /// A relay for what the grants decide: `compartment_tests` holds what a crossing needs.
    fn relay(
        registry: Arc<dyn RegistryBackend>,
        policy: CablePolicy,
        endpoints: Vec<CableEndpoint>,
    ) -> CableRelay {
        CableRelay::builder(registry, policy, move || endpoints.clone(), BTreeMap::new())
            .clock(|| 1_700_000_000.0)
            .cross_operation(CrossOperation::StationGrants)
            .durable_audit(|_| Ok(()))
            .build()
    }

    fn request(target: CableTarget, key: &str) -> CableSendRequest {
        CableSendRequest::new(target, "Review this change".into(), key.into())
    }

    #[test]
    fn trial_mission_cannot_send_a_cable() {
        let root = tempfile::tempdir().unwrap();
        let registry = Arc::new(FileRegistry::open(root.path()));
        let sender = principal("007", "G");
        let peer = target(CableScope::Agent, Some("008"));
        let station = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, station.clone()),
                grant("008", CableAction::Receive, station),
            ],
            BTreeMap::new(),
        )
        .unwrap();
        let relay = relay(
            registry.clone(),
            policy,
            vec![endpoint("008", "G", Some("run-008"))],
        );
        assert!(
            relay
                .send(&sender, request(peer.clone(), "ordinary"))
                .is_ok()
        );
        let mut brief = crate::directorates::registry::suite::brief("trial");
        brief.mission_id = Some("mission-a".to_owned());
        crate::directorates::registry::trials::mark_example(&mut brief);
        crate::directorates::registry::store::BriefStore::submit_brief(registry.as_ref(), &brief)
            .unwrap();
        assert_eq!(
            relay.send(&sender, request(peer, "trial")).unwrap_err(),
            CableRelayError::Unavailable
        );
    }

    #[test]
    fn an_operation_cable_reaches_the_subtree_only_with_grants_an_ancestor_may_hold() {
        let root = tempfile::tempdir().unwrap();
        let lineage = |operation: &str| -> Vec<String> {
            match operation {
                "NORTH" | "SOUTH" => vec!["FORTITUDE".into(), "BODYGUARD".into()],
                "FORTITUDE" | "ZEPPELIN" => vec!["BODYGUARD".into()],
                _ => Vec::new(),
            }
        };
        let endpoints = vec![
            endpoint("008", "SOUTH", Some("run-008")),
            endpoint("009", "FORTITUDE", Some("run-009")),
            endpoint("010", "ZEPPELIN", Some("run-010")),
            endpoint("011", "OTHER", Some("run-011")),
        ];
        let fortitude = target(CableScope::Operation, Some("FORTITUDE"));
        let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
        let sender = principal("007", "NORTH");

        let ungranted = relay(registry.clone(), CablePolicy::default(), endpoints.clone())
            .into_builder()
            .lineage(lineage)
            .build();
        assert_eq!(
            ungranted
                .send(&sender, request(fortitude.clone(), "none"))
                .unwrap_err(),
            CableRelayError::Unavailable,
            "no grant, no Cable"
        );

        let bodyguard = target(CableScope::Operation, Some("BODYGUARD"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, bodyguard.clone()),
                grant("*", CableAction::Receive, bodyguard),
            ],
            BTreeMap::new(),
        )
        .unwrap();
        let granted = relay(registry, policy, endpoints)
            .into_builder()
            .lineage(lineage)
            .build();
        let sent = granted
            .send(&sender, request(fortitude, "subtree"))
            .unwrap();
        let mut reached: Vec<&str> = sent
            .recipients()
            .iter()
            .map(|recipient| recipient.agent())
            .collect();
        reached.sort_unstable();
        assert_eq!(
            reached,
            ["008", "009"],
            "FORTITUDE and SOUTH, not ZEPPELIN or OTHER"
        );
        assert!(
            granted
                .send(
                    &sender,
                    request(target(CableScope::Operation, Some("OTHER")), "outside")
                )
                .is_err(),
            "a grant on BODYGUARD does not cover an Operation outside it"
        );
    }

    #[test]
    fn same_station_unicast_requires_both_grants_and_retries_are_idempotent() {
        assert!(
            !format!(
                "{:?}",
                request(target(CableScope::Agent, Some("008")), "debug-check")
            )
            .contains("Review this change")
        );
        let root = tempfile::tempdir().unwrap();
        let operation = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, operation.clone()),
                grant("008", CableAction::Receive, operation),
            ],
            BTreeMap::new(),
        )
        .unwrap();
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            policy,
            vec![endpoint("008", "operation-a", Some("run-008"))],
        );
        let sender = principal("007", "operation-a");
        let target = target(CableScope::Agent, Some("008"));
        let first = service
            .send(&sender, request(target.clone(), "request-1"))
            .unwrap();
        let retry = service
            .send(&sender, request(target.clone(), "request-1"))
            .unwrap();
        assert_eq!(first.id(), retry.id());
        assert_eq!(retry.recipients()[0].state(), CableState::Queued);

        let denied = service.send(
            &sender,
            request(
                CableTarget::try_new(CableScope::Agent, Some("009".into())).unwrap(),
                "request-2",
            ),
        );
        assert_eq!(denied.unwrap_err(), CableRelayError::Unavailable);
    }

    #[test]
    fn a_cable_sent_for_a_person_stays_in_its_operation_and_its_reply_in_its_conversation() {
        let root = tempfile::tempdir().unwrap();
        let station = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            ["moneypenny", "008", "009"]
                .into_iter()
                .flat_map(|agent| {
                    [CableAction::Send, CableAction::Receive]
                        .map(|action| grant(agent, action, station.clone()))
                })
                .collect(),
            BTreeMap::new(),
        )
        .unwrap();
        let records = Arc::new(Mutex::new(Vec::new()));
        let audit_records = records.clone();
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            policy,
            vec![
                endpoint("008", "operation-a", Some("run-008")),
                endpoint("009", "operation-b", Some("run-009")),
            ],
        )
        .into_builder()
        .audit_sink(move |record| audit_records.lock().unwrap().push(record.clone()))
        .durable_audit(|_| Ok(()))
        .build();
        // Two conversations of the same assistant Agent, for two people.
        for (run, operation) in [
            ("assistant-a", "operation-a"),
            ("assistant-b", "operation-a"),
        ] {
            service
                .register_endpoint(
                    CableEndpoint::try_builder(
                        "moneypenny".into(),
                        operation.into(),
                        None,
                        "station-a".into(),
                        Some(run.into()),
                        None,
                    )
                    .unwrap()
                    .conversation_only()
                    .build(),
                )
                .unwrap();
        }
        let assistant = |run: &str, person: &str| {
            CablePrincipal::try_builder(
                "moneypenny".into(),
                "operation-a".into(),
                None,
                "station-a".into(),
                Some(run.into()),
                None,
            )
            .unwrap()
            .on_behalf_of(person.into())
            .unwrap()
            .build()
        };
        let for_a = assistant("assistant-a", "person-a");
        let sent = service
            .send(
                &for_a,
                request(target(CableScope::Agent, Some("008")), "k1"),
            )
            .unwrap();
        assert_eq!(sent.on_behalf_of(), Some("person-a"));
        {
            let records = records.lock().unwrap();
            let last = records.last().unwrap();
            assert_eq!(
                (last.decision, last.on_behalf_of.as_deref()),
                ("accepted", Some("person-a"))
            );
        }
        assert_eq!(
            service
                .send(
                    &for_a,
                    request(target(CableScope::Agent, Some("009")), "k2")
                )
                .unwrap_err(),
            CableRelayError::Unavailable,
            "an Agent of another Operation is out of reach"
        );
        let broadcast = service
            .send(&for_a, request(station.clone(), "k3"))
            .unwrap();
        let reached: Vec<_> = broadcast
            .recipients()
            .iter()
            .map(|recipient| recipient.agent())
            .collect();
        assert_eq!(reached, ["008"], "neither another Operation nor itself");

        let agent = CablePrincipal::try_new(
            "008".into(),
            "operation-a".into(),
            None,
            "station-a".into(),
            Some("run-008".into()),
            None,
        )
        .unwrap();
        let delivered = service.inbox(&agent, 10).unwrap();
        let first = delivered
            .iter()
            .find(|delivery| delivery.cable_id == sent.id())
            .unwrap();
        assert_eq!(first.sent_as.as_deref(), Some("moneypenny for person-a"));
        let reply = service
            .reply(&agent, sent.id(), "Done".into(), "r1".into())
            .unwrap();
        let runs: Vec<_> = reply
            .recipients()
            .iter()
            .map(|recipient| recipient.run_id())
            .collect();
        assert_eq!(
            runs,
            [Some("assistant-a")],
            "the other person's conversation is not told"
        );
        assert!(
            service
                .inbox(&assistant("assistant-b", "person-b"), 10)
                .unwrap()
                .is_empty()
        );
    }

    type AuditLog = fn(&CableAuditRecord) -> Result<(), String>;

    /// Moneypenny's conversations `assistant-a` (person-a) and `assistant-b` (person-b),
    /// conversation-only, beside 008 and 010 in operation-a; all may send and receive on
    /// station-a. `audit` is the person audit log; `sender_burst` the sender bucket.
    fn assistant_relay(
        root: &std::path::Path,
        audit: Option<AuditLog>,
        sender_burst: u32,
    ) -> (CableRelay, Arc<Mutex<Vec<CableAuditRecord>>>) {
        let station = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            ["moneypenny", "008", "010"]
                .into_iter()
                .flat_map(|agent| {
                    [
                        CableAction::Send,
                        CableAction::Receive,
                        CableAction::Discover,
                    ]
                    .map(|action| grant(agent, action, station.clone()))
                })
                .collect(),
            BTreeMap::new(),
        )
        .unwrap();
        let records = Arc::new(Mutex::new(Vec::new()));
        let sink = records.clone();
        let mut service = relay(
            Arc::new(FileRegistry::open(root)),
            policy,
            vec![
                endpoint("008", "operation-a", Some("run-008")),
                endpoint("010", "operation-a", Some("run-010")),
            ],
        )
        .into_builder()
        .limits(100, 0.001, sender_burst, 100.0, 1_000)
        .unwrap()
        .audit_sink(move |record| sink.lock().unwrap().push(record.clone()))
        .build();
        service.durable_audit = None;
        if let Some(audit) = audit {
            service = service.into_builder().durable_audit(audit).build();
        }
        for run in ["assistant-a", "assistant-b"] {
            service
                .register_endpoint(
                    CableEndpoint::try_builder(
                        "moneypenny".into(),
                        "operation-a".into(),
                        None,
                        "station-a".into(),
                        Some(run.into()),
                        None,
                    )
                    .unwrap()
                    .conversation_only()
                    .build(),
                )
                .unwrap();
        }
        (service, records)
    }

    fn for_person(run: &str, person: &str) -> CablePrincipal {
        CablePrincipal::try_builder(
            "moneypenny".into(),
            "operation-a".into(),
            None,
            "station-a".into(),
            Some(run.into()),
            None,
        )
        .unwrap()
        .on_behalf_of(person.into())
        .unwrap()
        .build()
    }

    fn agent_008() -> CablePrincipal {
        CablePrincipal::try_new(
            "008".into(),
            "operation-a".into(),
            None,
            "station-a".into(),
            Some("run-008".into()),
            None,
        )
        .unwrap()
    }

    #[test]
    fn an_assistants_conversations_hear_only_replies_to_their_own_cables() {
        let root = tempfile::tempdir().unwrap();
        let (service, _) = assistant_relay(root.path(), Some(|_| Ok(())), 20);
        let sent = service
            .send(
                &for_person("assistant-a", "person-a"),
                request(target(CableScope::Agent, Some("008")), "k1"),
            )
            .unwrap();
        service.inbox(&agent_008(), 10).unwrap();

        // 008 writes afresh to the assistant, to the Station and to everyone.
        assert_eq!(
            service
                .send(
                    &agent_008(),
                    request(target(CableScope::Agent, Some("moneypenny")), "fresh")
                )
                .unwrap_err(),
            CableRelayError::Unavailable,
            "no conversation is the assistant Agent's inbox"
        );
        let broadcast = service
            .send(
                &agent_008(),
                request(target(CableScope::Station, Some("station-a")), "all"),
            )
            .unwrap();
        let reached: Vec<_> = broadcast
            .recipients()
            .iter()
            .map(|recipient| recipient.agent())
            .collect();
        assert_eq!(
            reached,
            ["008", "010"],
            "her conversations are not in the audience"
        );
        assert!(
            service
                .discover(&agent_008())
                .unwrap()
                .iter()
                .all(|peer| peer.agent() != "moneypenny")
        );
        for run in ["assistant-a", "assistant-b"] {
            let person = if run == "assistant-a" {
                "person-a"
            } else {
                "person-b"
            };
            assert!(
                service
                    .inbox(&for_person(run, person), 10)
                    .unwrap()
                    .is_empty(),
                "{run}"
            );
        }
        service
            .reply(&agent_008(), sent.id(), "Done".into(), "r1".into())
            .unwrap();
        assert_eq!(
            service
                .inbox(&for_person("assistant-a", "person-a"), 10)
                .unwrap()
                .len(),
            1,
            "the reply reaches the conversation that asked"
        );
    }

    #[test]
    fn each_person_has_a_sender_bucket_of_their_own() {
        let root = tempfile::tempdir().unwrap();
        let (service, _) = assistant_relay(root.path(), Some(|_| Ok(())), 1);
        let to_008 = |key: &str| request(target(CableScope::Agent, Some("008")), key);
        let person_a = for_person("assistant-a", "person-a");
        service.send(&person_a, to_008("a1")).unwrap();
        assert_eq!(
            service.send(&person_a, to_008("a2")).unwrap_err(),
            CableRelayError::Unavailable,
            "person-a used up their bucket"
        );
        assert!(
            service
                .send(&for_person("assistant-b", "person-b"), to_008("b1"))
                .is_ok(),
            "person-b still has theirs"
        );
    }

    #[test]
    fn a_cable_for_a_person_is_not_stored_unless_its_audit_record_is_written_first() {
        fn refuse(_: &CableAuditRecord) -> Result<(), String> {
            Err("disk full".to_owned())
        }
        let refusing: AuditLog = refuse;
        for audit in [None, Some(refusing)] {
            let root = tempfile::tempdir().unwrap();
            let (service, records) = assistant_relay(root.path(), audit, 20);
            assert_eq!(
                service
                    .send(
                        &for_person("assistant-a", "person-a"),
                        request(target(CableScope::Agent, Some("008")), "k1"),
                    )
                    .unwrap_err(),
                CableRelayError::Unavailable
            );
            assert!(
                service
                    .registry
                    .find_cable("moneypenny", "k1")
                    .unwrap()
                    .is_none()
            );
            assert!(service.inbox(&agent_008(), 10).unwrap().is_empty());
            assert_eq!(
                records.lock().unwrap().last().unwrap().decision,
                "audit_failed"
            );
        }
        // An Agent acting for nobody needs no such log.
        let root = tempfile::tempdir().unwrap();
        let (service, _) = assistant_relay(root.path(), None, 20);
        assert!(
            service
                .send(
                    &agent_008(),
                    request(target(CableScope::Agent, Some("010")), "k")
                )
                .is_ok()
        );
    }

    #[test]
    fn an_inbox_read_for_one_operation_leaves_the_others_undelivered() {
        let root = tempfile::tempdir().unwrap();
        let station = target(CableScope::Station, Some("station-a"));
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            CablePolicy::try_new(
                ["007", "008"]
                    .into_iter()
                    .flat_map(|agent| {
                        [CableAction::Send, CableAction::Receive]
                            .map(|action| grant(agent, action, station.clone()))
                    })
                    .collect(),
                BTreeMap::new(),
            )
            .unwrap(),
            vec![endpoint("008", "operation-a", Some("run-008"))],
        );
        let sender = |operation: &str| {
            CablePrincipal::try_new(
                "007".into(),
                operation.into(),
                None,
                "station-a".into(),
                Some(format!("run-{operation}")),
                None,
            )
            .unwrap()
        };
        let to_008 = |key: &str| request(target(CableScope::Agent, Some("008")), key);
        let elsewhere = service.send(&sender("operation-b"), to_008("b1")).unwrap();
        let first = service.send(&sender("operation-a"), to_008("a1")).unwrap();
        service.send(&sender("operation-a"), to_008("a2")).unwrap();

        let read = service.inbox_from(&agent_008(), "operation-a", 1).unwrap();
        assert_eq!(read.len(), 1, "the limit counts this Operation's Cables");
        assert_eq!(read[0].cable_id, first.id());
        let untouched = service.registry.get_cable(elsewhere.id()).unwrap().unwrap();
        assert_eq!(
            untouched.recipients()[0].state(),
            CableState::Queued,
            "another Operation's Cable is not marked delivered"
        );
        assert_eq!(
            service
                .inbox_from(&agent_008(), "operation-a", 10)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn cross_station_unicast_requires_explicit_sender_and_receiver_grants() {
        let root = tempfile::tempdir().unwrap();
        let cross_agent = target(CableScope::Agent, Some("008"));
        let receiver_grant = grant(
            "008",
            CableAction::Receive,
            target(CableScope::Agent, Some("007")),
        );
        let denied = relay(
            Arc::new(FileRegistry::open(root.path())),
            CablePolicy::try_new(vec![receiver_grant.clone()], BTreeMap::new()).unwrap(),
            vec![endpoint_at(
                "008",
                "operation-b",
                "station-b",
                Some("run-008"),
            )],
        );
        assert_eq!(
            denied
                .send(
                    &principal("007", "operation-a"),
                    request(cross_agent.clone(), "denied")
                )
                .unwrap_err(),
            CableRelayError::Unavailable
        );

        let allowed = relay(
            Arc::new(FileRegistry::open(root.path())),
            CablePolicy::try_new(
                vec![
                    grant("007", CableAction::Send, cross_agent.clone()),
                    receiver_grant,
                ],
                BTreeMap::new(),
            )
            .unwrap(),
            vec![endpoint_at(
                "008",
                "operation-b",
                "station-b",
                Some("run-008"),
            )],
        );
        let sent = allowed
            .send(
                &principal("007", "operation-a"),
                request(cross_agent, "allowed"),
            )
            .unwrap();
        assert_eq!(sent.recipients()[0].run_id(), Some("run-008"));
    }

    #[test]
    fn station_broadcast_snapshots_deduplicated_authorized_audience_and_audits_metadata() {
        let root = tempfile::tempdir().unwrap();
        let operation = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, operation.clone()),
                grant("008", CableAction::Receive, operation.clone()),
                grant("009", CableAction::Receive, operation.clone()),
                grant("010", CableAction::Receive, operation.clone()),
            ],
            BTreeMap::from([("009".into(), CableInboundMode::Hold)]),
        )
        .unwrap();
        let records = Arc::new(Mutex::new(Vec::new()));
        let audit_records = records.clone();
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            policy,
            vec![
                endpoint("007", "operation-a", Some("run-007")),
                endpoint("008", "operation-a", Some("run-008")),
                endpoint("008", "operation-a", Some("run-008")),
                endpoint("009", "operation-a", None),
                endpoint("010", "operation-b", Some("run-010")),
            ],
        )
        .into_builder()
        .audit_sink(move |record| audit_records.lock().unwrap().push(record.clone()))
        .build();

        let sent = service
            .send(
                &principal("007", "operation-a"),
                request(operation, "broadcast-1"),
            )
            .unwrap();
        assert_eq!(sent.recipients().len(), 3);
        assert_eq!(sent.recipients()[0].state(), CableState::Queued);
        assert_eq!(sent.recipients()[1].state(), CableState::Held);
        let audit = records.lock().unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].decision, "accepted");
        assert_eq!(audit[0].target_scope, CableScope::Station);
        assert!(!format!("{:?}", sent).contains("Review this change"));
    }

    #[test]
    fn a_quarantined_senders_cables_are_held_until_released() {
        use crate::directorates::registry::quarantine::Quarantine;

        let root = tempfile::tempdir().unwrap();
        let registry = Arc::new(FileRegistry::open(root.path()));
        let operation = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, operation.clone()),
                grant("008", CableAction::Receive, operation.clone()),
                grant("009", CableAction::Release, operation.clone()),
            ],
            BTreeMap::new(),
        )
        .unwrap();
        let service = relay(
            registry.clone(),
            policy,
            vec![endpoint("008", "operation-a", Some("run-008"))],
        );
        let sender = principal("007", "operation-a");
        let before = service
            .send(&sender, request(operation.clone(), "before"))
            .unwrap();
        assert_eq!(before.recipients()[0].state(), CableState::Queued);

        registry
            .quarantine_agent(&Quarantine::new("007", None, "looping", "ops", 1.0))
            .unwrap();
        let held = service.send(&sender, request(operation, "after")).unwrap();
        assert_eq!(held.recipients()[0].state(), CableState::Held);
        assert!(
            service
                .inbox(&principal("008", "operation-a"), 10)
                .unwrap()
                .iter()
                .all(|delivery| delivery.cable_id != held.id()),
            "the receiver is not given a quarantined sender's Cable"
        );
        let released = service
            .release(&principal("009", "operation-a"), held.id())
            .unwrap();
        assert_eq!(released.delivered, 1);
    }

    #[test]
    fn held_cables_are_metadata_only_and_release_rechecks_recipient_grants() {
        let root = tempfile::tempdir().unwrap();
        let operation = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, operation.clone()),
                grant("008", CableAction::Receive, operation.clone()),
                grant("009", CableAction::Release, operation.clone()),
            ],
            BTreeMap::from([("008".into(), CableInboundMode::Hold)]),
        )
        .unwrap();
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            policy,
            vec![endpoint("008", "operation-a", Some("run-008"))],
        );
        let sender = principal("007", "operation-a");
        let approver = principal("009", "operation-a");
        let cable = service
            .send(&sender, request(operation, "approval-1"))
            .unwrap();

        assert!(service.held(&sender, 10).unwrap().is_empty());
        let held = service.held(&approver, 10).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].cable_id, cable.id());
        assert_eq!(held[0].recipients[0].agent, "008");
        assert!(!format!("{held:?}").contains("Review this change"));

        let released = service.release(&approver, cable.id()).unwrap();
        assert_eq!(released.delivered, 1);
        assert_eq!(released.refused, 0);
        let inbox = service.inbox(&principal("008", "operation-a"), 10).unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].state, CableState::Delivered);
        assert_eq!(inbox[0].body, "Review this change");
        assert!(service.held(&approver, 10).unwrap().is_empty());
    }

    #[test]
    fn held_release_requires_a_grant_and_refuses_receivers_after_revocation() {
        let root = tempfile::tempdir().unwrap();
        let operation = target(CableScope::Station, Some("station-a"));
        let sender_grant = grant("007", CableAction::Send, operation.clone());
        let receiver_grant = grant("008", CableAction::Receive, operation.clone());
        let release_grant = grant("009", CableAction::Release, operation.clone());
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            CablePolicy::try_new(
                vec![
                    sender_grant.clone(),
                    receiver_grant.clone(),
                    release_grant.clone(),
                ],
                BTreeMap::from([("008".into(), CableInboundMode::Hold)]),
            )
            .unwrap(),
            vec![endpoint("008", "operation-a", Some("run-008"))],
        );
        let cable = service
            .send(
                &principal("007", "operation-a"),
                request(operation.clone(), "approval-2"),
            )
            .unwrap();
        assert_eq!(
            service
                .release(&principal("010", "operation-a"), cable.id())
                .unwrap_err(),
            CableRelayError::Unavailable
        );

        service
            .update_policy(
                CablePolicy::try_new(vec![sender_grant, release_grant], BTreeMap::new()).unwrap(),
            )
            .unwrap();
        let released = service
            .release(&principal("009", "operation-a"), cable.id())
            .unwrap();
        assert_eq!(released.delivered, 0);
        assert_eq!(released.refused, 1);
        let stored = FileRegistry::open(root.path())
            .get_cable(cable.id())
            .unwrap()
            .unwrap();
        assert_eq!(stored.recipients()[0].state(), CableState::Refused);
    }

    #[test]
    fn discovery_is_station_limited_and_global_and_channel_sends_need_grants() {
        let root = tempfile::tempdir().unwrap();
        let operation = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Discover, operation.clone()),
                grant("008", CableAction::Receive, operation.clone()),
                grant("009", CableAction::Receive, operation.clone()),
                grant("007", CableAction::Send, target(CableScope::Global, None)),
                grant(
                    "008",
                    CableAction::Receive,
                    target(CableScope::Global, None),
                ),
            ],
            BTreeMap::new(),
        )
        .unwrap();
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            policy,
            vec![
                endpoint("008", "operation-a", Some("run-008")),
                endpoint("009", "operation-b", Some("run-009")),
                endpoint_at("010", "operation-c", "station-b", Some("run-010")),
            ],
        );
        let peers = service.discover(&principal("007", "operation-a")).unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].agent(), "008");
        assert!(
            service
                .send(
                    &principal("007", "operation-a"),
                    request(target(CableScope::Global, None), "global-1")
                )
                .is_ok()
        );
        assert_eq!(
            service
                .send(
                    &principal("007", "operation-a"),
                    request(target(CableScope::Channel, Some("ops")), "channel-1")
                )
                .unwrap_err(),
            CableRelayError::Unavailable
        );
    }

    #[test]
    fn theater_and_channel_broadcasts_use_scoped_grants_and_subscribers() {
        let root = tempfile::tempdir().unwrap();
        let theater = target(CableScope::Theater, Some("theater-a"));
        let channel = target(CableScope::Channel, Some("ops"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, theater.clone()),
                grant("008", CableAction::Receive, theater.clone()),
                grant("007", CableAction::Send, channel.clone()),
                grant("008", CableAction::Receive, channel.clone()),
            ],
            BTreeMap::new(),
        )
        .unwrap();
        let service = CableRelay::builder(
            Arc::new(FileRegistry::open(root.path())),
            policy,
            || {
                vec![
                    endpoint("007", "operation-a", Some("run-007")),
                    endpoint("008", "operation-b", Some("run-008")),
                    CableEndpoint::try_new(
                        "009".into(),
                        "operation-c".into(),
                        Some("theater-b".into()),
                        "station-a".into(),
                        Some("run-009".into()),
                        None,
                    )
                    .unwrap(),
                    CableEndpoint::try_new(
                        "010".into(),
                        "operation-d".into(),
                        Some("theater-b".into()),
                        "station-a".into(),
                        Some("run-010".into()),
                        None,
                    )
                    .unwrap(),
                ]
            },
            BTreeMap::from([(
                "ops".into(),
                BTreeSet::from(["007".into(), "008".into(), "010".into()]),
            )]),
        )
        .clock(|| 1_700_000_000.0)
        .cross_operation(CrossOperation::StationGrants)
        .durable_audit(|_| Ok(()))
        .build();
        let sender = principal("007", "operation-a");

        let theater_cable = service
            .send(&sender, request(theater.clone(), "theater-1"))
            .unwrap();
        assert_eq!(theater_cable.target(), &theater);
        assert_eq!(
            theater_cable
                .recipients()
                .iter()
                .map(CableRecipient::agent)
                .collect::<Vec<_>>(),
            ["008"]
        );

        let channel_cable = service
            .send(&sender, request(channel.clone(), "channel-1"))
            .unwrap();
        assert_eq!(channel_cable.target(), &channel);
        assert_eq!(
            channel_cable
                .recipients()
                .iter()
                .map(CableRecipient::agent)
                .collect::<Vec<_>>(),
            ["008"]
        );

        assert_eq!(
            service
                .send(
                    &sender,
                    request(target(CableScope::Channel, Some("private")), "channel-2"),
                )
                .unwrap_err(),
            CableRelayError::Unavailable
        );
    }

    #[test]
    fn inbox_acknowledgement_and_reply_use_bound_recipient_identity() {
        let root = tempfile::tempdir().unwrap();
        let operation = target(CableScope::Station, Some("station-a"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, operation.clone()),
                grant("008", CableAction::Receive, operation.clone()),
                grant("008", CableAction::Send, operation.clone()),
                grant("007", CableAction::Receive, operation),
            ],
            BTreeMap::new(),
        )
        .unwrap();
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            policy,
            vec![
                endpoint("007", "operation-a", Some("run-007")),
                endpoint("008", "operation-a", Some("run-008")),
            ],
        );
        let sender = principal("007", "operation-a");
        let receiver = principal("008", "operation-a");
        let original = service
            .send(
                &sender,
                request(target(CableScope::Agent, Some("008")), "message-1"),
            )
            .unwrap();

        let inbox = service.inbox(&receiver, 10).unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].cable_id, original.id());
        assert_eq!(inbox[0].body, "Review this change");
        assert_eq!(inbox[0].state, CableState::Delivered);
        assert!(!format!("{:?}", inbox[0]).contains("Review this change"));

        service.acknowledge(&receiver, original.id()).unwrap();
        service.acknowledge(&receiver, original.id()).unwrap();
        assert!(service.inbox(&receiver, 10).unwrap().is_empty());

        let reply = service
            .reply(
                &receiver,
                original.id(),
                "Looks good".into(),
                "reply-1".into(),
            )
            .unwrap();
        assert_eq!(reply.target().scope(), CableScope::Agent);
        assert_eq!(reply.reply_to(), Some(original.id()));
        assert_eq!(reply.conversation_id(), Some(original.id()));
        let sender_inbox = service.inbox(&sender, 10).unwrap();
        assert_eq!(sender_inbox.len(), 1);
        assert_eq!(sender_inbox[0].body, "Looks good");
    }

    #[test]
    fn receiver_grant_revocation_is_checked_on_first_delivery_attempt() {
        let root = tempfile::tempdir().unwrap();
        let operation = target(CableScope::Station, Some("station-a"));
        let sender_grant = grant("007", CableAction::Send, operation.clone());
        let receiver_grant = grant("008", CableAction::Receive, operation.clone());
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            CablePolicy::try_new(vec![sender_grant.clone(), receiver_grant], BTreeMap::new())
                .unwrap(),
            vec![endpoint("008", "operation-a", Some("run-008"))],
        );
        let sent = service
            .send(
                &principal("007", "operation-a"),
                request(operation, "revoke-1"),
            )
            .unwrap();

        service
            .update_policy(CablePolicy::try_new(vec![sender_grant], BTreeMap::new()).unwrap())
            .unwrap();
        assert!(
            service
                .inbox(&principal("008", "operation-a"), 10)
                .unwrap()
                .is_empty()
        );
        let stored = FileRegistry::open(root.path())
            .get_cable(sent.id())
            .unwrap()
            .unwrap();
        assert_eq!(stored.recipients()[0].state(), CableState::Refused);
    }

    #[test]
    fn cable_config_parses_exact_grants_and_rejects_unknown_fields() {
        let config = CableConfig::from_text(
            crate::bootstrap::format::Format::Toml,
            r#"
max_fanout = 40

[[grants]]
agent = "007"
action = "send"
scope = "station"
name = "operation-a"

[inbound]
"008" = "hold"

[[grants]]
agent = "009"
action = "release"
scope = "station"
name = "operation-a"

[channels]
ops = ["007", "008"]
"#,
        )
        .unwrap();
        assert_eq!(config.max_fanout(), 40);
        assert_eq!(config.channels()["ops"].len(), 2);
        assert!(config.policy().is_ok());
        assert!(
            CableConfig::from_text(crate::bootstrap::format::Format::Toml, "unexpected = true")
                .is_err()
        );
        assert!(
            CableConfig::from_text(crate::bootstrap::format::Format::Toml, "max_fanout = 0")
                .is_err()
        );
    }

    #[test]
    fn the_cables_record_bounds_a_cables_body_and_lifetime() {
        let config = CableConfig::from_text(
            crate::bootstrap::format::Format::Toml,
            "body_bytes = 8
max_ttl = 120
default_ttl = 60

[[grants]]
agent = \"007\"
             action = \"send\"
scope = \"station\"
name = \"station-a\"

[[grants]]
             agent = \"008\"
action = \"receive\"
scope = \"station\"
name = \"station-a\"
",
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            config.policy().unwrap(),
            vec![endpoint("008", "operation-a", Some("run-008"))],
        )
        .into_builder()
        .message_limits(config.message_limits())
        .unwrap()
        .build();
        assert_eq!(service.body_bytes(), Limit::at(8));
        let sender = principal("007", "operation-a");
        let to = target(CableScope::Agent, Some("008"));
        // The Registry would store this body; the record's relay refuses it.
        assert_eq!(
            service
                .send(&sender, request(to.clone(), "long"))
                .unwrap_err(),
            CableRelayError::InvalidRequest
        );
        let short = |key: &str| CableSendRequest::new(to.clone(), "Look.".into(), key.into());
        let sent = service.send(&sender, short("default")).unwrap();
        assert_eq!(sent.expires_at() - sent.created_at(), 60.0);
        assert_eq!(
            service
                .send(&sender, short("too-long").ttl(121.0))
                .unwrap_err(),
            CableRelayError::InvalidRequest
        );
        assert!(
            CableConfig::from_text(crate::bootstrap::format::Format::Toml, "default_ttl = 0")
                .is_err()
        );
        assert!(
            CableConfig::from_text(
                crate::bootstrap::format::Format::Toml,
                "max_ttl = 60
default_ttl = 61"
            )
            .is_err()
        );
        let unbounded = CableConfig::from_text(
            crate::bootstrap::format::Format::Toml,
            "body_bytes = \"none\"
max_ttl = \"none\"",
        )
        .unwrap();
        assert_eq!(unbounded.message_limits().0, Limit::UNBOUNDED);
        assert!(
            CableConfig::from_text(crate::bootstrap::format::Format::Toml, "max_fanout = 5000")
                .is_ok()
        );
    }

    fn station_policy(receivers: &[&str]) -> CablePolicy {
        let station = target(CableScope::Station, Some("station-a"));
        let mut grants = vec![grant("007", CableAction::Send, station.clone())];
        grants.extend(
            receivers
                .iter()
                .map(|agent| grant(agent, CableAction::Receive, station.clone())),
        );
        CablePolicy::try_new(grants, BTreeMap::new()).unwrap()
    }

    /// The Agents as Run-less endpoints, which is where a waiting Cable is addressed.
    fn residents(agents: &[&str]) -> impl Fn(&CableTarget) -> Vec<CableEndpoint> + use<> {
        let agents: Vec<String> = agents.iter().map(|agent| (*agent).to_owned()).collect();
        move |target| {
            agents
                .iter()
                .filter(|agent| Some(agent.as_str()) == target.name())
                .map(|agent| endpoint(agent, "operation-a", None))
                .collect()
        }
    }

    fn delivery_state(service: &CableRelay, id: &str) -> CableState {
        service
            .registry
            .get_cable(id)
            .unwrap()
            .unwrap()
            .recipients()[0]
            .state()
    }

    fn runless(agent: &str, operation: &str) -> CablePrincipal {
        CablePrincipal::try_new(
            agent.into(),
            operation.into(),
            Some("theater-a".into()),
            "station-a".into(),
            None,
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_cable_to_an_agent_with_no_run_waits_and_is_delivered_once_in_its_brief() {
        let root = tempfile::tempdir().unwrap();
        let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
        let sender = principal("007", "operation-a");
        let to = target(CableScope::Agent, Some("008"));

        let without = relay(registry.clone(), station_policy(&["008"]), Vec::new());
        assert_eq!(
            without
                .send(&sender, request(to.clone(), "no-residents"))
                .unwrap_err(),
            CableRelayError::Unavailable,
            "with nobody to wait for, a Cable to an Agent that is not running is refused"
        );

        let service = relay(registry.clone(), station_policy(&["008"]), Vec::new())
            .into_builder()
            .residents(residents(&["008"]))
            .build();
        let first = service.send(&sender, request(to.clone(), "first")).unwrap();
        let second = service
            .send(&sender, request(to.clone(), "second"))
            .unwrap();
        assert_eq!(first.recipients()[0].run_id(), None);
        assert_eq!(delivery_state(&service, first.id()), CableState::Queued);
        assert!(
            service
                .send(
                    &sender,
                    request(target(CableScope::Agent, Some("009")), "other")
                )
                .is_err(),
            "an Agent nobody names is still refused"
        );

        let brief = runless("008", "operation-a");
        let delivered = service.deliver_new(&brief, 10, &mut || true).unwrap();
        assert_eq!(
            delivered
                .iter()
                .map(|delivery| delivery.cable_id.as_str())
                .collect::<Vec<_>>(),
            [first.id(), second.id()],
            "in the order they were sent"
        );
        assert_eq!(delivery_state(&service, first.id()), CableState::Delivered);
        assert!(
            service
                .deliver_new(&brief, 10, &mut || true)
                .unwrap()
                .is_empty(),
            "a Cable is in one brief"
        );

        let later = relay(registry, station_policy(&["008"]), Vec::new())
            .into_builder()
            .clock(|| 1_700_000_000.0 + 86_400.0 * 365.0)
            .build();
        let stale = service
            .send(&sender, request(to, "stale").ttl(30.0))
            .unwrap();
        assert!(
            later
                .deliver_new(&brief, 10, &mut || true)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            delivery_state(&service, stale.id()),
            CableState::Queued,
            "an expired Cable is not delivered"
        );
    }

    #[test]
    fn a_cable_to_an_operation_with_nobody_running_waits_for_its_coordinator() {
        let root = tempfile::tempdir().unwrap();
        let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
        let operation = target(CableScope::Operation, Some("operation-a"));
        let policy = CablePolicy::try_new(
            vec![
                grant("007", CableAction::Send, operation.clone()),
                grant("*", CableAction::Receive, operation.clone()),
            ],
            BTreeMap::new(),
        )
        .unwrap();
        let service = relay(registry, policy, Vec::new())
            .into_builder()
            .residents(|target| {
                if target.name() == Some("operation-a") {
                    vec![endpoint("00", "operation-a", None)]
                } else {
                    Vec::new()
                }
            })
            .build();
        let sent = service
            .send(
                &principal("007", "operation-a"),
                request(operation, "coordinator"),
            )
            .unwrap();
        assert_eq!(sent.recipients().len(), 1);
        assert_eq!(sent.recipients()[0].agent(), "00");
        let delivered = service
            .deliver_new(&runless("00", "operation-a"), 10, &mut || true)
            .unwrap();
        assert_eq!(delivered.len(), 1);
    }

    #[test]
    fn wakes_are_counted_and_a_refused_wake_leaves_the_cable_for_the_runs_own_read() {
        let root = tempfile::tempdir().unwrap();
        let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(root.path()));
        let service = relay(
            registry,
            station_policy(&["008"]),
            vec![endpoint("008", "operation-a", Some("run-008"))],
        );
        let sender = principal("007", "operation-a");
        let idle = principal("008", "operation-a");
        let to = target(CableScope::Agent, Some("008"));

        let mut sent = Vec::new();
        for (round, expected) in [(0, 1), (1, 1), (2, 0)] {
            sent.push(
                service
                    .send(&sender, request(to.clone(), &format!("storm-{round}")))
                    .unwrap(),
            );
            let woken = service.wake(&idle, 10, 2).unwrap();
            assert_eq!(woken.len(), expected, "wake {round} of 2 an hour");
        }
        assert_eq!(
            delivery_state(&service, sent[1].id()),
            CableState::Delivered
        );
        assert_eq!(
            delivery_state(&service, sent[2].id()),
            CableState::Queued,
            "the third wake was refused and nothing was delivered"
        );
        assert_eq!(
            service.inbox(&idle, 10).unwrap().len(),
            3,
            "the Run's own read takes it, and the two before it"
        );
        assert!(
            service.wake(&idle, 10, 2).unwrap().is_empty(),
            "what was delivered does not wake it again"
        );

        let never = service.send(&sender, request(to, "never")).unwrap();
        assert!(service.wake(&idle, 10, 0).unwrap().is_empty());
        assert_eq!(delivery_state(&service, never.id()), CableState::Queued);
    }

    #[test]
    fn cable_config_reads_the_same_from_toml_json_and_yaml() {
        use crate::bootstrap::format::Format;
        let toml =
            CableConfig::from_text(Format::Toml, "max_fanout = 7\nbody_bytes = 100\n").unwrap();
        let json = CableConfig::from_text(Format::Json, r#"{"max_fanout":7,"body_bytes":100}"#);
        let yaml = CableConfig::from_text(Format::Yaml, "max_fanout: 7\nbody_bytes: 100\n");
        assert_eq!(json.unwrap(), toml);
        assert_eq!(yaml.unwrap(), toml);
        assert!(CableConfig::from_text(Format::Json, "max_fanout = 7").is_err());
        assert!(CableConfig::from_text(Format::Json, r#"{"unexpected":true}"#).is_err());
    }

    #[test]
    fn a_grant_revoked_before_the_wake_stops_the_delivery() {
        let root = tempfile::tempdir().unwrap();
        let service = relay(
            Arc::new(FileRegistry::open(root.path())),
            station_policy(&["008"]),
            vec![endpoint("008", "operation-a", Some("run-008"))],
        );
        let sent = service
            .send(
                &principal("007", "operation-a"),
                request(target(CableScope::Agent, Some("008")), "revoked"),
            )
            .unwrap();
        service.update_policy(station_policy(&[])).unwrap();
        assert!(
            service
                .wake(&principal("008", "operation-a"), 10, 60)
                .unwrap()
                .is_empty()
        );
        assert_eq!(delivery_state(&service, sent.id()), CableState::Refused);
    }
}
