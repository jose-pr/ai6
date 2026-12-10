//! Pool accounts of a kind an account provider defines: what the Station resolves one to, how its credential
//! reaches the harness that takes it, and how its plan usage is read.
//!
//! The provider, not AI6, says what the kind is: its settings (a property marked `x-sensitive` is a credential), the
//! standards it provides and the address it talks to. The harness decides how an account of a standard it accepts
//! is applied (a variable, or a login saved to a home). Nothing here names a kind.

use std::collections::BTreeMap;

use coqui_acp_api::{AccountGrant, AccountKindInfo, AccountProvider, AccountRef, Credentials};

use crate::directorates::q::harness_accounts::{self, Applying};
use crate::directorates::q::{
    Account, AccountPool, Loadout, SecretBroker, SecretLease, SecretLeaseRequest,
};
use crate::provider_settings::ChosenSettings;
use crate::providers::{check_kind_schema, credential_keys};

use super::DaemonState;

/// Where the value of one credential comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Source {
    /// The loadout secret of this name, leased for the Run (or the read) and revoked after it.
    Secret(String),
    /// A value written in the account's record, which the pool allowed.
    Inline,
}

/// A provided account, as this Station reads it: its provider, the kind the provider offers, what the account
/// provides, and where each of its credentials comes from.
pub(super) struct Resolved {
    pub(super) provider: Box<dyn AccountProvider>,
    pub(super) info: AccountKindInfo,
    /// The standards the account provides, as the provider reads them from its settings.
    pub(super) provides: Vec<String>,
    /// Each credential by its key.
    pub(super) sources: BTreeMap<String, Source>,
    /// The settings the provider is asked with: the account's, without its credentials.
    pub(super) settings: ChosenSettings,
}

/// The ID a grant of `account` in `pool` carries.
fn id_of(pool: &AccountPool, account: &Account) -> String {
    format!("{}/{}", pool.id(), account.name())
}

/// Reads `account` of `pool` against the account provider that keeps its kind, as this Station has loaded it.
///
/// # Errors
///
/// Why the account is not one this Station can use: the provider is not loaded or does not offer the kind, a setting
/// is not the kind's, a credential is written in the record where the pool does not allow it, or the account names no
/// secret for a credential. The text names the account, the provider and the key, never a value.
pub(super) fn resolve(
    state: &DaemonState,
    pool: &AccountPool,
    account: &Account,
) -> Result<Resolved, String> {
    let name = id_of(pool, account);
    let provided = account
        .provided()
        .ok_or_else(|| format!("account {name} is of a kind the harness keeps"))?;
    let provider = state
        .plugins
        .account_provider(provided.provider_id(), None)
        .map_err(|error| {
            format!(
                "account {name}: the account provider {:?} is not available on this Station: {error}",
                provided.provider_id()
            )
        })?;
    let offer = provider
        .offers()
        .map_err(|error| format!("account {name}: {}", error.message()))?;
    let info = offer.kind(provided.kind_id()).cloned().ok_or_else(|| {
        let offered: Vec<&str> = offer.kinds.iter().map(|kind| kind.id.as_str()).collect();
        format!(
            "account {name}: provider {:?} offers no kind {:?} (it offers {})",
            provided.provider_id(),
            provided.kind_id(),
            offered.join(", ")
        )
    })?;
    let keys = credential_keys(&info.settings);
    if let Some(key) = provided
        .credential_secrets()
        .keys()
        .find(|key| !keys.contains(key))
    {
        return Err(format!(
            "account {name}: {key:?} is no credential of kind {:?} of provider {:?} (it takes {})",
            provided.kind_id(),
            provided.provider_id(),
            if keys.is_empty() {
                "none".to_owned()
            } else {
                keys.join(", ")
            }
        ));
    }
    let mut sources = BTreeMap::new();
    let mut settings = ChosenSettings::new();
    for (key, value) in provided.chosen_settings().iter() {
        if !keys.iter().any(|credential| credential == key) {
            settings.insert(key, value.clone());
            continue;
        }
        if !pool.allows_inline_credentials() {
            return Err(format!(
                "account {name}: {key:?} is a credential and holds a value written in the record: name a secret as {{ secret = \"<name>\" }}, or turn allow_inline_credentials on for pool {:?}",
                pool.id()
            ));
        }
        if provided.chosen_settings().get_str(key)
            == Some(crate::directorates::m::provider_secrets::REDACTED)
        {
            return Err(format!(
                "account {name}: {key:?} is a credential and holds the placeholder a read shows in its place, not a value"
            ));
        }
        if provided.chosen_settings().get_str(key).is_none() {
            return Err(format!(
                "account {name}: {key:?} is a credential written as something that is not a value or a secret name, which this Station does not read"
            ));
        }
        sources.insert(key.to_owned(), Source::Inline);
    }
    for (key, secret) in provided.credential_secrets() {
        sources.insert(key.clone(), Source::Secret(secret.clone()));
    }
    // A kind with one credential and none named reads the account's `secret`, else the secret named like it.
    if sources.is_empty()
        && let [key] = keys.as_slice()
        && let Some(secret) = account.secret_name()
    {
        sources.insert(key.clone(), Source::Secret(secret.to_owned()));
    }
    check_kind_schema(
        &format!("account {name}.settings"),
        provided.provider_id(),
        provided.kind_id(),
        &info.settings,
        &settings,
        false,
    )?;
    let provides = provider
        .provides(AccountRef::new(&name, provided.kind_id()).settings(settings.value().clone()))
        .map_err(|error| format!("account {name}: {}", error.message()))?;
    Ok(Resolved {
        provider,
        info,
        provides,
        sources,
        settings,
    })
}

