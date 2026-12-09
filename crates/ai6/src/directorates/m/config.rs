//! Where a Station's configuration comes from: its configuration provider.
//!
//! A [`ConfigProvider`] holds records of each family ([`ConfigRecord`]) at a scope
//! ([`ConfigScope`]): global, or one Station's. A Station's view of a family is its own
//! records over the global ones, key by key; a singleton family's one record replaces the
//! global one whole. The provider hands out that view checked and built
//! ([`ConfigSnapshot`]: the roster and the [`Settings`]) at a [`ConfigRevision`], and says
//! cheaply whether it has changed since.
//!
//! [`FileProvider`] reads a directory of family files (`operations.toml`, `agents.yaml`,
//! `stations/<id>/theaters.json`, ...), read-only; [`MemoryProvider`] holds a roster built in
//! code; with the `sqlite` or `postgres` feature, `SqlProvider` keeps the records in a
//! database every Station shares and takes changes. Any other store builds its roster with
//! [`Roster::from_parts`].
//!
//! A provider that takes changes ([`ConfigProvider::put`], [`ConfigProvider::remove`]) checks
//! every view a change touches before keeping it; a Station polls its provider and applies a
//! new revision of the families that apply live without a restart.

mod file;
#[cfg(test)]
mod fixtures;
#[cfg(any(feature = "sqlite", feature = "postgres"))]
mod sql;
pub(crate) mod stored;
mod unreadable;

pub use file::FileProvider;
#[cfg(any(feature = "sqlite", feature = "postgres"))]
pub use sql::SqlProvider;
pub use stored::StoredRecord;
pub use unreadable::RefusedRecord;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use guatiao::{List, Map, TryAsRef, Value};
use sha2::{Digest, Sha256};

use crate::bounds::Limit;
use crate::directorates::m::access::{AccessPolicy, OperationAccess, compile};
use crate::directorates::m::compartments::Compartments;
use crate::directorates::m::cover::{Covers, cover_from};
use crate::directorates::m::records;
use crate::directorates::m::roster::{
    Roster, RosterDefinitions, RosterError, RosterErrorKind, error, error_of,
    roster_from_definitions,
};
use crate::directorates::m::theaters::Theaters;
use crate::directorates::q::LoadoutCatalog;
use crate::directorates::registry::bona_fides::PinSet;
use crate::directorates::registry::cables::CableConfig;
use crate::directorates::registry::limits::RegistryLimits;
use crate::provider_settings::{ChosenSettings, in_key_order};
use crate::station::limits;

/// The families of record a configuration provider holds.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConfigRecord {
    /// An Operation: the keys of an `[operation.<id>]` table.
    Operation,
    /// An Agent: the keys of an `[agent.<codename>]` table.
    Agent,
    /// An Agent role: the keys of a `[role.<id>]` table.
    Role,
    /// Text role policies share: the keys of a `[fragment.<name>]` table.
    Fragment,
    /// Moneypenny's settings ([`AssistantSettings`](crate::AssistantSettings)): the keys of
    /// the `[assistant]` table; a singleton.
    Assistant,
    /// A cover policy: the keys of a `[cover.<name>]` table.
    Cover,
    /// A Theater: the keys of a `[theater.<id>]` table.
    Theater,
    /// An Agent's loadout: the keys of a `[loadout.<agent>]` table.
    Loadout,
    /// A sandbox profile loadouts name: the keys of a `[sandbox.<name>]` table.
    Sandbox,
    /// An MCP server loadouts name: the keys of an `[mcp.<name>]` table.
    Mcp,
    /// An overlay loadouts and Operations issue, its source and pin: the keys of an
    /// `[overlay.<name>]` table.
    Overlay,
    /// How a loadout secret reaches a Run, never its value: a `[secret.<name>]` table.
    Secret,
    /// A configured secret provider, its settings shared by the secrets that name it: a
    /// `[secret_provider.<name>]` table.
    SecretProvider,
    /// An account pool and its accounts (references to secrets, never values): a
    /// `[pool.<id>]` table.
    Pool,
    /// The Cable relay's grants, channels and limits: the whole `cables` file; a singleton.
    Cables,
    /// One accepted provider library: a `[[library]]` entry of the `plugins` file, keyed by
    /// its `file`.
    Plugin,
    /// The Station's runtime settings ([`StationRuntime`]): the whole `station` file; a
    /// singleton.
    Station,
    /// The Station TLS policy (a coqui-peer-tls `Policy` document): the whole `tls` file; a
    /// singleton.
    Tls,
    /// The global access policy ([`AccessPolicy`]): `[role.<name>]`, `[[rule]]`, `chief` and
    /// `delegable` of the whole `access`
    /// file; a singleton.
    Access,
    /// An Operation's own access policy: the `[role.<name>]` tables and `[[rule]]` entries of an
    /// [`OperationAccess`], keyed by Operation ID, in the `[operation_access.<id>]` tables of the
    /// `operation_access` file; global only.
    OperationAccess,
    /// Universal Exports' sign-in, limits and assistant ([`UnexRecord`]): the whole `unex`
    /// file; a singleton.
    Unex,
    /// Settings of the whole roster ([`RosterSettings`](crate::RosterSettings)), such as how
    /// deep the tree of Operations may be: the keys of the `[roster]` table of the
    /// `operations` file; a singleton.
    Roster,
    /// A Compartment ([`Compartment`](crate::Compartment)): the keys of a `[compartment.<id>]`
    /// table; global only.
    Compartment,
    /// A review policy ([`ReviewPolicy`](crate::ReviewPolicy)): the keys of a `[review.<name>]`
    /// table; global only.
    Review,
    /// A charge ([`ChargeDefinition`](crate::ChargeDefinition)): the keys of a `[charge.<scope>]`
    /// table, keyed by its scope (`m`, `operation:<codename>`, `station:<id>`); global only.
    Charge,
    /// The Registry's limits and the configuration provider's ([`RegistryRecord`]): the whole
    /// `registry` file; a singleton, global only.
    Registry,
}

impl ConfigRecord {
    /// Every family, in the order a snapshot is built.
    pub const ALL: [Self; 26] = [
        Self::Roster,
        Self::Registry,
        Self::Operation,
        Self::Agent,
        Self::Fragment,
        Self::Role,
        Self::Assistant,
        Self::Cover,
        Self::Theater,
        Self::Loadout,
        Self::Sandbox,
        Self::Mcp,
        Self::Overlay,
        Self::SecretProvider,
        Self::Secret,
        Self::Pool,
        Self::Cables,
        Self::Plugin,
        Self::Station,
        Self::Tls,
        Self::Access,
        Self::OperationAccess,
        Self::Unex,
        Self::Compartment,
        Self::Review,
        Self::Charge,
    ];

    /// The key of a singleton family's one record.
    pub const SINGLETON_KEY: &'static str = "settings";

    /// The family's name: `operation`, `agent`, `role`, `assistant`, `cover`, `theater`,
    /// `loadout`, `sandbox`, `mcp`, `overlay`, `secret`, `secret_provider`, `pool`, `cables`,
    /// `plugin`, `station`,
    /// `tls`, `access`, `unex`, `roster`, `compartment`, `review` or `charge`. For a family that shares its
    /// file, it is also its table there.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Operation => "operation",
            Self::Agent => "agent",
            Self::Role => "role",
            Self::Fragment => "fragment",
            Self::Assistant => "assistant",
            Self::Cover => "cover",
            Self::Theater => "theater",
            Self::Loadout => "loadout",
            Self::Sandbox => "sandbox",
            Self::Mcp => "mcp",
            Self::Overlay => "overlay",
            Self::Secret => "secret",
            Self::SecretProvider => "secret_provider",
            Self::Pool => "pool",
            Self::Cables => "cables",
            Self::Plugin => "plugin",
            Self::Station => "station",
            Self::Tls => "tls",
            Self::Access => "access",
            Self::OperationAccess => "operation_access",
            Self::Unex => "unex",
            Self::Roster => "roster",
            Self::Compartment => "compartment",
            Self::Review => "review",
            Self::Charge => "charge",
            Self::Registry => "registry",
        }
    }

    /// The family whose [`name`](Self::name) is `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|record| record.name() == name)
    }

    /// The family file that holds it, without its extension.
    pub const fn file(self) -> &'static str {
        match self {
            Self::Operation | Self::Roster => "operations",
            Self::Agent | Self::Role | Self::Fragment | Self::Assistant => "agents",
            Self::Cover => "covers",
            Self::Theater => "theaters",
            Self::Loadout
            | Self::Sandbox
            | Self::Mcp
            | Self::Overlay
            | Self::Secret
            | Self::SecretProvider
            | Self::Pool => "loadouts",
            Self::Cables => "cables",
            Self::Plugin => "plugins",
            Self::Station => "station",
            Self::Tls => "tls",
            Self::Access => "access",
            Self::OperationAccess => "operation_access",
            Self::Unex => "unex",
            Self::Compartment => "compartments",
            Self::Review => "reviews",
            Self::Charge => "charges",
            Self::Registry => "registry",
        }
    }

    /// Whether the family has one record, keyed [`SINGLETON_KEY`](Self::SINGLETON_KEY).
    pub const fn is_singleton(self) -> bool {
        matches!(
            self,
            Self::Assistant
                | Self::Cables
                | Self::Station
                | Self::Tls
                | Self::Access
                | Self::Unex
                | Self::Roster
                | Self::Registry
        )
    }

    /// Whether the record is its whole family file rather than a table in it.
    pub const fn is_whole_file(self) -> bool {
        self.is_singleton() && !matches!(self, Self::Assistant | Self::Roster)
    }

    /// Whether a Station may have records of its own in this family.
    pub const fn station_scoped(self) -> bool {
        matches!(
            self,
            Self::Theater
                | Self::Loadout
                | Self::Sandbox
                | Self::Mcp
                | Self::Overlay
                | Self::Secret
                | Self::SecretProvider
                | Self::Pool
                | Self::Cables
                | Self::Plugin
                | Self::Station
                | Self::Tls
        )
    }

    /// Whether a running Station, or Universal Exports for `access` and `operation_access`, applies a change
    /// without a restart.
    pub const fn applies_live(self) -> bool {
        !matches!(self, Self::Plugin)
    }
}

impl fmt::Display for ConfigRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// Where a record applies: to every Station, or to one.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConfigScope {
    /// Every Station, unless it has a record of its own with the same key.
    #[default]
    Global,
    /// One Station, by ID.
    Station(String),
}

impl ConfigScope {
    /// The text form a provider stores: `""` for [`Global`](Self::Global), `station:<id>`.
    pub fn as_text(&self) -> String {
        match self {
            Self::Global => String::new(),
            Self::Station(id) => format!("station:{id}"),
        }
    }

    /// The scope of a text form: `""` or `station:<id>`; `None` for anything else, and for an
    /// ID that is not one plain path component ([`ConfigScope::is_plain`]).
    pub fn parse(text: &str) -> Option<Self> {
        if text.is_empty() {
            return Some(Self::Global);
        }
        text.strip_prefix("station:")
            .filter(|id| Self::is_plain(id))
            .map(|id| Self::Station(id.to_owned()))
    }

    /// Whether `id` can name a Station's directory of family files: not empty, not `.` or
    /// `..`, and no `/`, `\` or `:`.
    pub fn is_plain(id: &str) -> bool {
        !id.is_empty() && id != "." && id != ".." && !id.contains(['/', '\\', ':'])
    }

    /// The scope a Station's own records have; [`Global`](Self::Global) for `""`.
    pub fn of_station(station: &str) -> Self {
        if station.is_empty() {
            Self::Global
        } else {
            Self::Station(station.to_owned())
        }
    }
}

impl fmt::Display for ConfigScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Global => formatter.write_str("global"),
            Self::Station(id) => write!(formatter, "station:{id}"),
        }
    }
}

/// The records of one family at one scope as a provider holds them, at one revision.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigDefinitions {
    /// The revision they were read at.
    pub revision: ConfigRevision,
    /// Each record's key and definition: the keys of its table in its family file, ordered by
    /// key.
    pub records: Vec<(String, StoredRecord)>,
    /// Whether the provider takes [`put`](ConfigProvider::put) and
    /// [`remove`](ConfigProvider::remove).
    pub writable: bool,
}

impl ConfigDefinitions {
    /// `records`, read at `revision`, for a provider built outside this crate.
    pub fn new(
        revision: ConfigRevision,
        records: Vec<(String, StoredRecord)>,
        writable: bool,
    ) -> Self {
        Self {
            revision,
            records,
            writable,
        }
    }
}

/// The configuration a Station runs, as it reports it at check-in (key `config`).
#[non_exhaustive]
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, guatiao::Schema,
)]
pub struct ConfigStatus {
    /// The [`ConfigRevision`] it runs, in decimal: a digest can pass the 2^53 a JSON number
    /// holds exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Why it refused the newest configuration, while it keeps running the last good one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[map(default)]
    pub refused: Vec<String>,
    /// Families changed since it started that only a restart applies, such as `theater`, or
    /// files a Station still reads beside its provider, such as the `cables` file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[map(default)]
    pub needs_restart: Vec<String>,
}

/// The record changed since it was read.
fn conflict(record: ConfigRecord, key: &str) -> RosterError {
    error_of(
        RosterErrorKind::Conflict,
        format!("the {record} {key:?} changed since it was read"),
    )
}

fn read_only() -> RosterError {
    error_of(
        RosterErrorKind::ReadOnly,
        "this configuration provider does not take changes",
    )
}

/// Which state of a [`ConfigProvider`] a [`ConfigSnapshot`] is: opaque, compared only for
/// equality, and chosen by the provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConfigRevision(u64);

impl ConfigRevision {
    /// A revision with this number.
    pub const fn new(number: u64) -> Self {
        Self(number)
    }

