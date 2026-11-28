// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ai6-secret-bitwarden`: the `bitwarden` secret provider. A secret is a field of one item of a
//! Bitwarden or Vaultwarden vault, read through the `bw` command line, which decrypts on this
//! host: the server only ever holds the encrypted vault. Credentials reach `bw` in its
//! environment, never in an argument. Calls block; the host calls them off its async runtime.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

ai6::guatiao::providers!(Bitwarden);

mod proc;

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai6::directorates::q::secret_kind::{SecretAsk, SecretProvider, SecretRead};
use ai6::guatiao::library::ProviderError;
use ai6::guatiao::{Alloc, FromValue, Schema, Secret, Status, ToValue, Value};
use serde::Deserialize;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

/// The provider ID a `[secret_provider.<name>]` instance or a secret names.
pub const PROVIDER_ID: &str = "bitwarden";

/// One instance's settings, from `[secret_provider.<name>]`.
///
/// A credential is a secret reference the Station reads when it builds the instance; the
/// provider holds the value in memory only.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::ai6::guatiao, deny_unknown_fields)]
pub struct BitwardenConfig {
    /// The `bw` program, found on the `PATH` when not a path. Default `bw`.
    #[schema(title = "Bitwarden CLI")]
    #[map(default = "bw".to_owned())]
    pub program: String,
    /// The server, such as a Vaultwarden's address; `https`. The CLI's own choice (Bitwarden's
    /// cloud, or what it was last pointed at) when unset.
    #[schema(title = "Server")]
    pub server: Option<String>,
    /// Accept an `http` server address. Reported as a weakening: the vault is encrypted, but
    /// the API key and the master password's proof cross in the clear. Default off.
    #[schema(title = "Allow an unencrypted server address")]
    #[map(default = false)]
    pub allow_http: bool,
    /// The directory the CLI keeps its state in (`BITWARDENCLI_APPDATA_DIR`). Set a directory of
    /// its own, so this provider never logs out or locks a CLI a person uses; the CLI's own
    /// directory when unset.
    #[schema(title = "CLI state directory")]
    pub data_dir: Option<PathBuf>,
    /// A session key of an unlocked vault (`bw unlock --raw`), a secret reference. Set this or
    /// `password`.
    #[schema(title = "Session key", sensitive)]
    pub session: Option<Secret<String>>,
    /// The master password the provider unlocks the vault with, a secret reference. Set this or
    /// `session`.
    #[schema(title = "Master password", sensitive)]
    pub password: Option<Secret<String>>,
    /// The API key's `client_id` (`user.<uuid>`), to log the CLI in when it is not. Needs
    /// `client_secret`.
    #[schema(title = "API key's client ID")]
    pub client_id: Option<String>,
    /// The API key's `client_secret`, a secret reference. Needs `client_id`.
    #[schema(title = "API key's client secret", sensitive)]
    pub client_secret: Option<Secret<String>>,
    /// Seconds one call to `bw` may take; a call past it is stopped. Default 60.
    #[schema(title = "A call may take", format = "seconds")]
    #[map(default = 60)]
    pub timeout_secs: u64,
}

impl Default for BitwardenConfig {
    fn default() -> Self {
        Self {
            program: "bw".to_owned(),
            server: None,
            allow_http: false,
            data_dir: None,
            session: None,
            password: None,
            client_id: None,
            client_secret: None,
            timeout_secs: 60,
        }
    }
}

/// What one secret names besides `key` (the item's name or ID).
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(crate = ::ai6::guatiao, deny_unknown_fields)]
pub struct BitwardenFields {
    /// What to read of the item: `password`, `username`, `notes`, `uri` (the first), `totp` (the
    /// seed), or `custom:NAME` for a custom field. Default `password`.
    #[schema(title = "Field")]
    pub field: Option<String>,
}

/// One call of `bw`: its arguments (never a secret) and the variables it runs with.
pub struct Call {
    /// The arguments after the program name.
    pub args: Vec<String>,
    /// The variables set for this call, among them every credential it needs.
    pub env: Vec<(String, Zeroizing<String>)>,
}

