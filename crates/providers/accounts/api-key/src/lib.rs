//! AI6's account provider for the API-key kinds: Anthropic API keys, gateway bearer tokens and OpenAI API keys.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

ai6::guatiao::providers!(ApiKeyAccounts);

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ai6::guatiao::library::{Object, ProviderError};
use ai6::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use coqui_acp_api::{
    AccountGrant, AccountKeeper, AccountKindInfo, AccountModelsQuery, AccountOffer,
    AccountProvider, AccountProviderInfo, AccountRef, AccountUsage, AccountUsageQuery,
    AccountWatch, LoginOutcome, LoginPrompter, LoginRequest, ModelInfo, ModelListing,
    ProcessSpawner, RenewReport, RenewRequest, SignedInCheck, SignedInQuery, UnknownKind,
    WatchRequest,
};
use coqui_acp_claude::account_usage as claude_usage;
use coqui_acp_claude::accounts as claude;
use coqui_acp_codex::account_usage as codex_usage;
use coqui_acp_codex::accounts as codex;
use coqui_acp_harness::ThroughSpawner;
use coqui_acp_harness::account::{Files, bad};
use coqui_acp_harness::provider::provides_of;

/// The id the provider is registered under.
pub const PROVIDER_ID: &str = "api_key_accounts";

/// The kinds this provider serves, with the ids Claude Code's and Codex's account providers gave them.
pub const KINDS: [&str; 3] = [claude::API_KEY, claude::AUTH_TOKEN, codex::API_KEY];

/// What the provider runs and reads for the Claude Code kinds (`anthropic-api-key`, `anthropic-auth-token`).
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::ai6::guatiao)]
pub struct ClaudeSide {
    /// The Claude Code program that lists an account's models: a path, or a name looked up on the `PATH` where the
    /// spawner runs it. Default `claude`.
    #[map(default = "claude".to_owned())]
    pub executable: String,
    /// The address a key's rate limits are read from when the account names no `base_url`, in place of
    /// `https://api.anthropic.com`. Absent, Anthropic's.
    pub usage_endpoint: Option<String>,
    /// How the session that lists models reads Claude Code's output, waits for it and ends it.
    #[map(flatten)]
    pub session: coqui_acp_claude::SessionSettings,
}

impl Default for ClaudeSide {
    fn default() -> Self {
        Self {
            executable: "claude".to_owned(),
            usage_endpoint: None,
            session: coqui_acp_claude::SessionSettings::default(),
        }
    }
}

/// What the provider runs and reads for the Codex kind (`codex-api-key`).
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::ai6::guatiao)]
pub struct CodexSide {
    /// The Codex program that saves the key and lists the account's models: a path, or a name looked up on the
    /// `PATH` where the spawner runs it. Default `codex`.
    #[map(default = "codex".to_owned())]
    pub executable: String,
    /// The address a key's rate limits are read from when the account names no `openai_base_url`, in place of
    /// `https://api.openai.com/v1`. Absent, OpenAI's.
    pub usage_endpoint: Option<String>,
    /// How the sessions that list models read the app server's output, wait for it and end it.
    #[map(flatten)]
    pub session: coqui_acp_codex::SessionSettings,
}

impl Default for CodexSide {
    fn default() -> Self {
        Self {
            executable: "codex".to_owned(),
            usage_endpoint: None,
            session: coqui_acp_codex::SessionSettings::default(),
        }
    }
}

/// One instance's settings; every one has a default.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::ai6::guatiao, deny_unknown_fields)]
pub struct ApiKeySettings {
    /// The Claude Code kinds.
    #[map(default = ClaudeSide::default())]
    pub claude: ClaudeSide,
    /// The Codex kind.
    #[map(default = CodexSide::default())]
    pub codex: CodexSide,
    /// The longest, in milliseconds, the command that saves a Codex key (`codex login`) may take; 0 ends it at once.
    /// Default 60000.
    #[map(default = 60_000)]
    pub command_timeout_ms: u64,
    /// The longest, in milliseconds, a rate-limits read may take in all. Default 10000.
    #[map(default = 10_000)]
    pub usage_timeout_ms: u64,
}

