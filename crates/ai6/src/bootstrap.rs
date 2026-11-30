//! The bootstrap file: what a process needs before it can reach its configuration provider.
//!
//! One file, `ai6.cfg` ([`Bootstrap`]), serves every program on a host or for a user: a Station
//! and the `ai6` command read `[station]`, Universal Exports its part of `[unex]`, `ai6ctl` and a
//! Station the rest of `[unex]`, and they share `[provider]` and `[registry]`. Outer Office reads
//! `[unex]` and `[oo]`, which no Rust program reads. A file holds only what starting needs: where
//! the configuration provider and the Registry are, the passwords to reach them, this host's
//! state, identity and secrets directories, its listeners, and how it checks the provider
//! libraries it loads. Everything else is a record in the configuration provider.
//!
//! The file is found by [`SearchPath`]: a path given on the command line, else the environment
//! variable naming one, else the user's then the system's configuration directory. The first file
//! found is the only one read; files are never merged, and with none every key takes its default.
//! The working directory is never searched.
//!
//! The format follows the extension ([`format`](mod@format)). Unknown keys are refused, by every
//! program, and each program says when a key it needs is missing. A relative path in the file is
//! relative to the file's directory. Secrets are [`SecretRef`]s, never values the file must hold.

pub mod format;
pub mod oo;
pub mod public;

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use guatiao::schema::KindBuilder;
use guatiao::{Alloc, FromValue, MapError, Schema, ToValue, Value, ValueError};
use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::PemObject;
use zeroize::Zeroizing;

use crate::bounds::Seconds;
use crate::directorates::q::secret_kind::{self, SecretFields, SecretSource};
use crate::directorates::registry::bona_fides::{KeepVerified, PluginProfile};

use self::format::Format;

/// The bootstrap file.
pub const FILE_NAME: &str = "ai6.cfg";
/// The environment variable naming the bootstrap file.
pub const CONFIG_ENV: &str = "AI6_CONFIG";
/// The listener a Station uses when its bootstrap file names none.
pub const DEFAULT_LISTEN: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
    std::net::Ipv4Addr::LOCALHOST,
    7081,
));
/// How often a Station checks its configuration provider for changes when the file says
/// nothing.
pub const DEFAULT_POLL: Duration = Duration::from_secs(5);
/// The fewest bytes a reverse-proxy secret holds unless the file says otherwise.
pub const DEFAULT_PROXY_SECRET_MIN_BYTES: u64 = 32;
/// The fewest bytes a one-time code sealing key holds unless the file says otherwise.
pub const DEFAULT_FACTOR_KEY_MIN_BYTES: u64 = 32;
/// The loopback listener Universal Exports uses when its bootstrap file names none.
pub const DEFAULT_UNEX_LISTEN: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
    std::net::Ipv4Addr::LOCALHOST,
    7082,
));

/// Why a bootstrap file could not be found or read.
#[non_exhaustive]
#[derive(Debug)]
pub struct BootstrapError {
    kind: io::ErrorKind,
    message: String,
}

impl BootstrapError {
    fn new(kind: io::ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    fn invalid(path: &Path, message: impl fmt::Display) -> Self {
        Self::new(
            io::ErrorKind::InvalidData,
            format!("{}: {message}", path.display()),
        )
    }

    /// `NotFound` for a named file that does not exist or a directory that cannot be
    /// determined, `InvalidData` for a file that is not acceptable, else the I/O error's kind.
    pub fn kind(&self) -> io::ErrorKind {
        self.kind
    }
}

impl fmt::Display for BootstrapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for BootstrapError {}

impl From<BootstrapError> for io::Error {
    fn from(error: BootstrapError) -> Self {
        io::Error::new(error.kind, error.message)
    }
}

/// A reference to a secret, never the secret: the one shape every setting that holds a secret
/// takes.
///
/// Written `{ provider = "NAME", key = "KEY", ..fields }`: a provider (a loaded one, or an
/// instance, `[secret_provider.<name>]`), the secret's key there and whatever further fields that
/// provider declares, flat beside them. Or `{ secret = "NAME" }`: a `[secret.<name>]` of the
/// configuration provider, where something reads it after the configuration provider is reached.
///
/// `file`, `env` and `inline` are built in, so a bootstrap file reads them before anything
/// loads: `{ provider = "file", key = "PATH" }`, `{ provider = "env", key = "NAME" }`,
/// `{ provider = "inline", value = "…" }`. A file is the strongest; an environment variable is
/// inherited by every process the reader starts, and an inline value sits in a file people copy
/// and commit, so both are reported as weakenings ([`SecretRef::weakening`]).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretRef {
    /// A provider, its key and its fields.
    Provider(SecretSource),
    /// A `[secret.<name>]`, by name.
    Named(String),
}

impl SecretRef {
    /// The secret `key` of the built-in `file` provider.
    pub fn file(key: impl Into<String>) -> Self {
        Self::Provider(SecretSource::new("file", key))
    }

    /// The environment variable `name`, through the built-in `env` provider.
    pub fn env(name: impl Into<String>) -> Self {
        Self::Provider(SecretSource::new("env", name))
    }

    /// Why this reference is weaker than a file, if it is.
    pub fn weakening(&self) -> Option<String> {
        match self {
            Self::Provider(source) => match source.provider.as_str() {
                "env" => Some(format!(
                    "read from the environment variable {}, which every process started from \
                     this one inherits",
                    source.key
                )),
                "inline" => Some(
                    "written inline in a configuration file, where it is copied and committed \
                     with the file; name a file instead"
                        .to_owned(),
                ),
                _ => None,
            },
            Self::Named(_) => None,
        }
    }

    /// A `file` reference resolved against `dir` when its key is relative; other forms unchanged.
    #[must_use]
    pub fn relative_to(self, dir: &Path) -> Self {
        match self {
            Self::Provider(mut source)
                if source.provider == "file" && Path::new(&source.key).is_relative() =>
            {
                source.key = dir.join(&source.key).to_string_lossy().into_owned();
                Self::Provider(source)
            }
            other => other,
        }
    }

    /// The value, read by a built-in provider. A file's one trailing newline (`\n` or `\r\n`) is
    /// dropped.
    ///
    /// # Errors
    ///
    /// `NotFound` for a file or variable that does not exist, `InvalidData` for an empty value
    /// or one that is not UTF-8, `Unsupported` for another provider or a `[secret.<name>]`,
    /// which nothing reads before the configuration provider is reached. The message names the
    /// file, variable or provider, never the value.
    pub fn read(&self) -> io::Result<Zeroizing<String>> {
        let source = match self {
            Self::Provider(source) => source,
            Self::Named(name) => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!(
                        "the secret {name:?} is a [secret.<name>] of the configuration provider, \
                         which is not read yet; name its provider here"
                    ),
                ));
            }
        };
        if let Some(refused) = secret_kind::builtin_fields_check(&source.provider, &source.fields) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, refused));
        }
        let read = match source.provider.as_str() {
            "file" => secret_kind::read_file(None, &source.key),
            "env" => secret_kind::read_env(&source.key),
            "inline" => secret_kind::read_inline(&source.fields),
            other => Err((
                io::ErrorKind::Unsupported,
                format!(
                    "the secret provider {other:?} is not built in (file, env, inline), and this \
                     secret is read before any other loads"
                ),
            )),
        };
        read.map_err(|(kind, message)| io::Error::new(kind, message))
    }

    /// Where the value comes from, for messages: the file, variable or provider, never the value.
    pub fn describe(&self) -> String {
        match self {
            Self::Provider(source) => match source.provider.as_str() {
                "file" => format!("the secret file {}", source.key),
                "env" => format!("the environment variable {}", source.key),
                "inline" => "the inline secret".to_owned(),
                other => format!("the secret {:?} of provider {other:?}", source.key),
            },
            Self::Named(name) => format!("the secret {name:?}"),
        }
    }
}

/// How a file names a secret held by a provider.
#[derive(ToValue, FromValue, Schema)]
struct SecretAtProvider {
    /// A loaded provider (`file`, `env` and `inline` are built in) or a `[secret_provider.<name>]`.
    #[schema(title = "Provider")]
    provider: String,
    /// The secret at the provider: a path for `file`, relative to the file that names it; a
    /// variable for `env`. Default: none, for a provider such as `inline` that needs none.
    #[schema(title = "Key")]
    key: Option<String>,
}

/// How a file names a `[secret.<name>]`.
#[derive(ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
struct SecretByName {
    /// The `[secret.<name>]` it reads.
    #[schema(title = "Secret")]
    secret: String,
}

const SECRET_WRITTEN: &str = "a secret: { provider = \"NAME\", key = \"KEY\" } with that \
                              provider's fields beside them, or { secret = \"NAME\" }";

impl ToValue for SecretRef {
    /// The reference as a file names it. An inline secret is refused: nothing written from a
    /// [`Bootstrap`] holds a value.
    fn to_value_in(&self, alloc: Alloc) -> Result<Value, ValueError> {
        match self {
            Self::Named(name) => SecretByName {
                secret: name.clone(),
            }
            .to_value_in(alloc),
            Self::Provider(source) if source.provider == "inline" => {
                Err(ValueError::Unrepresentable)
            }
            Self::Provider(source) => {
                let mut map = source
                    .fields
                    .to_map_in(alloc)
                    .map_err(|_| ValueError::Unrepresentable)?;
                map.try_set("provider", source.provider.to_value_in(alloc)?)?;
                if !source.key.is_empty() {
                    map.try_set("key", source.key.to_value_in(alloc)?)?;
                }
                Ok(map.into())
            }
        }
    }
}

impl FromValue for SecretRef {
    fn from_value(value: &Value) -> Result<Self, MapError> {
        let refused = || MapError::bad_value(SECRET_WRITTEN);
        let map = <&guatiao::Map>::try_from(value).map_err(|_| refused())?;
        if map.contains_key("secret") {
            let SecretByName { secret } = SecretByName::from_value(value).map_err(|_| refused())?;
            return if secret.trim().is_empty() {
                Err(refused())
            } else {
                Ok(Self::Named(secret))
            };
        }
        let text = |key: &str| -> Result<Option<String>, MapError> {
            match map.get(key) {
                None => Ok(None),
                Some(field) => <&str>::try_from(field)
                    .map(|text| Some(text.to_owned()))
                    .map_err(|_| refused()),
            }
        };
        let provider = text("provider")?
            .filter(|provider| !provider.trim().is_empty())
            .ok_or_else(refused)?;
        let key = text("key")?.unwrap_or_default();
        let mut fields = serde_json::Map::new();
        for entry in map.iter() {
            let name = entry.key();
            if name == "provider" || name == "key" {
                continue;
            }
            if secret_kind::RESERVED_FIELDS.contains(&name) {
                return Err(refused());
            }
            let field = serde_json::to_value(guatiao_serde::Serializable::from(entry.value()))
                .map_err(|_| refused())?;
            fields.insert(name.to_owned(), field);
        }
        let source = SecretSource {
            provider,
            key,
            fields: SecretFields::new(fields),
        };
        let builtin_key_ok = match source.provider.as_str() {
            "file" => !source.key.trim().is_empty(),
            "env" => is_variable_name(&source.key),
            _ => true,
        };
        if !builtin_key_ok
            || secret_kind::builtin_fields_check(&source.provider, &source.fields).is_some()
        {
            return Err(refused());
        }
        Ok(Self::Provider(source))
    }
}