impl fmt::Debug for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Call")
            .field("args", &self.args)
            .field(
                "env",
                &self.env.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// What `bw` left.
pub struct Outcome {
    /// Whether it exited with success.
    pub ok: bool,
    /// What it wrote to standard output.
    pub stdout: Zeroizing<Vec<u8>>,
    /// What it wrote to standard error. Read to tell failures apart, never shown.
    pub stderr: Zeroizing<Vec<u8>>,
}

/// Why `bw` could not be run to its end. The text holds no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunError(pub String);

/// Runs the `bw` program: what the provider needs of the Bitwarden CLI.
pub trait Runner: Send + Sync {
    /// Runs one call.
    ///
    /// # Errors
    ///
    /// The program could not be started or ran past its deadline.
    fn run(&self, call: &Call) -> Result<Outcome, RunError>;
}

/// How the provider gets a session key.
enum Auth {
    /// The instance holds one.
    Session(Secret<String>),
    /// Unlock the vault, logging in first with an API key when the CLI is not logged in.
    Unlock {
        password: Secret<String>,
        api_key: Option<(String, Secret<String>)>,
    },
}

/// Reads fields of a Bitwarden vault's items through the `bw` command line.
#[derive(ai6::guatiao::Provider)]
#[provider(
    SecretProvider,
    id = "bitwarden",
    name = "Bitwarden",
    config = BitwardenConfig,
    crate = ::ai6::guatiao
)]
pub struct Bitwarden {
    runner: Arc<dyn Runner>,
    server: Option<String>,
    data_dir: Option<PathBuf>,
    auth: Auth,
    /// The session an unlock gave, and whether the server was checked.
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    session: Option<Zeroizing<String>>,
    server_checked: bool,
}