impl Default for ApiKeySettings {
    fn default() -> Self {
        Self {
            claude: ClaudeSide::default(),
            codex: CodexSide::default(),
            command_timeout_ms: 60_000,
            usage_timeout_ms: 10_000,
        }
    }
}

/// The harness a kind belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Claude,
    Codex,
}

fn family(kind: &str) -> Option<Family> {
    match kind {
        claude::API_KEY | claude::AUTH_TOKEN => Some(Family::Claude),
        codex::API_KEY => Some(Family::Codex),
        _ => None,
    }
}

/// The kinds, as the harnesses' own catalogs describe them: the same entries (settings schema, endpoints, standards
/// provided) their account providers listed before they dropped the keys.
fn kinds() -> Vec<AccountKindInfo> {
    let anthropic = claude::catalog();
    let openai = codex::catalog();
    [
        (&anthropic, claude::API_KEY),
        (&anthropic, claude::AUTH_TOKEN),
        (&openai, codex::API_KEY),
    ]
    .into_iter()
    .filter_map(|(catalog, id)| catalog.kind(id).cloned())
    .collect()
}

/// What the provider offers: its three kinds, no way to sign in, usage for each, and no automatic `local` account.
#[must_use]
pub fn offer() -> AccountOffer {
    let mut offer = AccountOffer::new();
    offer.kinds = kinds();
    offer.usage = KINDS.iter().map(|id| (*id).to_owned()).collect();
    offer
}

/// The harness a grant's kind belongs to: `BAD_VALUE` for an id that is not one and for any kind this provider does
/// not serve, the automatic `local` account included.
fn own(grant: &AccountGrant) -> Result<Family, ProviderError> {
    grant.check_id()?;
    family(&grant.kind).ok_or_else(|| bad("this provider keeps no account of that kind"))
}

fn unsupported(why: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_UNSUPPORTED, why)
}

/// API-key accounts as a provider of `account_provider`, under the id `api_key_accounts`.
///
/// A key is handed over in the grant's sealed credentials for each call and goes nowhere but to the account's own
/// endpoint (a rate-limits read) or to the harness's environment or `login` standard input (a models listing).
#[derive(Provider, Debug)]
#[provider(
    AccountProvider,
    id = "api_key_accounts",
    name = "API key accounts",
    config = ApiKeySettings,
    new = ApiKeyAccounts::unconfigured,
    crate = ::ai6::guatiao
)]
pub struct ApiKeyAccounts {
    settings: ApiKeySettings,
    /// What each account's usage last read as, and the revision it was told at.
    reports: Mutex<BTreeMap<String, (AccountUsage, u64)>>,
}

impl From<ApiKeySettings> for ApiKeyAccounts {
    fn from(settings: ApiKeySettings) -> Self {
        Self::new(settings)
    }
}

impl ApiKeyAccounts {
    /// A provider configured as `settings` say.
    #[must_use]
    pub fn new(settings: ApiKeySettings) -> Self {
        Self {
            settings,
            reports: Mutex::new(BTreeMap::new()),
        }
    }