impl Resolved {
    /// The credential keys the account holds.
    fn held(&self) -> Vec<&str> {
        self.sources.keys().map(String::as_str).collect()
    }

    /// How the harness `handler` runs takes the account.
    ///
    /// # Errors
    ///
    /// That the handler does not take the standards the account provides, naming both lists.
    pub(super) fn applying(&self, handler: &str) -> Result<Applying, String> {
        harness_accounts::applying(handler, &self.provides, &self.held())
    }

    /// The grant of the account with no credential, and every setting it has: what its provider is asked with.
    fn grant(&self, id: String, kind: &str) -> AccountGrant {
        AccountGrant::new(id, kind)
            .provides(self.provides.clone())
            .settings(self.settings.value().clone())
    }

    /// The grant a harness is given: the account's `base_url` and no other setting, since the harness reads the
    /// settings of the standard it takes the account as and nothing else of the kind's.
    fn harness_grant(&self, id: String, kind: &str) -> AccountGrant {
        let mut only = ChosenSettings::new();
        if let Some(url) = self.settings.get("base_url") {
            only.insert("base_url", url.clone());
        }
        AccountGrant::new(id, kind)
            .provides(self.provides.clone())
            .settings(only.value().clone())
    }

    /// Why the account's plan usage is not read, when the kind talks to an address that has no default and the
    /// account names none: a credential is sent only to the address the account's Runs use.
    fn missing_endpoint(&self) -> Option<String> {
        self.info
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.default.is_none())
            .find_map(|endpoint| endpoint.key.as_deref())
            .filter(|key| !self.settings.contains_key(key))
            .map(|key| {
                format!(
                    "no endpoint: the account names no {key}, and a credential is sent only to the address its Runs use"
                )
            })
    }
}

/// Adds `setting = "<value>"` to the configuration of the Codex home `home`.
pub(super) fn set_in_home(
    home: &std::path::Path,
    setting: &str,
    value: &str,
) -> Result<(), String> {
    let file = home.join("config.toml");
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let quoted = serde_json::to_string(value).map_err(|error| error.to_string())?;
    text.push_str(&format!("{setting} = {quoted}\n"));
    std::fs::write(&file, text).map_err(|error| format!("{}: {error}", file.display()))
}

/// Runs `use_value` on the value of the credential `key`, leased from `lease` when it is a secret.
fn with_value<T>(
    account: &Account,
    source: &Source,
    key: &str,
    lease: Option<&SecretLease>,
    use_value: impl FnOnce(&str) -> T,
) -> Result<T, String> {
    match source {
        Source::Secret(secret) => lease
            .ok_or_else(|| "the credential was not leased".to_owned())?
            .expose(secret, use_value)
            .map_err(|error| error.to_string()),
        Source::Inline => account
            .provided()
            .and_then(|provided| provided.chosen_settings().get_str(key))
            .map(use_value)
            .ok_or_else(|| format!("{key:?} holds no value")),
    }
}