impl fmt::Debug for Bitwarden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bitwarden")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl Bitwarden {
    /// A provider that runs the real `bw`.
    ///
    /// # Errors
    ///
    /// A message for a setting that cannot work.
    pub fn new(config: BitwardenConfig) -> Result<Self, String> {
        let runner = Arc::new(proc::Cli {
            program: config.program.clone(),
            timeout: Duration::from_secs(config.timeout_secs),
        });
        Self::with_runner(config, runner)
    }

    /// A provider that runs `bw` through `runner`, for a test or a host with its own way.
    ///
    /// # Errors
    ///
    /// A message for a setting that cannot work.
    pub fn with_runner(config: BitwardenConfig, runner: Arc<dyn Runner>) -> Result<Self, String> {
        if config.program.trim().is_empty() {
            return Err("program must name the Bitwarden CLI".to_owned());
        }
        if config.timeout_secs == 0 {
            return Err("timeout_secs must be at least 1".to_owned());
        }
        let server = match config.server.as_deref().map(str::trim) {
            None => None,
            Some(address) => {
                let url = Url::parse(address).map_err(|error| format!("server: {error}"))?;
                if url.scheme() != "https" && !(url.scheme() == "http" && config.allow_http) {
                    return Err(
                        "server must be an https address (allow_http accepts http)".to_owned()
                    );
                }
                if url.host_str().is_none() {
                    return Err("server must name a host".to_owned());
                }
                Some(address.trim_end_matches('/').to_owned())
            }
        };
        let api_key = match (config.client_id, config.client_secret) {
            (None, None) => None,
            (Some(id), Some(secret)) if !id.trim().is_empty() => Some((id, secret)),
            _ => return Err("client_id and client_secret are set together".to_owned()),
        };
        let auth = match (config.session, config.password) {
            (Some(_), Some(_)) => return Err("set session or password, not both".to_owned()),
            (Some(session), None) => {
                if api_key.is_some() {
                    return Err(
                        "an API key logs in to unlock with `password`, not `session`".to_owned(),
                    );
                }
                Auth::Session(session)
            }
            (None, Some(password)) => Auth::Unlock { password, api_key },
            (None, None) => {
                return Err("set session (an unlocked vault's key) or password".to_owned());
            }
        };
        if let Auth::Session(session) = &auth
            && session.expose().trim().is_empty()
        {
            return Err("session is empty".to_owned());
        }
        Ok(Self {
            runner,
            server,
            data_dir: config.data_dir,
            auth,
            state: Mutex::new(State::default()),
        })
    }

    fn base_env(&self) -> Vec<(String, Zeroizing<String>)> {
        self.data_dir
            .iter()
            .map(|dir| {
                (
                    "BITWARDENCLI_APPDATA_DIR".to_owned(),
                    Zeroizing::new(dir.display().to_string()),
                )
            })
            .collect()
    }

    /// Runs `bw` with `args` and `env` besides the instance's own.
    fn bw(&self, args: &[&str], env: Vec<(&str, &str)>) -> Result<Outcome, ProviderError> {
        let mut vars = self.base_env();
        vars.extend(
            env.into_iter()
                .map(|(name, value)| (name.to_owned(), Zeroizing::new(value.to_owned()))),
        );
        let mut all = args.to_vec();
        all.push("--nointeraction");
        self.runner
            .run(&Call {
                args: all.into_iter().map(str::to_owned).collect(),
                env: vars,
            })
            .map_err(|error| failure(Status::GUATIAO_ERR_INTERNAL, &error.0))
    }

    /// Points the CLI at `server` when it is not, once.
    fn check_server(&self, state: &mut State) -> Result<(), ProviderError> {
        let Some(server) = &self.server else {
            return Ok(());
        };
        if state.server_checked {
            return Ok(());
        }
        let status = self.bw(&["status"], Vec::new())?;
        let report = parse_status(&status)?;
        let current = report
            .server_url
            .as_deref()
            .map(|url| url.trim_end_matches('/'));
        if current != Some(server.as_str()) {
            if report.status != "unauthenticated" {
                return Err(failure(
                    Status::GUATIAO_ERR_BAD_VALUE,
                    "the Bitwarden CLI is logged in to another server: set `data_dir` to a \
                     directory of its own, or log it out",
                ));
            }
            let set = self.bw(&["config", "server", server], Vec::new())?;
            if !set.ok {
                return Err(failure(
                    Status::GUATIAO_ERR_INTERNAL,
                    "the Bitwarden CLI refused the server address",
                ));
            }
        }
        state.server_checked = true;
        Ok(())
    }

    /// A session key: the one configured, the one an earlier unlock gave, or a new one.
    fn session(&self, state: &mut State) -> Result<Zeroizing<String>, ProviderError> {
        let (password, api_key) = match &self.auth {
            Auth::Session(session) => return Ok(Zeroizing::new(session.expose().clone())),
            Auth::Unlock { password, api_key } => (password, api_key),
        };
        if let Some(session) = &state.session {
            return Ok(session.clone());
        }
        self.check_server(state)?;
        let status = parse_status(&self.bw(&["status"], Vec::new())?)?;
        if status.status == "unauthenticated" {
            let Some((id, secret)) = api_key else {
                return Err(failure(
                    Status::GUATIAO_ERR_BAD_VALUE,
                    "the Bitwarden CLI is not logged in and no client_id and client_secret are set",
                ));
            };
            let login = self.bw(
                &["login", "--apikey"],
                vec![
                    ("BW_CLIENTID", id.as_str()),
                    ("BW_CLIENTSECRET", secret.expose()),
                ],
            )?;
            if !login.ok {
                return Err(failure(
                    Status::GUATIAO_ERR_INTERNAL,
                    "the Bitwarden CLI did not log in with the API key",
                ));
            }
        }
        let unlock = self.bw(
            &["unlock", "--passwordenv", "BW_PASSWORD", "--raw"],
            vec![("BW_PASSWORD", password.expose())],
        )?;
        let key = std::str::from_utf8(&unlock.stdout)
            .ok()
            .map(str::trim)
            .filter(|key| unlock.ok && !key.is_empty());
        let Some(key) = key else {
            return Err(failure(
                Status::GUATIAO_ERR_INTERNAL,
                "the Bitwarden CLI did not unlock the vault; is the master password right?",
            ));
        };
        let session = Zeroizing::new(key.to_owned());
        state.session = Some(session.clone());
        Ok(session)
    }

    fn get_item(&self, key: &str, session: &str) -> Result<Outcome, ProviderError> {
        self.bw(&["get", "item", key], vec![("BW_SESSION", session)])
    }
}

