//! Q's credentials for a Run: the Agent's loadout secrets, leased per Run from the
//! secret provider each names and handed to the harness in its environment only.
//!
//! Nothing is written anywhere: a value lives in the Station's memory and the harness's
//! environment. Leases are revoked when the Run's Mission ends or its Run stops on
//! this Station, and when their time is up. A `green_ink` secret is leased only while the
//! Mission holds a live green ink approval of a kind it names, once per approval, and its lease
//! is revoked as soon as that approval expires or is revoked.

use crate::TimelineDetailKey;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::directorates::m::compartments::FieldPrincipal;
use crate::directorates::m::mission::Mission;
use crate::directorates::m::roster::Agent;
use crate::directorates::medical::exposure::{ExposureGate, Restriction};
use crate::directorates::q::outbound::{self, SecretSet};
use crate::directorates::q::sealing::{ReadGuard, Scope};
use crate::directorates::q::secret_kind::{
    BUILT_IN, REGISTRY_PROVIDER, SecretFields, SecretKeeper,
};
use crate::directorates::q::{
    CREDENTIAL_VARIABLES, Loadout, LoadoutCatalog, SecretBroker, SecretDefinition, SecretLease,
    SecretLeaseRequest,
};
use crate::directorates::registry::approvals::{Approval, ApprovalStatus};
use crate::directorates::registry::backend::RegistryBackend;
use crate::directorates::registry::timeline::TimelineEvent;
use crate::station::limits::SourceLimits;
use crate::station::plugins::{PluginBuildError, Plugins};
use crate::station::sources::{SourceSettings, build_source, source_facts, source_setups};

use super::DaemonState;
use super::accounts::Holder;
use super::routes::OnRoute;

/// The timeline kind of a credential event.
const TIMELINE_KIND: &str = "credential";

/// One built secret provider, with what it was built from.
struct Built {
    provider: String,
    settings: SecretFields,
    keeper: Arc<SecretKeeper>,
}

/// The Station's loadouts and the secret providers it built for them, and the leases it has
/// issued, by Mission.
#[derive(Clone, Default)]
pub(crate) struct CredentialDesk {
    catalog: Option<Arc<LoadoutCatalog>>,
    /// Where the `file` provider finds relative secret files: the Station's secrets directory.
    secrets_dir: Option<std::path::PathBuf>,
    /// One built provider per instance, or per provider used with its defaults.
    built: Arc<Mutex<BTreeMap<String, Built>>>,
    issued: Arc<Mutex<BTreeMap<String, Vec<Issued>>>>,
    /// The values each Run was given that are secret, by what the Run is held under, so what the
    /// Station retains of its words can be masked; dropped with the Run.
    masks: Arc<Mutex<BTreeMap<String, SecretSet>>>,
    /// Pool account logins and the accounts Runs hold.
    pub(super) accounts: super::accounts::AccountDesk,
}

impl std::fmt::Debug for CredentialDesk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialDesk")
            .field("catalog", &self.catalog)
            .finish_non_exhaustive()
    }
}

impl PartialEq for CredentialDesk {
    fn eq(&self, other: &Self) -> bool {
        self.catalog == other.catalog
            && self.secrets_dir == other.secrets_dir
            && Arc::ptr_eq(&self.built, &other.built)
            && Arc::ptr_eq(&self.issued, &other.issued)
            && Arc::ptr_eq(&self.masks, &other.masks)
            && self.accounts == other.accounts
    }
}

impl Eq for CredentialDesk {}

impl CredentialDesk {
    pub(crate) fn has_catalog(&self) -> bool {
        self.catalog.is_some()
    }

    pub(super) fn catalog(&self) -> Option<&LoadoutCatalog> {
        self.catalog.as_deref()
    }

    pub(super) fn shared_catalog(&self) -> Option<Arc<LoadoutCatalog>> {
        self.catalog.clone()
    }

    /// Issues from `catalog` from now on; leases already issued keep their own terms.
    pub(super) fn set_catalog(&mut self, catalog: Option<Arc<LoadoutCatalog>>) {
        self.catalog = catalog;
    }

    /// The ways these secrets are looser than they could be: a source every local harness
    /// inherits or a value written in the configuration, a file outside the Station's secrets
    /// directory, a green ink secret any target unlocks, and a green ink secret served by a
    /// built-in provider, whose value revoking a lease cannot take back.
    pub(crate) fn weakenings(&self) -> Vec<String> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        let mut weakened = Vec::new();
        for (name, instance) in catalog.secret_providers() {
            if instance.provider() == "file"
                && let Some(dir) = instance.settings().get_str("dir")
                && self
                    .secrets_dir
                    .as_deref()
                    .is_none_or(|own| std::path::Path::new(dir) != own)
            {
                weakened.push(format!(
                    "secret provider {name:?} reads files from {dir}, outside the Station's \
                     secrets directory"
                ));
            }
        }
        for definition in catalog.secrets() {
            let name = definition.name();
            let source = definition.source();
            let provider = catalog.provider_of(&source.provider);
            let reference = crate::bootstrap::SecretRef::Provider(
                crate::directorates::q::SecretSource::new(provider, source.key.clone()),
            );
            if let Some(weakening) = reference.weakening() {
                weakened.push(format!("secret {name:?} is weakened: {weakening}"));
            }
            let key = std::path::Path::new(&source.key);
            if provider == "file"
                && (key.is_absolute()
                    || key
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir)))
            {
                weakened.push(format!(
                    "secret {name:?} is read from {}, outside the Station's secrets directory",
                    source.key
                ));
            }
            if let Some(weakening) = definition.green_ink_weakening() {
                weakened.push(weakening);
            }
            if let Some(weakening) = definition.operations_weakening() {
                weakened.push(weakening);
            }
            if definition.green_ink()
                && (BUILT_IN.contains(&provider) || provider == REGISTRY_PROVIDER)
            {
                weakened.push(format!(
                    "green ink secret {name:?} is served from the Station's own files, \
                     environment or configuration, so revoking its lease cannot take the value \
                     back; use a provider that issues credentials of its own"
                ));
            }
        }
        weakened
    }

    /// Builds each secret provider the catalog names, or keeps the one already built, and says
    /// why each it cannot build is refused. Nothing a provider said is repeated.
    pub(crate) fn check_providers(&self, plugins: &Arc<Plugins>) -> Vec<String> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        let names: BTreeSet<String> = catalog
            .secret_providers()
            .keys()
            .cloned()
            .chain(
                catalog
                    .secrets()
                    .into_iter()
                    .map(|definition| definition.source().provider.clone()),
            )
            .collect();
        let finder = self.finder(plugins.clone(), catalog.clone());
        let mut refused = Vec::new();
        for name in names {
            match finder.keeper(&name, &mut Vec::new()) {
                Ok(keeper) => {
                    for definition in catalog.secrets() {
                        if definition.source().provider == name
                            && let Err(reason) = keeper.check_fields(&definition.source().fields)
                        {
                            refused.push(format!(
                                "secret {:?} is refused: {reason}",
                                definition.name()
                            ));
                        }
                    }
                }
                Err(reason) => refused.push(format!("secret provider {name:?}: {reason}")),
            }
        }
        refused
    }

    /// The names of the secrets leased to `mission_id`'s Run now.
    #[cfg(test)]
    pub(crate) fn issued_for(&self, mission_id: &str) -> Vec<String> {
        self.issued
            .lock()
            .unwrap()
            .get(mission_id)
            .into_iter()
            .flatten()
            .flat_map(|issued| issued.lease.names())
            .collect()
    }

    fn finder(&self, plugins: Arc<Plugins>, catalog: Arc<LoadoutCatalog>) -> Finder {
        Finder {
            plugins,
            catalog,
            secrets_dir: self.secrets_dir.clone(),
            built: self.built.clone(),
            vault: self.accounts.logins.vault().cloned(),
            guard: None,
        }
    }

    /// A broker over the catalog's secrets and the providers they name, leasing for at most
    /// `max_ttl`.
    fn broker(
        &self,
        plugins: &Arc<Plugins>,
        catalog: &Arc<LoadoutCatalog>,
        max_ttl: crate::bounds::TimeLimit,
        guard: Option<ReadGuard>,
    ) -> SecretBroker {
        let mut finder = self.finder(plugins.clone(), catalog.clone());
        finder.guard = guard;
        SecretBroker::new(catalog.clone(), move |name| {
            finder.keeper(name, &mut Vec::new())
        })
        .max_ttl(max_ttl)
    }
}
/// Builds a [`CredentialDesk`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub(crate) struct CredentialDeskBuilder(CredentialDesk);

