//! Pool accounts as every Station sees them: who is using each, how much of its provider
//! quota is left, until when it is limited, and the tokens it spent per day.
//!
//! Accounts are shared by every Station, so choosing one is a single Registry write: the
//! claim reads the candidates' states, picks by the pool's strategy and records the claim
//! under the same lock (file Registry) or transaction (SQL Registry) that serializes every
//! other write. A claim names its Station and Mission and lapses unless its Station renews
//! it, so a Station that goes dark frees its accounts with its Run leases.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::limits::AccountLimits;
use super::store::{FileRegistry, invalid_data};
use crate::directorates::medical::usage::utc_day;
use crate::directorates::q::{AccountPool, PoolStrategy, pool_pick};
use crate::provider_settings::ChosenSettings;

/// One account of one pool.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(guatiao::Schema)]
pub struct AccountRef {
    /// The pool ID.
    pub pool: String,
    /// The account's name in the pool.
    pub account: String,
}

impl AccountRef {
    /// Account `account` of pool `pool`.
    pub fn new(pool: impl Into<String>, account: impl Into<String>) -> Self {
        Self {
            pool: pool.into(),
            account: account.into(),
        }
    }
}

impl fmt::Display for AccountRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.pool, self.account)
    }
}

/// A Run's hold on an account.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountClaim {
    /// The Station running the Run.
    pub station: String,
    /// The Mission the Run works for.
    pub mission: String,
    /// When the claim was made, as Unix seconds.
    pub since: f64,
    /// When the claim lapses unless its Station renews it, as Unix seconds.
    pub expires: f64,
    /// The Mission's Operation, when it has one: the board shows another Operation's claims
    /// only as a count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
}

/// How much of one provider quota window an account has used, as last reported.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaWindow {
    /// The window's name (`five_hour`, `weekly`, ...).
    pub name: String,
    /// Thousandths of the window used, when the provider says.
    pub used_permille: Option<u16>,
    /// When the window resets, as Unix seconds, when the provider says.
    pub resets_at: Option<f64>,
    /// The provider's status for the window (`allowed`, `allowed_warning`, `rejected`), when
    /// it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// The models the window covers, when the provider names them; empty for every model, or
    /// when it did not say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    /// When it was reported, as Unix seconds.
    pub observed_at: f64,
}

impl QuotaWindow {
    /// A report of window `name` observed at `observed_at`, with nothing else known.
    pub fn new(name: impl Into<String>, observed_at: f64) -> Self {
        Self {
            name: name.into(),
            used_permille: None,
            resets_at: None,
            status: None,
            models: Vec::new(),
            observed_at,
        }
    }

    /// Sets the models the window covers.
    #[must_use]
    pub fn models(mut self, models: Vec<String>) -> Self {
        self.models = models;
        self
    }

    /// Sets the thousandths used.
    #[must_use]
    pub fn used_permille(mut self, used: u16) -> Self {
        self.used_permille = Some(used.min(1000));
        self
    }

    /// Sets the reset time.
    #[must_use]
    pub fn resets_at(mut self, at: f64) -> Self {
        self.resets_at = Some(at);
        self
    }

    /// Sets the provider's status.
    #[must_use]
    pub fn status(mut self, status: impl Into<String>) -> Self {
        self.status = Some(status.into());
        self
    }

    /// The thousandths used at `now`: none once the window has reset, `unknown` when its
    /// provider reported none.
    pub fn use_at(&self, now: f64, unknown: u16) -> u16 {
        if self.resets_at.is_some_and(|reset| reset <= now) {
            return 0;
        }
        self.used_permille.unwrap_or(unknown)
    }
}

/// What a Station's configuration says about an account, for the board: never its secret.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountProfile {
    /// The AgentHandler the pool serves.
    pub handler: String,
    /// How the harness reads the credential (`claude-oauth-token`, ...), or the kind an account provider defines
    /// (`anthropic-api-key`, ...).
    pub kind: String,
    /// The account provider that keeps the kind, for a kind a provider defines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The kind's settings that name no credential, for a kind a provider defines: what the board shows of it.
    #[serde(default, skip_serializing_if = "ChosenSettings::is_empty")]
    pub settings: ChosenSettings,
    /// What using the kind weakens, as its provider says it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    /// The Operations that may draw from the pool.
    pub operations: Vec<String>,
    /// The account's priority.
    pub priority: i64,
    /// The most Runs that may use it at once.
    pub max_concurrent: Option<usize>,
    /// Labels shown with the account.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// Its login is kept sealed in the Registry: it has none to show until one is added.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sealed_login: bool,
}

impl AccountProfile {
    /// The profile of `account` of `pool`, open to `operations`.
    pub fn of(pool: &AccountPool, account: &str, operations: Vec<String>) -> Option<Self> {
        let account = pool.get(account)?;
        Some(Self {
            handler: pool.handler().to_owned(),
            kind: account.kind_id().to_owned(),
            provider: account
                .provided()
                .map(|provided| provided.provider_id().to_owned()),
            settings: ChosenSettings::new(),
            notices: Vec::new(),
            operations,
            priority: account.priority_value(),
            max_concurrent: account.concurrency(),
            labels: account.labels().clone(),
            sealed_login: account.keeps_login_files(),
        })
    }
}

/// The renewal lease of a login kept sealed in the Registry: who may renew it, until when.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenewalLease {
    /// The Station that holds it.
    pub station: String,
    /// When it lapses unless renewed, as Unix seconds.
    pub until: f64,
}

/// What every Station may know of a login kept sealed in the Registry: never the login.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginState {
    /// The Stations it is sealed to.
    pub stations: Vec<String>,
    /// The sealed value's revision when this was written.
    pub revision: u64,
    /// When the login ends, as Unix seconds, when its files say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<f64>,
    /// When a renewed copy last reached the Registry, or it was added, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewed_at: Option<f64>,
    /// When a renewal last ran and left it as it was, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<f64>,
    /// Who may renew it now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<RenewalLease>,
    /// Renewals that failed since the last that did not.
    #[serde(default)]
    pub failures: u32,
    /// No renewal before this, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_try: Option<f64>,
    /// When a person was last warned it may lapse with no way to renew it, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warned_at: Option<f64>,
    /// Why it can no longer be renewed without a person; `None` while it can. Its Runs go to
    /// the next account or route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_person: Option<String>,
    /// How the last renewal ended, in words that name no file content: `renewed`, `unchanged`
    /// or `failed: <why>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_result: Option<String>,
    /// When that renewal ended, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_attempt_at: Option<f64>,
    /// Changes a person asked for that only a Station holding the login can make, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<LoginRequest>,
}