    /// The number.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// How much the configuration provider reads of a document: `[registry.provider]`, the
/// `provider` table of the `registry` record. Each default is the value the provider applies
/// when the record says nothing; `null` (or `"none"` in TOML) takes the bound away.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, guatiao::ToValue, guatiao::FromValue, guatiao::Schema)]
#[map(deny_unknown_fields)]
pub struct ConfigLimits {
    /// Bytes of the compact JSON loadout document (`loadout`, `sandbox`, `mcp`, `overlay`,
    /// `secret`, `secret_provider` and `pool` records together).
    #[schema(title = "Loadout document", format = "bytes")]
    #[map(default = ConfigLimits::default().loadout_bytes)]
    pub loadout_bytes: Limit,
    /// Characters of one text value in a loadout document.
    #[schema(title = "One loadout value, in characters")]
    #[map(default = ConfigLimits::default().loadout_value_chars)]
    pub loadout_value_chars: Limit,
    /// Bytes of the compact JSON access policy (the `access` record).
    #[schema(title = "Access policy", format = "bytes")]
    #[map(default = ConfigLimits::default().access_policy_bytes)]
    pub access_policy_bytes: Limit,
    /// Seconds a directory provider's replacement of a family file waits for a reader that has
    /// the file open.
    #[schema(title = "Wait for a reader of a family file")]
    #[map(default = ConfigLimits::default().replace_retry)]
    pub replace_retry: crate::bounds::TimeLimit,
}

impl Default for ConfigLimits {
    fn default() -> Self {
        Self {
            loadout_bytes: Limit::at(1024 * 1024),
            loadout_value_chars: Limit::at(4096),
            access_policy_bytes: Limit::at(1024 * 1024),
            replace_retry: crate::bounds::TimeLimit::secs(2),
        }
    }
}

impl ConfigLimits {
    /// One line per limit looser than its default, for the bootstrap file's weakenings.
    pub fn weakenings(&self) -> Vec<String> {
        // It paces a write and bounds nothing a person sends.
        let (Some(current), Some(default)) = (
            records::settings_of(self, |key| key == "replace_retry"),
            records::settings_of(&Self::default(), |_| false),
        ) else {
            return Vec::new();
        };
        crate::bounds::looser("registry.provider", &current, &default, &[])
    }
}

/// The Registry's limits and the configuration provider's, the `registry` record.
///
/// A Registry opens with the defaults and applies this record at each poll; a lower limit
/// refuses new writes past it and removes nothing already stored.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
    guatiao_intake::Form,
)]
#[map(deny_unknown_fields)]
pub struct RegistryRecord {
    /// `[registry.limits]`: what the Registry keeps and accepts, one table per record family.
    #[schema(title = "What the Registry keeps and accepts")]
    #[map(default)]
    pub limits: RegistryLimits,
    /// `[registry.provider]`: how much of a document the configuration provider reads.
    #[schema(title = "What the configuration provider reads")]
    #[map(default)]
    pub provider: ConfigLimits,
}

impl RegistryRecord {
    /// One line per limit looser than its default, for the log when a record is applied.
    pub fn weakenings(&self) -> Vec<String> {
        let mut weakened = self.limits.weakenings();
        weakened.extend(self.provider.weakenings());
        weakened
    }

    /// Gives `registry` these limits for every operation that starts after this call.
    pub fn apply_to(&self, registry: &dyn crate::directorates::registry::backend::Limited) {
        registry.set_limits(self.limits.clone());
    }
}

/// The provider's limits as the global records of `view` set them: the `registry` record's
/// `provider` table, else the defaults.
///
/// # Errors
///
/// A [`RosterErrorKind::Invalid`] naming the key the record is refused at.
pub(crate) fn provider_limits(view: &Layer) -> Result<ConfigLimits, RosterError> {
    registry_record(view).map(|record| record.provider)
}

/// The `registry` record of `view`, else the defaults.
fn registry_record(view: &Layer) -> Result<RegistryRecord, RosterError> {
    view.get(&ConfigRecord::Registry)
        .and_then(|records| records.values().next())
        .map_or_else(
            || Ok(RegistryRecord::default()),
            |definition| {
                definition
                    .read::<RegistryRecord>()
                    .map_err(|reason| error(format!("registry: {reason}")))
            },
        )
}

// Delegate the overlay on the library's defaults and its validation to coqui-peer-tls.
#[cfg(feature = "station-tls")]
pub(crate) type TlsPolicy =
    guatiao_serde::Serde<coqui_peer_tls::Policy, crate::directorates::m::family_forms::TlsForm>;

/// What a snapshot holds besides the roster, resolved for one Station.
#[non_exhaustive]
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// The Theaters the Station declares (`theater` records).
    pub theaters: Theaters,
    /// Loadouts, sandbox profiles, MCP servers, secret references and account pools
    /// (`loadout`, `sandbox`, `mcp`, `secret` and `pool` records).
    pub loadouts: LoadoutCatalog,
    /// The Cable relay's settings (the `cables` record); the defaults deny every action.
    pub cables: CableConfig,
    /// The accepted provider libraries (`plugin` records); `None` when there are none.
    pub pins: Option<PinSet>,
    /// The Station's runtime settings (the `station` record).
    pub station: StationRuntime,
    /// The Station TLS policy (the `tls` record); `None` is the library's default.
    #[cfg(feature = "station-tls")]
    pub tls: Option<coqui_peer_tls::Policy>,
    /// Universal Exports' role policy (the `access` record); `None` denies every action.
    pub access: Option<AccessPolicy>,
    /// Each Operation's own access policy (the `operation_access` records), by Operation ID.
    pub operation_access: BTreeMap<String, OperationAccess>,
    /// Universal Exports' sign-in, limits and assistant (the `unex` record).
    pub unex: UnexRecord,
    /// Need-to-know access across Operations (the `compartment` records).
    pub compartments: Compartments,
    /// The Registry's limits and the provider's (the `registry` record).
    pub registry: RegistryRecord,
    /// The limits the provider read these settings within (`registry.provider`).
    pub limits: ConfigLimits,
}

impl Settings {
    /// The global access policy, the `access` record; `None` when there is none, which is not
    /// the same as an empty one (a first start seeds the built-in roles only when there is no
    /// record).
    ///
    /// # Errors
    ///
    /// The policy's error for a document it does not accept.
    pub fn access_policy(&self) -> Result<Option<AccessPolicy>, String> {
        self.access
            .as_ref()
            .map(|policy| {
                compile(policy, &[]).map_err(|error| error.to_string())?;
                Ok(policy.clone())
            })
            .transpose()
            .map_err(|reason: String| format!("access: {reason}"))
    }

    /// The Station TLS policy: the `tls` record read over the library's default policy, each
    /// key replacing the default's.
    ///
    /// # Errors
    ///
    /// An invalid TLS document is refused when the configuration snapshot is built.
    #[cfg(feature = "station-tls")]
    pub fn tls_policy(&self) -> Result<coqui_peer_tls::Policy, String> {
        Ok(self.tls.clone().unwrap_or_default())
    }
}

/// A Station's runtime settings, the `station` record: each key a Station applies at start
/// in place of its built-in default.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
    guatiao_intake::Form,
)]
#[map(deny_unknown_fields)]
pub struct StationRuntime {
    /// Agent Runs it runs at once. Default: 4.
    #[schema(title = "Runs at once")]
    pub max_concurrent_missions: Option<usize>,
    /// Seconds without new output (response text, tool calls or terminal lines) before a Run
    /// stalls; an open connection that sends nothing is silence. Default: 300.
    #[schema(title = "Stall a silent Run after", format = "seconds")]
    pub stall_timeout: Option<f64>,
    /// Seconds without novel terminal output before repeated output stalls a Run.
    /// Default: 300.
    #[schema(title = "Stall a repeating Run after", format = "seconds")]
    pub loop_timeout: Option<f64>,
    /// Repeated terminal lines required before loop detection applies. Default: 50.
    #[schema(title = "Repeated lines before a loop counts")]
    pub loop_min_lines: Option<usize>,
    /// Quiet seconds before a prompt-shaped terminal tail marks a Run blocked. Default: 10.
    #[schema(title = "Mark a Run blocked after", format = "seconds")]
    pub blocked_after: Option<f64>,
    /// Longest a Run runs, in seconds. Default: none.
    #[schema(title = "Longest a Run runs", format = "seconds")]
    pub max_runtime: Option<f64>,
    /// Distinct terminal lines kept for repeated-output detection. Default: 4096.
    #[schema(title = "Lines remembered for loop detection")]
    pub history: Option<usize>,
    /// Whether digit runs are normalized when comparing terminal lines for loops. Default: false.
    #[schema(title = "Ignore digits when comparing lines")]
    pub normalize_digits: Option<bool>,
    /// `control` (elects Headquarters) and `execution` (runs assigned Missions). Default: both.
    #[schema(title = "What this Station does")]
    pub roles: Option<Vec<String>>,
    /// Placement labels.
    #[schema(title = "Placement labels")]
    #[map(default)]
    pub labels: BTreeMap<String, String>,
    /// The terminal provider harnesses run in. Default: one that suits the handler.
    #[schema(title = "Terminal provider", format = "provider:ai6_terminal")]
    pub terminal: Option<String>,
    /// Seconds between samples of each remote Theater's resources; 0 leaves only the
    /// requirements probe. Default: 60.
    #[schema(title = "Sample a Theater's resources every", format = "seconds")]
    pub resources_every: Option<f64>,
    /// Seconds between samples of this host's load on a Windows Station, which has no load
    /// average of its own and estimates one from the processor queue and the busy CPUs; 0
    /// leaves the load unknown. Other hosts ignore it. Default: 5.
    #[schema(title = "Sample this host's load every", format = "seconds")]
    pub load_sample_every: Option<f64>,
    /// Directory names the Station's charge may remove from a finished Mission's safe house.
    /// Default: `target`, `node_modules` and `.dart_tool`.
    #[schema(title = "Rebuildable cache directories")]
    pub safe_house_caches: Option<Vec<String>>,
    /// Seconds a finished Mission's safe house is left alone before its caches may go.
    /// Default: 604800.
    #[schema(title = "Leave a finished safe house alone for", format = "seconds")]
    pub safe_house_cache_age: Option<f64>,
    /// `[scheduler]`: the scheduler and its check-ins.
    #[schema(title = "The scheduler")]
    #[map(default)]
    pub scheduler: limits::SchedulerLimits,
    /// `[publisher]`: publication to Universal Exports.
    #[schema(title = "Publishing to Universal Exports")]
    #[map(default)]
    pub publisher: limits::PublisherLimits,
    /// `[sources]`: Source polling, Sleepers and the tracker outbox.
    #[schema(title = "Sources and Sleepers")]
    #[map(default)]
    pub sources: limits::SourceLimits,
    /// `[transports]`: how often Theaters are looked over.
    #[schema(title = "Looking over Theaters")]
    #[map(default)]
    pub transports: limits::TransportLimits,
    /// `[recovery]`: re-attaching to Runs after a restart.
    #[schema(title = "Re-attaching to Runs")]
    #[map(default)]
    pub recovery: limits::RecoveryLimits,
    /// `[vetting]`: vetting briefs and Mission proposals.
    #[schema(title = "Vetting")]
    #[map(default)]
    pub vetting: limits::VettingLimits,
    /// `[review]`: reviews of Missions' plans and output.
    #[schema(title = "Reviews")]
    #[map(default)]
    pub review: limits::ReviewLimits,
    /// `[accounts]`: pool accounts.
    #[schema(title = "Pool accounts")]
    #[map(default)]
    pub accounts: limits::AccountLimits,
    /// `[approvals]`: green ink steps.
    #[schema(title = "Green ink steps")]
    #[map(default)]
    pub approvals: limits::ApprovalLimits,
    /// `[harness]`: a working directory's harness configuration.
    #[schema(title = "Harness configuration")]
    #[map(default)]
    pub harness: limits::HarnessLimits,
    /// `[overlays]`: reading the overlays loadouts and Operations issue.
    #[schema(title = "Overlays")]
    #[map(default)]
    pub overlays: limits::OverlayLimits,
    /// `[provision]`: probing and provisioning Theaters.
    #[schema(title = "Probing and provisioning Theaters")]
    #[map(default)]
    pub provision: limits::ProvisionLimits,
    /// `[secrets]`: loadout secret leases.
    #[schema(title = "Secret leases")]
    #[map(default)]
    pub secrets: limits::SecretLimits,
    /// `[secret_prompts]`: how a Run's secret prompts reach a person and come back.
    #[schema(title = "Secret prompts")]
    #[map(default)]
    pub secret_prompts: limits::SecretPromptLimits,
    /// `[terminal_output]`: decoding harness output.
    #[schema(title = "Harness output")]
    #[map(default)]
    pub terminal_output: limits::TerminalOutputLimits,
    /// `[green_ink]`: the harness gate.
    #[schema(title = "The harness gate")]
    #[map(default)]
    pub green_ink: limits::GreenInkLimits,
    /// `[detached]`: harnesses run detached over a transport.
    #[schema(title = "Detached harnesses")]
    #[map(default)]
    pub detached: limits::DetachedLimits,
    /// `[runner]`: field runners, the Station's client of them and `ai6 runner serve`.
    #[schema(title = "Field runners")]
    #[map(default)]
    pub runner: limits::RunnerLimits,
    /// `[api]`: the Station's own HTTP API.
    #[schema(title = "The Station's own API")]
    #[map(default)]
    pub api: limits::ApiLimits,
    /// `[audit]`: audit record details.
    #[schema(title = "Audit details")]
    #[map(default)]
    pub audit: limits::AuditLimits,
    /// `[theaters]`: ephemeral Theaters.
    #[schema(title = "Ephemeral Theaters")]
    #[map(default)]
    pub theaters: limits::TheaterLimits,
    /// `[theater_tools]`: the Theater tools of remote-hands Runs.
    #[schema(title = "Remote-hands tools")]
    #[map(default)]
    pub theater_tools: limits::TheaterToolLimits,
    /// `[head_of_station]`: what the Station's charge reads and tidies.
    #[schema(title = "The Station charge's tools")]
    #[map(default)]
    pub head_of_station: limits::HeadOfStationLimits,
    /// `[oversight]`: what an Operation's charge reads of its Operation.
    #[schema(title = "The Operation charge's reads")]
    #[map(default)]
    pub oversight: limits::OversightLimits,
    /// `[probes]`: reading a Mission's deliverables back.
    #[schema(title = "Deliverable probes")]
    #[map(default)]
    pub probes: limits::ProbeLimits,
    /// `[attach]`: people attached to a live Run.
    #[schema(title = "Attaching to a Run")]
    #[map(default)]
    pub attach: limits::AttachLimits,
    /// `[denials]`: the calls a harness refused, as a Run's outcome keeps them.
    #[schema(title = "Refused calls")]
    #[map(default)]
    pub denials: limits::DenialLimits,
    /// `[placement]`: how Agents of equal priority share Missions.
    #[schema(title = "Sharing Missions between Agents")]
    #[map(default)]
    pub placement: limits::PlacementLimits,
    /// `[ledger]`: the Run ledger the Station keeps in the Registry.
    #[schema(title = "Run ledgers")]
    #[map(default)]
    pub ledger: limits::LedgerSettings,
    /// `[peers]`: how other Stations pair with this one, and how the peer listener bounds its
    /// connections.
    #[schema(title = "Other Stations")]
    #[map(default)]
    pub peers: limits::PeerLimits,
    /// `[ops]`: where this Station keeps Operations.
    #[schema(title = "Where this Station keeps Operations")]
    #[map(default)]
    pub ops: StationOps,
    /// Bytes of a terminal line the watchdog holds before it counts as a line. Default: 4096.
    #[schema(title = "Longest partial terminal line", format = "bytes")]
    pub partial_line_bytes: Option<Limit>,
    /// `[providers.<id>]`: provider `<id>`'s Guatiao configuration when the Station builds it with
    /// none of its own (handlers, terminals and safe houses).
    #[schema(title = "Provider configurations")]
    #[map(default)]
    pub providers: BTreeMap<String, ChosenSettings>,
}