impl CredentialDesk {
    /// A builder over the default [`CredentialDesk`].
    #[cfg(test)]
    pub(crate) fn builder() -> CredentialDeskBuilder {
        CredentialDeskBuilder(Self::default())
    }

    /// A builder over this value, to change what it holds.
    pub(crate) fn into_builder(self) -> CredentialDeskBuilder {
        CredentialDeskBuilder(self)
    }
}

impl CredentialDeskBuilder {
    /// Resolves relative secret files against the Station's secrets directory.
    pub(crate) fn secrets_dir(mut self, dir: &std::path::Path) -> Self {
        self.0.secrets_dir = Some(dir.to_path_buf());
        self
    }

    /// The finished [`CredentialDesk`].
    #[must_use]
    pub(crate) fn build(self) -> CredentialDesk {
        self.0
    }

    pub(crate) fn catalog(mut self, catalog: LoadoutCatalog) -> Self {
        self.0.catalog = Some(Arc::new(catalog));
        self
    }

    pub(crate) fn account_login(
        mut self,
        login: Arc<dyn crate::directorates::q::AccountLogin>,
    ) -> Self {
        self.0.accounts = self.0.accounts.into_builder().login(login).build();
        self
    }

    pub(crate) fn account_homes(mut self, dir: std::path::PathBuf) -> Self {
        self.0.accounts = self.0.accounts.into_builder().homes(dir).build();
        self
    }

    pub(crate) fn default_account_homes(mut self, dir: std::path::PathBuf) -> Self {
        self.0.accounts = self.0.accounts.into_builder().default_homes(dir).build();
        self
    }
}

/// Finds and builds the provider a secret names.
struct Finder {
    plugins: Arc<Plugins>,
    catalog: Arc<LoadoutCatalog>,
    secrets_dir: Option<std::path::PathBuf>,
    built: Arc<Mutex<BTreeMap<String, Built>>>,
    vault: Option<Arc<crate::directorates::q::sealing::Vault>>,
    /// Who the secrets are read for; without one the Registry yields its `global` values only.
    guard: Option<ReadGuard>,
}

impl Finder {
    /// The provider `name` names: its instance, or the loaded provider of that ID with its
    /// default settings (the `file` provider's directory is the Station's secrets directory).
    /// `within` holds the instances whose settings are being read, so one whose credential
    /// leads back to itself is refused. Its error is the Station's own text, never a provider's.
    fn keeper(&self, name: &str, within: &mut Vec<String>) -> Result<Arc<SecretKeeper>, String> {
        if name == REGISTRY_PROVIDER {
            let vault = self
                .vault
                .clone()
                .ok_or("this Station has no sealing key")?;
            let mut provider = crate::directorates::q::sealing::RegistrySecrets::new(vault);
            if let Some(guard) = &self.guard {
                provider = provider.guard(guard.clone());
            }
            return Ok(Arc::new(SecretKeeper::new(Box::new(provider))?));
        }
        let instance = self.catalog.secret_providers().get(name);
        let (provider, settings) = match instance {
            Some(instance) => {
                if self.plugins.has_provider(name) {
                    return Err(format!(
                        "instance {name:?} takes the ID of a loaded provider; rename it"
                    ));
                }
                (instance.provider().to_owned(), instance.settings().clone())
            }
            None => {
                let mut settings = guatiao::Map::new_in(guatiao::Alloc::wiping());
                if name == "file"
                    && let Some(dir) = &self.secrets_dir
                {
                    settings.set("dir", dir.to_string_lossy().into_owned());
                }
                let settings = SecretFields::new(&settings)
                    .map_err(|_| format!("the settings of {name:?} cannot be held"))?;
                (name.to_owned(), settings)
            }
        };
        if let Some(built) = self
            .built
            .lock()
            .map_err(|_| "the secret provider lock was poisoned".to_owned())?
            .get(name)
            .filter(|built| built.provider == provider && built.settings == settings)
        {
            return Ok(built.keeper.clone());
        }
        if within.iter().any(|seen| seen == name) {
            within.push(name.to_owned());
            return Err(format!(
                "its credential leads back to itself: {}",
                within.join(" -> ")
            ));
        }
        within.push(name.to_owned());
        let config = self.config(&provider, &settings, within)?;
        within.pop();
        let built = if instance.is_none() && name != "file" {
            self.plugins.secret_provider(&provider, None)
        } else {
            self.plugins.secret_provider(&provider, Some(&config))
        }
        .map_err(|error| built_error(&provider, &error))?;
        let keeper = Arc::new(SecretKeeper::new(built)?);
        self.built
            .lock()
            .map_err(|_| "the secret provider lock was poisoned".to_owned())?
            .insert(
                name.to_owned(),
                Built {
                    provider,
                    settings,
                    keeper: keeper.clone(),
                },
            );
        Ok(keeper)
    }

