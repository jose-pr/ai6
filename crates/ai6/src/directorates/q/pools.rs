//! Account pools: shared provider accounts a Run draws one credential from.
//!
//! A pool (`[pool.<id>]` in the `loadouts` file, or [`AccountPool::new`] in code) serves one
//! AgentHandler and lists accounts (`[pool.<id>.account.<name>]`). Each account says how the
//! harness reads its credential ([`AccountKind`]), or names a kind an account provider offers
//! ([`ProvidedAccount`]), and which loadout secret holds it, so every secret backend and its rules
//! apply. Which Operations may spend a pool is decided three
//! ways: the pool's `operations` globs, the Operation's `pools` list, and the pool's handler;
//! an Agent may pin one pool.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use super::harness_accounts;
use super::pool_pick;
use crate::directorates::m::assistant::{NetworkPolicy, network_weakening};
use crate::directorates::section_00::assistant::host_pattern;
use crate::provider_settings::ChosenSettings;

/// How a harness reads an account's credential: one of the harness's own kinds, or a kind an account
/// provider defines ([`AccountKind::Provided`], described by [`Account::provided`]).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountKind {
    /// A Claude Code token from `claude setup-token`, in `CLAUDE_CODE_OAUTH_TOKEN`.
    ClaudeOauthToken,
    /// A Codex access token, logged in with `codex login --with-access-token` into a
    /// `CODEX_HOME` the Station makes for the Mission.
    CodexAccessToken,
    /// The directory of an existing login (`CLAUDE_CONFIG_DIR` or `CODEX_HOME`), used as it
    /// is: the way to share a subscription that issues no token.
    ConfigDir,
    /// The login the harness keeps for itself. With no [`Account::files`] it is the login it
    /// already has where it runs (`grok login`, `agy`): AI6 hands over nothing and only keeps
    /// count of its use and its limits, so several routes can share one budget. With them, the
    /// login is sealed in the Registry to named Stations, written under a home of the Run's
    /// own, and what the harness renews there comes back.
    HarnessLogin,
    /// A kind an account provider defines (an API key, a gateway's token, a LiteLLM or Open WebUI
    /// account): the account names the provider, the kind and its settings, and its standards
    /// decide which harness takes it.
    Provided,
}

/// The harness's own kinds, in configuration order.
const KINDS: [AccountKind; 4] = [
    AccountKind::ClaudeOauthToken,
    AccountKind::CodexAccessToken,
    AccountKind::ConfigDir,
    AccountKind::HarnessLogin,
];

/// Which account provider keeps each kind AI6 maps by default: one provider per kind, named here and never
/// the first that offers it. An account of a kind in this table may leave `provider` out; any other kind names it.
/// An API key is its vendor's account (`coqui-acp-anthropic`, `coqui-acp-openai`), and a gateway's bearer token has no
/// vendor provider and is `ai6-account-api-key`'s.
pub(crate) const DEFAULT_PROVIDERS: [(&str, &str); 5] = [
    ("anthropic-api-key", harness_accounts::ANTHROPIC_ACCOUNTS),
    ("openai-api-key", harness_accounts::OPENAI_ACCOUNTS),
    ("anthropic-auth-token", harness_accounts::KEY_ACCOUNTS),
    ("litellm", "litellm_accounts"),
    ("openwebui", "openwebui_accounts"),
];

/// The account provider AI6 maps `kind` to when an account names none.
#[must_use]
pub fn default_provider_of(kind: &str) -> Option<&'static str> {
    DEFAULT_PROVIDERS
        .iter()
        .find(|(known, _)| *known == kind)
        .map(|(_, provider)| *provider)
}

impl AccountKind {
    /// The configuration spelling of the harness's own kinds (`claude-oauth-token`, `config-dir`,
    /// ...), and `provided` for [`AccountKind::Provided`], whose kind is [`Account::kind_id`].
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeOauthToken => harness_accounts::CLAUDE_OAUTH_TOKEN,
            Self::CodexAccessToken => harness_accounts::CODEX_ACCESS_TOKEN,
            Self::ConfigDir => "config-dir",
            Self::HarnessLogin => coqui_acp_api::HARNESS_LOGIN,
            Self::Provided => "provided",
        }
    }

    /// The harness's own kind spelled `name`, or `None`: a kind an account provider defines is no
    /// [`AccountKind`] but a [`ProvidedAccount`].
    pub fn parse(name: &str) -> Option<Self> {
        KINDS.into_iter().find(|kind| kind.as_str() == name)
    }

    /// What an error says of a kind that is no longer spelled `name`: the OpenAI API key is `openai-api-key`, the id its
    /// provider gives it, and `codex-api-key` is not read. Empty for any other name.
    pub(crate) fn renamed(name: &str) -> &'static str {
        if name == "codex-api-key" {
            ": an OpenAI API key is \"openai-api-key\""
        } else {
            ""
        }
    }

    /// Whether the value is a loadout secret (every kind but `config-dir` and `harness-login`).
    pub fn reads_secret(self) -> bool {
        !matches!(self, Self::ConfigDir | Self::HarnessLogin)
    }
}

impl fmt::Display for AccountKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An account of a kind an account provider defines: the provider, the kind and the kind's settings.
///
/// A setting that holds `{ secret = "<name>" }` is a credential: it names the loadout secret the Station leases
/// for each Run, keyed by the setting's name (the credential's key), and is not kept in the settings. Every other
/// setting stays in [`ProvidedAccount::chosen_settings`], which is what the provider is asked with; a credential
/// written in the record itself stays there too, and is allowed only where the pool says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvidedAccount {
    provider: String,
    kind: String,
    settings: ChosenSettings,
    credentials: BTreeMap<String, String>,
}

impl ProvidedAccount {
    /// An account of the kind `kind` of the account provider `provider`, with no settings or credential.
    pub fn new(provider: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            kind: kind.into(),
            settings: ChosenSettings::new(),
            credentials: BTreeMap::new(),
        }
    }

    /// The kind's settings: the ones that are no `{ secret = "<name>" }` reference.
    #[must_use]
    pub fn settings(mut self, settings: ChosenSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Reads the credential `key` from the loadout secret `secret`.
    #[must_use]
    pub fn credential(mut self, key: impl Into<String>, secret: impl Into<String>) -> Self {
        self.credentials.insert(key.into(), secret.into());
        self
    }

    /// The ID of the account provider that keeps the kind.
    pub fn provider_id(&self) -> &str {
        &self.provider
    }

    /// The kind's ID in that provider.
    pub fn kind_id(&self) -> &str {
        &self.kind
    }

    /// The kind's settings, without the credentials the account names by secret.
    pub fn chosen_settings(&self) -> &ChosenSettings {
        &self.settings
    }

    /// The loadout secret that holds each named credential, by the credential's key.
    pub fn credential_secrets(&self) -> &BTreeMap<String, String> {
        &self.credentials
    }

    /// The address the account's Runs send requests to, when its settings name one.
    pub fn base_url(&self) -> Option<&str> {
        self.settings.get_str("base_url")
    }
}