/// What a person asked of a login that a Station holding it makes: sealing needs its key.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "action", rename_all = "snake_case")]
pub enum LoginRequestAction {
    /// Seal it to one more Station.
    AddStation {
        /// The Station.
        station: String,
    },
    /// Stop sealing it to a Station, dropping that Station's copy.
    RemoveStation {
        /// The Station.
        station: String,
    },
    /// Sign out at the provider with the account's `logout_command`, then forget the login.
    SignOutAndForget,
}

/// A change to a login waiting for a Station that holds it, and who asked.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginRequest {
    /// What is asked.
    #[serde(flatten)]
    pub action: LoginRequestAction,
    /// The person.
    pub by: String,
    /// When, as Unix seconds.
    pub at: f64,
}

/// A person's request that a Station holding an account read its usage now, and how a Station
/// answered. A request waits in the Registry because the gateway reaches no Station.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageRequest {
    /// Who asked.
    pub by: String,
    /// When, as Unix seconds.
    pub at: f64,
    /// When a Station answered, as Unix seconds; `None` while it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<f64>,
    /// How the answer went: `read`, `reading from <age> ago` or `not read: <why>`; never a
    /// credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

impl UsageRequest {
    /// A request made at `at` by `by` that no Station has answered.
    pub fn new(by: impl Into<String>, at: f64) -> Self {
        Self {
            by: by.into(),
            at,
            done_at: None,
            result: None,
        }
    }

    /// Whether no Station has answered it.
    pub fn waits(&self) -> bool {
        self.done_at.is_none()
    }
}

impl LoginState {
    /// Whether `station` may use it: it is sealed to that Station and no person is needed.
    pub fn usable_by(&self, station: &str) -> bool {
        self.needs_person.is_none() && self.stations.iter().any(|named| named == station)
    }

    /// Whether a lease on it is still good at `now`.
    pub fn leased_at(&self, now: f64) -> Option<&RenewalLease> {
        self.lease.as_ref().filter(|lease| lease.until > now)
    }
}

/// One account as the Registry holds it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountState {
    /// Which account.
    pub account: AccountRef,
    /// What each Station's configuration says about it, by Station ID: Stations with
    /// different rosters each keep their own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, AccountProfile>,
    /// The Runs using it now.
    #[serde(default)]
    pub active: Vec<AccountClaim>,
    /// The quota windows last reported, one per name.
    #[serde(default)]
    pub windows: Vec<QuotaWindow>,
    /// Until when its provider refuses work, as Unix seconds.
    pub limited_until: Option<f64>,
    /// When a Run last claimed it, as Unix seconds.
    pub last_used: Option<f64>,
    /// Tokens its Runs used per UTC day (`YYYY-MM-DD`), the last few days.
    #[serde(default)]
    pub daily_tokens: BTreeMap<String, u64>,
    /// Its login, when one is kept sealed in the Registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginState>,
    /// The last time a person asked for its usage to be read now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_request: Option<UsageRequest>,
}

impl AccountState {
    /// A state with nothing recorded.
    pub fn new(account: AccountRef) -> Self {
        Self {
            account,
            profiles: BTreeMap::new(),
            active: Vec::new(),
            windows: Vec::new(),
            limited_until: None,
            last_used: None,
            daily_tokens: BTreeMap::new(),
            login: None,
            usage_request: None,
        }
    }

    /// What the Stations say about it together: the first Station's settings, open to every
    /// Operation any Station names. `None` until one has declared it.
    pub fn profile(&self) -> Option<AccountProfile> {
        let mut merged = self.profiles.values().next()?.clone();
        let mut operations: Vec<String> = self
            .profiles
            .values()
            .flat_map(|profile| profile.operations.iter().cloned())
            .collect();
        operations.sort();
        operations.dedup();
        merged.operations = operations;
        Some(merged)
    }

    /// The claims still live at `now`.
    pub fn live_claims(&self, now: f64) -> impl Iterator<Item = &AccountClaim> {
        self.active.iter().filter(move |claim| claim.expires >= now)
    }

    /// Whether its provider refuses work at `now`.
    pub fn is_limited(&self, now: f64) -> bool {
        self.limited_until.is_some_and(|until| until > now)
    }

    /// The use of its most used window at `now` ([`QuotaWindow::use_at`]); `unknown` when
    /// none was reported.
    pub fn highest_use(&self, now: f64, unknown: u16) -> u16 {
        self.windows
            .iter()
            .map(|window| window.use_at(now, unknown))
            .max()
            .unwrap_or(unknown)
    }

    /// The use of its most used window that counts for `model` at `now`: a window that names
    /// other models only does not. With no model named, every window counts, as in
    /// [`AccountState::highest_use`].
    pub fn highest_use_for(&self, model: Option<&str>, now: f64, unknown: u16) -> u16 {
        self.windows
            .iter()
            .filter(|window| {
                window.models.is_empty()
                    || model.is_none_or(|model| window.models.iter().any(|named| named == model))
            })
            .map(|window| window.use_at(now, unknown))
            .max()
            .unwrap_or(unknown)
    }

    /// Tokens used on the UTC day containing `now`.
    pub fn tokens_on_day(&self, now: i64) -> u64 {
        self.daily_tokens
            .get(&utc_day(now))
            .copied()
            .unwrap_or_default()
    }
}

/// One account a claim may pick, with the settings its pool gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountCandidate {
    /// The account's name in the pool.
    pub account: String,
    /// Its priority; higher first.
    pub priority: i64,
    /// The most Runs that may use it at once.
    pub max_concurrent: Option<usize>,
    /// Its login is kept sealed in the Registry, so it has room only where that can be opened.
    pub sealed_login: bool,
}

