//! Guatiao provider discovery and construction for the daemon.

#[cfg(test)]
pub(crate) mod account_testing;
mod sources;
pub use sources::BundleLimits;
#[cfg(test)]
mod sources_tests;

use core::fmt;
use std::collections::BTreeMap;
use std::env::consts::DLL_EXTENSION;
use std::fs::{File, OpenOptions, TryLockError};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use coqui_access_kit::{CacheOptions, Cached};
use coqui_acp_api::AccountProvider;
use coqui_peer::PeerId;
use guatiao::library::{
    Declared, Instance, Kind, KindMismatch, Order, Registry, SearchPath, bundle_binary, probe,
    scan_path_with,
};
use guatiao::schema::read::{Kind as SchemaKind, SchemaRef};
use guatiao::{FromValue as _, Status, ToValue as _, Value};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use rustls_pki_types::PrivatePkcs8KeyDer;
use rustls_pki_types::pem::PemObject as _;
use serde::Serialize;
use sha2::Digest as _;

use crate::directorates::registry::bona_fides::{
    KeepVerified, LibraryPin, PinCheck, PinSet, PluginProfile, PublisherKey, library_pin,
    publisher_message,
};
use crate::provider_settings::ChosenSettings;
use crate::providers::{ACCOUNT_PROVIDER_KIND, FoundLibrary, ProviderEntry};

use crate::directorates::m::access::{
    Accounts, Authenticator, Authorizer, Directory, KIND_PREFIX, SignInPolicy,
};
use crate::directorates::q::ephemeral::TheaterProvider;
#[cfg(feature = "host-providers")]
use crate::directorates::q::host::ssh::SshReach;
use crate::directorates::q::host::{HostTransport, Reach, Sources, TheaterEnvironment};
use crate::directorates::q::safehouse::SafeHouseProvider;
use crate::directorates::q::secret_kind::SecretProvider;
use crate::directorates::q::terminal::{
    HarnessStdio, Terminal, TerminalOffer, TerminalRefusal, choose_terminal,
};
use crate::directorates::q::transport::TransportClient;
use crate::directorates::registry::sources::Source;
use crate::directorates::registry::tracker::Tracker;
use crate::directorates::section_00::agent::AgentHandler;
use agentic_host::{ExecSource, FilesSource, TerminalSource};

/// A loaded provider visible to the daemon.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderInfo {
    /// The provider ID configured by an Agent or Operation.
    pub id: String,
    /// A human-readable provider name.
    pub name: String,
    /// Why the provider is unavailable, if it reported a local restriction.
    pub unavailable: Option<String>,
}

/// What happened when the daemon scanned configured provider paths.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PluginScanSummary {
    /// The plugin profile the scan ran under: `strict`, `report` or `off`.
    pub profile: String,
    /// Guatiao libraries that loaded, by the path they were found at.
    pub loaded: Vec<String>,
    /// Candidate files skipped by the kind filter or scanner.
    pub skipped: Vec<String>,
    /// Provider libraries that failed to load.
    pub failed: Vec<String>,
    /// Plugin paths or directories the daemon could not inspect.
    pub unreadable: Vec<String>,
    /// Each AI6 provider library found, with its digest and what the pin set said.
    pub checked: Vec<LibraryCheck>,
    /// Libraries the `strict` profile did not load, and why.
    pub refused: Vec<String>,
    /// The libraries behind `refused` that a person could approve: each with its digest, the
    /// kinds it declares and who signed it, read without running it.
    pub found: Vec<FoundLibrary>,
    /// Every way the scan was looser than `strict` with every library pinned to its digest: the
    /// profile, each library that loaded unpinned or unmatched, SHA-1 pins, a publisher whose
    /// signature alone is enough.
    pub weakened: Vec<String>,
    /// Old verified copies this scan removed.
    pub verified_removed: Vec<String>,
    /// Old verified copies this scan left, with why: another process holds them, or they could
    /// not be removed. The next scan tries again.
    pub verified_held: Vec<String>,
    /// What a source file said about itself the first time it served (`isolation`, `home`), as
    /// `FILE: subject: words`: for example that the environment reaches an interpreter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// One AI6 provider library a scan found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LibraryCheck {
    /// Where it was found.
    pub path: String,
    /// Its `sha256:HEX` digest.
    pub digest: String,
    /// `accepted: pin sha256:..`, `accepted: publisher ed25519:..`, `unpinned` or
    /// `refused: <why>`.
    pub verdict: String,
    /// The verified copy it was handed to Guatiao as, under `strict`.
    pub loaded_from: Option<String>,
}

/// How [`PluginPolicy::scan`] checks the provider libraries it finds.
///
/// Under [`PluginProfile::Strict`] each library is read once, checked against the pin set,
/// and loaded from a copy written into `verified_dir` under its digest, never from where it
/// was found; under `Report` every library loads from where it was found and each one the
/// pin set does not accept is a weakening; under `Off` nothing is checked. A `Strict` scan then
/// removes the copies in `verified_dir` it did not load, as [`KeepVerified`] says: never one a
/// scan elsewhere is about to load or a running process has loaded.
#[derive(Debug, Clone)]
pub struct PluginPolicy {
    profile: PluginProfile,
    pins: PinSet,
    verified_dir: Option<PathBuf>,
    keep_verified: KeepVerified,
    source_settings: BTreeMap<String, guatiao::Map>,
    bundle_limits: BundleLimits,
}

impl Default for PluginPolicy {
    /// `report` with no pins: every library loads and each is listed as unpinned.
    fn default() -> Self {
        Self {
            profile: PluginProfile::Report,
            pins: PinSet::new(),
            verified_dir: None,
            keep_verified: KeepVerified::default(),
            source_settings: BTreeMap::new(),
            bundle_limits: BundleLimits::default(),
        }
    }
}

impl PluginPolicy {
    /// The policy for `pins` (`None` when the Station has no pin set), copying verified
    /// libraries into `verified_dir`. The profile is the pin set's own, else `strict` with
    /// a pin set and `report` without.
    pub fn new(pins: Option<PinSet>, verified_dir: impl Into<PathBuf>) -> Self {
        let profile = PluginProfile::default_for(pins.is_some());
        Self {
            profile,
            pins: pins.unwrap_or_default(),
            verified_dir: Some(verified_dir.into()),
            keep_verified: KeepVerified::default(),
            source_settings: BTreeMap::new(),
            bundle_limits: BundleLimits::default(),
        }
    }

    /// The policy for the pin set a command was given: `pins` when it names one, which must
    /// exist, else `default_pins`, which may be absent (no pin set: `report`). `profile`
    /// overrides the pin set's own; verified copies go to `verified_dir`.
    ///
    /// # Errors
    ///
    /// Returns an error when `pins` names a file that does not exist, or either file cannot
    /// be read or is not a valid pin set; the message names the file.
    pub fn load(
        pins: Option<&Path>,
        default_pins: Option<&Path>,
        profile: Option<PluginProfile>,
        verified_dir: impl Into<PathBuf>,
    ) -> std::io::Result<Self> {
        let named = |path: &Path, error: std::io::Error| {
            std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        };
        let set = match (pins, default_pins) {
            (Some(path), _) => match PinSet::load(path) {
                Ok(Some(set)) => Some(set),
                Ok(None) => {
                    return Err(named(
                        path,
                        std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            "the named pin set does not exist",
                        ),
                    ));
                }
                Err(error) => return Err(named(path, error)),
            },
            (None, Some(path)) => PinSet::load(path).map_err(|error| named(path, error))?,
            (None, None) => None,
        };
        let mut policy = Self::builder(set, verified_dir);
        if let Some(profile) = profile {
            policy = policy.profile(profile);
        }
        Ok(policy.build())
    }

    /// Scans each directory or library path under this policy; see [`PluginPolicy`] for what
    /// each profile loads and from where. A directory is not searched recursively.
    ///
    /// The registry stays mapped for the daemon lifetime because instances and runs may call
    /// code from the loaded libraries after construction.
    pub fn scan(&self, paths: &[PathBuf]) -> Plugins {
        Plugins::scan_checked(paths, self, &|_| {})
    }

    /// The profile scans run under.
    pub fn profile(&self) -> PluginProfile {
        self.profile
    }

    /// Which old verified copies a `strict` scan keeps.
    pub fn keep_verified(&self) -> KeepVerified {
        self.keep_verified
    }

    /// The accepted libraries.
    pub fn pins(&self) -> &PinSet {
        &self.pins
    }
}
/// Builds a [`PluginPolicy`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub struct PluginPolicyBuilder(PluginPolicy);

impl PluginPolicy {
    /// A builder over what [`PluginPolicy::new`] makes.
    pub fn builder(pins: Option<PinSet>, verified_dir: impl Into<PathBuf>) -> PluginPolicyBuilder {
        PluginPolicyBuilder(Self::new(pins, verified_dir))
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> PluginPolicyBuilder {
        PluginPolicyBuilder(self)
    }
}

impl Default for PluginPolicyBuilder {
    /// A builder over [`PluginPolicy::default`]: `report` with no pins.
    fn default() -> Self {
        Self(PluginPolicy::default())
    }
}

impl PluginPolicyBuilder {
    /// The finished [`PluginPolicy`].
    #[must_use]
    pub fn build(self) -> PluginPolicy {
        self.0
    }

    /// Sets how much a script library may hold before it is read; each limit raised above its
    /// default is reported as a weakening by every scan.
    pub fn bundle_limits(mut self, limits: BundleLimits) -> Self {
        self.0.bundle_limits = limits;
        self
    }

    /// Configures the source files of type `serves` (`python`, `js`, ...) with `settings`, as
    /// their own documentation names the keys (`isolation`, `paths`, `home`, `limits`). The
    /// scan sets `manifests` and `kinds` itself: `dirs` and `manifests` given here are dropped and
    /// reported, since they would name libraries no pin covers.
    pub fn source_settings(mut self, serves: impl Into<String>, settings: guatiao::Map) -> Self {
        self.0.source_settings.insert(serves.into(), settings);
        self
    }

    /// Uses `profile` whatever the pin set asks for.
    pub fn profile(mut self, profile: PluginProfile) -> Self {
        self.0.profile = profile;
        self
    }

    /// Keeps old verified copies as `keep` says.
    pub fn keep_verified(mut self, keep: KeepVerified) -> Self {
        self.0.keep_verified = keep;
        self
    }
}

/// Why a configured provider could not be constructed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PluginBuildError {
    /// No loaded provider has this ID.
    NotFound { provider: String },
    /// The provider does not implement the requested AI6 kind.
    WrongKind { provider: String },
    /// The provider reported that it cannot run in this environment.
    Unavailable { provider: String, reason: String },
    /// This provider requires an explicit configuration value.
    ConfigurationRequired { provider: String },
    /// The provider rejected its configuration.
    InvalidConfiguration { provider: String, reason: String },
    /// The provider failed while constructing an instance.
    Refused { provider: String, reason: String },
}

impl fmt::Display for PluginBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { provider } => write!(f, "no provider `{provider}` is loaded"),
            Self::WrongKind { provider } => {
                write!(f, "provider `{provider}` does not implement this AI6 kind")
            }
            Self::Unavailable { provider, reason } => {
                write!(f, "provider `{provider}` is unavailable: {reason}")
            }
            Self::ConfigurationRequired { provider } => {
                write!(f, "provider `{provider}` requires configuration")
            }
            Self::InvalidConfiguration { provider, reason } => {
                write!(
                    f,
                    "provider `{provider}` rejected its configuration: {reason}"
                )
            }
            Self::Refused { provider, reason } => {
                write!(f, "provider `{provider}` refused construction: {reason}")
            }
        }
    }
}

impl core::error::Error for PluginBuildError {}

/// What builds a test's transport from a Theater's settings.
#[cfg(test)]
pub(crate) type StandIn = Arc<
    dyn Fn(&Value) -> Result<Box<dyn crate::directorates::q::transport::Transport>, String>
        + Send
        + Sync,
>;

/// The process-lifetime host for loaded AgentHandler, Terminal, Transport, SafeHouseProvider,
/// Source and secret provider libraries, and the built-in secret providers.
pub struct Plugins {
    registry: ManuallyDrop<Registry>,
    summary: PluginScanSummary,
    /// The configuration each provider is built with when its caller gives none.
    defaults: BTreeMap<String, Value>,
    /// A shared lock on each verified copy the registry mapped, kept as long as the mapping.
    _held_copies: ManuallyDrop<Vec<File>>,
    /// The kind descriptions written for the sources of scripts, kept as long as they may read them.
    _kinds: Option<tempfile::TempDir>,
    /// Transports a test stands in for a provider with, by the provider ID a Theater names.
    #[cfg(test)]
    stand_ins: std::sync::Mutex<BTreeMap<String, StandIn>>,
}

impl Plugins {
    /// Scans each directory or library path for AI6 handlers, access providers, terminals,
    /// transports, safe houses or sources under the default policy (`report`, no pins).
    ///
    /// The registry stays mapped for the daemon lifetime because instances and runs
    /// may call code from the loaded libraries after construction.
    pub fn scan(paths: &[PathBuf]) -> Self {
        PluginPolicy::default().scan(paths)
    }