/// Whether `url` is plain `http` to an address that is not this machine's: what a credential sent there crosses in
/// the clear.
pub(crate) fn plain_http_beyond_loopback(url: &str) -> bool {
    let url = url.trim();
    let Some(rest) = url
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("http://"))
        .map(|_| &url[7..])
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let authority = authority.rsplit('@').next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(inner) => inner.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    !(host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback()))
}

/// The file, relative to a home, Claude Code keeps its login in. A `harness-login` account that
/// names it is renewed by Claude Code's account provider, which knows how.
pub const CLAUDE_LOGIN_FILE: &str = ".claude/.credentials.json";

/// The file, relative to a home, Codex keeps its ChatGPT login in; renewed by Codex's account
/// provider as [`CLAUDE_LOGIN_FILE`] is by Claude Code's.
pub const CODEX_LOGIN_FILE: &str = ".codex/auth.json";

/// How a pool picks among accounts with room.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PoolStrategy {
    /// The account with the most quota left (lowest reported window use, unknown counting
    /// as half), then fewest active Runs, then least recently used, then priority.
    #[default]
    Headroom,
    /// The least recently used account.
    RoundRobin,
    /// The highest-priority account with room.
    Priority,
}

impl PoolStrategy {
    /// The configuration spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Headroom => "headroom",
            Self::RoundRobin => "round_robin",
            Self::Priority => "priority",
        }
    }

    /// The strategy spelled `name`, or `None`.
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Headroom, Self::RoundRobin, Self::Priority]
            .into_iter()
            .find(|strategy| strategy.as_str() == name)
    }
}

/// One provider account of a pool: `[pool.<id>.account.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    name: String,
    kind: AccountKind,
    provided: Option<ProvidedAccount>,
    secret: Option<String>,
    dir: Option<PathBuf>,
    env: Option<String>,
    priority: i64,
    max_concurrent: Option<usize>,
    labels: BTreeMap<String, String>,
    files: Vec<String>,
    renew_command: Vec<String>,
    renew_env: BTreeMap<String, String>,
    logout_command: Vec<String>,
}

impl Account {
    /// An account of one of the harness's own `kind`s named `name`, priority 0, no concurrency limit. A secret
    /// kind reads the loadout secret of the same name until [`Account::secret`] names another; a
    /// `config-dir` account needs [`Account::dir`]. An account of a kind a provider defines is
    /// [`Account::from_provider`].
    pub fn new(name: impl Into<String>, kind: AccountKind) -> Self {
        Self {
            name: name.into(),
            kind,
            provided: None,
            secret: None,
            dir: None,
            env: None,
            priority: 0,
            max_concurrent: None,
            labels: BTreeMap::new(),
            files: Vec::new(),
            renew_command: Vec::new(),
            renew_env: BTreeMap::new(),
            logout_command: Vec::new(),
        }
    }

    /// An account named `name` of the kind `provided` names, priority 0, no concurrency limit. A kind with one
    /// credential and no `{ secret = "<name>" }` reference reads the loadout secret [`Account::secret`] names, else
    /// the one named like the account.
    pub fn from_provider(name: impl Into<String>, provided: ProvidedAccount) -> Self {
        let mut account = Self::new(name, AccountKind::Provided);
        account.provided = Some(provided);
        account
    }

    /// The files, relative to a home, a `harness-login` account's harness keeps its login in. The
    /// login is then sealed in the Registry rather than left on a host.
    #[must_use]
    pub fn files(mut self, files: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.files = files.into_iter().map(Into::into).collect();
        self
    }

    /// The program and arguments that renew the login with no model turn, run with its home as
    /// `HOME` and working directory. None: it is left to its next real use.
    #[must_use]
    pub fn renew_command(mut self, command: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.renew_command = command.into_iter().map(Into::into).collect();
        self
    }

    /// The program and arguments that sign the login out at its provider, run with its home as
    /// `HOME` and working directory. None: the CLI has no way to, and removing the account only
    /// forgets its login.
    #[must_use]
    pub fn logout_command(mut self, command: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.logout_command = command.into_iter().map(Into::into).collect();
        self
    }

    /// A variable the renewal command is given, such as how early its CLI should renew.
    #[must_use]
    pub fn renew_env(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.renew_env.insert(name.into(), value.into());
        self
    }

    /// Reads the credential from the loadout secret `name` (`[secret.<name>]`).
    #[must_use]
    pub fn secret(mut self, name: impl Into<String>) -> Self {
        self.secret = Some(name.into());
        self
    }