/// A Run's request for one account of a pool.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountClaimRequest {
    pool: String,
    strategy: PoolStrategy,
    candidates: Vec<AccountCandidate>,
    prefer: Option<String>,
    station: String,
    mission: String,
    operation: Option<String>,
    ttl: Duration,
    in_use: bool,
    unknown_use: u16,
}

impl AccountClaimRequest {
    /// A claim on any account of `pool` for `station`'s Run of `mission`, balanced as
    /// the pool says, held for `ttl` unless renewed.
    pub fn new(
        pool: &AccountPool,
        station: impl Into<String>,
        mission: impl Into<String>,
        ttl: Duration,
    ) -> Self {
        Self {
            pool: pool.id().to_owned(),
            strategy: pool.balancing(),
            candidates: pool
                .accounts()
                .map(|account| AccountCandidate {
                    account: account.name().to_owned(),
                    priority: account.priority_value(),
                    max_concurrent: account.concurrency(),
                    sealed_login: account.keeps_login_files(),
                })
                .collect(),
            prefer: None,
            station: station.into(),
            mission: mission.into(),
            operation: None,
            ttl,
            in_use: false,
            unknown_use: crate::station::limits::AccountLimits::default().unknown_use_permille,
        }
    }

    /// Counts an account whose provider reported no use as `permille` thousandths used
    /// (default 500, the `station` record's `[accounts] unknown_use_permille`).
    #[must_use]
    pub fn unknown_use(mut self, permille: u16) -> Self {
        self.unknown_use = permille;
        self
    }

    /// Records the Mission's Operation on the claim.
    #[must_use]
    pub fn operation(mut self, operation: Option<String>) -> Self {
        self.operation = operation;
        self
    }

    /// Records a claim on the first candidate whatever its room: a harness already running
    /// on the account (a re-attached Run) is counted even past `max_concurrent` or a
    /// limit.
    #[must_use]
    pub fn in_use(mut self) -> Self {
        self.in_use = true;
        self
    }

    /// Takes `account` whenever it has room, before the strategy is consulted: a Run
    /// keeps the account its provider history lives with.
    #[must_use]
    pub fn prefer(mut self, account: impl Into<String>) -> Self {
        self.prefer = Some(account.into());
        self
    }

    /// Leaves `account` out.
    #[must_use]
    pub fn excluding(mut self, account: &str) -> Self {
        self.candidates
            .retain(|candidate| candidate.account != account);
        self
    }

    /// Considers `account` alone: a Run that cannot move to another account.
    #[must_use]
    pub fn only(mut self, account: &str) -> Self {
        self.candidates
            .retain(|candidate| candidate.account == account);
        self
    }

    /// The pool ID.
    pub fn pool(&self) -> &str {
        &self.pool
    }

    /// The accounts it may pick.
    pub fn candidates(&self) -> &[AccountCandidate] {
        &self.candidates
    }
}

/// Which account a pool's strategy picks among `candidates` at `now`, given their states:
/// [`PoolStrategy`] says how, after `prefer` when it has room. An account has room when it is
/// not limited and has fewer live claims than its `max_concurrent`; one whose provider
/// reported no use counts as `unknown_use` thousandths used. An account whose login is kept sealed
/// also needs a login that `station` may use.
pub fn choose_account<'a>(
    strategy: PoolStrategy,
    candidates: &'a [AccountCandidate],
    states: &BTreeMap<String, AccountState>,
    prefer: Option<&str>,
    now: f64,
    unknown_use: u16,
    station: &str,
) -> Option<&'a AccountCandidate> {
    // Ties go to the account named first, whatever order the candidates are listed in.
    let mut listed: Vec<&'a AccountCandidate> = candidates.iter().collect();
    listed.sort_by(|left, right| left.account.cmp(&right.account));
    let entries: Vec<pool_pick::Entry> = listed
        .iter()
        .map(|candidate| {
            let state = states.get(&candidate.account);
            pool_pick::Entry {
                priority: candidate.priority,
                max_concurrent: candidate.max_concurrent,
                active: state.map_or(0, |state| state.live_claims(now).count()),
                used_permille: Some(
                    state.map_or(unknown_use, |state| state.highest_use(now, unknown_use)),
                ),
                last_used: state.and_then(|state| state.last_used),
                unavailable: if state.is_some_and(|state| state.is_limited(now)) {
                    Some("limited")
                } else if candidate.sealed_login
                    && !state
                        .and_then(|state| state.login.as_ref())
                        .is_some_and(|login| login.usable_by(station))
                {
                    Some("its sealed login cannot be opened here")
                } else {
                    None
                },
            }
        })
        .collect();
    let prefer = prefer.and_then(|name| listed.iter().position(|each| each.account == name));
    pool_pick::pick(strategy, &entries, prefer, unknown_use).map(|at| listed[at])
}

/// Applies a claim to the candidates' `states`: drops lapsed claims and any earlier claim of
/// the same Run, then records the claim on the chosen account. Returns the chosen
/// account and the names of every state that changed.
pub(super) fn claim_in(
    states: &mut BTreeMap<String, AccountState>,
    request: &AccountClaimRequest,
    now: f64,
    limits: &AccountLimits,
) -> (Option<String>, Vec<String>) {
    let mut changed = Vec::new();
    for candidate in &request.candidates {
        let state = states.entry(candidate.account.clone()).or_insert_with(|| {
            AccountState::new(AccountRef::new(&request.pool, &candidate.account))
        });
        let before = state.active.len();
        state.active.retain(|claim| {
            claim.expires >= now
                && !(claim.station == request.station && claim.mission == request.mission)
        });
        if state.active.len() != before {
            changed.push(candidate.account.clone());
        }
    }
    let chosen = if request.in_use {
        request.candidates.first()
    } else {
        choose_account(
            request.strategy,
            &request.candidates,
            states,
            request.prefer.as_deref(),
            now,
            request.unknown_use,
            &request.station,
        )
    }
    .map(|candidate| candidate.account.clone());
    if let Some(name) = &chosen
        && let Some(state) = states.get_mut(name)
    {
        state.active.push(AccountClaim {
            station: request.station.clone(),
            mission: request.mission.clone(),
            since: now,
            expires: now + request.ttl.as_secs_f64(),
            operation: request.operation.clone(),
        });
        if !limits.claims.allows(state.active.len()) {
            state.active.remove(0);
        }
        state.last_used = Some(now);
        if !changed.contains(name) {
            changed.push(name.clone());
        }
    }
    (chosen, changed)
}