    fn unconfigured() -> Self {
        Self::new(ApiKeySettings::default())
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.settings.usage_timeout_ms)
    }

    /// `usage` with the revision it is told at: one more than the last, when what it reads has changed.
    fn revised(&self, mut usage: AccountUsage) -> AccountUsage {
        let Some(id) = usage.account.clone() else {
            return usage;
        };
        usage.revision = 0;
        let mut reports = self.reports.lock().unwrap_or_else(PoisonError::into_inner);
        let revision = match reports.get(&id) {
            Some((last, revision)) if *last == usage => *revision,
            Some((_, revision)) => revision + 1,
            None => 1,
        };
        reports.insert(id, (usage.clone(), revision));
        usage.revision = revision;
        usage
    }

    fn models_of_claude(
        &self,
        query: &AccountModelsQuery,
        spawner: Arc<Object<dyn ProcessSpawner>>,
    ) -> Result<ModelListing, ProviderError> {
        let mut launch = coqui_acp_claude::ClaudeLaunch::new(".");
        launch.executable = OsString::from(&self.settings.claude.executable);
        for (name, value) in query.environment.expose().iter() {
            launch.env.insert(name.into(), value.into());
        }
        let files = Files::new(Arc::clone(&spawner));
        // A key sets one variable: no file is placed, so there is nothing to hold or to tell a keeper.
        drop(claude::apply(&query.account, &mut launch, &files)?);
        drop(files);
        Ok(claude_listing(
            &launch,
            &ThroughSpawner::shared(spawner),
            self.settings.claude.session.settings(),
        ))
    }

    fn models_of_codex(
        &self,
        query: &AccountModelsQuery,
        spawner: Arc<Object<dyn ProcessSpawner>>,
    ) -> Result<ModelListing, ProviderError> {
        let mut launch = coqui_acp_codex::CodexLaunch::new(".");
        launch.executable = OsString::from(&self.settings.codex.executable);
        for (name, value) in query.environment.expose().iter() {
            launch.env.insert(name.into(), value.into());
        }
        let files = Files::new(Arc::clone(&spawner));
        // The key is saved in the account's home by `codex login --with-api-key`, on its standard input.
        let options = codex::ApplyOptions::new()
            .timeout(Duration::from_millis(self.settings.command_timeout_ms));
        drop(codex::apply_with(
            &query.account,
            &mut launch,
            &files,
            &options,
        )?);
        drop(files);
        Ok(codex_listing(
            &launch,
            &ThroughSpawner::shared(spawner),
            self.settings.codex.session.settings(),
        ))
    }
}

impl AccountProvider for ApiKeyAccounts {
    fn describe(&self) -> Result<AccountProviderInfo, ProviderError> {
        let mut info = AccountProviderInfo::new("API key accounts");
        info.description = "Keeps Anthropic API keys, gateway bearer tokens and OpenAI API keys: reads each key's rate limits and lists the models it may use.".into();
        Ok(info)
    }

    fn offers(&self) -> Result<AccountOffer, ProviderError> {
        Ok(offer())
    }

    fn provides(&self, account: AccountRef) -> Result<Vec<String>, ProviderError> {
        provides_of(&offer(), &account, &[])
    }

    fn login(
        &self,
        request: LoginRequest,
        spawner: Object<dyn ProcessSpawner>,
        prompter: Object<dyn LoginPrompter>,
    ) -> Result<LoginOutcome, ProviderError> {
        drop((request, spawner, prompter));
        Err(unsupported(
            "this provider signs no one in: a key is stored as a secret and handed over with the account",
        ))
    }

    fn renew(
        &self,
        request: RenewRequest,
        spawner: Object<dyn ProcessSpawner>,
    ) -> Result<RenewReport, ProviderError> {
        drop(spawner);
        own(&request.account)?;
        Err(unsupported(
            "a key or token does not expire in a way that can be renewed, so there is nothing to do",
        ))
    }

    fn watch(
        &self,
        request: WatchRequest,
        spawner: Object<dyn ProcessSpawner>,
        keeper: Object<dyn AccountKeeper>,
    ) -> Result<Object<dyn AccountWatch>, ProviderError> {
        drop((spawner, keeper));
        own(&request.account)?;
        Err(unsupported(
            "this kind of account keeps its credential in no file that a program renews, so there is nothing to watch",
        ))
    }

    fn signed_in(&self, query: SignedInQuery) -> Result<SignedInCheck, ProviderError> {
        drop(query);
        Err(unsupported(
            "this provider offers no account of the program's own login",
        ))
    }

    fn usage(
        &self,
        query: AccountUsageQuery,
        spawner: Object<dyn ProcessSpawner>,
        keeper: Object<dyn AccountKeeper>,
    ) -> Result<AccountUsage, ProviderError> {
        // The rate limits are read over the network with the key: no program is started and no file read.
        drop((spawner, keeper));
        let report = match own(&query.account)? {
            Family::Claude => {
                let mut options = claude_usage::ReadOptions::new().timeout(self.timeout());
                if let Some(endpoint) = &self.settings.claude.usage_endpoint {
                    options = options.endpoint(endpoint.clone());
                }
                claude_usage::read_limits(&query.account, &options)?
            }
            Family::Codex => {
                let mut options = codex_usage::ReadOptions::new().timeout(self.timeout());
                if let Some(endpoint) = &self.settings.codex.usage_endpoint {
                    options = options.endpoint(endpoint.clone());
                }
                codex_usage::read_limits(&query.account, &options)?
            }
        };
        Ok(self.revised(AccountUsage::from_report(report)))
    }