impl TryFrom<BitwardenConfig> for Bitwarden {
    type Error = ProviderError;

    fn try_from(config: BitwardenConfig) -> Result<Self, Self::Error> {
        Self::new(config).map_err(|why| failure(Status::GUATIAO_ERR_BAD_VALUE, &why))
    }
}

fn failure(status: Status, message: &str) -> ProviderError {
    ProviderError::new(status, message)
}

struct StatusReport {
    status: String,
    server_url: Option<String>,
}

fn parse_status(outcome: &Outcome) -> Result<StatusReport, ProviderError> {
    #[derive(Deserialize)]
    struct Raw {
        status: String,
        #[serde(rename = "serverUrl")]
        server_url: Option<String>,
    }
    let raw: Raw = outcome
        .ok
        .then(|| serde_json::from_slice(&outcome.stdout).ok())
        .flatten()
        .ok_or_else(|| {
            failure(
                Status::GUATIAO_ERR_INTERNAL,
                "the Bitwarden CLI's status could not be read",
            )
        })?;
    Ok(StatusReport {
        status: raw.status,
        server_url: raw.server_url,
    })
}

/// A string of an item that is wiped when dropped.
#[derive(Deserialize, Default)]
#[serde(transparent)]
struct Text(String);

impl Drop for Text {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Deserialize, Default)]
struct Item {
    #[serde(default)]
    login: Option<Login>,
    #[serde(default)]
    notes: Option<Text>,
    #[serde(default)]
    fields: Option<Vec<CustomField>>,
}

#[derive(Deserialize, Default)]
struct Login {
    #[serde(default)]
    username: Option<Text>,
    #[serde(default)]
    password: Option<Text>,
    #[serde(default)]
    totp: Option<Text>,
    #[serde(default)]
    uris: Option<Vec<Uri>>,
}

#[derive(Deserialize, Default)]
struct Uri {
    #[serde(default)]
    uri: Option<Text>,
}

#[derive(Deserialize, Default)]
struct CustomField {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    value: Option<Text>,
}

/// What of an item `field` names.
enum Pick {
    Username,
    Password,
    Notes,
    Uri,
    Totp,
    Custom(String),
}

fn pick(field: Option<&str>) -> Result<Pick, ProviderError> {
    Ok(match field.unwrap_or("password") {
        "password" => Pick::Password,
        "username" => Pick::Username,
        "notes" => Pick::Notes,
        "uri" => Pick::Uri,
        "totp" => Pick::Totp,
        other => match other.strip_prefix("custom:") {
            Some(name) if !name.is_empty() => Pick::Custom(name.to_owned()),
            _ => {
                return Err(failure(
                    Status::GUATIAO_ERR_BAD_VALUE,
                    "field is one of password, username, notes, uri, totp, or custom:NAME",
                ));
            }
        },
    })
}

fn value_of(item: Item, pick: &Pick) -> Option<Zeroizing<String>> {
    let mut item = item;
    let text = match pick {
        Pick::Notes => item.notes.take(),
        Pick::Username => item.login.as_mut().and_then(|login| login.username.take()),
        Pick::Password => item.login.as_mut().and_then(|login| login.password.take()),
        Pick::Totp => item.login.as_mut().and_then(|login| login.totp.take()),
        Pick::Uri => item
            .login
            .as_mut()
            .and_then(|login| login.uris.as_mut())
            .and_then(|uris| uris.first_mut())
            .and_then(|uri| uri.uri.take()),
        Pick::Custom(name) => item.fields.as_mut().and_then(|fields| {
            fields
                .iter_mut()
                .find(|field| field.name.as_deref() == Some(name))
                .and_then(|field| field.value.take())
        }),
    };
    text.map(|mut text| Zeroizing::new(std::mem::take(&mut text.0)))
        .filter(|text| !text.is_empty())
}

