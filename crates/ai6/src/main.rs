use ai6::station::settings_status::{SettingsNotice, log};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use ai6::bootstrap::{Bootstrap, Located, SecretRef, is_sql_location};
use ai6::station::identity;
use ai6::station::pairing_wire::{DeskDevice, DeskPin, DeskRefusal, DeskStatus};
use clap::{Args, Parser, Subcommand, ValueEnum};

mod dial;
mod station_rotation;

#[derive(Debug, Parser)]
#[command(
    name = "ai6",
    version,
    about = "The AI6 Mission daemon",
    after_help = "Settings needed before the configuration provider is reached come from ai6.cfg: --config, else AI6_CONFIG, else ai6.cfg in the user's then the system's configuration directory. Universal Exports publication is its [unex] url and station_token."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the daemon's private local service.
    Serve(Box<ServeArgs>),
    /// Print or create this station's certificate identity.
    Identity {
        #[command(flatten)]
        bootstrap: BootstrapArg,
    },
    /// Manage pinned station certificates.
    Peer {
        #[command(flatten)]
        bootstrap: BootstrapArg,
        #[command(subcommand)]
        command: PeerCommand,
    },
    /// The token every request to this Station's `/internal` API carries.
    ApiToken {
        #[command(flatten)]
        bootstrap: BootstrapArg,
        #[command(subcommand)]
        command: ApiTokenCommand,
    },
    /// Authorize or revoke standing orders (sleepers) of the configured Operations.
    Sleeper {
        #[command(flatten)]
        bootstrap: BootstrapArg,
        #[command(subcommand)]
        command: SleeperCommand,
    },
    /// List, add or release Agent quarantines in the shared Registry.
    Quarantine {
        #[command(flatten)]
        bootstrap: BootstrapArg,
        #[command(subcommand)]
        command: QuarantineCommand,
    },
    /// Harness logins kept sealed in the Registry: add one from this host, change which Stations
    /// hold it, forget it.
    Pools {
        #[command(flatten)]
        bootstrap: BootstrapArg,
        #[command(subcommand)]
        command: PoolsCommand,
    },
    /// Who may write the Registry's scope-key records and secret requests: the root a person
    /// trusts, M's key and the certificates between them.
    SecretTrust {
        #[command(flatten)]
        bootstrap: BootstrapArg,
        #[command(subcommand)]
        command: SecretTrustCommand,
    },
    /// The bootstrap file this command reads.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// The field runner: supervise agent harnesses on this host so Runs outlive their Station.
    Runner {
        #[command(subcommand)]
        command: RunnerCommand,
    },
    /// Fit out the Theaters declared in the `theaters` file or the roster.
    Theater {
        #[command(subcommand)]
        command: TheaterCommand,
    },
    /// What a harness's hook runs in remote-hands mode: it answers one tool call of the harness, or runs one command in the
    /// Theater, through the Station's channel. Started by the harness, never by a person.
    #[command(hide = true)]
    HookForward {
        /// The file that holds the channel's address and secret.
        #[arg(long)]
        channel: PathBuf,
        /// What the hook asks: `env-tool`, `env-exec` or `env-start`.
        kind: String,
        /// For `env-exec`, the command the Station prepared.
        id: Option<String>,
    },
    /// Green ink on the harness side.
    GreenInk {
        #[command(subcommand)]
        command: GreenInkCommand,
    },
    /// A harness hook entry for the overlay hooks that are on for one event of a Run. Reads the
    /// harness's hook input on standard input and runs --hooks (a JSON list of the Station's
    /// `RunHook`s); prints what the harness reads, and on standard error what failed or was not
    /// applied. Always exits 0: a guard that fails denies through its output.
    OverlayHook {
        /// The harness: `claude-code`.
        #[arg(long)]
        harness: String,
        /// The hooks of the event, as JSON.
        #[arg(long)]
        hooks: String,
    },
    /// Moneypenny's harness hooks and settings (`[assistant]` of the `agents` file).
    Assistant {
        #[command(subcommand)]
        command: AssistantCommand,
    },
    /// Provider library keys, signatures and pins (a `plugins` file).
    Plugins {
        #[command(subcommand)]
        command: PluginsCommand,
    },
    /// A checkout's harness configuration (`[operation.ID.harness]`).
    Harness {
        #[command(subcommand)]
        command: HarnessCommand,
    },
    /// Overlays loadouts and Operations issue (`[overlay.NAME]`).
    Overlay {
        #[command(subcommand)]
        command: OverlayCommand,
    },
}