    /// The login directory a `config-dir` account hands the harness.
    #[must_use]
    pub fn dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = Some(dir.into());
        self
    }

    /// Puts the credential (or directory) in `variable` instead of the kind's own.
    #[must_use]
    pub fn env(mut self, variable: impl Into<String>) -> Self {
        self.env = Some(variable.into());
        self
    }

    /// The priority the `priority` strategy and ties use; higher first.
    #[must_use]
    pub fn priority(mut self, priority: i64) -> Self {
        self.priority = priority;
        self
    }

    /// The most Runs that may use the account at once, across every Station.
    #[must_use]
    pub fn max_concurrent(mut self, limit: usize) -> Self {
        self.max_concurrent = Some(limit);
        self
    }

    /// Adds a label shown with the account.
    #[must_use]
    pub fn label(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.labels.insert(key.into(), value.into());
        self
    }

    /// The account's name within its pool.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// How the harness reads its credential.
    pub fn kind(&self) -> AccountKind {
        self.kind
    }

    /// What the account provider defines of it, for an account of such a kind.
    pub fn provided(&self) -> Option<&ProvidedAccount> {
        self.provided.as_ref()
    }

    /// The kind's ID: the harness's own spelling, or the provider's for a provided kind.
    pub fn kind_id(&self) -> &str {
        match &self.provided {
            Some(provided) => provided.kind_id(),
            None => self.kind.as_str(),
        }
    }

    /// Whether a Run can move to another account of this kind and keep its history, for one of the harness's own
    /// kinds: only the environment kinds, whose history stays where the harness keeps it whatever the token. `None`
    /// for a provided account, which the slot of the harness that takes it decides.
    pub fn carries_run_natively(&self) -> Option<bool> {
        match self.kind {
            AccountKind::Provided => None,
            kind => Some(harness_accounts::variable(kind).is_some()),
        }
    }

    /// The loadout secret holding the credential; `None` for a `config-dir` account.
    pub fn secret_name(&self) -> Option<&str> {
        self.kind
            .reads_secret()
            .then(|| self.secret.as_deref().unwrap_or(&self.name))
    }

    /// Every loadout secret the account names, in name order: the one [`Account::secret_name`] gives, or, for an
    /// account of a kind a provider defines that names its credentials, the secret of each.
    pub fn secret_names(&self) -> Vec<&str> {
        match &self.provided {
            Some(provided) if !provided.credentials.is_empty() => {
                let mut names: Vec<&str> =
                    provided.credentials.values().map(String::as_str).collect();
                names.sort_unstable();
                names.dedup();
                names
            }
            _ => self.secret_name().into_iter().collect(),
        }
    }

    /// The login directory of a `config-dir` account.
    pub fn login_dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// The priority; higher first.
    pub fn priority_value(&self) -> i64 {
        self.priority
    }

    /// The concurrency limit across every Station, if any.
    pub fn concurrency(&self) -> Option<usize> {
        self.max_concurrent
    }

    /// The account's labels.
    pub fn labels(&self) -> &BTreeMap<String, String> {
        &self.labels
    }

    /// The files its harness keeps its login in, relative to a home.
    pub fn login_files(&self) -> &[String] {
        &self.files
    }

    /// Whether its login is kept sealed in the Registry.
    pub fn keeps_login_files(&self) -> bool {
        !self.files.is_empty()
    }

    /// Whether its login is Claude Code's or Codex's own, which that harness's account provider
    /// renews with no model turn: no `renew_command` says how, and none is taken.
    pub fn renews_through_provider(&self) -> bool {
        self.files
            .iter()
            .any(|file| file == CLAUDE_LOGIN_FILE || file == CODEX_LOGIN_FILE)
    }

    /// The program and arguments that renew its login with no model turn.
    pub fn renewal(&self) -> &[String] {
        &self.renew_command
    }

    /// The variables the renewal command is given.
    pub fn renewal_env(&self) -> &BTreeMap<String, String> {
        &self.renew_env
    }

    /// The program and arguments that sign its login out at the provider.
    pub fn logout(&self) -> &[String] {
        &self.logout_command
    }

    /// The variable the account names for its credential or directory (`env`), which its harness's
    /// account provider knows nothing of: it is set by AI6 alone.
    pub fn variable_override(&self) -> Option<&str> {
        self.env.as_deref()
    }

    /// The variable the harness reads the credential or directory from, given the pool's
    /// handler: the override, else the one its harness's account provider names for the kind
    /// (the credential's, or the directory's for a kind logged in to a `CODEX_HOME`), else for
    /// `config-dir` the provider's directory variable (`CLAUDE_CONFIG_DIR` for handler `claude`,
    /// `CODEX_HOME` for `codex`). `None` when none applies, and for a `harness-login` account,
    /// which hands over nothing.
    pub fn variable(&self, handler: &str) -> Option<String> {
        if self.kind == AccountKind::HarnessLogin {
            return None;
        }
        if let Some(env) = &self.env {
            return Some(env.clone());
        }
        // A provided account's variable is its slot's, which only the account provider's answer decides.
        if self.kind == AccountKind::Provided {
            return None;
        }
        harness_accounts::variable(self.kind)
            .or_else(|| harness_accounts::directory_variable(self.kind, handler))
    }

    /// Why this account is looser than an environment credential, if it is: a login kept on
    /// disk, or one written there for the Mission.
    pub fn weakening(&self, pool: &str) -> Option<String> {
        let name = &self.name;
        match self.kind {
            AccountKind::ConfigDir => Some(format!(
                "account {pool}/{name} hands the harness a login kept on disk in {}, which \
                 every process of its user can read",
                self.dir
                    .as_deref()
                    .map_or_else(|| "?".to_owned(), |dir| dir.display().to_string())
            )),
            AccountKind::CodexAccessToken => Some(format!(
                "account {pool}/{name} is logged in to a CODEX_HOME on the Station's disk for \
                 the Mission's life, since Codex reads its login only from there"
            )),
            AccountKind::HarnessLogin if self.keeps_login_files() => Some(format!(
                "account {pool}/{name}'s login is written under a home of each Run's own, \
                 which that Run's commands can read"
            )),
            AccountKind::Provided => self
                .provided
                .as_ref()
                .and_then(ProvidedAccount::base_url)
                .filter(|url| plain_http_beyond_loopback(url))
                .map(|_| {
                    format!(
                        "pool.{pool}.account.{name}.base_url sends the account's credential over plain http \
                         to an address that is not this machine's"
                    )
                }),
            _ => None,
        }
    }
}

/// A pool of accounts for one AgentHandler: `[pool.<id>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountPool {
    id: String,
    handler: String,
    operations: Vec<String>,
    strategy: PoolStrategy,
    accounts: BTreeMap<String, Account>,
    login_command: Vec<String>,
    named_only: bool,
    inline_credentials: bool,
    assistant_network: Option<NetworkPolicy>,
    assistant_allowed_hosts: Vec<String>,
}