    /// [`PluginPolicy::scan`], calling `before_load` with the verified copies after they are
    /// written and before Guatiao opens them.
    fn scan_checked(
        paths: &[PathBuf],
        policy: &PluginPolicy,
        before_load: &dyn Fn(&[PathBuf]),
    ) -> Self {
        let mut registry = Registry::new("ai6", env!("CARGO_PKG_VERSION"));
        register_builtins(&mut registry);
        let mut summary = PluginScanSummary {
            profile: policy.profile.as_str().to_owned(),
            weakened: policy
                .pins
                .weakenings()
                .into_iter()
                .chain(policy.bundle_limits.weakenings())
                .collect(),
            ..PluginScanSummary::default()
        };
        let mut search = SearchPath::new();
        let mut found_at = BTreeMap::new();
        let verified = policy
            .verified_dir
            .as_deref()
            .filter(|_| policy.profile == PluginProfile::Strict);
        let scanning = verified.map(enter_verified);
        let mut holds = Vec::new();
        let mut script_holds = Vec::new();
        let mut source_files = Vec::new();
        let mut scripts = Vec::new();
        if policy.profile == PluginProfile::Off {
            summary
                .weakened
                .push("plugin profile is off: provider libraries load unchecked".to_owned());
            for path in paths {
                search.push(path.clone());
            }
            for candidate in candidates(paths, &mut summary) {
                if let Some(serves) = sources::source_of(&candidate) {
                    source_files.push(sources::AcceptedSource {
                        shown: candidate.display().to_string(),
                        path: candidate,
                        serves,
                    });
                }
            }
            scripts.extend(sources::unchecked(
                paths,
                &policy.bundle_limits,
                &mut summary,
            ));
        } else {
            let mut chosen = Vec::new();
            for candidate in candidates(paths, &mut summary) {
                if let Some(load) =
                    check_candidate(&candidate, policy, true, &mut summary, &mut holds)
                {
                    chosen.push((load, candidate));
                }
            }
            before_load(
                &chosen
                    .iter()
                    .map(|(load, _)| load.clone())
                    .collect::<Vec<_>>(),
            );
            // Guatiao opens a library by its path: each copy is seen to be what was verified
            // just before, and a copy that is not is left out.
            for (load, candidate) in chosen {
                if let Some(held) = holds.iter().find(|held| held.copy == load)
                    && let Err(error) = held.still_whole()
                {
                    summary.failed.push(format!(
                        "{}: the verified copy {error}",
                        candidate.display()
                    ));
                    continue;
                }
                if let Some(serves) = sources::source_of(&load) {
                    source_files.push(sources::AcceptedSource {
                        path: load.clone(),
                        shown: candidate.display().to_string(),
                        serves,
                    });
                    found_at.insert(load, candidate);
                    continue;
                }
                found_at.insert(load.clone(), candidate);
                search.push(load);
            }
            scripts = sources::check_scripts(
                paths,
                policy,
                true,
                &mut summary,
                &mut found_at,
                &mut script_holds,
            );
        }
        let report = scan_path_with(&mut registry, &search, Order::Ascending, declares_ai6_kind);
        let shown = |path: &PathBuf| found_at.get(path).unwrap_or(path).display().to_string();
        summary
            .loaded
            .extend(report.loaded.iter().map(|(path, _)| shown(path)));
        // A source file is added below, not mapped as a library: it is no skip.
        summary.skipped.extend(
            report
                .skipped
                .iter()
                .filter(|(_, reason)| !matches!(reason, guatiao::library::Skipped::Source { .. }))
                .map(|(path, reason)| format!("{}: {reason:?}", shown(path))),
        );
        summary.failed.extend(
            report
                .failed
                .iter()
                .map(|(path, reason)| format!("{}: {reason}", shown(path))),
        );
        summary.unreadable.extend(
            report
                .unreadable
                .iter()
                .map(|(path, reason)| format!("{}: {reason}", shown(path))),
        );
        let kinds = if scripts.is_empty() {
            None
        } else {
            sources::describe_kinds(&mut summary)
        };
        let mut reach_copies = Vec::new();
        if let Some((_, file)) = &kinds {
            reach_copies = sources::serve(
                &mut registry,
                &source_files,
                &scripts,
                &policy.source_settings,
                file,
                verified,
                &mut summary,
            );
        }
        let mut held_copies = script_holds;
        for (held, from) in reach_copies {
            if verified.is_some() {
                found_at.insert(held.copy.clone(), from);
            }
            held_copies.push(held.file);
        }
        if let (Some(directory), Some(scanning)) = (verified, scanning) {
            // Before the scan's own lock goes, so no clearing elsewhere can come between.
            for source in &source_files {
                if let Some(at) = holds.iter().position(|held| held.copy == source.path) {
                    held_copies.push(holds.swap_remove(at).file);
                }
            }
            held_copies.extend(
                report
                    .loaded
                    .iter()
                    .filter(|(path, _)| found_at.contains_key(path))
                    .filter_map(|(path, _)| {
                        match holds.iter().position(|held| held.copy == *path) {
                            Some(at) => Some(holds.swap_remove(at).file),
                            None => hold_copy(path),
                        }
                    }),
            );
            clear_verified(
                directory,
                scanning,
                &found_at,
                policy.keep_verified,
                &mut summary,
            );
        }
        Self {
            registry: ManuallyDrop::new(registry),
            summary,
            defaults: BTreeMap::new(),
            _held_copies: ManuallyDrop::new(held_copies),
            _kinds: kinds.map(|(dir, _)| dir),
            #[cfg(test)]
            stand_ins: std::sync::Mutex::default(),
        }
    }

    /// Builds provider `<id>` with `configs[<id>]` when its caller gives no configuration of
    /// its own, as the `station` record's `[providers.<id>]` tables say.
    #[must_use]
    pub fn provider_configs(mut self, configs: BTreeMap<String, ChosenSettings>) -> Self {
        self.defaults = configs
            .into_iter()
            .map(|(id, config)| (id, config.value().clone()))
            .collect();
        self
    }

    fn build<K>(&self, provider: &str, config: Option<&Value>) -> Result<Box<K>, PluginBuildError>
    where
        K: ?Sized + Kind,
        Box<K>: From<Instance<K>>,
    {
        build::<K>(
            &self.registry,
            provider,
            config.or_else(|| self.defaults.get(provider)),
        )
    }

    #[cfg(test)]
    pub(crate) fn from_registry(mut registry: Registry) -> Self {
        register_builtins(&mut registry);
        Self {
            registry: ManuallyDrop::new(registry),
            summary: PluginScanSummary::default(),
            defaults: BTreeMap::new(),
            _held_copies: ManuallyDrop::new(Vec::new()),
            _kinds: None,
            #[cfg(test)]
            stand_ins: std::sync::Mutex::default(),
        }
    }

    /// Every loaded provider of every kind, with the schema and form of its configuration as
    /// its library declared them. Kinds are whatever the libraries serve; nothing here lists
    /// them.
    pub fn catalog(&self) -> Vec<ProviderEntry> {
        let digests: BTreeMap<&str, &str> = self
            .summary
            .checked
            .iter()
            .flat_map(|check| {
                [Some(check.path.as_str()), check.loaded_from.as_deref()]
                    .into_iter()
                    .flatten()
                    .map(|path| (path, check.digest.as_str()))
            })
            .collect();
        self.registry
            .all_ranked()
            .map(|provider| {
                let held = |value: &Value| guatiao_serde::SerdeValue::from(value.clone());
                let schema = provider.config_schema().map(held);
                let form = guatiao_intake::provider_form(
                    provider.config_schema(),
                    provider.meta(),
                    guatiao::Alloc::rust(),
                )
                .ok()
                .flatten()
                .as_ref()
                .map(held);
                let kinds = if provider
                    .kinds()
                    .iter()
                    .any(|kind| kind == ACCOUNT_PROVIDER_KIND)
                {
                    account_kinds(self, provider.id())
                } else {
                    Ok(Vec::new())
                };
                let (account_kinds, unreadable) = match kinds {
                    Ok(kinds) => (kinds, None),
                    Err(why) => (Vec::new(), Some(why)),
                };
                let digest = if account_kinds.is_empty() {
                    PeerId::of(&serde_json::to_vec(&(&schema, &form)).unwrap_or_default())
                } else {
                    PeerId::of(
                        &serde_json::to_vec(&(&schema, &form, &account_kinds)).unwrap_or_default(),
                    )
                }
                .to_string();
                ProviderEntry {
                    id: provider.id().to_string(),
                    name: provider.display_name().to_string(),
                    version: provider.version().to_string(),
                    kinds: provider.kinds().to_vec(),
                    library: provider
                        .from()
                        .to_str()
                        .and_then(|path| digests.get(path))
                        .map(|digest| (*digest).to_string()),
                    unavailable: provider
                        .available()
                        .err()
                        .map(str::to_string)
                        .or(unreadable),
                    schema,
                    form,
                    schema_omitted: false,
                    account_kinds,
                    digest,
                }
            })
            .collect()
    }