impl Schema for SecretRef {
    fn kind(alloc: Alloc) -> KindBuilder {
        KindBuilder::union_in(
            alloc,
            vec![SecretAtProvider::kind(alloc), SecretByName::kind(alloc)],
        )
    }
}

fn is_variable_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && characters.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// `[provider]`: where the configuration provider is and how it is opened. Its limits on what it
/// reads are the `registry` record's `provider` table.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct ProviderSettings {
    /// A configuration directory, `sqlite:PATH` or a `postgres://` URL. Default: the
    /// directory holding the bootstrap file, else the user's configuration directory.
    #[schema(title = "Where the configuration provider is")]
    pub location: Option<String>,
    /// The database password, when the location needs one and gives none. Default: none.
    #[schema(title = "Database password", sensitive)]
    pub password: Option<SecretRef>,
    /// Seconds between checks for changes; 0 turns reloading off. Default: 5.
    #[schema(title = "Between checks for changes")]
    pub poll: Option<Seconds>,
    /// Seconds before the first new attempt to open the configuration provider or the Registry at
    /// start, when one cannot be reached. Default: 1; 0 tries again at once.
    #[schema(title = "First wait before opening again", format = "seconds")]
    pub retry_first: Option<Seconds>,
    /// What each wait is multiplied by after a failed attempt. Default: 2.
    #[schema(title = "Growth of the wait between attempts")]
    pub retry_factor: Option<f64>,
    /// Seconds the wait stops growing at. Default: 60.
    #[schema(title = "Longest wait between attempts", format = "seconds")]
    pub retry_longest: Option<Seconds>,
    /// Seconds to keep trying from the first failure before the Station exits with the last
    /// error; 0 exits at the first failure. Default: none, and it tries until it opens or is
    /// stopped. A refusal retrying cannot fix (a malformed location, a failed certificate check, a
    /// wrong password) exits at once whatever this says.
    #[schema(title = "How long to keep trying to open", format = "seconds")]
    pub retry_for: Option<Seconds>,
}

/// How a Station keeps trying to open its configuration provider and Registry at start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StartRetry {
    first: Duration,
    factor: f64,
    longest: Duration,
    keep_trying_for: Option<Duration>,
}

impl StartRetry {
    /// The first wait when the file says nothing.
    pub const DEFAULT_FIRST: Duration = Duration::from_secs(1);
    /// The growth of the wait when the file says nothing.
    pub const DEFAULT_FACTOR: f64 = 2.0;
    /// The longest wait when the file says nothing.
    pub const DEFAULT_LONGEST: Duration = Duration::from_secs(60);

    /// Retries with these waits, giving up `keep_trying_for` after the first failure; `None` never
    /// gives up. `factor` is finite and not negative.
    pub fn new(
        first: Duration,
        factor: f64,
        longest: Duration,
        keep_trying_for: Option<Duration>,
    ) -> Result<Self, String> {
        if !factor.is_finite() || factor < 0.0 {
            return Err(format!(
                "[provider] retry_factor must be a finite number, not negative, not {factor}"
            ));
        }
        Ok(Self {
            first,
            factor,
            longest,
            keep_trying_for,
        })
    }

    /// The wait before the next attempt after `waited` of waiting so far and a wait of `last` just
    /// made (`None` before the first), or `None` when the time to keep trying is spent.
    pub fn next_wait(&self, last: Option<Duration>, waited: Duration) -> Option<Duration> {
        let wait = match last {
            None => self.first,
            Some(last) => Duration::try_from_secs_f64(last.as_secs_f64() * self.factor)
                .unwrap_or(Duration::MAX),
        }
        .min(self.longest);
        match self.keep_trying_for {
            Some(limit) if waited >= limit => None,
            // The last wait ends at the limit, not past it.
            Some(limit) => Some(wait.min(limit - waited)),
            None => Some(wait),
        }
    }
}

/// `[registry]`: where the shared Registry is and how it is opened. What it keeps and accepts is the
/// `registry` record.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct RegistrySettings {
    /// A directory, `sqlite:PATH` or a `postgres://` URL. Default: the provider's database
    /// when the provider is SQL, else `registry` in the reading program's state directory.
    #[schema(title = "Where the Registry is")]
    pub location: Option<String>,
    /// The database password, when the location needs one and gives none. Default: the
    /// provider's, when the Registry is the provider's database.
    #[schema(title = "Database password", sensitive)]
    pub password: Option<SecretRef>,
    /// Seconds the Headquarters lease lasts between renewals; a PostgreSQL statement, lock wait
    /// and idle transaction end after a quarter of it, a connection attempt after a sixth.
    /// Default: 60.
    #[schema(title = "Headquarters lease")]
    pub headquarters_lease: Option<Seconds>,
    /// Seconds a SQLite connection waits for another's lock. Default: 30.
    #[schema(title = "SQLite lock wait")]
    pub sqlite_busy_timeout: Option<Seconds>,
}

/// `[station.identity]`: where this host keeps its certificate identity and pinned peers.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct IdentitySettings {
    /// The directory holding `identity.pem` and `peers/`. Default: the state directory.
    #[schema(title = "Identity directory")]
    pub dir: Option<PathBuf>,
}

/// `[station.plugins]` and `[unex.plugins]`: the provider libraries a program loads, and how it
/// checks them.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct PluginSettings {
    /// Directories or library files to scan for providers.
    #[schema(title = "Where to look for providers")]
    #[map(default)]
    pub paths: Vec<PathBuf>,
    /// How a library is checked. Default: `strict` with a pin set, `report` without.
    #[schema(title = "How libraries are checked")]
    pub profile: Option<PluginProfile>,
    /// Which verified copies a `strict` scan keeps besides the ones it loaded: a count, `0` for
    /// none of them, or `"none"` for no limit. Default: the newest 8.
    #[schema(title = "Verified copies kept")]
    pub keep_verified: Option<KeepVerified>,
}

/// `[station.secrets]`: where the Station's own secret backend reads values.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct SecretSettings {
    /// The directory a relative secret file is read from. Default: `secrets` beside the
    /// bootstrap file, else in the user's configuration directory.
    #[schema(title = "Secrets directory")]
    pub dir: Option<PathBuf>,
}

/// `[station]`: what a Station and the `ai6` command need of this host.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct StationSettings {
    /// The Station's ID in the shared Registry. Default: the one kept in the state directory,
    /// made up on first start.
    #[schema(title = "Station ID")]
    pub id: Option<String>,
    /// Where the Station keeps its state. Default: the platform's state directory.
    #[schema(title = "State directory")]
    pub state_dir: Option<PathBuf>,
    /// The Station's private listener. Default: 127.0.0.1:7081.
    #[schema(title = "Listener")]
    pub listen: Option<SocketAddr>,
    /// `[station.plugins]`.
    #[schema(title = "Provider libraries")]
    #[map(default)]
    pub plugins: PluginSettings,
    /// `[station.identity]`.
    #[schema(title = "Certificate identity")]
    #[map(default)]
    pub identity: IdentitySettings,
    /// `[station.secrets]`.
    #[schema(title = "Secrets")]
    #[map(default)]
    pub secrets: SecretSettings,
    /// `[station.peers]`.
    #[schema(title = "Other Stations")]
    #[map(default)]
    pub peers: PeerSettings,
}

/// `[station.peers]`: how other Stations reach this one and pair with it. A Station listens for
/// Stations nowhere unless `listen` is set; pairing is by invitation or the device flow (an
/// operator at this Station approves), and by PIN only when `pin` is turned on.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct PeerSettings {
    /// Where this Station listens for other Stations, over TLS on one port: `ai6-station/1` for
    /// those it has accepted, and the pairing exchange for those that are joining. Default: none.
    #[schema(title = "Listener for other Stations")]
    pub listen: Option<SocketAddr>,
    /// Whether a Station may join with an invitation (`ai6 peer invite`). Default: true.
    #[schema(title = "Pair by invitation")]
    pub invitation: Option<bool>,
    /// Whether a Station may join by the device flow, waiting for an operator here to approve the
    /// code it shows. Default: true.
    #[schema(title = "Pair by device flow")]
    pub device: Option<bool>,
    /// Whether a Station may join with a PIN this one shows (`ai6 peer pin`). A weakening: the PIN
    /// is a short secret, with the tries below as its only guard. Default: false.
    #[schema(title = "Pair by PIN")]
    pub pin: Option<bool>,
    /// Seconds a shown PIN lasts; `0` lasts until replaced, a weakening. Default: 600.
    #[schema(title = "A PIN lasts", format = "seconds")]
    pub pin_ttl: Option<f64>,
    /// Seconds a device-flow code waits for the operator; `0` waits for ever, a weakening.
    /// Default: 600.
    #[schema(title = "A device code waits", format = "seconds")]
    pub device_ttl: Option<f64>,
    /// Tries one shown PIN allows before it is spent; more is a weakening. Default: 1.
    #[schema(title = "Tries for a PIN")]
    pub pin_attempts: Option<u32>,
    /// Connections served at once on the listener; more are closed unanswered. Default: 256.
    #[schema(title = "Connections at once")]
    pub max_connections: Option<u32>,
    /// Seconds a connection has to finish its TLS handshake. Default: 10.
    #[schema(title = "Handshake time", format = "seconds")]
    pub handshake_timeout: Option<f64>,
}

impl PeerSettings {
    const PIN_TTL: Duration = Duration::from_secs(600);
    const DEVICE_TTL: Duration = Duration::from_secs(600);