impl AccountPool {
    /// An empty pool `id` for the handler `handler`, open to every Operation, balanced by
    /// [`PoolStrategy::Headroom`], logging Codex accounts in with `codex`.
    pub fn new(id: impl Into<String>, handler: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            handler: handler.into(),
            operations: Vec::new(),
            strategy: PoolStrategy::default(),
            accounts: BTreeMap::new(),
            login_command: vec!["codex".to_owned()],
            named_only: false,
            inline_credentials: false,
            assistant_network: None,
            assistant_allowed_hosts: Vec::new(),
        }
    }

    /// Lets the pool's accounts of a provided kind hold a credential written in the record (or an inline
    /// `{ provider, key }` reference) instead of naming a loadout secret. Off by default: the broker leases and
    /// audits a secret by name. Each account that uses it is a reported weakening
    /// (`pool.<id>.account.<name>.inline_credential`).
    #[must_use]
    pub fn inline_credentials(mut self, allowed: bool) -> Self {
        self.inline_credentials = allowed;
        self
    }

    /// Whether the pool's accounts may hold a credential written in the record.
    pub fn allows_inline_credentials(&self) -> bool {
        self.inline_credentials
    }

    /// Sets what Moneypenny's runs on this pool's accounts reach, in place of the `assistant`
    /// record's network: `policy` and, for [`NetworkPolicy::Limited`], `hosts`. Looser than
    /// `denied` is a reported weakening ([`AccountPool::weakenings`]).
    #[must_use]
    pub fn assistant_network(
        mut self,
        policy: Option<NetworkPolicy>,
        hosts: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.assistant_network = policy;
        self.assistant_allowed_hosts = hosts.into_iter().map(Into::into).collect();
        self
    }

    /// The network policy the pool sets for Moneypenny's runs on its accounts; `None` leaves the
    /// `assistant` record's.
    pub fn assistant_network_policy(&self) -> Option<NetworkPolicy> {
        self.assistant_network
    }

    /// The hosts a `limited` [`AccountPool::assistant_network_policy`] reaches.
    pub fn assistant_hosts(&self) -> &[String] {
        &self.assistant_allowed_hosts
    }

    /// Each way the pool lets Moneypenny reach more than AI6's tools, and each way its accounts are looser than
    /// the defaults that the record alone shows, one line each: inline credentials allowed
    /// (`pool.<id>.allow_inline_credentials`) and an address that is plain `http` beyond this machine
    /// (`pool.<id>.account.<name>.base_url`). Which accounts hold an inline credential is the Station's to say: it
    /// knows each kind's credentials.
    pub fn weakenings(&self) -> Vec<String> {
        let mut found: Vec<String> = self
            .assistant_network
            .and_then(|policy| {
                network_weakening(
                    &format!("pool.{}.assistant_network", self.id),
                    policy,
                    &self.assistant_allowed_hosts,
                )
            })
            .into_iter()
            .collect();
        if self.inline_credentials {
            found.push(format!(
                "pool.{}.allow_inline_credentials lets its accounts hold a credential written in the record, stored unsealed in the configuration store and in its backups",
                self.id
            ));
        }
        found.extend(
            self.accounts
                .values()
                .filter(|account| account.kind == AccountKind::Provided)
                .filter_map(|account| account.weakening(&self.id)),
        );
        found
    }

    /// Serves only an Agent or route that names the pool, so a pool of one source is not drawn
    /// by every other Agent of its handler.
    #[must_use]
    pub fn named_only(mut self, named_only: bool) -> Self {
        self.named_only = named_only;
        self
    }

    /// Whether only an Agent or route that names the pool draws from it.
    pub fn is_named_only(&self) -> bool {
        self.named_only
    }

    /// Opens the pool only to Operations matching one of these globs.
    #[must_use]
    pub fn operations(mut self, globs: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.operations = globs.into_iter().map(Into::into).collect();
        self
    }

    /// Sets how the pool picks among accounts with room.
    #[must_use]
    pub fn strategy(mut self, strategy: PoolStrategy) -> Self {
        self.strategy = strategy;
        self
    }

    /// Adds an account, replacing one of the same name.
    #[must_use]
    pub fn account(mut self, account: Account) -> Self {
        self.accounts.insert(account.name.clone(), account);
        self
    }

    /// The program and leading arguments that log a Codex account in (`login` and the
    /// kind's flag are appended); `codex` by default.
    #[must_use]
    pub fn login_command(mut self, command: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.login_command = command.into_iter().map(Into::into).collect();
        self
    }

    /// The pool ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The AgentHandler provider ID the pool serves.
    pub fn handler(&self) -> &str {
        &self.handler
    }

    /// The Operation globs; empty means every Operation.
    pub fn operation_globs(&self) -> &[String] {
        &self.operations
    }

    /// How the pool picks among accounts.
    pub fn balancing(&self) -> PoolStrategy {
        self.strategy
    }

    /// The accounts in name order.
    pub fn accounts(&self) -> impl Iterator<Item = &Account> {
        self.accounts.values()
    }

    /// The account `name`.
    pub fn get(&self, name: &str) -> Option<&Account> {
        self.accounts.get(name)
    }

    /// The program and leading arguments that log a Codex account in.
    pub fn login(&self) -> &[String] {
        &self.login_command
    }

    /// Whether the globs admit `operation`, by its ID or the ID of any Operation it is
    /// subordinate to (`ancestors`); a Mission outside any Operation is admitted only by a
    /// pool open to every Operation.
    pub fn admits(&self, operation: Option<&str>, ancestors: &[String]) -> bool {
        if self.operations.is_empty() {
            return true;
        }
        operation.is_some_and(|operation| {
            self.operations.iter().any(|pattern| {
                globset::Glob::new(pattern).is_ok_and(|glob| {
                    let matcher = glob.compile_matcher();
                    std::iter::once(operation)
                        .chain(ancestors.iter().map(String::as_str))
                        .any(|id| matcher.is_match(id))
                })
            })
        })
    }

    /// Checks the pool as a configuration file is checked.
    ///
    /// # Errors
    ///
    /// Names the pool, the account where it applies, and the first setting that is wrong.
    pub fn validate(&self) -> Result<(), String> {
        let id = &self.id;
        if !valid_name(id) {
            return Err(format!(
                "pool {id:?}: the ID may use letters, digits, '.', '_' and '-'"
            ));
        }
        if !valid_name(&self.handler) {
            return Err(format!(
                "pool {id:?}: handler {:?} is not a provider ID",
                self.handler
            ));
        }
        if let Some(pattern) = self
            .operations
            .iter()
            .find(|pattern| pattern.trim().is_empty() || globset::Glob::new(pattern).is_err())
        {
            return Err(format!(
                "pool {id:?}: operations entry {pattern:?} is not a glob"
            ));
        }
        if let Some(host) = self
            .assistant_allowed_hosts
            .iter()
            .find(|host| !host_pattern(host))
        {
            return Err(format!(
                "pool {id:?}: assistant_allowed_hosts entry {host:?} is not a host name"
            ));
        }
        if self.accounts.is_empty() {
            return Err(format!("pool {id:?} has no accounts"));
        }
        if self.login_command.is_empty() || self.login_command.iter().any(|part| part.is_empty()) {
            return Err(format!("pool {id:?}: login_command needs a program"));
        }
        for (name, account) in &self.accounts {
            let at = |reason: &str| format!("pool {id:?} account {name:?}: {reason}");
            if !valid_name(name) || name != &account.name {
                return Err(at("the name may use letters, digits, '.', '_' and '-'"));
            }
            if account.kind == AccountKind::Provided
                && harness_accounts::Harness::named(&self.handler).is_none()
            {
                return Err(at(&format!(
                    "handler {:?} applies no account of a kind an account provider defines: only claude and codex do",
                    self.handler
                )));
            }
            if let Some(provided) = &account.provided {
                for (what, value) in [("provider", &provided.provider), ("kind", &provided.kind)] {
                    if !valid_name(value) {
                        return Err(at(&format!(
                            "{what} {value:?} may use letters, digits, '.', '_' and '-'"
                        )));
                    }
                }
                if let Some(key) = provided
                    .credentials
                    .iter()
                    .find(|(key, secret)| key.is_empty() || !valid_name(secret))
                    .map(|(key, _)| key)
                {
                    return Err(at(&format!(
                        "credential {key:?} needs a secret name that is a letter or digit, then letters, digits, '.', '_' and '-'"
                    )));
                }
                if account.dir.is_some() {
                    return Err(at("only a config-dir account takes `dir`"));
                }
                if account.env.is_some() {
                    return Err(at(
                        "an account of a kind a provider defines takes no `env`: the slot of the harness that takes it decides where its credential goes",
                    ));
                }
            }
            if let Some(owner) =
                harness_accounts::owner(account.kind).map(|harness| harness.handler())
                && harness_accounts::Harness::named(&self.handler).is_some()
                && owner != self.handler
            {
                return Err(at(&format!(
                    "kind {} is for handler {owner:?}, not {:?}",
                    account.kind, self.handler
                )));
            }
            if account.kind == AccountKind::HarnessLogin {
                if account.secret.is_some() || account.dir.is_some() || account.env.is_some() {
                    return Err(at(
                        "a harness-login account hands over nothing: no `secret`, `dir` or `env`",
                    ));
                }
                if let Some(file) = account.files.iter().find(|file| !plain_relative(file)) {
                    return Err(at(&format!(
                        "file {file:?} is not a path inside a home, with no `..`"
                    )));
                }
            } else if !account.files.is_empty() {
                return Err(at("only a harness-login account takes `files`"));
            } else {
                match (account.kind.reads_secret(), &account.secret, &account.dir) {
                    (true, _, Some(_)) => return Err(at("only a config-dir account takes `dir`")),
                    (false, Some(_), _) => return Err(at("a config-dir account reads no secret")),
                    (false, None, None) => return Err(at("a config-dir account needs `dir`")),
                    _ => {}
                }
            }
            if let Some(secret) = account.secret_name()
                && !valid_name(secret)
            {
                return Err(at(&format!("secret {secret:?} is not a secret name")));
            }
            match account.variable(&self.handler) {
                None if matches!(
                    account.kind,
                    AccountKind::HarnessLogin | AccountKind::Provided
                ) => {}
                Some(variable) if agentic_host_child::posix::is_name(&variable) => {}
                Some(variable) => {
                    return Err(at(&format!("{variable:?} is not a variable name")));
                }
                None => {
                    return Err(at(&format!(
                        "set `env`: handler {:?} has no variable for a {} account",
                        self.handler, account.kind
                    )));
                }
            }
            if account.max_concurrent == Some(0) {
                return Err(at("max_concurrent must be greater than zero"));
            }
            if account.files.is_empty()
                && (!account.renew_command.is_empty() || !account.renew_env.is_empty())
            {
                return Err(at("`renew_command` and `renew_env` need `files`"));
            }
            if account.renews_through_provider()
                && (!account.renew_command.is_empty() || !account.renew_env.is_empty())
            {
                return Err(at(&format!(
                    "a login in {CLAUDE_LOGIN_FILE} or {CODEX_LOGIN_FILE} is renewed by its harness's account provider: drop `renew_command` and `renew_env`"
                )));
            }
            if account.files.is_empty() && !account.logout_command.is_empty() {
                return Err(at("`logout_command` needs `files`"));
            }
            if account.logout_command.iter().any(|part| part.is_empty()) {
                return Err(at("`logout_command` needs a program"));
            }
            if account.renew_command.iter().any(|part| part.is_empty())
                || (account.renew_command.is_empty() && !account.renew_env.is_empty())
            {
                return Err(at("`renew_env` needs a `renew_command` with a program"));
            }
            if let Some(name) = account
                .renew_env
                .keys()
                .find(|name| !agentic_host_child::posix::is_name(name))
            {
                return Err(at(&format!("{name:?} is not a variable name")));
            }
        }
        Ok(())
    }
}