/// Leases the secrets of `names` for `mission_id`.
fn lease(
    state: &DaemonState,
    broker: &SecretBroker,
    pool: &AccountPool,
    account: &Account,
    mission_id: &str,
    names: Vec<String>,
) -> Result<Option<SecretLease>, String> {
    if names.is_empty() {
        return Ok(None);
    }
    let name = id_of(pool, account);
    let loadout = Loadout::for_secrets(pool, account, names);
    let request = SecretLeaseRequest::with_ttl(
        state.station_id.clone(),
        mission_id,
        state.station.limits().secrets.lease_ttl.0,
    )
    .map_err(|error| error.to_string())?;
    broker
        .lease(&loadout, request)
        .map(Some)
        .map_err(|error| format!("account {name}'s credential could not be leased: {error}"))
}

/// Puts the credential of `account`, an account of a kind a provider defines, where the harness of `pool` reads it.
///
/// The harness is given the one credential its slot of the accepted standard takes, with the account's settings
/// (its `base_url` among them) and no other credential. A slot that is a variable sets it; a login saved to a home
/// is logged in to a `CODEX_HOME` the Station makes for the Mission. An account that names its own `env` variable
/// is set there by AI6 alone.
pub(super) fn hand_over(
    state: &DaemonState,
    broker: &SecretBroker,
    pool: &AccountPool,
    account: &Account,
    mission_id: &str,
    site: super::accounts::Site,
    environment: &mut BTreeMap<String, String>,
) -> Result<Option<SecretLease>, String> {
    let name = id_of(pool, account);
    let resolved = resolve(state, pool, account)?;
    let applying = resolved
        .applying(pool.handler())
        .map_err(|error| format!("account {name}: {error}"))?;
    let provided = account
        .provided()
        .ok_or_else(|| format!("account {name} is of a kind the harness keeps"))?;
    // A credential is sent only to the address the account names: a kind with no default address that names none is
    // not handed over.
    if let Some(why) = resolved.missing_endpoint() {
        return Err(format!("account {name}: {why}"));
    }
    let logs_in = applying.logs_in_to_a_home();
    if logs_in && !site.on_station {
        return Err(format!(
            "account {name} is logged in to a CODEX_HOME on the Station, so its harness must run on the Station's own host"
        ));
    }
    let key = applying.credential();
    let source = resolved
        .sources
        .get(key)
        .ok_or_else(|| format!("account {name} holds no credential {key:?}"))?;
    let leased = lease(
        state,
        broker,
        pool,
        account,
        mission_id,
        match source {
            Source::Secret(secret) => vec![secret.clone()],
            Source::Inline => Vec::new(),
        },
    )?;
    let grant = resolved.harness_grant(name.clone(), provided.kind_id());
    let handed = with_value(account, source, key, leased.as_ref(), |value| {
        if logs_in {
            let home = super::accounts::home_for(state, mission_id, pool, account)?;
            state
                .station
                .credentials
                .accounts
                .login(state.station.limits().accounts.login_timeout.0)
                .login(pool, account, &grant, Some(key), &home, value)
                .map_err(|error| format!("account {name} was not logged in: {error}"))?;
            // Codex reads its endpoint from the home's configuration, which the login does not write.
            if let (Some(setting), Some(url)) = (
                applying.base_url_setting(),
                resolved.settings.get_str("base_url"),
            ) {
                set_in_home(&home, setting, url)
                    .map_err(|error| format!("account {name}: {error}"))?;
            }
            harness_accounts::apply_directory(
                applying.harness().handler(),
                pool.id(),
                account.name(),
                &home,
                environment,
            )
            .map_err(|error| format!("account {name}: {error}"))?;
            harness_accounts::strip_endpoints(environment);
            return Ok(());
        }
        let credentials: Credentials = [(key, value)].into_iter().collect();
        harness_accounts::apply_provided(
            applying.harness(),
            &grant.clone().credentials(credentials),
            environment,
        )
        .map_err(|error| format!("account {name}: {error}"))
    })
    .and_then(|applied| applied);
    match handed {
        Ok(()) => Ok(leased),
        Err(error) => {
            if let Some(leased) = leased {
                let _ = leased.revoke();
            }
            Err(error)
        }
    }
}