    /// Returns the AgentHandler providers and their reported availability.
    pub fn handlers(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn AgentHandler>::NAME)
    }

    /// Returns the terminal providers and their reported availability.
    pub fn terminals(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn Terminal>::NAME)
    }

    /// Returns the safe-house providers and their reported availability.
    pub fn safehouses(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn SafeHouseProvider>::NAME)
    }

    /// Returns the transport providers, the ones that run programs, and their reported availability.
    pub fn transports(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn ExecSource>::NAME)
    }

    /// Returns the Theater providers (ephemeral Theaters) and their reported availability.
    pub fn theater_providers(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn TheaterProvider>::NAME)
    }

    /// Constructs a Theater provider from its ID and optional Guatiao config.
    pub fn theater_provider(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn TheaterProvider>, PluginBuildError> {
        self.build::<dyn TheaterProvider>(provider, config)
    }

    /// Returns the secret providers, the built-in `file`, `env` and `inline` among them, and
    /// their reported availability.
    pub fn secret_providers(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn SecretProvider>::NAME)
    }

    /// Constructs a secret provider from its ID and optional Guatiao config.
    pub fn secret_provider(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn SecretProvider>, PluginBuildError> {
        self.build::<dyn SecretProvider>(provider, config)
    }

    /// Returns the account providers (`account_provider`) and their reported availability.
    pub fn account_providers(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn AccountProvider>::NAME)
    }

    /// Constructs an account provider from its ID and optional Guatiao config.
    ///
    /// # Errors
    ///
    /// [`PluginBuildError::NotFound`] when no loaded library offers `provider`.
    pub fn account_provider(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn AccountProvider>, PluginBuildError> {
        self.build::<dyn AccountProvider>(provider, config)
    }

    /// Whether a provider of any kind has the ID `id`.
    pub fn has_provider(&self, id: &str) -> bool {
        self.registry.providers_of(id).next().is_some()
    }

    /// The JSON Schema of provider `id`'s configuration, as its library describes it.
    pub fn config_schema(&self, id: &str) -> Option<&Value> {
        self.registry
            .providers_of(id)
            .find_map(|provider| provider.config_schema())
    }

    /// The environment variables a Source provider reads credentials from, as its configuration
    /// schema declares them (a field whose format is `credential-variable`, with the CLI aliases
    /// after a colon): each field's default, its aliases, and, given an instance's `settings`,
    /// the variable that instance names. It needs no instance to be built, so an instance whose
    /// settings fail still contributes.
    pub fn credential_variables(
        &self,
        provider: &str,
        settings: Option<&crate::station::sources::SourceSettings>,
    ) -> Vec<String> {
        let mut names = Vec::new();
        let schema = self.config_schema(provider).and_then(SchemaRef::new);
        for field in schema.iter().flat_map(|schema| schema.fields()) {
            let key = field.key();
            let SchemaKind::Str {
                format: Some(format),
                ..
            } = field.kind()
            else {
                continue;
            };
            let Some(declared) = format.strip_prefix("credential-variable") else {
                continue;
            };
            names.extend(
                declared
                    .strip_prefix(':')
                    .into_iter()
                    .flat_map(|aliases| aliases.split(','))
                    .filter(|alias| !alias.is_empty())
                    .map(str::to_owned),
            );
            let named = match settings.and_then(|settings| settings.get(key)) {
                Some(set) => <&str>::try_from(set).ok(),
                None => field
                    .default()
                    .and_then(|default| <&str>::try_from(default).ok()),
            };
            names.extend(named.map(str::to_owned));
        }
        names
    }

    /// Returns the Source providers and their reported availability.
    pub fn sources(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn Source>::NAME)
    }

    /// Returns the Tracker providers and their reported availability.
    pub fn trackers(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn Tracker>::NAME)
    }

    /// Returns the configured credential authenticators.
    pub fn authenticators(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn Authenticator>::NAME)
    }

    /// Returns the providers that decide which methods a sign-in may use.
    pub fn sign_in_policies(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn SignInPolicy>::NAME)
    }

    /// Returns the configured identity directories.
    pub fn directories(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn Directory>::NAME)
    }

    /// Returns the configured authorization policy providers.
    pub fn authorizers(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn Authorizer>::NAME)
    }

    /// Returns the providers that manage their accounts, such as the local, key and peer ones.
    pub fn account_managers(&self) -> Vec<ProviderInfo> {
        providers(&self.registry, <dyn Accounts>::NAME)
    }

    /// Constructs an account manager from its provider ID and optional Guatiao config.
    pub fn accounts(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn Accounts>, PluginBuildError> {
        self.build::<dyn Accounts>(provider, config)
    }

    /// Constructs an AgentHandler from its provider ID and optional Guatiao config.
    pub fn handler(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn AgentHandler>, PluginBuildError> {
        self.build::<dyn AgentHandler>(provider, config)
    }

    /// Constructs an AgentHandler from its provider ID and an Agent's `handler_settings`;
    /// empty settings build it with its defaults. The settings go beside what the `station`
    /// record's `[providers.<id>]` table says, which they do not replace.
    pub fn handler_from_settings(
        &self,
        provider: &str,
        settings: &ChosenSettings,
    ) -> Result<Box<dyn AgentHandler>, PluginBuildError> {
        if settings.is_empty() {
            return self.handler(provider, None);
        }
        let invalid = |reason: String| PluginBuildError::InvalidConfiguration {
            provider: provider.to_owned(),
            reason,
        };
        if let Some(schema) = self.config_schema(provider) {
            crate::provider_settings::check_agent_settings(
                provider,
                schema,
                settings.iter().map(|(key, _)| key),
            )
            .map_err(|reason| invalid(format!("handler_settings: {reason}")))?;
        }
        let config = self
            .checked(provider, Ok(settings.value().clone()))
            .map_err(|reason| invalid(format!("handler_settings: {reason}")))?;
        let read = |value: &Value| {
            BTreeMap::<String, Value>::from_value(value).map_err(|error| invalid(error.to_string()))
        };
        let mut table = match self.defaults.get(provider) {
            Some(defaults) => read(defaults)?,
            None => BTreeMap::new(),
        };
        table.extend(read(&config)?);
        let config = table
            .to_value()
            .map_err(|error| invalid(error.to_string()))?;
        self.handler(provider, Some(&config))
    }

    /// The available terminal providers that build with their defaults, each with whether it
    /// gives a program a terminal ([`Terminal::tty`]).
    pub fn terminal_offers(&self) -> Vec<TerminalOffer> {
        self.terminals()
            .into_iter()
            .filter(|provider| provider.unavailable.is_none())
            .filter_map(|provider| {
                let tty = self.terminal(&provider.id, None).ok()?.tty();
                Some(TerminalOffer {
                    id: provider.id,
                    tty,
                })
            })
            .collect()
    }

    /// The terminal provider for a harness that talks over `stdio`, `pinned` or chosen among
    /// [`Plugins::terminal_offers`]; see [`choose_terminal`]. A pinned provider is built and
    /// asked [`Terminal::tty`] itself, whether or not it is among the offers; one that does not
    /// build is returned for the caller's construction to report.
    ///
    /// # Errors
    ///
    /// [`TerminalRefusal`] when no available provider suits the harness, or the pinned one does
    /// not.
    pub fn choose_terminal(
        &self,
        stdio: HarnessStdio,
        pinned: Option<&str>,
    ) -> Result<String, TerminalRefusal> {
        let mut offers = self.terminal_offers();
        if let Some(pinned) = pinned {
            offers.retain(|offer| offer.id != pinned);
            if let Ok(built) = self.terminal(pinned, None) {
                offers.push(TerminalOffer {
                    id: pinned.to_owned(),
                    tty: built.tty(),
                });
            }
        }
        choose_terminal(stdio, &offers, pinned)
    }

    /// Constructs a Terminal from its provider ID and optional Guatiao config.
    pub fn terminal(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn Terminal>, PluginBuildError> {
        self.build::<dyn Terminal>(provider, config)
    }

    /// Constructs a SafeHouseProvider from its provider ID and optional Guatiao config.
    pub fn safehouse(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn SafeHouseProvider>, PluginBuildError> {
        self.build::<dyn SafeHouseProvider>(provider, config)
    }

    /// Builds the commands, files and terminals provider `provider` offers, each as the kind the provider declares it
    /// as; a kind it does not declare is left out. Building never contacts the host.
    ///
    /// # Errors
    ///
    /// The provider is not loaded, is unavailable, or refuses `config`.
    pub fn transport_sources(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Sources, PluginBuildError> {
        fn kind<K: ?Sized + Kind>(
            plugins: &Plugins,
            provider: &str,
            config: Option<&Value>,
        ) -> Result<Option<Arc<K>>, PluginBuildError>
        where
            Box<K>: From<Instance<K>>,
        {
            match plugins.build::<K>(provider, config) {
                Ok(source) => Ok(Some(Arc::from(source))),
                Err(PluginBuildError::WrongKind { .. }) => Ok(None),
                Err(error) => Err(error),
            }
        }
        let sources = Sources {
            provider: provider.to_owned(),
            exec: kind::<dyn ExecSource>(self, provider, config)?,
            files: kind::<dyn FilesSource>(self, provider, config)?,
            terminal: kind::<dyn TerminalSource>(self, provider, config)?,
        };
        if sources.exec.is_none() && sources.files.is_none() && sources.terminal.is_none() {
            return Err(PluginBuildError::WrongKind {
                provider: provider.to_owned(),
            });
        }
        Ok(sources)
    }

    /// Answers every Theater that names provider `id` with the transport `make` builds from its settings.
    #[cfg(test)]
    pub(crate) fn stand_in(self, id: &str, make: StandIn) -> Self {
        self.stand_ins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), make);
        self
    }

    /// Builds the transport a Theater's access settings name: its programs, files and terminals from the provider, and
    /// the reverse forward of an ssh login. Building never contacts the host.
    pub fn theater_transport(
        &self,
        id: &str,
        access: &crate::directorates::m::theaters::TheaterAccess,
    ) -> Result<crate::directorates::q::transport::TransportClient, String> {
        use crate::directorates::m::theaters::TheaterAccess;
        let (provider, settings) = access.transport().map_err(|error| error.to_string())?;
        #[cfg(test)]
        if let Some(make) = self
            .stand_ins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&provider)
            .cloned()
        {
            let config = settings.value().clone();
            return make(&config).map(TransportClient::new);
        }
        let config = match access {
            TheaterAccess::Local => None,
            _ => Some(self.checked(&provider, Ok(settings.value().clone()))?),
        };
        let local = matches!(access, TheaterAccess::Local) || provider == "native";
        let sources = self
            .transport_sources(&provider, config.as_ref())
            .map_err(|error| error.to_string())?;
        let mut environment = TheaterEnvironment::new(id, sources, local);
        let mut reach: Option<Arc<dyn Reach>> = None;
        #[cfg(feature = "host-providers")]
        if provider == "ssh"
            && let Some(config) = &config
        {
            let settings = bohio_provider_ssh::SshSettings::from_value(config)
                .map_err(|error| format!("provider {provider:?}: {error}"))?;
            let ssh = SshReach::new(&settings)
                .map_err(|error| format!("provider {provider:?}: {error}"))?;
            environment = environment.platform_probe(ssh.platform_probe());
            reach = Some(Arc::new(ssh));
        }
        Ok(TransportClient::new(Box::new(HostTransport::new(
            Arc::new(environment),
            reach,
        ))))
    }

    /// `settings` as the configuration of `provider`, once the provider's schema has accepted every
    /// key; the message names the provider and the key it refused.
    fn checked(&self, provider: &str, settings: Result<Value, String>) -> Result<Value, String> {
        let settings = settings.map_err(|reason| format!("provider {provider:?}: {reason}"))?;
        self.check_settings(provider, &settings)?;
        Ok(settings)
    }

    /// Refuses `settings` when the schema of provider `provider`'s configuration does not declare
    /// one of its keys or is not met by its value. A provider that is not loaded, or declares no
    /// schema, is not judged here.
    ///
    /// # Errors
    ///
    /// A message naming the provider and the key.
    pub fn check_settings(&self, provider: &str, settings: &Value) -> Result<(), String> {
        match self
            .registry
            .providers_of(provider)
            .find_map(|found| found.config_schema())
        {
            Some(schema) => crate::provider_settings::check_settings(provider, schema, settings),
            None => Ok(()),
        }
    }

    /// Constructs a Source from its provider ID and an Operation's settings for it.
    ///
    /// # Errors
    ///
    /// [`PluginBuildError::InvalidConfiguration`] naming the provider and the key when the
    /// provider's schema does not declare a key of `settings`.
    pub fn source_from_settings(
        &self,
        provider: &str,
        settings: &crate::station::sources::SourceSettings,
    ) -> Result<Box<dyn Source>, PluginBuildError> {
        let config = self.source_config(provider, settings)?;
        self.source(provider, Some(&config))
    }

    /// Constructs a Tracker from its provider ID and the same settings table the Source takes.
    ///
    /// # Errors
    ///
    /// As [`Plugins::source_from_settings`].
    pub fn tracker_from_settings(
        &self,
        provider: &str,
        settings: &crate::station::sources::SourceSettings,
    ) -> Result<Box<dyn Tracker>, PluginBuildError> {
        let config = self.source_config(provider, settings)?;
        self.tracker(provider, Some(&config))
    }

    fn source_config(
        &self,
        provider: &str,
        settings: &crate::station::sources::SourceSettings,
    ) -> Result<Value, PluginBuildError> {
        self.checked(provider, Ok(settings.value().clone()))
            .map_err(|reason| PluginBuildError::InvalidConfiguration {
                provider: provider.to_owned(),
                reason,
            })
    }

    /// Constructs a Theater provider from its ID and a template's settings.
    ///
    /// # Errors
    ///
    /// As [`Plugins::source_from_settings`].
    pub fn theater_provider_from_settings(
        &self,
        provider: &str,
        settings: &crate::provider_settings::ChosenSettings,
    ) -> Result<Box<dyn TheaterProvider>, PluginBuildError> {
        let config = self
            .checked(provider, Ok(settings.value().clone()))
            .map_err(|reason| PluginBuildError::InvalidConfiguration {
                provider: provider.to_owned(),
                reason,
            })?;
        self.theater_provider(provider, Some(&config))
    }

    /// Constructs a Source from its provider ID and Guatiao config.
    pub fn source(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn Source>, PluginBuildError> {
        self.build::<dyn Source>(provider, config)
    }

    /// Constructs a Tracker from its provider ID and Guatiao config (the same settings the
    /// Source takes).
    pub fn tracker(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn Tracker>, PluginBuildError> {
        self.build::<dyn Tracker>(provider, config)
    }

    /// Constructs an Authenticator from its provider ID and optional Guatiao config.
    pub fn authenticator(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn Authenticator>, PluginBuildError> {
        self.build::<dyn Authenticator>(provider, config)
    }

    /// Constructs a sign-in policy from its provider ID and optional Guatiao config.
    pub fn sign_in_policy(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn SignInPolicy>, PluginBuildError> {
        self.build::<dyn SignInPolicy>(provider, config)
    }

    /// Constructs a Directory from its provider ID and optional Guatiao config.
    pub fn directory(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn Directory>, PluginBuildError> {
        self.build::<dyn Directory>(provider, config)
    }

    /// Constructs an Authorizer from its provider ID and optional Guatiao config.
    pub fn authorizer(
        &self,
        provider: &str,
        config: Option<&Value>,
    ) -> Result<Box<dyn Authorizer>, PluginBuildError> {
        self.build::<dyn Authorizer>(provider, config)
    }

    /// Constructs a Directory, its lookups kept as `cache` says
    /// ([`CacheOptions::default`]: 5 s found, 1 s not found, 10 000 entries).
    pub fn cached_directory(
        &self,
        provider: &str,
        config: Option<&Value>,
        cache: CacheOptions,
    ) -> Result<Arc<Cached<dyn Directory>>, PluginBuildError> {
        let directory: Arc<dyn Directory> = Arc::from(self.directory(provider, config)?);
        Ok(Arc::new(Cached::new(directory, cache)))
    }

    /// Constructs an Authorizer, its decisions kept as `cache` says
    /// ([`CacheOptions::default`]: 5 s granted, 1 s denied, 10 000 entries).
    pub fn cached_authorizer(
        &self,
        provider: &str,
        config: Option<&Value>,
        cache: CacheOptions,
    ) -> Result<Arc<Cached<dyn Authorizer>>, PluginBuildError> {
        let authorizer: Arc<dyn Authorizer> = Arc::from(self.authorizer(provider, config)?);
        Ok(Arc::new(Cached::new(authorizer, cache)))
    }

    /// Returns the scan results for diagnosis when a provider was expected but is absent.
    pub fn scan_summary(&self) -> &PluginScanSummary {
        &self.summary
    }
}

/// Tells the operator, on standard error, what the scan refused and every way it was weaker
/// than `strict`.
pub fn log_scan(summary: &PluginScanSummary) {
    for refused in &summary.refused {
        tracing::info!("plugin not loaded: {refused}");
    }
    for weakened in &summary.weakened {
        super::settings_status::log(
            "ai6",
            super::settings_status::SettingsNotice::plugin(weakened),
        );
    }
    log_scan_copies(summary);
}

pub(super) fn log_scan_details(summary: &PluginScanSummary) {
    for refused in &summary.refused {
        tracing::info!("plugin not loaded: {refused}");
    }
    log_scan_copies(summary);
}

fn log_scan_copies(summary: &PluginScanSummary) {
    for removed in &summary.verified_removed {
        tracing::info!("removed old verified copy {removed}");
    }
    for held in &summary.verified_held {
        tracing::info!("old verified copy left: {held}");
    }
}

/// Registers the secret providers every program has, before any library is scanned, so a
/// library offering one of their IDs does not take it.
fn register_builtins(registry: &mut Registry) {
    if let Err(error) = registry.register_local(
        "ai6-secrets",
        crate::directorates::q::secret_kind::builtin::library,
    ) {
        tracing::error!(%error, "the built-in secret providers did not register");
    }
    #[cfg(test)]
    registry
        .register_local(
            "ai6-fake-secrets",
            crate::directorates::q::secret_kind::testing::library,
        )
        .expect("the fake secret provider registers");
    #[cfg(test)]
    registry
        .register_local("ai6-test-account-provider", account_testing::library)
        .expect("the test account provider registers");
    #[cfg(feature = "daemon")]
    register_account_providers(registry);
    #[cfg(feature = "host-providers")]
    register_host_providers(registry);
}

/// The kinds of account the account provider `id` offers, read once from `offers()` of an instance built with no
/// configuration. The kind every provider lists for the harness's own login (`harness-login`) is AI6's, not the
/// provider's, and is left out.
fn account_kinds(
    plugins: &Plugins,
    id: &str,
) -> Result<Vec<crate::providers::AccountKindEntry>, String> {
    let built = plugins
        .account_provider(id, None)
        .map_err(|error| format!("its account kinds could not be read: {error}"))?;
    let offer = built
        .offers()
        .map_err(|error| format!("its account kinds could not be read: {}", error.message()))?;
    let held = |value: &Value| guatiao_serde::SerdeValue::from(value.clone());
    Ok(offer
        .kinds
        .iter()
        .filter(|kind| kind.id != coqui_acp_api::HARNESS_LOGIN)
        .map(|kind| crate::providers::AccountKindEntry {
            id: kind.id.clone(),
            title: kind.title.clone(),
            description: kind.description.clone(),
            settings: Some(held(&kind.settings)),
            form: guatiao_intake::provider_form(Some(&kind.settings), None, guatiao::Alloc::rust())
                .ok()
                .flatten()
                .as_ref()
                .map(held),
            provides: kind.provides.clone(),
            endpoints: kind
                .endpoints
                .iter()
                .map(|endpoint| crate::providers::AccountKindEndpoint {
                    purpose: endpoint.purpose.clone(),
                    key: endpoint.key.clone(),
                    default: endpoint.default.clone(),
                })
                .collect(),
            key: kind.key,
            renews: kind.renews,
            notices: kind.notices.clone(),
            logins: offer
                .logins
                .iter()
                .filter(|login| login.produces == kind.id)
                .map(|login| crate::providers::AccountKindLogin {
                    id: login.id.clone(),
                    title: login.title.clone(),
                    inputs: Some(held(&login.inputs)),
                })
                .collect(),
        })
        .collect())
}

/// Registers the account providers of the API vendors, whose kinds are `anthropic-api-key` and `openai-api-key`
/// (`coqui-acp-anthropic`, `coqui-acp-openai`), so a library offering one of their IDs does not take it.
#[cfg(feature = "daemon")]
fn register_account_providers(registry: &mut Registry) {
    if let Err(error) =
        registry.register_local(coqui_acp_anthropic::LIBRARY, coqui_acp_anthropic::library)
    {
        tracing::error!(%error, "the Anthropic account provider did not register");
    }
    if let Err(error) =
        registry.register_local(coqui_acp_openai::LIBRARY, coqui_acp_openai::library)
    {
        tracing::error!(%error, "the OpenAI account provider did not register");
    }
}

/// Registers the providers a Theater's way in is made of: this machine, ssh, adb, a container, a QEMU guest and,
/// on Windows, WSL. A library that offers one of their IDs does not take it.
#[cfg(feature = "host-providers")]
fn register_host_providers(registry: &mut Registry) {
    macro_rules! register {
        ($($id:literal => $library:path),+ $(,)?) => {
            $(
                if let Err(error) = registry.register_local($id, $library) {
                    tracing::error!("the built-in provider {} did not register: {error}", $id);
                }
            )+
        };
    }
    register!(
        "agentic-host-bohio-native" => agentic_host_bohio::native::library,
        "agentic-host-bohio-ssh" => agentic_host_bohio::ssh::library,
        "agentic-host-adb" => agentic_host_adb::library,
        "agentic-host-container" => agentic_host_container::library,
        "agentic-host-qemu" => agentic_host_qemu::library,
    );
    #[cfg(windows)]
    register!("agentic-host-wsl" => agentic_host_wsl::library);
}

/// The filter a scan applies to what a library declares: one of AI6's own kinds.
fn declares_ai6_kind(declared: &Declared) -> Result<(), String> {
    if declared.kinds().any(is_ai6_kind) {
        Ok(())
    } else {
        Err("it declares no supported AI6 provider kind".to_string())
    }
}

/// Whether `kind` is one the Station serves.
fn is_ai6_kind(kind: &str) -> bool {
    kind.starts_with(KIND_PREFIX)
        || matches!(
            kind,
            "ai6_agent_handler"
                | "ai6_terminal"
                | "ai6_safehouse"
                | "host_exec"
                | "host_files"
                | "host_terminal"
                | "ai6_theater_provider"
                | "ai6_source"
                | "ai6_tracker"
                | "ai6_secret"
                | "account_provider"
        )
}

/// Whether a library written in a script may serve `kind`: one of AI6's kinds but `account_provider`, which is handed
/// an account's credential and so only a native library serves.
fn is_script_kind(kind: &str) -> bool {
    kind != "account_provider" && is_ai6_kind(kind)
}

/// Whether the library at `path` is a source file (it declares `source=`), which the scan adds
/// as a source and does not map as a library.
fn declares_source(declared: &Declared) -> bool {
    declared.values("source").next().is_some()
}

/// The library files on `paths`, as Guatiao's scan finds them: a directory's files with the
/// platform's library extension and its bundles, in name order, and each file entry as given.
fn candidates(paths: &[PathBuf], summary: &mut PluginScanSummary) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in paths {
        let entry = bundle_binary(entry).unwrap_or_else(|| entry.clone());
        if entry.is_dir() {
            match std::fs::read_dir(&entry) {
                Ok(listing) => {
                    let mut files: Vec<PathBuf> = listing
                        .filter_map(Result::ok)
                        .map(|item| item.path())
                        .filter_map(|path| {
                            if path.is_file() {
                                path.extension()
                                    .is_some_and(|extension| {
                                        extension.eq_ignore_ascii_case(DLL_EXTENSION)
                                    })
                                    .then_some(path)
                            } else {
                                bundle_binary(&path)
                            }
                        })
                        .collect();
                    files.sort();
                    found.extend(files);
                }
                Err(error) => summary
                    .unreadable
                    .push(format!("{}: {error}", entry.display())),
            }
        } else if entry.is_file() {
            found.push(entry);
        } else {
            summary
                .unreadable
                .push(format!("{}: not found", entry.display()));
        }
    }
    found.dedup();
    found
}

/// Checks one candidate against the policy and returns the path to load it from, if it
/// loads: the verified copy under `strict`, the file itself otherwise. Files that are not
/// AI6 libraries are passed to Guatiao to report as it does. Without `copy` an accepted library
/// is only recorded, and nothing is returned or written.
fn check_candidate(
    candidate: &Path,
    policy: &PluginPolicy,
    copy: bool,
    summary: &mut PluginScanSummary,
    holds: &mut Vec<Held>,
) -> Option<PathBuf> {
    let shown = candidate.display().to_string();
    let not_ai6 = match probe(candidate) {
        Err(_) => Some("not a library this build can examine".to_owned()),
        // A source file runs code the Station maps, so it is checked as a library is.
        Ok(probed) if declares_source(&probed.declared) => None,
        Ok(probed) if !probed.entry => Some("no Guatiao entry symbol".to_owned()),
        Ok(probed) => declares_ai6_kind(&probed.declared).err(),
    };
    if let Some(reason) = not_ai6 {
        // Under strict, nothing unchecked reaches the loader, even a file that looked inert:
        // it could be replaced between this probe and Guatiao's.
        if policy.profile == PluginProfile::Strict {
            summary.skipped.push(format!("{shown}: {reason}"));
            return None;
        }
        return Some(candidate.to_path_buf());
    }
    let file = candidate
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = match std::fs::read(candidate) {
        Ok(bytes) => bytes,
        Err(error) => {
            summary.failed.push(format!("{shown}: {error}"));
            return None;
        }
    };
    // Hashed once: the pin check reuses this digest instead of hashing the bytes again.
    let sha256: [u8; 32] = sha2::Sha256::digest(&bytes).into();
    let digest = PeerId::from_bytes(sha256);
    let signature = std::fs::read(candidate.with_file_name(format!("{file}.sig"))).ok();
    let check = policy.pins.check_digested(
        &file,
        &bytes,
        &sha256,
        signature.as_deref(),
        &verify_ed25519,
    );
    let verdict = match &check {
        PinCheck::Accepted(held) => format!("accepted: {held}"),
        PinCheck::Unpinned => "unpinned".to_owned(),
        PinCheck::Refused(why) => format!("refused: {why}"),
    };
    summary.checked.push(LibraryCheck {
        path: shown.clone(),
        digest: digest.to_string(),
        verdict,
        loaded_from: None,
    });
    match (policy.profile, check) {
        (PluginProfile::Strict, PinCheck::Accepted(_)) => {
            if !copy {
                return None;
            }
            let Some(directory) = &policy.verified_dir else {
                summary
                    .refused
                    .push(format!("{shown}: no directory for verified copies"));
                return None;
            };
            let held =
                copy_verified(directory, &digest, &bytes).and_then(|copy| Held::new(copy, digest));
            match held {
                Ok(held) => {
                    let copy = held.copy.clone();
                    if let Some(check) = summary.checked.last_mut() {
                        check.loaded_from = Some(copy.display().to_string());
                    }
                    holds.push(held);
                    Some(copy)
                }
                Err(error) => {
                    summary.failed.push(format!(
                        "{shown}: the verified copy was not written: {error}"
                    ));
                    None
                }
            }
        }
        (PluginProfile::Strict, PinCheck::Unpinned) => {
            summary.refused.push(format!(
                "{shown}: {file} is not pinned ({digest}); `ai6 plugins pin` prints its entry"
            ));
            let seen = Seen::new(&file, &digest, &bytes, &sha256, signature.as_deref());
            summary.found_library(&seen, "unpinned", policy);
            None
        }
        (PluginProfile::Strict, PinCheck::Refused(why)) => {
            summary.refused.push(format!("{shown}: {why}"));
            let seen = Seen::new(&file, &digest, &bytes, &sha256, signature.as_deref());
            summary.found_library(&seen, &format!("refused: {why}"), policy);
            None
        }
        (_, PinCheck::Unpinned) => {
            summary.weakened.push(format!(
                "library {file} is not pinned ({digest}) and loads because the plugin profile is {}",
                policy.profile.as_str()
            ));
            Some(candidate.to_path_buf())
        }
        (_, PinCheck::Refused(why)) => {
            summary.weakened.push(format!(
                "library {file} is not accepted by its pin ({why}) and loads because the plugin profile is {}",
                policy.profile.as_str()
            ));
            Some(candidate.to_path_buf())
        }
        _ => Some(candidate.to_path_buf()),
    }
}

/// What `bytes` declare, probed from a private copy that is removed again.
fn declared_in(bytes: &[u8]) -> Result<Declared, String> {
    use std::io::Write;
    let mut copy = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
    copy.write_all(bytes).map_err(|error| error.to_string())?;
    copy.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    let probed = probe(copy.path()).map_err(|error| error.to_string())?;
    if declares_source(&probed.declared) {
        return Ok(probed.declared);
    }
    if !probed.entry {
        return Err("no Guatiao entry symbol".to_owned());
    }
    declares_ai6_kind(&probed.declared)?;
    Ok(probed.declared)
}

/// What a scan read of one library, for [`PluginScanSummary::found_library`].
struct Seen<'a> {
    file: &'a str,
    digest: String,
    bytes: &'a [u8],
    sha256: &'a [u8; 32],
    signature: Option<&'a [u8]>,
}

impl<'a> Seen<'a> {
    fn new(
        file: &'a str,
        digest: &PeerId,
        bytes: &'a [u8],
        sha256: &'a [u8; 32],
        signature: Option<&'a [u8]>,
    ) -> Self {
        Self {
            file,
            digest: digest.to_string(),
            bytes,
            sha256,
            signature,
        }
    }
}

impl PluginScanSummary {
    /// Lists a library `strict` did not load as one a person could approve, once per file and
    /// digest.
    fn found_library(&mut self, seen: &Seen<'_>, verdict: &str, policy: &PluginPolicy) {
        if self
            .found
            .iter()
            .any(|held| held.file == seen.file && held.digest == seen.digest)
        {
            return;
        }
        // What it declares is read from the very bytes that were hashed, not from the file again:
        // the file could have been replaced since.
        let declared = match declared_in(seen.bytes) {
            Ok(declared) => declared,
            Err(reason) => {
                self.failed.push(format!(
                    "{}: its declarations were not read: {reason}",
                    seen.file
                ));
                return;
            }
        };
        self.found.push(FoundLibrary {
            file: seen.file.to_owned(),
            digest: seen.digest.clone(),
            kinds: declared.kinds().map(str::to_owned).collect(),
            declared: declared
                .iter()
                .filter(|(key, _)| *key != "kind")
                .map(|(key, value)| format!("{key}={value}"))
                .collect(),
            verdict: verdict.to_owned(),
            signed: seen.signature.is_some(),
            publisher: seen
                .signature
                .and_then(|signature| {
                    policy
                        .pins
                        .publisher_of(seen.file, seen.sha256, signature, &verify_ed25519)
                })
                .map(|key| key.to_string()),
        });
    }
}

/// A verified copy, held open and shared-locked from the moment it is written until it is loaded.
/// Where the system allows, the handle denies other processes writing or deleting the file (on
/// Windows a share mode of read alone), so the copy cannot be swapped between the check and the
/// load; elsewhere [`Held::still_whole`] reads the path again right before the load.
struct Held {
    copy: PathBuf,
    file: File,
    digest: PeerId,
}

impl Held {
    /// Opens `copy`, locks it shared and checks that it holds `digest`.
    fn new(copy: PathBuf, digest: PeerId) -> std::io::Result<Self> {
        use std::io::Read;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ: nobody else may write, rename or delete it while it is held.
            options.share_mode(1);
        }
        let mut file = options.open(&copy)?;
        file.lock_shared()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if library_pin(&bytes) != digest {
            return Err(std::io::Error::other("changed after it was verified"));
        }
        Ok(Self { copy, file, digest })
    }

    /// Reads the copy by its path, as Guatiao will open it, and checks it is the file held and
    /// still holds the digest.
    fn still_whole(&self) -> std::io::Result<()> {
        let changed = || std::io::Error::other("changed after it was verified");
        if library_pin(&std::fs::read(&self.copy)?) != self.digest {
            return Err(changed());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let (held, found) = (self.file.metadata()?, std::fs::metadata(&self.copy)?);
            if (held.dev(), held.ino()) != (found.dev(), found.ino()) {
                return Err(changed());
            }
        }
        Ok(())
    }
}

/// Writes `bytes` into `directory` as `sha256-HEX.EXT`, unless a file of that name already
/// holds them, and returns its path. On Unix the directory is the Station user's alone and the
/// copy is read-only, so no other account can replace it.
fn copy_verified(directory: &Path, digest: &PeerId, bytes: &[u8]) -> std::io::Result<PathBuf> {
    copy_verified_as(
        directory,
        &format!("sha256-{}", digest.hex()),
        digest,
        bytes,
    )
}

/// [`copy_verified`] under the file stem `stem`, which must start with `sha256-` so that clearing finds it.
fn copy_verified_as(
    directory: &Path,
    stem: &str,
    digest: &PeerId,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    sources::restrict_to_owner(directory)?;
    let path = directory.join(format!("{stem}.{DLL_EXTENSION}"));
    if std::fs::read(&path).is_ok_and(|held| library_pin(&held) == *digest) {
        return Ok(path);
    }
    let mut copy = tempfile::NamedTempFile::new_in(directory)?;
    copy.write_all(bytes)?;
    copy.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        copy.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o500))?;
    }
    copy.persist(&path).map_err(|error| error.error)?;
    Ok(path)
}