/// The pools an Agent's Runs may draw an account from, or why none may.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolChoice<'a> {
    /// No pool serves the Agent's handler: its loadout alone supplies credentials.
    Unpooled,
    /// The pools to draw from, in the order to try them.
    Pools(Vec<&'a AccountPool>),
    /// Pools serve the handler but none may be used here; the start fails with this reason.
    Refused(String),
}

/// Applies the three-way rule to `pools`: a pool is usable when it serves `handler`, its
/// globs admit `operation` or one of its `ancestors` (nearest first), and `allowed` (the
/// Operation's `pools`; `None` is every pool) names it. `pinned` (the Agent's or route's
/// `pool`) narrows the choice to one pool, the only way to a pool that serves by name alone.
pub fn choose_pools<'a>(
    pools: impl IntoIterator<Item = &'a AccountPool>,
    handler: Option<&str>,
    operation: Option<&str>,
    ancestors: &[String],
    allowed: Option<&[String]>,
    pinned: Option<&str>,
) -> PoolChoice<'a> {
    let pools: Vec<&AccountPool> = pools.into_iter().collect();
    let where_ = operation.map_or_else(
        || "outside any Operation".to_owned(),
        |operation| format!("in Operation {operation:?}"),
    );
    if let Some(pinned) = pinned {
        let Some(pool) = pools.iter().find(|pool| pool.id == pinned) else {
            return PoolChoice::Refused(format!("pinned pool {pinned:?} is not configured"));
        };
        if Some(pool.handler.as_str()) != handler {
            return PoolChoice::Refused(format!(
                "pinned pool {pinned:?} serves handler {:?}, not the Agent's {:?}",
                pool.handler,
                handler.unwrap_or_default()
            ));
        }
        return match refusal(pool, operation, ancestors, allowed) {
            Some(reason) => {
                PoolChoice::Refused(format!("pinned pool {pinned:?} {reason} {where_}"))
            }
            None => PoolChoice::Pools(vec![pool]),
        };
    }
    let Some(handler) = handler else {
        return PoolChoice::Unpooled;
    };
    let serving: Vec<&AccountPool> = pools
        .into_iter()
        .filter(|pool| pool.handler == handler && !pool.named_only)
        .collect();
    if serving.is_empty() {
        return PoolChoice::Unpooled;
    }
    let mut reasons = Vec::new();
    let mut usable = Vec::new();
    for pool in serving {
        match refusal(pool, operation, ancestors, allowed) {
            Some(reason) => reasons.push(format!("pool {:?} {reason}", pool.id)),
            None => usable.push(pool),
        }
    }
    if usable.is_empty() {
        PoolChoice::Refused(format!(
            "handler {handler:?} draws accounts from pools, but none may be used {where_}: {}",
            reasons.join("; ")
        ))
    } else {
        PoolChoice::Pools(usable)
    }
}

/// Why `pool` may not be used for `operation`, worded to follow the pool's name.
fn refusal(
    pool: &AccountPool,
    operation: Option<&str>,
    ancestors: &[String],
    allowed: Option<&[String]>,
) -> Option<String> {
    if !pool.admits(operation, ancestors) {
        return Some(format!(
            "admits only Operations matching {}",
            pool.operations.join(", ")
        ));
    }
    if let Some(allowed) = allowed
        && !allowed.iter().any(|name| name == &pool.id)
    {
        return Some("is not in the Operation's `pools`".to_owned());
    }
    None
}