/// `[ops]` of the `station` record: where one Station keeps the Operations it carries.
#[non_exhaustive]
#[derive(
    Debug, Clone, Default, PartialEq, guatiao::ToValue, guatiao::FromValue, guatiao::Schema,
)]
#[map(deny_unknown_fields)]
pub struct StationOps {
    /// The directory this Station reads an Operation's relative `path`, `config` and
    /// `workspace.source` from, so one Operation record serves Stations whose file systems differ
    /// (a Windows outstation, a Linux server). An absolute path is kept as written. Default: none,
    /// and a relative path is the Station's working directory's.
    #[schema(title = "Operations directory")]
    pub base: Option<String>,
}

impl StationRuntime {
    /// Checks every value: seconds finite and not negative, a capacity of at least 1, known
    /// roles, non-empty labels, and the tables as [`StationLimits::validate`] does.
    ///
    /// [`StationLimits::validate`]: crate::station::limits::StationLimits::validate
    ///
    /// # Errors
    ///
    /// Names the first key that is not acceptable.
    pub fn validate(&self) -> Result<(), String> {
        for (key, seconds) in [
            ("stall_timeout", self.stall_timeout),
            ("loop_timeout", self.loop_timeout),
            ("blocked_after", self.blocked_after),
            ("max_runtime", self.max_runtime),
            ("resources_every", self.resources_every),
            ("load_sample_every", self.load_sample_every),
            ("safe_house_cache_age", self.safe_house_cache_age),
        ] {
            if let Some(seconds) = seconds
                && std::time::Duration::try_from_secs_f64(seconds).is_err()
            {
                return Err(format!(
                    "station.{key}: seconds must be finite and not negative"
                ));
            }
        }
        if self.max_concurrent_missions == Some(0) {
            return Err("station.max_concurrent_missions: at least 1".to_owned());
        }
        if let Some(roles) = &self.roles
            && (roles.is_empty()
                || roles
                    .iter()
                    .any(|role| role != "control" && role != "execution"))
        {
            return Err("station.roles: control and/or execution".to_owned());
        }
        if self
            .labels
            .iter()
            .any(|(key, value)| key.trim().is_empty() || value.trim().is_empty())
        {
            return Err("station.labels: keys and values must be non-empty".to_owned());
        }
        if self
            .ops
            .base
            .as_deref()
            .is_some_and(|base| base.trim().is_empty())
        {
            return Err("station.ops.base: a directory, or leave it out".to_owned());
        }
        self.limits().validate()
    }

    /// The tables, each over its defaults, and the provider configurations.
    pub fn limits(&self) -> limits::StationLimits {
        limits::StationLimits {
            scheduler: self.scheduler.clone(),
            publisher: self.publisher.clone(),
            sources: self.sources.clone(),
            transports: self.transports.clone(),
            recovery: self.recovery.clone(),
            vetting: self.vetting.clone(),
            review: self.review.clone(),
            accounts: self.accounts.clone(),
            approvals: self.approvals.clone(),
            harness: self.harness.clone(),
            overlays: self.overlays.clone(),
            provision: self.provision.clone(),
            secrets: self.secrets.clone(),
            secret_prompts: self.secret_prompts.clone(),
            terminal_output: self.terminal_output.clone(),
            green_ink: self.green_ink.clone(),
            detached: self.detached.clone(),
            runner: self.runner.clone(),
            api: self.api.clone(),
            audit: self.audit.clone(),
            theaters: self.theaters.clone(),
            theater_tools: self.theater_tools.clone(),
            head_of_station: self.head_of_station.clone(),
            oversight: self.oversight.clone(),
            probes: self.probes.clone(),
            attach: self.attach.clone(),
            denials: self.denials.clone(),
            placement: self.placement.clone(),
            ledger: self.ledger.clone(),
            peers: self.peers.clone(),
            providers: self.providers.clone(),
        }
    }

    /// One line per setting looser than its default, worded for a log line and confirmation.
    #[must_use]
    pub fn weakenings(&self) -> Vec<String> {
        self.limits().weakenings()
    }

    /// Whether a key a running Station cannot change differs from `other`'s: the `[publisher]` queues, which are
    /// allocated when the Station starts, and the provider libraries' configuration.
    pub fn restart_only_differs(&self, other: &Self) -> bool {
        self.publisher.queue != other.publisher.queue
            || self.publisher.control_queue != other.publisher.control_queue
            || self.providers != other.providers
    }

    /// A number of seconds as a duration; values were checked by [`validate`](Self::validate).
    pub fn duration(seconds: Option<f64>) -> Option<std::time::Duration> {
        seconds.and_then(|seconds| std::time::Duration::try_from_secs_f64(seconds).ok())
    }
}

/// A provider's configuration: an object handed to its Guatiao provider as it is. A credential
/// inside one names a file, never a value.
pub type ProviderConfig = ChosenSettings;

/// One sign-in provider of the `unex` record: an Authenticator and its configuration.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    PartialEq,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
    guatiao_intake::Form,
)]
#[map(deny_unknown_fields)]
pub struct SignInProvider {
    /// The Authenticator provider ID, from those the gateway reports.
    #[schema(title = "Provider", format = "provider:coqui_authenticator")]
    pub provider: String,
    /// The provider's configuration, checked against the provider's own schema. Default: none.
    #[schema(
        title = "Provider's configuration",
        format = "settings-of:provider",
        sensitive
    )]
    pub config: Option<ProviderConfig>,
}

impl SignInProvider {
    /// The provider `provider` with no configuration.
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            config: None,
        }
    }

    /// Sets the provider's configuration.
    #[must_use]
    pub fn config(mut self, config: ProviderConfig) -> Self {
        self.config = Some(config);
        self
    }
}

/// The provider that decides which methods a sign-in may use, from where it is made, and what it
/// still needs: a `coqui_sign_in_policy` provider and its configuration.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    PartialEq,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
    guatiao_intake::Form,
)]
#[map(deny_unknown_fields)]
pub struct SignInPolicyProvider {
    /// The sign-in policy provider ID, from those the gateway reports. Default:
    /// `coqui_signin_rules`, ordered rules.
    #[schema(title = "Provider", format = "provider:coqui_sign_in_policy")]
    #[map(default = SignInPolicyProvider::default_provider())]
    pub provider: String,
    /// The provider's configuration, checked against the provider's own schema. Default: none.
    #[schema(
        title = "Provider's configuration",
        format = "settings-of:provider",
        sensitive
    )]
    pub config: Option<ProviderConfig>,
}

impl SignInPolicyProvider {
    /// The ID of the provider that reads ordered rules.
    pub const RULES: &'static str = "coqui_signin_rules";

    /// The rules provider with `config`.
    pub fn rules(config: ProviderConfig) -> Self {
        Self {
            provider: Self::RULES.to_owned(),
            config: Some(config),
        }
    }

    /// The provider `provider` with no configuration.
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            config: None,
        }
    }

    /// Sets the provider's configuration.
    #[must_use]
    pub fn config(mut self, config: ProviderConfig) -> Self {
        self.config = Some(config);
        self
    }

    fn default_provider() -> String {
        Self::RULES.to_owned()
    }
}

/// Universal Exports' settings that are not host-local, the `unex` record.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    PartialEq,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
    guatiao_intake::Form,
)]
#[map(deny_unknown_fields)]
pub struct UnexRecord {
    /// The Authenticator providers for sign-in, in the order they are asked. Each answers only
    /// for the credentials it claims: a key provider for a bearer key, the others for a name and
    /// a password. Default: none; nobody signs in.
    #[schema(title = "Sign-in providers")]
    #[map(default)]
    #[form(form = SignInProvider)]
    pub authenticators: Vec<SignInProvider>,
    /// Which methods a sign-in may use, from where it is made, and what it still needs. Bearer
    /// API keys are outside it. Default: none; each configured method alone is enough, from
    /// anywhere (`password` with a sign-in provider, `proxy` with a proxy identity). A policy that
    /// offers no sign-in is accepted: only API keys then work.
    #[schema(title = "Sign-in policy")]
    #[form(form = SignInPolicyProvider)]
    pub sign_in_policy: Option<SignInPolicyProvider>,
    /// The Directory provider ID; required when user access is configured. Default: none.
    #[schema(title = "Directory provider")]
    pub directory: Option<String>,
    /// The Directory's configuration. Default: none.
    #[schema(title = "Directory provider's configuration", sensitive)]
    pub directory_config: Option<ProviderConfig>,
    /// A custom Authorizer provider ID, in place of the `access` record's role policy; the
    /// gateway's chief tier still applies beside it. Default: none.
    #[schema(title = "Custom authorizer")]
    pub authorizer: Option<String>,
    /// The custom Authorizer's configuration. Default: none.
    #[schema(title = "Custom authorizer's configuration", sensitive)]
    pub authorizer_config: Option<ProviderConfig>,
    /// The Accounts provider ID that keeps the accounts people sign in with, for the account
    /// routes. Default: the Authenticator when it offers accounts too.
    #[schema(title = "Accounts provider")]
    pub accounts: Option<String>,
    /// The Accounts provider's configuration. Default: none.
    #[schema(title = "Accounts provider's configuration", sensitive)]
    pub accounts_config: Option<ProviderConfig>,
    /// The sanitized header a trusted reverse proxy sets to the signed-in user. Default: none.
    #[schema(title = "Reverse proxy's user header")]
    pub proxy_user_header: Option<String>,
    /// The Directory attribute that resolves the reverse proxy's user.
    #[schema(title = "Directory attribute of the proxy's user")]
    #[map(default = UnexRecord::default_lookup_by())]
    pub proxy_lookup_by: String,
    /// The Authenticator provider ID that names the person asking for one of Moneypenny's
    /// pages from the request itself: `coqui_access_mtls` on the gateway's own TLS,
    /// `coqui_access_proxy` behind a front door. It answers only under the pages' base,
    /// never for `/v1`. Default: none; pages know a person by the page cookie alone.
    #[schema(title = "Page viewers' authenticator")]
    pub page_authenticator: Option<String>,
    /// The page authenticator's configuration. Default: none.
    #[schema(title = "Page viewers' authenticator's configuration", sensitive)]
    pub page_authenticator_config: Option<ProviderConfig>,
    /// Names of fields in the provider configurations above (and in `authenticators` and
    /// `sign_in_policy`) that hold a credential, besides those a provider's own schema marks
    /// sensitive. Such a field takes a secret reference (`{ provider = "file", key = "..." }`
    /// or `{ secret = "name" }`) read when the provider is built; a literal still works, is
    /// reported as a weakening, and is shown as `<redacted>` wherever the record is shown. Default:
    /// none; no name is assumed.
    #[schema(title = "Credential fields of the provider configurations")]
    #[map(default)]
    pub secret_fields: Vec<String>,
    /// Password or key tries a minute from one client address. Default: 5.
    #[schema(title = "Tries a minute per client address")]
    pub login_tries_per_address: Option<u32>,
    /// Tries in ten minutes for one account name, from anywhere. Default: 10.
    #[schema(title = "Tries in ten minutes per account name")]
    pub login_tries_per_name: Option<u32>,
    /// The header a trusted proxy sets to the client address. Default: none.
    #[schema(title = "Reverse proxy's client address header")]
    pub client_address_header: Option<String>,
    /// Seconds a found person or a granted action is kept; 0 keeps none. Default: 5.
    #[schema(title = "Keep a found person or a grant for", format = "seconds")]
    pub access_cache_ttl: Option<f64>,
    /// Seconds "no such person" or a denial is kept; 0 keeps none. Default: 1.
    #[schema(title = "Keep a miss or a denial for", format = "seconds")]
    pub access_cache_negative_ttl: Option<f64>,
    /// The most lookups, and decisions, kept; 0 keeps none. Default: 10000.
    #[schema(title = "Lookups and decisions kept")]
    pub access_cache_entries: Option<u64>,
    /// Seconds a personal API key lives when its maker names no expiry; 0 makes such keys last
    /// until revoked. Default: 7776000 (90 days).
    #[schema(title = "Personal API key lifetime", format = "seconds")]
    pub key_ttl: Option<f64>,
    /// Whether Moneypenny is served.
    #[schema(title = "Serve Moneypenny")]
    #[map(default = UnexRecord::default_assistant())]
    pub assistant: bool,
    /// The roster Agent that is Moneypenny.
    #[schema(title = "The Agent that is Moneypenny")]
    #[map(default = UnexRecord::default_assistant_agent())]
    pub assistant_agent: String,
    /// The longest `text` filter an Outer Office route may carry, in bytes: in Moneypenny's
    /// links and cards, and in the page a message was sent from. 0 reads as 1. Default: 128.
    #[schema(title = "Longest route text filter", format = "bytes")]
    pub route_text_bytes: Option<u64>,
    /// How deeply nested a provider configuration may be.
    #[schema(title = "Deepest provider configuration")]
    #[map(default = UnexRecord::default_provider_config_depth())]
    pub provider_config_depth: crate::bounds::Limit,
    /// `[gateway]`: live Runs, connections and frames.
    #[schema(title = "The gateway")]
    #[map(default)]
    pub gateway: super::unex_limits::UnexGatewayLimits,
    /// `[controls]`: the operator controls waiting for a Station.
    #[schema(title = "Operator controls")]
    #[map(default)]
    pub controls: super::unex_limits::ControlLimits,
    /// `[timeline]`: a Mission's timeline pages.
    #[schema(title = "Timeline pages")]
    #[map(default)]
    pub timeline: super::unex_limits::UnexTimelineLimits,
    /// `[search]`: searching Missions.
    #[schema(title = "Searching Missions")]
    #[map(default)]
    pub search: super::unex_limits::UnexSearchLimits,
    /// `[attach]`: people attached to a Run through the gateway.
    #[schema(title = "Attaching to a Run")]
    #[map(default)]
    pub attach: super::unex_limits::UnexAttachLimits,
    /// `[login]`: how password and key tries are told apart and counted.
    #[schema(title = "Counting sign-in tries")]
    #[map(default)]
    pub login: super::unex_limits::LoginTable,
    /// `[text]`: the longest single request fields.
    #[schema(title = "Longest request fields")]
    #[map(default)]
    pub text: super::unex_limits::TextLimits,
    /// `[pairing]`: operator pairing requests relayed through the gateway.
    #[schema(title = "Operator pairing")]
    #[map(default)]
    pub pairing: super::unex_limits::UnexPairingLimits,
    /// `[secret_prompts]`: the device keys of the people who answer secret prompts.
    #[schema(title = "Secret prompts")]
    #[map(default)]
    pub secret_prompts: super::unex_limits::UnexSecretPromptLimits,
}