/// The lock file of a verified directory. A scan holds it shared from before its first copy until
/// its last load; clearing holds it exclusive, so a copy cannot go between being written and
/// being loaded.
const VERIFIED_LOCK: &str = ".lock";

/// Opens the lock of `directory`, replacing a lock it is denied permission to open, and waits
/// for any clearing to end. The system releases the lock when the holder dies.
fn enter_verified(directory: &Path) -> std::io::Result<File> {
    enter_verified_with(directory, |options, path| options.open(path))
}

fn enter_verified_with(
    directory: &Path,
    mut open: impl FnMut(&OpenOptions, &Path) -> std::io::Result<File>,
) -> std::io::Result<File> {
    std::fs::create_dir_all(directory)?;
    let path = directory.join(VERIFIED_LOCK);
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        // A racing recovery cannot delete an open lock.
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    let lock = match open(&options, &path) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            open(&options, &path)?
        }
        result => result?,
    };
    lock.lock_shared()?;
    Ok(lock)
}

/// A shared lock on a copy this process loaded: what another process's clearing asks about, since
/// a mapped file cannot be relied on to refuse its deletion. `None` where no lock can be had.
fn hold_copy(copy: &Path) -> Option<File> {
    let file = File::open(copy).ok()?;
    file.lock_shared().ok()?;
    Some(file)
}

/// Removes the copies in `directory` this scan did not hand to Guatiao, past the newest `keep`.
/// While another scan is under way it removes nothing: the next scan clears them. A failure here
/// never fails the scan.
fn clear_verified(
    directory: &Path,
    scanning: std::io::Result<File>,
    used: &BTreeMap<PathBuf, PathBuf>,
    keep: KeepVerified,
    summary: &mut PluginScanSummary,
) {
    let KeepVerified::Newest(keep) = keep else {
        return;
    };
    let not_cleared = |error: std::io::Error| format!("{}: {error}", directory.display());
    let lock = match scanning {
        Ok(lock) => lock,
        Err(error) => {
            summary.verified_held.push(not_cleared(error));
            return;
        }
    };
    // A shared lock does not become exclusive in place: the copies this scan loaded are held on
    // their own, and any other scan that starts in the gap makes the attempt below fail.
    if let Err(error) = lock.unlock() {
        summary.verified_held.push(not_cleared(error));
        return;
    }
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return,
        Err(TryLockError::Error(error)) => {
            summary.verified_held.push(not_cleared(error));
            return;
        }
    }
    let listing = match std::fs::read_dir(directory) {
        Ok(listing) => listing,
        Err(error) => {
            summary.verified_held.push(not_cleared(error));
            return;
        }
    };
    let used: Vec<&std::ffi::OsStr> = used.keys().filter_map(|copy| copy.file_name()).collect();
    let mut unused: Vec<(std::time::SystemTime, PathBuf)> = listing
        .filter_map(Result::ok)
        .filter(|entry| is_verified_copy(&entry.path()) && !used.contains(&&*entry.file_name()))
        .map(|entry| {
            let written = entry.metadata().and_then(|metadata| metadata.modified());
            (written.unwrap_or(std::time::UNIX_EPOCH), entry.path())
        })
        .collect();
    unused.sort_unstable_by(|a, b| b.cmp(a));
    let keep = usize::try_from(keep).unwrap_or(usize::MAX);
    for (_, copy) in unused.into_iter().skip(keep) {
        let shown = copy.display().to_string();
        match remove_copy(&copy) {
            Ok(()) => summary.verified_removed.push(shown),
            Err(error) => summary.verified_held.push(format!("{shown}: {error}")),
        }
    }
}

/// Whether `path` is named as [`copy_verified`] names a copy.
fn is_verified_copy(path: &Path) -> bool {
    let is_dir = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let expected = if is_dir {
        sources::SCRIPT_COPY
    } else {
        DLL_EXTENSION
    };
    path.extension()
        .is_some_and(|extension| extension == expected)
        && path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("sha256-"))
}

/// Removes a copy unless a process holds it ([`hold_copy`]).
fn remove_copy(copy: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(copy)?.is_dir() {
        let held = File::open(copy.join(".held"))?;
        held.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => std::io::Error::other("another process holds it"),
            TryLockError::Error(error) => error,
        })?;
        drop(held);
        sources::make_writable(copy)?;
        return std::fs::remove_dir_all(copy);
    }
    let file = File::open(copy)?;
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => std::io::Error::other("another process holds it"),
        TryLockError::Error(error) => error,
    })?;
    std::fs::remove_file(copy)
}

/// Whether `signature` is `key`'s Ed25519 signature of `message`.
fn verify_ed25519(key: &PublisherKey, message: &[u8], signature: &[u8]) -> bool {
    UnparsedPublicKey::new(&ED25519, key.as_bytes())
        .verify(message, signature)
        .is_ok()
}

/// The file name a pin-set entry or a signature uses for the AI6 provider library at `path`.
fn provider_library_name(path: &Path) -> std::io::Result<String> {
    let not_one = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not an AI6 provider library, source file or script manifest",
        )
    };
    let is_manifest = path
        .file_name()
        .is_some_and(|name| sources::is_manifest_name(&name.to_string_lossy()));
    if is_manifest {
        let script =
            sources::read_manifest(path, &BundleLimits::default()).map_err(|_| not_one())?;
        if !script.kinds.iter().any(|kind| is_script_kind(kind)) {
            return Err(not_one());
        }
    } else {
        let probed = probe(path)?;
        if !declares_source(&probed.declared)
            && (!probed.entry || declares_ai6_kind(&probed.declared).is_err())
        {
            return Err(not_one());
        }
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))
}

/// The pin-set entry that accepts the AI6 provider library at `path` by its digest: what
/// `ai6 plugins pin PATH` prints.
///
/// # Errors
///
/// Returns an error when the file cannot be read or is not an AI6 provider library.
pub fn pin_entry(path: &Path) -> std::io::Result<LibraryPin> {
    let file = provider_library_name(path)?;
    Ok(LibraryPin::digest(
        file,
        PeerId::from_bytes(sources::pinned_sha256(path)?),
    ))
}