    /// The pairing options these settings are: invitation and device flow on, PIN off, and each
    /// number as set.
    ///
    /// # Errors
    ///
    /// A number that is negative or not a number, or options the pairing library refuses.
    pub fn options(&self) -> Result<coqui_peer::pair::PairingOptions, String> {
        fn seconds(
            key: &str,
            value: Option<f64>,
            default: Duration,
        ) -> Result<Option<Duration>, String> {
            match value {
                None => Ok(Some(default)),
                Some(0.0) => Ok(None),
                Some(seconds) if seconds.is_finite() && seconds > 0.0 => {
                    Ok(Some(Duration::from_secs_f64(seconds)))
                }
                Some(_) => Err(format!("[station.peers] {key}: seconds, or 0 for no end")),
            }
        }
        let mut options = coqui_peer::pair::PairingOptions::default();
        options.invitation = self.invitation.unwrap_or(true);
        options.device = self.device.unwrap_or(true);
        options.pin = self.pin.unwrap_or(false);
        // The PIN a joiner shows is not wired to an operator surface.
        options.pin_shown = false;
        options.pin_ttl = seconds("pin_ttl", self.pin_ttl, Self::PIN_TTL)?;
        options.device_ttl = seconds("device_ttl", self.device_ttl, Self::DEVICE_TTL)?;
        if let Some(attempts) = self.pin_attempts {
            options.pin_attempts = attempts;
        }
        options
            .check()
            .map_err(|error| format!("[station.peers]: {error}"))?;
        Ok(options)
    }

    /// Connections served at once.
    #[must_use]
    pub fn max_connections(&self) -> usize {
        self.max_connections.map_or(256, |count| {
            usize::try_from(count.max(1)).unwrap_or(usize::MAX)
        })
    }

    /// How long a connection has for its TLS handshake.
    #[must_use]
    pub fn handshake_timeout(&self) -> Duration {
        self.handshake_timeout
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
            .map_or(Duration::from_secs(10), Duration::from_secs_f64)
    }

    /// What these settings give up against the defaults, worded for a log line.
    #[must_use]
    pub fn weakenings(&self) -> Vec<String> {
        let mut weakened = Vec::new();
        if self.pin == Some(true) {
            weakened.push(
                "[station.peers] pin is on: a Station that reaches the listener and learns a \
                 shown PIN joins, with its tries as the only guard"
                    .to_owned(),
            );
        }
        if let Some(tries) = self.pin_attempts.filter(|tries| *tries > 1) {
            weakened.push(format!(
                "[station.peers] pin_attempts {tries} is looser than the default 1"
            ));
        }
        for (key, value, default) in [
            ("pin_ttl", self.pin_ttl, Self::PIN_TTL),
            ("device_ttl", self.device_ttl, Self::DEVICE_TTL),
        ] {
            match value {
                Some(0.0) => weakened.push(format!(
                    "[station.peers] {key} 0 never expires, against the default {} seconds",
                    default.as_secs()
                )),
                Some(seconds) if seconds > default.as_secs_f64() => weakened.push(format!(
                    "[station.peers] {key} {seconds} is looser than the default {}",
                    default.as_secs()
                )),
                _ => {}
            }
        }
        weakened
    }
}

/// `[unex.access]`: who is chief before any record is read.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct AccessSettings {
    /// Subjects (`account:<name>`, `person:<id>`, `group:<name>`) that are always chief, whatever
    /// the access policy says: host access is already the trust root. None of them can be
    /// removed through the API.
    #[schema(title = "Always chief")]
    #[map(default)]
    pub chief: Vec<String>,
}

/// `[unex.pages]`: pages are kept in a directory (so remembered ones outlive a restart) and
/// served under `/pages/` on the API's origin unless they have an origin of their own. Quotas and
/// options are the roster's `[assistant.pages]`.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct PagesSettings {
    /// Where pages are kept. Default: `pages` in the gateway's state directory.
    #[schema(title = "Pages directory")]
    pub dir: Option<PathBuf>,
    /// The pages' own origin, such as `https://pages.example.net`, served by a second
    /// listener that holds only page routes. Default: none, so pages share the API's origin by
    /// design, and nothing is logged about it.
    #[schema(title = "The pages' own origin")]
    pub origin: Option<String>,
    /// The loopback address of that second listener. Default: 127.0.0.1:7083.
    #[schema(title = "The pages' own listener")]
    pub listen: Option<SocketAddr>,
}

/// `[unex.tls]`: TLS the gateway serves itself. Its listener asks each client for a certificate
/// and admits one without; the certificate counts only under the pages' base, through the `unex`
/// record's `page_authenticator`, never for `/v1`.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct UnexTlsSettings {
    /// A PEM file of the gateway's certificate and its chain. Default: none; the gateway serves
    /// plain HTTP for a reverse proxy, and with `key` both are needed.
    #[schema(title = "The gateway's certificate")]
    pub certificate: Option<PathBuf>,
    /// A PEM file of the certificate's private key. Default: none.
    #[schema(title = "The certificate's key")]
    pub key: Option<PathBuf>,
}

/// The default address of the pages' own listener.
pub const DEFAULT_PAGES_LISTEN: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 7083);

/// `[unex]`: where Universal Exports is, for its clients, and how it runs, for itself.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct UnexSettings {
    /// Universal Exports' origin, where a Station publishes and `ai6ctl` and Outer Office connect.
    /// Default: none; a Station publishes nothing, and `ai6ctl` tries its loopback default.
    #[schema(title = "Universal Exports' origin", format = "uri")]
    pub url: Option<String>,
    /// A PEM file of certificate authorities its clients trust for Universal Exports besides the
    /// public roots. Default: the public roots alone.
    #[schema(title = "More certificate authorities to trust")]
    pub ca_file: Option<PathBuf>,
    /// The credential of the Station channel: a Station publishes with it, and Universal Exports
    /// accepts it. `ai6ctl` never reads it. Default: none; a Station publishes nothing, and
    /// `universal-exports` refuses to start.
    #[schema(title = "Station channel credential", sensitive)]
    pub station_token: Option<SecretRef>,
    /// The loopback address it listens on, behind the HTTPS reverse proxy. Default: 127.0.0.1:7082.
    #[schema(title = "Gateway listener")]
    pub listen: Option<SocketAddr>,
    /// The public HTTPS origin browsers reach it at. Default: none; `universal-exports` refuses
    /// to start.
    #[schema(title = "Public origin", format = "uri")]
    pub public_origin: Option<String>,
    /// What a trusted reverse proxy sends in `X-AI6-Proxy-Secret`, when it asserts who is
    /// signed in. Default: none, and no reverse-proxy identity is accepted.
    #[schema(title = "Reverse-proxy secret", sensitive)]
    pub proxy_secret: Option<SecretRef>,
    /// The fewest bytes the reverse-proxy secret may hold; a smaller value is a weakening.
    /// Default: 32.
    #[schema(title = "Shortest reverse-proxy secret", format = "bytes")]
    pub proxy_secret_min_bytes: Option<u64>,
    /// The key every gateway sharing a Registry seals one-time code secrets with, so the
    /// database holds none in the clear. Default: none, and no one-time code factor can be set
    /// up or checked. Changing it invalidates every enrolled factor.
    #[schema(title = "One-time code sealing key", sensitive)]
    pub factor_key: Option<SecretRef>,
    /// The fewest bytes `factor_key` may hold; a shorter key seals nothing, so no factor can be
    /// set up, and a lower floor is a weakening. Default: 32.
    #[schema(title = "Shortest one-time code sealing key", format = "bytes")]
    pub factor_key_min_bytes: Option<u64>,
    /// Where it keeps its state: verified copies of provider libraries, and the Registry when
    /// nothing else names one. Default: the platform's state directory.
    #[schema(title = "Gateway state directory")]
    pub state_dir: Option<PathBuf>,
    /// `[unex.plugins]`.
    #[schema(title = "Provider libraries")]
    #[map(default)]
    pub plugins: PluginSettings,
    /// `[unex.access]`.
    #[schema(title = "Host access")]
    #[map(default)]
    pub access: AccessSettings,
    /// `[unex.pages]`: where the pages Moneypenny publishes are kept and served from.
    #[schema(title = "Moneypenny's pages")]
    #[map(default)]
    pub pages: PagesSettings,
    /// `[unex.tls]`: the gateway on TLS of its own, with no reverse proxy in front.
    #[schema(title = "The gateway's own TLS")]
    #[map(default)]
    pub tls: UnexTlsSettings,
    /// `[unex.liaison]`: A2A for agents outside AI6.
    #[schema(title = "Liaison")]
    #[map(default)]
    pub liaison: LiaisonSettings,
}

/// `[unex.liaison]`: Liaison serves A2A 1.0 to agents outside AI6, over proven agentic-peer
/// links and on the gateway's `/v1/a2a`. A2A is a Cable's wire format there: a peer's message is a
/// Cable to one AI6 Agent or an Operation's role, through the Cable relay with its grants, quotas
/// and audit, and never a Mission or a brief; a Cable to `a2a:<peer>` leaves as A2A.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct LiaisonSettings {
    /// The address its link listener binds: `wss://` with `[unex.tls]`, else `ws://`. Default:
    /// none, and Liaison is off.
    #[schema(title = "Link listener")]
    pub listen: Option<SocketAddr>,
    /// The key file the gateway proves itself with to peers, made the first time (Noise).
    /// Default: `liaison/identity` in the gateway's state directory.
    #[schema(title = "The gateway's link key")]
    pub identity: Option<PathBuf>,
    /// Seconds between looks at the Registry: while an operation waits for a reply, and for
    /// Cables to a peer. Default: 1.
    #[schema(title = "Look for replies every", format = "seconds")]
    pub poll: Option<f64>,
    /// Links served at once, proven or still proving; one more is closed at once. Default: 64.
    #[schema(title = "Links at once")]
    pub max_links: Option<u64>,
    /// Lets a `ws://` listener bind, and a peer's `ws://` url be dialed, beyond loopback, with no
    /// TLS: a weakening, since nothing then hides the link from the network, though its own proof
    /// still seals it. Default: false.
    #[schema(title = "Plain listener beyond loopback")]
    pub plain_beyond_loopback: Option<bool>,
    /// `[unex.liaison.peer.<name>]`: each peer paired with this gateway, by a name of letters,
    /// digits, `-` and `_`. Default: none, and nobody is admitted.
    #[schema(title = "Peers")]
    #[map(default)]
    pub peer: std::collections::BTreeMap<String, LiaisonPeerSettings>,
}