impl Default for UnexRecord {
    fn default() -> Self {
        Self {
            authenticators: Vec::new(),
            sign_in_policy: None,
            directory: None,
            directory_config: None,
            authorizer: None,
            authorizer_config: None,
            accounts: None,
            accounts_config: None,
            proxy_user_header: None,
            proxy_lookup_by: Self::default_lookup_by(),
            page_authenticator: None,
            page_authenticator_config: None,
            secret_fields: Vec::new(),
            login_tries_per_address: None,
            login_tries_per_name: None,
            client_address_header: None,
            access_cache_ttl: None,
            access_cache_negative_ttl: None,
            access_cache_entries: None,
            key_ttl: None,
            assistant: Self::default_assistant(),
            assistant_agent: Self::default_assistant_agent(),
            route_text_bytes: None,
            provider_config_depth: Self::default_provider_config_depth(),
            gateway: Default::default(),
            controls: Default::default(),
            timeline: Default::default(),
            search: Default::default(),
            attach: Default::default(),
            login: Default::default(),
            text: Default::default(),
            pairing: Default::default(),
            secret_prompts: Default::default(),
        }
    }
}

impl UnexRecord {
    /// This record as a running gateway holds it, `self` being the one it started with and `latest`
    /// the record now: `latest`'s `[controls]`, `[timeline]`, `[search]`, `[attach]`, `[text]`
    /// `[pairing]` and `[secret_prompts]` tables and Moneypenny's keys, `[login]` with the tries and address header it counts by, and the `[gateway]` keys read per request or per token issued, and `self`'s everything else. It differs
    /// from `latest` exactly where only a restart applies.
    #[must_use]
    pub fn to_running(&self, latest: &Self) -> Self {
        let mut running = self.clone();
        running.controls = latest.controls.clone();
        running.timeline = latest.timeline.clone();
        running.search = latest.search.clone();
        running.attach = latest.attach.clone();
        running.text = latest.text.clone();
        running.pairing = latest.pairing.clone();
        running.secret_prompts = latest.secret_prompts.clone();
        running.assistant = latest.assistant;
        running.assistant_agent = latest.assistant_agent.clone();
        running.route_text_bytes = latest.route_text_bytes;
        running.login = latest.login.clone();
        running.login_tries_per_address = latest.login_tries_per_address;
        running.login_tries_per_name = latest.login_tries_per_name;
        running.client_address_header = latest.client_address_header.clone();
        running.gateway.attach_token_ttl = latest.gateway.attach_token_ttl;
        running.gateway.write_lease_ttl = latest.gateway.write_lease_ttl;
        running.gateway.station_token_min_bytes = latest.gateway.station_token_min_bytes;
        running.gateway.origin_bytes = latest.gateway.origin_bytes;
        running.gateway.board_runs = latest.gateway.board_runs;
        running.gateway.access_token_ttl = latest.gateway.access_token_ttl;
        running.gateway.access_token_max_ttl = latest.gateway.access_token_max_ttl;
        running.gateway.session_idle = latest.gateway.session_idle;
        running.gateway.session_max = latest.gateway.session_max;
        running.gateway.session_cookie = latest.gateway.session_cookie;
        running.gateway.compartment_audit = latest.gateway.compartment_audit;
        running
    }

    /// Each value in a provider configuration whose key names a credential (`password`,
    /// `secret`, `token`, `key`) and that is written inline rather than as a file, worded for a
    /// log line.
    pub fn weakenings(&self) -> Vec<String> {
        fn inline(path: &str, value: &Value, listed: &[String], found: &mut Vec<String>) {
            let is_text = |value: &Value| TryAsRef::<str>::try_as_ref(value).is_some();
            if let Some(entries) = TryAsRef::<Map>::try_as_ref(value) {
                // A secret reference names where a credential is; it is no credential itself.
                let text_at = |key: &str| entries.get(key).is_some_and(is_text);
                let reference = (entries.len() == 2 && text_at("provider") && text_at("key"))
                    || (entries.len() == 1 && text_at("secret"));
                if reference {
                    return;
                }
                for entry in entries.iter() {
                    let (key, value) = (entry.key(), entry.value());
                    let lower = key.to_ascii_lowercase();
                    let credential = [
                        "password",
                        "passphrase",
                        "secret",
                        "token",
                        "apikey",
                        "api_key",
                        "private_key",
                    ]
                    .iter()
                    .any(|word| lower.contains(word))
                        || lower == "key"
                        || lower.ends_with("_key");
                    let names_file = lower.ends_with("_file") || lower.ends_with("_path");
                    let named = listed.iter().any(|name| name == key);
                    if (credential && !names_file || named) && is_text(value) {
                        found.push(format!(
                            "unex.{path}.{key} is a credential written inline in the shared \
                             configuration; write a secret reference instead, \n                             `{{ provider = \"file\", key = \"...\" }}`"
                        ));
                    }
                    inline(&format!("{path}.{key}"), value, listed, found);
                }
            }
        }
        let mut found = Vec::new();
        if let Some(config) = self
            .sign_in_policy
            .as_ref()
            .and_then(|policy| policy.config.as_ref())
        {
            inline(
                "sign_in_policy.config",
                config.value(),
                &self.secret_fields,
                &mut found,
            );
        }
        for (index, entry) in self.authenticators.iter().enumerate() {
            if let Some(config) = &entry.config {
                inline(
                    &format!("authenticators[{index}].config"),
                    config.value(),
                    &self.secret_fields,
                    &mut found,
                );
            }
        }
        if self.key_ttl == Some(0.0) {
            found.push(
                "unex.key_ttl is set to 0 (default 90 days): personal API keys last until revoked"
                    .to_owned(),
            );
        }
        for (name, config) in [
            ("directory_config", &self.directory_config),
            ("authorizer_config", &self.authorizer_config),
            ("accounts_config", &self.accounts_config),
            ("page_authenticator_config", &self.page_authenticator_config),
        ] {
            if let Some(config) = config {
                inline(name, config.value(), &self.secret_fields, &mut found);
            }
        }
        found.extend(self.limits().weakenings());
        if self.provider_config_depth.get().is_none() {
            found.push(format!(
                "unex.provider_config_depth none is looser than the default {}",
                Self::default_provider_config_depth()
            ));
        } else if self.provider_config_depth.get() > Self::default_provider_config_depth().get() {
            found.push(format!(
                "unex.provider_config_depth {} is looser than the default {}",
                self.provider_config_depth,
                Self::default_provider_config_depth()
            ));
        }
        found
    }

    /// The six limit tables together.
    pub fn limits(&self) -> super::unex_limits::UnexLimits {
        super::unex_limits::UnexLimits {
            gateway: self.gateway.clone(),
            controls: self.controls.clone(),
            timeline: self.timeline.clone(),
            search: self.search.clone(),
            attach: self.attach.clone(),
            login: self.login.clone(),
            text: self.text.clone(),
            pairing: self.pairing.clone(),
            secret_prompts: self.secret_prompts.clone(),
        }
    }

    fn default_provider_config_depth() -> crate::bounds::Limit {
        crate::bounds::Limit::at(64)
    }

    fn default_lookup_by() -> String {
        "name".to_owned()
    }

    const fn default_assistant() -> bool {
        true
    }

    fn default_assistant_agent() -> String {
        "moneypenny".to_owned()
    }
}

/// The configuration of one Station at one [`ConfigRevision`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ConfigSnapshot {
    /// Which state of the provider this is.
    pub revision: ConfigRevision,
    /// The checked roster.
    pub roster: Roster,
    /// Everything else.
    pub settings: Settings,
    /// The records a provider left out because they cannot be read, each with why. A snapshot
    /// built with one is degraded: everything else is in it.
    pub refused: Vec<RefusedRecord>,
    /// A digest of each family's records in this view, to tell which families a later
    /// snapshot changed.
    fingerprints: BTreeMap<ConfigRecord, [u8; 32]>,
}

impl ConfigSnapshot {
    /// A snapshot of `roster` and `settings` at `revision`.
    pub fn new(revision: ConfigRevision, roster: Roster, settings: Settings) -> Self {
        Self {
            revision,
            roster,
            settings,
            refused: Vec::new(),
            fingerprints: BTreeMap::new(),
        }
    }

    /// The families whose records differ between this snapshot and `other`. Snapshots built
    /// in code ([`ConfigSnapshot::new`]) carry no records and differ in none.
    pub fn changed_families(&self, other: &Self) -> Vec<ConfigRecord> {
        ConfigRecord::ALL
            .into_iter()
            .filter(|record| self.fingerprints.get(record) != other.fingerprints.get(record))
            .collect()
    }
}

/// Where the Station's Operations, Agents, roles, covers, Moneypenny's settings and its other
/// configuration come from.
///
/// A provider hands out only configuration that passed the same checks as the family files
/// do: an invalid configuration is an error, never a snapshot. Calls are synchronous; the
/// daemon makes them off its async workers.
pub trait ConfigProvider: Send + Sync {
    /// The configuration of `station` (`""`: the global records only), with the revision it
    /// is at.
    ///
    /// # Errors
    ///
    /// Returns an error when the configuration cannot be read or is not acceptable.
    fn load(&self, station: &str) -> Result<ConfigSnapshot, RosterError>;

    /// As [`load`](ConfigProvider::load), for a program that starts with no configuration to
    /// fall back on: a stored record that cannot be read is left out and named in
    /// [`ConfigSnapshot::refused`], and the rest is the snapshot. A running Station keeps
    /// using `load`, which refuses the whole revision and keeps the one it runs.
    ///
    /// # Errors
    ///
    /// As [`load`](ConfigProvider::load), when leaving records out does not make the
    /// configuration acceptable.
    fn load_degraded(&self, station: &str) -> Result<ConfigSnapshot, RosterError> {
        self.load(station)
    }

    /// The configuration of `station` again when the provider is no longer at revision
    /// `since`, else `None`.
    ///
    /// The default loads and compares revisions; a provider that can tell cheaply overrides
    /// it.
    ///
    /// # Errors
    ///
    /// As [`load`](ConfigProvider::load).
    fn changes_since(
        &self,
        station: &str,
        since: ConfigRevision,
    ) -> Result<Option<ConfigSnapshot>, RosterError> {
        let snapshot = self.load(station)?;
        Ok((snapshot.revision != since).then_some(snapshot))
    }

    /// The revision `station`'s configuration is at now, without building it.
    ///
    /// A Station compares it with the revision it runs and the last one it refused, so an
    /// unacceptable revision is checked and reported once. The default loads; a provider
    /// that can tell cheaply overrides it.
    ///
    /// # Errors
    ///
    /// As [`load`](ConfigProvider::load).
    fn revision(&self, station: &str) -> Result<ConfigRevision, RosterError> {
        self.load(station).map(|snapshot| snapshot.revision)
    }