fn fields_of(ask: &SecretAsk) -> Result<BitwardenFields, ProviderError> {
    let map = ask
        .fields
        .clone_in(Alloc::wiping())
        .map_err(|_| failure(Status::GUATIAO_ERR_ALLOC, "the fields could not be read"))?;
    BitwardenFields::from_value(&Value::from(map))
        .map_err(|error| failure(Status::GUATIAO_ERR_BAD_VALUE, &error.to_string()))
}

impl SecretProvider for Bitwarden {
    fn read(&self, ask: &Value) -> Result<Value, ProviderError> {
        self.read_in(ask, Alloc::wiping())
    }

    fn read_in(&self, ask: &Value, alloc: Alloc) -> Result<Value, ProviderError> {
        let ask = SecretAsk::from_value(ask)
            .map_err(|error| failure(Status::GUATIAO_ERR_BAD_VALUE, &error.to_string()))?;
        if ask.key.trim().is_empty() {
            return Err(failure(
                Status::GUATIAO_ERR_BAD_VALUE,
                "a secret of the bitwarden provider names its item (a name or an ID) in `key`",
            ));
        }
        let pick = pick(fields_of(&ask)?.field.as_deref())?;

        let mut state = self.state.lock().map_err(|_| {
            failure(
                Status::GUATIAO_ERR_INTERNAL,
                "the provider's lock was poisoned",
            )
        })?;
        self.check_server(&mut state)?;
        let derived = matches!(self.auth, Auth::Unlock { .. });
        let mut session = self.session(&mut state)?;
        let mut item = self.get_item(&ask.key, &session)?;
        if !item.ok && derived && !says(&item, "not found") && !says(&item, "more than one") {
            // A session key an earlier unlock gave may have lapsed: unlock once more.
            state.session = None;
            session = self.session(&mut state)?;
            item = self.get_item(&ask.key, &session)?;
        }
        drop(state);
        if !item.ok {
            return Err(if says(&item, "not found") {
                failure(
                    Status::GUATIAO_ERR_NOT_FOUND,
                    &format!("the vault has no item {:?}", ask.key),
                )
            } else if says(&item, "more than one") {
                failure(
                    Status::GUATIAO_ERR_BAD_VALUE,
                    &format!(
                        "more than one item is named {:?}: name it by its ID in `key`",
                        ask.key
                    ),
                )
            } else {
                failure(
                    Status::GUATIAO_ERR_INTERNAL,
                    "the Bitwarden CLI could not read the item; is the vault unlocked?",
                )
            });
        }
        let parsed: Item = serde_json::from_slice(&item.stdout).map_err(|_| {
            failure(
                Status::GUATIAO_ERR_BAD_VALUE,
                "the Bitwarden CLI's answer is not an item",
            )
        })?;
        let value = value_of(parsed, &pick).ok_or_else(|| {
            failure(
                Status::GUATIAO_ERR_NOT_FOUND,
                &format!("the item {:?} has no value in that field", ask.key),
            )
        })?;
        SecretRead {
            value: Secret::new(value.as_str().to_owned()),
            revision: None,
        }
        .to_value_in(alloc)
        .map_err(|error| failure(Status::GUATIAO_ERR_ALLOC, &error.to_string()))
    }

    fn fields(&self) -> Result<Value, ProviderError> {
        BitwardenFields::schema()
            .map_err(|error| failure(Status::GUATIAO_ERR_INTERNAL, &error.to_string()))
    }
}

/// Whether what `bw` wrote to standard error says `needle`, in any case. The text itself is
/// never kept past this.
fn says(outcome: &Outcome, needle: &str) -> bool {
    String::from_utf8_lossy(&outcome.stderr)
        .to_lowercase()
        .contains(needle)
}