/// Applies a claim to every recorded account: [`claim_in`] on the request's pool, and the
/// Run's claims on any other account dropped, so a Mission holds one account at a time.
/// Returns the chosen account's state and every state that changed.
pub(super) fn claim_among(
    all: Vec<AccountState>,
    request: &AccountClaimRequest,
    now: f64,
    limits: &AccountLimits,
) -> (Option<AccountState>, Vec<AccountState>) {
    let mut pool = BTreeMap::new();
    let mut changed = Vec::new();
    for mut state in all {
        if state.account.pool == request.pool
            && request
                .candidates
                .iter()
                .any(|candidate| candidate.account == state.account.account)
        {
            pool.insert(state.account.account.clone(), state);
        } else if release_in(&mut state, &request.station, &request.mission) {
            changed.push(state);
        }
    }
    let (chosen, names) = claim_in(&mut pool, request, now, limits);
    changed.extend(names.iter().filter_map(|name| pool.get(name).cloned()));
    (chosen.and_then(|name| pool.remove(&name)), changed)
}

/// Drops `station`'s claims for `mission`; whether there were any.
pub(super) fn release_in(state: &mut AccountState, station: &str, mission: &str) -> bool {
    let before = state.active.len();
    state
        .active
        .retain(|claim| !(claim.station == station && claim.mission == mission));
    state.active.len() != before
}

/// Extends `station`'s claims for `missions` to `now + ttl`, drops its others made before
/// `now` (a claim made since the caller listed its Missions stays) and every lapsed one;
/// whether anything changed.
pub(super) fn renew_in(
    state: &mut AccountState,
    station: &str,
    missions: &[String],
    ttl: Duration,
    now: f64,
) -> bool {
    let before = state.active.clone();
    state.active.retain(|claim| {
        claim.expires >= now
            && (claim.station != station
                || claim.since >= now
                || missions.iter().any(|m| m == &claim.mission))
    });
    for claim in &mut state.active {
        if claim.station == station {
            claim.expires = now + ttl.as_secs_f64();
        }
    }
    state.active != before
}

/// Merges `reports` into `state`'s windows, replacing each window of the same name.
pub(super) fn report_in(state: &mut AccountState, reports: &[QuotaWindow], limits: &AccountLimits) {
    for report in reports {
        state.windows.retain(|window| window.name != report.name);
        state.windows.push(report.clone());
    }
    state
        .windows
        .sort_by(|left, right| left.name.cmp(&right.name));
    while !limits.windows.allows(state.windows.len()) {
        state.windows.remove(0);
    }
}

/// Adds `tokens` to the UTC day of `now`, keeping the last `limits.kept_days` days.
pub(super) fn add_tokens(state: &mut AccountState, tokens: u64, now: i64, limits: &AccountLimits) {
    let day = state.daily_tokens.entry(utc_day(now)).or_default();
    *day = day.saturating_add(tokens);
    while state.daily_tokens.len() > limits.kept_days as usize {
        state.daily_tokens.pop_first();
    }
}

/// Checks the names of an account before a path or row is made from them.
pub(super) fn validate_ref(account: &AccountRef) -> io::Result<()> {
    let valid = |value: &str| {
        let mut bytes = value.bytes();
        value.len() <= 64
            && bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_alphanumeric())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    };
    if valid(&account.pool) && valid(&account.account) {
        Ok(())
    } else {
        Err(invalid_data(format!("invalid pool account {account}")))
    }
}

/// Pool accounts: their claims, quota and daily tokens.
pub trait AccountStore {
    /// Records what `station`'s configuration says about an account, replacing only that
    /// Station's profile and keeping what Runs recorded.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid name or when the Registry cannot be written.
    fn declare_account(
        &self,
        account: &AccountRef,
        station: &str,
        profile: &AccountProfile,
    ) -> io::Result<()>;

    /// Drops `station`'s profile of an account its configuration no longer declares, keeping
    /// other Stations' profiles and what Runs recorded.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid name or when the Registry cannot be written.
    fn withdraw_account(&self, account: &AccountRef, station: &str) -> io::Result<()>;

    /// Picks an account of the request's pool and records the claim, in one write; the
    /// Run's claims on any other account are dropped in the same write. `None` when no
    /// account has room: each is limited or at its `max_concurrent`.
    ///
    /// # Errors
    ///
    /// Returns an error when the Registry cannot be read or written.
    fn claim_account(
        &self,
        request: &AccountClaimRequest,
        now: f64,
    ) -> io::Result<Option<AccountState>>;

    /// Drops `station`'s claims for `mission`, once its Run ends, is fenced out or fails;
    /// whether there were any.
    ///
    /// # Errors
    ///
    /// Returns an error when the Registry cannot be written.
    fn release_account(&self, station: &str, mission: &str) -> io::Result<bool>;

    /// Extends `station`'s claims for the Missions it still runs and drops its others.
    ///
    /// # Errors
    ///
    /// Returns an error when the Registry cannot be written.
    fn renew_account_claims(
        &self,
        station: &str,
        missions: &[String],
        ttl: Duration,
        now: f64,
    ) -> io::Result<()>;

    /// Records quota windows a provider reported for an account.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid name or when the Registry cannot be written.
    fn report_quota(&self, account: &AccountRef, windows: &[QuotaWindow]) -> io::Result<()>;

    /// Marks an account limited until `until` (Unix seconds); a later limit already recorded
    /// is kept.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid name or when the Registry cannot be written.
    fn limit_account(&self, account: &AccountRef, until: f64) -> io::Result<()>;

    /// Lifts an account's limit; whether it had one.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid name or when the Registry cannot be written.
    fn clear_account_limit(&self, account: &AccountRef) -> io::Result<bool>;

    /// Adds `tokens` to an account's count for the UTC day of `now` (Unix seconds).
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid name or when the Registry cannot be written.
    fn record_account_usage(&self, account: &AccountRef, tokens: u64, now: i64) -> io::Result<()>;