/// The plan usage of `account`, read by the account provider that keeps its kind with every credential it holds and
/// its settings: a request to the account's own address, no program started and no model turn. The credentials are
/// leased for the read alone.
///
/// An account whose kind talks to an address with no default, and which names none, reports that it is not read, and
/// no request is made.
///
/// # Errors
///
/// Why the account could not be resolved or leased, or the provider's refusal, which names no credential.
pub(super) fn usage(
    state: &DaemonState,
    broker: &SecretBroker,
    pool: &AccountPool,
    account: &Account,
    holder: &str,
) -> Result<coqui_acp_api::UsageReport, String> {
    let name = id_of(pool, account);
    let resolved = resolve(state, pool, account)?;
    // Only an account the pool's harness takes is read.
    resolved
        .applying(pool.handler())
        .map_err(|error| format!("account {name}: {error}"))?;
    if let Some(why) = resolved.missing_endpoint() {
        return Ok(coqui_acp_api::UsageReport::unsupported(why));
    }
    let provided = account
        .provided()
        .ok_or_else(|| format!("account {name} is of a kind the harness keeps"))?;
    let mut names: Vec<String> = resolved
        .sources
        .values()
        .filter_map(|source| match source {
            Source::Secret(secret) => Some(secret.clone()),
            Source::Inline => None,
        })
        .collect();
    names.sort();
    names.dedup();
    let leased = lease(state, broker, pool, account, holder, names)?;
    let mut credentials = Credentials::new();
    let mut failed = None;
    for (key, source) in &resolved.sources {
        match with_value(account, source, key, leased.as_ref(), |value| {
            credentials.insert(key.clone(), value);
        }) {
            Ok(()) => {}
            Err(error) => {
                failed = Some(error);
                break;
            }
        }
    }
    if let Some(leased) = leased
        && let Err(error) = leased.revoke()
    {
        tracing::warn!("a credential lease for {holder} was not revoked: {error}");
    }
    if let Some(error) = failed {
        return Err(error);
    }
    let grant = resolved
        .grant(name, provided.kind_id())
        .credentials(credentials);
    harness_accounts::read_through(resolved.provider.as_ref(), grant)
}

/// What the pool view shows of `account`: its settings that name no credential (a value the kind marks as a
/// credential is never among them, whatever the record holds there) and what using its kind weakens, as the provider
/// says it. `None` for an account of a kind the harness keeps, and for one whose provider is not loaded here.
pub(super) fn view(
    state: &DaemonState,
    account: &Account,
) -> Option<(ChosenSettings, Vec<String>)> {
    let provided = account.provided()?;
    let provider = state
        .plugins
        .account_provider(provided.provider_id(), None)
        .ok()?;
    let info = provider.offers().ok()?.kind(provided.kind_id()).cloned()?;
    let keys = credential_keys(&info.settings);
    let mut settings = ChosenSettings::new();
    for (key, value) in provided.chosen_settings().iter() {
        if !keys.iter().any(|credential| credential == key) {
            settings.insert(key, value.clone());
        }
    }
    Some((settings, info.notices))
}

/// Every way the provided accounts of `pools` are looser than the defaults, one line each, as the Station reports it
/// at check-in: an account that holds a credential written in its record
/// (`pool.<id>.account.<name>.inline_credential`), and one that sends its credential over plain `http` beyond this
/// machine (`pool.<id>.account.<name>.base_url`). The first is the Station's to say, since only the provider knows
/// which of an account's settings is a credential.
pub(super) fn weakenings(state: &DaemonState, pools: &[&AccountPool]) -> Vec<String> {
    let mut found = Vec::new();
    for pool in pools {
        for account in pool.accounts() {
            let Some(provided) = account.provided() else {
                continue;
            };
            found.extend(account.weakening(pool.id()));
            let Ok(provider) = state.plugins.account_provider(provided.provider_id(), None) else {
                continue;
            };
            let Some(info) = provider
                .offers()
                .ok()
                .and_then(|offer| offer.kind(provided.kind_id()).cloned())
            else {
                continue;
            };
            let keys = credential_keys(&info.settings);
            if keys
                .iter()
                .any(|key| provided.chosen_settings().contains_key(key))
            {
                found.push(format!(
                    "pool.{}.account.{}.inline_credential holds a credential written in the record, stored unsealed in the configuration store and in its backups",
                    pool.id(),
                    account.name()
                ));
            }
        }
    }
    found
}