    /// The records of one family at `scope` as the provider holds them, for an administrator
    /// to read and edit.
    ///
    /// # Errors
    ///
    /// [`RosterErrorKind::ReadOnly`] from a provider that cannot list them (the default);
    /// otherwise as [`load`](ConfigProvider::load).
    fn definitions(
        &self,
        record: ConfigRecord,
        scope: &ConfigScope,
    ) -> Result<ConfigDefinitions, RosterError> {
        let _ = (record, scope);
        Err(read_only())
    }

    /// Stores one record's definition under `key` at `scope`, replacing what was there, and
    /// returns the revision the provider moved to. `definition` holds the keys of the record's
    /// table in its family file.
    ///
    /// # Errors
    ///
    /// [`RosterErrorKind::ReadOnly`] from a provider that takes no changes (the default);
    /// [`RosterErrorKind::Invalid`], changing nothing, when a configuration it would leave is
    /// not acceptable or the family has no records at that scope;
    /// [`RosterErrorKind::Unavailable`] when the provider fails.
    fn put(
        &self,
        record: ConfigRecord,
        scope: &ConfigScope,
        key: &str,
        definition: &StoredRecord,
    ) -> Result<ConfigRevision, RosterError> {
        let _ = (record, scope, key, definition);
        Err(read_only())
    }

    /// Stores one record only when the stored one is `expected` (`None`: there is none), and
    /// returns the revision the provider moved to. A provider with transactions checks and
    /// stores in one; the default reads and then stores, so two writers can race.
    ///
    /// # Errors
    ///
    /// [`RosterErrorKind::Conflict`] when the stored record is not `expected`; otherwise as
    /// [`put`](ConfigProvider::put).
    fn put_if(
        &self,
        record: ConfigRecord,
        scope: &ConfigScope,
        key: &str,
        expected: Option<&StoredRecord>,
        definition: &StoredRecord,
    ) -> Result<ConfigRevision, RosterError> {
        let stored = self
            .definitions(record, scope)?
            .records
            .into_iter()
            .find(|(stored, _)| stored == key)
            .map(|(_, definition)| definition);
        if stored.as_ref() != expected {
            return Err(conflict(record, key));
        }
        self.put(record, scope, key, definition)
    }

    /// Removes one record; `None` when there was none.
    ///
    /// # Errors
    ///
    /// As [`put`](ConfigProvider::put): a removal that leaves a configuration unacceptable
    /// (an Agent another still extends, say) is refused.
    fn remove(
        &self,
        record: ConfigRecord,
        scope: &ConfigScope,
        key: &str,
    ) -> Result<Option<ConfigRevision>, RosterError> {
        let _ = (record, scope, key);
        Err(read_only())
    }

    /// [`remove`](ConfigProvider::remove) for someone who runs this host (`ai6 config rm`). The
    /// default is `remove`; a provider whose files people keep by hand takes no edit from
    /// Universal Exports, and takes this one.
    ///
    /// # Errors
    ///
    /// As [`remove`](ConfigProvider::remove).
    fn remove_on_host(
        &self,
        record: ConfigRecord,
        scope: &ConfigScope,
        key: &str,
    ) -> Result<Option<ConfigRevision>, RosterError> {
        self.remove(record, scope, key)
    }

    /// Stores every record of `records` at `scope`, checked as one change: all of them are
    /// kept, or none. The default stores them one by one with [`put`](ConfigProvider::put),
    /// which a provider that has transactions overrides.
    ///
    /// # Errors
    ///
    /// As [`put`](ConfigProvider::put).
    fn put_all(
        &self,
        scope: &ConfigScope,
        records: &[(ConfigRecord, String, StoredRecord)],
    ) -> Result<Option<ConfigRevision>, RosterError> {
        let mut revision = None;
        for (record, key, definition) in records {
            revision = Some(self.put(*record, scope, key, definition)?);
        }
        Ok(revision)
    }

    /// Checks that [`put_all`](ConfigProvider::put_all) of `records` would be accepted, and
    /// stores nothing.
    ///
    /// # Errors
    ///
    /// As [`put_all`](ConfigProvider::put_all); [`RosterErrorKind::ReadOnly`] from a provider
    /// that cannot check without storing (the default).
    fn check_all(
        &self,
        scope: &ConfigScope,
        records: &[(ConfigRecord, String, StoredRecord)],
    ) -> Result<(), RosterError> {
        let _ = (scope, records);
        Err(read_only())
    }

    /// The scopes that hold records: [`ConfigScope::Global`] and each Station with records of
    /// its own. The default is the global scope alone.
    ///
    /// # Errors
    ///
    /// As [`load`](ConfigProvider::load).
    fn scopes(&self) -> Result<Vec<ConfigScope>, RosterError> {
        Ok(vec![ConfigScope::Global])
    }
}

/// One record that names another, as [`references_to`] finds it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigReference {
    /// The family of the record that names it.
    pub record: ConfigRecord,
    /// Where that record is held.
    pub scope: ConfigScope,
    /// That record's key.
    pub key: String,
    /// Where in it the name is, dotted; empty when its own key is the name.
    pub path: String,
}

impl fmt::Display for ConfigReference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {} ({})", self.record, self.key, self.scope)?;
        if !self.path.is_empty() {
            write!(formatter, ": {}", self.path)?;
        }
        Ok(())
    }
}

/// Settings whose value names a program or a model, which a record of the same name is not.
const NOT_RECORD_NAMES: [&str; 4] = ["handler", "provider", "model", "effort"];

/// Whether `policy` writes `{{fragment.NAME}}` for the fragment `name`.
fn policy_names_fragment(policy: &str, name: &str) -> bool {
    policy.split("{{fragment.").skip(1).any(|rest| {
        rest.split_once("}}")
            .is_some_and(|(named, _)| named.trim() == name)
    })
}

/// Every place in `value` that holds `key` as a whole string or as a table's key, but a field in
/// `skip`.
fn places_naming(value: &Value, key: &str, path: &str, skip: &[&str], found: &mut Vec<String>) {
    if let Some(text) = TryAsRef::<str>::try_as_ref(value) {
        if text == key {
            let field = path.rsplit('.').next().unwrap_or(path);
            if !skip.contains(&field) {
                found.push(path.to_owned());
            }
        }
    } else if let Some(items) = TryAsRef::<List>::try_as_ref(value) {
        for item in items.iter() {
            places_naming(item, key, path, skip, found);
        }
    } else if let Some(table) = TryAsRef::<Map>::try_as_ref(value) {
        for entry in table.iter() {
            let field = entry.key();
            let deeper = if path.is_empty() {
                field.to_owned()
            } else {
                format!("{path}.{field}")
            };
            if field == key {
                found.push(deeper.clone());
            }
            places_naming(entry.value(), key, &deeper, skip, found);
        }
    }
}

/// Every place in `value`, a record of `family`, that names the loadout secret `key`: an entry of
/// a `secrets` list (a loadout's, a route's), a `secret` value (a pool account's), and a pool account
/// of that name with no `secret` whose kind reads one, since it reads the secret of its own name.
/// Secrets are often named like settings (`path`, `token`), so nothing else counts.
fn secret_places(
    family: ConfigRecord,
    value: &Value,
    key: &str,
    path: &str,
    found: &mut Vec<String>,
) {
    if let Some(items) = TryAsRef::<List>::try_as_ref(value) {
        for item in items.iter() {
            secret_places(family, item, key, path, found);
        }
    } else if let Some(table) = TryAsRef::<Map>::try_as_ref(value) {
        for entry in table.iter() {
            let (field, inner) = (entry.key(), entry.value());
            let deeper = if path.is_empty() {
                field.to_owned()
            } else {
                format!("{path}.{field}")
            };
            let names = match field {
                "secrets" => TryAsRef::<List>::try_as_ref(inner).is_some_and(|names| {
                    names
                        .iter()
                        .any(|name| TryAsRef::<str>::try_as_ref(name) == Some(key))
                }),
                "secret" => TryAsRef::<str>::try_as_ref(inner) == Some(key),
                _ => false,
            };
            if names {
                found.push(deeper.clone());
            }
            secret_places(family, inner, key, &deeper, found);
        }
    }
    if family == ConfigRecord::Pool
        && path.is_empty()
        && let Some(account) = member(value, "account").and_then(|accounts| member(accounts, key))
        && member(account, "secret").is_none()
        && member(account, "kind")
            .and_then(TryAsRef::<str>::try_as_ref)
            .is_some_and(|kind| {
                // A kind a provider defines reads the account's name unless its settings name a secret.
                crate::directorates::q::AccountKind::parse(kind)
                    .is_none_or(crate::directorates::q::AccountKind::reads_secret)
            })
        && member(account, "settings").is_none_or(|settings| !names_a_secret(settings))
    {
        found.push(format!("account.{key}"));
    }
}

/// Whether any setting of `settings` is `{ secret = "<name>" }`.
fn names_a_secret(settings: &Value) -> bool {
    TryAsRef::<Map>::try_as_ref(settings).is_some_and(|table| {
        table
            .iter()
            .any(|entry| member(entry.value(), "secret").is_some())
    })
}

/// The member `key` of `value`, when it is an object that has one.
fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    TryAsRef::<Map>::try_as_ref(value)?.get(key)
}

/// What still names the record `key` of `record` at `scope`, in every family at every scope.
///
/// A secret is named only where a record takes a secret's name (`secret_places`). For any
/// other family any whole string or table key equal to its name counts, since a new setting is
/// found with no list to update: a field that only happens to hold the same text is shown too,
/// and a person judges.
///
/// # Errors
///
/// [`RosterErrorKind::Invalid`] when there is no such record, and as
/// [`definitions`](ConfigProvider::definitions) when anything cannot be read: an answer from part
/// of the configuration is no answer.
pub fn references_to(
    provider: &dyn ConfigProvider,
    record: ConfigRecord,
    scope: &ConfigScope,
    key: &str,
) -> Result<Vec<ConfigReference>, RosterError> {
    // A record that is its family's only one has no name for another to use.
    let named = !record.is_singleton() && !record.is_whole_file();
    let mut exists = false;
    let mut references = Vec::new();
    for held in provider.scopes()? {
        for family in ConfigRecord::ALL {
            for (other, definition) in provider.definitions(family, &held)?.records {
                if family == record && held == *scope && other == key {
                    exists = true;
                    continue;
                }
                if !named {
                    continue;
                }
                let mut places = Vec::new();
                // A loadout belongs to the Agent its key names.
                if record == ConfigRecord::Agent && family == ConfigRecord::Loadout && other == key
                {
                    places.push(String::new());
                }
                if record == ConfigRecord::Fragment {
                    // A role's policy names a fragment inside its text.
                    if family == ConfigRecord::Role
                        && definition
                            .get_str("policy")
                            .is_some_and(|policy| policy_names_fragment(policy, key))
                    {
                        places.push("policy".to_owned());
                    }
                } else if record == ConfigRecord::Secret {
                    secret_places(family, definition.value(), key, "", &mut places);
                } else {
                    // A secret, or an instance's credential, names an instance as its `provider`.
                    let skip: &[&str] = if record == ConfigRecord::SecretProvider {
                        &[]
                    } else {
                        &NOT_RECORD_NAMES
                    };
                    places_naming(definition.value(), key, "", skip, &mut places);
                }
                places.dedup();
                references.extend(places.into_iter().map(|path| ConfigReference {
                    record: family,
                    scope: held.clone(),
                    key: other.clone(),
                    path,
                }));
            }
        }
    }
    if !exists {
        return Err(error(format!("no {record} record {key:?} at {scope}")));
    }
    Ok(references)
}

/// The families in the order an import stores them, so each refers only to records already
/// stored: roles before the Agents that hold them, Agents before the Operations that name them.
pub const IMPORT_ORDER: [ConfigRecord; 26] = [
    ConfigRecord::Roster,
    ConfigRecord::Registry,
    ConfigRecord::Fragment,
    ConfigRecord::Role,
    ConfigRecord::Cover,
    ConfigRecord::Assistant,
    ConfigRecord::Agent,
    ConfigRecord::Operation,
    ConfigRecord::Theater,
    ConfigRecord::Sandbox,
    ConfigRecord::Mcp,
    ConfigRecord::SecretProvider,
    ConfigRecord::Secret,
    ConfigRecord::Overlay,
    ConfigRecord::Pool,
    ConfigRecord::Loadout,
    ConfigRecord::Cables,
    ConfigRecord::Plugin,
    ConfigRecord::Station,
    ConfigRecord::Tls,
    ConfigRecord::Access,
    ConfigRecord::OperationAccess,
    ConfigRecord::Unex,
    ConfigRecord::Compartment,
    ConfigRecord::Review,
    ConfigRecord::Charge,
];

/// One family's records as the part of its family file they make: `[name.<key>]` tables, a
/// singleton's `[name]` table, a whole file, or `[[library]]` entries.
fn family_value(
    record: ConfigRecord,
    records: impl IntoIterator<Item = (String, StoredRecord)>,
) -> Map {
    let mut document = Map::new();
    let records: Vec<(String, StoredRecord)> = records.into_iter().collect();
    if records.is_empty() {
        return document;
    }
    if record.is_whole_file() {
        return records
            .into_iter()
            .next()
            .and_then(|(_, whole)| whole.map().cloned())
            .unwrap_or(document);
    }
    let value: Value = if record == ConfigRecord::Plugin {
        let mut entries = List::new();
        for (key, definition) in records {
            entries.push(definition.with("file", key.as_str()).value().clone());
        }
        entries.into()
    } else if record.is_singleton() {
        records.into_iter().next().map_or_else(
            || Map::new().into(),
            |(_, definition)| definition.value().clone(),
        )
    } else {
        let mut table = Map::new();
        for (key, definition) in records {
            table.set(&key, definition.value().clone());
        }
        table.into()
    };
    let name = if record == ConfigRecord::Plugin {
        "library"
    } else {
        record.name()
    };
    document.set(name, value);
    document
}