    fn models(
        &self,
        query: AccountModelsQuery,
        spawner: Object<dyn ProcessSpawner>,
        keeper: Object<dyn AccountKeeper>,
    ) -> Result<ModelListing, ProviderError> {
        // A key keeps no file a program renews, so no keeper is ever told anything.
        drop(keeper);
        let family = own(&query.account)?;
        let spawner = Arc::new(spawner);
        match family {
            Family::Claude => self.models_of_claude(&query, spawner),
            Family::Codex => self.models_of_codex(&query, spawner),
        }
    }
}

/// The models Claude Code lists once started on `launch`, with no turn.
fn claude_listing(
    launch: &coqui_acp_claude::ClaudeLaunch,
    spawn: &ThroughSpawner,
    settings: coqui_acp_claude::ClaudeSettings,
) -> ModelListing {
    match coqui_acp_claude::ClaudeSession::start(launch, spawn, settings, |_| true) {
        Ok(session) => {
            let signed_out = session.signed_out();
            let listing = session.models().map_or_else(
                || {
                    if signed_out {
                        ModelListing::unknown(
                            "nobody is signed in to Claude Code, which lists its models once someone is",
                        )
                        .signed_out()
                    } else {
                        ModelListing::unavailable(UnknownKind::Failed, "Claude Code listed no model")
                    }
                },
                |models| {
                    ModelListing::of(
                        models
                            .into_iter()
                            .map(|model| {
                                let mut info = ModelInfo::new(model.id.clone());
                                info.name = Some(model.label());
                                info.description = model.description;
                                info.resolved = model.resolved;
                                info.version = model.version;
                                info.efforts = model.efforts;
                                info.is_default = model.id == "default";
                                info
                            })
                            .collect(),
                    )
                },
            );
            session.close();
            if signed_out && listing.known {
                listing.signed_out()
            } else {
                listing
            }
        }
        Err(error) => ModelListing::unavailable(
            match &error {
                coqui_acp_claude::Error::Spawn(why)
                    if why.kind() == std::io::ErrorKind::NotFound =>
                {
                    UnknownKind::NotInstalled
                }
                _ => UnknownKind::Failed,
            },
            format!("Claude Code could not be asked: {error}"),
        ),
    }
}

/// The models Codex lists once started on `launch`, with no thread.
fn codex_listing(
    launch: &coqui_acp_codex::CodexLaunch,
    spawn: &ThroughSpawner,
    settings: coqui_acp_codex::CodexSettings,
) -> ModelListing {
    match coqui_acp_codex::CodexSession::read_models(launch, spawn, settings) {
        Ok(coqui_acp_codex::ModelRead {
            models: Some(models),
            signed_out,
            ..
        }) => {
            let listing = ModelListing::of(
                models
                    .into_iter()
                    .map(|model| {
                        let mut info = ModelInfo::new(model.id);
                        info.name = Some(model.name);
                        info.description = model.description;
                        info.efforts = model.efforts;
                        info.default_effort = model.default_effort;
                        info.is_default = model.is_default;
                        info
                    })
                    .collect(),
            );
            if signed_out {
                listing.signed_out()
            } else {
                listing
            }
        }
        Ok(_) => ModelListing::unknown("Codex listed no model"),
        Err(error) => ModelListing::unavailable(
            match &error {
                coqui_acp_codex::Error::Spawn(why)
                    if why.kind() == std::io::ErrorKind::NotFound =>
                {
                    UnknownKind::NotInstalled
                }
                _ => UnknownKind::Failed,
            },
            format!("Codex could not be asked: {error}"),
        ),
    }
}