/// The pin-set entry that accepts whatever `publisher` signed for the name of the AI6 provider
/// library at `path`: what `ai6 plugins pin --publisher KEY PATH` prints.
///
/// # Errors
///
/// Returns an error when the file cannot be read or is not an AI6 provider library.
pub fn publisher_entry(path: &Path, publisher: PublisherKey) -> std::io::Result<LibraryPin> {
    Ok(LibraryPin::signed_by(
        provider_library_name(path)?,
        publisher,
    ))
}

/// What a `strict` scan would say about the libraries on `paths` under `pins`, with nothing loaded
/// and no copy written: `checked`, `refused`, `skipped`, `failed`, `unreadable` and `weakened`.
pub fn check_libraries(paths: &[PathBuf], pins: &PinSet) -> PluginScanSummary {
    let policy = PluginPolicy {
        profile: PluginProfile::Strict,
        pins: pins.clone(),
        verified_dir: None,
        keep_verified: KeepVerified::default(),
        source_settings: BTreeMap::new(),
        bundle_limits: BundleLimits::default(),
    };
    let mut summary = PluginScanSummary {
        profile: policy.profile.as_str().to_owned(),
        weakened: policy.pins.weakenings(),
        ..PluginScanSummary::default()
    };
    for candidate in candidates(paths, &mut summary) {
        check_candidate(&candidate, &policy, false, &mut summary, &mut Vec::new());
    }
    sources::check_scripts(
        paths,
        &policy,
        false,
        &mut summary,
        &mut BTreeMap::new(),
        &mut Vec::new(),
    );
    summary
}

/// A publisher's Ed25519 key: what signs provider libraries for a `publisher` entry. It belongs
/// on the host that builds them; a Station needs only [`PublisherSigner::public_key`].
#[derive(Debug)]
pub struct PublisherSigner(Ed25519KeyPair);

impl PublisherSigner {
    /// Makes a key and writes it to `path` as PKCS#8 DER, readable by this user alone (`0600` on
    /// Unix, an access list of its own on Windows). The key never leaves that file.
    ///
    /// # Errors
    ///
    /// `AlreadyExists` when `path` exists, which is left as it was; otherwise the filesystem's
    /// error, or the system's when its random source fails.
    pub fn generate(path: &Path) -> std::io::Result<Self> {
        let document = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
            .map_err(|_| std::io::Error::other("the system's random source failed"))?;
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        crate::private_file::create_new(path, document.as_ref())?;
        Self::from_der(document.as_ref())
    }

    /// Reads a PKCS#8 Ed25519 key, DER or PEM, from `path`: what [`PublisherSigner::generate`] or
    /// `openssl genpkey -algorithm ed25519` wrote.
    ///
    /// # Errors
    ///
    /// The filesystem's error, or `InvalidData` when it holds no such key. No message holds any
    /// of the file's text.
    pub fn read(path: &Path) -> std::io::Result<Self> {
        let bytes = zeroize::Zeroizing::new(std::fs::read(path)?);
        if !bytes.starts_with(b"-----") {
            return Self::from_der(&bytes);
        }
        let der = PrivatePkcs8KeyDer::from_pem_slice(&bytes).map_err(|_| not_a_key())?;
        Self::from_der(der.secret_pkcs8_der())
    }

    fn from_der(der: &[u8]) -> std::io::Result<Self> {
        Ed25519KeyPair::from_pkcs8_maybe_unchecked(der)
            .map(Self)
            .map_err(|_| not_a_key())
    }

    /// The key a `publisher` entry names.
    ///
    /// # Panics
    ///
    /// Never: an Ed25519 public key is 32 bytes.
    pub fn public_key(&self) -> PublisherKey {
        let bytes: [u8; 32] = self
            .0
            .public_key()
            .as_ref()
            .try_into()
            .expect("an Ed25519 public key is 32 bytes");
        PublisherKey::from_bytes(bytes)
    }

    /// Signs the AI6 provider library at `path`, over [`publisher_message`] for its file name and
    /// SHA-256, and writes the signature to `FILE.sig` beside it, replacing any there. Returns
    /// that path.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read or is not an AI6 provider library, or the
    /// signature cannot be written.
    pub fn sign(&self, path: &Path) -> std::io::Result<PathBuf> {
        let file = provider_library_name(path)?;
        let sha256 = sources::pinned_sha256(path)?;
        let signature = self.0.sign(&publisher_message(&file, &sha256));
        let written = path.with_file_name(format!("{file}.sig"));
        coqui_peer::file::replace(
            &written,
            signature.as_ref(),
            coqui_peer::file::Access::Default,
        )?;
        Ok(written)
    }
}

fn not_a_key() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "not a PKCS#8 Ed25519 private key",
    )
}

fn providers(registry: &Registry, kind: &str) -> Vec<ProviderInfo> {
    registry
        .providers(kind)
        .map(|provider| ProviderInfo {
            id: provider.id().to_string(),
            name: provider.display_name().to_string(),
            unavailable: provider.available().err().map(str::to_string),
        })
        .collect()
}