/// `[unex.liaison.peer.<name>]`: one agent outside AI6 that may reach it: on a link by proving
/// `id`, or on `/v1/a2a` signed in as `principal`. It acts as `principal`, never as itself: what
/// that principal may not do, it may not ask.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct LiaisonPeerSettings {
    /// Its peer id, `sha256:<hex>` of its key, as its own identity prints it. Default: none; the
    /// peer then reaches Liaison only over HTTP, signed in.
    #[schema(title = "Peer id")]
    pub id: Option<String>,
    /// The AI6 principal it acts as: `person:<id>`, `account:<name>` or `group:<name>`, read
    /// through the Directory. Its `cable.send` decides each message, and its `cable.read` each
    /// read, on the addressee's Operation. Default: none; a peer without one is refused at start.
    #[schema(title = "Acts as")]
    pub principal: Option<String>,
    /// What it may write to: `agent:<operation>/<agent>` and `role:<operation>/<role>`.
    /// Default: none.
    #[schema(title = "Addressees")]
    #[map(default)]
    pub addressees: Vec<String>,
    /// Whether it may open A2A on its link; false keeps it paired and refuses its A2A streams.
    /// Default: true.
    #[schema(title = "May use A2A")]
    pub a2a: Option<bool>,
    /// Where Liaison dials it (`ws://` or `wss://`) to carry Cables sent to `a2a:<name>`, when it
    /// holds no link open to the gateway; needs `id`. Default: none, and such Cables wait for its
    /// link.
    #[schema(title = "Dial at", format = "uri")]
    pub url: Option<String>,
}

/// `ai6.cfg`: what every program on a host or for a user needs before it reaches the
/// configuration provider. Every key has a default, so no file at all is a working configuration
/// for a program that needs no key.
#[non_exhaustive]
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct Bootstrap {
    /// `[provider]`.
    #[schema(title = "Configuration provider")]
    #[map(default)]
    pub provider: ProviderSettings,
    /// `[registry]`.
    #[schema(title = "Registry")]
    #[map(default)]
    pub registry: RegistrySettings,
    /// `[unex]`.
    #[schema(title = "Universal Exports")]
    #[map(default)]
    pub unex: UnexSettings,
    /// `[station]`.
    #[schema(title = "Station")]
    #[map(default)]
    pub station: StationSettings,
    /// `[oo]`: Outer Office's settings ([`oo::OoSettings`]). No Rust program reads them;
    /// [`public`] copies what a web page needs.
    #[schema(title = "Outer Office")]
    #[map(with = oo::as_written, default)]
    pub oo: serde_json::Map<String, serde_json::Value>,
}

impl Located<Bootstrap> {
    /// Where the gateway keeps pages: `[unex.pages] dir`, else `pages` in the gateway's state
    /// directory.
    ///
    /// # Errors
    ///
    /// As [`unex_state_dir`](Self::unex_state_dir), when no directory is set.
    pub fn pages_dir(&self) -> Result<PathBuf, BootstrapError> {
        match &self.value.unex.pages.dir {
            Some(dir) => Ok(dir.clone()),
            None => Ok(self.unex_state_dir()?.join("pages")),
        }
    }

    /// The pages' own listener: `[unex.pages] listen`, else [`DEFAULT_PAGES_LISTEN`].
    pub fn pages_listen(&self) -> SocketAddr {
        self.value.unex.pages.listen.unwrap_or(DEFAULT_PAGES_LISTEN)
    }

    /// Liaison's link key: `[unex.liaison] identity`, else `liaison/identity` in the gateway's
    /// state directory.
    ///
    /// # Errors
    ///
    /// As [`unex_state_dir`](Self::unex_state_dir).
    pub fn liaison_identity(&self) -> Result<PathBuf, BootstrapError> {
        match &self.value.unex.liaison.identity {
            Some(path) => Ok(path.clone()),
            None => Ok(self.unex_state_dir()?.join("liaison").join("identity")),
        }
    }

    /// The gateway's state directory: `[unex] state_dir`, else [`platform_state_dir`].
    ///
    /// # Errors
    ///
    /// `NotFound` when neither is set and the platform's cannot be determined.
    pub fn unex_state_dir(&self) -> Result<PathBuf, BootstrapError> {
        match &self.value.unex.state_dir {
            Some(dir) => Ok(dir.clone()),
            None => platform_state_dir(),
        }
    }

    /// The gateway's Registry, chosen as [`registry_location`](Self::registry_location) is, in
    /// its own state directory.
    ///
    /// # Errors
    ///
    /// As [`unex_state_dir`](Self::unex_state_dir) and
    /// [`provider_location`](Self::provider_location).
    pub fn unex_registry_location(&self) -> Result<String, BootstrapError> {
        registry_location(&self.value.registry, self.provider_location()?, || {
            self.unex_state_dir()
        })
    }

    /// The gateway's listener: `[unex] listen`, else [`DEFAULT_UNEX_LISTEN`].
    pub fn unex_listen(&self) -> SocketAddr {
        self.value.unex.listen.unwrap_or(DEFAULT_UNEX_LISTEN)
    }

    /// The fewest bytes the reverse-proxy secret may hold: `[unex] proxy_secret_min_bytes`, else
    /// [`DEFAULT_PROXY_SECRET_MIN_BYTES`].
    pub fn proxy_secret_min_bytes(&self) -> u64 {
        self.value
            .unex
            .proxy_secret_min_bytes
            .unwrap_or(DEFAULT_PROXY_SECRET_MIN_BYTES)
    }

    /// The fewest bytes the one-time code sealing key may hold: `[unex] factor_key_min_bytes`,
    /// else [`DEFAULT_FACTOR_KEY_MIN_BYTES`].
    pub fn factor_key_min_bytes(&self) -> u64 {
        self.value
            .unex
            .factor_key_min_bytes
            .unwrap_or(DEFAULT_FACTOR_KEY_MIN_BYTES)
    }

    /// What the file gives up against the defaults for the gateway, worded for a log line: each
    /// of its secrets read from the environment or written inline, and each `[registry]` or
    /// `[provider]` limit looser than its default.
    pub fn unex_weakenings(&self) -> Vec<String> {
        let mut weakened = Vec::new();
        for (what, secret) in [
            ("Station token", self.value.unex.station_token.as_ref()),
            (
                "reverse-proxy secret",
                self.value.unex.proxy_secret.as_ref(),
            ),
            (
                "one-time code sealing key",
                self.value.unex.factor_key.as_ref(),
            ),
            ("provider password", self.value.provider.password.as_ref()),
            ("Registry password", self.value.registry.password.as_ref()),
        ] {
            if let Some(weakening) = secret.and_then(SecretRef::weakening) {
                weakened.push(format!("the {what} is {weakening}"));
            }
        }
        if self.factor_key_min_bytes() < DEFAULT_FACTOR_KEY_MIN_BYTES {
            weakened.push(format!(
                "factor_key_min_bytes {} is looser than the default {DEFAULT_FACTOR_KEY_MIN_BYTES}",
                self.factor_key_min_bytes()
            ));
        }
        if self.proxy_secret_min_bytes() < DEFAULT_PROXY_SECRET_MIN_BYTES {
            weakened.push(format!(
                "proxy_secret_min_bytes {} is looser than the default {DEFAULT_PROXY_SECRET_MIN_BYTES}",
                self.proxy_secret_min_bytes()
            ));
        }
        weakened.extend(limit_weakenings(&self.value.registry));
        weakened.extend(self.value.station.peers.weakenings());
        if self.value.unex.liaison.plain_beyond_loopback == Some(true) {
            weakened.push(
                "[unex.liaison] plain_beyond_loopback: the link listener may serve ws:// with no \
                 TLS beyond loopback"
                    .to_owned(),
            );
        }
        weakened
    }
}

fn provider_location(
    provider: &ProviderSettings,
    dir: Option<&Path>,
) -> Result<String, BootstrapError> {
    if let Some(location) = &provider.location {
        return Ok(location.clone());
    }
    match dir {
        Some(dir) => Ok(dir.display().to_string()),
        None => platform_config_dir().map(|dir| dir.display().to_string()),
    }
}

fn registry_location(
    registry: &RegistrySettings,
    provider: String,
    state_dir: impl FnOnce() -> Result<PathBuf, BootstrapError>,
) -> Result<String, BootstrapError> {
    if let Some(location) = &registry.location {
        return Ok(location.clone());
    }
    if is_sql_location(&provider) {
        return Ok(provider);
    }
    Ok(state_dir()?.join("registry").display().to_string())
}

fn registry_password<'a>(
    registry: &'a RegistrySettings,
    provider: &'a ProviderSettings,
) -> Option<&'a SecretRef> {
    match (&registry.password, &registry.location) {
        (Some(password), _) => Some(password),
        (None, None) => provider.password.as_ref(),
        (None, Some(_)) => None,
    }
}

/// A value read from a bootstrap file, with where it came from.
#[derive(Debug, Clone, Default)]
pub struct Located<T> {
    /// The value; its relative paths are already resolved against the file's directory.
    pub value: T,
    /// The file it was read from; `None` when no file was found and every key is a default.
    pub path: Option<PathBuf>,
    /// The tables and fields of the file left out because this release does not declare them
    /// (only a degraded read, [`Bootstrap::find_degraded`], leaves any out).
    pub refused: Vec<RefusedField>,
}

/// A table or field of a bootstrap file that a degraded read left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedField {
    /// The file it is in.
    pub file: PathBuf,
    /// Its dotted path in the file.
    pub field: String,
    /// Why it was left out: a rename names the new place.
    pub reason: String,
}

impl fmt::Display for RefusedField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}: `{}` {}",
            self.file.display(),
            self.field,
            self.reason
        )
    }
}

impl<T> Located<T> {
    /// The directory of the file it was read from.
    pub fn dir(&self) -> Option<&Path> {
        self.path.as_deref().and_then(Path::parent)
    }
}

/// Where a bootstrap file is looked for, in order; the first that exists is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPath {
    /// A path given on the command line; it must exist.
    pub explicit: Option<PathBuf>,
    /// The path the environment variable names; it must exist.
    pub variable: Option<(String, PathBuf)>,
    /// The places looked in otherwise, in order; a missing one is skipped.
    pub candidates: Vec<PathBuf>,
}

impl SearchPath {
    /// The search for `name` (such as [`FILE_NAME`]): `explicit`, then the path environment
    /// variable `variable` names, then `name` in the user's configuration directory
    /// ([`platform_config_dir`]), then in the system's ([`system_config_dir`]).
    pub fn new(name: &str, variable: &str, explicit: Option<&Path>) -> Self {
        let named = std::env::var_os(variable)
            .filter(|value| !value.is_empty())
            .map(|value| (variable.to_owned(), PathBuf::from(value)));
        let candidates = [platform_config_dir().ok(), system_config_dir()]
            .into_iter()
            .flatten()
            .map(|dir| dir.join(name))
            .collect();
        Self {
            explicit: explicit.map(Path::to_path_buf),
            variable: named,
            candidates,
        }
    }