/// What [`choose_route`] compares about one route with room, from the numbers pools keep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteStanding {
    /// Thousandths of quota used on the route's best account; `None` when no provider reported
    /// any, which counts as the `unknown_use` given to [`choose_route`].
    pub used_permille: Option<u16>,
    /// Runs on the route's best account now.
    pub active: usize,
    /// When its best account last took a Run, as Unix seconds.
    pub last_used: Option<f64>,
    /// The route's `priority`; higher first.
    pub priority: i64,
}

/// Which of `open` an Agent's Run takes, as `strategy` says, an earlier entry winning every
/// tie: [`PoolStrategy::Headroom`] compares use, then Runs, then who waited longest, then
/// priority; [`PoolStrategy::RoundRobin`] who waited longest; [`PoolStrategy::Priority`] priority
/// alone, so routes of equal priority go in the order they are listed. `None` when `open` is empty.
/// The order is `coqui-acp-pool`'s (through `pool_pick`, which is private).
pub fn choose_route(
    strategy: PoolStrategy,
    open: &[RouteStanding],
    unknown_use: u16,
) -> Option<usize> {
    let entries: Vec<pool_pick::Entry> = open
        .iter()
        .map(|route| pool_pick::Entry {
            priority: route.priority,
            max_concurrent: None,
            active: route.active,
            used_permille: route.used_permille,
            last_used: route.last_used,
            unavailable: None,
        })
        .collect();
    pool_pick::pick(strategy, &entries, None, unknown_use)
}

/// Logs a Codex account in to a `CODEX_HOME`, for the kinds Codex reads only from there.
pub trait AccountLogin: Send + Sync {
    /// Logs `account` of `pool` in to `home` with `credential`, as the grant `grant` (the account's kind, the
    /// standards it provides and its settings, with no credential) says; `key` names the credential's slot when the
    /// caller chose one. The message of an error never carries the credential.
    ///
    /// # Errors
    ///
    /// Why the login did not happen.
    fn login(
        &self,
        pool: &AccountPool,
        account: &Account,
        grant: &coqui_acp_api::AccountGrant,
        key: Option<&str>,
        home: &Path,
        credential: &str,
    ) -> Result<(), String>;
}

/// Runs the pool's login command (`codex` by default) as `<command> login <flag>` with
/// `CODEX_HOME` set to the home and the credential on standard input, as
/// `printenv OPENAI_API_KEY | codex login --with-api-key` does. Codex's account provider applies the
/// account (`coqui_acp_codex::accounts::apply_with`): it runs the command, keeps the credential out of
/// every argument and error, and leaves the home keeping its login in `auth.json`.
#[derive(Debug, Clone, Copy)]
pub struct CommandLogin {
    timeout: std::time::Duration,
}

impl Default for CommandLogin {
    /// Gives a login a Station's default `[accounts] login_timeout`.
    fn default() -> Self {
        Self {
            timeout: crate::station::limits::AccountLimits::default()
                .login_timeout
                .0,
        }
    }
}