    /// `settings` as `provider`'s configuration, each field its schema marks sensitive read
    /// through the secret reference it holds.
    fn config(
        &self,
        provider: &str,
        settings: &SecretFields,
        within: &mut Vec<String>,
    ) -> Result<guatiao::Value, String> {
        let mut settings = settings
            .as_map()
            .clone_in(guatiao::Alloc::wiping())
            .map_err(|_| format!("the settings of {provider:?} cannot be handed to it"))?;
        if let Some(schema) = self
            .plugins
            .config_schema(provider)
            .and_then(guatiao::schema::read::SchemaRef::new)
        {
            self.resolve(schema.fields().collect(), &mut settings, within)?;
        }
        Ok(settings.into())
    }

    /// Replaces each value in `settings` that its field marks `x-sensitive` with what its secret
    /// reference reads, at any depth of nested fields.
    fn resolve(
        &self,
        fields: Vec<guatiao::schema::read::FieldRef<'_>>,
        settings: &mut guatiao::Map,
        within: &mut Vec<String>,
    ) -> Result<(), String> {
        for field in fields {
            let name = field.key();
            let Some(value) = settings.get_mut(name) else {
                continue;
            };
            if field.is_sensitive() {
                let reference =
                    <crate::bootstrap::SecretRef as guatiao::FromValue>::from_value(value)
                        .map_err(|_| {
                            format!("its setting `{name}` is a credential: a secret reference")
                        })?;
                let read = self.read(&reference, within)?;
                let alloc = guatiao::Alloc::wiping();
                *value = guatiao::Value::from(
                    guatiao::Text::new_in(alloc, read.as_str())
                        .map_err(|_| format!("its setting `{name}` cannot be held"))?,
                );
            } else if let Some(inner) = guatiao::TryAsMut::<guatiao::Map>::try_as_mut(value) {
                self.resolve(field.kind().fields().collect(), inner, within)?;
            }
        }
        Ok(())
    }

    /// What `reference` reads, for an instance's own credential.
    fn read(
        &self,
        reference: &crate::bootstrap::SecretRef,
        within: &mut Vec<String>,
    ) -> Result<zeroize::Zeroizing<String>, String> {
        let source = match reference {
            crate::bootstrap::SecretRef::Provider(source) => source.clone(),
            crate::bootstrap::SecretRef::Named(name) => self.catalog.secret(name).source().clone(),
        };
        let keeper = self.keeper(&source.provider, within)?;
        keeper.check_fields(&source.fields)?;
        keeper
            .read(&source.key, &source.fields)
            .map(|read| zeroize::Zeroizing::new(read.value.expose().clone()))
            .map_err(|_| {
                format!(
                    "its credential could not be read from {:?}; the provider's reason is withheld",
                    source.provider
                )
            })
    }
}

/// Why a provider could not be built, without the provider's own words where they could quote
/// a credential it was given.
fn built_error(provider: &str, error: &PluginBuildError) -> String {
    match error {
        PluginBuildError::InvalidConfiguration { .. } => format!(
            "provider {provider:?} refused its settings; its reason is withheld, since it may \
             quote a credential"
        ),
        PluginBuildError::Refused { .. } => format!(
            "provider {provider:?} could not be built; its reason is withheld, since it may \
             quote a credential"
        ),
        other => other.to_string(),
    }
}

/// The value of the `[secret.<name>]` a private overlay source is fetched with, read for this
/// fetch alone: no Run sees it.
pub(super) fn read_for_overlay(
    state: &DaemonState,
    name: &str,
) -> Result<zeroize::Zeroizing<String>, String> {
    let desk = &state.station.credentials;
    let catalog = desk
        .catalog
        .as_ref()
        .ok_or_else(|| format!("secret {name:?} is defined by no loadout document"))?;
    desk.finder(state.plugins.clone(), catalog.clone())
        .read(
            &crate::bootstrap::SecretRef::Named(name.to_owned()),
            &mut Vec::new(),
        )
        .map_err(|why| format!("secret {name:?}: {why}"))
}