    /// The file to read, or `None` when there is none and the defaults apply.
    ///
    /// # Errors
    ///
    /// `NotFound` when the command line or the environment names a file that does not
    /// exist.
    pub fn locate(&self) -> Result<Option<PathBuf>, BootstrapError> {
        let must_exist = |path: &Path, what: &str| {
            if path.is_file() {
                Ok(Some(path.to_path_buf()))
            } else {
                Err(BootstrapError::new(
                    io::ErrorKind::NotFound,
                    format!("{}, named by {what}, does not exist", path.display()),
                ))
            }
        };
        if let Some(path) = &self.explicit {
            return must_exist(path, "--config");
        }
        if let Some((variable, path)) = &self.variable {
            return must_exist(path, variable);
        }
        Ok(self.candidates.iter().find(|path| path.is_file()).cloned())
    }
}

/// The `[provider]` keys that are the `registry` record's `provider` table now.
const MOVED_PROVIDER_KEYS: [&str; 4] = [
    "loadout_bytes",
    "loadout_value_chars",
    "access_policy_bytes",
    "replace_retry",
];

/// Refuses a file that still holds the limits the `registry` record replaces, naming the record.
/// A file that cannot be read or parsed passes: [`read_file`] reports that.
fn refuse_moved_limits(path: &Path) -> Result<(), BootstrapError> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    let Ok(document) = format::parse(path, &text) else {
        return Ok(());
    };
    let Ok(document) = serde_json::to_value(guatiao_serde::Serializable::from(&document)) else {
        return Ok(());
    };
    let mut moved = Vec::new();
    if document
        .get("registry")
        .is_some_and(|registry| registry.get("limits").is_some())
    {
        moved.push("[registry.limits] is the `limits` of the `registry` record".to_owned());
    }
    if let Some(provider) = document.get("provider") {
        for key in MOVED_PROVIDER_KEYS {
            if provider.get(key).is_some() {
                moved.push(format!(
                    "[provider] {key} is `{key}` in the `provider` table of the `registry` record"
                ));
            }
        }
    }
    if moved.is_empty() {
        return Ok(());
    }
    Err(BootstrapError::invalid(
        path,
        format!(
            "{}; the Registry's and the configuration provider's limits are a record in the \
             configuration provider, applied while the program runs: remove them from this file \
             and set the `registry` record (`ai6ctl apply`, or Outer Office's Registry limits)",
            moved.join("; ")
        ),
    ))
}

/// The dotted path of the field `message` says is not declared, found in `document`.
/// The message names the field, and the whole path to it below the top.
fn undeclared_path(message: &str, document: &serde_json::Value) -> Option<Vec<String>> {
    let marker = "' is not a declared field";
    let end = message.find(marker)?;
    let name = message[..end].rsplit('\'').next()?;
    // Below the top the message names the whole path, joined by dots.
    let named: Vec<String> = name.split('.').map(str::to_owned).collect();
    if named.len() > 1
        && named
            .iter()
            .try_fold(document, |node, key| node.get(key.as_str()))
            .is_some()
    {
        return Some(named);
    }
    let mut paths = Vec::new();
    collect_paths(document, &mut Vec::new(), name, &mut paths);
    // A bare name is the top-level one, the shortest path that has it.
    paths.into_iter().min_by_key(Vec::len)
}

fn collect_paths(
    node: &serde_json::Value,
    at: &mut Vec<String>,
    name: &str,
    found: &mut Vec<Vec<String>>,
) {
    let Some(table) = node.as_object() else {
        return;
    };
    for (key, child) in table {
        at.push(key.clone());
        if key == name {
            found.push(at.clone());
        }
        collect_paths(child, at, name, found);
        at.pop();
    }
}

fn remove_path(document: &mut serde_json::Value, path: &[String]) -> bool {
    let Some((last, parents)) = path.split_last() else {
        return false;
    };
    let mut node = document;
    for key in parents {
        match node.get_mut(key.as_str()) {
            Some(child) => node = child,
            None => return false,
        }
    }
    node.as_object_mut()
        .is_some_and(|table| table.remove(last).is_some())
}

/// What `path` holds with every table or field this release does not declare taken out, and each
/// one named, when taking them out is all `first` needs; `None` for any other fault.
fn without_undeclared(
    path: &Path,
    first: &BootstrapError,
) -> Option<(Bootstrap, Vec<RefusedField>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let parsed = format::parse(path, &text).ok()?;
    let mut document = serde_json::to_value(guatiao_serde::Serializable::from(&parsed)).ok()?;
    let mut refused = Vec::new();
    let mut message = first.to_string();
    loop {
        let field = undeclared_path(&message, &document)?;
        if !remove_path(&mut document, &field) {
            return None;
        }
        let reason = match crate::directorates::m::config::RENAMED_TABLES
            .iter()
            .find(|(old, _)| field.len() == 1 && *old == field[0])
        {
            Some((old, new)) => format!("is not read here: `[{old}]` is now `[{new}]`"),
            None => "is not a declared field of this release and is ignored".to_owned(),
        };
        refused.push(RefusedField {
            file: path.to_owned(),
            field: field.join("."),
            reason,
        });
        match format::read_json::<Bootstrap>(&document) {
            Ok(value) => return Bootstrap::resolved(path, value).ok().map(|v| (v, refused)),
            Err(error) => message = error.to_string(),
        }
    }
}

/// Reads a bootstrap document of type `T` from `path`, in the format its extension names.
///
/// # Errors
///
/// `NotFound` or another I/O kind when the file cannot be read, `InvalidData` when it is not
/// valid in its format or has a key `T` does not know (the error names the key).
pub fn read_file<T: FromValue>(path: &Path) -> Result<T, BootstrapError> {
    Format::for_path(path)
        .map_err(|error| BootstrapError::new(io::ErrorKind::InvalidInput, error.to_string()))?;
    let text = std::fs::read_to_string(path).map_err(|error| {
        BootstrapError::new(error.kind(), format!("{}: {error}", path.display()))
    })?;
    format::read(path, &text).map_err(|error| BootstrapError::invalid(path, error))
}

/// Reads a PEM file of certificate authorities (`[unex] ca_file`, `ai6ctl --ca-file`): the DER of
/// each certificate in it, in file order. Anything else in the file is ignored.
///
/// # Errors
///
/// The I/O error's kind when the file cannot be read; `InvalidData` when its PEM is broken, it
/// holds no certificate, or a certificate cannot be parsed. Each message names `path`.
pub fn read_ca_file(path: &Path) -> Result<Vec<Vec<u8>>, BootstrapError> {
    let pem = std::fs::read(path).map_err(|error| {
        BootstrapError::new(error.kind(), format!("{}: {error}", path.display()))
    })?;
    let mut certificates = Vec::new();
    for certificate in CertificateDer::pem_slice_iter(&pem) {
        let certificate = certificate
            .map_err(|error| BootstrapError::invalid(path, format!("broken PEM: {error}")))?;
        // A TLS library would skip a certificate it cannot use as a root, which only shows
        // later as a refused connection.
        webpki::anchor_from_trusted_cert(&certificate).map_err(|error| {
            BootstrapError::invalid(path, format!("a certificate cannot be read: {error}"))
        })?;
        certificates.push(certificate.to_vec());
    }
    if certificates.is_empty() {
        return Err(BootstrapError::invalid(path, "holds no certificate"));
    }
    Ok(certificates)
}

/// A path from a file, resolved against the file's directory when relative.
fn beside(dir: &Path, path: &Path) -> PathBuf {
    if path.is_relative() {
        dir.join(path)
    } else {
        path.to_path_buf()
    }
}

/// A provider or Registry location from a file: a relative directory or `sqlite:` path is
/// resolved against the file's directory; a URL is left as it is.
fn location_beside(dir: &Path, location: &str) -> String {
    if location.starts_with("postgres://") || location.starts_with("postgresql://") {
        return location.to_owned();
    }
    for prefix in ["sqlite://", "sqlite:"] {
        if let Some(path) = location.strip_prefix(prefix) {
            let (path, query) = path
                .split_once('?')
                .map_or((path, None), |(p, q)| (p, Some(q)));
            let resolved = beside(dir, Path::new(path));
            let mut resolved = format!("sqlite:{}", resolved.display());
            if let Some(query) = query {
                resolved.push('?');
                resolved.push_str(query);
            }
            return resolved;
        }
    }
    beside(dir, Path::new(location)).display().to_string()
}

/// Whether `location` names a SQL database rather than a directory.
pub fn is_sql_location(location: &str) -> bool {
    location.starts_with("sqlite:")
        || location.starts_with("postgres://")
        || location.starts_with("postgresql://")
}

impl ProviderSettings {
    fn resolve(&mut self, dir: &Path) {
        if let Some(location) = &self.location {
            self.location = Some(location_beside(dir, location));
        }
        self.password = self.password.take().map(|secret| secret.relative_to(dir));
    }

    /// The poll interval: [`DEFAULT_POLL`] unless the file says otherwise.
    pub fn poll(&self) -> Duration {
        self.poll.map_or(DEFAULT_POLL, |seconds| seconds.0)
    }

    /// How start keeps trying to open the provider and the Registry.
    ///
    /// # Errors
    /// When `retry_factor` is not a finite number, or is negative.
    pub fn start_retry(&self) -> Result<StartRetry, String> {
        StartRetry::new(
            self.retry_first.map_or(StartRetry::DEFAULT_FIRST, |s| s.0),
            self.retry_factor.unwrap_or(StartRetry::DEFAULT_FACTOR),
            self.retry_longest
                .map_or(StartRetry::DEFAULT_LONGEST, |s| s.0),
            self.retry_for.map(|s| s.0),
        )
    }
}

impl RegistrySettings {
    fn resolve(&mut self, dir: &Path) {
        if let Some(location) = &self.location {
            self.location = Some(location_beside(dir, location));
        }
        self.password = self.password.take().map(|secret| secret.relative_to(dir));
    }

    /// The Headquarters lease: [`DEFAULT_LEASE`](crate::DEFAULT_LEASE) unless the file says
    /// otherwise.
    pub fn headquarters_lease(&self) -> Duration {
        self.headquarters_lease.map_or(
            crate::directorates::registry::store::DEFAULT_LEASE,
            |seconds| seconds.0,
        )
    }

    /// How long a SQLite connection waits for another's lock: 30 s unless the file says
    /// otherwise.
    pub fn sqlite_busy_timeout(&self) -> Duration {
        self.sqlite_busy_timeout
            .map_or(DEFAULT_SQLITE_BUSY_TIMEOUT, |seconds| seconds.0)
    }
}