impl CommandLogin {
    /// Kills a login still running after `timeout`.
    #[must_use]
    pub fn timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

impl AccountLogin for CommandLogin {
    fn login(
        &self,
        pool: &AccountPool,
        _account: &Account,
        grant: &coqui_acp_api::AccountGrant,
        key: Option<&str>,
        home: &Path,
        credential: &str,
    ) -> Result<(), String> {
        harness_accounts::log_in_to_home(pool.login(), grant, key, home, credential, self.timeout)
    }
}

/// Whether `file` stays inside the directory it is joined to.
fn plain_relative(file: &str) -> bool {
    let path = Path::new(file);
    !file.is_empty()
        && !file.contains('\\')
        && path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

fn valid_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 64
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(id: &str, handler: &str) -> AccountPool {
        AccountPool::new(id, handler).account(Account::new("a", AccountKind::ClaudeOauthToken))
    }

    /// An account of a kind an account provider defines.
    fn provided(name: &str, provider: &str, kind: &str) -> Account {
        Account::from_provider(name, ProvidedAccount::new(provider, kind))
    }

    fn key(name: &str) -> Account {
        provided(name, "anthropic_accounts", "anthropic-api-key")
    }

    fn openai(name: &str) -> Account {
        provided(name, "openai_accounts", "openai-api-key")
    }

    #[test]
    fn a_pools_looser_limit_is_a_weakening() {
        assert!(pool("team", "claude").weakenings().is_empty());
        assert_eq!(pool("team", "claude").assistant_network_policy(), None);
        let denied = pool("team", "claude").assistant_network(Some(NetworkPolicy::Denied), [""; 0]);
        assert!(denied.weakenings().is_empty());
        // Limited with no host reaches nothing.
        let bare = pool("team", "claude").assistant_network(Some(NetworkPolicy::Limited), [""; 0]);
        assert!(bare.weakenings().is_empty());
        let limited = pool("team", "claude")
            .assistant_network(Some(NetworkPolicy::Limited), ["docs.example.com"]);
        limited.validate().unwrap();
        let lines = limited.weakenings();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0]
                .starts_with("pool.team.assistant_network = \"limited\": Moneypenny's web tools"),
            "{lines:?}"
        );
        let open = pool("team", "claude").assistant_network(Some(NetworkPolicy::Open), [""; 0]);
        assert!(open.weakenings()[0].starts_with("pool.team.assistant_network = \"open\""));
        let bad =
            pool("team", "claude").assistant_network(Some(NetworkPolicy::Limited), ["not a host"]);
        assert!(
            bad.validate()
                .unwrap_err()
                .contains("assistant_allowed_hosts")
        );
    }

    #[test]
    fn each_kind_names_its_variable_and_whether_a_run_can_move() {
        for (kind, handler, variable, moves) in [
            (
                AccountKind::ClaudeOauthToken,
                "claude",
                "CLAUDE_CODE_OAUTH_TOKEN",
                true,
            ),
            (AccountKind::CodexAccessToken, "codex", "CODEX_HOME", false),
            (AccountKind::ConfigDir, "claude", "CLAUDE_CONFIG_DIR", false),
            (AccountKind::ConfigDir, "codex", "CODEX_HOME", false),
        ] {
            let account = Account::new("a", kind).dir("/logins/a");
            assert_eq!(
                account.variable(handler).as_deref(),
                Some(variable),
                "{kind}"
            );
            assert_eq!(account.carries_run_natively(), Some(moves), "{kind}");
            assert_eq!(AccountKind::parse(kind.as_str()), Some(kind));
            assert!(
                harness_accounts::CREDENTIAL_VARIABLES
                    .iter()
                    .any(|name| name == variable)
            );
        }
        assert_eq!(AccountKind::parse("password"), None);
        assert_eq!(
            Account::new("a", AccountKind::ConfigDir).variable("other"),
            None
        );
        assert_eq!(
            Account::new("a", AccountKind::ConfigDir)
                .env("TOOL_HOME")
                .variable("other")
                .as_deref(),
            Some("TOOL_HOME")
        );
        assert_eq!(key("a").secret_name(), Some("a"));
        assert_eq!(
            key("a").secret("vault-key").secret_name(),
            Some("vault-key")
        );
        assert_eq!(
            key("a").variable("claude"),
            None,
            "a provided account's variable is its slot's, which the provider's answer decides"
        );
        assert_eq!(key("a").kind_id(), "anthropic-api-key");
        assert_eq!(key("a").carries_run_natively(), None);
        assert_eq!(
            Account::new("a", AccountKind::ConfigDir).secret_name(),
            None
        );
        assert!(
            Account::new("a", AccountKind::ConfigDir)
                .weakening("p")
                .is_some()
        );
        assert!(
            Account::new("a", AccountKind::CodexAccessToken)
                .weakening("p")
                .is_some()
        );
        assert!(
            Account::new("a", AccountKind::ClaudeOauthToken)
                .weakening("p")
                .is_none()
        );
    }

    #[test]
    fn an_http_address_is_judged_by_its_scheme_and_host_whatever_the_case() {
        for beyond in [
            "http://gateway.example",
            "HTTP://gateway.example/v1",
            "Http://10.0.0.1:8080",
        ] {
            assert!(plain_http_beyond_loopback(beyond), "{beyond}");
        }
        for fine in [
            "https://gateway.example",
            "HTTPS://gateway.example",
            "http://127.0.0.1:9",
            "HTTP://LOCALHOST:9/x",
            "http://[::1]:9",
        ] {
            assert!(!plain_http_beyond_loopback(fine), "{fine}");
        }
    }

    #[test]
    fn validation_names_the_pool_the_account_and_the_setting() {
        assert!(pool("team", "claude").validate().is_ok());
        for (bad, expected) in [
            (AccountPool::new("team", "claude"), "has no accounts"),
            (pool("bad id", "claude"), "the ID"),
            (pool("team", "claude").operations(["["]), "is not a glob"),
            (
                AccountPool::new("team", "codex")
                    .account(Account::new("a", AccountKind::ClaudeOauthToken)),
                "is for handler \"claude\"",
            ),
            (
                AccountPool::new("team", "claude")
                    .account(Account::new("a", AccountKind::ConfigDir)),
                "needs `dir`",
            ),
            (
                AccountPool::new("team", "claude").account(
                    Account::new("a", AccountKind::ConfigDir)
                        .dir("/x")
                        .secret("s"),
                ),
                "reads no secret",
            ),
            (
                AccountPool::new("team", "mock")
                    .account(Account::new("a", AccountKind::ConfigDir).dir("/x")),
                "set `env`",
            ),
            (
                AccountPool::new("team", "claude").account(key("a").max_concurrent(0)),
                "max_concurrent",
            ),
            (
                AccountPool::new("team", "claude").account(key("a").env("TOOL_HOME")),
                "takes no `env`",
            ),
            (
                AccountPool::new("team", "mock").account(key("a")),
                "applies no account of a kind an account provider defines",
            ),
            (
                AccountPool::new("team", "claude").account(provided("a", "bad provider", "k")),
                "provider \"bad provider\"",
            ),
            (
                pool("team", "claude").login_command(Vec::<String>::new()),
                "login_command",
            ),
        ] {
            let reason = bad.validate().unwrap_err();
            assert!(reason.contains(expected), "{reason}");
        }
        assert!(
            AccountPool::new("team", "mock")
                .account(Account::new("a", AccountKind::ClaudeOauthToken))
                .validate()
                .is_ok(),
            "an unknown handler takes a kind of the harness's own that is not another's"
        );
        assert!(
            AccountPool::new("team", "codex")
                .account(openai("a"))
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn the_handler_the_pool_globs_and_the_operation_list_must_all_agree() {
        let pools = [
            pool("claude-team", "claude").operations(["ai6-*"]),
            pool("claude-all", "claude"),
            AccountPool::new("codex-team", "codex").account(openai("c")),
        ];
        let ids = |choice: PoolChoice<'_>| -> Vec<String> {
            match choice {
                PoolChoice::Pools(pools) => pools.iter().map(|pool| pool.id().to_owned()).collect(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            ids(choose_pools(
                &pools,
                Some("claude"),
                Some("ai6-web"),
                &[],
                None,
                None
            )),
            ["claude-team", "claude-all"]
        );
        assert_eq!(
            ids(choose_pools(
                &pools,
                Some("claude"),
                Some("other"),
                &[],
                None,
                None
            )),
            ["claude-all"]
        );
        assert_eq!(
            ids(choose_pools(
                &pools,
                Some("codex"),
                Some("other"),
                &[],
                None,
                None
            )),
            ["codex-team"]
        );
        assert_eq!(
            choose_pools(&pools, Some("gemini"), Some("other"), &[], None, None),
            PoolChoice::Unpooled,
            "a handler no pool serves keeps its loadout path"
        );
        assert_eq!(
            choose_pools(&pools, None, Some("other"), &[], None, None),
            PoolChoice::Unpooled
        );

        let only_team = ["claude-team".to_owned()];
        let PoolChoice::Refused(reason) = choose_pools(
            &pools,
            Some("claude"),
            Some("other"),
            &[],
            Some(&only_team),
            None,
        ) else {
            panic!("refused");
        };
        assert!(reason.contains("pool \"claude-team\" admits only Operations matching ai6-*"));
        assert!(reason.contains("pool \"claude-all\" is not in the Operation's `pools`"));
        let PoolChoice::Refused(reason) =
            choose_pools(&pools, Some("claude"), None, &[], Some(&[]), None)
        else {
            panic!("refused");
        };
        assert!(reason.contains("outside any Operation"), "{reason}");
    }

    fn standing(
        used: Option<u16>,
        active: usize,
        last_used: Option<f64>,
        priority: i64,
    ) -> RouteStanding {
        RouteStanding {
            used_permille: used,
            active,
            last_used,
            priority,
        }
    }

    #[test]
    fn each_balance_chooses_a_route_by_its_own_measure() {
        let open = [
            standing(Some(800), 0, Some(10.0), 5),
            standing(Some(100), 3, Some(30.0), 1),
            standing(None, 1, Some(20.0), 9),
        ];
        let choose = |strategy, unknown| choose_route(strategy, &open, unknown);
        assert_eq!(choose(PoolStrategy::Headroom, 500), Some(1), "least used");
        assert_eq!(
            choose(PoolStrategy::Headroom, 50),
            Some(2),
            "a route no provider reported on counts as the unknown use"
        );
        assert_eq!(
            choose(PoolStrategy::RoundRobin, 500),
            Some(0),
            "who waited longest"
        );
        assert_eq!(choose(PoolStrategy::Priority, 500), Some(2), "highest");
        assert_eq!(choose_route(PoolStrategy::Priority, &[], 500), None);
    }

    #[test]
    fn equal_routes_spread_by_runs_and_last_use_and_ties_keep_the_listed_order() {
        let tied = [standing(None, 0, None, 0), standing(None, 0, None, 0)];
        for strategy in [
            PoolStrategy::Headroom,
            PoolStrategy::RoundRobin,
            PoolStrategy::Priority,
        ] {
            assert_eq!(choose_route(strategy, &tied, 500), Some(0), "{strategy:?}");
        }
        let busy = [standing(None, 1, None, 0), standing(None, 0, Some(9.0), 0)];
        assert_eq!(choose_route(PoolStrategy::Headroom, &busy, 500), Some(1));
        let used = [
            standing(None, 0, Some(9.0), 0),
            standing(None, 0, Some(5.0), 0),
        ];
        assert_eq!(choose_route(PoolStrategy::Headroom, &used, 500), Some(1));
    }

    #[test]
    fn a_pool_that_serves_by_name_is_drawn_only_when_named() {
        let pools = [
            pool("gateway", "claude").named_only(true),
            pool("team", "claude"),
        ];
        let ids = |choice: PoolChoice<'_>| -> Vec<String> {
            match choice {
                PoolChoice::Pools(pools) => pools.iter().map(|pool| pool.id().to_owned()).collect(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            ids(choose_pools(
                &pools,
                Some("claude"),
                Some("G"),
                &[],
                None,
                None
            )),
            ["team"],
            "an Agent that names no pool does not draw it"
        );
        assert_eq!(
            ids(choose_pools(
                &pools,
                Some("claude"),
                Some("G"),
                &[],
                None,
                Some("gateway")
            )),
            ["gateway"]
        );
        assert_eq!(
            choose_pools(&pools[..1], Some("claude"), Some("G"), &[], None, None),
            PoolChoice::Unpooled,
            "it is as if the handler had no pool"
        );
    }

    #[test]
    fn a_harness_login_account_hands_over_nothing_and_takes_no_setting_for_it() {
        let login = Account::new("free", AccountKind::HarnessLogin);
        assert_eq!(login.variable("acp"), None);
        assert_eq!(login.secret_name(), None);
        assert_eq!(login.carries_run_natively(), Some(false));
        assert_eq!(
            AccountKind::parse("harness-login"),
            Some(AccountKind::HarnessLogin)
        );
        assert!(
            AccountPool::new("grok", "acp")
                .account(login.clone())
                .validate()
                .is_ok()
        );
        for bad in [
            login.clone().secret("s"),
            login.clone().dir("/x"),
            login.clone().env("X"),
        ] {
            let reason = AccountPool::new("grok", "acp")
                .account(bad)
                .validate()
                .unwrap_err();
            assert!(reason.contains("hands over nothing"), "{reason}");
        }
    }

    #[test]
    fn an_account_that_keeps_its_login_in_files_names_them_inside_a_home() {
        let login = Account::new("free", AccountKind::HarnessLogin)
            .files([".grok/auth.json"])
            .renew_command(["grok", "models"])
            .renew_env("GROK_AUTH_EARLY_INVALIDATION_SECS", "3600");
        assert!(login.keeps_login_files());
        assert_eq!(login.variable("acp"), None);
        assert_eq!(login.secret_name(), None);
        assert!(login.weakening("grok").is_some());
        assert!(
            AccountPool::new("grok", "acp")
                .account(login.clone())
                .validate()
                .is_ok()
        );
        for (bad, expected) in [
            (login.clone().files(["../auth.json"]), "inside a home"),
            (login.clone().files(["/etc/passwd"]), "inside a home"),
            (login.clone().files([""]), "inside a home"),
            (
                Account::new("a", AccountKind::ClaudeOauthToken).files(["x"]),
                "only a harness-login",
            ),
            (
                Account::new("a", AccountKind::HarnessLogin).renew_command(["grok"]),
                "need `files`",
            ),
            (
                Account::new("a", AccountKind::HarnessLogin)
                    .files(["x"])
                    .renew_env("A", "1"),
                "needs a `renew_command`",
            ),
            (
                Account::new("a", AccountKind::HarnessLogin)
                    .files([CLAUDE_LOGIN_FILE])
                    .renew_command(["claude", "auth", "status"]),
                "account provider",
            ),
            (
                Account::new("a", AccountKind::HarnessLogin)
                    .files([CODEX_LOGIN_FILE])
                    .renew_env("A", "1"),
                "account provider",
            ),
            (
                Account::new("a", AccountKind::HarnessLogin)
                    .files(["x"])
                    .renew_command(["grok"])
                    .renew_env("NOT A NAME", "1"),
                "is not a variable name",
            ),
        ] {
            let reason = AccountPool::new("grok", "acp")
                .account(bad)
                .validate()
                .unwrap_err();
            assert!(reason.contains(expected), "{reason}");
        }
    }

    #[test]
    fn a_pool_admits_a_subordinate_operation_through_its_parent() {
        let pools = [pool("lcs", "claude").operations(["BODYGUARD"])];
        let lineage = ["FORTITUDE".to_owned(), "BODYGUARD".to_owned()];
        assert!(pools[0].admits(Some("SOUTH"), &lineage));
        assert!(!pools[0].admits(Some("SOUTH"), &[]));
        assert!(!pools[0].admits(None, &lineage));
        let PoolChoice::Pools(chosen) =
            choose_pools(&pools, Some("claude"), Some("SOUTH"), &lineage, None, None)
        else {
            panic!("admitted through BODYGUARD");
        };
        assert_eq!(chosen[0].id(), "lcs");
    }

    #[test]
    fn an_agent_may_pin_one_pool_and_each_pin_refusal_is_named() {
        let pools = [
            pool("claude-team", "claude").operations(["ai6-*"]),
            pool("claude-all", "claude"),
        ];
        let PoolChoice::Pools(chosen) = choose_pools(
            &pools,
            Some("claude"),
            Some("ai6-web"),
            &[],
            None,
            Some("claude-all"),
        ) else {
            panic!("pinned");
        };
        assert_eq!(chosen.len(), 1);
        assert_eq!(chosen[0].id(), "claude-all");
        for (pinned, handler, operation, expected) in [
            ("missing", "claude", "ai6-web", "is not configured"),
            (
                "claude-all",
                "codex",
                "ai6-web",
                "serves handler \"claude\"",
            ),
            (
                "claude-team",
                "claude",
                "other",
                "admits only Operations matching",
            ),
        ] {
            let PoolChoice::Refused(reason) = choose_pools(
                &pools,
                Some(handler),
                Some(operation),
                &[],
                None,
                Some(pinned),
            ) else {
                panic!("{pinned} refused");
            };
            assert!(reason.contains(expected), "{reason}");
        }
    }
}