/// The family whose route kind is `kind`: its name or the plural (`charge`, `charges`).
pub fn family_of_kind(kind: &str) -> Option<ConfigRecord> {
    ConfigRecord::ALL.into_iter().find(|record| {
        let name = record.name();
        kind == name
            || kind
                .strip_prefix(name)
                .is_some_and(|rest| rest == "s" || rest == "es")
    })
}

/// `records` of `record` as the tables of an applicable document: `[name.<key>]` tables, a
/// singleton's or whole-file family's `[name]` table, `[[library]]` entries for plugins. The
/// inverse of [`document_records`].
pub fn document_tables(
    record: ConfigRecord,
    records: impl IntoIterator<Item = (String, StoredRecord)>,
) -> StoredRecord {
    let records: Vec<_> = records.into_iter().collect();
    let tables = if record.is_whole_file() {
        let mut document = Map::new();
        if let Some((_, whole)) = records.into_iter().next() {
            document.set(record.name(), whole.value().clone());
        }
        document
    } else {
        family_value(record, records)
    };
    StoredRecord::from_value(&tables.into()).unwrap_or_default()
}

/// The families that decide whom a Station or the gateway trusts: a record that loosens one of
/// them is confirmed by a person before it is stored.
pub const TRUST_ROOT: [ConfigRecord; 5] = [
    ConfigRecord::Plugin,
    ConfigRecord::Tls,
    ConfigRecord::Cables,
    ConfigRecord::Unex,
    ConfigRecord::Station,
];