/// How long a SQLite connection waits for another's lock when the file says nothing: a slow
/// disk or a busy CI runner must not turn into a refused write.
pub(crate) const DEFAULT_SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// The line for a `[registry] sqlite_busy_timeout` looser than its default.
fn limit_weakenings(registry: &RegistrySettings) -> Vec<String> {
    let mut weakened = Vec::new();
    if registry.sqlite_busy_timeout() > DEFAULT_SQLITE_BUSY_TIMEOUT {
        weakened.push(format!(
            "registry.sqlite_busy_timeout {} is looser than the default {}",
            registry.sqlite_busy_timeout().as_secs_f64(),
            DEFAULT_SQLITE_BUSY_TIMEOUT.as_secs_f64()
        ));
    }
    weakened
}

impl PluginSettings {
    fn resolve(&mut self, dir: &Path) {
        for path in &mut self.paths {
            *path = beside(dir, path);
        }
    }

    /// [`PluginSettings::keep_verified`], or its default.
    pub fn keep_verified(&self) -> KeepVerified {
        self.keep_verified.unwrap_or_default()
    }
}

impl Bootstrap {
    /// Finds the bootstrap file ([`SearchPath`] for [`FILE_NAME`] and [`CONFIG_ENV`]) and
    /// reads it; with none, every key at its default.
    ///
    /// # Errors
    ///
    /// As [`SearchPath::locate`] and [`Bootstrap::read`].
    pub fn find(explicit: Option<&Path>) -> Result<Located<Self>, BootstrapError> {
        Self::find_in(&SearchPath::new(FILE_NAME, CONFIG_ENV, explicit))
    }

    /// As [`Bootstrap::find`], along a given search path.
    ///
    /// # Errors
    ///
    /// As [`Bootstrap::find`].
    pub fn find_in(search: &SearchPath) -> Result<Located<Self>, BootstrapError> {
        match search.locate()? {
            Some(path) => Ok(Located {
                value: Self::read(&path)?,
                path: Some(path),
                refused: Vec::new(),
            }),
            None => Ok(Located::default()),
        }
    }

    /// Reads the bootstrap file at `path`, resolving its relative paths against its
    /// directory.
    ///
    /// # Errors
    ///
    /// As [`read_file`]; and `InvalidData` when `[unex] url` is empty.
    pub fn read(path: &Path) -> Result<Self, BootstrapError> {
        refuse_moved_limits(path)?;
        Self::resolved(path, read_file(path)?)
    }

    /// As [`Bootstrap::find`], but a table or field the file has and this release does not
    /// declare is left out and named in [`Located::refused`], so the program starts degraded
    /// instead of refusing to start. Any other fault is as [`Bootstrap::find`] reports it.
    ///
    /// # Errors
    ///
    /// As [`Bootstrap::find`], for everything but an undeclared field.
    pub fn find_degraded(explicit: Option<&Path>) -> Result<Located<Self>, BootstrapError> {
        Self::find_degraded_in(&SearchPath::new(FILE_NAME, CONFIG_ENV, explicit))
    }

    /// As [`Bootstrap::find_degraded`], along a given search path.
    ///
    /// # Errors
    ///
    /// As [`Bootstrap::find_degraded`].
    pub fn find_degraded_in(search: &SearchPath) -> Result<Located<Self>, BootstrapError> {
        let Some(path) = search.locate()? else {
            return Ok(Located::default());
        };
        match Self::read(&path) {
            Ok(value) => Ok(Located {
                value,
                path: Some(path),
                refused: Vec::new(),
            }),
            Err(first) => match without_undeclared(&path, &first) {
                Some((value, refused)) => Ok(Located {
                    value,
                    path: Some(path),
                    refused,
                }),
                None => Err(first),
            },
        }
    }

    fn resolved(path: &Path, mut value: Self) -> Result<Self, BootstrapError> {
        let dir = path.parent().unwrap_or(Path::new("."));
        value.provider.resolve(dir);
        value.registry.resolve(dir);
        let station = &mut value.station;
        station.state_dir = station.state_dir.take().map(|state| beside(dir, &state));
        station.identity.dir = station.identity.dir.take().map(|id| beside(dir, &id));
        station.secrets.dir = station.secrets.dir.take().map(|kept| beside(dir, &kept));
        station.plugins.resolve(dir);
        let unex = &mut value.unex;
        if unex.url.as_deref().is_some_and(|url| url.trim().is_empty()) {
            return Err(BootstrapError::invalid(path, "[unex] url is empty"));
        }
        unex.ca_file = unex.ca_file.take().map(|file| beside(dir, &file));
        unex.station_token = unex
            .station_token
            .take()
            .map(|token| token.relative_to(dir));
        unex.proxy_secret = unex
            .proxy_secret
            .take()
            .map(|secret| secret.relative_to(dir));
        unex.factor_key = unex.factor_key.take().map(|key| key.relative_to(dir));
        unex.state_dir = unex.state_dir.take().map(|state| beside(dir, &state));
        unex.pages.dir = unex.pages.dir.take().map(|pages| beside(dir, &pages));
        unex.plugins.resolve(dir);
        for (what, secret) in [
            ("[provider] password", &value.provider.password),
            ("[registry] password", &value.registry.password),
            ("[unex] station_token", &value.unex.station_token),
            ("[unex] proxy_secret", &value.unex.proxy_secret),
            ("[unex] factor_key", &value.unex.factor_key),
        ] {
            if let Some(SecretRef::Named(_)) = secret {
                return Err(BootstrapError::invalid(
                    path,
                    format!(
                        "{what} names a [secret.<name>], which is read only from the \
                         configuration provider; name its provider here"
                    ),
                ));
            }
        }
        Ok(value)
    }
}

impl Located<Bootstrap> {
    /// The Station's state directory: `[station] state_dir`, else [`platform_state_dir`].
    ///
    /// # Errors
    ///
    /// `NotFound` when neither is set and the platform's cannot be determined.
    pub fn state_dir(&self) -> Result<PathBuf, BootstrapError> {
        match &self.value.station.state_dir {
            Some(dir) => Ok(dir.clone()),
            None => platform_state_dir(),
        }
    }

    /// The configuration provider's location: `[provider] location`, else the directory
    /// holding the bootstrap file, else [`platform_config_dir`].
    ///
    /// # Errors
    ///
    /// `NotFound` when none can be determined.
    pub fn provider_location(&self) -> Result<String, BootstrapError> {
        provider_location(&self.value.provider, self.dir())
    }

    /// The Registry's location: `[registry] location`, else the provider's database when the
    /// provider is SQL, else `registry` in the state directory.
    ///
    /// # Errors
    ///
    /// As [`state_dir`](Self::state_dir) and [`provider_location`](Self::provider_location).
    pub fn registry_location(&self) -> Result<String, BootstrapError> {
        registry_location(&self.value.registry, self.provider_location()?, || {
            self.state_dir()
        })
    }

    /// The Registry's password: `[registry] password`, else the provider's when the Registry
    /// is the provider's database.
    pub fn registry_password(&self) -> Option<&SecretRef> {
        registry_password(&self.value.registry, &self.value.provider)
    }

    /// The identity directory: `[station.identity] dir`, else the state directory.
    ///
    /// # Errors
    ///
    /// As [`state_dir`](Self::state_dir).
    pub fn identity_dir(&self) -> Result<PathBuf, BootstrapError> {
        match &self.value.station.identity.dir {
            Some(dir) => Ok(dir.clone()),
            None => self.state_dir(),
        }
    }

    /// The secrets directory: `[station.secrets] dir`, else `secrets` beside the bootstrap file,
    /// else in [`platform_config_dir`].
    ///
    /// # Errors
    ///
    /// `NotFound` when none can be determined.
    pub fn secrets_dir(&self) -> Result<PathBuf, BootstrapError> {
        if let Some(dir) = &self.value.station.secrets.dir {
            return Ok(dir.clone());
        }
        match self.dir() {
            Some(dir) => Ok(dir.join("secrets")),
            None => platform_config_dir().map(|dir| dir.join("secrets")),
        }
    }

    /// The Station's listener: `[station] listen`, else [`DEFAULT_LISTEN`].
    pub fn listen(&self) -> SocketAddr {
        self.value.station.listen.unwrap_or(DEFAULT_LISTEN)
    }

    /// What the file gives up against the defaults for a Station and the `ai6` command, worded for
    /// a log line: each secret that is read from the environment or written inline, and each
    /// `[registry]` or `[provider]` limit looser than its default.
    pub fn weakenings(&self) -> Vec<String> {
        let mut weakened = Vec::new();
        let mut secret = |what: &str, secret: Option<&SecretRef>| {
            if let Some(weakening) = secret.and_then(SecretRef::weakening) {
                weakened.push(format!("the {what} is {weakening}"));
            }
        };
        secret("provider password", self.value.provider.password.as_ref());
        secret("Registry password", self.value.registry.password.as_ref());
        secret(
            "Universal Exports token",
            self.value.unex.station_token.as_ref(),
        );
        weakened.extend(limit_weakenings(&self.value.registry));
        if self.value.unex.ca_file.is_some() {
            weakened.push(
                "[unex] ca_file trusts its certificates for Universal Exports besides the public \
                 roots"
                    .to_owned(),
            );
        }
        weakened
    }
}

fn environment(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

fn home() -> Option<PathBuf> {
    environment("HOME")
        .or_else(|| environment("USERPROFILE"))
        .map(PathBuf::from)
}

/// The user's AI6 configuration directory: `XDG_CONFIG_HOME/ai6`, `%APPDATA%\ai6` on
/// Windows, else `~/.config/ai6`.
///
/// # Errors
///
/// `NotFound` when no home directory can be determined.
pub fn platform_config_dir() -> Result<PathBuf, BootstrapError> {
    if let Some(path) = environment("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(path).join("ai6"));
    }
    #[cfg(windows)]
    if let Some(path) = environment("APPDATA") {
        return Ok(PathBuf::from(path).join("ai6"));
    }
    home()
        .map(|home| home.join(".config").join("ai6"))
        .ok_or_else(|| {
            BootstrapError::new(
                io::ErrorKind::NotFound,
                "could not determine the user's configuration directory",
            )
        })
}

/// The system's AI6 configuration directory: `/etc/ai6` on Unix, `%ProgramData%\ai6` on
/// Windows; `None` where there is none.
pub fn system_config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    return environment("ProgramData").map(|path| PathBuf::from(path).join("ai6"));
    #[cfg(not(windows))]
    Some(PathBuf::from("/etc/ai6"))
}