    /// Every account recorded, by pool and name.
    ///
    /// # Errors
    ///
    /// Returns an error when a record cannot be read.
    fn accounts(&self) -> io::Result<Vec<AccountState>>;

    /// Changes an account's login state in one write and returns what it holds afterwards.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid name or when the Registry cannot be written.
    fn change_login(
        &self,
        account: &AccountRef,
        change: &mut dyn FnMut(&mut Option<LoginState>),
    ) -> io::Result<Option<LoginState>>;

    /// Changes the request for an account's usage to be read in one write and returns what it
    /// holds afterwards.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid name or when the Registry cannot be written.
    fn change_usage_request(
        &self,
        account: &AccountRef,
        change: &mut dyn FnMut(&mut Option<UsageRequest>),
    ) -> io::Result<Option<UsageRequest>>;
}

impl FileRegistry {
    fn accounts_dir(&self) -> PathBuf {
        self.root.join("accounts")
    }

    fn account_path(&self, account: &AccountRef) -> PathBuf {
        self.accounts_dir()
            .join(&account.pool)
            .join(format!("{}.json", account.account))
    }

    fn read_account(&self, account: &AccountRef) -> io::Result<AccountState> {
        let bytes = match fs::read(self.account_path(account)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(AccountState::new(account.clone()));
            }
            Err(error) => return Err(error),
        };
        parse_state(&bytes, &self.current_limits().accounts)
    }

    fn write_account(&self, state: &AccountState) -> io::Result<()> {
        self.write_atomic(
            &self.account_path(&state.account),
            &state_bytes(state, &self.current_limits().accounts)?,
        )
    }

    /// Reads, changes and writes one account under the Registry lock.
    fn update_account(
        &self,
        account: &AccountRef,
        change: impl FnOnce(&mut AccountState),
    ) -> io::Result<()> {
        validate_ref(account)?;
        let _lock = self.lock()?;
        let mut state = self.read_account(account)?;
        change(&mut state);
        self.write_account(&state)
    }
}

/// A stored account, refused past the size limit.
pub(super) fn parse_state(bytes: &[u8], limits: &AccountLimits) -> io::Result<AccountState> {
    if !limits.record_bytes.allows(bytes.len()) {
        return Err(invalid_data("account record exceeds the size limit"));
    }
    serde_json::from_slice(bytes)
        .map_err(|error| invalid_data(format!("invalid account record: {error}")))
}

/// An account as stored, refused past the size limit.
pub(super) fn state_bytes(state: &AccountState, limits: &AccountLimits) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(state).map_err(io::Error::other)?;
    if !limits.record_bytes.allows(bytes.len()) {
        return Err(invalid_data("account record exceeds the size limit"));
    }
    Ok(bytes)
}

impl AccountStore for FileRegistry {
    fn declare_account(
        &self,
        account: &AccountRef,
        station: &str,
        profile: &AccountProfile,
    ) -> io::Result<()> {
        self.update_account(account, |state| {
            state.profiles.insert(station.to_owned(), profile.clone());
        })
    }

    fn withdraw_account(&self, account: &AccountRef, station: &str) -> io::Result<()> {
        self.update_account(account, |state| {
            state.profiles.remove(station);
        })
    }

    fn claim_account(
        &self,
        request: &AccountClaimRequest,
        now: f64,
    ) -> io::Result<Option<AccountState>> {
        for candidate in &request.candidates {
            validate_ref(&AccountRef::new(&request.pool, &candidate.account))?;
        }
        let _lock = self.lock()?;
        let (chosen, changed) = claim_among(
            self.accounts()?,
            request,
            now,
            &self.current_limits().accounts,
        );
        for state in &changed {
            self.write_account(state)?;
        }
        Ok(chosen)
    }

    fn release_account(&self, station: &str, mission: &str) -> io::Result<bool> {
        let _lock = self.lock()?;
        let mut released = false;
        for mut state in self.accounts()? {
            if release_in(&mut state, station, mission) {
                self.write_account(&state)?;
                released = true;
            }
        }
        Ok(released)
    }

    fn renew_account_claims(
        &self,
        station: &str,
        missions: &[String],
        ttl: Duration,
        now: f64,
    ) -> io::Result<()> {
        let _lock = self.lock()?;
        for mut state in self.accounts()? {
            if renew_in(&mut state, station, missions, ttl, now) {
                self.write_account(&state)?;
            }
        }
        Ok(())
    }

    fn report_quota(&self, account: &AccountRef, windows: &[QuotaWindow]) -> io::Result<()> {
        self.update_account(account, |state| {
            report_in(state, windows, &self.current_limits().accounts)
        })
    }

    fn limit_account(&self, account: &AccountRef, until: f64) -> io::Result<()> {
        self.update_account(account, |state| {
            state.limited_until = Some(state.limited_until.map_or(until, |own| own.max(until)));
        })
    }

    fn clear_account_limit(&self, account: &AccountRef) -> io::Result<bool> {
        let mut cleared = false;
        self.update_account(account, |state| {
            cleared = state.limited_until.take().is_some();
        })?;
        Ok(cleared)
    }

    fn record_account_usage(&self, account: &AccountRef, tokens: u64, now: i64) -> io::Result<()> {
        self.update_account(account, |state| {
            add_tokens(state, tokens, now, &self.current_limits().accounts)
        })
    }