/// What `records` of a [`TRUST_ROOT`] family give up against the built-in defaults, one line
/// each, worded for a person; for the pool family, the reach a pool gives Moneypenny's runs
/// (which a person who edits pools may set without holding `config.manage` on `config:assistant`).
/// Empty for any other family, and for records the family does not accept (the provider refuses
/// those when they are stored).
pub fn record_weakenings(record: ConfigRecord, records: &[(String, StoredRecord)]) -> Vec<String> {
    let first = records.first().map(|(_, definition)| definition);
    match record {
        ConfigRecord::Cables => first
            .and_then(|definition| cable_config(definition).ok())
            .map(|cables| cables.weakenings())
            .unwrap_or_default(),
        ConfigRecord::Plugin => pin_set(records.iter().cloned())
            .map(|pins| pins.weakenings())
            .unwrap_or_default(),
        ConfigRecord::Unex => first
            .and_then(|definition| definition.read::<UnexRecord>().ok())
            .map(|unex| unex.weakenings())
            .unwrap_or_default(),
        ConfigRecord::Station => first
            .and_then(|definition| definition.read::<StationRuntime>().ok())
            .map(|station| station.weakenings())
            .unwrap_or_default(),
        #[cfg(feature = "station-tls")]
        ConfigRecord::Tls => first
            .and_then(|definition| definition.read::<TlsPolicy>().ok())
            .map(|policy| {
                policy
                    .non_defaults_against(&coqui_peer_tls::Policy::default())
                    .into_iter()
                    .map(|weakening| {
                        format!(
                            "tls.{} = {} (default {})",
                            weakening.setting, weakening.value, weakening.default
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ConfigRecord::Pool => records
            .iter()
            .flat_map(|(key, definition)| {
                crate::directorates::q::pool_record_weakenings(key, definition)
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The records of the configuration document `text` of a file named `path`
/// ([`document_records`]): its extension and first line choose the format, unless `format`
/// names one. A document named for a whole-file family's file (`access.toml`) with no table of
/// that family's name is the record itself.
///
/// # Errors
///
/// [`RosterErrorKind::Invalid`] naming the key or position the document is refused at, never
/// its values.
pub fn parse_document(
    path: &Path,
    format: Option<crate::bootstrap::format::Format>,
    text: &str,
) -> Result<Vec<(ConfigRecord, String, StoredRecord)>, RosterError> {
    let in_file = |reason: &dyn fmt::Display| error(format!("{}: {reason}", path.display()));
    let document = match format {
        Some(format) => crate::bootstrap::format::parse_as(format, text),
        None => crate::bootstrap::format::parse(path, text),
    }
    .map_err(|reason| in_file(&reason))?;
    document_records(&whole_file_family(path, document)).map_err(|reason| in_file(&reason))
}

/// A document named for a whole-file family's file (`access.toml`, `tls.yaml`) that holds no
/// table of that family's name is the record itself, as a family file is laid out.
fn whole_file_family(path: &Path, document: Value) -> Value {
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    let record = ConfigRecord::ALL
        .into_iter()
        .find(|record| record.is_whole_file() && Some(record.file()) == stem);
    match record {
        Some(record)
            if TryAsRef::<Map>::try_as_ref(&document)
                .is_some_and(|whole| !whole.contains_key(record.name())) =>
        {
            let mut wrapped = Map::new();
            wrapped.set(record.name(), document);
            wrapped.into()
        }
        _ => document,
    }
}

/// Tables and family files a release renamed, old name first: the old one is refused by name,
/// never ignored, so a deployment applying what it kept sees why nothing took effect.
pub(crate) const RENAMED_TABLES: [(&str, &str); 1] = [("watch", "charge")];

/// Family files renamed with them, old stem first.
pub(crate) const RENAMED_FILES: [(&str, &str); 1] = [("watches", "charges")];

/// The refusal of a table no family has: the rename that explains it when there is one.
pub(crate) fn unknown_table(name: &str) -> RosterError {
    match RENAMED_TABLES.iter().find(|(old, _)| *old == name) {
        Some((old, new)) => error(format!("`[{old}]` is now `[{new}]`")),
        None => error(format!("unknown table `{name}`")),
    }
}

/// The records a configuration document holds, in the order they are stored. Each top-level
/// table names a family: a table family's entries are its records, a singleton's or
/// whole-file family's table is its one record, and `[[library]]` entries are `plugin` records
/// keyed by their `file`.
///
/// # Errors
///
/// [`RosterErrorKind::Invalid`] naming the table for anything else, and for a record given
/// twice.
pub fn document_records(
    document: &Value,
) -> Result<Vec<(ConfigRecord, String, StoredRecord)>, RosterError> {
    let document = in_key_order(document);
    let Some(document) = TryAsRef::<Map>::try_as_ref(&document) else {
        return Err(error("the document is not a table".to_owned()));
    };
    let mut found: BTreeMap<(usize, String), (ConfigRecord, StoredRecord)> = BTreeMap::new();
    let mut add = |record: ConfigRecord, key: String, value: &Value| {
        let order = IMPORT_ORDER
            .iter()
            .position(|other| *other == record)
            .unwrap_or(IMPORT_ORDER.len());
        let value = StoredRecord::from_value(value)
            .map_err(|reason| error(format!("{record} {key:?}: {reason}")))?;
        if found
            .insert((order, key.clone()), (record, value))
            .is_some()
        {
            return Err(error(format!("{record} {key:?} is given twice")));
        }
        Ok(())
    };
    for entry in document.iter() {
        let (name, value) = (entry.key(), entry.value());
        if name == "library" {
            let Some(libraries) = TryAsRef::<List>::try_as_ref(value) else {
                return Err(error("`library` is not an array of tables".to_owned()));
            };
            for library in libraries.iter() {
                let Some(mut library) = TryAsRef::<Map>::try_as_ref(library).cloned() else {
                    return Err(error("a [[library]] entry is not a table".to_owned()));
                };
                let file = library
                    .remove("file")
                    .and_then(|file| <&str>::try_from(&file).ok().map(str::to_owned));
                let Some(file) = file else {
                    return Err(error("a [[library]] entry names no file".to_owned()));
                };
                add(ConfigRecord::Plugin, file, &library.into())?;
            }
            continue;
        }
        let record = ConfigRecord::from_name(name)
            .filter(|record| *record != ConfigRecord::Plugin)
            .ok_or_else(|| unknown_table(name))?;
        let Some(entries) = TryAsRef::<Map>::try_as_ref(value) else {
            return Err(error(format!("`{name}` is not a table")));
        };
        if record.is_singleton() {
            add(record, ConfigRecord::SINGLETON_KEY.to_owned(), value)?;
            continue;
        }
        for entry in entries.iter() {
            let (key, definition) = (entry.key(), entry.value());
            if TryAsRef::<Map>::try_as_ref(definition).is_none() {
                return Err(error(format!("`{name}.{key}` is not a table")));
            }
            add(record, key.to_owned(), definition)?;
        }
    }
    Ok(found
        .into_iter()
        .map(|((_, key), (record, value))| (record, key, value))
        .collect())
}

/// Writes `bytes` to `path`, readable by its owner only on Unix: an exported family may hold
/// a credential.
#[cfg(test)]
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
impl Roster {
    /// The roster of the family files in `root`, whatever their format, read as a Station reads
    /// them and refused whole when one record is invalid.
    pub(crate) fn read_dir(root: impl AsRef<Path>) -> Result<Self, RosterError> {
        FileProvider::new(root.as_ref())
            .load("")
            .map(|snapshot| snapshot.roster)
    }
}

/// Writes every family of every scope `provider` holds into `dir` as TOML family files, laid
/// out as a [`FileProvider`] reads them, and returns how many files it wrote. Files are
/// readable by their owner only on Unix.
///
/// # Errors
///
/// As [`ConfigProvider::definitions`]; `Unavailable` when a file cannot be written.
#[cfg(test)]
pub(crate) fn export(provider: &dyn ConfigProvider, dir: &Path) -> Result<usize, RosterError> {
    let mut written = 0;
    for scope in provider.scopes()? {
        let target = match &scope {
            ConfigScope::Global => dir.to_path_buf(),
            ConfigScope::Station(id) if ConfigScope::is_plain(id) => dir.join("stations").join(id),
            ConfigScope::Station(id) => {
                return Err(error(format!("station:{id} cannot name a directory")));
            }
        };
        let mut files: BTreeMap<&'static str, Map> = BTreeMap::new();
        for record in ConfigRecord::ALL {
            let records = provider.definitions(record, &scope)?.records;
            if records.is_empty() {
                continue;
            }
            let file = files.entry(record.file()).or_default();
            for entry in family_value(record, records).iter() {
                file.set(entry.key(), entry.value().clone());
            }
        }
        for (stem, document) in files {
            let document = StoredRecord::from_value(&document.into())
                .map_err(|reason| error(format!("{stem}: {reason}")))?;
            let text = crate::bootstrap::format::to_string(
                crate::bootstrap::format::Format::Toml,
                &document,
            )
            .map_err(|reason| error(format!("{stem}: {reason}")))?;
            let path = target.join(format!("{stem}.toml"));
            std::fs::create_dir_all(&target)
                .and_then(|()| write_private(&path, text.as_bytes()))
                .map_err(|failure| {
                    error_of(
                        RosterErrorKind::Unavailable,
                        format!("{}: {failure}", path.display()),
                    )
                })?;
            written += 1;
        }
    }
    Ok(written)
}

/// Opens the configuration provider at `location`: `sqlite:PATH` (or `sqlite://PATH`) or a
/// `postgres://` URL for a `SqlProvider`, anything else a [`FileProvider`] directory.
///
/// # Errors
///
/// `Unsupported` for a SQL location when this build lacks its cargo feature (`sqlite`,
/// `postgres`); the database's error when it cannot be opened. A directory is not read
/// until it is loaded.
pub fn open(location: &str) -> io::Result<Arc<dyn ConfigProvider>> {
    #[cfg(any(feature = "sqlite", feature = "postgres"))]
    return crate::directorates::registry::sql::SqlOptions::default().open_config(location);
    #[cfg(not(any(feature = "sqlite", feature = "postgres")))]
    if crate::bootstrap::is_sql_location(location) {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this build of ai6 has no SQL configuration support (cargo features `sqlite`, `postgres`)",
        ))
    } else {
        Ok(Arc::new(FileProvider::new(location)))
    }
}

#[cfg(any(feature = "sqlite", feature = "postgres"))]
impl crate::directorates::registry::sql::SqlOptions {
    /// As [`open`], connecting a SQL provider with these options (password, timeouts).
    ///
    /// # Errors
    ///
    /// As [`open`].
    pub fn open_config(&self, location: &str) -> io::Result<Arc<dyn ConfigProvider>> {
        if crate::bootstrap::is_sql_location(location) {
            Ok(Arc::new(self.open_sql_config(location)?))
        } else {
            Ok(Arc::new(FileProvider::new(location)))
        }
    }
}

/// Each family's records by key, at one scope or in one Station's view.
pub(crate) type Layer = BTreeMap<ConfigRecord, BTreeMap<String, StoredRecord>>;

/// `station`'s records over `global`'s, key by key.
pub(crate) fn merged(global: &Layer, station: &Layer) -> Layer {
    let mut view = global.clone();
    for (record, records) in station {
        let family = view.entry(*record).or_default();
        for (key, definition) in records {
            family.insert(key.clone(), definition.clone());
        }
    }
    view
}

/// Refuses a record a family does not take at `scope`, or a singleton with another key.
pub(crate) fn check_placement(
    record: ConfigRecord,
    scope: &ConfigScope,
    key: &str,
    source: &dyn fmt::Display,
) -> Result<(), RosterError> {
    if *scope != ConfigScope::Global && !record.station_scoped() {
        return Err(error(format!(
            "{source}: {record} records are global; {scope} cannot have one"
        )));
    }
    if record.is_singleton() && key != ConfigRecord::SINGLETON_KEY {
        return Err(error(format!(
            "{source}: the {record} record is keyed {:?}, not {key:?}",
            ConfigRecord::SINGLETON_KEY
        )));
    }
    Ok(())
}

/// [`assemble`] for a provider's `load`: a view some of whose records cannot be read is built
/// without them, and the snapshot names them in `refused`. Only a record that is refused alone
/// is left out; a view that still fails without them fails as a whole, with the first error.
pub(crate) fn assemble_loading(
    revision: ConfigRevision,
    view: &Layer,
    source: &dyn fmt::Display,
) -> Result<ConfigSnapshot, RosterError> {
    let first = match assemble(revision, view, source) {
        Ok(snapshot) => return Ok(snapshot),
        Err(first) => first,
    };
    let (kept, refused) = unreadable::without_unreadable(view, source);
    if refused.is_empty() {
        return Err(first);
    }
    match assemble(revision, &kept, source) {
        Ok(mut snapshot) => {
            snapshot.refused = refused;
            Ok(snapshot)
        }
        Err(_) => Err(first),
    }
}

/// Builds and checks the configuration of one view: the roster, every Agent resolved, and the
/// settings.
pub(crate) fn assemble(
    revision: ConfigRevision,
    view: &Layer,
    source: &dyn fmt::Display,
) -> Result<ConfigSnapshot, RosterError> {
    let registry = registry_record(view).map_err(|reason| error(format!("{source}: {reason}")))?;
    let limits = &registry.provider;
    let family = |record: ConfigRecord| -> Vec<(String, StoredRecord)> {
        view.get(&record)
            .map(|records| {
                records
                    .iter()
                    .map(|(key, definition)| (key.clone(), definition.clone()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut covers = Covers::default();
    for (name, definition) in family(ConfigRecord::Cover) {
        covers.insert(
            cover_from(name, &definition).map_err(|reason| error(format!("{source}: {reason}")))?,
        );
    }
    let assistant = family(ConfigRecord::Assistant)
        .into_iter()
        .next()
        .map(|(_, definition)| definition);
    let settings = family(ConfigRecord::Roster)
        .into_iter()
        .next()
        .map(|(_, definition)| definition);
    let mut roster = roster_from_definitions(
        RosterDefinitions {
            operations: family(ConfigRecord::Operation),
            agents: family(ConfigRecord::Agent),
            roles: family(ConfigRecord::Role),
            fragments: family(ConfigRecord::Fragment),
            reviews: family(ConfigRecord::Review),
            charges: family(ConfigRecord::Charge),
            assistant,
            settings,
        },
        covers,
        source,
    )?;
    roster
        .check_agents()
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    let theaters = Theaters::from_records(family(ConfigRecord::Theater))
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    let mut loadout_tables = Map::new();
    for record in [
        ConfigRecord::Loadout,
        ConfigRecord::Sandbox,
        ConfigRecord::Mcp,
        ConfigRecord::Overlay,
        ConfigRecord::Secret,
        ConfigRecord::SecretProvider,
        ConfigRecord::Pool,
    ] {
        let entries = family(record);
        if !entries.is_empty() {
            let mut table = Map::new();
            for (key, definition) in entries {
                table.set(&key, definition.value().clone());
            }
            loadout_tables.set(record.name(), table);
        }
    }
    let loadouts = if loadout_tables.is_empty() {
        LoadoutCatalog::default()
    } else {
        let tables = StoredRecord::from_value(&loadout_tables.into())
            .map_err(|reason| error(format!("{source}: loadouts: {reason}")))?;
        LoadoutCatalog::from_records(&tables, limits)
            .map_err(|reason| error(format!("{source}: loadouts: {reason}")))?
    };
    let singleton = |record| {
        view.get(&record)
            .and_then(|records| records.values().next())
    };
    let cables = singleton(ConfigRecord::Cables)
        .map(cable_config)
        .transpose()
        .map_err(|reason| error(format!("{source}: cables: {reason}")))?
        .unwrap_or_default();
    let libraries = family(ConfigRecord::Plugin);
    let pins = if libraries.is_empty() {
        None
    } else {
        Some(pin_set(libraries).map_err(|reason| error(format!("{source}: plugin: {reason}")))?)
    };
    let station = match family(ConfigRecord::Station).into_iter().next() {
        Some((_, definition)) => {
            let station = definition
                .read::<StationRuntime>()
                .map_err(|reason| error(format!("{source}: station: {reason}")))?;
            station
                .validate()
                .map_err(|reason| error(format!("{source}: {reason}")))?;
            station
        }
        None => StationRuntime::default(),
    };
    if let Some(base) = station.ops.base.as_deref() {
        roster.rebase_operations(Path::new(base));
    }
    #[cfg(feature = "station-tls")]
    let tls = singleton(ConfigRecord::Tls)
        .map(StoredRecord::read::<TlsPolicy>)
        .transpose()
        .map_err(|reason| error(format!("{source}: tls: {reason}")))?
        .map(TlsPolicy::into_inner);
    let access = singleton(ConfigRecord::Access)
        .map(|definition| {
            AccessPolicy::check_bytes(definition.text().len(), limits.access_policy_bytes)
                .map_err(|reason| reason.to_string())?;
            let policy =
                AccessPolicy::from_record(definition).map_err(|reason| reason.to_string())?;
            compile(&policy, &[]).map_err(|reason| reason.to_string())?;
            Ok::<_, String>(policy)
        })
        .transpose()
        .map_err(|reason| error(format!("{source}: access: {reason}")))?;
    let mut operation_access = BTreeMap::new();
    for (operation, definition) in family(ConfigRecord::OperationAccess) {
        let record = OperationAccess::from_record(&definition).map_err(|reason| {
            error(format!(
                "{source}: operation_access {operation:?}: {reason}"
            ))
        })?;
        operation_access.insert(operation, record);
    }
    let unex = match family(ConfigRecord::Unex).into_iter().next() {
        Some((_, definition)) => definition
            .read::<UnexRecord>()
            .map_err(|reason| error(format!("{source}: unex: {reason}")))?,
        None => UnexRecord::default(),
    };
    let compartments = Compartments::from_records(family(ConfigRecord::Compartment))
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    compartments
        .compile(&roster)
        .map_err(|reason| error(format!("{source}: {reason}")))?;
    let fingerprints = ConfigRecord::ALL
        .into_iter()
        .map(|record| (record, fingerprint(view, record)))
        .collect();
    Ok(ConfigSnapshot {
        refused: Vec::new(),
        revision,
        roster,
        settings: Settings {
            theaters,
            loadouts,
            cables,
            pins,
            station,
            #[cfg(feature = "station-tls")]
            tls,
            access,
            operation_access,
            unex,
            compartments,
            registry: registry.clone(),
            limits: registry.provider.clone(),
        },
        fingerprints,
    })
}

/// The digest of one family's records in `view`: the SHA-256 of the records' JSON text, so the
/// text, and with it the digest, must not change with how the records are held.
fn fingerprint(view: &Layer, record: ConfigRecord) -> [u8; 32] {
    let text = serde_json::to_string(&view.get(&record)).unwrap_or_default();
    Sha256::digest(text.as_bytes()).into()
}

pub(crate) fn cable_config(definition: &StoredRecord) -> Result<CableConfig, String> {
    let cables = definition
        .read::<CableConfig>()
        .map_err(|reason| format!("invalid Cable config: {reason}"))?;
    cables.validate().map_err(|reason| reason.to_string())?;
    Ok(cables)
}

fn pin_set(records: impl IntoIterator<Item = (String, StoredRecord)>) -> Result<PinSet, String> {
    let mut library = List::new();
    for (key, definition) in records {
        library.push(definition.with("file", key.as_str()).value().clone());
    }
    let mut document = Map::new();
    document.set("library", library);
    let pins = records::from_value::<PinSet>(&document.into())?;
    pins.validate()?;
    Ok(pins)
}

/// Configuration kept in memory, built in code. Its revision counts the replacements.
pub struct MemoryProvider {
    state: Mutex<(u64, Roster, Settings)>,
}

impl fmt::Debug for MemoryProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MemoryProvider")
            .finish_non_exhaustive()
    }
}

impl MemoryProvider {
    /// A provider holding `roster` and default settings at revision 0, the same for every
    /// Station.
    pub fn new(roster: Roster) -> Self {
        Self {
            state: Mutex::new((0, roster, Settings::default())),
        }
    }

    /// This provider with `settings` instead of the defaults; their `limits` decide how
    /// much of the access policy [`Settings::access_policy`] reads.
    #[must_use]
    pub fn settings(self, settings: Settings) -> Self {
        let mut state = self
            .state
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        state.2 = settings;
        Self {
            state: Mutex::new(state),
        }
    }

    /// This provider with its settings' `limits` replaced.
    #[must_use]
    pub fn limits(self, limits: ConfigLimits) -> Self {
        let mut state = self
            .state
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        state.2.limits = limits;
        Self {
            state: Mutex::new(state),
        }
    }

    /// Replaces the roster, keeping the settings; the provider moves to its next revision.
    pub fn replace(&self, roster: Roster) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.0 += 1;
        state.1 = roster;
    }

    /// Replaces the roster and the settings; the provider moves to its next revision.
    pub fn replace_all(&self, roster: Roster, settings: Settings) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.0 += 1;
        state.1 = roster;
        state.2 = settings;
    }
}

impl ConfigProvider for MemoryProvider {
    fn load(&self, _station: &str) -> Result<ConfigSnapshot, RosterError> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(ConfigSnapshot::new(
            ConfigRevision::new(state.0),
            state.1.clone(),
            state.2.clone(),
        ))
    }

    fn revision(&self, _station: &str) -> Result<ConfigRevision, RosterError> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(ConfigRevision::new(state.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::m::roster::{Agent, AgentRole, Operation};

    fn roster(agent: &str) -> Roster {
        let mut operation = Operation::new("G");
        operation.roster = vec![agent.to_owned()];
        let mut officer = Agent::new(agent);
        officer.handler = Some("mock-agent".to_owned());
        officer.roles = vec!["case-officer".to_owned()];
        Roster::builder()
            .operation(operation)
            .agent(officer)
            .role(AgentRole::new(
                "case-officer",
                "Runs a Mission end to end.",
                "Report to M.",
            ))
            .build()
            .unwrap()
    }

    fn formats<T: PartialEq + fmt::Debug>(
        record: ConfigRecord,
        texts: [&str; 3],
        select: impl Fn(Settings) -> T,
    ) -> T {
        let [json, yaml, toml] = std::array::from_fn(|index| {
            let extension = ["json", "yaml", "toml"][index];
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join(format!("{}.{extension}", record.file()));
            std::fs::write(&path, texts[index]).unwrap();
            let snapshot = FileProvider::new(root.path()).load("").unwrap();
            assert!(
                snapshot.refused.is_empty(),
                "{extension}: {:?}",
                snapshot.refused
            );
            select(snapshot.settings)
        });
        assert_eq!(json, yaml);
        assert_eq!(json, toml);
        json
    }

    fn record_value<T: guatiao::FromValue + guatiao::Schema>(text: &str) -> T {
        assert!(T::schema().is_ok());
        crate::bootstrap::format::read(Path::new("record.json"), text).unwrap()
    }

    #[test]
    fn record_sizes_are_checked_on_the_compact_json() {
        use super::stored::rec;
        use serde_json::json;

        for (record, key, definition, document, setting, refusal) in [
            (
                ConfigRecord::Access,
                ConfigRecord::SINGLETON_KEY,
                rec(json!({"role": {"reader": {"actions": ["mission.read"]}}})),
                json!({"role": {"reader": {"actions": ["mission.read"]}}}),
                "access_policy_bytes",
                "access policy exceeds",
            ),
            (
                ConfigRecord::Loadout,
                "007",
                rec(json!({"secrets": ["token"]})),
                json!({"loadout": {"007": {"secrets": ["token"]}}}),
                "loadout_bytes",
                "Q Branch loadout exceeds its size limit",
            ),
        ] {
            let bytes = document.to_string().len();
            let view = |bound| {
                Layer::from([
                    (
                        record,
                        BTreeMap::from([(key.to_owned(), definition.clone())]),
                    ),
                    (
                        ConfigRecord::Registry,
                        BTreeMap::from([(
                            ConfigRecord::SINGLETON_KEY.to_owned(),
                            rec(json!({"provider": {setting: bound}})),
                        )]),
                    ),
                ])
            };
            assert!(assemble(ConfigRevision::new(0), &view(bytes), &"test").is_ok());
            let refused = assemble(ConfigRevision::new(0), &view(bytes - 1), &"test")
                .unwrap_err()
                .to_string();
            assert!(refused.contains(refusal), "{refused}");
        }
    }

    #[test]
    fn cable_records_have_one_value_across_file_formats() {
        let json = r#"{"channels":{"desk":["007","007"]},"grants":[{"agent":"007","action":"send","scope":"channel","name":"desk"}],"max_fanout":7}"#;
        let cables = formats(
            ConfigRecord::Cables,
            [
                json,
                "max_fanout: 7\nchannels: {desk: ['007', '007']}\ngrants: [{agent: '007', action: send, scope: channel, name: desk}]",
                "max_fanout = 7\n[channels]\ndesk = ['007', '007']\n[[grants]]\nagent = '007'\naction = 'send'\nscope = 'channel'\nname = 'desk'",
            ],
            |settings| settings.cables,
        );
        assert_eq!(cables, record_value::<CableConfig>(json));
        assert_eq!(cables.channels()["desk"].len(), 1);
        assert_eq!(cables.max_fanout(), 7);
        assert_eq!(
            cable_config(&stored::rec(serde_json::json!({"max_fanout": 0}))).unwrap_err(),
            "Cable config limits must be positive, with default_ttl within max_ttl"
        );
    }

    #[test]
    fn plugin_records_have_one_value_across_file_formats() {
        let pin = format!("sha256:{}", "ab".repeat(32));
        let json = format!(r#"{{"library":[{{"file":"provider.so","pin":"{pin}"}}]}}"#);
        let pins = formats(
            ConfigRecord::Plugin,
            [
                &json,
                &format!("library: [{{file: provider.so, pin: '{pin}'}}]"),
                &format!("[[library]]\nfile = 'provider.so'\npin = '{pin}'"),
            ],
            |settings| settings.pins.unwrap(),
        );
        assert_eq!(pins, record_value::<PinSet>(&json));
        assert_eq!(pins.libraries[0].pin.unwrap().to_string(), pin);
        assert_eq!(
            pin_set([("provider.so".to_owned(), stored::rec(serde_json::json!({})))]).unwrap_err(),
            "library provider.so names no pin or publisher"
        );
    }

    #[test]
    fn access_records_have_one_value_across_file_formats() {
        let json = r#"{"role":{"reader":{"actions":["mission.read"]}},"rule":[{"subject":"account:reader","scope":"operation:sample","role":"reader"}]}"#;
        let access = formats(
            ConfigRecord::Access,
            [
                json,
                "role: {reader: {actions: [mission.read]}}\nrule: [{subject: 'account:reader', scope: 'operation:sample', role: reader}]",
                "[role.reader]\nactions = ['mission.read']\n[[rule]]\nsubject = 'account:reader'\nscope = 'operation:sample'\nrole = 'reader'",
            ],
            |settings| settings.access.unwrap(),
        );
        assert_eq!(access, record_value::<AccessPolicy>(json));
        assert!(access.rules[0].propagate);
    }

    #[test]
    fn loadout_records_have_one_value_across_file_formats() {
        let json = r#"{"loadout":{"007":{"mcp":["files"],"secrets":["token"]}},"mcp":{"files":{"command":["files"]}},"secret":{"token":{"provider":"test","key":"token","path":"example"}}}"#;
        let loadouts = formats(
            ConfigRecord::Loadout,
            [
                json,
                "loadout: {'007': {mcp: [files], secrets: [token]}}\nmcp: {files: {command: [files]}}\nsecret: {token: {provider: test, key: token, path: example}}",
                "[loadout.007]\nmcp = ['files']\nsecrets = ['token']\n[mcp.files]\ncommand = ['files']\n[secret.token]\nprovider = 'test'\nkey = 'token'\npath = 'example'",
            ],
            |settings| settings.loadouts,
        );
        assert_eq!(loadouts, record_value::<LoadoutCatalog>(json));
        let agent = loadouts.for_agent("007").unwrap();
        assert_eq!(loadouts.servers_for(agent).unwrap().len(), 1);
        assert!(loadouts.knows_secret("token"));
    }

    #[cfg(feature = "station-tls")]
    #[test]
    fn tls_records_have_one_value_across_file_formats() {
        let json = r#"{"tls_versions":["1.3"],"waiting":{"rerecord":"250ms"}}"#;
        let tls = formats(
            ConfigRecord::Tls,
            [
                json,
                "tls_versions: ['1.3']\nwaiting: {rerecord: 250ms}",
                "tls_versions = ['1.3']\n[waiting]\nrerecord = '250ms'",
            ],
            |settings| settings.tls.unwrap(),
        );
        assert_eq!(tls, record_value::<TlsPolicy>(json).into_inner());
        assert_eq!(tls.waiting.rerecord.as_millis(), 250);
    }

    #[test]
    fn a_memory_provider_reports_each_replacement_once() {
        let provider = MemoryProvider::new(roster("007"));
        let first = provider.load("").unwrap();
        assert_eq!(first.roster.agent(Some("G"), "007").unwrap().id, "007");
        assert!(
            provider
                .changes_since("", first.revision)
                .unwrap()
                .is_none()
        );

        provider.replace(roster("008"));
        let second = provider.changes_since("", first.revision).unwrap().unwrap();
        assert_ne!(second.revision, first.revision);
        assert!(second.roster.agent(Some("G"), "007").is_err());
        assert_eq!(second.roster.agent(Some("G"), "008").unwrap().id, "008");
        assert!(
            provider
                .changes_since("", second.revision)
                .unwrap()
                .is_none()
        );
    }

    #[cfg(feature = "station-tls")]
    #[test]
    fn the_tls_record_is_read_over_the_library_default_and_names_its_non_defaults() {
        let settings = |document: Option<serde_json::Value>| {
            let mut view = Layer::new();
            if let Some(document) = document {
                view.insert(
                    ConfigRecord::Tls,
                    BTreeMap::from([(
                        ConfigRecord::SINGLETON_KEY.to_owned(),
                        stored::rec(document),
                    )]),
                );
            }
            assemble(ConfigRevision::new(0), &view, &"test").map(|snapshot| snapshot.settings)
        };
        let default = coqui_peer_tls::Policy::default();
        assert_eq!(settings(None).unwrap().tls_policy().unwrap(), default);
        let read = settings(Some(serde_json::json!({
            "tls_versions": ["1.3"],
            "cipher_profiles": ["fips-140-3-compliant"],
        })))
        .unwrap()
        .tls_policy()
        .unwrap();
        assert_eq!(read.cipher_profiles.len(), 1);
        assert_eq!(read.cipher_profiles[0].as_str(), "fips-140-3-compliant");
        let named: Vec<_> = read
            .non_defaults_against(&default)
            .into_iter()
            .map(|difference| difference.setting)
            .collect();
        assert!(
            named.iter().any(|setting| setting == "tls_versions"),
            "{named:?}"
        );
        // A reported setting prints as its type and text, the default beside it.
        let versions = read
            .non_defaults_against(&default)
            .into_iter()
            .find(|difference| difference.setting == "tls_versions")
            .unwrap();
        assert_eq!(versions.value.to_string(), "[TlsVersion(1.3)]");
        assert_eq!(
            versions.default.to_string(),
            "[TlsVersion(1.2), TlsVersion(1.3)]"
        );
        let legacy = settings(Some(serde_json::json!({
            "pin_digests": ["sha256", "sha384", "sha512", "sha1"],
            "require_ems": false,
            "waiting": {"per_source": 4, "rerecord": 30},
        })))
        .unwrap()
        .tls_policy()
        .unwrap();
        assert_eq!(legacy.waiting.per_source, 4);
        // A duration is a number of seconds or a number with a unit, never `[secs, nanos]`.
        for (text, expected) in [
            (serde_json::json!("30s"), 30_000),
            (serde_json::json!("250ms"), 250),
            (serde_json::json!(30), 30_000),
        ] {
            let read = settings(Some(serde_json::json!({"waiting": {"rerecord": text}})))
                .unwrap()
                .tls_policy()
                .unwrap();
            assert_eq!(read.waiting.rerecord.as_millis(), expected);
        }
        assert!(settings(Some(serde_json::json!({"waiting": {"rerecord": [30, 0]}}))).is_err());
        assert!(!legacy.non_defaults_against(&default).is_empty());
        // The earlier policy keys are unknown now.
        for key in ["profile", "policy_version", "waiting_per_source"] {
            assert!(
                settings(Some(serde_json::json!({ key: "modern" }))).is_err(),
                "{key}"
            );
        }
    }

    #[test]
    fn scopes_have_a_text_form_and_families_know_where_they_apply() {
        assert_eq!(ConfigScope::Global.as_text(), "");
        assert_eq!(ConfigScope::of_station("a").as_text(), "station:a");
        assert_eq!(
            ConfigScope::parse("station:a"),
            Some(ConfigScope::of_station("a"))
        );
        assert_eq!(ConfigScope::parse(""), Some(ConfigScope::Global));
        assert_eq!(ConfigScope::parse("station:"), None);
        assert_eq!(ConfigScope::parse("hq"), None);
        for unsafe_id in ["station:..", "station:../x", "station:a/b", "station:C:x"] {
            assert_eq!(ConfigScope::parse(unsafe_id), None, "{unsafe_id}");
        }
        assert_eq!(ConfigScope::of_station(""), ConfigScope::Global);
        assert!(ConfigRecord::Plugin.station_scoped() && !ConfigRecord::Plugin.applies_live());
        assert!(!ConfigRecord::Agent.station_scoped() && ConfigRecord::Agent.applies_live());
        assert_eq!(
            ConfigRecord::from_name("assistant"),
            Some(ConfigRecord::Assistant)
        );
        assert!(
            check_placement(
                ConfigRecord::Agent,
                &ConfigScope::of_station("a"),
                "007",
                &"t"
            )
            .is_err()
        );
        assert!(
            check_placement(
                ConfigRecord::Assistant,
                &ConfigScope::Global,
                "assistant",
                &"t"
            )
            .is_err()
        );
    }

    #[test]
    fn a_kind_is_a_family_s_name_or_its_plural() {
        for (kind, record) in [
            ("charge", ConfigRecord::Charge),
            ("charges", ConfigRecord::Charge),
            ("agents", ConfigRecord::Agent),
            ("sandboxes", ConfigRecord::Sandbox),
            ("secret_providers", ConfigRecord::SecretProvider),
            ("secret", ConfigRecord::Secret),
            ("cables", ConfigRecord::Cables),
            ("access", ConfigRecord::Access),
        ] {
            assert_eq!(family_of_kind(kind), Some(record), "{kind}");
        }
        for kind in ["", "chargess", "secret_", "nothing", "agentss"] {
            assert_eq!(family_of_kind(kind), None, "{kind}");
        }
    }

    #[test]
    fn a_document_reads_into_records_in_the_order_they_are_stored_and_back() {
        let document = serde_json::json!({
            "charge": {"operation:G": {"agent": "007"}},
            "agent": {"007": {"handler": "mock-agent"}},
            "assistant": {"allow_elevated": false},
            "tls": {"min_version": "1.3"},
            "library": [{"file": "a.dll", "sha256": "00"}],
        });
        let records = document_records(&stored::doc(document.clone())).unwrap();
        let names: Vec<_> = records
            .iter()
            .map(|(record, key, _)| format!("{record}/{key}"))
            .collect();
        assert_eq!(
            names,
            [
                "assistant/settings",
                "agent/007",
                "plugin/a.dll",
                "tls/settings",
                "charge/operation:G"
            ]
        );
        assert_eq!(
            records[2].2,
            stored::rec(serde_json::json!({"sha256": "00"}))
        );
        let mut again = Map::new();
        for record in ConfigRecord::ALL {
            let held = records
                .iter()
                .filter(|(found, _, _)| *found == record)
                .map(|(_, key, definition)| (key.clone(), definition.clone()));
            let tables = document_tables(record, held);
            for entry in tables.map().into_iter().flat_map(Map::iter) {
                again.set(entry.key(), entry.value().clone());
            }
        }
        // The same keys and values; a record keeps the order it was written in.
        assert_eq!(
            in_key_order(&again.into()),
            in_key_order(&stored::doc(document))
        );
    }

    #[test]
    fn a_document_that_is_not_records_names_what_is_wrong() {
        for (document, reason) in [
            (
                serde_json::json!({"nothing": {"x": {}}}),
                "unknown table `nothing`",
            ),
            (serde_json::json!({"agent": []}), "`agent` is not a table"),
            (
                serde_json::json!({"agent": {"007": 3}}),
                "`agent.007` is not a table",
            ),
            (serde_json::json!({"library": [{}]}), "names no file"),
            (serde_json::json!([]), "not a table"),
            (
                serde_json::json!({"library": [{"file": "a"}, {"file": "a"}]}),
                "plugin \"a\" is given twice",
            ),
        ] {
            let error = document_records(&stored::doc(document))
                .unwrap_err()
                .to_string();
            assert!(error.contains(reason), "{reason}: {error}");
        }
    }

    #[test]
    fn a_parsed_document_takes_its_format_and_a_family_file_is_the_record() {
        let toml = "[charge.\"operation:G\"]\nagent = \"007\"\n";
        let yaml = "#!yaml\ncharge:\n  \"operation:G\":\n    agent: '007'\n";
        let json = r#"{"charge": {"operation:G": {"agent": "007"}}}"#;
        let expected = vec![(
            ConfigRecord::Charge,
            "operation:G".to_owned(),
            stored::rec(serde_json::json!({"agent": "007"})),
        )];
        assert_eq!(
            parse_document(Path::new("a.cfg"), None, toml).unwrap(),
            expected
        );
        assert_eq!(
            parse_document(Path::new("a.cfg"), None, yaml).unwrap(),
            expected
        );
        assert_eq!(
            parse_document(Path::new("a.json"), None, json).unwrap(),
            expected
        );
        // Whatever the name says, `format` decides.
        assert_eq!(
            parse_document(
                Path::new("a.cfg"),
                Some(crate::bootstrap::format::Format::Json),
                json
            )
            .unwrap(),
            expected
        );
        assert!(parse_document(Path::new("a.ini"), None, toml).is_err());
        let refused = parse_document(
            Path::new("a.cfg"),
            None,
            "[charge.x]\nagent = 1\nagent = 2\n",
        )
        .unwrap_err()
        .to_string();
        assert!(
            refused.contains("a.cfg") && refused.contains("duplicate key"),
            "{refused}"
        );

        // `access.toml` is the access record; the same text in `a.toml` is not a document.
        let access = "chief = [\"account:root\"]\n";
        let record = parse_document(Path::new("dir/access.toml"), None, access).unwrap();
        assert_eq!(record.len(), 1);
        assert_eq!(
            (record[0].0, record[0].1.as_str()),
            (ConfigRecord::Access, ConfigRecord::SINGLETON_KEY)
        );
        assert!(parse_document(Path::new("dir/a.toml"), None, access).is_err());
        assert_eq!(
            parse_document(Path::new("access.toml"), None, "[access]\nchief = []\n")
                .unwrap()
                .len(),
            1
        );
    }
}