/// Where the bootstrap file is.
#[derive(Debug, Args)]
struct BootstrapArg {
    /// The bootstrap file, which must exist (default: AI6_CONFIG, else ai6.cfg in the user's,
    /// then the system's configuration directory; with none, every setting at its default).
    #[arg(long, value_name = "PATH", global = true)]
    config: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum SecretTrustCommand {
    /// Make an Ed25519 key in a new file and print its public key and nothing of the key. A root
    /// belongs on a host nobody serves from; M's key and a gateway's are made the same way.
    Keygen {
        /// The file to write, which must not exist.
        #[arg(long, value_name = "PATH")]
        out: PathBuf,
    },
    /// Print a certificate for a key, signed by the root key in a file: what it may sign, from
    /// when, until when, and a serial that goes up each time the subject's key is replaced.
    Certify {
        /// The root's key file.
        #[arg(long, value_name = "PATH")]
        root: PathBuf,
        /// Whose key it is: `m`, `gateway`.
        #[arg(long)]
        subject: String,
        /// The certified public key, `ed25519:HEX`.
        #[arg(long, value_name = "KEY")]
        key: String,
        /// `scope-key-records` and `station-sealing` (M), `secret-requests` (M, the gateway),
        /// `secret-frontends` (the gateway: certifies the device keys of the people who answer
        /// secret prompts).
        #[arg(long = "purpose", required = true)]
        purposes: Vec<String>,
        /// Raised each time the subject's key is replaced.
        #[arg(long)]
        serial: u64,
        /// Valid from now for this many days.
        #[arg(long)]
        days: f64,
    },
    /// Print this host's Station keys, made on first use: its sealing key and the key it signs its
    /// answers with, for `certify-station`. Run it on the Station's own host and carry what it
    /// prints to the certifying host yourself: the Registry's copy is what anyone could write.
    StationKeys,
    /// Certify a Station's keys, signed by the root or by M's key certified for
    /// `station-sealing`: only a Station so certified is wrapped a scope key, sealed a secret
    /// request or, with `--headquarters`, sealed M's key.
    CertifyStation {
        /// The issuing key's file: the root's, or M's.
        #[arg(long, value_name = "PATH")]
        issuer: PathBuf,
        /// M's certificate (the JSON `certify` printed), when the issuer is M's key.
        #[arg(long, value_name = "PATH")]
        issuer_certificate: Option<PathBuf>,
        /// The Station's ID.
        #[arg(long)]
        station: String,
        /// Its sealing key, as `station-keys` printed it.
        #[arg(long, value_name = "KEY")]
        sealing_key: String,
        /// Its answer key, `ed25519:HEX`, as `station-keys` printed it.
        #[arg(long, value_name = "KEY")]
        signing_key: String,
        /// Also certify its prompt key, `p256:BASE64URL` as `station-keys` printed it: the key it
        /// binds secret prompts with. A Station built before secret prompts refuses the
        /// certificate, so upgrade every Station first.
        #[arg(long, value_name = "KEY")]
        prompt_key: Option<String>,
        /// Certify the Station with no prompt key although the Registry's current certificate for
        /// it names one. Hosts that saw that certificate refuse a later one of the same serial or
        /// lower, so a certificate without a prompt key needs a higher serial than the last.
        #[arg(long)]
        drop_prompt_key: bool,
        /// Make it Headquarters-eligible: M's key may be sealed to it.
        #[arg(long)]
        headquarters: bool,
        /// Raised each time the Station's keys are certified again.
        #[arg(long)]
        serial: u64,
        /// Valid from now for this many days.
        #[arg(long)]
        days: f64,
        /// Write the certificate here. Use the Station's sealing.cert for initial provisioning
        /// or a staging file for rotate-station.
        #[arg(long, value_name = "PATH")]
        out: Option<PathBuf>,
        /// Store it in the Registry this host's bootstrap file reaches, where every Station and the
        /// gateway read it.
        #[arg(long)]
        publish: bool,
    },
    /// Verify a replacement Station certificate with Universal Exports and activate it live.
    RotateStation {
        /// Certificate issued by certify-station for this Station's existing keys.
        #[arg(long, value_name = "PATH")]
        certificate: PathBuf,
        /// Activate even when the replacement expires earlier than the current certificate.
        #[arg(long)]
        force: bool,
    },
    /// Revoke a certificate: the root signs that serial N of a subject's certificate no longer
    /// holds. Every Station and the gateway that read the Registry refuse it from then on, before
    /// it expires; one that never reads the record is bounded only by the certificate's expiry.
    Revoke {
        /// The root's key file.
        #[arg(long, value_name = "PATH")]
        root: PathBuf,
        /// Whose certificate: `m`, `gateway`, `station:ID`, `person:ID` (a device certificate), or
        /// `device:sha256:HEX` (a device key, whatever its serial: `--serial 0`).
        #[arg(long)]
        subject: String,
        /// The serial of the certificate that is revoked.
        #[arg(long)]
        serial: u64,
        /// Write the revocation here.
        #[arg(long, value_name = "PATH")]
        out: Option<PathBuf>,
        /// Store it in the Registry this host's bootstrap file reaches.
        #[arg(long)]
        publish: bool,
        /// Revoke even when publishing would revoke the serial a Station currently uses.
        #[arg(long)]
        force: bool,
    },
    /// Write this Station's trust file: the roots it pins, or that it accepts records unsigned.
    Pin {
        /// The file to write (`sealing.trust` in the Station's sealing directory).
        #[arg(long, value_name = "PATH")]
        out: PathBuf,
        /// A root's public key, `ed25519:HEX`; repeat for several.
        #[arg(long = "root", value_name = "KEY")]
        roots: Vec<String>,
        /// Accept scope-key records and secret requests unsigned, and sign none (a weakening
        /// the Station reports at each start).
        #[arg(long, conflicts_with = "roots")]
        unsigned: bool,
        /// Wrap scope keys, seal harness logins and seal requests to a Station's published
        /// sealing key when no certificate vouches for it (a weakening the Station reports).
        #[arg(long)]
        uncertified_stations: bool,
        /// How far apart two clocks may be, in seconds, when a request's or a certificate's times
        /// are checked (default 120).
        #[arg(long, value_name = "SECONDS")]
        clock_skew: Option<f64>,
        /// The longest a secret request may stay valid for this Station to act on it, in seconds
        /// (default 600).
        #[arg(long, value_name = "SECONDS")]
        request_lifetime_max: Option<f64>,
        /// A file holding M's key, with its certificate in FILE.cert, which a vault or HSM agent
        /// writes, instead of the key sealed in the Registry.
        #[arg(long, value_name = "PATH")]
        signer_file: Option<String>,
        /// Do not refuse a certificate a root revoked (a weakening the Station reports).
        #[arg(long)]
        ignore_revocations: bool,
        /// How often the Registry's revocations are read again, in seconds (default 5).
        #[arg(long, value_name = "SECONDS")]
        revocation_refresh: Option<f64>,
        /// The longest a device certificate may be valid for this host to take it, besides the clock
        /// skew, in seconds (default 28800; a larger one is a weakening the host reports).
        #[arg(long, value_name = "SECONDS")]
        device_lifetime_max: Option<f64>,
    },
    /// Seal M's key to the Headquarters-eligible Stations in the Registry, with its certificate:
    /// each to the sealing key a certificate with `--headquarters` names, and none without one.
    /// Any of them can sign, which is the weakening a vault or HSM does not have.
    SealKey {
        #[arg(long, value_name = "PATH")]
        key: PathBuf,
        /// The certificate JSON `certify` printed, in a file.
        #[arg(long, value_name = "PATH")]
        certificate: PathBuf,
        /// A Headquarters-eligible Station; repeat for each.
        #[arg(long = "station", required = true)]
        stations: Vec<String>,
    },
    /// Sign every scope key record again with M's key in the Registry, after the root certified
    /// its next key.
    Resign,
    /// Open a named sealed value on this Station's host and print only its scope, revision and
    /// SHA-256 digest (never the value), recording an audit entry. Refuses values this Station is
    /// not a recipient of.
    Check {
        /// The sealed value's name.
        name: String,
        /// Require the value to be in this scope (`global`, `operation:<id>`, `compartment:<id>`).
        #[arg(long)]
        scope: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    /// Print one section's JSON Schema, as its declaration states it: titles, descriptions,
    /// defaults, units and bounds. With no section, list every section and its title.
    Schema {
        /// A dotted path: `provider`, `registry.limits.runs`, `oo.chat`, `record.station`,
        /// `record.unex.gateway`, `record.operation.issues`.
        section: Option<String>,
    },
    /// Print the bootstrap file in use, or `none (defaults)`.
    Path {
        #[command(flatten)]
        bootstrap: BootstrapArg,
    },
    /// Write the public ai6.cfg a web page reads beside index.html, from this host's file: the
    /// gateway's address ([unex] public_origin, else url) and what the page needs of [oo], and
    /// nothing else.
    Public {
        /// Where to write it (default: standard output); this host's own file is refused.
        #[arg(long, value_name = "PATH")]
        output: Option<PathBuf>,
        #[command(flatten)]
        bootstrap: BootstrapArg,
    },
}

#[derive(Debug, Subcommand)]
enum OverlayCommand {
    /// Read an overlay directory as a Station reads it, running nothing: print its files, each
    /// with its SHA-256, and the `pin` its `[overlay.NAME]` needs, the AOS tree digest. Exits
    /// non-zero without a pin when its overlay.cfg does not read or validate, or a skill fails
    /// the SKILL.md checks.
    Pin {
        /// The overlay's root directory.
        dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum HarnessCommand {
    /// Print the files of a working directory's harness configuration, each with its SHA-256,
    /// and the `pin` that loads it under `project_settings = "pinned"`.
    Pin {
        /// The working directory (a checkout).
        dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum PluginsCommand {
    /// Make a publisher's Ed25519 key in a new file, and print its `publisher` line and nothing
    /// of the key itself. It belongs on the host that builds libraries, never on a Station.
    Keygen {
        /// The file to write, which must not exist.
        #[arg(long, value_name = "PATH")]
        out: PathBuf,
    },
    /// Write FILE.sig beside each AI6 provider library: the key's signature of its file name and
    /// SHA-256, valid for that name alone.
    Sign {
        /// The file holding the private key (PKCS#8, DER or PEM).
        #[arg(long, value_name = "PATH")]
        key: PathBuf,
        /// Library files to sign.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Print the `plugins` file entries that pin each AI6 provider library by its SHA-256, or
    /// accepts what a publisher signed for its name.
    Pin {
        /// Accept whatever this key signed instead of one digest: `ed25519:HEX` or the private
        /// key's file. Anything it signed for that name then loads, older builds included.
        #[arg(long, value_name = "KEY")]
        publisher: Option<String>,
        /// Store the entries as `plugin` records of the configuration provider, which must take
        /// changes (SQL), in place of printing them: each replaces the record of its file name,
        /// and the other records stay. Prints each library's change.
        #[arg(long)]
        import: bool,
        /// With --import, `station:<id>` for one Station's own records (default: the global ones).
        #[arg(long, requires = "import")]
        scope: Option<String>,
        /// How the entries are printed; any of them is a `plugins` file a Station or `--pins` reads.
        #[arg(
            short = 'o',
            long,
            value_enum,
            default_value = "toml",
            conflicts_with = "import"
        )]
        output: PinFormat,
        #[command(flatten)]
        bootstrap: BootstrapArg,
        /// Library files to pin.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Print what a strict scan would say about each library under the provider's `plugin`
    /// records, loading nothing and writing no copy. Exits 1 when one would be refused, or
    /// there is none to check.
    Check {
        #[command(flatten)]
        bootstrap: BootstrapArg,
        /// Libraries or directories to check (default: the bootstrap file's `[station.plugins] paths`).
        paths: Vec<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum GreenInkCommand {
    /// Claude Code's PreToolUse hook for shell commands. Reads the hook's JSON on standard
    /// input; for a command that pushes to a protected ref, deletes a ref, merges a pull
    /// request or creates a release without a live approval, prints a decision that denies it
    /// and tells the Agent to call request_approval, and so it does for input it cannot read.
    /// Prints nothing otherwise. Asks the Station at --cable-url (else AI6_CABLE_MCP_URL) with
    /// AI6_CABLE_MCP_TOKEN; always exits 0.
    Gate {
        /// The Run's Cable endpoint, as the handler saw it.
        #[arg(long)]
        cable_url: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum AssistantCommand {
    /// Claude Code's PreToolUse hook for Moneypenny's WebFetch. Reads the hook's JSON on
    /// standard input; denies a fetch whose host, or an address it resolves to, is in --deny,
    /// or, when --hosts is given, whose host is not one of them (`*.example.com` covers the
    /// names under it), and denies input it cannot read. Prints nothing otherwise; always
    /// exits 0.
    WebGate {
        /// The hosts she may fetch from, separated by commas; none allows any host --deny does
        /// not name.
        #[arg(long, value_delimiter = ',')]
        hosts: Vec<String>,
        /// What she may never fetch, separated by commas, whatever --hosts says: categories
        /// (loopback, private, link-local, metadata), networks (10.0.0.0/8), addresses and
        /// host names.
        #[arg(long, value_delimiter = ',')]
        deny: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
enum TheaterCommand {
    /// Install what a Theater lacks over its transport: the programs its `requires` names and
    /// its runner. Each step prints ok, changed or failed; a second run on a fit Theater
    /// changes nothing. Exits non-zero when a step failed, or with --check when one would
    /// change.
    Provision {
        /// The Theater's ID.
        theater: String,
        /// Look only: report what would change and write nothing on the Theater.
        #[arg(long)]
        check: bool,
        #[command(flatten)]
        bootstrap: BootstrapArg,
        /// A directory or library path to scan for the Theater's transport provider, besides
        /// the bootstrap file's `[station.plugins] paths`.
        #[arg(long = "plugin-path")]
        plugin_paths: Vec<PathBuf>,
        /// How provider libraries are checked: strict, report or off (default: `[station.plugins]
        /// profile`, else strict with `plugin` records and report without).
        #[arg(long, value_name = "PROFILE")]
        plugin_profile: Option<ai6::PluginProfile>,
    },
    /// Offer a local stdio ACP agent over a gateway's agent link, dialing out so a firewall or
    /// NAT in between is no matter. Proves this machine's key, relays the agent's lines
    /// unread, and dials again after a lost link. Ends with the agent's status, or 2 when the
    /// remote is not accepted.
    Dial(Box<dial::DialArgs>),
}

/// The formats `ai6 plugins pin` prints entries in.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum PinFormat {
    /// TOML.
    Toml,
    /// JSON.
    Json,
    /// YAML.
    Yaml,
}

impl PinFormat {
    const fn format(self) -> ai6::bootstrap::format::Format {
        match self {
            Self::Toml => ai6::bootstrap::format::Format::Toml,
            Self::Json => ai6::bootstrap::format::Format::Json,
            Self::Yaml => ai6::bootstrap::format::Format::Yaml,
        }
    }
}

/// How a runner checks provider libraries before they load.
#[derive(Debug, Args)]
struct PinArgs {
    /// The pin set, as `[[library]]` entries in a cfg, toml, json, yaml or yml file (by its
    /// extension); a file named here must exist (default: `plugins` with one of those extensions
    /// in the user's configuration directory, when there is one). A Station passes the pins it
    /// resolved.
    #[arg(long = "pins", value_name = "PATH")]
    plugin_pins: Option<PathBuf>,
    /// How provider libraries are checked: strict (only pinned or signed ones load, from a
    /// verified copy), report (all load; unpinned ones are reported) or off (default: strict
    /// with a pin set and report without).
    #[arg(long, value_name = "PROFILE")]
    plugin_profile: Option<ai6::PluginProfile>,
    /// Which verified copies a strict scan keeps besides those it loaded: a count, 0 for none of
    /// them, or `none` for no limit (default: 8). A Station passes its own `[station.plugins]
    /// keep_verified`.
    #[arg(long, value_name = "N|none")]
    keep_verified: Option<ai6::KeepVerified>,
}

#[derive(Debug, Subcommand)]
enum RunnerCommand {
    /// Serve the runner until interrupted; the harnesses it supervises end with it.
    Serve(RunnerServeArgs),
    /// Relay this process's standard input and output to the runner on this host over ACP,
    /// authenticated with the runner's token.
    ///
    /// A Station that reaches this host through a transport speaks ACP to the runner this way.
    /// A terminal is put in raw mode and `ai6-runner-connect-ready` is printed first. Exits 3
    /// when no runner answers.
    Connect {
        /// The runner's state directory (default: `runner` in AI6's state directory).
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
}

#[derive(Debug, Args)]
struct RunnerServeArgs {
    /// State directory for the token, the address and spooled events (default: `runner` in
    /// AI6's state directory).
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Loopback address to listen on (default: a port the host chooses).
    #[arg(long)]
    listen: Option<SocketAddr>,
    /// A directory or library path to scan for AgentHandler and Terminal providers.
    #[arg(long = "plugin-path")]
    plugin_paths: Vec<PathBuf>,
    /// Pin the terminal provider harnesses run in (default: an available one that suits the
    /// handler: without a terminal, preferring `pipe`, for a JSON harness; else preferring `pty`).
    #[arg(long)]
    terminal: Option<String>,
    #[command(flatten)]
    pins: PinArgs,
    /// The settings a Station hands its runners, as JSON: the `[runner]` table and the
    /// `[providers.<id>]` tables of its `station` record; `-` reads them from standard input
    /// (default: every key at its default). They are recorded in the state directory, where
    /// `runner connect` reads them.
    #[arg(long, value_name = "PATH")]
    settings: Option<PathBuf>,
    /// Start in the background, detached from this terminal, and print where it listens.
    #[arg(long)]
    detach: bool,
}

#[derive(Debug, Subcommand)]
enum QuarantineCommand {
    /// List every quarantined Agent, with who raised it and why.
    List,
    /// Quarantine an Agent: its work stops and no new work goes to it.
    Add {
        /// Agent codename.
        agent: String,
        /// Why; recorded with the quarantine.
        reason: String,
        /// Quarantine it in this Operation only (default: every Operation).
        #[arg(long, conflicts_with = "all")]
        operation: Option<String>,
        /// Quarantine it in every Operation.
        #[arg(long)]
        all: bool,
    },
    /// Release an Agent; its stopped Missions return to the queue.
    Release {
        /// Agent codename.
        agent: String,
        /// Release the quarantine of this Operation.
        #[arg(long, conflicts_with = "all")]
        operation: Option<String>,
        /// Release the quarantine that covers every Operation.
        #[arg(long)]
        all: bool,
        /// Why it is lifted, 1 to 512 characters; kept with the lifter in the audit history.
        #[arg(long)]
        reason: String,
    },
}

/// A person's act on a `harness-login` account's login, audited before it is made. A login's
/// contents are never printed.
#[derive(Debug, Subcommand)]
enum PoolsCommand {
    /// List the accounts that keep a login in the Registry: which Stations may hold it, when it
    /// ends, its last renewal, and whether a person is needed.
    List,
    /// Seal the login a CLI left on this host as the account's. The files are the ones the
    /// account declares as `files`, read from this host's home; nothing is taken from them.
    AddLogin {
        /// The pool ID.
        pool: String,
        /// The account's name in the pool.
        account: String,
        /// The pool's handler (`claude`, `codex`, `acp`, ...); refused when the pool serves
        /// another, so a login is not sealed under the wrong account.
        #[arg(long)]
        handler: String,
        /// The home directory holding the files (default: this user's home).
        #[arg(long, value_name = "DIR")]
        from: Option<PathBuf>,
        /// A Station that may hold the login; repeat for several (default: this Station).
        #[arg(long = "station", value_name = "STATION")]
        stations: Vec<String>,
        /// Replace the login the account already holds.
        #[arg(long)]
        replace: bool,
    },
    /// Let one more Station hold the login. Run on a host whose Station already holds it.
    AddStation {
        /// The pool ID.
        pool: String,
        /// The account's name in the pool.
        account: String,
        /// The Station to seal the login to; it must hold a Station certificate (or
        /// `uncertified_stations` in `sealing.trust`).
        station: String,
    },
    /// Stop sealing the login to a Station, dropping its copy. Run on a host whose Station holds
    /// it. What that Station already opened stays with it, so replace the login if it is not
    /// to be trusted.
    RemoveStation {
        /// The pool ID.
        pool: String,
        /// The account's name in the pool.
        account: String,
        /// The Station to stop sealing to.
        station: String,
    },
    /// Forget the account's login. With `--sign-out`, first sign it out at the provider with the
    /// account's `logout_command`; when that fails the login is kept.
    RemoveLogin {
        /// The pool ID.
        pool: String,
        /// The account's name in the pool.
        account: String,
        /// Also sign out at the provider.
        #[arg(long)]
        sign_out: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SleeperCommand {
    /// List every sleeper and whether its current definition is authorized.
    List,
    /// Authorize the sleeper as it is written now; editing it later withdraws this.
    Authorize {
        /// Operation ID or name.
        operation: String,
        /// Sleeper name.
        name: String,
    },
    /// Withdraw a sleeper's authorization.
    Revoke {
        /// Operation ID or name.
        operation: String,
        /// Sleeper name.
        name: String,
    },
    /// Run an authorized sleeper now, outside its schedule; its next scheduled window still fires.
    Fire {
        /// Operation ID or name.
        operation: String,
        /// Sleeper name.
        name: String,
        /// End the standing Mission's Run in flight first; without it that Run is left alone and
        /// the command is refused.
        #[arg(long)]
        supersede: bool,
    },
}

#[derive(Debug, Args)]
struct ServeArgs {
    #[command(flatten)]
    bootstrap: BootstrapArg,
    /// Where the configuration provider is: a configuration directory, `sqlite:PATH` or a
    /// `postgres://` URL (default: the bootstrap file's `[provider] location`, else the
    /// directory holding it, else the user's configuration directory).
    #[arg(long, value_name = "LOCATION")]
    provider: Option<String>,
    /// Where the shared Registry is: a directory, `sqlite:PATH` or a `postgres://` URL
    /// (default: `[registry] location`, else the provider's database when it is SQL, else
    /// `registry` in the state directory).
    #[arg(long, value_name = "LOCATION")]
    registry: Option<String>,
    /// Where the Station keeps its state (default: `state_dir`, else the platform's state
    /// directory).
    #[arg(long, value_name = "PATH")]
    state_dir: Option<PathBuf>,
    /// Station identity in the shared Registry (default: `station`, else kept in the state
    /// directory across restarts).
    #[arg(long)]
    station: Option<String>,
    /// Local address for the daemon service (default: `listen`, else 127.0.0.1:7081).
    #[arg(long)]
    listen: Option<SocketAddr>,
    /// Where to listen for other Stations, over TLS (default: `[station.peers] listen`, else
    /// nowhere). Pairing (`ai6 peer invite`, `join`, `pin`, `approve`) and `ai6-station/1` are served
    /// there.
    #[arg(long, value_name = "ADDRESS")]
    peer_listen: Option<SocketAddr>,
    /// A directory or library path to scan for Guatiao AgentHandler providers, besides the
    /// bootstrap file's `[station.plugins] paths`.
    #[arg(long = "plugin-path")]
    plugin_paths: Vec<PathBuf>,
    /// How provider libraries are checked: strict (only pinned or signed ones load, from a
    /// verified copy), report (all load; unpinned ones are reported) or off (default:
    /// `[station.plugins] profile`, else strict with `plugin` records and report without).
    #[arg(long, value_name = "PROFILE")]
    plugin_profile: Option<ai6::PluginProfile>,
}

#[derive(Debug, Subcommand)]
enum ApiTokenCommand {
    /// Replace the token with a new one. The old token stops working at once, and a running
    /// Station honors the new one from its next request, with no restart. Every client of
    /// `/internal` (the harness gate, the cables tunnel, tools of yours) reads the `api-token`
    /// file in the state directory again; that file holds the only copy, and this prints its
    /// path, never the token.
    Rotate,
}

#[derive(Debug, Subcommand)]
enum PeerCommand {
    /// Accept a certificate shown in the waiting peer list.
    Accept {
        /// Full certificate fingerprint (sha256:HEX, bare hex or grouped base32) printed by the
        /// connecting station.
        id: String,
    },
    /// List certificates waiting for acceptance.
    Waiting,
    /// Make an invitation and print the link to hand to the Station that is to join. Whoever
    /// holds the link before it is used up or expires can join, so hand it over by a channel only
    /// its reader can see. Needs no running Station.
    Invite {
        /// How many Stations may join with it.
        #[arg(long, default_value_t = 1)]
        uses: u32,
        /// How long it is good for: seconds, or a number and `m`, `h` or `d`.
        #[arg(long, value_name = "TIME", default_value = "24h")]
        valid_for: String,
        /// What it is for, shown in the invitation list (one line).
        #[arg(long)]
        label: Option<String>,
        /// Where this Station listens, for the link's address hint (default: `[station.peers]
        /// listen`, when it names one that is not a wildcard).
        #[arg(long, value_name = "HOST:PORT")]
        address: Option<String>,
    },
    /// Join the Station a link names: with its invitation when the link holds a secret, else by
    /// the device flow, which prints a code for that Station's operator to approve. With `--pin`,
    /// the first argument is the Station's address and the PIN is the one `ai6 peer pin` shows
    /// there.
    Join {
        /// The link `ai6 peer invite` printed (`ai6-join:sha256:HEX/SECRET@HOST:PORT`), or with
        /// `--pin` the address.
        link: Option<String>,
        /// Where the Station listens, when the link names no address.
        #[arg(long, value_name = "HOST:PORT")]
        address: Option<String>,
        /// The PIN shown at the Station.
        #[arg(long, value_name = "PIN")]
        pin: Option<String>,
        /// What the device flow tells that Station's operator this one is (it proves nothing).
        #[arg(long)]
        label: Option<String>,
    },
    /// Connect to a Station over `ai6-station/1`, pinned by its id, and print what it says: a
    /// check that both of you accepted each other.
    Ping {
        /// The Station's certificate id.
        id: String,
        /// Where it listens.
        address: String,
    },
    /// Show a PIN at the running Station for a joiner to type (`join --pin`), or with `--clear`
    /// withdraw it. Only with `peers.pin = true` in the `station` record.
    Pin {
        /// Withdraw the PIN shown.
        #[arg(long)]
        clear: bool,
    },
    /// What the running Station pairs by and who waits at it; with a code a device-flow joiner
    /// showed, which Station that is (its id, address and label) before you decide.
    Pending {
        /// The code the joining Station shows.
        code: Option<String>,
    },
    /// Approve the device-flow joiner showing `code`; it is pinned from then on.
    Approve {
        /// The code the joining Station shows.
        code: String,
    },
    /// Refuse the device-flow joiner showing `code`.
    Deny {
        /// The code the joining Station shows.
        code: String,
    },
}

/// Sends the libraries' `tracing` events to standard error: `RUST_LOG` sets the filter, and with
/// none this crate's events at `info` and above print, as its log lines did before.
fn install_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::new("warn,ai6=info,universal_exports=info")
    });
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

#[tokio::main]
async fn main() -> ExitCode {
    install_logging();
    match Cli::parse().command {
        Command::Config {
            command: command @ (ConfigCommand::Schema { .. } | ConfigCommand::Public { .. }),
        } => match config_command(command) {
            Ok(output) => {
                print!("{output}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Config {
            command: ConfigCommand::Path { bootstrap },
        } => match ai6::bootstrap::SearchPath::new(
            ai6::bootstrap::FILE_NAME,
            ai6::bootstrap::CONFIG_ENV,
            bootstrap.config.as_deref(),
        )
        .locate()
        {
            Ok(Some(path)) => {
                println!("{}", path.display());
                ExitCode::SUCCESS
            }
            Ok(None) => {
                println!("none (defaults)");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Identity { bootstrap } => match station_identity(&bootstrap) {
            Ok(identity) => {
                println!("{}", identity.fingerprint());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: could not load station identity: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Peer { bootstrap, command } => match peer_command(&bootstrap, command).await {
            Ok(output) => {
                print!("{output}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: peer operation failed: {error}");
                ExitCode::FAILURE
            }
        },
        Command::ApiToken { bootstrap, command } => match api_token_command(&bootstrap, command) {
            Ok(output) => {
                print!("{output}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: api-token operation failed: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Sleeper { bootstrap, command } => match sleeper_command(&bootstrap, command) {
            Ok(output) => {
                print!("{output}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: sleeper operation failed: {error}");
                ExitCode::FAILURE
            }
        },
        Command::SecretTrust { bootstrap, command } => {
            match secret_trust_command(&bootstrap, command) {
                Ok(output) => {
                    print!("{output}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("ai6: secret-trust failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Pools { bootstrap, command } => match pools_command(&bootstrap, command) {
            Ok(output) => {
                print!("{output}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: pools operation failed: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Quarantine { bootstrap, command } => match quarantine_command(&bootstrap, command)
        {
            Ok(output) => {
                print!("{output}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: quarantine operation failed: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Runner { command } => runner_command(command).await,
        Command::HookForward { channel, kind, id } => {
            let status = coqui_acp_env::intercept::forward(
                "ai6",
                &kind,
                &channel,
                id.as_deref(),
                std::io::stdin(),
                &mut std::io::stdout(),
                &mut std::io::stderr(),
            );
            ExitCode::from(status)
        }
        Command::GreenInk {
            command: GreenInkCommand::Gate { cable_url },
        } => green_ink_gate(cable_url).await,
        Command::OverlayHook { harness, hooks } => overlay_hook(&harness, &hooks),
        Command::Assistant { command } => match command {
            AssistantCommand::WebGate { hosts, deny } => assistant_web_gate(&hosts, &deny),
        },
        Command::Plugins { command } => {
            match tokio::task::spawn_blocking(move || plugins_command(command)).await {
                Ok(code) => code,
                Err(error) => {
                    eprintln!("ai6: plugins command failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Harness {
            command: HarnessCommand::Pin { dir },
        } => match ai6::ProjectManifest::read(&dir) {
            Ok(manifest) => {
                for (path, digest) in &manifest.files {
                    println!("# {digest}  {path}");
                }
                println!("pin = \"{}\"", manifest.digest());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("ai6: {}: {error}", dir.display());
                ExitCode::FAILURE
            }
        },
        Command::Overlay {
            command: OverlayCommand::Pin { dir },
        } => overlay_pin(&dir),
        Command::Theater { command } => {
            match tokio::task::spawn_blocking(move || theater_command(command)).await {
                Ok(code) => code,
                Err(error) => {
                    eprintln!("ai6: theater command failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Serve(args) => serve(*args).await,
    }
}

/// Runs `ai6 serve`: the bootstrap file with the command line over it.
async fn serve(args: ServeArgs) -> ExitCode {
    let ServeArgs {
        bootstrap,
        provider,
        registry,
        state_dir,
        station,
        listen,
        peer_listen,
        plugin_paths,
        plugin_profile,
    } = args;
    let mut located = match Bootstrap::find_degraded(bootstrap.config.as_deref()) {
        Ok(located) => located,
        Err(error) => {
            eprintln!("ai6: {error}");
            return ExitCode::FAILURE;
        }
    };
    let settings = &mut located.value;
    settings.provider.location = provider.or(settings.provider.location.take());
    settings.registry.location = registry.or(settings.registry.location.take());
    let own = &mut settings.station;
    own.state_dir = state_dir.or(own.state_dir.take());
    own.id = station.or(own.id.take());
    own.listen = listen.or(own.listen);
    own.peers.listen = peer_listen.or(own.peers.listen);
    own.plugins.paths.extend(plugin_paths);
    own.plugins.profile = plugin_profile.or(own.plugins.profile);
    let opened = match open_station_retrying(&located, shutdown_signal()).await {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("ai6: {error}");
            return ExitCode::FAILURE;
        }
    };
    // The Station owns its identity and keys: what is open to other users is closed before use.
    let kept = ai6::station::private_files::keep_private(&opened.state_dir, &opened.identity_dir);
    if let Some(report) = kept.report() {
        eprintln!("ai6: info: {report}");
    }
    for weakening in kept.weakenings() {
        eprintln!("ai6: weakened: {weakening}");
    }
    let publisher = match publisher_config(&located) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("ai6: Universal Exports configuration failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let weakenings = located.weakenings();
    for refused in &located.refused {
        eprintln!("ai6: starting degraded, {refused}");
    }
    let station_config = ai6::StationConfig::builder()
        .state_dir(&opened.state_dir)
        .protected_path(&opened.identity_dir)
        .sealing_dir(&opened.identity_dir)
        .protected_path(&opened.config_dir)
        .bootstrap_weakenings(weakenings)
        .key_file_weakenings(kept.weakenings())
        .bootstrap_refusals(bootstrap_refusals(&located))
        .config_poll(located.value.provider.poll())
        .headquarters_lease(opened.lease)
        .build();
    let peers = match peer_service(&located, &opened) {
        Ok(peers) => peers,
        Err(error) => {
            eprintln!("ai6: the peer listener could not be set up: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut config = ai6::ServeConfig::new(located.listen())
        .plugin_paths(located.value.station.plugins.paths.clone())
        .station_config(station_config)
        .config_dir(&opened.config_dir)
        .secrets_dir(&opened.secrets_dir)
        .config_provider(opened.provider)
        .registry(opened.registry);
    if let Some(profile) = located.value.station.plugins.profile {
        config = config.plugin_profile(profile);
    }
    config = config.keep_verified(located.value.station.plugins.keep_verified());
    if let Some(station) = &located.value.station.id {
        config = config.station_id(station);
    }
    if let Some(publisher) = publisher {
        config = config.publisher(publisher);
    }
    if let Some(peers) = peers {
        eprintln!(
            "ai6: listening for Stations on {} as {}",
            peers.listen(),
            peers.id()
        );
        config = config.peers(peers);
    }
    match ai6::serve_with_options(config, shutdown_signal()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ai6: daemon service failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The bootstrap file `--config` names, else the one the search finds, else the defaults.
fn load_bootstrap(bootstrap: &BootstrapArg) -> Result<Located<Bootstrap>, String> {
    Bootstrap::find(bootstrap.config.as_deref()).map_err(|error| error.to_string())
}

/// What a degraded read of the bootstrap file left out, as the Station reports it.
fn bootstrap_refusals(located: &Located<Bootstrap>) -> Vec<ai6::Degradation> {
    located
        .refused
        .iter()
        .map(|field| {
            ai6::Degradation::new(
                "bootstrap",
                format!("{}: {}", field.file.display(), field.field),
                field.reason.clone(),
                vec![format!("what `{}` would have set", field.field)],
            )
        })
        .collect()
}

/// What a Station opens from its bootstrap file before it serves.
struct Opened {
    provider: Arc<dyn ai6::ConfigProvider>,
    registry: Arc<dyn ai6::RegistryBackend>,
    /// Where Theaters, loadouts, Cables and pins are read until they are provider records:
    /// the provider's directory, else the bootstrap file's, else the user's.
    config_dir: PathBuf,
    state_dir: PathBuf,
    identity_dir: PathBuf,
    secrets_dir: PathBuf,
    lease: Duration,
}

fn open_station(located: &Located<Bootstrap>) -> Result<Opened, String> {
    check_lease(located)?;
    let provider = open_provider(&station_provider_location(located)?, &located.value)?;
    let registry = open_registry(located)?;
    assemble_station(located, provider, registry)
}

/// [`open_station`] for `ai6 serve`: an unreachable provider or Registry is tried again under
/// `[provider]`'s retry settings until `stop` is ready, and a refusal retrying cannot fix exits at
/// once.
async fn open_station_retrying(
    located: &Located<Bootstrap>,
    stop: impl Future<Output = ()>,
) -> Result<Opened, String> {
    check_lease(located)?;
    let retry = located.value.provider.start_retry()?;
    let provider_location = station_provider_location(located)?;
    let mut stop = std::pin::pin!(stop);
    let provider = retrying("configuration provider", retry, &mut stop, || {
        open_provider(&provider_location, &located.value)
    })
    .await?;
    let registry = retrying("Registry", retry, &mut stop, || open_registry(located)).await?;
    assemble_station(located, provider, registry)
}

/// Runs `open` until it succeeds, waiting between attempts as `retry` says and saying so on
/// standard error each time; ends with the last failure when the time to keep trying is spent,
/// when it cannot be retried, or when `stop` is ready.
async fn retrying<T>(
    what: &str,
    retry: ai6::bootstrap::StartRetry,
    stop: &mut (impl Future<Output = ()> + Unpin),
    mut open: impl FnMut() -> Result<T, OpenFailure>,
) -> Result<T, String> {
    let mut last = None;
    let mut waited = Duration::ZERO;
    let mut attempt = 1_u64;
    loop {
        let failure = match open() {
            Ok(opened) => return Ok(opened),
            Err(failure) if !failure.retryable => return Err(failure.message),
            Err(failure) => failure.message,
        };
        let Some(wait) = retry.next_wait(last, waited) else {
            return Err(failure);
        };
        eprintln!(
            "ai6: attempt {attempt} to open the {what} failed: {failure}; trying again in {}",
            humanize(wait)
        );
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = &mut *stop => return Err(format!("stopped while waiting to open the {what}: {failure}")),
        }
        last = Some(wait);
        waited = waited.saturating_add(wait);
        attempt += 1;
    }
}

/// `wait` as seconds for a log line.
fn humanize(wait: Duration) -> String {
    format!("{} s", wait.as_secs_f64())
}

fn check_lease(located: &Located<Bootstrap>) -> Result<(), String> {
    if located.value.registry.headquarters_lease().is_zero() {
        return Err("[registry] headquarters_lease must be positive".to_owned());
    }
    Ok(())
}

fn station_provider_location(located: &Located<Bootstrap>) -> Result<String, String> {
    located
        .provider_location()
        .map_err(|error| error.to_string())
}

/// A Station's parts, once its provider and Registry are open.
fn assemble_station(
    located: &Located<Bootstrap>,
    provider: Arc<dyn ai6::ConfigProvider>,
    registry: Arc<dyn ai6::RegistryBackend>,
) -> Result<Opened, String> {
    let text = |error: ai6::bootstrap::BootstrapError| error.to_string();
    let lease = located.value.registry.headquarters_lease();
    let provider_location = station_provider_location(located)?;
    let config_dir = if is_sql_location(&provider_location) {
        match located.dir() {
            Some(dir) => dir.to_path_buf(),
            None => ai6::bootstrap::platform_config_dir().map_err(text)?,
        }
    } else {
        PathBuf::from(&provider_location)
    };
    Ok(Opened {
        provider,
        registry,
        config_dir,
        state_dir: located.state_dir().map_err(text)?,
        identity_dir: located.identity_dir().map_err(text)?,
        secrets_dir: located.secrets_dir().map_err(text)?,
        lease,
    })
}

/// Runs `ai6 config schema|path|public`.
fn config_command(command: ConfigCommand) -> Result<String, String> {
    match command {
        ConfigCommand::Schema { section } => match section {
            None => Ok(ai6::settings::sections()
                .into_iter()
                .map(|(name, title)| format!("{name}\t{title}\n"))
                .collect()),
            Some(section) => {
                let schema = ai6::settings::schema(&section).ok_or_else(|| {
                    format!("no section {section:?}; `ai6 config schema` lists them")
                })?;
                serde_json::to_string_pretty(&guatiao_serde::Serializable::from(&schema))
                    .map(|text| format!("{text}\n"))
                    .map_err(|error| error.to_string())
            }
        },
        ConfigCommand::Path { .. } => Ok(String::new()),
        ConfigCommand::Public { output, bootstrap } => public_config(output.as_deref(), &bootstrap),
    }
}

/// Runs `ai6 config public`. A key the allow list refused is named on standard error, so a person
/// who expected it to reach the page finds out; its value is not.
fn public_config(output: Option<&Path>, bootstrap: &BootstrapArg) -> Result<String, String> {
    let located = load_bootstrap(bootstrap)?;
    let public =
        ai6::bootstrap::public::public_file(&located.value).map_err(|error| error.to_string())?;
    for key in &public.left_out {
        eprintln!("ai6: warning: {key} is left out because it is not on the public allow list");
    }
    let Some(output) = output else {
        return Ok(public.text);
    };
    let same = located.path.as_deref().is_some_and(|own| {
        let canonical = |path: &Path| std::fs::canonicalize(path).ok();
        canonical(own).is_some() && canonical(own) == canonical(output)
    });
    if same {
        return Err(format!(
            "{} is this host's own file, which a public one must not replace",
            output.display()
        ));
    }
    std::fs::write(output, public.text)
        .map_err(|error| format!("{}: {error}", output.display()))?;
    Ok(format!("Wrote {}\n", output.display()))
}

/// The Station this command acts for: the bootstrap file's `[station] id`, else the ID a Station
/// keeps in its state directory, else none (`""`, the global records).
fn station_of(located: &Located<Bootstrap>, opened: &Opened) -> String {
    station_in(located, &opened.state_dir)
}

/// [`station_of`], given the state directory.
fn station_in(located: &Located<Bootstrap>, state_dir: &Path) -> String {
    if let Some(station) = &located.value.station.id {
        return station.clone();
    }
    std::fs::read_to_string(state_dir.join("station-id"))
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}

/// Opens the configuration provider at `location`, connecting a SQL one with its `[registry]`
/// timeouts and `[provider]` password.
fn open_provider(
    location: &str,
    bootstrap: &Bootstrap,
) -> Result<Arc<dyn ai6::ConfigProvider>, OpenFailure> {
    let options = sql_options(
        &bootstrap.registry,
        bootstrap.provider.password.as_ref(),
        "provider",
    )?;
    let shown = ai6::directorates::registry::sql::redact(location);
    let provider = options.open_config(location).map_err(|error| {
        let message = format!("the configuration provider at {shown} cannot be opened: {error}");
        OpenFailure::of(message, &error)
    })?;
    log_sql_settings("configuration provider", location);
    Ok(provider)
}

/// Why a provider or Registry did not open, and whether trying again could help.
struct OpenFailure {
    message: String,
    retryable: bool,
}

impl OpenFailure {
    /// A failure `error` explains: retryable when the server could not be reached for now (the
    /// SQL backends report that as `ConnectionRefused`).
    fn of(message: String, error: &std::io::Error) -> Self {
        Self {
            message,
            retryable: error.kind() == std::io::ErrorKind::ConnectionRefused,
        }
    }
}

impl From<String> for OpenFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            retryable: false,
        }
    }
}

impl From<OpenFailure> for String {
    fn from(failure: OpenFailure) -> Self {
        failure.message
    }
}

/// Opens the Registry the bootstrap file names.
fn open_registry(
    located: &Located<Bootstrap>,
) -> Result<Arc<dyn ai6::RegistryBackend>, OpenFailure> {
    let location = located
        .registry_location()
        .map_err(|error| error.to_string())?;
    let options = sql_options(
        &located.value.registry,
        located.registry_password(),
        "Registry",
    )?;
    let registry = options.open_registry(&location).map_err(|error| {
        let location = ai6::directorates::registry::sql::redact(&location);
        OpenFailure::of(
            format!("the Registry at {location} cannot be opened: {error}"),
            &error,
        )
    })?;
    log_sql_settings("Registry", &location);
    Ok(registry)
}

/// The provider library policy of this host for `snapshot`: its `plugin` records, under
/// `[station.plugins] profile` when set; verified copies under the state directory's
/// `plugins/verified`.
fn plugin_policy(
    located: &Located<Bootstrap>,
    opened: &Opened,
    snapshot: &ai6::ConfigSnapshot,
) -> ai6::station::plugins::PluginPolicy {
    let policy = ai6::station::plugins::PluginPolicy::builder(
        snapshot.settings.pins.clone(),
        opened.state_dir.join("plugins").join("verified"),
    )
    .keep_verified(located.value.station.plugins.keep_verified());
    match located.value.station.plugins.profile {
        Some(profile) => policy.profile(profile),
        None => policy,
    }
    .build()
}

fn load_plugin_policy(
    pins: Option<&Path>,
    default_pins: Option<&Path>,
    profile: Option<ai6::PluginProfile>,
    state_dir: &Path,
) -> Result<ai6::station::plugins::PluginPolicy, String> {
    ai6::station::plugins::PluginPolicy::load(
        pins,
        default_pins,
        profile,
        state_dir.join("plugins").join("verified"),
    )
    .map_err(|error| error.to_string())
}

/// Runs `ai6 plugins keygen|sign|pin|check`. Neither a private key nor a command-line `KEY` that
/// turned out not to be one is ever printed.
fn plugins_command(command: PluginsCommand) -> ExitCode {
    use ai6::station::plugins::{self, PublisherSigner};
    let failed = |subject: &Path, error: std::io::Error| {
        eprintln!("ai6: {}: {error}", subject.display());
        ExitCode::FAILURE
    };
    match command {
        PluginsCommand::Keygen { out } => match PublisherSigner::generate(&out) {
            Ok(signer) => {
                println!("publisher = \"{}\"", signer.public_key());
                if cfg!(windows) {
                    eprintln!(
                        "ai6: {} takes the access list of its directory: keep it where only you can read it",
                        out.display()
                    );
                }
                ExitCode::SUCCESS
            }
            Err(error) => failed(&out, error),
        },
        PluginsCommand::Sign { key, paths } => {
            let signer = match PublisherSigner::read(&key) {
                Ok(signer) => signer,
                Err(error) => return failed(&key, error),
            };
            for path in &paths {
                match signer.sign(path) {
                    Ok(signature) => println!("{}", signature.display()),
                    Err(error) => return failed(path, error),
                }
            }
            ExitCode::SUCCESS
        }
        PluginsCommand::Pin {
            publisher,
            import,
            scope,
            output,
            bootstrap,
            paths,
        } => {
            let publisher = match publisher.as_deref().map(publisher_of).transpose() {
                Ok(publisher) => publisher,
                Err(error) => {
                    eprintln!("ai6: --publisher: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let mut pins = ai6::PinSet::new();
            for path in &paths {
                let entry = match publisher {
                    Some(key) => plugins::publisher_entry(path, key),
                    None => plugins::pin_entry(path),
                };
                match entry {
                    Ok(entry) => pins = pins.library(entry),
                    Err(error) => return failed(path, error),
                }
            }
            for weakening in pins.weakenings() {
                log("ai6", SettingsNotice::configured(weakening));
            }
            if import {
                return match import_pins(&pins, scope.as_deref().unwrap_or_default(), &bootstrap) {
                    Ok(changes) => {
                        print!("{changes}");
                        ExitCode::SUCCESS
                    }
                    Err(error) => {
                        eprintln!("ai6: {error}");
                        ExitCode::FAILURE
                    }
                };
            }
            match ai6::bootstrap::format::to_string(output.format(), &pins) {
                Ok(text) => {
                    print!("{text}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("ai6: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        PluginsCommand::Check { bootstrap, paths } => match plugins_check(&bootstrap, paths) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("ai6: {error}");
                ExitCode::FAILURE
            }
        },
    }
}

/// Runs `ai6 plugins pin --import`: stores each entry of `pins` as the `plugin` record of its file
/// name at `scope`, as one change, and returns a line per library saying whether it was added,
/// changed or already so. A record that already says the same is not written again.
fn import_pins(
    pins: &ai6::PinSet,
    scope: &str,
    bootstrap: &BootstrapArg,
) -> Result<String, String> {
    use ai6::{ConfigRecord, ConfigScope};
    let scope = ConfigScope::parse(scope)
        .ok_or_else(|| format!("--scope {scope:?}: \"\" or station:<id>"))?;
    let mut files: Vec<&str> = pins
        .libraries
        .iter()
        .map(|library| library.file.as_str())
        .collect();
    files.sort_unstable();
    if let Some(twice) = files.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("two libraries are named {:?}", twice[0]));
    }
    let located = load_bootstrap(bootstrap)?;
    let location = located
        .provider_location()
        .map_err(|error| error.to_string())?;
    let provider = open_provider(&location, &located.value)?;
    let held = provider
        .definitions(ConfigRecord::Plugin, &scope)
        .map_err(|error| error.to_string())?;
    if !held.writable {
        return Err(format!(
            "the configuration provider at {} takes no changes: add the entries `ai6 plugins pin` \
             prints to its plugins file instead",
            ai6::directorates::registry::sql::redact(&location)
        ));
    }
    let mut report = String::new();
    let mut records = Vec::new();
    for library in &pins.libraries {
        let stored = held
            .records
            .iter()
            .find(|(file, _)| *file == library.file)
            .map(|(_, definition)| {
                let entry = definition.clone().with("file", library.file.as_str());
                entry.read::<ai6::LibraryPin>().map_or_else(
                    |_| "an entry it cannot read".to_owned(),
                    |old| pin_terms(&old),
                )
            });
        let now = pin_terms(library);
        match stored {
            Some(before) if before == now => {
                report.push_str(&format!("unchanged {}: {now}\n", library.file));
                continue;
            }
            Some(before) => {
                report.push_str(&format!("changed {}: {before} -> {now}\n", library.file));
            }
            None => report.push_str(&format!("added {}: {now}\n", library.file)),
        }
        let mut definition = ai6::StoredRecord::from_serde(library)?;
        definition.remove("file");
        records.push((ConfigRecord::Plugin, library.file.clone(), definition));
    }
    if !records.is_empty() {
        provider
            .put_all(&scope, &records)
            .map_err(|error| error.to_string())?;
        let station = match &scope {
            ConfigScope::Station(id) => id.clone(),
            _ => String::new(),
        };
        provider.load(&station).map_err(|error| error.to_string())?;
    }
    report.push_str(&format!(
        "{} of {} plugin records written at {scope}; a Station applies them at restart\n",
        records.len(),
        pins.libraries.len()
    ));
    Ok(report)
}

/// What a pin-set entry accepts, in words: `pin sha256:..`, `publisher ed25519:..`, or both
/// joined by `or`, or by `and` under `require = "both"`; then, for a script library, the
/// provider kinds it may reach (`reach KIND, KIND`), so a change of reach is a change.
fn pin_terms(library: &ai6::LibraryPin) -> String {
    let terms: Vec<String> = [
        library.pin.map(|pin| format!("pin {pin}")),
        library.publisher.map(|key| format!("publisher {key}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let joiner = if library.require == ai6::Require::Both {
        " and "
    } else {
        " or "
    };
    let mut reach: Vec<&str> = library.reach.iter().map(String::as_str).collect();
    reach.sort_unstable();
    reach.dedup();
    let mut terms = terms.join(joiner);
    if !reach.is_empty() {
        terms.push_str(&format!(" reach {}", reach.join(", ")));
    }
    terms
}

/// The publisher `--publisher` names: `ed25519:HEX`, else the public half of the key in that file.
fn publisher_of(text: &str) -> Result<ai6::PublisherKey, String> {
    if let Ok(key) = text.parse() {
        return Ok(key);
    }
    ai6::station::plugins::PublisherSigner::read(Path::new(text))
        .map(|signer| signer.public_key())
        .map_err(|error| format!("not ed25519:HEX, nor a key file ({})", error.kind()))
}

/// Prints the verdict on each library named, or on `[station.plugins] paths`, against the `plugin` records
/// of this host's Station. Opens the configuration provider and nothing else.
fn plugins_check(bootstrap: &BootstrapArg, paths: Vec<PathBuf>) -> Result<ExitCode, String> {
    let located = load_bootstrap(bootstrap)?;
    let location = located
        .provider_location()
        .map_err(|error| error.to_string())?;
    let provider = open_provider(&location, &located.value)?;
    let state_dir = located.state_dir().map_err(|error| error.to_string())?;
    let snapshot = provider
        .load(&station_in(&located, &state_dir))
        .map_err(|error| error.to_string())?;
    let paths = if paths.is_empty() {
        located.value.station.plugins.paths.clone()
    } else {
        paths
    };
    let summary =
        ai6::station::plugins::check_libraries(&paths, &snapshot.settings.pins.unwrap_or_default());
    for library in &summary.checked {
        println!("{}  {}  {}", library.path, library.digest, library.verdict);
    }
    for skipped in &summary.skipped {
        println!("skipped: {skipped}");
    }
    for problem in summary.failed.iter().chain(&summary.unreadable) {
        eprintln!("ai6: {problem}");
    }
    for weakening in &summary.weakened {
        log("ai6", SettingsNotice::plugin(weakening));
    }
    if summary.checked.is_empty() {
        eprintln!("ai6: no AI6 provider library to check");
    }
    let refused = summary
        .checked
        .iter()
        .any(|library| !library.verdict.starts_with("accepted"));
    Ok(
        if refused
            || summary.checked.is_empty()
            || !summary.failed.is_empty()
            || !summary.unreadable.is_empty()
        {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        },
    )
}

/// Reads the hook input, asks the gate, and prints a denial when it holds the command; a
/// failure to read the input or to decide denies too.
async fn green_ink_gate(cable_url: Option<String>) -> ExitCode {
    use ai6::directorates::section_00::gate::{GateClient, deny, pre_tool_use};
    use std::io::Read;
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        println!(
            "{}",
            deny(
                "Green ink: the hook input could not be read, so the command is held. No                  request was filed: the Station was not asked."
            )
        );
        return ExitCode::SUCCESS;
    }
    let decision = tokio::task::spawn_blocking(move || {
        let client = GateClient::from_process_environment(cable_url);
        pre_tool_use(&input, client.as_ref())
    })
    .await
    .unwrap_or_else(|_| {
        Some(deny(
            "Green ink: the gate failed while deciding, so the command is held. No request was              filed: the Station was not asked.",
        ))
    });
    if let Some(decision) = decision {
        println!("{decision}");
    }
    ExitCode::SUCCESS
}

/// Runs the overlay hooks of one event for the harness's hook input on standard input.
fn overlay_hook(harness: &str, hooks: &str) -> ExitCode {
    use ai6::directorates::section_00::overlay_hook::claude_code;
    use std::io::Read;
    let mut input = String::new();
    // Unreadable input is a hook run with no input: each hook is still told what is known.
    if std::io::stdin().read_to_string(&mut input).is_err() {
        input.clear();
    }
    let hooks: Vec<ai6::RunHook> = match serde_json::from_str(hooks) {
        Ok(hooks) if harness == "claude-code" => hooks,
        Ok(_) => {
            eprintln!("ai6 overlay-hook: no hooks for harness {harness:?}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("ai6 overlay-hook: the hooks could not be read: {error}");
            return ExitCode::SUCCESS;
        }
    };
    let (answer, lines) = claude_code(&hooks, &input);
    for line in lines {
        eprintln!("{line}");
    }
    if !answer.is_empty() {
        println!("{answer}");
    }
    ExitCode::SUCCESS
}

/// Reads the hook input and prints a denial when the fetch's host is one of `deny`, or not one
/// of `hosts` when it is given; a failure to read the input denies too.
fn assistant_web_gate(hosts: &[String], deny: &[String]) -> ExitCode {
    use ai6::directorates::section_00::gate::web_fetch_gate;
    use std::io::Read;
    let mut input = String::new();
    // Unreadable input is not hook input, which the gate denies.
    if std::io::stdin().read_to_string(&mut input).is_err() {
        input.clear();
    }
    if let Some(decision) = web_fetch_gate(&input, hosts, deny) {
        println!("{decision}");
    }
    ExitCode::SUCCESS
}

async fn runner_command(command: RunnerCommand) -> ExitCode {
    let resolve = |state_dir: Option<PathBuf>| match state_dir {
        Some(dir) => Ok(dir),
        None => ai6::station::runner::default_state_dir(),
    };
    match command {
        RunnerCommand::Serve(args) => {
            let state_dir = match resolve(args.state_dir) {
                Ok(dir) => dir,
                Err(error) => {
                    eprintln!("ai6: runner state directory: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let settings = match args.settings.as_deref() {
                None => ai6::station::runner::RunnerHandoff::default(),
                Some(path) => {
                    let read = if path == std::path::Path::new("-") {
                        let mut bytes = Vec::new();
                        std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes)
                            .and_then(|_| ai6::station::runner::RunnerHandoff::parse(&bytes))
                    } else {
                        ai6::station::runner::RunnerHandoff::read(path)
                    };
                    match read {
                        Ok(settings) => settings,
                        Err(error) => {
                            eprintln!("ai6: runner settings {}: {error}", path.display());
                            return ExitCode::FAILURE;
                        }
                    }
                }
            };
            if args.detach {
                let mut arguments: Vec<std::ffi::OsString> =
                    vec!["--state-dir".into(), state_dir.clone().into()];
                if args.settings.is_some() {
                    // Settings read from standard input reach the detached runner as a file.
                    let path = state_dir.join(ai6::station::runner::SETTINGS_FILE);
                    let written = settings.to_json_bytes().and_then(|bytes| {
                        std::fs::create_dir_all(&state_dir)?;
                        std::fs::write(&path, bytes)
                    });
                    if let Err(error) = written {
                        eprintln!("ai6: runner settings {}: {error}", path.display());
                        return ExitCode::FAILURE;
                    }
                    arguments.extend(["--settings".into(), path.into()]);
                }
                if let Some(listen) = args.listen {
                    arguments.extend(["--listen".into(), listen.to_string().into()]);
                }
                for path in &args.plugin_paths {
                    arguments.extend(["--plugin-path".into(), path.into()]);
                }
                if let Some(terminal) = &args.terminal {
                    arguments.extend(["--terminal".into(), terminal.into()]);
                }
                if let Some(pins) = &args.pins.plugin_pins {
                    arguments.extend(["--pins".into(), pins.into()]);
                }
                if let Some(profile) = args.pins.plugin_profile {
                    arguments.extend(["--plugin-profile".into(), profile.as_str().into()]);
                }
                if let Some(keep) = args.pins.keep_verified {
                    arguments.extend(["--keep-verified".into(), keep.to_string().into()]);
                }
                let started = std::env::current_exe().and_then(|program| {
                    ai6::station::runner::spawn_detached(
                        &program,
                        &arguments,
                        &state_dir,
                        &settings.runner,
                    )
                });
                return match started {
                    Ok(info) => {
                        println!(
                            "{}",
                            serde_json::to_string(&info).unwrap_or_else(|_| info.address.clone())
                        );
                        ExitCode::SUCCESS
                    }
                    Err(error) => {
                        eprintln!("ai6: runner did not start: {error}");
                        ExitCode::FAILURE
                    }
                };
            }
            let default_pins = match ai6::bootstrap::platform_config_dir()
                .ok()
                .map(|dir| ai6::PinSet::file_in(&dir))
                .transpose()
            {
                Ok(found) => found.flatten(),
                Err(error) => {
                    eprintln!("ai6: provider library pins: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let policy = match load_plugin_policy(
                args.pins.plugin_pins.as_deref(),
                default_pins.as_deref(),
                args.pins.plugin_profile,
                &state_dir,
            ) {
                Ok(policy) => policy,
                Err(error) => {
                    eprintln!("ai6: provider library pins: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let policy = match args.pins.keep_verified {
                Some(keep) => policy.into_builder().keep_verified(keep).build(),
                None => policy,
            };
            let mut config = ai6::station::runner::RunnerConfig::new(&state_dir)
                .plugin_paths(args.plugin_paths)
                .plugin_policy(policy)
                .limits(settings.runner)
                .provider_configs(settings.providers);
            if let Some(listen) = args.listen {
                config = config.listen(listen);
            }
            if let Some(terminal) = args.terminal {
                config = config.terminal(terminal);
            }
            match ai6::station::runner::serve(config, termination_signal()).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("ai6: runner failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        RunnerCommand::Connect { state_dir } => {
            let state_dir = match resolve(state_dir) {
                Ok(dir) => dir,
                Err(error) => {
                    eprintln!("ai6: runner state directory: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let settings = match ai6::station::runner::RunnerHandoff::in_state_dir(&state_dir) {
                Ok(settings) => settings,
                Err(error) => {
                    eprintln!("ai6: runner settings: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let relayed = tokio::task::spawn_blocking(move || {
                ai6::station::runner::connect_stdio(&state_dir, &settings.runner)
            })
            .await;
            match relayed {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(error)) => {
                    eprintln!("ai6: {error}");
                    ExitCode::from(ai6::station::runner::CONNECT_NOT_RUNNING)
                }
                Err(error) => {
                    eprintln!("ai6: runner connect failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

/// Runs `ai6 theater …`. Blocks on the Theater's transport.
fn theater_command(command: TheaterCommand) -> ExitCode {
    match command {
        TheaterCommand::Provision {
            theater,
            check,
            bootstrap,
            plugin_paths,
            plugin_profile,
        } => provision_command(&theater, check, &bootstrap, plugin_paths, plugin_profile),
        TheaterCommand::Dial(args) => dial::run(&args),
    }
}

/// Runs `ai6 theater provision`.
fn provision_command(
    theater: &str,
    check: bool,
    bootstrap: &BootstrapArg,
    plugin_paths: Vec<PathBuf>,
    plugin_profile: Option<ai6::PluginProfile>,
) -> ExitCode {
    let mut located = match load_bootstrap(bootstrap) {
        Ok(located) => located,
        Err(error) => {
            eprintln!("ai6: {error}");
            return ExitCode::FAILURE;
        }
    };
    let plugins = &mut located.value.station.plugins;
    plugins.paths.extend(plugin_paths);
    plugins.profile = plugin_profile.or(plugins.profile);
    let opened = match open_station(&located) {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("ai6: {error}");
            return ExitCode::FAILURE;
        }
    };
    let station = station_of(&located, &opened);
    let snapshot = match opened.provider.load(&station) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("ai6: {error}");
            return ExitCode::FAILURE;
        }
    };
    let Some(declared) = snapshot.settings.theaters.find(theater) else {
        eprintln!("ai6: the configuration declares no Theater {theater:?}");
        return ExitCode::FAILURE;
    };
    let policy = plugin_policy(&located, &opened, &snapshot);
    let plugins = policy.scan(&located.value.station.plugins.paths);
    ai6::station::plugins::log_scan(plugins.scan_summary());
    let client = match plugins.theater_transport(theater, &declared.access) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("ai6: Theater {theater:?}: {error}");
            let scan = plugins.scan_summary();
            for problem in scan.failed.iter().chain(&scan.unreadable) {
                eprintln!("ai6: plugin path: {problem}");
            }
            return ExitCode::FAILURE;
        }
    };
    let steps = ai6::directorates::q::provision::provision(
        &client,
        &declared,
        check,
        &snapshot.settings.station.limits().provision,
    );
    let mut unfit = false;
    for step in &steps {
        println!(
            "{:<12} {:<18} {}",
            step.status.as_str(),
            step.name,
            step.detail
        );
        unfit |= match step.status {
            ai6::StepStatus::Failed => true,
            ai6::StepStatus::WouldChange => check,
            _ => false,
        };
    }
    if unfit {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Resolves on Ctrl-C, and on SIGTERM where there is one, so a service manager's stop is a
/// clean shutdown.
async fn termination_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = terminate.recv() => {}
                    _ = shutdown_signal() => {}
                }
            }
            Err(_) => shutdown_signal().await,
        }
    }
    #[cfg(not(unix))]
    shutdown_signal().await;
}

fn station_identity(bootstrap: &BootstrapArg) -> Result<identity::Identity, String> {
    let located = load_bootstrap(bootstrap)?;
    let dir = located.identity_dir().map_err(|error| error.to_string())?;
    identity::open_identity(&dir).map_err(|error| error.to_string())
}

fn api_token_command(bootstrap: &BootstrapArg, command: ApiTokenCommand) -> Result<String, String> {
    let located = load_bootstrap(bootstrap)?;
    let path = located
        .state_dir()
        .map_err(|error| error.to_string())?
        .join(ai6::station::server::API_TOKEN_FILE);
    match command {
        ApiTokenCommand::Rotate => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            ai6::station::runner::rotate_token_at(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Ok(format!("the API token was rotated: {}\n", path.display()))
        }
    }
}

fn sleeper_command(bootstrap: &BootstrapArg, command: SleeperCommand) -> Result<String, String> {
    let located = load_bootstrap(bootstrap)?;
    let location = located
        .provider_location()
        .map_err(|error| error.to_string())?;
    let roster = open_provider(&location, &located.value)?
        .load("")
        .map_err(|e| e.to_string())?
        .roster;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    // What keeps a sleeper's pin from placing, as a sentence, when something does.
    let pin_problem = |operation: &str, name: &str| -> Option<String> {
        roster
            .pin_problems(now)
            .into_iter()
            .find(|problem| {
                problem.operation == operation && problem.holder == format!("sleeper {name}")
            })
            .map(|problem| format!("pins Agent {}, which {}", problem.agent, problem.reason))
    };
    let registry = open_registry(&located)?;
    let find = |operation: &str, name: &str| -> Result<(String, ai6::Sleeper, bool), String> {
        let operation = roster.operation(operation).map_err(|e| e.to_string())?;
        let sleeper = operation
            .sleepers
            .get(name)
            .ok_or_else(|| format!("Operation {} has no sleeper {name:?}", operation.id))?;
        Ok((
            operation.id.clone(),
            sleeper.clone(),
            operation.green_ink.pause_lane(),
        ))
    };
    match command {
        SleeperCommand::List => {
            let mut output = String::new();
            for operation in roster.operations() {
                for (name, sleeper) in &operation.sleepers {
                    let state = match registry
                        .sleeper_authorization(&operation.id, name)
                        .map_err(|e| e.to_string())?
                    {
                        Some(approval) if approval.fingerprint == sleeper.fingerprint() => {
                            format!("authorized by {}", approval.authorized_by)
                        }
                        Some(_) => "changed since it was authorized".to_owned(),
                        None => "waiting for authorization".to_owned(),
                    };
                    let state = match pin_problem(&operation.id, name) {
                        Some(problem) => format!("{state}; its pin is unqualified: {problem}"),
                        None => state,
                    };
                    output.push_str(&format!(
                        "{} {name}  [{}]  {}  {state}\n",
                        operation.id,
                        sleeper.when(),
                        sleeper.title
                    ));
                }
            }
            if output.is_empty() {
                output.push_str("No sleepers are configured.\n");
            }
            Ok(output)
        }
        SleeperCommand::Authorize { operation, name } => {
            let (operation, sleeper, _) = find(&operation, &name)?;
            let by = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "operator".to_owned());
            if let Some(problem) = pin_problem(&operation, &name) {
                return Err(format!("sleeper {name} {problem}"));
            }
            registry
                .authorize_sleeper(&operation, &name, &sleeper, &by, now)
                .map_err(|e| e.to_string())?;
            Ok(format!(
                "Authorized sleeper {name} of Operation {operation}: [{}] {}\n",
                sleeper.when(),
                sleeper.title
            ))
        }
        SleeperCommand::Revoke { operation, name } => {
            let (operation, _, _) = find(&operation, &name)?;
            let had = registry
                .revoke_sleeper(&operation, &name)
                .map_err(|e| e.to_string())?;
            Ok(if had {
                format!("Revoked sleeper {name} of Operation {operation}\n")
            } else {
                format!("Sleeper {name} of Operation {operation} was not authorized\n")
            })
        }
        SleeperCommand::Fire {
            operation,
            name,
            supersede,
        } => {
            let (operation, sleeper, pause_lane) = find(&operation, &name)?;
            let by = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "operator".to_owned());
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs() as i64);
            let ran = ai6::run_sleeper_now(
                registry.as_ref(),
                (&operation, &name, &sleeper),
                (&by, now, supersede),
                "cli",
                pause_lane,
            )
            .map_err(|e| e.to_string())?;
            match ran {
                ai6::RunNow::Fired(window) => Ok(format!(
                    "Sleeper {name} of Operation {operation} was queued now as window {window}\n"
                )),
                ai6::RunNow::Requested(window) => Ok(format!(
                    "Sleeper {name} of Operation {operation} will run now as window {window} \
                     once its Run in flight is superseded\n"
                )),
                ai6::RunNow::Refused(reason) => Err(format!(
                    "Sleeper {name} of Operation {operation} was not run: {reason}"
                )),
            }
        }
    }
}

/// Runs `ai6 secret-trust`. A private key is written to its file and never printed.
fn secret_trust_command(
    bootstrap: &BootstrapArg,
    command: SecretTrustCommand,
) -> Result<String, String> {
    use ai6::directorates::q::sealing::{
        Certificate, PROMPT_KEY_FILE, PromptKey, PromptPublicKey, Purpose, Recipient,
        SEALING_KEY_FILE, SIGNING_KEY_FILE, SealingKey, SealingPublicKey, SigningKey,
        StationCertificate, TRUST_FILE, TrustFile,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64());
    let read_key = |path: &Path| -> Result<SigningKey, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        SigningKey::from_text(&text)
            .ok_or_else(|| format!("{} holds no signing key", path.display()))
    };
    match command {
        SecretTrustCommand::Keygen { out } => {
            let key = SigningKey::generate();
            // Made readable by this user alone, so the key is never in a file others can open.
            ai6::directorates::q::sealing::create_private_file(&out, key.to_text().as_bytes())
                .map_err(|e| format!("{}: {e}", out.display()))?;
            Ok(format!("{}\n", key.public_key().to_text()))
        }
        SecretTrustCommand::Certify {
            root,
            subject,
            key,
            purposes,
            serial,
            days,
        } => {
            let root = read_key(&root)?;
            let key = ai6::directorates::q::sealing::PublicKey::parse(&key)
                .ok_or("the key is no ed25519:HEX key")?;
            let purposes: std::collections::BTreeSet<Purpose> = purposes
                .iter()
                .map(|text| match Purpose::parse(text) {
                    Some(
                        purpose @ (Purpose::ScopeKeyRecords
                        | Purpose::SecretRequests
                        | Purpose::StationSealing
                        | Purpose::SecretFrontends),
                    ) => Ok(purpose),
                    _ => Err(format!(
                        "{text:?} is no purpose here: scope-key-records, secret-requests, \
                         station-sealing or secret-frontends (a Station is certified with \
                         certify-station)"
                    )),
                })
                .collect::<Result<_, _>>()?;
            // Certifying devices is the gateway's purpose, and M's key must never hold it: whoever
            // holds it can make any key a person's device.
            if purposes.contains(&Purpose::SecretFrontends)
                && (subject == "m"
                    || purposes.contains(&Purpose::ScopeKeyRecords)
                    || purposes.contains(&Purpose::StationSealing))
            {
                return Err(
                    "secret-frontends is the gateway's purpose: not for subject m, and \
                            not with scope-key-records or station-sealing"
                        .to_owned(),
                );
            }
            if !(days.is_finite() && days > 0.0) {
                return Err("--days must be above zero".to_owned());
            }
            let certificate = Certificate::issue(
                &root,
                &subject,
                &key,
                purposes,
                serial,
                (now, now + days * 86_400.0),
            );
            Ok(format!("{}\n", certificate.to_json()))
        }
        SecretTrustCommand::StationKeys => {
            let located = load_bootstrap(bootstrap)?;
            let dir = located.identity_dir().map_err(|error| error.to_string())?;
            let station = station_in(&located, &located.state_dir().map_err(|e| e.to_string())?);
            let sealing = SealingKey::open_or_create(&dir.join(SEALING_KEY_FILE))
                .map_err(|e| e.to_string())?;
            let signing = SigningKey::open_or_create(&dir.join(SIGNING_KEY_FILE))
                .map_err(|e| e.to_string())?;
            let prompt =
                PromptKey::open_or_create(&dir.join(PROMPT_KEY_FILE)).map_err(|e| e.to_string())?;
            Ok(format!(
                "station\t{station}\nsealing-key\t{}\nsigning-key\t{}\nprompt-key\t{}\n",
                sealing.public_key().to_text(),
                signing.public_key().to_text(),
                prompt.public_key().to_text()
            ))
        }
        SecretTrustCommand::CertifyStation {
            issuer,
            issuer_certificate,
            station,
            sealing_key,
            signing_key,
            prompt_key,
            drop_prompt_key,
            headquarters,
            serial,
            days,
            out,
            publish,
        } => {
            let issuer = read_key(&issuer)?;
            let issuer_certificate = issuer_certificate
                .map(|path| {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    Certificate::from_json(&text)
                        .ok_or_else(|| format!("{} holds no certificate", path.display()))
                })
                .transpose()?;
            if let Some(held) = &issuer_certificate {
                if held.key != issuer.public_key().to_text() {
                    return Err("the issuer's certificate is for another key".to_owned());
                }
                if !held.purposes.contains(&Purpose::StationSealing) {
                    return Err(
                        "the issuer's certificate does not allow station-sealing: certify M's key \
                         with --purpose station-sealing"
                            .to_owned(),
                    );
                }
            }
            if SealingPublicKey::parse(&sealing_key).is_none() {
                return Err("the sealing key is no sealing key".to_owned());
            }
            // A prompt key is a floor that only rises: once a certificate names one, every host that
            // saw it refuses a later certificate of the same serial or lower, and a Station whose
            // certificate names none after one that did is refused as older. Dropping it is a
            // choice, made with `--drop-prompt-key`, when the Registry this host reaches holds a
            // certificate that names one.
            if prompt_key.is_none() && !drop_prompt_key && (publish || bootstrap.config.is_some()) {
                let located = load_bootstrap(bootstrap)?;
                let opened = open_station(&located)?;
                let current = ai6::directorates::q::sealing::station_certificate(
                    opened.registry.as_ref(),
                    &station,
                )
                .map_err(|e| e.to_string())?;
                if current.is_some_and(|held| held.certificate.prompt.is_some()) {
                    return Err(format!(
                        "the Registry's certificate for {station} names a prompt key, and this one \
                         would drop it: pass --prompt-key p256:KEY (as `station-keys` prints it) to \
                         keep it, or --drop-prompt-key to drop it on purpose"
                    ));
                }
            }
            let answers = ai6::directorates::q::sealing::PublicKey::parse(&signing_key)
                .ok_or("the signing key is no ed25519:HEX key")?;
            if !(days.is_finite() && days > 0.0) {
                return Err("--days must be above zero".to_owned());
            }
            let window = (now, now + days * 86_400.0);
            let certificate = match &prompt_key {
                Some(text) => {
                    let prompt = PromptPublicKey::parse(text)
                        .ok_or("the prompt key is no p256:BASE64URL key")?;
                    Certificate::issue_prompt_station(
                        &issuer,
                        &station,
                        &sealing_key,
                        &answers,
                        &prompt,
                        headquarters,
                        serial,
                        window,
                    )
                }
                None => Certificate::issue_station(
                    &issuer,
                    &station,
                    &sealing_key,
                    &answers,
                    headquarters,
                    serial,
                    window,
                ),
            };
            let held = StationCertificate {
                certificate,
                issuer: issuer_certificate,
            };
            let mut said = String::new();
            if let Some(out) = &out {
                ai6::directorates::q::sealing::write_sealing_file(out, held.to_json().as_bytes())
                    .map_err(|e| format!("{}: {e}", out.display()))?;
                said.push_str(&format!("Wrote {}\n", out.display()));
            }
            if publish {
                let located = load_bootstrap(bootstrap)?;
                let opened = open_station(&located)?;
                let writer = station_of(&located, &opened);
                ai6::directorates::q::sealing::publish_station_certificate(
                    opened.registry.as_ref(),
                    &held,
                    &writer,
                    now,
                )
                .map_err(|e| e.to_string())?;
                said.push_str(&format!("Stored {station}'s certificate in the Registry\n"));
            }
            if said.is_empty() {
                said = format!("{}\n", held.to_json());
            }
            Ok(said)
        }
        SecretTrustCommand::RotateStation { certificate, force } => {
            station_rotation::activate(bootstrap, &certificate, force, now)
        }
        SecretTrustCommand::Pin {
            out,
            roots,
            unsigned,
            uncertified_stations,
            clock_skew,
            request_lifetime_max,
            signer_file,
            ignore_revocations,
            revocation_refresh,
            device_lifetime_max,
        } => {
            let file = TrustFile {
                roots,
                unsigned,
                uncertified_stations,
                clock_skew,
                request_lifetime_max,
                signer_file,
                ignore_revocations,
                revocation_refresh,
                device_lifetime_max,
            };
            file.trust().map_err(|e| e.to_string())?;
            file.save(&out)
                .map_err(|e| format!("{}: {e}", out.display()))?;
            Ok(format!(
                "Wrote {} (the Station reads it at start)\n",
                out.display()
            ))
        }
        SecretTrustCommand::Revoke {
            root,
            subject,
            serial,
            out,
            publish,
            force,
        } => {
            let root = read_key(&root)?;
            // A device key is revoked for every serial it was or will be certified under.
            if let Some(id) = subject.strip_prefix("device:") {
                let hex = id.strip_prefix("sha256:").unwrap_or_default();
                // The identity a certificate audits is lowercase, and a revocation of another spelling
                // would revoke nothing: it is refused, not folded.
                if hex.len() != 64
                    || !hex
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(format!(
                        "a device is named device:sha256:HEX, 64 lowercase hexadecimal digits \
                         (device:sha256:{}), not {subject:?}",
                        hex.to_ascii_lowercase()
                    ));
                }
                if serial != 0 {
                    return Err(
                        "a device key is revoked for every serial: use --serial 0".to_owned()
                    );
                }
            }
            let revocation =
                ai6::directorates::q::sealing::Revocation::issue(&root, &subject, serial, now);
            let target = if publish {
                let located = load_bootstrap(bootstrap)?;
                let opened = open_station(&located)?;
                let writer = station_of(&located, &opened);
                station_rotation::check_revoke_target(
                    opened.registry.as_ref(),
                    &opened.identity_dir,
                    &writer,
                    &subject,
                    serial,
                    force,
                )?;
                Some((opened, writer))
            } else {
                None
            };
            let mut said = String::new();
            if let Some(out) = &out {
                ai6::directorates::q::sealing::write_sealing_file(
                    out,
                    revocation.to_json().as_bytes(),
                )
                .map_err(|e| format!("{}: {e}", out.display()))?;
                said.push_str(&format!("Wrote {}\n", out.display()));
            }
            if let Some((opened, writer)) = target {
                station_rotation::publish_revocation_audited(
                    opened.registry.as_ref(),
                    &opened.identity_dir,
                    &writer,
                    &revocation,
                    now,
                )?;
                said.push_str(&format!(
                    "Stored the revocation of {subject}'s serial {serial} in the Registry\n"
                ));
            }
            if said.is_empty() {
                said = format!("{}\n", revocation.to_json());
            }
            Ok(said)
        }
        SecretTrustCommand::SealKey {
            key,
            certificate,
            stations,
        } => {
            let located = load_bootstrap(bootstrap)?;
            let opened = open_station(&located)?;
            let station = station_of(&located, &opened);
            let key = read_key(&key)?;
            let certificate = std::fs::read_to_string(&certificate)
                .map_err(|e| format!("{}: {e}", certificate.display()))?;
            let certificate = Certificate::from_json(&certificate)
                .ok_or("the certificate file holds no certificate")?;
            if certificate.key != key.public_key().to_text() {
                return Err("the certificate is for another key".to_owned());
            }
            let vault = ai6::open_sealing_vault(&opened.identity_dir, &opened.registry, &station)
                .map_err(|error| format!("this host's sealing key: {error}"))?;
            let eligible: Vec<Recipient> = stations.iter().map(Recipient::named).collect();
            vault
                .seal_m_key(&key, &certificate, &eligible, now)
                .map_err(|e| e.to_string())?;
            Ok(format!("M's key is sealed to {}\n", stations.join(", ")))
        }
        SecretTrustCommand::Resign => {
            let located = load_bootstrap(bootstrap)?;
            let opened = open_station(&located)?;
            let station = station_of(&located, &opened);
            let vault = ai6::open_sealing_vault(&opened.identity_dir, &opened.registry, &station)
                .map_err(|error| format!("this host's sealing key: {error}"))?;
            if !vault.can_sign() {
                return Err(format!(
                    "this host holds no key M signs with (see {TRUST_FILE})"
                ));
            }
            let done = vault.resign_scope_keys(now).map_err(|e| e.to_string())?;
            Ok(format!("Signed {done} scope key record(s) again\n"))
        }
        SecretTrustCommand::Check { name, scope } => {
            let located = load_bootstrap(bootstrap)?;
            let opened = open_station(&located)?;
            let station = station_of(&located, &opened);
            if station.is_empty() {
                return Err(
                    "this host has no Station ID: set `[station] id` in the bootstrap file, or \
                     run `ai6 serve` once"
                        .to_owned(),
                );
            }
            let expected = scope
                .as_deref()
                .map(ai6::directorates::q::sealing::Scope::parse)
                .transpose()
                .map_err(|e| e.to_string())?;
            let vault =
                ai6::open_existing_sealing_vault(&opened.identity_dir, &opened.registry, &station)
                    .map_err(|error| format!("this host's sealing key: {error}"))?;
            let digest = vault
                .check_value(&name, expected.as_ref())
                .map_err(|e| e.to_string())?;
            let by = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                .unwrap_or_else(|| "operator".to_owned());
            let actor: String = format!("operator:{by}").chars().take(256).collect();
            let operation = match digest.scope.owner() {
                Some(("operation", id)) => id.to_owned(),
                _ => String::new(),
            };
            let target: String = format!(
                "{} scope={} revision={} sha256={}",
                digest.name, digest.scope, digest.revision, digest.sha256
            )
            .chars()
            .filter(|c| !c.is_control())
            .take(512)
            .collect();
            let audit = ai6::directorates::registry::store::AuditRecord {
                id: format!("secret-check-{}", uuid::Uuid::new_v4().simple()),
                actor,
                action: "secret.check".to_owned(),
                operation,
                resource: Some(format!("station:{station}")),
                target,
                at: now.max(1.0),
            };
            opened
                .registry
                .record_audit(&audit)
                .map_err(|e| format!("the audit record was not written: {e}"))?;
            Ok(format!(
                "station\t{station}\nname\t{}\nscope\t{}\nrevision\t{}\nkey-id\t{}\nsha256\t{}\n",
                digest.name, digest.scope, digest.revision, digest.key_id, digest.sha256
            ))
        }
    }
}

/// Runs `ai6 pools`: the account's declaration comes from this Station's records, and a login is
/// sealed and opened with this host's sealing key.
fn pools_command(bootstrap: &BootstrapArg, command: PoolsCommand) -> Result<String, String> {
    use ai6::directorates::q::login_admin as admin;
    use ai6::directorates::q::sealing::Recipient;
    use ai6::station::renewer::ProviderRenewer;

    let located = load_bootstrap(bootstrap)?;
    let opened = open_station(&located)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64());
    if matches!(command, PoolsCommand::List) {
        let states = opened.registry.accounts().map_err(|e| e.to_string())?;
        let mut output = String::new();
        for state in states.iter().filter(|state| {
            state.login.is_some() || state.profile().is_some_and(|profile| profile.sealed_login)
        }) {
            let standing = match &state.login {
                Some(login) => ai6::directorates::q::login_standing::standing(login, now),
                None => "NEEDS A PERSON: no login was added".to_owned(),
            };
            output.push_str(&format!("{}\t{standing}\n", state.account));
        }
        if output.is_empty() {
            output.push_str("No account keeps a login in the Registry.\n");
        }
        return Ok(output);
    }
    let station = station_of(&located, &opened);
    if station.is_empty() {
        return Err(
            "this host has no Station ID: set `[station] id` in the bootstrap file, or run \
             `ai6 serve` once"
                .to_owned(),
        );
    }
    let settings = opened
        .provider
        .load(&station)
        .map_err(|error| error.to_string())?
        .settings;
    let (pool_id, account_id) = match &command {
        PoolsCommand::List => unreachable!("handled above"),
        PoolsCommand::AddLogin { pool, account, .. }
        | PoolsCommand::AddStation { pool, account, .. }
        | PoolsCommand::RemoveStation { pool, account, .. }
        | PoolsCommand::RemoveLogin { pool, account, .. } => (pool.clone(), account.clone()),
    };
    let reference = ai6::AccountRef::new(&pool_id, &account_id);
    let pool = settings
        .loadouts
        .pool(&pool_id)
        .ok_or_else(|| format!("this Station's records declare no pool {pool_id:?}"))?;
    let declared = pool
        .get(&account_id)
        .ok_or_else(|| format!("pool {pool_id:?} declares no account {account_id:?}"))?;
    let vault = ai6::open_sealing_vault(&opened.identity_dir, &opened.registry, &station)
        .map_err(|error| format!("this host's sealing key: {error}"))?;
    let actor = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "operator".to_owned());
    let refused = |error: admin::AdminError| error.to_string();
    match command {
        PoolsCommand::List => unreachable!("handled above"),
        PoolsCommand::AddLogin {
            handler,
            from,
            stations,
            replace,
            ..
        } => {
            if pool.handler() != handler {
                return Err(format!(
                    "pool {pool_id:?} serves the handler {:?}, not {handler:?}",
                    pool.handler()
                ));
            }
            let from = match from {
                Some(from) => from,
                None => std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(PathBuf::from)
                    .ok_or("no home directory: pass --from")?,
            };
            let named = if stations.is_empty() {
                vec![station.clone()]
            } else {
                stations
            };
            let recipients: Vec<Recipient> = named.iter().map(Recipient::named).collect();
            admin::add_login(
                &vault,
                &actor,
                &reference,
                declared,
                admin::Source {
                    from: &from,
                    stations: &recipients,
                    replace,
                },
                now,
            )
            .map_err(refused)?;
            Ok(format!(
                "Sealed {reference}'s login to {}\n",
                named.join(", ")
            ))
        }
        PoolsCommand::AddStation { station: other, .. } => {
            admin::add_station(&vault, &actor, &reference, &Recipient::named(&other), now)
                .map_err(refused)?;
            Ok(format!("{reference}'s login is now sealed to {other}\n"))
        }
        PoolsCommand::RemoveStation { station: other, .. } => {
            admin::remove_station(&vault, &actor, &reference, &other, now).map_err(refused)?;
            Ok(format!(
                "{reference}'s login is no longer sealed to {other}\n"
            ))
        }
        PoolsCommand::RemoveLogin { sign_out, .. } => {
            if sign_out {
                let scratch = opened.state_dir.join("accounts");
                admin::sign_out_and_forget(
                    &vault,
                    admin::Commands {
                        renewer: &ProviderRenewer::default(),
                        scratch: &scratch,
                        timeout: settings.station.accounts.renew_timeout.0,
                    },
                    &actor,
                    &reference,
                    declared,
                    now,
                )
                .map_err(refused)?;
                Ok(format!(
                    "Signed {reference} out at its provider and forgot its login\n"
                ))
            } else {
                admin::forget_login(opened.registry.as_ref(), &actor, &station, &reference, now)
                    .map_err(refused)?;
                Ok(format!(
                    "Forgot {reference}'s login; it is still signed in at its provider\n"
                ))
            }
        }
    }
}

fn quarantine_command(
    bootstrap: &BootstrapArg,
    command: QuarantineCommand,
) -> Result<String, String> {
    let registry = open_registry(&load_bootstrap(bootstrap)?)?;
    let scope = |operation: Option<String>, all: bool| -> Result<Option<String>, String> {
        match (operation, all) {
            (Some(operation), false) => Ok(Some(operation)),
            (None, true) => Ok(None),
            _ => Err("name an Operation with --operation, or pass --all".to_owned()),
        }
    };
    match command {
        QuarantineCommand::List => {
            let records = registry.quarantines().map_err(|e| e.to_string())?;
            if records.is_empty() {
                return Ok("No Agents are quarantined.\n".to_owned());
            }
            let mut output = String::from("AGENT\tOPERATION\tBY\tREASON\n");
            for record in records {
                output.push_str(&format!(
                    "{}\t{}\t{}\t{}\n",
                    record.agent,
                    record.operation.as_deref().unwrap_or("(all)"),
                    record.by,
                    record.reason
                ));
            }
            Ok(output)
        }
        QuarantineCommand::Add {
            agent,
            reason,
            operation,
            all,
        } => {
            let scope = if operation.is_none() && !all {
                None
            } else {
                scope(operation, all)?
            };
            let by = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "operator".to_owned());
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |elapsed| elapsed.as_secs_f64());
            let record = ai6::Quarantine::new(&agent, scope.clone(), reason, by, now);
            registry
                .quarantine_agent(&record)
                .map_err(|e| e.to_string())?;
            Ok(format!(
                "Quarantined {agent} in {}\n",
                scope.as_deref().unwrap_or("every Operation")
            ))
        }
        QuarantineCommand::Release {
            agent,
            operation,
            all,
            reason,
        } => {
            let scope = scope(operation, all)?;
            let reason = reason.trim().to_owned();
            if reason.is_empty()
                || reason.chars().count() > 512
                || reason.chars().any(char::is_control)
            {
                return Err("--reason is 1 to 512 characters without control characters".to_owned());
            }
            let had = registry
                .release_quarantine(&agent, scope.as_deref())
                .map_err(|e| e.to_string())?;
            if had {
                let by = std::env::var("USER")
                    .or_else(|_| std::env::var("USERNAME"))
                    .unwrap_or_else(|_| "operator".to_owned());
                let audit = ai6::directorates::registry::store::AuditRecord {
                    id: format!("agent.quarantine.release-{}", uuid::Uuid::new_v4().simple()),
                    actor: format!("operator:{by}"),
                    action: "agent.quarantine.release".to_owned(),
                    operation: scope.clone().unwrap_or_default(),
                    resource: scope.is_none().then(|| "config:agent".to_owned()),
                    target: format!("{agent}: {reason}").chars().take(512).collect(),
                    at: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(1.0, |elapsed| elapsed.as_secs_f64()),
                };
                registry.record_audit(&audit).map_err(|e| e.to_string())?;
            }
            Ok(if had {
                format!("Released {agent}\n")
            } else {
                format!("{agent} was not quarantined there\n")
            })
        }
    }
}

fn parse_valid_for(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let (digits, unit) = text.split_at(
        text.find(|character: char| !character.is_ascii_digit())
            .unwrap_or(text.len()),
    );
    let count: u64 = digits
        .parse()
        .map_err(|_| format!("{text:?} is not a time: write 90, 30m, 24h or 7d"))?;
    let seconds = match unit {
        "" | "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        "d" => 24 * 60 * 60,
        _ => return Err(format!("{text:?} is not a time: write 90, 30m, 24h or 7d")),
    };
    count
        .checked_mul(seconds)
        .map(Duration::from_secs)
        .ok_or_else(|| format!("{text:?} is too long"))
}

/// The address the running Station's `/internal` API is at, and its token.
fn station_api(located: &Located<Bootstrap>, opened: &Opened) -> Result<(String, String), String> {
    let mut address = located.listen();
    if address.ip().is_unspecified() {
        address.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
    }
    let file = opened.state_dir.join(ai6::station::server::API_TOKEN_FILE);
    let token = std::fs::read_to_string(&file)
        .map_err(|error| format!("the Station's API token ({}): {error}", file.display()))?;
    Ok((format!("http://{address}"), token.trim().to_owned()))
}

/// One call to the running Station's pairing routes: the status it answered and its body, which is
/// empty when it could not be read.
fn station_call(
    (base, token): &(String, String),
    method: &str,
    path: &str,
) -> Result<(u16, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{base}{path}");
    let authorization = format!("Bearer {token}");
    let mut response = match method {
        "GET" => agent.get(&url).header("Authorization", &authorization).call(),
        "DELETE" => agent
            .delete(&url)
            .header("Authorization", &authorization)
            .call(),
        _ => agent
            .post(&url)
            .header("Authorization", &authorization)
            .send_empty(),
    }
    .map_err(|error| {
        format!("this Station's API at {base} did not answer ({error}); is `ai6 serve` running with [station.peers] listen set?")
    })?;
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_string().unwrap_or_default();
    Ok((status, body))
}

/// One call to the Station's pairing routes whose answer is a `T`, or why it refused.
fn station_pairing_call<T: serde::de::DeserializeOwned>(
    api: &(String, String),
    method: &str,
    path: &str,
) -> Result<T, String> {
    let (status, body) = station_call(api, method, path)?;
    if !(200..300).contains(&status) {
        return Err(station_refusal(status, path, &body));
    }
    serde_json::from_str(&body).map_err(|error| {
        format!("the Station's answer to {path} is not one this ai6 reads: {error}")
    })
}

/// One call to the Station's pairing routes that answers with no body, or why it refused.
fn station_pairing_send(api: &(String, String), method: &str, path: &str) -> Result<(), String> {
    let (status, body) = station_call(api, method, path)?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(station_refusal(status, path, &body))
    }
}

/// Why the Station's API refused a call: `body` is what it answered.
fn station_refusal(status: u16, path: &str, body: &str) -> String {
    let said = serde_json::from_str::<DeskRefusal>(body).ok();
    let json = serde_json::from_str::<serde::de::IgnoredAny>(body).is_ok();
    match status {
        401 => "the Station's API refused its token".to_owned(),
        404 if !json => format!(
            "the Station answered 404 for {path}: it may run no peer listener (set [station.peers] listen and restart it)"
        ),
        _ => said.map_or_else(
            || format!("the Station answered {status}"),
            |said| said.error,
        ),
    }
}

/// A device-flow joiner as the Station shows it to the person who decides.
fn device_text(device: &DeskDevice) -> String {
    format!(
        "  Station  {}\n  from     {}\n  label    {:?} (the joiner's own word: it proves nothing)\n",
        device.id,
        device.source.as_deref().unwrap_or("an address not shown"),
        device.label,
    )
}

async fn peer_command(bootstrap: &BootstrapArg, command: PeerCommand) -> Result<String, String> {
    let located = load_bootstrap(bootstrap)?;
    let dir = located.identity_dir().map_err(|error| error.to_string())?;
    let opened = open_station(&located)?;
    let station_record = opened
        .provider
        .load(&station_of(&located, &opened))
        .map_err(|error| error.to_string())?;
    let policy = station_record.settings.tls_policy()?;
    let peers_limits = station_record.settings.station.limits().peers;
    let peers = identity::open_peers(&dir, &policy).map_err(|error| error.to_string())?;
    match command {
        PeerCommand::Accept { id } => {
            let id = id
                .parse::<identity::PeerId>()
                .map_err(|error| error.to_string())?;
            peers.accept(&id).map_err(|error| error.to_string())?;
            Ok(format!("Accepted station {id}\n"))
        }
        PeerCommand::Waiting => {
            let waiting = peers.waiting().map_err(|error| error.to_string())?;
            if waiting.is_empty() {
                Ok("No Stations are waiting for acceptance.\n".to_owned())
            } else {
                Ok(format!(
                    "Stations waiting for acceptance:\n{}\n",
                    waiting
                        .iter()
                        .map(|entry| match entry.source {
                            Some(source) => format!("  {}  from {source}", entry.id),
                            None => format!("  {}", entry.id),
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                ))
            }
        }
        PeerCommand::Invite {
            uses,
            valid_for,
            label,
            address,
        } => {
            let identity = identity::open_identity(&dir).map_err(|error| error.to_string())?;
            let mut options = ai6::station::identity::InvitationOptions::default();
            options.uses = uses;
            options.valid_for = parse_valid_for(&valid_for)?;
            peers_limits
                .check_invitation(options.uses, options.valid_for)
                .map_err(|(_, error)| error)?;
            let invitation = peers
                .invite(
                    &ai6::station::identity::random(),
                    options,
                    label.as_deref().unwrap_or(""),
                )
                .map_err(|error| error.to_string())?;
            let address = address.or_else(|| {
                located
                    .value
                    .station
                    .peers
                    .listen
                    .filter(|listen| !listen.ip().is_unspecified())
                    .map(|listen| listen.to_string())
            });
            let link = ai6::station::pairing::JoinLink {
                inviter: identity.fingerprint(),
                secret: Some(invitation.secret),
                address,
            };
            Ok(format!(
                "Invitation {} for {uses} use(s), good for {valid_for}.\n\
                 Hand this link to the joining Station's operator by a channel only they can read; \
                 whoever holds it before it is used up or expires can join:\n{link}\n\
                 There: ai6 peer join LINK\n",
                invitation.id()
            ))
        }
        PeerCommand::Join {
            link,
            address,
            pin,
            label,
        } => {
            let identity = identity::open_identity(&dir).map_err(|error| error.to_string())?;
            let (joined, dialed) = match pin {
                Some(pin) => {
                    let address = address.or(link).ok_or(
                        "--pin needs the Station's address: ai6 peer join --pin PIN ADDRESS",
                    )?;
                    let joined = ai6::station::pairing::join_with_pin(
                        &identity, &peers, &policy, &address, &pin,
                    )
                    .await;
                    (joined, address)
                }
                None => {
                    let link = ai6::station::pairing::JoinLink::parse(
                        &link.ok_or("give the link: ai6 peer join LINK")?,
                    )?;
                    let address = address
                        .or_else(|| link.address.clone())
                        .ok_or("the link names no address: add --address HOST:PORT")?;
                    let label = label.unwrap_or_else(|| "an AI6 Station".to_owned());
                    let joined = ai6::station::pairing::join(
                        &identity,
                        &peers,
                        &policy,
                        &link,
                        &address,
                        &label,
                        |code| {
                            eprintln!(
                                "Give this code to the operator of that Station, who runs `ai6 peer approve {code}` there:\n  {code}"
                            );
                        },
                    )
                    .await;
                    (joined, address)
                }
            };
            let joined = joined.map_err(|error| error.to_string())?;
            // Where the Station answered, so this one can later hand it a successor certificate.
            let _ = identity::PeerAddresses::at(&dir).remember(&joined.peer, &dialed);
            Ok(format!(
                "Paired by {}: this Station now pins Station {}.\n",
                joined.mode, joined.peer
            ))
        }
        PeerCommand::Ping { id, address } => {
            let identity = identity::open_identity(&dir).map_err(|error| error.to_string())?;
            let id = id
                .parse::<identity::PeerId>()
                .map_err(|error| error.to_string())?;
            let said = ai6::station::pairing::greet(&identity, &id, &policy, &address)
                .await
                .map_err(|error| error.to_string())?;
            let _ = identity::PeerAddresses::at(&dir).remember(&id, &address);
            Ok(format!("{said}\n"))
        }
        PeerCommand::Pin { clear } => {
            let api = station_api(&located, &opened)?;
            if clear {
                station_pairing_send(&api, "DELETE", "/internal/pairing/pin")?;
                return Ok("The shown PIN is withdrawn.\n".to_owned());
            }
            let shown: DeskPin = station_pairing_call(&api, "POST", "/internal/pairing/pin")?;
            let listed: DeskStatus = station_pairing_call(&api, "GET", "/internal/pairing")?;
            Ok(pin_text(&shown, &listed))
        }
        PeerCommand::Pending { code } => {
            let api = station_api(&located, &opened)?;
            match code {
                Some(code) => {
                    let device: DeskDevice = station_pairing_call(
                        &api,
                        "GET",
                        &format!("/internal/pairing/devices/{code}"),
                    )?;
                    Ok(format!(
                        "A Station waits with that code:\n{}ai6 peer approve {code}, or ai6 peer deny {code}\n",
                        device_text(&device)
                    ))
                }
                None => {
                    let status: DeskStatus =
                        station_pairing_call(&api, "GET", "/internal/pairing")?;
                    Ok(pending_text(&status))
                }
            }
        }
        PeerCommand::Approve { code } => {
            let api = station_api(&located, &opened)?;
            let device: DeskDevice = station_pairing_call(
                &api,
                "POST",
                &format!("/internal/pairing/devices/{code}/approve"),
            )?;
            Ok(format!("Approved:\n{}", device_text(&device)))
        }
        PeerCommand::Deny { code } => {
            let api = station_api(&located, &opened)?;
            let device: DeskDevice = station_pairing_call(
                &api,
                "POST",
                &format!("/internal/pairing/devices/{code}/deny"),
            )?;
            Ok(format!("Denied:\n{}", device_text(&device)))
        }
    }
}

/// What `ai6 peer pin` prints of the PIN just shown and the Station's pairing status.
fn pin_text(shown: &DeskPin, listed: &DeskStatus) -> String {
    format!(
        "PIN {} (replaces any shown before; {} tries). Type it at the joining Station: \
         ai6 peer join --pin PIN ADDRESS\n",
        shown.pin, listed.options.pin_attempts,
    )
}

/// What `ai6 peer pending` prints of the Station's pairing status.
fn pending_text(status: &DeskStatus) -> String {
    let mut text = format!(
        "This Station {} pairs by: invitation {}, device flow {}, PIN {}.\n",
        status.id,
        on_off(status.options.invitation),
        on_off(status.options.device),
        on_off(status.options.pin),
    );
    if let Some(shown) = &status.pin {
        text.push_str(&format!("A PIN is shown: {}\n", shown.pin));
    }
    for slot in &status.slots {
        text.push_str(&format!("PIN slot {}: Station {}\n", slot.slot, slot.id));
    }
    text.push_str(
        "A device-flow joiner shows its code to its own operator, who gives it to you: \
         ai6 peer pending CODE.\n",
    );
    text
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// The listener for other Stations `[station.peers] listen` (or `--peer-listen`) asks for, under
/// the Station's TLS policy and `station` record's `[peers]` options; none when it names no
/// address.
fn peer_service(
    located: &Located<Bootstrap>,
    opened: &Opened,
) -> Result<Option<Arc<ai6::station::pairing::PeerService>>, String> {
    let listen = located.value.station.peers.listen;
    if listen.is_none() {
        return Ok(None);
    }
    let snapshot = opened
        .provider
        .load(&station_of(located, opened))
        .map_err(|error| error.to_string())?;
    let policy = snapshot.settings.tls_policy()?;
    ai6::station::pairing::PeerService::open(
        &opened.identity_dir,
        listen,
        &policy,
        &snapshot.settings.station.peers,
    )
}

/// Publication to Universal Exports: `[unex] url` with `station_token`, trusting `ca_file` as well
/// as the public roots. Either alone is another program's and publishes nothing; a bad `ca_file` is
/// refused either way.
fn publisher_config(
    located: &Located<Bootstrap>,
) -> Result<Option<ai6::station::publisher::Config>, String> {
    let unex = &located.value.unex;
    let certificates = unex
        .ca_file
        .as_deref()
        .map(ai6::bootstrap::read_ca_file)
        .transpose()
        .map_err(|error| format!("[unex] ca_file: {error}"))?;
    let (Some(url), Some(token)) = (&unex.url, &unex.station_token) else {
        if unex.station_token.is_some() {
            eprintln!(
                "ai6: warning: [unex] station_token cannot be used without url, so nothing is published"
            );
        }
        return Ok(None);
    };
    let token = token
        .read()
        .map_err(|error| format!("[unex] station_token: {error}"))?;
    let config = ai6::station::publisher::Config::try_new(url, token.as_str())
        .map_err(|error| error.to_string())?;
    Ok(Some(match certificates {
        Some(certificates) => config.ca_certificates(&certificates),
        None => config,
    }))
}

/// Options for a SQL Registry or configuration provider: timeouts from `[registry]`, and the
/// password `password` refers to.
fn sql_options(
    registry: &ai6::bootstrap::RegistrySettings,
    password: Option<&SecretRef>,
    what: &str,
) -> Result<ai6::SqlOptions, String> {
    let options = ai6::SqlOptions::builder(registry.headquarters_lease())
        .busy_timeout(registry.sqlite_busy_timeout());
    match password {
        Some(password) => {
            let value = password
                .read()
                .map_err(|error| format!("the {what} password: {error}"))?;
            Ok(options.password(value.as_str()).build())
        }
        None => Ok(options.build()),
    }
}

/// Says on standard error what a SQL location gives up against the defaults.
fn log_sql_settings(what: &str, location: &str) {
    for weakening in ai6::directorates::registry::sql::weakenings(location) {
        log("ai6", SettingsNotice::sql(what, location, &weakening));
    }
}

async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        eprintln!("ai6: could not install the Ctrl-C handler: {error}");
    }
}

/// `ai6 overlay pin DIR`.
fn overlay_pin(dir: &std::path::Path) -> ExitCode {
    let read = match ai6::directorates::q::overlays::read_overlay(dir, &Default::default()) {
        Ok(read) => read,
        Err(error) => {
            eprintln!("ai6: {}: {error}", dir.display());
            return ExitCode::FAILURE;
        }
    };
    for (path, digest) in &read.digest.files {
        println!("# {digest}  {path}");
    }
    let mut usable = true;
    for issue in &read.issues {
        let blocks = !coqui_aos::applies(std::slice::from_ref(issue));
        usable &= !blocks;
        eprintln!(
            "ai6: {}: manifest {}: {}{}",
            dir.display(),
            issue.at,
            issue.code,
            if blocks {
                ""
            } else {
                " (informational; it still applies)"
            }
        );
    }
    for (name, check) in &read.skills {
        if let Err(reason) = check {
            usable = false;
            eprintln!("ai6: {}: skill {name}: {reason}", dir.display());
        }
    }
    if !usable {
        return ExitCode::FAILURE;
    }
    println!("pin = \"{}\"", read.digest.digest);
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use std::cell::Cell;
    use std::time::Duration;

    use ai6::bootstrap::StartRetry;

    use super::{Cli, OpenFailure, pin_terms, retrying};

    #[test]
    fn cli_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_pins_reach_is_part_of_what_it_says_so_narrowing_it_is_a_change() {
        let digest =
            ai6::LibraryPin::digest("lib.guatiao", coqui_peer::PeerId::from_bytes([7; 32]));
        let wide = digest
            .clone()
            .reach(["ai6_source", "ai6_secret", "ai6_secret"]);
        assert_ne!(pin_terms(&wide), pin_terms(&digest), "narrowing to none");
        assert_ne!(
            pin_terms(&wide),
            pin_terms(&digest.clone().reach(["ai6_source"])),
            "narrowing to less"
        );
        assert!(
            pin_terms(&wide).ends_with("reach ai6_secret, ai6_source"),
            "{}",
            pin_terms(&wide)
        );
        assert_eq!(
            pin_terms(&wide),
            pin_terms(&digest.reach(["ai6_secret", "ai6_source"])),
            "the order and repeats of a list say nothing"
        );
    }

    /// What the Station's pairing routes answer, as the commands show it.
    mod pairing_text {
        use std::io::{Read, Write};

        use super::super::*;

        fn read<T: serde::de::DeserializeOwned>(text: &str) -> T {
            serde_json::from_str(text).unwrap()
        }

        const DEVICE: &str =
            r#"{"id":"sha256:aa","source":"192.0.2.1:7","label":"joiner","expires":1700.5}"#;
        const NO_SOURCE: &str = r#"{"id":"sha256:bb","source":null,"label":"x","expires":1.0}"#;
        const STATUS: &str = r#"{"id":"sha256:me","listen":"127.0.0.1:0","options":{"invitation":true,"device":false,"pin":true,"pin_attempts":3},"pin":{"pin":"123456","expires":9.5},"slots":[{"slot":1,"id":"sha256:s1","source":null,"expires":2.0},{"slot":2,"id":"sha256:s2","source":"192.0.2.2:1","expires":3.0}]}"#;
        const QUIET: &str = r#"{"id":"sha256:me","listen":"127.0.0.1:0","options":{"invitation":false,"device":false,"pin":false,"pin_attempts":5},"pin":null,"slots":[]}"#;

        /// A Station that answers its next call with `status` and `body`; its base and a token.
        fn answering(status: &'static str, body: &'static str) -> (String, String) {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut seen = Vec::new();
                let mut chunk = [0_u8; 512];
                while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut chunk).unwrap();
                    if read == 0 {
                        break;
                    }
                    seen.extend_from_slice(&chunk[..read]);
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
            (base, "token".to_owned())
        }

        #[test]
        fn a_device_is_shown_as_the_station_names_it() {
            assert_eq!(
                device_text(&read(DEVICE)),
                "  Station  sha256:aa\n  from     192.0.2.1:7\n  label    \"joiner\" (the joiner's own word: it proves nothing)\n"
            );
            assert_eq!(
                device_text(&read(NO_SOURCE)),
                "  Station  sha256:bb\n  from     an address not shown\n  label    \"x\" (the joiner's own word: it proves nothing)\n"
            );
        }

        #[test]
        fn the_pairing_status_and_a_shown_pin_read_as_text() {
            assert_eq!(
                pending_text(&read(STATUS)),
                "This Station sha256:me pairs by: invitation on, device flow off, PIN on.\n\
                 A PIN is shown: 123456\n\
                 PIN slot 1: Station sha256:s1\n\
                 PIN slot 2: Station sha256:s2\n\
                 A device-flow joiner shows its code to its own operator, who gives it to you: ai6 peer pending CODE.\n"
            );
            assert_eq!(
                pending_text(&read(QUIET)),
                "This Station sha256:me pairs by: invitation off, device flow off, PIN off.\n\
                 A device-flow joiner shows its code to its own operator, who gives it to you: ai6 peer pending CODE.\n"
            );
            assert_eq!(
                pin_text(&read(r#"{"pin":"654321","expires":1.0}"#), &read(STATUS)),
                "PIN 654321 (replaces any shown before; 3 tries). Type it at the joining Station: ai6 peer join --pin PIN ADDRESS\n"
            );
        }

        #[test]
        fn a_refusal_says_what_the_station_said() {
            assert_eq!(
                station_refusal(401, "/p", ""),
                "the Station's API refused its token"
            );
            assert!(station_refusal(404, "/p", "").contains("404 for /p"));
            assert_eq!(
                station_refusal(404, "/p", r#"{"error":"no such code"}"#),
                "no such code"
            );
            assert_eq!(
                station_refusal(409, "/p", r#"{"error":"turn it on"}"#),
                "turn it on"
            );
            assert_eq!(
                station_refusal(500, "/p", r#"{"other":1}"#),
                "the Station answered 500"
            );
        }

        #[test]
        fn a_call_reads_the_answer_as_the_type_it_expects_or_says_why_not() {
            let device = station_pairing_call::<DeskDevice>(
                &answering("200 OK", DEVICE),
                "GET",
                "/internal/pairing/devices/X",
            )
            .unwrap();
            assert_eq!(device.id, "sha256:aa");
            // An answer that is not what the route sends is refused, not shown as blanks.
            for body in ["{}", "[]", "not json", r#"{"id":7}"#] {
                let error = station_pairing_call::<DeskDevice>(
                    &answering("200 OK", body),
                    "GET",
                    "/internal/pairing/devices/X",
                )
                .unwrap_err();
                assert!(error.contains("not one this ai6 reads"), "{body}: {error}");
            }
            let refused = station_pairing_call::<DeskDevice>(
                &answering("404 Not Found", r#"{"error":"no such code"}"#),
                "POST",
                "/internal/pairing/devices/X/approve",
            )
            .unwrap_err();
            assert_eq!(refused, "no such code");
            station_pairing_send(
                &answering("204 No Content", ""),
                "DELETE",
                "/internal/pairing/pin",
            )
            .unwrap();
            assert_eq!(
                station_pairing_send(
                    &answering("409 Conflict", r#"{"error":"turn it on"}"#),
                    "DELETE",
                    "/internal/pairing/pin"
                )
                .unwrap_err(),
                "turn it on"
            );
        }
    }

    fn quick(keep_trying_for: Option<Duration>) -> StartRetry {
        StartRetry::new(
            Duration::from_millis(1),
            1.0,
            Duration::from_millis(1),
            keep_trying_for,
        )
        .unwrap()
    }

    fn refused() -> OpenFailure {
        OpenFailure {
            message: "no route".to_owned(),
            retryable: true,
        }
    }

    #[tokio::test]
    async fn an_unreachable_location_is_tried_again_until_it_opens() {
        let attempts = Cell::new(0);
        let opened = retrying("Registry", quick(None), &mut std::future::pending(), || {
            attempts.set(attempts.get() + 1);
            if attempts.get() < 4 {
                Err(refused())
            } else {
                Ok("open")
            }
        })
        .await;
        assert_eq!(opened, Ok("open"));
        assert_eq!(attempts.get(), 4);
    }

    #[tokio::test]
    async fn a_refusal_retrying_cannot_fix_is_not_tried_again() {
        let attempts = Cell::new(0);
        let failed: Result<(), String> =
            retrying("Registry", quick(None), &mut std::future::pending(), || {
                attempts.set(attempts.get() + 1);
                Err(OpenFailure::from("malformed location".to_owned()))
            })
            .await;
        assert_eq!(failed, Err("malformed location".to_owned()));
        assert_eq!(attempts.get(), 1);
    }

    #[tokio::test]
    async fn the_last_error_ends_the_trying_when_its_time_is_spent() {
        let attempts = Cell::new(0);
        let failed: Result<(), String> = retrying(
            "Registry",
            quick(Some(Duration::from_millis(5))),
            &mut std::future::pending(),
            || {
                attempts.set(attempts.get() + 1);
                Err(refused())
            },
        )
        .await;
        assert_eq!(failed, Err("no route".to_owned()));
        assert!(attempts.get() > 1);
    }

    #[tokio::test]
    async fn a_stop_while_waiting_ends_the_trying_with_the_reason() {
        let slow = StartRetry::new(
            Duration::from_secs(3600),
            1.0,
            Duration::from_secs(3600),
            None,
        )
        .unwrap();
        let failed: Result<(), String> =
            retrying("Registry", slow, &mut std::future::ready(()), || {
                Err(refused())
            })
            .await;
        let said = failed.unwrap_err();
        assert!(
            said.contains("stopped while waiting") && said.contains("no route"),
            "{said}"
        );
    }

    /// `certify-station` certifies the keys it is given under M's key, with M's certificate in the
    /// chain, and refuses an M certificate that does not allow station-sealing.
    #[test]
    fn certify_station_issues_a_station_certificate_under_m_s_key() {
        use ai6::directorates::q::sealing::{
            Certificate, Purpose, SealingKey, SigningKey, StationCertificate,
        };
        let dir = tempfile::tempdir().unwrap();
        let root = SigningKey::generate();
        let m = SigningKey::generate();
        let m_path = dir.path().join("m.key");
        std::fs::write(&m_path, m.to_text().as_bytes()).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let m_certificate = |purposes: &[Purpose]| {
            let path = dir.path().join(format!("m{}.cert", purposes.len()));
            let certificate = Certificate::issue(
                &root,
                "m",
                &m.public_key(),
                purposes.iter().copied().collect(),
                1,
                (now - 10.0, now + 86_400.0),
            );
            std::fs::write(&path, certificate.to_json()).unwrap();
            path
        };
        let sealing = SealingKey::generate().public_key().to_text();
        let answers = SigningKey::generate().public_key().to_text();
        let certify = |issuer_certificate: std::path::PathBuf| {
            super::secret_trust_command(
                &super::BootstrapArg { config: None },
                super::SecretTrustCommand::CertifyStation {
                    issuer: m_path.clone(),
                    issuer_certificate: Some(issuer_certificate),
                    station: "station-a".to_owned(),
                    sealing_key: sealing.clone(),
                    signing_key: answers.clone(),
                    prompt_key: None,
                    drop_prompt_key: false,
                    headquarters: true,
                    serial: 1,
                    days: 30.0,
                    out: None,
                    publish: false,
                },
            )
        };
        let printed = certify(m_certificate(&[
            Purpose::ScopeKeyRecords,
            Purpose::StationSealing,
        ]))
        .unwrap();
        let held = StationCertificate::from_json(printed.trim()).unwrap();
        assert_eq!(held.station(), Some("station-a"));
        assert!(held.certificate.purposes.contains(&Purpose::Headquarters));
        assert_eq!(held.certificate.sealing.as_deref(), Some(sealing.as_str()));
        let refused = certify(m_certificate(&[Purpose::ScopeKeyRecords])).unwrap_err();
        assert!(refused.contains("station-sealing"), "{refused}");
    }

    /// `certify-station --prompt-key` certifies a prompt key with its purpose, refuses text that
    /// is no P-256 key, and `certify --purpose secret-frontends` is a purpose a root may give.
    #[test]
    fn certify_station_certifies_a_prompt_key_and_certify_allows_secret_frontends() {
        use ai6::directorates::q::sealing::{
            Certificate, PromptKey, Purpose, SealingKey, SigningKey, StationCertificate,
        };
        let dir = tempfile::tempdir().unwrap();
        let root = SigningKey::generate();
        let root_path = dir.path().join("root.key");
        std::fs::write(&root_path, root.to_text().as_bytes()).unwrap();
        let sealing = SealingKey::generate().public_key().to_text();
        let answers = SigningKey::generate().public_key().to_text();
        let prompt = PromptKey::generate();
        let certify = |prompt_key: Option<String>| {
            super::secret_trust_command(
                &super::BootstrapArg { config: None },
                super::SecretTrustCommand::CertifyStation {
                    issuer: root_path.clone(),
                    issuer_certificate: None,
                    station: "station-a".to_owned(),
                    sealing_key: sealing.clone(),
                    signing_key: answers.clone(),
                    prompt_key,
                    drop_prompt_key: false,
                    headquarters: false,
                    serial: 1,
                    days: 30.0,
                    out: None,
                    publish: false,
                },
            )
        };
        let printed = certify(Some(prompt.public_key().to_text())).unwrap();
        let held = StationCertificate::from_json(printed.trim()).unwrap();
        assert_eq!(
            held.certificate.prompt.as_deref(),
            Some(prompt.public_key().to_base64url().as_str())
        );
        assert!(held.certificate.purposes.contains(&Purpose::SecretPrompts));
        let without = StationCertificate::from_json(certify(None).unwrap().trim()).unwrap();
        assert_eq!(without.certificate.prompt, None);
        assert!(
            !without
                .certificate
                .purposes
                .contains(&Purpose::SecretPrompts)
        );
        let refused = certify(Some("ed25519:00".to_owned())).unwrap_err();
        assert!(refused.contains("no p256:BASE64URL key"), "{refused}");

        let gateway = SigningKey::generate();
        let certify_gateway = |purpose: &str| {
            super::secret_trust_command(
                &super::BootstrapArg { config: None },
                super::SecretTrustCommand::Certify {
                    root: root_path.clone(),
                    subject: "gateway".to_owned(),
                    key: gateway.public_key().to_text(),
                    purposes: vec!["secret-requests".to_owned(), purpose.to_owned()],
                    serial: 1,
                    days: 30.0,
                },
            )
        };
        let printed = certify_gateway("secret-frontends").unwrap();
        let held = Certificate::from_json(printed.trim()).unwrap();
        assert!(held.purposes.contains(&Purpose::SecretFrontends));
        // A Station's purposes are not for `certify`.
        for purpose in ["secret-prompts", "secret-answers", "headquarters"] {
            assert!(certify_gateway(purpose).is_err(), "{purpose}");
        }
        // M's key may never certify devices, nor may one that holds M's purposes.
        let certify_with = |subject: &str, purposes: &[&str]| {
            super::secret_trust_command(
                &super::BootstrapArg { config: None },
                super::SecretTrustCommand::Certify {
                    root: root_path.clone(),
                    subject: subject.to_owned(),
                    key: gateway.public_key().to_text(),
                    purposes: purposes.iter().map(|text| (*text).to_owned()).collect(),
                    serial: 1,
                    days: 30.0,
                },
            )
        };
        for (subject, purposes) in [
            ("m", &["secret-frontends"][..]),
            ("m", &["scope-key-records", "secret-frontends"]),
            ("gateway", &["station-sealing", "secret-frontends"]),
            ("gateway", &["scope-key-records", "secret-frontends"]),
        ] {
            let refused = certify_with(subject, purposes).unwrap_err();
            assert!(
                refused.contains("gateway's purpose"),
                "{subject} {purposes:?}: {refused}"
            );
        }
        assert!(certify_with("gateway", &["secret-requests", "secret-frontends"]).is_ok());
        assert!(certify_with("m", &["scope-key-records", "secret-requests"]).is_ok());
    }

    /// A device key is revoked by its lowercase identity, for serial 0 only: another spelling is
    /// refused, naming the right one, and so is a serial.
    #[test]
    fn revoke_takes_a_device_key_in_lowercase_and_serial_zero_and_nothing_else() {
        use ai6::directorates::q::sealing::{Revocation, SigningKey};
        let dir = tempfile::tempdir().unwrap();
        let root = SigningKey::generate();
        let root_path = dir.path().join("root.key");
        std::fs::write(&root_path, root.to_text().as_bytes()).unwrap();
        let identity = "ab".repeat(32);
        let revoke = |subject: String, serial: u64| {
            super::secret_trust_command(
                &super::BootstrapArg { config: None },
                super::SecretTrustCommand::Revoke {
                    root: root_path.clone(),
                    subject,
                    serial,
                    out: None,
                    publish: false,
                    force: false,
                },
            )
        };
        let printed = revoke(format!("device:sha256:{identity}"), 0).unwrap();
        let revocation = Revocation::from_json(printed.trim()).unwrap();
        assert_eq!(revocation.subject, format!("device:sha256:{identity}"));
        let upper = identity.to_ascii_uppercase();
        let refused = revoke(format!("device:sha256:{upper}"), 0).unwrap_err();
        assert!(
            refused.contains("lowercase") && refused.contains(&format!("device:sha256:{identity}")),
            "{refused}"
        );
        for bad in [
            "device:sha256:abc",
            "device:abc",
            &format!("device:sha256:{}", "g".repeat(64)),
        ] {
            assert!(revoke(bad.to_owned(), 0).is_err(), "{bad}");
        }
        let refused = revoke(format!("device:sha256:{identity}"), 3).unwrap_err();
        assert!(refused.contains("--serial 0"), "{refused}");
        // Other subjects keep their serials.
        assert!(revoke("station:a".to_owned(), 3).is_ok());
    }
}