    fn accounts(&self) -> io::Result<Vec<AccountState>> {
        let pools = match fs::read_dir(self.accounts_dir()) {
            Ok(pools) => pools,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut states = Vec::new();
        for pool in pools {
            let pool = pool?.path();
            if !pool.is_dir() {
                continue;
            }
            for entry in fs::read_dir(&pool)? {
                let path = entry?.path();
                if path
                    .extension()
                    .is_some_and(|extension| extension == "json")
                {
                    states.push(parse_state(
                        &fs::read(&path)?,
                        &self.current_limits().accounts,
                    )?);
                }
            }
        }
        states.sort_by(|left, right| left.account.cmp(&right.account));
        Ok(states)
    }

    fn change_login(
        &self,
        account: &AccountRef,
        change: &mut dyn FnMut(&mut Option<LoginState>),
    ) -> io::Result<Option<LoginState>> {
        let mut after = None;
        self.update_account(account, |state| {
            change(&mut state.login);
            after = state.login.clone();
        })?;
        Ok(after)
    }

    fn change_usage_request(
        &self,
        account: &AccountRef,
        change: &mut dyn FnMut(&mut Option<UsageRequest>),
    ) -> io::Result<Option<UsageRequest>> {
        let mut after = None;
        self.update_account(account, |state| {
            change(&mut state.usage_request);
            after = state.usage_request.clone();
        })?;
        Ok(after)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use super::*;
    use crate::directorates::q::{Account, AccountKind};
    use crate::directorates::registry::backend::*;
    use crate::directorates::registry::suite::{Store, backend_tests};

    const NOW: f64 = 1_790_000_000.0;
    const TTL: Duration = Duration::from_secs(60);

    fn pool(strategy: PoolStrategy, accounts: &[(&str, i64, Option<usize>)]) -> AccountPool {
        let mut pool = AccountPool::new("team", "claude").strategy(strategy);
        for (name, priority, limit) in accounts {
            let mut account =
                Account::new(*name, AccountKind::ClaudeOauthToken).priority(*priority);
            if let Some(limit) = limit {
                account = account.max_concurrent(*limit);
            }
            pool = pool.account(account);
        }
        pool
    }

    fn claim(
        registry: &dyn RegistryBackend,
        pool: &AccountPool,
        station: &str,
        mission: &str,
        now: f64,
    ) -> Option<String> {
        registry
            .claim_account(&AccountClaimRequest::new(pool, station, mission, TTL), now)
            .unwrap()
            .map(|state| state.account.account)
    }

    fn state(registry: &dyn RegistryBackend, name: &str) -> AccountState {
        registry
            .accounts()
            .unwrap()
            .into_iter()
            .find(|state| state.account.account == name)
            .unwrap()
    }

    backend_tests!(
        concurrent_stations_claiming_a_pool_of_one_get_one_winner,
        a_limited_account_is_skipped_until_its_reset,
        headroom_prefers_the_least_used_then_the_least_busy_account,
        round_robin_and_priority_pick_as_they_say,
        a_run_keeps_its_preferred_account_while_it_has_room,
        claims_are_released_on_run_end_and_lapse_with_a_dark_station,
        quota_reports_and_usage_are_kept_per_account,
        a_claim_in_another_pool_frees_the_missions_earlier_account,
        stations_with_different_rosters_keep_their_own_profiles,
        two_stations_never_both_take_the_last_place_on_a_route,
        a_routes_own_account_is_limited_for_every_station,
        a_usage_request_waits_until_answered_and_an_answered_one_is_replaced,
    );

    fn a_usage_request_waits_until_answered_and_an_answered_one_is_replaced(store: &dyn Store) {
        use crate::directorates::q::usage_standing::{answer, request};
        let registry = store.handle();
        let account = AccountRef::new("team", "a");
        let asked = request(registry.as_ref(), &account, "ana", NOW).unwrap();
        assert!(asked.waits());
        assert_eq!(
            request(registry.as_ref(), &account, "bo", NOW + 5.0).unwrap(),
            asked,
            "a request nobody answered is kept, so a burst of asks is one"
        );
        // An answer to a request that is not the waiting one changes nothing.
        answer(registry.as_ref(), &account, NOW - 1.0, NOW + 6.0, "read").unwrap();
        assert!(state(registry.as_ref(), "a").usage_request.unwrap().waits());
        answer(
            registry.as_ref(),
            &account,
            NOW,
            NOW + 7.0,
            "read\nin two lines",
        )
        .unwrap();
        let held = state(registry.as_ref(), "a").usage_request.unwrap();
        assert!(!held.waits());
        assert_eq!(held.done_at, Some(NOW + 7.0));
        assert_eq!(held.result.as_deref(), Some("readin two lines"));
        // A quota report keeps it; a new ask after an answer is a new request.
        registry
            .report_quota(&account, &[QuotaWindow::new("five_hour", NOW + 8.0)])
            .unwrap();
        assert!(!state(registry.as_ref(), "a").usage_request.unwrap().waits());
        let next = request(registry.as_ref(), &account, "bo", NOW + 30.0).unwrap();
        assert!(next.waits());
        assert_eq!((next.by.as_str(), next.at), ("bo", NOW + 30.0));
        assert_eq!(next.result, None);
    }

    /// One Station claims first; the other, which read the same room, gets nothing and takes the
    /// next route instead.
    fn two_stations_never_both_take_the_last_place_on_a_route(store: &dyn Store) {
        let first = store.handle();
        let second = store.handle();
        let gateway = pool(PoolStrategy::Headroom, &[("a", 0, Some(1))]);
        let other = AccountPool::new("other", "claude")
            .account(Account::new("b", AccountKind::HarnessLogin).max_concurrent(1));
        assert!(claim(first.as_ref(), &gateway, "s1", "m1", NOW).is_some());
        assert!(
            claim(second.as_ref(), &gateway, "s2", "m2", NOW).is_none(),
            "the last place went once"
        );
        assert!(
            claim(second.as_ref(), &other, "s2", "m2", NOW).is_some(),
            "the next route has room"
        );
        assert!(claim(first.as_ref(), &other, "s1", "m3", NOW).is_none());
    }

    /// A limit one Station saw on a route with no pool holds on another until it resets, and the
    /// row is an account like any other: it counts Runs and when it was last used.
    fn a_routes_own_account_is_limited_for_every_station(store: &dyn Store) {
        let first = store.handle();
        let second = store.handle();
        let route = AccountPool::new("route-0123456789abcdef", "acp")
            .account(Account::new("login", AccountKind::HarnessLogin));
        let reference = AccountRef::new("route-0123456789abcdef", "login");
        assert!(claim(first.as_ref(), &route, "s1", "assistant--a", NOW).is_some());
        first.limit_account(&reference, NOW + 100.0).unwrap();
        assert!(first.release_account("s1", "assistant--a").unwrap());
        assert!(claim(second.as_ref(), &route, "s2", "assistant--b", NOW).is_none());
        assert!(claim(second.as_ref(), &route, "s2", "assistant--b", NOW + 101.0).is_some());
        let row = second
            .accounts()
            .unwrap()
            .into_iter()
            .find(|row| row.account == reference)
            .unwrap();
        assert_eq!(row.last_used, Some(NOW + 101.0));
        assert_eq!(row.live_claims(NOW + 101.0).count(), 1);
    }

    fn a_claim_in_another_pool_frees_the_missions_earlier_account(store: &dyn Store) {
        let registry = store.handle();
        let first = pool(PoolStrategy::Headroom, &[("a", 0, None)]);
        let second = AccountPool::new("other", "claude")
            .account(Account::new("b", AccountKind::ClaudeOauthToken));
        assert!(claim(registry.as_ref(), &first, "s", "m1", NOW).is_some());
        assert!(claim(registry.as_ref(), &second, "s", "m1", NOW).is_some());
        assert!(
            state(registry.as_ref(), "a").active.is_empty(),
            "a Mission holds one account at a time"
        );
        assert_eq!(state(registry.as_ref(), "b").active.len(), 1);
    }

    fn stations_with_different_rosters_keep_their_own_profiles(store: &dyn Store) {
        let registry = store.handle();
        let account = AccountRef::new("team", "a");
        let pool = pool(PoolStrategy::Headroom, &[("a", 0, None)]);
        for (station, operations) in [("s1", vec!["G"]), ("s2", vec!["L"]), ("s1", vec!["G", "H"])]
        {
            let profile = AccountProfile::of(
                &pool,
                "a",
                operations.into_iter().map(str::to_owned).collect(),
            )
            .unwrap();
            registry
                .declare_account(&account, station, &profile)
                .unwrap();
        }
        let a = state(registry.as_ref(), "a");
        assert_eq!(
            a.profiles.len(),
            2,
            "one per Station; a Station replaces its own"
        );
        assert_eq!(a.profile().unwrap().operations, ["G", "H", "L"]);

        registry.withdraw_account(&account, "s1").unwrap();
        let a = state(registry.as_ref(), "a");
        assert_eq!(
            a.profiles.keys().collect::<Vec<_>>(),
            ["s2"],
            "a Station withdraws only its own profile"
        );
        assert_eq!(a.profile().unwrap().operations, ["L"]);
        registry.withdraw_account(&account, "s2").unwrap();
        assert!(state(registry.as_ref(), "a").profile().is_none());
    }

    fn concurrent_stations_claiming_a_pool_of_one_get_one_winner(store: &dyn Store) {
        let pool = Arc::new(pool(PoolStrategy::Headroom, &[("only", 0, Some(1))]));
        for round in 0..10 {
            let stations = 6;
            let barrier = Arc::new(Barrier::new(stations));
            let winners: Vec<_> = (0..stations)
                .map(|index| {
                    let (registry, pool, barrier) = (store.handle(), pool.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        barrier.wait();
                        claim(
                            registry.as_ref(),
                            &pool,
                            &format!("station-{index}"),
                            &format!("mission-{round}-{index}"),
                            NOW + f64::from(round),
                        )
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(|handle| handle.join().unwrap())
                .collect();
            assert_eq!(winners, ["only"], "round {round}: one winner");
            let registry = store.handle();
            assert_eq!(state(registry.as_ref(), "only").live_claims(NOW).count(), 1);
            let holder = state(registry.as_ref(), "only").active[0].clone();
            assert!(
                registry
                    .release_account(&holder.station, &holder.mission)
                    .unwrap()
            );
        }
    }

    fn a_limited_account_is_skipped_until_its_reset(store: &dyn Store) {
        let registry = store.handle();
        let pool = pool(PoolStrategy::Headroom, &[("a", 0, None), ("b", 0, None)]);
        registry
            .limit_account(&AccountRef::new("team", "a"), NOW + 3_600.0)
            .unwrap();
        registry
            .limit_account(&AccountRef::new("team", "a"), NOW + 60.0)
            .unwrap();
        assert_eq!(
            state(registry.as_ref(), "a").limited_until,
            Some(NOW + 3_600.0)
        );
        for index in 0..3 {
            assert_eq!(
                claim(registry.as_ref(), &pool, "s", &format!("m{index}"), NOW).as_deref(),
                Some("b")
            );
        }
        let request = AccountClaimRequest::new(&pool, "s", "m9", TTL).excluding("b");
        assert!(registry.claim_account(&request, NOW).unwrap().is_none());
        assert_eq!(
            registry
                .claim_account(&request, NOW + 3_600.0)
                .unwrap()
                .map(|state| state.account.account)
                .as_deref(),
            Some("a"),
            "used again after its reset"
        );
    }

    fn headroom_prefers_the_least_used_then_the_least_busy_account(store: &dyn Store) {
        let registry = store.handle();
        let pool = pool(
            PoolStrategy::Headroom,
            &[("a", 0, None), ("b", 0, None), ("c", 0, None)],
        );
        let report = |name: &str, used: u16| {
            registry
                .report_quota(
                    &AccountRef::new("team", name),
                    &[QuotaWindow::new("five_hour", NOW).used_permille(used)],
                )
                .unwrap();
        };
        report("a", 800);
        report("b", 200);
        // c has reported nothing, so it counts as half used.
        assert_eq!(
            claim(registry.as_ref(), &pool, "s", "m1", NOW).as_deref(),
            Some("b")
        );
        report("b", 600);
        assert_eq!(
            claim(registry.as_ref(), &pool, "s", "m2", NOW).as_deref(),
            Some("c")
        );
        report("c", 600);
        // b and c are equally used; b's Run has ended and c's has not.
        assert!(registry.release_account("s", "m1").unwrap());
        assert_eq!(
            claim(registry.as_ref(), &pool, "s", "m3", NOW).as_deref(),
            Some("b")
        );
        // A window that has reset counts as unused.
        registry
            .report_quota(
                &AccountRef::new("team", "a"),
                &[QuotaWindow::new("five_hour", NOW)
                    .used_permille(900)
                    .resets_at(NOW + 10.0)],
            )
            .unwrap();
        assert_eq!(
            claim(registry.as_ref(), &pool, "s", "m4", NOW + 11.0).as_deref(),
            Some("a")
        );
    }

    fn round_robin_and_priority_pick_as_they_say(store: &dyn Store) {
        let registry = store.handle();
        let accounts = [("a", 1, None), ("b", 5, Some(1)), ("c", 3, None)];
        let rotating = pool(PoolStrategy::RoundRobin, &accounts);
        let picks: Vec<_> = (0..4)
            .map(|index| {
                claim(
                    registry.as_ref(),
                    &rotating,
                    "s",
                    &format!("r{index}"),
                    NOW + f64::from(index),
                )
                .unwrap()
            })
            .collect();
        assert_eq!(picks, ["a", "b", "c", "a"], "b is full after its one Run");

        let ranked = AccountPool::new("ranked", "claude")
            .strategy(PoolStrategy::Priority)
            .account(Account::new("a", AccountKind::ClaudeOauthToken).priority(1))
            .account(
                Account::new("b", AccountKind::ClaudeOauthToken)
                    .priority(5)
                    .max_concurrent(1),
            )
            .account(Account::new("c", AccountKind::ClaudeOauthToken).priority(3));
        assert_eq!(
            claim(registry.as_ref(), &ranked, "s", "p1", NOW).as_deref(),
            Some("b")
        );
        assert_eq!(
            claim(registry.as_ref(), &ranked, "s", "p2", NOW).as_deref(),
            Some("c")
        );
    }

    fn a_run_keeps_its_preferred_account_while_it_has_room(store: &dyn Store) {
        let registry = store.handle();
        let pool = pool(PoolStrategy::Headroom, &[("a", 0, None), ("b", 0, Some(1))]);
        registry
            .report_quota(
                &AccountRef::new("team", "b"),
                &[QuotaWindow::new("five_hour", NOW).used_permille(900)],
            )
            .unwrap();
        let request = AccountClaimRequest::new(&pool, "s", "m1", TTL).prefer("b");
        let chosen = registry.claim_account(&request, NOW).unwrap().unwrap();
        assert_eq!(chosen.account.account, "b");
        // Claiming again for the same Run replaces its claim rather than adding one.
        let again = registry
            .claim_account(&request, NOW + 1.0)
            .unwrap()
            .unwrap();
        assert_eq!(again.account.account, "b");
        assert_eq!(again.live_claims(NOW).count(), 1);
        // Full for another Run, so the preference gives way.
        let other = AccountClaimRequest::new(&pool, "s", "m2", TTL).prefer("b");
        assert_eq!(
            registry
                .claim_account(&other, NOW)
                .unwrap()
                .unwrap()
                .account
                .account,
            "a"
        );
    }

    fn claims_are_released_on_run_end_and_lapse_with_a_dark_station(store: &dyn Store) {
        let registry = store.handle();
        let pool = pool(PoolStrategy::Headroom, &[("only", 0, Some(1))]);
        assert!(claim(registry.as_ref(), &pool, "dark", "m1", NOW).is_some());
        assert!(claim(registry.as_ref(), &pool, "live", "m2", NOW).is_none());
        // The live Station renews its own (it has none here); the dark one renews nothing.
        registry
            .renew_account_claims("live", &["m2".to_owned()], TTL, NOW + 30.0)
            .unwrap();
        assert!(
            claim(registry.as_ref(), &pool, "live", "m2", NOW + 30.0).is_none(),
            "still held"
        );
        assert_eq!(
            claim(registry.as_ref(), &pool, "live", "m2", NOW + 61.0).as_deref(),
            Some("only"),
            "a dark Station's claim lapses with its lease"
        );
        // Renewal keeps the claims of Missions the Station still runs and drops the rest.
        registry
            .renew_account_claims("live", &["m2".to_owned()], TTL, NOW + 100.0)
            .unwrap();
        assert!(claim(registry.as_ref(), &pool, "x", "m3", NOW + 150.0).is_none());
        registry
            .renew_account_claims("live", &[], TTL, NOW + 150.0)
            .unwrap();
        assert!(
            state(registry.as_ref(), "only").active.is_empty(),
            "fenced out"
        );
        assert!(claim(registry.as_ref(), &pool, "x", "m3", NOW + 150.0).is_some());
        assert!(registry.release_account("x", "m3").unwrap());
        assert!(!registry.release_account("x", "m3").unwrap());
        assert!(state(registry.as_ref(), "only").active.is_empty());
    }

    fn quota_reports_and_usage_are_kept_per_account(store: &dyn Store) {
        let registry = store.handle();
        let account = AccountRef::new("team", "a");
        let profile = AccountProfile {
            handler: "claude".to_owned(),
            kind: "claude-oauth-token".to_owned(),
            provider: None,
            settings: crate::provider_settings::ChosenSettings::new(),
            notices: Vec::new(),
            operations: vec!["G".to_owned()],
            priority: 1,
            max_concurrent: Some(2),
            labels: BTreeMap::new(),
            sealed_login: false,
        };
        registry
            .report_quota(
                &account,
                &[
                    QuotaWindow::new("five_hour", NOW).used_permille(100),
                    QuotaWindow::new("weekly", NOW).used_permille(300),
                ],
            )
            .unwrap();
        registry
            .report_quota(
                &account,
                &[QuotaWindow::new("five_hour", NOW + 5.0)
                    .used_permille(400)
                    .status("allowed_warning")],
            )
            .unwrap();
        registry
            .declare_account(&account, "station-a", &profile)
            .unwrap();
        let day = NOW as i64;
        registry.record_account_usage(&account, 1_000, day).unwrap();
        registry.record_account_usage(&account, 500, day).unwrap();
        registry
            .record_account_usage(&AccountRef::new("team", "b"), 7, day)
            .unwrap();
        let a = state(registry.as_ref(), "a");
        assert_eq!(
            a.profile().as_ref(),
            Some(&profile),
            "declaring keeps the rest"
        );
        assert_eq!(a.windows.len(), 2);
        assert_eq!(a.highest_use(NOW, 500), 400);
        assert_eq!(a.windows[0].status.as_deref(), Some("allowed_warning"));
        assert_eq!(a.tokens_on_day(day), 1_500);
        assert_eq!(a.tokens_on_day(day + 86_400), 0);
        assert_eq!(state(registry.as_ref(), "b").tokens_on_day(day), 7);
        assert!(
            registry
                .limit_account(&AccountRef::new("bad name", "a"), NOW)
                .is_err()
        );
    }
}