/// The ancestors of `operation`, nearest first, for a secret that lists Operations.
fn lineage_of(state: &DaemonState, operation: Option<&str>) -> Vec<String> {
    operation
        .map(|operation| {
            state
                .roster
                .lineage(operation)
                .into_iter()
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// What a Run of `agent` starts from: its roster `env`, with its loadout's `env` over it, and the
/// platform variables the Station passes every harness (`[harness] os_env`) where they are not
/// set. The issue of secrets after this takes only secrets' and pool accounts' variables away,
/// which a loadout's `env` cannot name, so what is here reaches an exposed Run too.
pub(super) fn run_environment(
    state: &DaemonState,
    agent: &str,
    operation: Option<&str>,
    roster: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut environment = roster.clone();
    if let Some(loadout) = state
        .station
        .credentials
        .catalog
        .as_ref()
        .and_then(|catalog| catalog.for_agent(agent).ok())
    {
        environment.extend(
            loadout
                .env()
                .values()
                .iter()
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        // What the loadout adds in this Operation alone: never the union of every Operation's.
        environment.extend(loadout.env_in(operation, &lineage_of(state, operation)));
    }
    with_os_variables(
        &mut environment,
        &state.station.limits().harness.os_env,
        &|name| std::env::var(name).ok(),
    );
    withhold_tracker_environment(state, &mut environment);
    environment
}

/// Tracker identities belong to the Station across all Operations, including on a Run
/// whose own Operation has no Sources. Operation scoping only narrows ordinary leases. The names
/// are the variables each configured Source instance's provider says its credentials are read from.
struct TrackerCredentials {
    names: BTreeSet<String>,
    values: BTreeSet<String>,
}

impl TrackerCredentials {
    fn of(state: &DaemonState, read: impl Fn(&str) -> Option<String>) -> Self {
        let mut names = BTreeSet::new();
        // What every loaded Source provider declares, with or without an instance of it.
        for provider in state.plugins.sources() {
            names.extend(state.plugins.credential_variables(&provider.id, None));
        }
        let build = |provider: &str, settings: &SourceSettings| {
            build_source(&state.plugins, provider, settings)
        };
        for operation in state.roster.operations() {
            for setup in source_setups(operation, &SourceLimits::default())
                .into_iter()
                .flatten()
            {
                names.extend(
                    state
                        .plugins
                        .credential_variables(&setup.provider, Some(&setup.settings)),
                );
                names.extend(
                    source_facts(&build, &setup.provider, &setup.settings).credential_variables,
                );
            }
        }
        let values = names
            .iter()
            .filter_map(|name| read(name))
            .filter(|value| !value.is_empty())
            .collect();
        Self { names, values }
    }

    fn reserves(&self, name: &str) -> bool {
        self.names
            .iter()
            .any(|kept| kept.eq_ignore_ascii_case(name))
    }

    fn strip(&self, environment: &mut BTreeMap<String, String>) {
        environment.retain(|name, value| {
            !self.reserves(name)
                && !self
                    .values
                    .iter()
                    .any(|secret| value.contains(secret.as_str()))
        });
    }
}

pub(super) fn withhold_tracker_environment(
    state: &DaemonState,
    environment: &mut BTreeMap<String, String>,
) {
    TrackerCredentials::of(state, |name| std::env::var(name).ok()).strip(environment);
}

pub(super) fn tracker_values(
    state: &DaemonState,
    read: impl Fn(&str) -> Option<String>,
) -> impl IntoIterator<Item = String> {
    TrackerCredentials::of(state, read).values
}

pub(super) fn mask_tracker(state: &DaemonState, text: &str) -> String {
    tracker_secrets(state, |name| std::env::var(name).ok()).redact(text)
}

pub(super) fn tracker_secrets(
    state: &DaemonState,
    read: impl Fn(&str) -> Option<String>,
) -> SecretSet {
    SecretSet::new(tracker_values(state, read), 1)
}

/// Adds each of `names` that `lookup` finds to `environment`, unless it already sets the name
/// (compared without case on Windows, where variable names have none). A Run's own `env` wins.
fn with_os_variables(
    environment: &mut BTreeMap<String, String>,
    names: &[String],
    lookup: &dyn Fn(&str) -> Option<String>,
) {
    for name in names {
        let set = environment.keys().any(|held| {
            if cfg!(windows) {
                held.eq_ignore_ascii_case(name)
            } else {
                held == name
            }
        });
        if !set && let Some(value) = lookup(name) {
            environment.insert(name.clone(), value);
        }
    }
}

/// Claims a pool account for a Run of `mission` when its Agent draws from a pool, and
/// leases the Agent's loadout secrets; puts each value in `environment` under its variable,
/// replacing what the Mission held before. An Agent without a loadout or pool gets nothing;
/// an exposed Run whose Operation restricts `secrets` gets only what its harness reaches its
/// model with (a pool account, or a loadout secret in a provider credential variable): without
/// it the harness could not run, and a Run that read untrusted text is the common case.
///
/// Fails when the backend refuses an ordinary secret or no pool account can be had, so a
/// Run never starts without the credentials its loadout and pools promise. Blocks on the
/// backend and the Registry.
///
/// `agent` is as its Run works, on `on` when it has routes: the route's own secrets are what
/// its harness reaches its model with, so they are issued whatever the Run has read.
///
/// Answers the loadout secrets the exposure policy withheld, by name, for the Run to be told.
pub(super) fn issue(
    state: &DaemonState,
    mission: &Mission,
    agent: &Agent,
    on: Option<&OnRoute>,
    exposure: &ExposureGate,
    site: super::accounts::Site,
    environment: &mut BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    issue_for(
        state,
        mission.into(),
        agent,
        on,
        Some((mission, exposure)),
        site,
        environment,
    )
}

/// What an assistant Run of `agent` reaches its model with, under the name `holder` gives it:
/// its route's account and secrets. She is given no loadout secret: nothing she reads is trusted,
/// and a tool's credential would reach whatever she reads. Blocks on the backend and the Registry.
#[cfg(feature = "publisher")]
pub(super) fn issue_for_assistant(
    state: &DaemonState,
    holder: Holder<'_>,
    agent: &Agent,
    on: Option<&OnRoute>,
    site: super::accounts::Site,
    environment: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    issue_for(state, holder, agent, on, None, site, environment).map(drop)
}

/// What a charge's Run of `agent` reaches its model with, under the name `holder` gives it: its
/// route's account and secrets, and no loadout secret, since a charge reads untrusted text. Blocks
/// on the backend and the Registry.
pub(super) fn issue_for_charge(
    state: &DaemonState,
    holder: Holder<'_>,
    agent: &Agent,
    on: Option<&OnRoute>,
    site: super::accounts::Site,
    environment: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    issue_for(state, holder, agent, on, None, site, environment).map(drop)
}

/// Whether the loadout the configuration declares for `agent` is loaded on this Station: a Run
/// started without it would have no credential and no tool environment and say nothing.
///
/// # Errors
///
/// Which part is missing (the catalog, the loadout, a secret or an overlay), naming the Agent.
pub(super) fn loadout_ready(state: &DaemonState, agent: &str) -> Result<(), String> {
    if !state.config.declares_loadout(agent) {
        return Ok(());
    }
    let Some(declared) = state.config.declared_loadouts() else {
        return Ok(());
    };
    let Ok(declared_loadout) = declared.for_agent(agent) else {
        return Ok(());
    };
    let missing = |what: String| {
        Err(format!(
            "the loadout of Agent {agent:?} is not loaded on this Station yet: {what}"
        ))
    };
    let Some(loaded) = state.station.credentials.catalog() else {
        return missing("catalog".to_owned());
    };
    if loaded.for_agent(agent).is_err() {
        return missing("loadout".to_owned());
    }
    for name in declared_loadout.secret_names() {
        if declared.knows_secret(name) && !loaded.knows_secret(name) {
            return missing(format!("secret {name}"));
        }
    }
    for name in declared_loadout.overlay_names() {
        if declared.overlay(name).is_some() && loaded.overlay(name).is_none() {
            return missing(format!("overlay {name}"));
        }
    }
    Ok(())
}

fn issue_for(
    state: &DaemonState,
    holder: Holder<'_>,
    agent: &Agent,
    on: Option<&OnRoute>,
    loadout_of: Option<(&Mission, &ExposureGate)>,
    site: super::accounts::Site,
    environment: &mut BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    let desk = &state.station.credentials;
    let trial = loadout_of.is_some_and(|(mission, _)| mission.trial.is_some());
    let mission_id = holder.id;
    let trackers = TrackerCredentials::of(state, |name| std::env::var(name).ok());
    trackers.strip(environment);
    release(state, mission_id);
    if let Some(pool) = on.and_then(|on| on.implicit.as_ref()) {
        super::accounts::claim_implicit(state, pool, holder)?;
    }
    let Some(catalog) = &desk.catalog else {
        if !trial {
            loadout_ready(state, &agent.id)?;
        }
        remember_masks(state, mission_id, None, environment);
        return Ok(Vec::new());
    };
    let broker = desk.broker(
        &state.plugins,
        catalog,
        state.station.limits().secrets.max_lease_ttl,
        Some(registry_guard(state, &agent.id, holder)),
    );
    // A pooled Agent's loadout may not set a provider credential variable.
    let reserved = super::accounts::credential_variables(state, catalog, holder.operation, agent);
    let mut leases = Leases::default();
    let mut withheld = Vec::new();
    if let Some((mission, exposure)) = loadout_of.filter(|_| !trial) {
        withheld = issue_loadout(
            state,
            (catalog, &broker),
            mission,
            &agent.id,
            exposure,
            reserved.as_ref(),
            environment,
            &mut leases,
        )?;
    }
    if let Some(on) = on {
        issue_route_secrets(
            state,
            (catalog, &broker),
            holder,
            &agent.id,
            on,
            (reserved.as_ref(), trial),
            environment,
            &mut leases,
        )?;
    }
    // A routed Codex Agent's key is kept in a home of its own, and Codex never runs on the Station user's login.
    if let Some(on) = on
        && super::accounts::route_holds_codex_key(
            &on.route.handler,
            on.route
                .secrets
                .iter()
                .map(|name| catalog.secret(name).env().to_owned()),
        )
    {
        super::accounts::route_home(state, mission_id, &agent.id, environment)?;
    }
    // The pool account goes last, so nothing issued after it can stand in for its credential.
    if let Some(lease) =
        super::accounts::issue(state, catalog, &broker, holder, agent, site, environment)?
    {
        leases.0.push(Issued {
            lease,
            approval: None,
        });
    }
    trackers.strip(environment);
    keep(state, mission_id, leases)?;
    remember_masks(state, mission_id, Some(catalog), environment);
    Ok(withheld)
}

/// Remembers `environment`'s secret values under `id` again, once the Station added to it what a
/// Run is issued after its credentials (the tokens of its tools).
pub(super) fn remember_run_environment(
    state: &DaemonState,
    id: &str,
    environment: &BTreeMap<String, String>,
) {
    remember_masks(
        state,
        id,
        state.station.credentials.catalog.as_deref(),
        environment,
    );
}

/// Remembers which of `environment`'s values are secret, under `id`, until [`release`]: the
/// variables a secret, a pool account or a provider credential is issued in, and any named for a
/// token, key, secret, password or credential, as `reason_for` selects an Agent's own.
fn remember_masks(
    state: &DaemonState,
    id: &str,
    catalog: Option<&LoadoutCatalog>,
    environment: &BTreeMap<String, String>,
) {
    let mut named: Vec<String> = CREDENTIAL_VARIABLES.clone();
    if let Some(catalog) = catalog {
        named.extend(
            catalog
                .secrets()
                .iter()
                .map(|secret| secret.env().to_owned()),
        );
        for pool in catalog.pools() {
            named.extend(
                pool.accounts()
                    .filter_map(|account| account.variable(pool.handler())),
            );
        }
    }
    let secret = |name: &str| {
        let upper = name.to_uppercase();
        named
            .iter()
            .any(|variable| variable.eq_ignore_ascii_case(name))
            || ["TOKEN", "KEY", "SECRET", "PASSWORD", "CREDENTIAL"]
                .iter()
                .any(|word| upper.contains(word))
    };
    let set = SecretSet::new(
        environment
            .iter()
            .filter(|(name, _)| secret(name))
            .map(|(_, value)| value.clone()),
        state.station.limits().secrets.min_matched_bytes,
    );
    if let Ok(mut masks) = state.station.credentials.masks.lock() {
        masks.insert(id.to_owned(), set);
    }
}

/// The secret values remembered under `id` (a Mission's, or a charge's Run's), for what keeps a
/// record of the Run to replace in it.
pub(super) fn masked_values(state: &DaemonState, id: &str) -> Vec<String> {
    state
        .station
        .credentials
        .masks
        .lock()
        .ok()
        .and_then(|masks| {
            masks
                .get(id)
                .map(|set| set.values().map(str::to_owned).collect())
        })
        .unwrap_or_default()
}

/// `text` as the Station may keep it. Tracker credentials are always replaced. The
/// `[secrets] redact_retained` setting controls masking of other credentials.
pub(super) fn mask(state: &DaemonState, id: &str, text: &str) -> String {
    let text = mask_tracker(state, text);
    if !state.station.limits().secrets.redact_retained {
        return text;
    }
    let set = state
        .station
        .credentials
        .masks
        .lock()
        .ok()
        .and_then(|masks| masks.get(id).cloned())
        .unwrap_or_default();
    outbound::mask(&text, &set)
}

/// What a Run may read of the values the Registry keeps: `global` ones, its own Operation's, and a
/// compartment's only when the Run is read into that compartment now and its audit record is
/// written first. Asked at each read, with nothing remembered.
pub(super) fn registry_guard(state: &DaemonState, agent: &str, holder: Holder<'_>) -> ReadGuard {
    let state = state.clone();
    let agent = agent.to_owned();
    let operation = holder.operation.map(str::to_owned);
    let mission = holder.id.to_owned();
    Arc::new(move |scope: &Scope| match scope.owner() {
        None => Ok(()),
        Some(("operation", id)) if operation.as_deref() == Some(id) => Ok(()),
        Some(("operation", id)) => Err(format!("Operation {id:?}'s secrets are for its own Runs")),
        Some(("compartment", id)) => {
            let Some(operation) = operation.as_deref() else {
                return Err("this read belongs to no Operation".to_owned());
            };
            let state = state.current();
            let compiled = state
                .config
                .compartments()
                .map_err(|_| "compartments are unavailable".to_owned())?;
            let clearance = super::agents::effective(&state, Some(operation), &agent)
                .map_err(|_| "compartments are unavailable".to_owned())?
                .clearance;
            let principal =
                FieldPrincipal::new(&agent, operation, Some(mission.clone()), clearance);
            if !compiled.field_read_in(id, &principal) {
                return Err(format!("this Run is not read into compartment {id:?}"));
            }
            audit_secret_read(&state, (&agent, operation), id)
                .map_err(|error| format!("the read could not be audited: {error}"))
        }
        Some(_) => Err("no reader is named for this scope".to_owned()),
    })
}

/// Writes a compartment's secret read to the audit log before the value is opened.
fn audit_secret_read(
    state: &DaemonState,
    (agent, operation): (&str, &str),
    compartment: &str,
) -> std::io::Result<()> {
    state
        .intake
        .record_audit(&crate::directorates::registry::store::AuditRecord {
            id: format!("compartment-{}", uuid::Uuid::new_v4().simple()),
            actor: format!("agent:{agent}"),
            action: "compartment.secret".to_owned(),
            operation: operation.to_owned(),
            resource: Some(format!("compartment:{compartment}")),
            target: "secret".to_owned(),
            at: state.clock.now() as f64,
        })
}

/// The catalog and a broker over it, for a look at the models accounts and routes may use.
pub(super) fn listing_broker(state: &DaemonState) -> Option<(&LoadoutCatalog, SecretBroker)> {
    let desk = &state.station.credentials;
    let catalog = desk.catalog.as_ref()?;
    Some((
        catalog,
        desk.broker(
            &state.plugins,
            catalog,
            state.station.limits().secrets.max_lease_ttl,
            None,
        ),
    ))
}

/// Leases the secrets `route` names into `environment` for a look at its models, kept under `id`
/// until [`release`]. The route claims no account: it only reads.
pub(super) fn issue_for_listing(
    state: &DaemonState,
    id: &str,
    agent: &Agent,
    route: &crate::directorates::m::roster::AgentRoute,
    environment: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let Some((catalog, broker)) = listing_broker(state) else {
        return Ok(());
    };
    let holder = Holder {
        id,
        operation: None,
    };
    let on = OnRoute {
        route: route.clone(),
        implicit: None,
    };
    let mut leases = Leases::default();
    issue_route_secrets(
        state,
        (catalog, &broker),
        holder,
        &agent.id,
        &on,
        (None, false),
        environment,
        &mut leases,
    )?;
    keep(state, id, leases)
}

/// Leases the secrets `on`'s route names into `environment`. One whose variable is in `reserved`
/// (the route draws an account from a pool, which supplies that variable) is not issued.
#[allow(clippy::too_many_arguments)]
fn issue_route_secrets(
    state: &DaemonState,
    (catalog, broker): (&LoadoutCatalog, &SecretBroker),
    holder: Holder<'_>,
    agent: &str,
    on: &OnRoute,
    (reserved, trial): (Option<&BTreeSet<String>>, bool),
    environment: &mut BTreeMap<String, String>,
    leases: &mut Leases,
) -> Result<(), String> {
    let lineage = lineage_of(state, holder.operation);
    let trackers = TrackerCredentials::of(state, |name| std::env::var(name).ok());
    let definitions: Vec<SecretDefinition> = on
        .route
        .secrets
        .iter()
        .map(|name| catalog.secret(name))
        .filter(|definition| {
            !trial
                || (!definition.green_ink()
                    && super::trials::model_variable(&on.route.handler, definition.env()))
        })
        .filter(|definition| !trackers.reserves(definition.env()))
        .filter(|definition| {
            // A holder with no Operation (a look at the models, a charge of M) is the Station's own.
            let kept = holder.operation.is_none() || definition.serves(holder.operation, &lineage);
            if !kept {
                tracing::warn!(
                    "secret {:?} of a route of Agent {agent:?} is not leased to Operation {:?}",
                    definition.name(),
                    holder.operation.unwrap_or_default()
                );
            }
            kept
        })
        .filter(|definition| {
            let kept = reserved.is_none_or(|reserved| !reserved.contains(definition.env()));
            if !kept {
                tracing::warn!(
                    "secret {:?} of a route of Agent {agent:?} is left out: the route draws \
                     from an account pool, which supplies {}",
                    definition.name(),
                    definition.env()
                );
            }
            kept
        })
        .collect();
    if definitions.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = definitions.iter().map(|d| d.name().to_owned()).collect();
    let request = SecretLeaseRequest::with_ttl(
        state.station_id.clone(),
        holder.id,
        state.station.limits().secrets.lease_ttl.0,
    )
    .map_err(|error| error.to_string())?;
    let request = match holder.operation {
        Some(_) => request.in_operation(holder.operation, lineage),
        None => request,
    };
    let lease = broker
        .lease_names(&Loadout::for_route(agent, &names), &names, request)
        .map_err(|error| format!("Agent {agent:?}'s route could not lease its secrets: {error}"))?;
    leases.hand_over(lease, None, &definitions, environment)
}

/// The loadout half of [`issue`]: the Agent's own secrets, ordinary and green ink, added to
/// `leases`. A secret whose variable is in `reserved` (a pooled Agent's credential
/// variables) is not issued, and that is logged.
#[allow(clippy::too_many_arguments)]
fn issue_loadout(
    state: &DaemonState,
    (catalog, broker): (&LoadoutCatalog, &SecretBroker),
    mission: &Mission,
    agent: &str,
    exposure: &ExposureGate,
    reserved: Option<&BTreeSet<String>>,
    environment: &mut BTreeMap<String, String>,
    leases: &mut Leases,
) -> Result<Vec<String>, String> {
    let mission_id = mission.mission_id.to_string();
    let loadout = catalog
        .for_agent(agent)
        .ok()
        .filter(|loadout| !loadout.secret_names().is_empty());
    let Some(loadout) = loadout else {
        return Ok(Vec::new());
    };
    // What an earlier Run of the Mission held goes, so only this issue's leases remain.
    for name in loadout.secret_names() {
        environment.remove(catalog.secret(name).env());
    }
    let restricted = exposure.restricts(Restriction::Secrets);
    // What the policy takes from the Run, so it can be told: every loadout secret but the model's own.
    let withheld: Vec<String> = if restricted {
        loadout
            .secret_names()
            .iter()
            .map(|name| catalog.secret(name))
            .filter(|definition| {
                definition.green_ink() || !is_credential_variable(definition.env())
            })
            .map(|definition| definition.name().to_owned())
            .collect()
    } else {
        Vec::new()
    };
    if restricted {
        tracing::info!(
            "Mission {mission_id:?} read untrusted input and its Operation restricts \
             secrets, so its Run gets only its harness's model credential"
        );
    }
    let operation = mission.operation_id.as_deref();
    let lineage = lineage_of(state, operation);
    let trackers = TrackerCredentials::of(state, |name| std::env::var(name).ok());
    let (ordinary, protected): (Vec<_>, Vec<_>) = loadout
        .secret_names()
        .iter()
        .map(|name| catalog.secret(name))
        .filter(|definition| !trackers.reserves(definition.env()))
        .filter(|definition| {
            !restricted || (!definition.green_ink() && is_credential_variable(definition.env()))
        })
        .filter(|definition| {
            let kept = definition.serves(operation, &lineage);
            if !kept {
                tracing::info!(
                    "secret {:?} is not leased to Operation {:?}, so Mission {mission_id:?} \
                     does not get it",
                    definition.name(),
                    operation.unwrap_or_default()
                );
            }
            kept
        })
        .filter(|definition| {
            let kept = reserved.is_none_or(|reserved| !reserved.contains(definition.env()));
            if !kept {
                tracing::warn!(
                    "secret {:?} is left out for Mission {mission_id:?}: Agent {agent:?} \
                     draws from an account pool, so its variable {} is left to the pool account",
                    definition.name(),
                    definition.env()
                );
            }
            kept
        })
        .partition(|definition| !definition.green_ink());
    // Whatever was acquired is revoked if this issue fails part way.
    let mut leased = Vec::new();

    if !ordinary.is_empty() {
        let names: Vec<String> = ordinary.iter().map(|d| d.name().to_owned()).collect();
        let request = SecretLeaseRequest::with_ttl(
            state.station_id.clone(),
            mission_id.clone(),
            state.station.limits().secrets.lease_ttl.0,
        )
        .map_err(|error| error.to_string())?
        .in_operation(operation, lineage.clone());
        let lease = broker
            .lease_names(loadout, &names, request)
            .map_err(|error| {
                format!("Agent {agent:?}'s credentials could not be leased: {error}")
            })?;
        leases.hand_over(lease, None, &ordinary, environment)?;
        leased.extend(names);
    }

    let mut approvals = Vec::new();
    if !protected.is_empty() {
        let mut approved = live_approvals(state, mission);
        for definition in &protected {
            let Some(position) = approved.iter().position(|approval| {
                approval.spent_at.is_none()
                    && definition
                        .unlocked_by(&approval.request.scope.kind, &approval.request.scope.target)
            }) else {
                continue;
            };
            let approval = approved.remove(position);
            let now = state.clock.now() as f64;
            let remaining = approval.expires_at.unwrap_or(now) - now;
            // Clamped before converting: an approval may expire centuries from now. A lapsed
            // one gives no time at all, which the lease request refuses.
            let ceiling = state.station.limits().secrets.max_lease_ttl.as_secs_f64();
            let ttl =
                Duration::try_from_secs_f64(remaining.clamp(0.0, ceiling)).unwrap_or(Duration::MAX);
            let names = vec![definition.name().to_owned()];
            let lease =
                SecretLeaseRequest::with_ttl(state.station_id.clone(), mission_id.clone(), ttl)
                    .map(|request| request.in_operation(operation, lineage.clone()))
                    .and_then(|request| broker.lease_names(loadout, &names, request));
            let lease = match lease {
                Ok(lease) => lease,
                Err(error) => {
                    tracing::warn!(
                        "green ink credential {:?} for Mission {mission_id:?} was not leased: {error}",
                        definition.name()
                    );
                    continue;
                }
            };
            // Single use is held in the Registry, so another Station, or this one after a
            // restart, does not lease against the same approval again.
            let request = &approval.request;
            match state
                .intake
                .spend_approval(&request.operation, &request.id, now)
            {
                Ok(true) => {}
                Ok(false) => {
                    let _ = lease.revoke();
                    continue;
                }
                Err(error) => {
                    let _ = lease.revoke();
                    tracing::warn!(
                        "green ink approval {:?} could not be marked spent, so {:?} was not leased: {error}",
                        request.id,
                        definition.name()
                    );
                    continue;
                }
            }
            leases.hand_over(
                lease,
                Some(request.id.clone()),
                std::slice::from_ref(definition),
                environment,
            )?;
            approvals.push(request.id.clone());
            leased.push(definition.name().to_owned());
        }
    }

    if !leased.is_empty() {
        record(state, mission, agent, &leased, &approvals);
    }
    Ok(withheld)
}

/// The line that tells a Run which secrets its Operation's exposure policy withheld, by name and
/// never by value; none when it withheld nothing.
pub(super) fn withheld_notice(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| {
        format!(
            "This Run read input an outsider could have written, so its Operation's exposure \
             policy withheld these secrets from its environment: {}. Whatever needs them (a git \
             push, a tracker or forge write) will fail without them. If a step fails for that \
             reason, report the step as failed and name the secret; never report work as landed \
             that was not pushed or posted.",
            names.join(", ")
        )
    })
}

/// Keeps `leases` for `mission_id` until its Run stops here.
fn keep(state: &DaemonState, mission_id: &str, mut leases: Leases) -> Result<(), String> {
    if leases.0.is_empty() {
        return Ok(());
    }
    let replaced = state
        .station
        .credentials
        .issued
        .lock()
        .map_err(|_| "credential lock was poisoned")?
        .insert(mission_id.to_owned(), std::mem::take(&mut leases.0));
    // A concurrent issue for the same Mission lost the race; its leases go too.
    drop(Leases(replaced.unwrap_or_default()));
    Ok(())
}

/// A lease the Station issued, with the green ink approval that unlocked it, if any.
struct Issued {
    lease: SecretLease,
    approval: Option<String>,
}

/// Leases revoked when dropped.
#[derive(Default)]
struct Leases(Vec<Issued>);

impl Leases {
    /// Keeps `lease` and puts each of `definitions`' values in `environment` under its
    /// variable.
    fn hand_over(
        &mut self,
        lease: SecretLease,
        approval: Option<String>,
        definitions: &[SecretDefinition],
        environment: &mut BTreeMap<String, String>,
    ) -> Result<(), String> {
        self.0.push(Issued { lease, approval });
        let lease = &self.0.last().ok_or("no lease to hand over")?.lease;
        for definition in definitions {
            lease
                .expose(definition.name(), |value| {
                    environment.insert(definition.env().to_owned(), value.to_owned())
                })
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

impl Drop for Leases {
    fn drop(&mut self) {
        for Issued { lease, .. } in self.0.drain(..) {
            if let Err(error) = lease.revoke() {
                tracing::error!(%error, "a credential lease was not revoked");
            }
        }
    }
}

/// Revokes every lease issued for `mission_id` and frees its pool account, once its Run
/// stops on this Station or the Mission ends.
pub(super) fn release(state: &DaemonState, mission_id: &str) {
    super::accounts::release(state, mission_id);
    if let Ok(mut masks) = state.station.credentials.masks.lock() {
        masks.remove(mission_id);
    }
    let leases = state
        .station
        .credentials
        .issued
        .lock()
        .ok()
        .and_then(|mut issued| issued.remove(mission_id));
    for Issued { lease, .. } in leases.into_iter().flatten() {
        if let Err(error) = lease.revoke() {
            tracing::error!(%error, "a credential lease of Mission {mission_id:?} was not revoked");
        }
    }
}

/// Revokes the leases whose time is up, and each green ink lease whose approval expired or was
/// revoked, so a protected credential lasts no longer than the approval that unlocked it. A
/// value already in a harness environment stays there; a backend that issues credentials of its
/// own stops honouring them. An approval the Registry cannot read keeps its lease until the
/// next pass.
pub(super) fn revoke_lapsed(state: &DaemonState) {
    let issued = &state.station.credentials.issued;
    let protected: Vec<(String, String)> = match issued.lock() {
        Ok(issued) => issued
            .iter()
            .flat_map(|(mission, leases)| {
                leases
                    .iter()
                    .filter_map(|issued| Some((mission.clone(), issued.approval.clone()?)))
            })
            .collect(),
        Err(_) => return,
    };
    let now = state.clock.now() as f64;
    let mut lapsed = BTreeSet::new();
    for (mission, approval) in protected {
        let operation = state
            .missions
            .lock()
            .ok()
            .and_then(|missions| missions.get(&mission).and_then(|m| m.operation_id.clone()));
        if operation.is_some_and(|operation| {
            !approval_live(state.intake.as_ref(), &operation, &approval, now)
        }) {
            lapsed.insert(approval);
        }
    }
    let mut revoked = Vec::new();
    if let Ok(mut issued) = issued.lock() {
        for (mission, leases) in issued.iter_mut() {
            let (keep, gone): (Vec<_>, Vec<_>) =
                std::mem::take(leases).into_iter().partition(|issued| {
                    issued.lease.is_active()
                        && issued
                            .approval
                            .as_ref()
                            .is_none_or(|approval| !lapsed.contains(approval))
                });
            *leases = keep;
            revoked.extend(gone.into_iter().map(|issued| (mission.clone(), issued)));
        }
        issued.retain(|_, leases| !leases.is_empty());
    }
    for (mission, issued) in revoked {
        let names = issued.lease.names();
        if let Err(error) = issued.lease.revoke() {
            tracing::error!(%error, "a credential lease of Mission {mission:?} was not revoked");
        }
        if let Some(approval) = &issued.approval
            && let Some(operation) =
                state.missions.lock().ok().and_then(|missions| {
                    missions.get(&mission).and_then(|m| m.operation_id.clone())
                })
        {
            let event = TimelineEvent::new(
                TIMELINE_KIND,
                "revoked",
                operation,
                state.clock.now() as f64,
            )
            .station(state.station_id.clone())
            .mission(mission.clone())
            .detail(TimelineDetailKey::Secrets, names.join(","))
            .detail(TimelineDetailKey::Approval, approval.clone());
            if let Err(error) = state.intake.record_event(&event) {
                tracing::warn!(%error, "credential revocation was not recorded on the timeline");
            }
        }
    }
}

/// Whether approval `id` of `operation` is decided, approved and live at `now`. An unreadable
/// record counts as live.
fn approval_live(registry: &dyn RegistryBackend, operation: &str, id: &str, now: f64) -> bool {
    match registry.approval(operation, id, now) {
        Ok(Some(ApprovalStatus::Decided(approval))) => approval.is_live(now),
        Ok(_) => false,
        Err(error) => {
            tracing::warn!(%error, "green ink approval {id:?} unreadable");
            true
        }
    }
}

/// The Mission's approvals that are live now.
fn live_approvals(state: &DaemonState, mission: &Mission) -> Vec<Approval> {
    let Some(operation) = mission.operation_id.as_deref() else {
        return Vec::new();
    };
    let now = state.clock.now() as f64;
    match state
        .intake
        .mission_approvals(operation, mission.mission_id.as_str(), now)
    {
        Ok(statuses) => statuses
            .into_iter()
            .filter_map(|status| match status {
                ApprovalStatus::Decided(approval) if approval.is_live(now) => Some(approval),
                _ => None,
            })
            .collect(),
        Err(error) => {
            tracing::warn!(
                "green ink approvals of Mission {:?} unreadable: {error}",
                mission.mission_id.as_str()
            );
            Vec::new()
        }
    }
}

/// Records which credentials a Mission's Run was issued: names, never values.
fn record(
    state: &DaemonState,
    mission: &Mission,
    agent: &str,
    names: &[String],
    approvals: &[String],
) {
    let Some(operation) = mission.operation_id.as_deref() else {
        return;
    };
    let mut listed = String::new();
    for name in names {
        if !state
            .station
            .limits()
            .audit
            .names_detail_chars
            .allows(listed.len() + name.len() + 1)
        {
            break;
        }
        if !listed.is_empty() {
            listed.push(',');
        }
        listed.push_str(name);
    }
    let mut event =
        TimelineEvent::new(TIMELINE_KIND, "leased", operation, state.clock.now() as f64)
            .station(state.station_id.clone())
            .mission(mission.mission_id.to_string())
            .actor(agent)
            .detail(TimelineDetailKey::Secrets, listed);
    if let Some(approval) = approvals.first() {
        event = event.detail(TimelineDetailKey::Approval, approval.clone());
    }
    if let Err(error) = state.intake.record_event(&event) {
        tracing::warn!(%error, "credential lease was not recorded on the timeline");
    }
}

#[cfg(test)]
mod tests;

/// Whether `name` is one of [`CREDENTIAL_VARIABLES`].
fn is_credential_variable(name: &str) -> bool {
    CREDENTIAL_VARIABLES.iter().any(|variable| variable == name)
}