fn build<K>(
    registry: &Registry,
    provider: &str,
    config: Option<&Value>,
) -> Result<Box<K>, PluginBuildError>
where
    K: ?Sized + Kind,
    Box<K>: From<Instance<K>>,
{
    let offer = registry
        .offer::<K>(provider)
        .ok_or_else(|| PluginBuildError::NotFound {
            provider: provider.to_owned(),
        })?
        .map_err(|_: KindMismatch| PluginBuildError::WrongKind {
            provider: provider.to_owned(),
        })?;
    if let Err(reason) = offer.available() {
        return Err(PluginBuildError::Unavailable {
            provider: provider.to_owned(),
            reason: reason.to_string(),
        });
    }
    match config {
        Some(config) => offer
            .instantiate(config)
            .map(Box::<K>::from)
            .map_err(|error| {
                let reason = error.to_string();
                if error.status() == Status::GUATIAO_ERR_BAD_VALUE {
                    PluginBuildError::InvalidConfiguration {
                        provider: provider.to_owned(),
                        reason,
                    }
                } else {
                    PluginBuildError::Refused {
                        provider: provider.to_owned(),
                        reason,
                    }
                }
            }),
        None => {
            if let Some(instance) = offer.boxed() {
                return Ok(instance);
            }
            // A provider whose settings all have defaults is built with them.
            let defaults =
                guatiao::ToValue::to_value(&std::collections::BTreeMap::<String, String>::new());
            defaults
                .ok()
                .and_then(|defaults| {
                    let offer = registry.offer::<K>(provider)?.ok()?;
                    offer.instantiate(&defaults).ok()
                })
                .map(Box::<K>::from)
                .ok_or_else(|| PluginBuildError::ConfigurationRequired {
                    provider: provider.to_owned(),
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use guatiao::ToValue;

    use super::*;

    /// A terminal whose `tty` answer comes from its configuration, `true` without one.
    #[derive(guatiao::Provider)]
    #[provider(Terminal, id = "mock-x", name = "Configured mock", config = MockXConfig, form = MockXConfig)]
    struct MockX {
        tty: bool,
    }

    #[derive(
        guatiao::ToValue, guatiao::FromValue, guatiao::Schema, guatiao_intake::Form, Debug, Clone,
    )]
    #[map(crate = ::guatiao)]
    struct MockXConfig {
        /// Whether the terminal has a tty.
        #[schema(title = "Has a tty")]
        #[map(default = true)]
        tty: bool,
    }

    impl From<MockXConfig> for MockX {
        fn from(config: MockXConfig) -> Self {
            Self { tty: config.tty }
        }
    }

    impl Terminal for MockX {
        fn spawn(
            &self,
            _spec: &Value,
        ) -> Result<
            guatiao::library::Object<dyn crate::directorates::q::terminal::TerminalRun>,
            guatiao::library::ProviderError,
        > {
            Err(guatiao::library::ProviderError::new(
                Status::GUATIAO_ERR_INTERNAL,
                "starts nothing",
            ))
        }

        fn tty(&self) -> bool {
            self.tty
        }
    }

    mod mock_x {
        use super::*;

        crate::guatiao::local_providers!(id = "ai6-mock-x", version = "0.0.0", providers = [MockX]);
    }

    fn mock_x() -> Plugins {
        let mut registry = Registry::new("ai6-mock-x", env!("CARGO_PKG_VERSION"));
        registry
            .register_local("ai6-mock-x", mock_x::library)
            .expect("the mock registers");
        Plugins::from_registry(registry)
    }

    #[test]
    fn the_catalog_reports_each_provider_with_its_schema_and_form() {
        let catalog = mock_x().catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.id == "mock-x")
            .expect("the provider is reported");
        assert!(entry.serves(<dyn Terminal>::NAME), "{:?}", entry.kinds);
        assert_eq!(entry.name, "Configured mock");
        let schema = entry.schema_ref().expect("it takes a configuration");
        assert_eq!(
            schema.find("tty").expect("it declares tty").title(),
            "Has a tty"
        );
        let form = entry.form.as_ref().expect("it declares a form");
        assert!(
            guatiao::TryAsRef::<guatiao::Map>::try_as_ref(&**form).is_some(),
            "{form:?}"
        );
        assert!(entry.digest.starts_with("sha256:"));
        // A built-in secret provider is reported in the same way, with no change here.
        assert!(
            catalog
                .iter()
                .any(|entry| entry.serves(<dyn SecretProvider>::NAME))
        );
        // Past the budget the schema and form go and the digest stays.
        let bare = entry.clone().without_schema();
        assert!(bare.schema.is_none() && bare.form.is_none() && bare.schema_omitted);
        assert_eq!(bare.digest, entry.digest);
    }

    #[test]
    fn an_account_providers_entry_lists_its_kinds_with_their_schemas() {
        let catalog = Plugins::scan(&[]).catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.id == "anthropic_accounts")
            .expect("the Anthropic account provider is linked in");
        assert!(entry.serves(ACCOUNT_PROVIDER_KIND), "{:?}", entry.kinds);
        let [kind] = entry.account_kinds.as_slice() else {
            panic!("one kind: {:?}", entry.account_kinds);
        };
        assert_eq!(kind.id, "anthropic-api-key");
        assert_eq!(kind.provides, ["anthropic-api"]);
        assert!(kind.key && !kind.notices.is_empty());
        assert!(
            kind.endpoints
                .iter()
                .any(|endpoint| endpoint.key.as_deref() == Some("base_url")
                    && endpoint.default.is_some()),
            "{:?}",
            kind.endpoints
        );
        let settings = kind.settings.as_deref().expect("its settings schema");
        assert_eq!(
            crate::providers::credential_keys(settings),
            ["api_key"],
            "the credential is the property its schema marks sensitive"
        );
        let schema = guatiao::schema::read::SchemaRef::new(settings).expect("a schema");
        assert!(schema.find("base_url").is_some());
        assert!(kind.form.is_some(), "the form the schema implies");
        assert!(
            !kind.logins.is_empty() && kind.logins.iter().all(|login| !login.title.is_empty()),
            "{:?}",
            kind.logins
        );
        // Past the budget the schemas and forms go, the kinds and the digest stay.
        let bare = entry.clone().without_schema();
        assert!(bare.schema_omitted);
        assert_eq!(bare.account_kinds[0].id, "anthropic-api-key");
        assert!(
            bare.account_kinds[0].settings.is_some() && bare.account_kinds[0].form.is_none(),
            "the schema that tells a credential from a setting stays"
        );
        assert_eq!(bare.digest, entry.digest);
        // The OpenAI key is its vendor's, and a provider that is no account provider lists none.
        let openai = catalog
            .iter()
            .find(|entry| entry.id == "openai_accounts")
            .expect("the OpenAI account provider is linked in");
        assert_eq!(openai.account_kinds[0].id, "openai-api-key");
        assert!(
            catalog
                .iter()
                .filter(|entry| !entry.serves(ACCOUNT_PROVIDER_KIND))
                .all(|entry| entry.account_kinds.is_empty())
        );
    }

    #[test]
    fn an_account_provider_whose_offers_fail_reports_no_kinds_and_says_why() {
        // A provider of the kind that cannot be built has no `offers()` to read.
        let entries = account_kinds(&mock_x(), "mock-x");
        let why = entries.expect_err("mock-x is no account provider");
        assert!(why.contains("its account kinds could not be read"), "{why}");
    }

    #[test]
    fn a_station_record_provider_table_configures_a_provider_built_with_none() {
        assert!(mock_x().terminal("mock-x", None).unwrap().tty());
        let record: BTreeMap<String, ChosenSettings> =
            crate::directorates::m::records::from_toml::<
                crate::directorates::m::config::StationRuntime,
            >(
                "[providers.mock-x]
tty = false
",
            )
            .unwrap()
            .providers;
        let configured = mock_x().provider_configs(record);
        assert!(!configured.terminal("mock-x", None).unwrap().tty());
        let own = MockXConfig { tty: true }.to_value().unwrap();
        assert!(configured.terminal("mock-x", Some(&own)).unwrap().tty());
    }

    #[test]
    fn construction_reports_a_missing_provider_by_kind() {
        let plugins = Plugins::scan(&[]);
        assert!(matches!(
            plugins.handler("claude", None),
            Err(PluginBuildError::NotFound { provider }) if provider == "claude"
        ));
        assert!(matches!(
            plugins.terminal("pty", None),
            Err(PluginBuildError::NotFound { provider }) if provider == "pty"
        ));
        assert!(matches!(
            plugins.safehouse("worktree", None),
            Err(PluginBuildError::NotFound { provider }) if provider == "worktree"
        ));
        assert!(matches!(
            plugins.transport_sources("nonesuch", None),
            Err(PluginBuildError::NotFound { provider }) if provider == "nonesuch"
        ));
        assert!(matches!(
            plugins.source("github", None),
            Err(PluginBuildError::NotFound { provider }) if provider == "github"
        ));
        assert!(matches!(
            plugins.authenticator("password", None),
            Err(PluginBuildError::NotFound { provider }) if provider == "password"
        ));
        assert!(matches!(
            plugins.directory("people", None),
            Err(PluginBuildError::NotFound { provider }) if provider == "people"
        ));
        assert!(matches!(
            plugins.authorizer("roles", None),
            Err(PluginBuildError::NotFound { provider }) if provider == "roles"
        ));
    }

    /// The directory the test binary sits in: Cargo builds the access plugins that the
    /// dev-dependencies name (never used in code) beside it.
    fn plugin_directory() -> PathBuf {
        std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    fn text(value: &str) -> Value {
        value.to_owned().to_value().unwrap()
    }

    fn list(values: Vec<Value>) -> Value {
        std::collections::VecDeque::from(values).to_value().unwrap()
    }

    fn object(entries: Vec<(&str, Value)>) -> Value {
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect::<std::collections::BTreeMap<String, Value>>()
            .to_value()
            .unwrap()
    }

    #[test]
    fn the_shared_access_plugins_load_under_their_ids() {
        let plugins = Plugins::scan(&[plugin_directory()]);
        let ids = |providers: Vec<ProviderInfo>| -> Vec<String> {
            providers.into_iter().map(|provider| provider.id).collect()
        };
        let authenticators = ids(plugins.authenticators());
        for id in [
            "coqui_access_password",
            "coqui_access_key",
            "coqui_access_ldap",
            "coqui_access_proxy",
            "coqui_access_mtls",
        ] {
            assert!(
                authenticators.iter().any(|loaded| loaded == id),
                "{id} in {authenticators:?}; {:?}",
                plugins.scan_summary()
            );
        }
        let directories = ids(plugins.directories());
        for id in [
            "coqui_access_password",
            "coqui_access_key",
            "coqui_access_ldap",
            "coqui_access_mtls",
        ] {
            assert!(directories.iter().any(|loaded| loaded == id), "{id}");
        }
        assert!(ids(plugins.authorizers()).contains(&"coqui_roles".to_owned()));
        assert!(ids(plugins.account_managers()).contains(&"coqui_access_password".to_owned()));
        assert!(plugins.scan_summary().failed.is_empty());
    }

    #[test]
    fn the_password_provider_reads_a_file_source_and_logs_a_person_in() {
        use crate::{AccountPut, Attempt, Verdict};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("accounts.toml");
        let plugins = Plugins::scan(&[plugin_directory()]);
        let config = object(vec![
            (
                "source",
                object(vec![(
                    "file",
                    object(vec![
                        ("path", text(path.to_str().unwrap())),
                        ("format", text("toml")),
                    ]),
                )]),
            ),
            (
                "argon2",
                object(vec![
                    ("memory_kib", 64_u32.to_value().unwrap()),
                    ("iterations", 1_u32.to_value().unwrap()),
                ]),
            ),
        ]);
        let accounts = plugins
            .accounts("coqui_access_password", Some(&config))
            .unwrap();
        accounts
            .put(AccountPut {
                name: "007".to_owned(),
                secret: Some("correct horse".to_owned()),
                groups: Some(vec!["field".to_owned()]),
                ..AccountPut::default()
            })
            .unwrap();
        let authenticator = plugins
            .authenticator("coqui_access_password", Some(&config))
            .unwrap();
        let people = plugins
            .directory("coqui_access_password", Some(&config))
            .unwrap();
        let attempt = |secret: &str| Attempt {
            name: Some("007".to_owned()),
            secret: Some(secret.to_owned()),
            ..Attempt::default()
        };
        assert_eq!(
            authenticator.authenticate(attempt("wrong")).unwrap(),
            Verdict::Invalid
        );
        let Verdict::Valid(lookup) = authenticator
            .authenticate(attempt("correct horse"))
            .unwrap()
        else {
            panic!("the stored account should log in");
        };
        let person = people.lookup(lookup.clone()).unwrap().unwrap();
        assert_eq!(person.name, "007");
        assert_eq!(person.groups, ["field"]);

        // Loaded behind a cache, the directory answers a repeated lookup from memory until
        // the account changes.
        let cached = plugins
            .cached_directory(
                "coqui_access_password",
                Some(&config),
                CacheOptions::default(),
            )
            .unwrap();
        assert_eq!(cached.options(), CacheOptions::default());
        assert_eq!(cached.lookup(lookup.clone()).unwrap().unwrap().name, "007");
        accounts.remove("007".to_owned()).unwrap();
        assert!(
            cached.lookup(lookup.clone()).unwrap().is_some(),
            "kept for the cache's ttl"
        );
        cached.invalidate(&lookup);
        assert!(cached.lookup(lookup).unwrap().is_none());
    }

    /// A directory under the build's own output: a library loaded from it stays mapped for
    /// the test process, so Windows cannot remove it when the test ends, and `cargo clean`
    /// then does.
    fn scratch() -> tempfile::TempDir {
        let parent = plugin_directory().join("plugin-scratch");
        std::fs::create_dir_all(&parent).unwrap();
        tempfile::tempdir_in(parent).unwrap()
    }

    /// A directory holding one provider library, the roles plugin, as `roles.EXT`.
    fn one_library() -> (tempfile::TempDir, PathBuf, Vec<u8>) {
        let original = std::fs::read_dir(plugin_directory())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == DLL_EXTENSION)
                    && path
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().contains("coqui_roles_plugin"))
            })
            .expect("the roles plugin is built beside the test binary");
        let directory = scratch();
        let library = directory.path().join(format!("roles.{DLL_EXTENSION}"));
        let bytes = std::fs::read(original).unwrap();
        std::fs::write(&library, &bytes).unwrap();
        (directory, library, bytes)
    }

    fn file_name() -> String {
        format!("roles.{DLL_EXTENSION}")
    }

    fn has_roles(plugins: &Plugins) -> bool {
        plugins
            .authorizers()
            .iter()
            .any(|provider| provider.id == "coqui_roles")
    }

    /// The library with its last byte changed: still a library a probe reads, other bytes.
    fn tamper(library: &Path) {
        let mut bytes = std::fs::read(library).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x5a;
        std::fs::write(library, bytes).unwrap();
    }

    #[test]
    fn a_pinned_library_loads_from_its_verified_copy() {
        let (directory, library, bytes) = one_library();
        let verified = scratch();
        let pins = PinSet::new().library(LibraryPin::digest(file_name(), library_pin(&bytes)));
        let policy = PluginPolicy::new(Some(pins), verified.path());
        assert_eq!(
            policy.profile(),
            PluginProfile::Strict,
            "a pin set defaults to strict"
        );

        let plugins = policy.scan(&[directory.path().to_path_buf()]);
        let summary = plugins.scan_summary();
        assert!(has_roles(&plugins), "{summary:?}");
        assert!(
            summary.refused.is_empty() && summary.weakened.is_empty(),
            "{summary:?}"
        );
        let check = &summary.checked[0];
        assert_eq!(check.digest, library_pin(&bytes).to_string());
        assert!(
            check.verdict.starts_with("accepted: pin sha256:"),
            "{check:?}"
        );
        let copy = verified.path().join(format!(
            "sha256-{}.{DLL_EXTENSION}",
            library_pin(&bytes).hex()
        ));
        assert_eq!(check.loaded_from.as_deref(), copy.to_str());
        assert_eq!(std::fs::read(&copy).unwrap(), bytes);
        assert_eq!(summary.loaded, [library.display().to_string()]);
    }

    #[test]
    fn a_changed_byte_is_refused_under_strict_with_both_digests() {
        let (directory, library, bytes) = one_library();
        let verified = scratch();
        let pin = library_pin(&bytes);
        tamper(&library);
        let found = library_pin(&std::fs::read(&library).unwrap());
        let pins = PinSet::new().library(LibraryPin::digest(file_name(), pin));

        let plugins =
            PluginPolicy::new(Some(pins), verified.path()).scan(&[directory.path().to_path_buf()]);
        let summary = plugins.scan_summary();
        assert!(!has_roles(&plugins));
        assert_eq!(summary.refused.len(), 1, "{summary:?}");
        assert!(
            summary.refused[0].contains(&format!("expected {pin}, found {found}")),
            "{summary:?}"
        );
        assert!(summary.loaded.is_empty());
    }

    #[test]
    fn report_loads_an_unpinned_or_unmatched_library_and_lists_it() {
        let (directory, library, bytes) = one_library();
        let plugins = Plugins::scan(&[directory.path().to_path_buf()]);
        let summary = plugins.scan_summary();
        assert_eq!(summary.profile, "report");
        assert!(has_roles(&plugins));
        let digest = library_pin(&bytes).to_string();
        let unpinned =
            crate::station::settings_status::SettingsNotice::plugin(&summary.weakened[0]);
        assert_eq!(
            unpinned.class,
            crate::station::settings_status::SettingsClass::RiskStatus
        );
        assert!(unpinned.log_line("ai6").starts_with("ai6: info:"));
        assert!(
            summary
                .weakened
                .iter()
                .any(|line| line.contains("not pinned") && line.contains(&digest)),
            "{summary:?}"
        );

        // A loaded library stays mapped (and on Windows, locked): change a fresh copy.
        let (changed, changed_library, _) = one_library();
        tamper(&changed_library);
        drop(library);
        let pins = PinSet::new().library(LibraryPin::digest(file_name(), library_pin(&bytes)));
        let verified = scratch();
        let policy = PluginPolicy::new(Some(pins), verified.path())
            .into_builder()
            .profile(PluginProfile::Report)
            .build();
        let plugins = policy.scan(&[changed.path().to_path_buf()]);
        assert!(has_roles(&plugins), "report still loads it");
        let unmatched = crate::station::settings_status::SettingsNotice::plugin(
            &plugins.scan_summary().weakened[0],
        );
        let said = unmatched.log_line("ai6");
        assert!(said.starts_with("ai6: warning:"), "{said}");
        assert!(
            said.contains("expected") && said.contains("found"),
            "{said}"
        );
        assert!(
            plugins
                .scan_summary()
                .weakened
                .iter()
                .any(|line| line.contains("not accepted by its pin")),
            "{:?}",
            plugins.scan_summary()
        );
        assert!(std::fs::read_dir(verified.path()).unwrap().next().is_none());
    }

    #[test]
    fn strict_refuses_an_unpinned_library_and_off_loads_it_as_a_weakening() {
        let (directory, _library, _bytes) = one_library();
        let verified = scratch();
        let strict = PluginPolicy::new(Some(PinSet::new()), verified.path());
        let plugins = strict.scan(&[directory.path().to_path_buf()]);
        assert!(!has_roles(&plugins));
        assert!(plugins.scan_summary().refused[0].contains("is not pinned"));

        let off = strict.into_builder().profile(PluginProfile::Off).build();
        let plugins = off.scan(&[directory.path().to_path_buf()]);
        assert!(has_roles(&plugins));
        assert!(plugins.scan_summary().weakened[0].contains("off"));
    }

    fn publisher() -> (ring::signature::Ed25519KeyPair, PublisherKey) {
        use ring::signature::KeyPair;
        let random = ring::rand::SystemRandom::new();
        let document = ring::signature::Ed25519KeyPair::generate_pkcs8(&random).unwrap();
        let pair = ring::signature::Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();
        let key = PublisherKey::from_bytes(pair.public_key().as_ref().try_into().unwrap());
        (pair, key)
    }

    fn sign(pair: &ring::signature::Ed25519KeyPair, library: &Path) {
        use sha2::{Digest, Sha256};
        let digest: [u8; 32] = Sha256::digest(std::fs::read(library).unwrap()).into();
        let file = library.file_name().unwrap().to_str().unwrap();
        let message = crate::directorates::registry::bona_fides::publisher_message(file, &digest);
        let mut signature = library.as_os_str().to_owned();
        signature.push(".sig");
        std::fs::write(signature, pair.sign(&message).as_ref()).unwrap();
    }

    #[test]
    fn a_signed_library_renamed_into_another_providers_slot_is_refused() {
        let (directory, library, bytes) = one_library();
        let (pair, key) = publisher();
        sign(&pair, &library);
        // The same bytes and signature, put where another provider's library goes.
        let other = format!("other.{DLL_EXTENSION}");
        let slot = scratch();
        std::fs::write(slot.path().join(&other), &bytes).unwrap();
        let mut signature = library.as_os_str().to_owned();
        signature.push(".sig");
        std::fs::copy(signature, slot.path().join(format!("{other}.sig"))).unwrap();
        drop(directory);
        let verified = scratch();
        let policy = PluginPolicy::new(
            Some(PinSet::new().library(LibraryPin::signed_by(other, key))),
            verified.path(),
        );
        let plugins = policy.scan(&[slot.path().to_path_buf()]);
        assert!(!has_roles(&plugins), "{:?}", plugins.scan_summary());
        assert!(
            plugins.scan_summary().refused[0]
                .contains(&format!("publisher {key}: the signature does not verify")),
            "{:?}",
            plugins.scan_summary()
        );
    }

    #[test]
    fn a_library_its_publisher_signed_loads_and_a_tampered_one_or_another_key_is_refused() {
        let (directory, library, _bytes) = one_library();
        let (pair, key) = publisher();
        sign(&pair, &library);
        let verified = scratch();
        let policy = |key: PublisherKey| {
            PluginPolicy::new(
                Some(PinSet::new().library(LibraryPin::signed_by(file_name(), key))),
                verified.path(),
            )
        };
        let scan = |key| policy(key).scan(&[directory.path().to_path_buf()]);

        let plugins = scan(key);
        assert!(has_roles(&plugins), "{:?}", plugins.scan_summary());
        assert_eq!(
            plugins.scan_summary().checked[0].verdict,
            format!("accepted: publisher {key}")
        );

        let (_, stranger) = publisher();
        let plugins = scan(stranger);
        assert!(!has_roles(&plugins));
        assert!(
            plugins.scan_summary().refused[0].contains(&format!(
                "publisher {stranger}: the signature does not verify"
            )),
            "{:?}",
            plugins.scan_summary()
        );

        tamper(&library);
        let plugins = scan(key);
        assert!(!has_roles(&plugins));
        assert!(
            plugins.scan_summary().refused[0]
                .contains(&format!("publisher {key}: the signature does not verify")),
            "{:?}",
            plugins.scan_summary()
        );
    }

    /// Bytes that still load as the roles plugin and hash differently: a rebuild, to a pin set.
    fn rebuilt(bytes: &[u8]) -> Vec<u8> {
        let mut rebuilt = bytes.to_vec();
        rebuilt.extend_from_slice(b"rebuilt");
        rebuilt
    }

    /// A fresh directory holding `bytes` as `roles.EXT`.
    fn holding(bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let directory = scratch();
        let library = directory.path().join(file_name());
        std::fs::write(&library, bytes).unwrap();
        (directory, library)
    }

    fn digest_policy(bytes: &[u8], verified: &Path) -> PluginPolicy {
        PluginPolicy::new(
            Some(PinSet::new().library(LibraryPin::digest(file_name(), library_pin(bytes)))),
            verified,
        )
    }

    fn copy_of(bytes: &[u8], verified: &Path) -> PathBuf {
        verified.join(format!(
            "sha256-{}.{DLL_EXTENSION}",
            library_pin(bytes).hex()
        ))
    }

    /// A copy nothing loads, written `hours` ago.
    fn old_copy(verified: &Path, name: &str, hours: u64) -> PathBuf {
        let copy = verified.join(format!("sha256-{name}.{DLL_EXTENSION}"));
        std::fs::write(&copy, name).unwrap();
        let written = std::time::SystemTime::now() - std::time::Duration::from_secs(hours * 3600);
        OpenOptions::new()
            .write(true)
            .open(&copy)
            .unwrap()
            .set_modified(written)
            .unwrap();
        copy
    }

    #[test]
    fn an_unopenable_verified_lock_is_recreated_once() {
        let verified = scratch();
        let path = verified.path().join(VERIFIED_LOCK);
        std::fs::write(&path, "old lock").unwrap();
        let mut attempts = 0;
        let lock = enter_verified_with(verified.path(), |options, lock_path| {
            assert_eq!(lock_path, path);
            attempts += 1;
            if attempts == 1 {
                Err(std::io::ErrorKind::PermissionDenied.into())
            } else {
                assert!(!lock_path.exists(), "the old lock should have been removed");
                options.open(lock_path)
            }
        })
        .expect("recreate the denied lock");
        assert_eq!(attempts, 2);
        assert_eq!(lock.metadata().unwrap().len(), 0);
    }

    #[test]
    fn other_open_errors_leave_the_verified_lock_in_place() {
        let verified = scratch();
        let path = verified.path().join(VERIFIED_LOCK);
        std::fs::write(&path, "old lock").unwrap();
        let mut attempts = 0;
        let error = enter_verified_with(verified.path(), |_, _| {
            attempts += 1;
            Err(std::io::ErrorKind::InvalidInput.into())
        })
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(attempts, 1);
        assert_eq!(std::fs::read(&path).unwrap(), b"old lock");
    }

    #[test]
    fn a_verified_lock_retry_failure_is_returned() {
        let verified = scratch();
        let path = verified.path().join(VERIFIED_LOCK);
        std::fs::write(&path, "old lock").unwrap();
        let mut attempts = 0;
        let error = enter_verified_with(verified.path(), |_, _| {
            attempts += 1;
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("attempt {attempts}"),
            ))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "attempt 2");
        assert_eq!(attempts, 2);
        assert!(!path.exists());
    }

    #[test]
    fn a_strict_scan_keeps_what_it_loaded_and_the_newest_and_removes_the_rest() {
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let oldest = old_copy(verified.path(), "oldest", 50);
        let older = old_copy(verified.path(), "older", 40);
        let old = old_copy(verified.path(), "old", 30);
        let newer = old_copy(verified.path(), "newer", 20);
        let newest = old_copy(verified.path(), "newest", 10);
        let other_kind = verified.path().join("sha256-note.txt");
        let not_a_copy = verified.path().join(format!("kept.{DLL_EXTENSION}"));
        std::fs::write(&other_kind, "not a library").unwrap();
        std::fs::write(&not_a_copy, "not named as a copy").unwrap();

        let policy = digest_policy(&bytes, verified.path())
            .into_builder()
            .keep_verified(KeepVerified::Newest(2))
            .build();
        let plugins = policy.scan(&[directory.path().to_path_buf()]);
        let summary = plugins.scan_summary();

        assert!(has_roles(&plugins), "{summary:?}");
        assert!(copy_of(&bytes, verified.path()).exists(), "what it loaded");
        assert!(newest.exists() && newer.exists(), "{summary:?}");
        assert!(
            !old.exists() && !older.exists() && !oldest.exists(),
            "{summary:?}"
        );
        assert!(other_kind.exists() && not_a_copy.exists(), "not its files");
        let mut removed = summary.verified_removed.clone();
        removed.sort();
        let mut expected = [&old, &older, &oldest].map(|copy| copy.display().to_string());
        expected.sort();
        assert_eq!(removed, expected);
        assert!(summary.verified_held.is_empty(), "{summary:?}");
    }

    #[test]
    fn keep_zero_removes_every_unused_copy_and_none_removes_nothing() {
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let stale = old_copy(verified.path(), "stale", 1);
        let scan = |keep| {
            let policy = digest_policy(&bytes, verified.path())
                .into_builder()
                .keep_verified(keep)
                .build();
            policy.scan(&[directory.path().to_path_buf()])
        };

        let plugins = scan(KeepVerified::All);
        assert!(has_roles(&plugins));
        assert!(plugins.scan_summary().verified_removed.is_empty());
        assert!(stale.exists(), "none is no limit");

        let plugins = scan(KeepVerified::Newest(0));
        assert!(has_roles(&plugins), "{:?}", plugins.scan_summary());
        assert!(!stale.exists());
        assert!(
            copy_of(&bytes, verified.path()).exists(),
            "what it loaded stays at any count"
        );
    }

    #[test]
    fn only_a_strict_scan_clears_the_verified_directory() {
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let stale = old_copy(verified.path(), "stale", 1);
        for profile in [PluginProfile::Report, PluginProfile::Off] {
            let policy = digest_policy(&bytes, verified.path())
                .into_builder()
                .keep_verified(KeepVerified::Newest(0))
                .profile(profile)
                .build();
            let plugins = policy.scan(&[directory.path().to_path_buf()]);
            assert!(has_roles(&plugins), "{profile:?}");
            assert!(stale.exists(), "{profile:?}");
        }
    }

    #[test]
    fn a_copy_another_process_holds_stays_without_failing_the_scan_and_goes_later() {
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let held = old_copy(verified.path(), "held", 1);
        let holder = File::open(&held).unwrap();
        holder.lock_shared().unwrap();
        let scan = || {
            let policy = digest_policy(&bytes, verified.path())
                .into_builder()
                .keep_verified(KeepVerified::Newest(0))
                .build();
            policy.scan(&[directory.path().to_path_buf()])
        };

        let plugins = scan();
        let summary = plugins.scan_summary();
        assert!(has_roles(&plugins), "{summary:?}");
        assert!(summary.failed.is_empty(), "{summary:?}");
        assert!(held.exists());
        assert_eq!(summary.verified_held.len(), 1, "{summary:?}");
        assert!(
            summary.verified_held[0].contains(&held.display().to_string())
                && summary.verified_held[0].contains("another process holds it"),
            "{summary:?}"
        );

        drop(holder);
        let plugins = scan();
        assert!(!held.exists(), "{:?}", plugins.scan_summary());
    }

    /// What holding a library looks like to a clearing on Windows beyond any lock: the system
    /// refuses to open or delete a file another handle shares nothing of.
    #[cfg(windows)]
    #[test]
    fn a_copy_open_without_delete_sharing_stays_without_failing_the_scan() {
        use std::os::windows::fs::OpenOptionsExt;
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let held = old_copy(verified.path(), "held", 1);
        let holder = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&held)
            .unwrap();

        let policy = digest_policy(&bytes, verified.path())
            .into_builder()
            .keep_verified(KeepVerified::Newest(0))
            .build();
        let plugins = policy.scan(&[directory.path().to_path_buf()]);
        let summary = plugins.scan_summary();
        assert!(has_roles(&plugins), "{summary:?}");
        assert!(summary.failed.is_empty(), "{summary:?}");
        assert!(summary.verified_removed.is_empty(), "{summary:?}");
        assert!(
            summary.verified_held[0].contains(&held.display().to_string()),
            "{summary:?}"
        );
        drop(holder);
        assert!(held.exists());
    }

    #[test]
    fn a_loaded_copy_stays_held_so_a_later_clearing_leaves_it() {
        let (first, _library, bytes) = one_library();
        let verified = scratch();
        let plugins = digest_policy(&bytes, verified.path()).scan(&[first.path().to_path_buf()]);
        assert!(has_roles(&plugins), "{:?}", plugins.scan_summary());
        let loaded = copy_of(&bytes, verified.path());
        assert!(matches!(
            File::open(&loaded).unwrap().try_lock(),
            Err(TryLockError::WouldBlock)
        ));

        // A new build scanned by another process, which keeps nothing it did not load.
        let new = rebuilt(&bytes);
        let (second, _second_library) = holding(&new);
        let policy = digest_policy(&new, verified.path())
            .into_builder()
            .keep_verified(KeepVerified::Newest(0))
            .build();
        let later = policy.scan(&[second.path().to_path_buf()]);
        let summary = later.scan_summary();
        assert!(has_roles(&later), "{summary:?}");
        assert!(loaded.exists(), "{summary:?}");
        assert!(
            summary.verified_held[0].contains(&loaded.display().to_string()),
            "{summary:?}"
        );
        drop(plugins);
        assert!(
            matches!(
                File::open(&loaded).unwrap().try_lock(),
                Err(TryLockError::WouldBlock)
            ),
            "the mapping outlives the value, and so does the lock"
        );
    }

    /// Puts other bytes where the verified copy stands, by renaming a file over it as a process
    /// that may write the directory could. A platform that refuses the replacement while the
    /// copy is held is as good: the copy is then untouched.
    fn swap_copy(copy: &Path, other: &[u8]) {
        let beside = copy.with_extension("swap");
        std::fs::write(&beside, other).unwrap();
        if std::fs::rename(&beside, copy).is_err() {
            let _ = std::fs::remove_file(&beside);
        }
    }

    #[test]
    fn a_copy_replaced_after_it_was_verified_is_never_loaded() {
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let other = rebuilt(&bytes);
        let plugins = Plugins::scan_checked(
            &[directory.path().to_path_buf()],
            &digest_policy(&bytes, verified.path()),
            &|copies| copies.iter().for_each(|copy| swap_copy(copy, &other)),
        );
        let copy = copy_of(&bytes, verified.path());
        let held = std::fs::read(&copy).unwrap();
        if has_roles(&plugins) {
            assert_eq!(held, bytes, "what loaded is what was verified");
        } else {
            let summary = plugins.scan_summary();
            assert!(
                summary
                    .failed
                    .iter()
                    .any(|failure| failure.contains("changed after it was verified")),
                "{summary:?}"
            );
        }
    }

    #[test]
    fn a_scan_under_way_elsewhere_stops_the_clearing_until_it_ends() {
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let stale = old_copy(verified.path(), "stale", 1);
        // Holds the lock as a scan does between its first copy and its last load.
        let elsewhere = enter_verified(verified.path()).unwrap();
        let scan = || {
            let policy = digest_policy(&bytes, verified.path())
                .into_builder()
                .keep_verified(KeepVerified::Newest(0))
                .build();
            policy.scan(&[directory.path().to_path_buf()])
        };

        let plugins = scan();
        assert!(has_roles(&plugins), "{:?}", plugins.scan_summary());
        assert!(stale.exists(), "{:?}", plugins.scan_summary());

        drop(elsewhere);
        let plugins = scan();
        assert!(!stale.exists(), "{:?}", plugins.scan_summary());
    }

    #[test]
    fn a_scan_waits_for_a_clearing_under_way_and_then_loads() {
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let clearing = enter_verified(verified.path()).unwrap();
        clearing.unlock().unwrap();
        clearing.try_lock().unwrap();

        let (done, finished) = std::sync::mpsc::channel();
        let policy = digest_policy(&bytes, verified.path());
        let paths = [directory.path().to_path_buf()];
        std::thread::spawn(move || {
            let plugins = policy.scan(&paths);
            done.send(has_roles(&plugins)).unwrap();
        });
        // It cannot finish while the lock is held, however fast the machine.
        assert!(
            finished
                .recv_timeout(std::time::Duration::from_secs(2))
                .is_err()
        );
        assert!(
            !copy_of(&bytes, verified.path()).exists(),
            "no copy is written during a clearing"
        );

        drop(clearing);
        assert!(
            finished
                .recv_timeout(std::time::Duration::from_secs(300))
                .unwrap()
        );
    }

    #[test]
    fn a_lock_that_cannot_be_taken_stops_the_clearing_and_not_the_scan() {
        let (directory, _library, bytes) = one_library();
        let verified = scratch();
        let stale = old_copy(verified.path(), "stale", 1);
        std::fs::create_dir(verified.path().join(VERIFIED_LOCK)).unwrap();

        let policy = digest_policy(&bytes, verified.path())
            .into_builder()
            .keep_verified(KeepVerified::Newest(0))
            .build();
        let plugins = policy.scan(&[directory.path().to_path_buf()]);
        let summary = plugins.scan_summary();
        assert!(has_roles(&plugins), "{summary:?}");
        assert!(stale.exists());
        assert!(
            summary.verified_held[0].contains(&verified.path().display().to_string()),
            "{summary:?}"
        );
    }

    #[test]
    fn a_library_strict_does_not_load_is_found_with_what_a_person_needs_to_approve_it() {
        let (directory, library, bytes) = one_library();
        let verified = scratch();
        let digest = library_pin(&bytes).to_string();
        let pins = |entries: Vec<LibraryPin>| {
            let policy = entries.into_iter().fold(PinSet::new(), PinSet::library);
            PluginPolicy::new(Some(policy), verified.path())
        };
        let (pair, key) = publisher();
        let elsewhere = LibraryPin::signed_by(format!("other.{DLL_EXTENSION}"), key);
        let scan = |policy: &PluginPolicy| {
            policy
                .scan(&[directory.path().to_path_buf()])
                .scan_summary()
                .clone()
        };

        // Named by no record: found, its kinds read as data, and nobody recognised as signer.
        let summary = scan(&pins(vec![elsewhere.clone()]));
        assert_eq!(summary.found.len(), 1, "{summary:?}");
        let found = &summary.found[0];
        assert_eq!(found.file, file_name());
        assert_eq!(found.digest, digest);
        assert_eq!(found.verdict, "unpinned");
        assert!(!found.kinds.is_empty() && !found.signed && found.publisher.is_none());

        // Signed by a key the records name for another file: the key is told.
        sign(&pair, &library);
        let summary = scan(&pins(vec![elsewhere.clone()]));
        let found = &summary.found[0];
        assert!(found.signed);
        assert_eq!(found.publisher, Some(key.to_string()));

        // Signed by a key no record names: signed, publisher unknown.
        let (_, stranger) = publisher();
        let summary = scan(&pins(vec![LibraryPin::signed_by(
            format!("other.{DLL_EXTENSION}"),
            stranger,
        )]));
        assert!(summary.found[0].signed && summary.found[0].publisher.is_none());

        // A record names the file and not these bytes: found, with why.
        let summary = scan(&pins(vec![LibraryPin::digest(
            file_name(),
            library_pin(b"some other build"),
        )]));
        assert!(
            summary.found[0].verdict.starts_with("refused: expected "),
            "{summary:?}"
        );

        // Accepted: loaded, and not offered.
        let summary = scan(&digest_policy(&bytes, verified.path()));
        assert!(summary.found.is_empty(), "{summary:?}");

        // Under report it loads, so there is nothing to approve.
        let report = pins(vec![elsewhere])
            .into_builder()
            .profile(PluginProfile::Report)
            .build();
        assert!(scan(&report).found.is_empty());
    }

    #[test]
    fn a_publisher_entry_refuses_a_library_with_no_signature_under_strict() {
        let (directory, _library, _bytes) = one_library();
        let (_, key) = publisher();
        let verified = scratch();
        let policy = PluginPolicy::new(
            Some(PinSet::new().library(LibraryPin::signed_by(file_name(), key))),
            verified.path(),
        );
        let plugins = policy.scan(&[directory.path().to_path_buf()]);
        assert!(!has_roles(&plugins));
        assert!(
            plugins.scan_summary().refused[0]
                .contains(&format!("no signature file {}.sig", file_name())),
            "{:?}",
            plugins.scan_summary()
        );
    }

    #[test]
    fn a_rebuilt_library_loads_under_the_same_publisher_entry_and_both_refuses_it() {
        let (first, library, bytes) = one_library();
        let (pair, key) = publisher();
        sign(&pair, &library);
        let new = rebuilt(&bytes);
        let (second, new_library) = holding(&new);
        sign(&pair, &new_library);
        let verified = scratch();
        let scan = |directory: &Path, entry: LibraryPin| {
            let pins = PinSet::new().library(entry);
            PluginPolicy::new(Some(pins), verified.path()).scan(&[directory.to_path_buf()])
        };
        let entry = LibraryPin::signed_by(file_name(), key);

        let plugins = scan(first.path(), entry.clone());
        assert!(has_roles(&plugins), "{:?}", plugins.scan_summary());
        let plugins = scan(second.path(), entry);
        assert!(has_roles(&plugins), "{:?}", plugins.scan_summary());
        assert_eq!(
            plugins.scan_summary().checked[0].loaded_from.as_deref(),
            copy_of(&new, verified.path()).to_str()
        );

        // Asked for both, the same key's signature does not stand in for the pinned bytes.
        let both = LibraryPin::digest(file_name(), library_pin(&bytes))
            .publisher(key)
            .requiring_both();
        let plugins = scan(first.path(), both.clone());
        assert!(has_roles(&plugins), "{:?}", plugins.scan_summary());
        assert!(
            plugins.scan_summary().checked[0]
                .verdict
                .contains(" and publisher "),
            "{:?}",
            plugins.scan_summary()
        );
        assert!(plugins.scan_summary().weakened.is_empty());
        let plugins = scan(second.path(), both);
        assert!(!has_roles(&plugins));
        assert!(
            plugins.scan_summary().refused[0].contains(&format!(
                "expected {}, found {}",
                library_pin(&bytes),
                library_pin(&new)
            )),
            "{:?}",
            plugins.scan_summary()
        );
    }

    #[test]
    fn check_libraries_says_what_a_strict_scan_would_and_writes_nothing() {
        let (directory, library, bytes) = one_library();
        let pins = PinSet::new().library(LibraryPin::digest(file_name(), library_pin(&bytes)));
        let summary = check_libraries(&[directory.path().to_path_buf()], &pins);
        assert_eq!(summary.profile, "strict");
        assert_eq!(summary.checked.len(), 1, "{summary:?}");
        assert!(summary.checked[0].verdict.starts_with("accepted: pin "));
        assert_eq!(summary.checked[0].loaded_from, None);
        assert!(summary.loaded.is_empty() && summary.refused.is_empty());

        let summary = check_libraries(&[library], &PinSet::new());
        assert_eq!(summary.checked[0].verdict, "unpinned");
        assert!(summary.refused[0].contains("is not pinned"), "{summary:?}");
    }

    #[test]
    fn a_generated_key_refuses_to_overwrite_and_reads_back_as_the_same_key() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("publisher.key");
        let made = PublisherSigner::generate(&path).unwrap();
        let written = std::fs::read(&path).unwrap();
        assert_eq!(
            PublisherSigner::read(&path).unwrap().public_key(),
            made.public_key()
        );
        assert_eq!(
            PublisherSigner::generate(&path).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&path).unwrap(), written, "left as it was");
        assert!(!format!("{made:?}").contains(&format!("{written:?}")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn what_a_signer_signs_is_what_the_verifier_accepts_and_only_for_that_name() {
        let (directory, library, _bytes) = one_library();
        let key_dir = tempfile::tempdir().unwrap();
        let signer = PublisherSigner::generate(&key_dir.path().join("publisher.key")).unwrap();
        let written = signer.sign(&library).unwrap();
        assert_eq!(
            written,
            directory.path().join(format!("{}.sig", file_name()))
        );
        assert_eq!(std::fs::read(&written).unwrap().len(), 64);

        let verified = scratch();
        let pins = PinSet::new().library(LibraryPin::signed_by(file_name(), signer.public_key()));
        let plugins =
            PluginPolicy::new(Some(pins), verified.path()).scan(&[directory.path().to_path_buf()]);
        assert!(has_roles(&plugins), "{:?}", plugins.scan_summary());

        let not_a_library = library.with_file_name("notes.txt");
        std::fs::write(&not_a_library, "text").unwrap();
        assert!(signer.sign(&not_a_library).is_err());
        assert!(!library.with_file_name("notes.txt.sig").exists());
    }

    #[test]
    fn a_named_pin_set_must_exist_and_only_the_default_may_be_missing() {
        let directory = scratch();
        let missing = directory.path().join("plugins.toml");
        let verified = directory.path().join("verified");
        let error = PluginPolicy::load(Some(&missing), None, None, &verified).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(error.to_string().contains("plugins.toml"), "{error}");
        let policy = PluginPolicy::load(None, Some(&missing), None, &verified).unwrap();
        assert_eq!(policy.profile(), PluginProfile::Report);

        std::fs::write(&missing, "").unwrap();
        let policy = PluginPolicy::load(Some(&missing), None, None, &verified).unwrap();
        assert_eq!(policy.profile(), PluginProfile::Strict);
        std::fs::write(&missing, "[[library]]\nfile = \"a.so\"\n").unwrap();
        assert!(PluginPolicy::load(None, Some(&missing), None, &verified).is_err());
    }

    #[test]
    fn a_pin_set_named_with_pins_may_be_json_or_yaml() {
        let directory = scratch();
        let verified = directory.path().join("verified");
        let pin = format!("sha256:{}", "0".repeat(64));
        for (name, text) in [
            (
                "plugins.json",
                format!(r#"{{"library":[{{"file":"a.so","pin":"{pin}"}}]}}"#),
            ),
            (
                "plugins.yaml",
                format!("library:\n  - file: a.so\n    pin: {pin}\n"),
            ),
        ] {
            let path = directory.path().join(name);
            std::fs::write(&path, text).unwrap();
            let policy = PluginPolicy::load(Some(&path), None, None, &verified).unwrap();
            assert_eq!(policy.profile(), PluginProfile::Strict, "{name}");
            assert_eq!(policy.pins().libraries.len(), 1, "{name}");
        }
        let broken = directory.path().join("broken.json");
        std::fs::write(&broken, r#"{"library":[{"file":"a.so"}]}"#).unwrap();
        let error = PluginPolicy::load(Some(&broken), None, None, &verified).unwrap_err();
        assert!(error.to_string().contains("broken.json"), "{error}");
    }

    #[test]
    fn pin_entry_prints_the_sha256_pin_of_a_provider_library() {
        let (_directory, library, bytes) = one_library();
        let entry = pin_entry(&library).unwrap();
        assert_eq!(entry.file, file_name());
        assert_eq!(entry.pin, Some(library_pin(&bytes)));
        let text = crate::bootstrap::format::to_string(
            crate::bootstrap::format::Format::Toml,
            &PinSet::new().library(entry),
        )
        .unwrap();
        assert!(text.contains("[[library]]"), "{text}");
        assert!(
            PinSet::read(Path::new("plugins.toml"), &text).is_ok(),
            "what it prints reads back: {text}"
        );
        let not_a_library = library.with_file_name("notes.txt");
        std::fs::write(&not_a_library, "text").unwrap();
        assert!(pin_entry(&not_a_library).is_err());
    }

    #[test]
    fn the_roles_plugin_takes_scope_kinds_from_its_config_and_refuses_others() {
        use crate::{AuthorizationRequest, Person};

        let plugins = Plugins::scan(&[plugin_directory()]);
        let policy = |scope: &str| {
            object(vec![
                ("scope_kinds", list(vec![text("operation")])),
                (
                    "roles",
                    list(vec![object(vec![
                        ("name", text("viewer")),
                        ("actions", list(vec![text("mission.read")])),
                    ])]),
                ),
                (
                    "rules",
                    list(vec![object(vec![
                        ("subject", text("account:007")),
                        ("scope", text(scope)),
                        ("role", text("viewer")),
                    ])]),
                ),
            ])
        };
        let authorizer = plugins
            .authorizer("coqui_roles", Some(&policy("operation:G")))
            .unwrap();
        let decision = authorizer
            .authorize(AuthorizationRequest {
                person: Person {
                    id: "person-007".to_owned(),
                    name: "007".to_owned(),
                    ..Person::default()
                },
                action: "mission.read".to_owned(),
                resource: "operation:G".to_owned(),
                ancestors: Vec::new(),
            })
            .unwrap();
        assert!(decision.allowed);
        assert!(matches!(
            plugins.authorizer("coqui_roles", Some(&policy("universe:all"))),
            Err(PluginBuildError::InvalidConfiguration { .. })
        ));
    }

    #[test]
    fn terminal_offers_say_which_providers_give_a_terminal() {
        let plugins = testing::terminal_choice(true);
        let mut offers = plugins.terminal_offers();
        offers.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(
            offers,
            [
                TerminalOffer {
                    id: "pipe".to_owned(),
                    tty: false
                },
                TerminalOffer {
                    id: "pty".to_owned(),
                    tty: true
                },
            ]
        );
    }

    /// The handler declares what its harness needs; the provider is chosen to suit it.
    #[test]
    fn a_handler_declares_its_stdio_and_gets_a_terminal_that_suits_it() {
        let both = testing::terminal_choice(true);
        let json = both.handler("json-agent", None).unwrap().stdio().unwrap();
        let interactive = both.handler("tty-agent", None).unwrap().stdio().unwrap();
        assert_eq!(
            (json, interactive),
            (HarnessStdio::Json, HarnessStdio::Terminal)
        );
        assert_eq!(both.choose_terminal(json, None).unwrap(), "pipe");
        assert_eq!(both.choose_terminal(interactive, None).unwrap(), "pty");
        assert_eq!(
            both.choose_terminal(json, Some("pty")),
            Err(TerminalRefusal::PinnedHasTerminal {
                provider: "pty".to_owned()
            })
        );

        let pty_only = testing::terminal_choice(false);
        assert_eq!(
            pty_only.choose_terminal(json, None),
            Err(TerminalRefusal::NoPipe)
        );
        assert_eq!(pty_only.choose_terminal(interactive, None).unwrap(), "pty");
        assert_eq!(
            pty_only.choose_terminal(json, Some("pty")),
            Err(TerminalRefusal::PinnedHasTerminal {
                provider: "pty".to_owned()
            }),
            "a pinned provider is asked whether it gives a terminal"
        );
        assert_eq!(
            pty_only.choose_terminal(json, Some("absent")).unwrap(),
            "absent",
            "one that does not build is left to the construction to report"
        );
    }
}

/// Terminal providers `pty` and `pipe`, and a JSON and an interactive handler, for the tests of
/// how a Station and a runner choose a terminal.
#[cfg(test)]
pub(crate) mod testing {
    use guatiao::Provider;
    use guatiao::library::{Object, ProviderError, Registry};

    use super::Plugins;
    use crate::directorates::q::terminal::{AgentTerminal, HarnessStdio, Terminal, TerminalRun};
    use crate::directorates::section_00::agent::{AgentHandler, AgentResume, AgentStart};
    use coqui_acp_provider::AgentSession;

    /// What the mock providers answer when asked to start anything: the choice comes before.
    pub(crate) const REFUSED_START: &str = "the mock provider starts nothing";

    fn refused() -> ProviderError {
        ProviderError::new(guatiao::Status::GUATIAO_ERR_INTERNAL, REFUSED_START)
    }

    #[derive(Default, Provider)]
    #[provider(Terminal, id = "pty", name = "Mock pty", crate = crate::guatiao)]
    pub(crate) struct MockPty;

    impl Terminal for MockPty {
        fn spawn(&self, _spec: &guatiao::Value) -> Result<Object<dyn TerminalRun>, ProviderError> {
            Err(refused())
        }
    }

    #[derive(Default, Provider)]
    #[provider(Terminal, id = "pipe", name = "Mock pipe", crate = crate::guatiao)]
    pub(crate) struct MockPipe;

    impl Terminal for MockPipe {
        fn spawn(&self, _spec: &guatiao::Value) -> Result<Object<dyn TerminalRun>, ProviderError> {
            Err(refused())
        }

        fn tty(&self) -> bool {
            false
        }
    }

    #[derive(Default, Provider)]
    #[provider(AgentHandler, id = "json-agent", name = "Mock JSON handler", crate = crate::guatiao)]
    pub(crate) struct MockJsonHandler;

    impl AgentHandler for MockJsonHandler {
        fn start(
            &self,
            _request: AgentStart,
            _terminal: Object<dyn AgentTerminal>,
        ) -> Result<Object<dyn AgentSession>, ProviderError> {
            Err(refused())
        }

        fn resume(
            &self,
            _request: AgentResume,
            _terminal: Object<dyn AgentTerminal>,
        ) -> Result<Object<dyn AgentSession>, ProviderError> {
            Err(refused())
        }

        fn stdio(&self) -> Result<HarnessStdio, ProviderError> {
            Ok(HarnessStdio::Json)
        }
    }

    #[derive(Default, Provider)]
    #[provider(AgentHandler, id = "tty-agent", name = "Mock interactive handler", crate = crate::guatiao)]
    pub(crate) struct MockTtyHandler;

    impl AgentHandler for MockTtyHandler {
        fn start(
            &self,
            _request: AgentStart,
            _terminal: Object<dyn AgentTerminal>,
        ) -> Result<Object<dyn AgentSession>, ProviderError> {
            Err(refused())
        }

        fn resume(
            &self,
            _request: AgentResume,
            _terminal: Object<dyn AgentTerminal>,
        ) -> Result<Object<dyn AgentSession>, ProviderError> {
            Err(refused())
        }
    }

    /// A handler whose Run says `hello`, answers each message with `echo:MESSAGE` and
    /// completes when told `finish`.
    #[derive(Default, Provider)]
    #[provider(AgentHandler, id = "stream-agent", name = "Mock streaming handler", crate = crate::guatiao)]
    pub(crate) struct MockStreamHandler;

    pub(crate) struct StreamRun {
        id: crate::RunId,
        events: std::sync::Mutex<std::collections::VecDeque<coqui_acp_provider::AgentEvent>>,
    }

    fn said(kind: &str, text: String) -> coqui_acp_provider::AgentEvent {
        coqui_acp_provider::AgentEvent {
            kind: kind.to_owned(),
            text: Some(text),
            data: None,
            limit: None,
            tools: Vec::new(),
            report: None,
        }
    }

    impl StreamRun {
        fn new(id: &str, first: String) -> Self {
            Self {
                id: crate::RunId::try_new(id).unwrap(),
                events: std::sync::Mutex::new(std::collections::VecDeque::from([said(
                    "text", first,
                )])),
            }
        }
    }

    impl AgentHandler for MockStreamHandler {
        fn start(
            &self,
            request: AgentStart,
            _terminal: Object<dyn AgentTerminal>,
        ) -> Result<Object<dyn AgentSession>, ProviderError> {
            Ok(StreamRun::new("stream-run-1", format!("hello {}", request.prompt)).into_object())
        }

        fn resume(
            &self,
            request: AgentResume,
            _terminal: Object<dyn AgentTerminal>,
        ) -> Result<Object<dyn AgentSession>, ProviderError> {
            Ok(StreamRun::new(request.run_id.as_str(), "resumed".to_owned()).into_object())
        }

        fn stdio(&self) -> Result<HarnessStdio, ProviderError> {
            Ok(HarnessStdio::Json)
        }
    }

    impl AgentSession for StreamRun {
        fn session_id(&self) -> Result<Option<String>, ProviderError> {
            Ok(Some(self.id.to_string()))
        }

        fn send_message(
            &self,
            message: coqui_acp_provider::AgentMessage,
        ) -> Result<(), ProviderError> {
            let event = if message.text == "finish" {
                said("completed", "finished".to_owned())
            } else {
                said("text", format!("echo:{}", message.text))
            };
            self.events.lock().unwrap().push_back(event);
            Ok(())
        }

        fn next_event(
            &self,
            timeout_ms: i64,
        ) -> Result<Option<coqui_acp_provider::AgentEvent>, ProviderError> {
            let next = self.events.lock().unwrap().pop_front();
            if next.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(
                    timeout_ms.clamp(0, 10) as u64
                ));
            }
            Ok(next)
        }

        fn interrupt(&self) -> Result<(), ProviderError> {
            Ok(())
        }

        fn close(&self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    mod both {
        use super::*;

        crate::guatiao::local_providers!(
            id = "ai6-terminal-choice-both",
            version = "0.0.0",
            providers = [
                MockPty,
                MockPipe,
                MockJsonHandler,
                MockTtyHandler,
                MockStreamHandler
            ]
        );
    }

    mod pty_only {
        use super::*;

        crate::guatiao::local_providers!(
            id = "ai6-terminal-choice-pty",
            version = "0.0.0",
            providers = [MockPty, MockJsonHandler, MockTtyHandler]
        );
    }

    /// Both mock handlers, with `pty` and, when `with_pipe`, `pipe`.
    pub(crate) fn terminal_choice(with_pipe: bool) -> Plugins {
        let mut registry = Registry::new("ai6-terminal-choice", env!("CARGO_PKG_VERSION"));
        let registered = if with_pipe {
            registry
                .register_local("ai6-terminal-choice-both", both::library)
                .map(drop)
        } else {
            registry
                .register_local("ai6-terminal-choice-pty", pty_only::library)
                .map(drop)
        };
        registered.expect("mock providers should register");
        Plugins::from_registry(registry)
    }
}