/// The platform's AI6 state directory: `%LOCALAPPDATA%\AI6` on Windows, else
/// `XDG_STATE_HOME/AI6` or `~/.local/state/AI6`.
///
/// # Errors
///
/// `NotFound` when no home directory can be determined.
pub fn platform_state_dir() -> Result<PathBuf, BootstrapError> {
    #[cfg(windows)]
    if let Some(path) = environment("LOCALAPPDATA") {
        return Ok(PathBuf::from(path).join("AI6"));
    }
    environment("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".local").join("state")))
        .map(|base| base.join("AI6"))
        .ok_or_else(|| {
            BootstrapError::new(
                io::ErrorKind::NotFound,
                "could not determine AI6's state directory",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::m::assistant::AssistantSettings;
    use crate::directorates::m::config::{StationRuntime, UnexRecord};
    use crate::directorates::m::roster::RosterSettings;

    fn from_toml<T: FromValue>(text: &str) -> Result<T, String> {
        format::read(Path::new("a.toml"), text).map_err(|error| error.to_string())
    }

    #[test]
    fn a_secret_reference_reads_a_file_variable_or_inline_value_and_hides_it() {
        #[derive(FromValue)]
        struct Holder {
            s: SecretRef,
        }
        let secret = |text: &str| from_toml::<Holder>(text).map(|holder| holder.s);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("token"), "s3cret\r\n").unwrap();
        let file = secret("s = { provider = \"file\", key = \"token\" }")
            .unwrap()
            .relative_to(dir.path());
        assert_eq!(file.read().unwrap().as_str(), "s3cret");
        assert_eq!(file.weakening(), None);
        assert_eq!(
            SecretRef::from_value(&file.to_value().unwrap()).unwrap(),
            file
        );

        let inline = secret("s = { provider = \"inline\", value = \"hunter2\" }").unwrap();
        assert!(!format!("{inline:?}").contains("hunter2"));
        assert!(inline.weakening().unwrap().contains("inline"));
        assert_eq!(inline.read().unwrap().as_str(), "hunter2");
        assert!(
            inline.to_value().is_err(),
            "an inline secret is never written out"
        );

        let env =
            secret("s = { provider = \"env\", key = \"AI6_TEST_NO_SUCH_VARIABLE\" }").unwrap();
        assert!(
            env.weakening()
                .unwrap()
                .contains("AI6_TEST_NO_SUCH_VARIABLE")
        );
        assert_eq!(env.read().unwrap_err().kind(), io::ErrorKind::NotFound);

        let named = secret("s = { secret = \"db\" }").unwrap();
        assert_eq!(named, SecretRef::Named("db".to_owned()));
        assert_eq!(named.read().unwrap_err().kind(), io::ErrorKind::Unsupported);
        let elsewhere =
            secret("s = { provider = \"vault\", key = \"db\", mount = \"m\" }").unwrap();
        assert_eq!(
            elsewhere.read().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );

        for refused in [
            "s = { provider = \"file\", key = \"hunter2\", env = \"B\" }",
            "s = { provider = \"file\", key = \"x\", value = \"hunter2\" }",
            "s = { provider = \"env\", key = \"1hunter2\" }",
            "s = { provider = \"inline\", value = \"\" }",
            "s = { provider = \"inline\", value = \"hunter2\", other = 1 }",
            "s = { secret = \"hunter2\", key = \"k\" }",
            "s = { key = \"hunter2\" }",
            "s = { file = \"hunter2\" }",
            "s = \"hunter2\"",
            "s = {}",
            "s = 12345",
        ] {
            let refusal = secret(refused).map(|_| ()).unwrap_err();
            assert!(refusal.contains("'s'"), "{refused}: {refusal}");
            assert!(!refusal.contains("hunter2"), "{refused}: {refusal}");
        }
    }

    fn located(text: &str) -> Located<Bootstrap> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, text).unwrap();
        Bootstrap::find(Some(&path)).unwrap()
    }

    #[test]
    fn no_report_clearance_or_marking_list_is_a_registry_limit() {
        // Who is cleared for what, and the marking lists, are the Registry's and the roster's.
        let reports = crate::settings::schema("record.registry.limits.reports").unwrap();
        let keys = reports["properties"].as_object().unwrap();
        for key in ["clearances", "classifications", "handlings", "priorities"] {
            assert!(!keys.contains_key(key), "{key} is a registry limit");
            let record = serde_json::json!({ "limits": { "reports": { key: [] } } });
            assert!(
                crate::directorates::m::records::from_json::<crate::RegistryRecord>(&record)
                    .is_err(),
                "{key} is accepted"
            );
        }
        assert!(
            crate::settings::schema("reports").is_none(),
            "no [reports] section"
        );
    }

    #[test]
    fn a_file_holding_the_limits_the_registry_record_replaced_is_refused_naming_it() {
        for text in [
            "[registry.limits.runs]\nrecords = 5\n",
            "[provider]\nloadout_bytes = 5\n",
            "[provider]\nlocation = \"x\"\nreplace_retry = 9\n",
            "[provider]\naccess_policy_bytes = \"none\"\n[registry.limits.held]\nresults = 100\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(FILE_NAME);
            std::fs::write(&path, text).unwrap();
            let refusal = Bootstrap::find(Some(&path)).unwrap_err().to_string();
            assert!(
                refusal.contains("the `registry` record"),
                "{text:?}: {refusal}"
            );
        }
        let kept = located(
            "[provider]\nlocation = \"x\"\npoll = 3\n[registry]\nheadquarters_lease = 30\n",
        );
        assert!(kept.value.provider.location.is_some());
    }

    #[test]
    fn how_long_a_replacement_waits_is_a_record_setting_and_is_no_weakening() {
        let record = |value: serde_json::Value| {
            crate::directorates::m::records::from_json::<crate::RegistryRecord>(&value).unwrap()
        };
        assert_eq!(
            record(serde_json::json!({})).provider.replace_retry,
            crate::bounds::TimeLimit::secs(2)
        );
        let set = record(serde_json::json!({ "provider": { "replace_retry": 9 } }));
        assert_eq!(
            set.provider.replace_retry,
            crate::bounds::TimeLimit::secs(9)
        );
        assert!(set.weakenings().is_empty());
    }

    #[test]
    fn a_table_or_field_this_release_does_not_declare_is_left_out_and_named() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "[registry]\nheadquarters_lease = 30\n\
             [watch.\"operation:X\"]\nagent = \"007\"\n\
             [station]\nbogus = 1\nid = \"hq\"\n",
        )
        .unwrap();
        let refusal = Bootstrap::find(Some(&path)).unwrap_err().to_string();
        assert!(
            refusal.contains("watch"),
            "the strict read still refuses: {refusal}"
        );

        let degraded = Bootstrap::find_degraded(Some(&path)).unwrap();
        let named: Vec<(&str, &str)> = degraded
            .refused
            .iter()
            .map(|field| (field.field.as_str(), field.reason.as_str()))
            .collect();
        assert_eq!(named.len(), 2, "{named:?}");
        assert!(
            named.iter().any(|(field, reason)| *field == "watch"
                && reason.contains("`[watch]` is now `[charge]`")),
            "{named:?}"
        );
        assert!(
            named.iter().any(|(field, _)| *field == "station.bogus"),
            "{named:?}"
        );
        assert!(degraded.refused.iter().all(|field| field.file == path));
        assert_eq!(
            degraded.value.station.id.as_deref(),
            Some("hq"),
            "the rest is read"
        );
        assert_eq!(
            degraded.value.registry.headquarters_lease(),
            std::time::Duration::from_secs(30)
        );

        // Anything but an undeclared field is still refused.
        std::fs::write(&path, "[station]\nid = 3\n").unwrap();
        assert!(Bootstrap::find_degraded(Some(&path)).is_err());
        std::fs::write(&path, "[station]\nid = \"a\"\n").unwrap();
        assert!(
            Bootstrap::find_degraded(Some(&path))
                .unwrap()
                .refused
                .is_empty()
        );
    }

    #[test]
    fn the_record_reports_its_loosened_limits() {
        let record = crate::directorates::m::records::from_json::<crate::RegistryRecord>(
            &serde_json::json!({
                "provider": { "access_policy_bytes": null },
                "limits": { "held": { "results": 100 } },
            }),
        )
        .unwrap();
        assert_eq!(record.limits.held.results, crate::bounds::Limit::at(100));
        assert_eq!(
            record.weakenings(),
            ["registry.provider.access_policy_bytes none is looser than the default 1048576"]
        );
    }
    #[test]
    fn the_gateway_reads_the_proxy_secret_floor_and_reports_a_lower_one() {
        let default = located("");
        assert_eq!(default.proxy_secret_min_bytes(), 32);
        assert!(default.unex_weakenings().is_empty());
        let lowered = located("[unex]\nproxy_secret_min_bytes = 8\n");
        assert_eq!(lowered.proxy_secret_min_bytes(), 8);
        assert_eq!(
            lowered.unex_weakenings(),
            ["proxy_secret_min_bytes 8 is looser than the default 32"]
        );
    }

    #[test]
    fn the_gateway_reads_the_factor_key_floor_and_reports_a_lower_one() {
        let default = located("");
        assert_eq!(default.factor_key_min_bytes(), 32);
        let lowered = located("[unex]\nfactor_key_min_bytes = 8\n");
        assert_eq!(lowered.factor_key_min_bytes(), 8);
        assert_eq!(
            lowered.unex_weakenings(),
            ["factor_key_min_bytes 8 is looser than the default 32"]
        );
    }

    /// Every place a person writes a value, as `(path, its schema, whether it must be written)`.
    fn writable<'a>(
        path: &str,
        node: &'a serde_json::Value,
        found: &mut Vec<(String, &'a serde_json::Value, bool)>,
    ) {
        let required = |key: &str| {
            node.get("required")
                .and_then(|keys| keys.as_array())
                .is_some_and(|keys| keys.iter().any(|name| name == key))
        };
        if let Some(properties) = node.get("properties").and_then(|p| p.as_object()) {
            for (key, field) in properties {
                let at = format!("{path}.{key}");
                found.push((at.clone(), field, required(key)));
                writable(&at, field, found);
            }
        }
        if let Some(arms) = node.get("anyOf").and_then(|arms| arms.as_array()) {
            for arm in arms {
                writable(path, arm, found);
            }
        }
    }

    fn schema_of<T: Schema>() -> serde_json::Value {
        let schema = T::schema().unwrap();
        serde_json::to_value(guatiao_serde::Serializable::from(&schema)).unwrap()
    }

    /// The fields of `T` a person writes with no title, and those they may leave out with neither
    /// a schema default nor a description saying what the default is.
    fn undeclared<T: Schema>() -> Vec<String> {
        let schema = schema_of::<T>();
        let mut found = Vec::new();
        writable("", &schema, &mut found);
        found
            .into_iter()
            .filter(|(_, field, required)| {
                let says = |key: &str, words: &str| {
                    field
                        .get(key)
                        .and_then(|text| text.as_str())
                        .is_some_and(|text| text.contains(words))
                };
                !says("title", "")
                    || !(*required
                        || field.get("default").is_some()
                        || says("description", "Default:"))
            })
            .map(|(path, _, _)| path)
            .collect()
    }

    #[test]
    fn every_section_a_person_writes_declares_its_titles_and_defaults() {
        let schema = schema_of::<Bootstrap>();
        let mut found = Vec::new();
        writable("", &schema, &mut found);
        assert!(found.len() > 50, "the walk reached {}", found.len());
        // The Registry's limits alone are about a hundred; a walk that stopped early finds nothing.
        let mut registry = Vec::new();
        let registry_schema = schema_of::<crate::RegistryRecord>();
        writable("", &registry_schema, &mut registry);
        assert!(registry.len() > 100, "the walk reached {}", registry.len());
        assert_eq!(undeclared::<Bootstrap>(), Vec::<String>::new());
        assert_eq!(undeclared::<crate::RegistryRecord>(), Vec::<String>::new());
        assert_eq!(undeclared::<StationRuntime>(), Vec::<String>::new());
        assert_eq!(undeclared::<UnexRecord>(), Vec::<String>::new());
        assert_eq!(undeclared::<AssistantSettings>(), Vec::<String>::new());
        assert_eq!(undeclared::<RosterSettings>(), Vec::<String>::new());
        let mut station = Vec::new();
        let station_schema = schema_of::<StationRuntime>();
        writable("", &station_schema, &mut station);
        // Twenty tables of a few keys each; a walk that stopped at the record's own keys is short.
        assert!(station.len() > 130, "the walk reached {}", station.len());

        // The check itself, on one field of each kind it refuses.
        #[derive(ToValue, FromValue, Schema)]
        struct Undeclared {
            /// Nothing says what this one defaults to.
            #[schema(title = "Titled")]
            no_default: Option<String>,
            /// Default: it has one, and no title.
            no_title: Option<String>,
            /// Default: it has both.
            #[schema(title = "Both")]
            both: Option<String>,
            /// It must be written, so it needs no default.
            #[schema(title = "Written")]
            written: String,
        }
        assert_eq!(
            undeclared::<Undeclared>(),
            [".no_default".to_owned(), ".no_title".to_owned()]
        );
    }

    /// Every key `ai6.cfg` accepts, with why it is read before the configuration provider is
    /// reached. A runtime setting does not belong here: it is a record, edited live. A new key
    /// fails `the_bootstrap_holds_only_what_reaches_the_database` until it is listed with its reason.
    const BOOTSTRAP_KEYS: &[(&str, &str)] = &[
        (
            ".provider",
            "the table that says where the configuration provider is",
        ),
        (".provider.location", "where the configuration provider is"),
        (
            ".provider.password",
            "the database password, needed to connect",
        ),
        (
            ".provider.poll",
            "how often a process asks the provider for changes, set before the first ask",
        ),
        (
            ".provider.retry_first",
            "the wait before reopening a provider that is not up yet, set before it opens",
        ),
        (".provider.retry_factor", "growth of that wait"),
        (".provider.retry_longest", "longest of those waits"),
        (
            ".provider.retry_for",
            "how long to keep trying to open the provider",
        ),
        (".registry", "the table that says where the Registry is"),
        (".registry.location", "where the Registry is"),
        (
            ".registry.password",
            "the Registry database's password, needed to connect",
        ),
        (
            ".registry.headquarters_lease",
            "the lease is taken while starting, before any record is read",
        ),
        (
            ".registry.sqlite_busy_timeout",
            "applies to the connection as it opens",
        ),
        (".station", "the table naming this Station's process"),
        (".station.id", "the Station's own identity"),
        (".station.state_dir", "the host's state directory"),
        (".station.listen", "a bound listener has one address"),
        (
            ".station.plugins",
            "the table for provider libraries loaded at start",
        ),
        (
            ".station.plugins.paths",
            "where libraries are found, before any is loaded",
        ),
        (
            ".station.plugins.profile",
            "how libraries are verified, before any is loaded",
        ),
        (
            ".station.plugins.keep_verified",
            "verified copies of libraries are made at load",
        ),
        (
            ".station.identity",
            "the table for the Station's certificate identity",
        ),
        (
            ".station.identity.dir",
            "the identity directory, read before the Station can sign in",
        ),
        (
            ".station.peers",
            "the table for the listener other Stations pair and speak through",
        ),
        (
            ".station.peers.listen",
            "a bound listener has one address, and the invitation must be reachable before any record is",
        ),
        (
            ".station.peers.invitation",
            "the pairing desk is built once, while the listener starts",
        ),
        (
            ".station.peers.device",
            "the pairing desk is built once, while the listener starts",
        ),
        (
            ".station.peers.pin",
            "the pairing desk is built once, while the listener starts",
        ),
        (
            ".station.peers.pin_ttl",
            "the pairing desk is built once, while the listener starts",
        ),
        (
            ".station.peers.device_ttl",
            "the pairing desk is built once, while the listener starts",
        ),
        (
            ".station.peers.pin_attempts",
            "the pairing desk is built once, while the listener starts",
        ),
        (
            ".station.peers.max_connections",
            "the listener's accept loop is sized when it binds",
        ),
        (
            ".station.peers.handshake_timeout",
            "applies to each connection from the first accept",
        ),
        (".station.secrets", "the table for the host's secret files"),
        (
            ".station.secrets.dir",
            "the secrets directory, read before any record is",
        ),
        (".unex", "the table for the gateway process"),
        (".unex.url", "where a Station finds the gateway"),
        (
            ".unex.ca_file",
            "the CA a process trusts when it reaches the gateway",
        ),
        (
            ".unex.station_token",
            "the credential a Station presents to the gateway",
        ),
        (".unex.listen", "a bound listener has one address"),
        (
            ".unex.public_origin",
            "the origin the gateway is reached at, fixed while it runs",
        ),
        (
            ".unex.proxy_secret",
            "a secret reference read when the gateway starts",
        ),
        (
            ".unex.proxy_secret_min_bytes",
            "the floor for that secret, checked as it is read",
        ),
        (
            ".unex.factor_key",
            "a secret reference read when the gateway starts",
        ),
        (
            ".unex.factor_key_min_bytes",
            "the floor for that key, checked as it is read",
        ),
        (".unex.state_dir", "the gateway's state directory"),
        (
            ".unex.plugins",
            "the table for sign-in libraries loaded at start",
        ),
        (
            ".unex.plugins.paths",
            "where libraries are found, before any is loaded",
        ),
        (
            ".unex.plugins.profile",
            "how libraries are verified, before any is loaded",
        ),
        (
            ".unex.plugins.keep_verified",
            "verified copies of libraries are made at load",
        ),
        (".unex.access", "the table for the first chief"),
        (
            ".unex.access.chief",
            "seeds an empty access policy, so a lost policy cannot lock everyone out",
        ),
        (".unex.pages", "the table for the pages' own server"),
        (".unex.pages.dir", "the pages directory, created at start"),
        (
            ".unex.pages.origin",
            "the pages' origin, fixed while the gateway runs",
        ),
        (".unex.pages.listen", "a bound listener has one address"),
        (".unex.tls", "the table for the gateway's own certificate"),
        (
            ".unex.tls.certificate",
            "the certificate the listener is bound with",
        ),
        (".unex.tls.key", "the key the listener is bound with"),
        (".unex.liaison", "the table for the link listener"),
        (".unex.liaison.listen", "a bound listener has one address"),
        (
            ".unex.liaison.identity",
            "the link key, read when the listener starts",
        ),
        (".unex.liaison.poll", "the link's pace, read when it starts"),
        (
            ".unex.liaison.max_links",
            "slots allocated when the listener starts",
        ),
        (
            ".unex.liaison.plain_beyond_loopback",
            "decides how the listener binds",
        ),
        (".unex.liaison.peer", "peers the link dials when it starts"),
    ];

    #[test]
    fn the_bootstrap_holds_only_what_reaches_the_database() {
        let schema = schema_of::<Bootstrap>();
        let mut found = Vec::new();
        writable("", &schema, &mut found);
        // `oo` is Outer Office's own display preferences on this host, free-form here; a secret
        // reference's own fields (`provider`, `key`, `secret`) are one key, the reference.
        let references = [
            ".provider.password",
            ".registry.password",
            ".unex.factor_key",
            ".unex.proxy_secret",
            ".unex.station_token",
        ];
        let mut keys: Vec<&str> = found
            .iter()
            .map(|(path, _, _)| path.as_str())
            .filter(|path| *path != ".oo" && !path.starts_with(".oo."))
            .filter(|path| {
                !references.iter().any(|reference| {
                    path.strip_prefix(reference)
                        .is_some_and(|rest| rest.starts_with('.'))
                })
            })
            .collect();
        keys.sort_unstable();
        keys.dedup();
        let mut listed: Vec<&str> = BOOTSTRAP_KEYS.iter().map(|(path, _)| *path).collect();
        listed.sort_unstable();
        assert_eq!(
            keys, listed,
            "a bootstrap key was added or removed: a setting read while running is a record of the \
             configuration provider, not a key here; list a true bootstrap key in BOOTSTRAP_KEYS \
             with its reason"
        );
    }

    #[test]
    fn no_setting_is_required_by_the_file_itself() {
        let schema = schema_of::<Bootstrap>();
        fn required(path: &str, node: &serde_json::Value, found: &mut Vec<String>) {
            if node.get("required").is_some_and(|keys| {
                keys.as_array().is_some_and(|keys| !keys.is_empty()) && !path.contains("oo")
            }) {
                found.push(path.to_owned());
            }
            if let Some(properties) = node.get("properties").and_then(|p| p.as_object()) {
                for (key, field) in properties {
                    required(&format!("{path}.{key}"), field, found);
                }
            }
        }
        let mut found = Vec::new();
        required("", &schema, &mut found);
        assert_eq!(found, Vec::<String>::new());
        Bootstrap::from_value(&format::parse(Path::new("a.toml"), "").unwrap()).unwrap();
    }

    #[test]
    fn relative_paths_and_locations_resolve_beside_the_file() {
        let dir = Path::new("/srv/ai6");
        assert_eq!(
            location_beside(dir, "config"),
            dir.join("config").display().to_string()
        );
        assert_eq!(
            location_beside(dir, "sqlite:ai6.db?mode=rw"),
            format!("sqlite:{}?mode=rw", dir.join("ai6.db").display())
        );
        assert_eq!(
            location_beside(dir, "postgres://db/ai6"),
            "postgres://db/ai6"
        );
    }
}
