//! Universal Exports gateway command.

use ai6::station::settings_status::{SettingsNotice, log};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use ai6::guatiao::Value;
use ai6::{Authenticator, Authorizer, ConfigProvider, Directory, UnexRecord};
use clap::Parser;
use coqui_access_kit::CacheOptions;
use universal_exports::{
    AccessProviders, AssistantConfig, EitherAuthorizer, Gateway, GatewayConfig, GatewayLimits,
    KeyProvider, LiveAccess, LiveSignIn, LoginLimits, SignInLoader, ViewLimits, nothing_offered,
};

#[derive(Debug, Parser)]
#[command(
    name = "universal-exports",
    about = "Serve the authenticated AI6 Universal Exports gateway",
    after_help = "Settings needed before the configuration provider is reached come from ai6.cfg: --config, else AI6_CONFIG, else ai6.cfg in the user's then the system's configuration directory. Its [unex] station_token is the Stations' credential. Sign-in, login limits and the assistant are the provider's unex record; the role policy is its access record."
)]
struct Cli {
    /// The bootstrap file, which must exist (default: AI6_CONFIG, else ai6.cfg in the user's,
    /// then the system's configuration directory).
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Where the configuration provider is: a configuration directory (read-only),
    /// `sqlite:PATH` or a `postgres://` URL; its roster is served for administration under
    /// /v1/user/roster (default: `[provider] location`, else the directory holding the
    /// bootstrap file, else the user's configuration directory).
    #[arg(long, value_name = "LOCATION")]
    provider: Option<String>,
    /// Where the shared Registry is (default: `[registry] location`, else the provider's
    /// database when it is SQL, else `registry` in the state directory).
    #[arg(long, value_name = "LOCATION")]
    registry: Option<String>,
    /// The loopback address used behind the trusted HTTPS reverse proxy (default: `[unex]
    /// listen`, else 127.0.0.1:7082).
    #[arg(long, value_name = "ADDRESS")]
    listen: Option<std::net::SocketAddr>,
    /// The public HTTPS origin used to validate browser requests (default: `[unex]
    /// public_origin`; one of them is required).
    #[arg(long)]
    public_origin: Option<String>,
    /// A directory or library containing Guatiao providers, besides `[unex.plugins] paths`; may
    /// be repeated.
    #[arg(long = "plugin-path", value_name = "PATH")]
    plugin_paths: Vec<PathBuf>,
    /// How provider libraries are checked: strict, report or off (default: `[unex.plugins]
    /// profile`, else strict with `plugin` records and report without).
    #[arg(long, value_name = "PROFILE")]
    plugin_profile: Option<ai6::PluginProfile>,
}

/// What the gateway reads from `ai6.cfg` with the command line over it.
struct Settings {
    located: ai6::bootstrap::Located<ai6::bootstrap::Bootstrap>,
    state_dir: PathBuf,
}

fn settings(cli: &Cli) -> Result<Settings, String> {
    let mut located = ai6::bootstrap::Bootstrap::find_degraded(cli.config.as_deref())
        .map_err(|error| error.to_string())?;
    let value = &mut located.value;
    if let Some(provider) = &cli.provider {
        value.provider.location = Some(provider.clone());
    }
    if let Some(registry) = &cli.registry {
        value.registry.location = Some(registry.clone());
    }
    let unex = &mut value.unex;
    unex.listen = cli.listen.or(unex.listen);
    unex.public_origin = cli.public_origin.clone().or(unex.public_origin.take());
    unex.plugins.paths.extend(cli.plugin_paths.iter().cloned());
    unex.plugins.profile = cli.plugin_profile.or(unex.plugins.profile);
    let state_dir = located
        .unex_state_dir()
        .map_err(|error| error.to_string())?;
    Ok(Settings { located, state_dir })
}

/// What keeps the gateway from being whole while it serves: what its settings file holds that
/// this release does not declare, and the stored records it left out because they cannot be
/// read. Each is journaled; the gateway reports them to a person who reads Stations.
fn degradations(settings: &Settings, snapshot: &ai6::ConfigSnapshot) -> Vec<ai6::Degradation> {
    let mut degraded = Vec::new();
    for field in &settings.located.refused {
        eprintln!("universal-exports: starting degraded, {field}");
        degraded.push(ai6::Degradation::new(
            "bootstrap",
            format!("{}: {}", field.file.display(), field.field),
            field.reason.clone(),
            vec![format!("what `{}` would have set", field.field)],
        ));
    }
    for record in &snapshot.refused {
        eprintln!("universal-exports: configuration record refused, serving without it: {record}");
        degraded.push(ai6::Degradation::new(
            "config-record",
            format!("{} {}", record.family, record.key),
            format!("refused, it cannot be read: {}", record.reason),
            vec![format!("what depends on this {}", record.family)],
        ));
    }
    degraded
}

/// SQL options from `[registry]` (timeouts) and the password `secret` refers to.
fn sql_options(
    settings: &Settings,
    secret: Option<&ai6::bootstrap::SecretRef>,
    what: &str,
) -> Result<ai6::SqlOptions, String> {
    let registry = &settings.located.value.registry;
    let options = ai6::SqlOptions::builder(registry.headquarters_lease())
        .busy_timeout(registry.sqlite_busy_timeout());
    match secret {
        Some(secret) => {
            let password = secret
                .read()
                .map_err(|error| format!("the {what} password: {error}"))?;
            Ok(options.password(password.as_str()).build())
        }
        None => Ok(options.build()),
    }
}

/// Opens the configuration provider `ai6.cfg` names.
fn open_provider(settings: &Settings) -> Result<Arc<dyn ConfigProvider>, String> {
    let location = settings
        .located
        .provider_location()
        .map_err(|error| error.to_string())?;
    let shown = ai6::directorates::registry::sql::redact(&location);
    let options = sql_options(
        settings,
        settings.located.value.provider.password.as_ref(),
        "provider",
    )?;
    let provider = options.open_config(&location).map_err(|error| {
        format!("the configuration provider at {shown} cannot be opened: {error}")
    })?;
    for weakening in ai6::directorates::registry::sql::weakenings(&location) {
        log(
            "universal-exports",
            SettingsNotice::sql("configuration provider", &location, &weakening),
        );
    }
    Ok(provider)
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
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("universal-exports: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), String> {
    let settings = settings(&cli)?;
    for weakening in settings.located.unex_weakenings() {
        log("universal-exports", SettingsNotice::bootstrap(&weakening));
    }
    let listen = settings.located.unex_listen();
    let tls = own_tls(&settings)?;
    if tls.is_none() && listen.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) {
        return Err(format!(
            "[unex] listen must be a 127.0.0.1 address behind the reverse proxy, not {listen}, \
             unless [unex.tls] gives the gateway TLS of its own"
        ));
    }
    let public_origin = settings
        .located
        .value
        .unex
        .public_origin
        .clone()
        .ok_or("[unex] public_origin is required (ai6.cfg or --public-origin)")?;
    let station_token = settings
        .located
        .value
        .unex
        .station_token
        .as_ref()
        .ok_or("[unex] station_token is required in ai6.cfg")?
        .read()
        .map_err(|error| format!("[unex] station_token: {error}"))?;
    let provider = open_provider(&settings)?;
    let snapshot = provider
        .load_degraded("")
        .map_err(|error| format!("the configuration provider: {error}"))?;
    let record = snapshot.settings.unex.clone();
    for weakening in record.weakenings() {
        log("universal-exports", SettingsNotice::bootstrap(&weakening));
    }
    record
        .limits()
        .validate()
        .map_err(|error| format!("unex.{error}"))?;
    let config = GatewayConfig::new(
        public_origin,
        station_token.as_str().to_owned(),
        GatewayLimits::from(&record.gateway),
        record.gateway.attach_token_ttl.0,
        record.gateway.write_lease_ttl.0,
    )
    .map_err(|error| format!("gateway configuration failed: {error}"))?
    .unex_limits(record.limits())
    .login_limits(login_limits(&record)?);
    let registry_location = settings
        .located
        .unex_registry_location()
        .map_err(|error| error.to_string())?;
    let registry = sql_options(&settings, settings.located.registry_password(), "Registry")
        .and_then(|options| {
            options
                .open_registry(&registry_location)
                .map_err(|error| error.to_string())
        })
        .map_err(|error| format!("shared access-token Registry is unavailable: {error}"))?;
    for weakening in ai6::directorates::registry::sql::weakenings(&registry_location) {
        log(
            "universal-exports",
            SettingsNotice::sql("Registry", &registry_location, &weakening),
        );
    }
    // The Registry opens with the defaults and takes the `registry` record, now and at each poll.
    snapshot.settings.registry.apply_to(registry.as_ref());
    for weakening in snapshot.settings.registry.weakenings() {
        log("universal-exports", SettingsNotice::configured(weakening));
    }
    let followed_registry = registry.clone();
    let host_chiefs = settings.located.value.unex.access.chief.clone();
    check_host_chiefs(&host_chiefs)?;
    let live = Arc::new(
        LiveAccess::new(provider.clone(), host_chiefs, record.authorizer.clone())
            .map_err(|error| format!("user access configuration failed: {error}"))?,
    );
    let mut snapshot = snapshot;
    if user_access_configured(&record) {
        let seeded = {
            let (live, snapshot) = (live.clone(), snapshot.clone());
            let registry = registry.clone();
            tokio::task::spawn_blocking(move || live.seed(&snapshot, &registry))
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| format!("seeding the access policy failed: {error}"))?
        };
        if seeded {
            snapshot = provider
                .load_degraded("")
                .map_err(|error| format!("the configuration provider: {error}"))?;
        }
    }
    live.apply(&snapshot);
    let access = configured_access(&settings, &snapshot, &live, &provider, &registry)
        .map_err(|error| format!("user access configuration failed: {error}"))?;
    if access.is_some() && live.has_no_chief() {
        eprintln!(
            "universal-exports: access: no chief; nobody can change access; set [unex.access] chief in ai6.cfg"
        );
    }
    let mut sign_in = None;
    let has_keys = access
        .as_ref()
        .is_some_and(|(access, ..)| access.has_keys());
    let mut gateway = match access {
        Some((access, accounts, catalog, in_force)) => {
            sign_in = Some(in_force);
            let gateway = Gateway::with_registry(config, registry)
                .access_providers(access)
                .access_admin(live.clone())
                .own_providers(catalog);
            match accounts {
                Some(accounts) => gateway.accounts(accounts),
                None => gateway,
            }
        }
        None => Gateway::with_registry(config, registry),
    };
    if let Some(path) = std::env::var_os("AI6_EXPORTS_SECRET_REQUESTER") {
        let signer = ai6::directorates::q::sealing::Signer::from_file(std::path::Path::new(&path))
            .map_err(|error| format!("AI6_EXPORTS_SECRET_REQUESTER: {error}"))?;
        let lifetime = match std::env::var("AI6_EXPORTS_SECRET_REQUEST_LIFETIME") {
            Ok(text) => text
                .parse::<f64>()
                .ok()
                .filter(|seconds| *seconds > 0.0)
                .ok_or(
                    "AI6_EXPORTS_SECRET_REQUEST_LIFETIME is not a number of seconds above zero",
                )?,
            Err(_) => ai6::directorates::q::sealing::DEFAULT_REQUEST_LIFETIME,
        };
        gateway = gateway.secret_requester(signer, lifetime);
    }
    // The roots are a local file the operator writes, never a Registry record, so a Station that
    // writes the Registry cannot widen what the gateway seals a value to.
    match std::env::var_os("AI6_EXPORTS_SECRET_TRUST") {
        Some(path) => {
            let trust = ai6::directorates::q::sealing::TrustFile::open(std::path::Path::new(&path))
                .and_then(|file| file.trust())
                // What it reads of revocations is kept beside the trust file.
                .and_then(|trust| {
                    trust
                        .into_builder()
                        .revocations_kept(
                            &std::path::Path::new(&path)
                                .with_file_name(ai6::directorates::q::sealing::REVOKED_FILE),
                        )
                        .map(|trust| trust.build())
                })
                .map_err(|error| format!("AI6_EXPORTS_SECRET_TRUST: {error}"))?;
            for weakening in trust.weakenings() {
                log("universal-exports", SettingsNotice::sealing(&weakening));
            }
            gateway = gateway.secret_trust(trust);
            for warning in gateway.secret_prompt_warnings() {
                log("universal-exports", SettingsNotice::sealing(&warning));
            }
        }
        None => eprintln!(
            "universal-exports: secret requests are refused: set AI6_EXPORTS_SECRET_TRUST to a \
             trust file (`ai6 secret-trust pin`) naming the root that certifies M and the Stations"
        ),
    }
    if std::env::var_os("AI6_EXPORTS_SECRET_REQUESTER").is_none() {
        eprintln!(
            "universal-exports: secret requests are left unsigned: set AI6_EXPORTS_SECRET_REQUESTER \n             to a certified key, or a Station that pins a root refuses them"
        );
    }
    // Whether the shared Station token is still accepted, and how many proofs it remembers. The
    // choice is a local setting, never a Registry record, so a Station that writes the Registry
    // cannot widen it.
    let shared = match std::env::var("AI6_EXPORTS_SHARED_STATION_TOKEN") {
        Ok(text) => universal_exports::SharedStationToken::parse(&text)
            .ok_or("AI6_EXPORTS_SHARED_STATION_TOKEN is not auto, on or off")?,
        Err(_) => universal_exports::SharedStationToken::default(),
    };
    let proof_nonces = match std::env::var("AI6_EXPORTS_STATION_PROOF_NONCES") {
        Ok(text) => text
            .parse::<usize>()
            .ok()
            .filter(|count| *count > 0)
            .ok_or("AI6_EXPORTS_STATION_PROOF_NONCES is not a count above zero")?,
        Err(_) => universal_exports::DEFAULT_REPLAY_ENTRIES,
    };
    gateway = gateway.station_auth(shared, proof_nonces);
    let mut degraded = degradations(&settings, &snapshot);
    for weakening in gateway.station_auth_weakenings() {
        let mode = match shared {
            universal_exports::SharedStationToken::Allowed => "on",
            _ => "auto",
        };
        log(
            "universal-exports",
            SettingsNotice::risk(format!(
                "AI6_EXPORTS_SHARED_STATION_TOKEN is set to {mode} (default auto): {weakening}"
            )),
        );
        degraded.push(ai6::Degradation::new(
            "station-credentials",
            "the shared Station token",
            weakening,
            vec!["which Station each /v1/station request comes from".to_owned()],
        ));
    }
    // The gateway owns its key files: what is open to other users is closed before they are used.
    let key_files = universal_exports::KeyFiles::new(
        settings
            .located
            .agent_link_identity()
            .map_err(|error| format!("the own-agent link key's directory: {error}"))?,
        settings
            .located
            .liaison_identity()
            .map_err(|error| format!("[unex.liaison] identity: {error}"))?,
        browser_link_identity(&settings)?,
        settings
            .located
            .pages_dir()
            .map_err(|error| format!("[unex.pages] dir: {error}"))?,
    );
    let kept = key_files.keep_private();
    if let Some(report) = kept.report() {
        log("universal-exports", SettingsNotice::configured(report));
    }
    for (path, why) in &kept.refused {
        log(
            "universal-exports",
            SettingsNotice::fallback(format!(
                "{} is open to other users and could not be made private: {why}",
                path.display()
            )),
        );
        degraded.push(ai6::Degradation::new(
            "key-file",
            path.display().to_string(),
            format!("it is open to other users and could not be made private: {why}"),
            vec!["the key staying readable by this user alone".to_owned()],
        ));
    }
    gateway = gateway
        .roster(provider.clone())
        // This gateway loads no Source provider: the Stations publish what theirs say.
        .source_facts(universal_exports::published_source_facts(
            followed_registry.clone(),
        ))
        .degraded(degraded.clone())
        .job_poll_max_wait(snapshot.roster.assistant().gateway().max_wait.0);
    // She is always wired in, so a later change to the record can switch her on, off or to another
    // Agent; until it does, a disabled one answers as if absent.
    {
        let assistant_record = snapshot.roster.assistant();
        let configured = if record.assistant {
            assistant_config(&snapshot)?
        } else {
            AssistantConfig::default()
        };
        gateway = gateway.assistant_config(configured);
        gateway.set_assistant(record.assistant, None);
        let identity = settings
            .located
            .agent_link_identity()
            .map_err(|error| format!("the own-agent link key's directory: {error}"))?;
        gateway = gateway.agent_links(&identity).map_err(|error| {
            format!("the own-agent link key at {}: {error}", identity.display())
        })?;
        let pages = &settings.located.value.unex.pages;
        let pages_dir = settings
            .located
            .pages_dir()
            .map_err(|error| format!("[unex.pages] dir: {error}"))?;
        eprintln!(
            "universal-exports: pages are kept in {}",
            pages_dir.display()
        );
        let mut config = universal_exports::PagesConfig::new(pages_dir);
        if let Some(origin) = &pages.origin {
            let listen = settings.located.pages_listen();
            if listen.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) {
                return Err(format!(
                    "[unex.pages] listen must be a 127.0.0.1 address behind the reverse proxy, not \
                     {listen}"
                ));
            }
            config = config.origin(origin.clone(), listen);
        }
        gateway = gateway
            .pages(config)
            .map_err(|error| format!("pages: {error}"))?;
        if let Some(weakening) =
            public_pages_weakening(pages.origin.is_some(), assistant_record.pages().public)
        {
            log("universal-exports", SettingsNotice::configured(weakening));
        }
        if let Some(origin) = &pages.origin {
            let listen = settings.located.pages_listen();
            let own = gateway.clone();
            eprintln!("universal-exports: pages are served at {origin} (listening on {listen})");
            tokio::spawn(async move {
                if let Err(error) = own.serve_pages(listen, shutdown_signal()).await {
                    eprintln!("universal-exports: the pages listener failed: {error}");
                }
            });
        }
    }
    if let Some(weakening) =
        agent_link_address_weakening(tls.is_some(), record.client_address_header.is_some())
    {
        log("universal-exports", SettingsNotice::configured(weakening));
    }
    let liaison_settings = &settings.located.value.unex.liaison;
    if liaison_settings.listen.is_some() || !liaison_settings.peer.is_empty() {
        gateway = gateway.liaison_config(
            universal_exports::liaison::LiaisonConfig::from_settings(liaison_settings)
                .map_err(|error| error.to_string())?,
        );
    }
    // Held until the gateway stops; dropping it closes the link listener.
    let _liaison = match liaison_settings.listen {
        Some(listen) => Some(start_liaison(&settings, &gateway, listen, tls.clone())?),
        None => None,
    };
    let browser = &settings.located.value.unex;
    let identity = browser_link_identity(&settings)?;
    if let Some(parent) = identity
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("browser link key directory: {error}"))?;
    }
    gateway = gateway
        .browser_links(&identity, browser.webtransport)
        .map_err(|error| format!("browser link key: {error}"))?;
    // Replicas behind one origin share this key: a Station pins what the gateway it enrolled at
    // answers with, and another replica must answer with the same.
    match gateway.record_link_key() {
        Ok(others) if !others.is_empty() => {
            let reason = format!(
                "this gateway's link key differs from the one recorded by {}: a Station that                  enrolled at one gateway would be answered with a key it has not pinned by the                  other; every gateway behind one origin keeps a copy of the same                  browser_link_identity file",
                others.join(", ")
            );
            log(
                "universal-exports",
                SettingsNotice::fallback(reason.clone()),
            );
            degraded.push(ai6::Degradation::new(
                "gateway-link-key",
                "the gateway link key",
                reason,
                vec!["Station links dialled at another gateway behind the same origin".to_owned()],
            ));
            gateway = gateway.degraded(degraded.clone());
        }
        Ok(_) => {}
        Err(error) => log(
            "universal-exports",
            SettingsNotice::fallback(format!(
                "the gateway's link key could not be recorded in the Registry: {error}"
            )),
        ),
    }
    let _browser_webtransport = if browser.webtransport {
        let tls = tls.clone().ok_or("[unex] webtransport needs [unex.tls]")?;
        let listener = gateway
            .start_browser_webtransport(browser.webtransport_listen.unwrap_or(listen), tls)
            .map_err(|error| format!("browser WebTransport: {error}"))?;
        eprintln!(
            "universal-exports: browser WebTransport listens on {}",
            listener.local_addr()
        );
        Some(listener)
    } else {
        None
    };
    let poll = settings.located.value.provider.poll();
    if !poll.is_zero() {
        tokio::spawn(follow_policy(
            provider,
            live,
            sign_in,
            has_keys,
            Applied {
                registry: followed_registry,
                gateway: gateway.config().clone(),
                server: gateway.clone(),
            },
            snapshot.clone(),
            poll,
        ));
    }
    match tls {
        Some(config) => {
            let listener = tokio::net::TcpListener::bind(listen)
                .await
                .map_err(|error| format!("gateway listener failed: {error}"))?;
            eprintln!("universal-exports: serving TLS of its own on {listen}");
            gateway.serve_tls(listener, config, shutdown_signal()).await
        }
        None => {
            gateway
                .serve_loopback(listen.port(), shutdown_signal())
                .await
        }
    }
    .map_err(|error| format!("gateway listener failed: {error}"))
}

/// The browser and Station link key: `[unex] browser_link_identity`, else `browser-link-identity`
/// in the gateway's state directory.
fn browser_link_identity(settings: &Settings) -> Result<PathBuf, String> {
    match &settings.located.value.unex.browser_link_identity {
        Some(path) => Ok(path.clone()),
        None => Ok(settings
            .located
            .unex_state_dir()
            .map_err(|error| error.to_string())?
            .join("browser-link-identity")),
    }
}

/// `[unex.liaison]`: serves A2A to the paired peers on links at `listen`, over TLS when the
/// gateway has its own, and carries Cables sent to them.
fn start_liaison(
    settings: &Settings,
    gateway: &universal_exports::Gateway,
    listen: std::net::SocketAddr,
    tls: Option<Arc<rustls::ServerConfig>>,
) -> Result<universal_exports::liaison::LinkListener, String> {
    let located = &settings.located;
    let liaison = gateway.liaison().ok_or("[unex.liaison] is not set up")?;
    let peers = located.value.unex.liaison.peer.len();
    let identity = located
        .liaison_identity()
        .map_err(|error| format!("[unex.liaison] identity: {error}"))?;
    let listener =
        universal_exports::liaison::LinkListener::start(&liaison, listen, tls, &identity)
            .map_err(|error| format!("[unex.liaison] {error}"))?;
    eprintln!(
        "universal-exports: Liaison serves A2A links on {} as {} to {peers} paired peer(s)",
        listener.local_addr(),
        listener.peer_id()
    );
    Ok(listener)
}

/// `[unex.tls]`: the TLS configuration of a gateway that serves TLS itself; `None` without one.
fn own_tls(settings: &Settings) -> Result<Option<std::sync::Arc<rustls::ServerConfig>>, String> {
    let tls = &settings.located.value.unex.tls;
    let (certificate, key) = match (&tls.certificate, &tls.key) {
        (None, None) => return Ok(None),
        (Some(certificate), Some(key)) => (certificate, key),
        _ => return Err("[unex.tls] needs both certificate and key".to_owned()),
    };
    let read = |path: &std::path::Path| {
        std::fs::read(path).map_err(|error| format!("[unex.tls] {}: {error}", path.display()))
    };
    universal_exports::tls_server_config(&read(certificate)?, &read(key)?)
        .map(|config| Some(std::sync::Arc::new(config)))
        .map_err(|error| format!("[unex.tls]: {error}"))
}

/// Moneypenny's settings from `snapshot`: the `unex` record's Agent and route text size, the
/// roster's `[assistant]` limits and views, and the `cables` record's message limits.
fn assistant_config(snapshot: &ai6::ConfigSnapshot) -> Result<AssistantConfig, String> {
    let record = &snapshot.settings.unex;
    let assistant_record = snapshot.roster.assistant();
    let (body_bytes, _, default_ttl) = snapshot.settings.cables.message_limits();
    let mut assistant = AssistantConfig::new(record.assistant_agent.clone())
        .map_err(|error| format!("the assistant Agent is not valid: {error}"))?
        .view_limits(view_limits(assistant_record.views())?)
        .limits(assistant_record.limits().clone())
        .and_then(|assistant| assistant.gateway_limits(assistant_record.gateway().clone()))
        .and_then(|assistant| assistant.own_agent_limits(assistant_record.own_agent().clone()))
        .map_err(|error| format!("assistant: {error}"))?
        .cable_limits(body_bytes, default_ttl);
    if let Some(bytes) = record.route_text_bytes {
        assistant = assistant.route_text_bytes(usize::try_from(bytes).unwrap_or(usize::MAX));
    }
    Ok(assistant)
}

/// What a followed record is applied to: the Registry and the gateway's limits.
struct Applied {
    registry: Arc<dyn ai6::RegistryBackend>,
    gateway: Arc<universal_exports::GatewayConfig>,
    server: Gateway,
}

/// Reads the provider every `every` and applies a changed `access` or `operation_access`
/// record and the `unex` record's `sign_in_policy`, and gives `registry` the limits of a changed
/// `registry` record, and the `unex` limits read per request; a changed record of a family only a restart applies (the rest of `unex`,
/// `plugin`) is logged as needing one. A configuration the provider refuses keeps the policy in
/// force, and the access admin shows why.
async fn follow_policy(
    provider: Arc<dyn ConfigProvider>,
    live: Arc<LiveAccess>,
    sign_in: Option<Arc<LiveSignIn>>,
    has_keys: bool,
    applied: Applied,
    started: ai6::ConfigSnapshot,
    every: Duration,
) {
    let mut since = started.revision;
    let mut limits = started.settings.registry.clone();
    let mut unex_limits = started.settings.unex.limits();
    let mut gateway_applied = gateway_live(&started.settings.unex).ok();
    let mut assistant_applied = (
        started.settings.unex.assistant,
        started
            .settings
            .unex
            .assistant
            .then(|| assistant_config(&started).ok())
            .flatten(),
    );
    let started = Arc::new(started);
    let mut refused = None;
    let mut refused_policy: Option<String> = None;
    let mut restart: Vec<ai6::ConfigRecord> = Vec::new();
    loop {
        tokio::time::sleep(every).await;
        let (provider, live, base) = (provider.clone(), live.clone(), started.clone());
        let outcome = {
            let live = live.clone();
            let sign_in = sign_in.clone();
            tokio::task::spawn_blocking(move || {
                let snapshot = match provider.changes_since("", since) {
                    Ok(Some(snapshot)) => snapshot,
                    Ok(None) => return Ok(None),
                    Err(error) => return Err(error.to_string()),
                };
                // The sign-in policy is applied live; the rest of the record waits for a restart.
                let mut unex = base.settings.unex.to_running(&snapshot.settings.unex);
                unex.sign_in_policy = snapshot.settings.unex.sign_in_policy.clone();
                let changed: Vec<ai6::ConfigRecord> = base
                    .changed_families(&snapshot)
                    .into_iter()
                    .filter(|record| match record {
                        ai6::ConfigRecord::Unex => unex != snapshot.settings.unex,
                        ai6::ConfigRecord::Plugin => true,
                        _ => false,
                    })
                    .collect();
                live.apply(&snapshot);
                // Read again under the lock a route's change holds, not taken from this snapshot,
                // which a change since may have outdated.
                let policy = match &sign_in {
                    Some(sign_in) => sign_in
                        .refresh()
                        .map(|applied| (applied, sign_in.offers_nothing())),
                    None => Ok((false, false)),
                };
                let live_gateway = gateway_live(&snapshot.settings.unex);
                let assistant = (
                    snapshot.settings.unex.assistant,
                    if snapshot.settings.unex.assistant {
                        assistant_config(&snapshot).map(Some)
                    } else {
                        Ok(None)
                    },
                );
                Ok(Some((
                    snapshot.revision,
                    changed,
                    snapshot.settings.registry,
                    base.settings
                        .unex
                        .to_running(&snapshot.settings.unex)
                        .limits(),
                    assistant,
                    live_gateway,
                    policy,
                )))
            })
            .await
        };
        match outcome {
            Ok(Ok(Some((revision, changed, record, running, assistant, live_gateway, policy)))) => {
                since = revision;
                refused = None;
                match policy {
                    Ok((true, nothing)) => {
                        eprintln!("universal-exports: sign-in policy applied");
                        if nothing {
                            eprintln!("{}", nothing_offered(has_keys));
                        }
                        refused_policy = None;
                    }
                    Ok((false, _)) => refused_policy = None,
                    Err(reason) => {
                        if refused_policy.as_ref() != Some(&reason) {
                            eprintln!(
                                "universal-exports: sign-in policy does not stand, so no sign-in \
                                 is offered until it does: {reason}"
                            );
                            refused_policy = Some(reason);
                        }
                    }
                }
                match assistant {
                    (enabled, Ok(config)) => {
                        let next = (enabled, config.or_else(|| assistant_applied.1.clone()));
                        if next != assistant_applied {
                            applied.server.set_assistant(next.0, next.1.clone());
                            eprintln!("universal-exports: assistant settings applied");
                            assistant_applied = next;
                        }
                    }
                    (_, Err(reason)) => eprintln!(
                        "universal-exports: assistant settings refused, keeping the ones it runs: {reason}"
                    ),
                }
                match live_gateway {
                    Ok(next) => {
                        if gateway_applied.as_ref() != Some(&next) {
                            let refused = applied
                                .gateway
                                .set_lifetimes(next.lifetimes.0, next.lifetimes.1)
                                .and_then(|()| {
                                    applied
                                        .gateway
                                        .set_secret_limits(next.secrets.0, next.secrets.1)
                                })
                                .err();
                            match refused {
                                None => {
                                    applied.server.set_login_limits(&next.login);
                                    eprintln!("universal-exports: gateway settings applied");
                                    gateway_applied = Some(next);
                                }
                                Some(error) => eprintln!(
                                    "universal-exports: gateway settings refused, keeping the ones it runs: {error}"
                                ),
                            }
                        }
                    }
                    Err(reason) => eprintln!(
                        "universal-exports: gateway settings refused, keeping the ones it runs: {reason}"
                    ),
                }
                if running != unex_limits {
                    let previous = unex_limits.weakenings();
                    for line in running
                        .weakenings()
                        .into_iter()
                        .filter(|line| !previous.contains(line))
                    {
                        log("universal-exports", SettingsNotice::configured(line));
                    }
                    applied.gateway.set_unex_limits(running.clone());
                    eprintln!("universal-exports: limits applied");
                    unex_limits = running;
                }
                if record != limits {
                    record.apply_to(applied.registry.as_ref());
                    eprintln!("universal-exports: Registry limits applied");
                    let previous = limits.weakenings();
                    for weakening in record
                        .weakenings()
                        .into_iter()
                        .filter(|line| !previous.contains(line))
                    {
                        log("universal-exports", SettingsNotice::configured(weakening));
                    }
                    limits = record;
                }
                eprintln!(
                    "universal-exports: configuration revision {} applied",
                    revision.get()
                );
                for record in &changed {
                    if !restart.contains(record) {
                        eprintln!(
                            "universal-exports: {record} changed; restart universal-exports to \
                             apply it"
                        );
                    }
                }
                restart = changed;
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => {
                if refused.as_ref() != Some(&error) {
                    eprintln!(
                        "universal-exports: configuration refused, keeping the access policy it runs: {error}"
                    );
                    live.mark_invalid(&error);
                    refused = Some(error);
                }
            }
            Err(error) => eprintln!("universal-exports: configuration poll failed: {error}"),
        }
    }
}

/// Moneypenny's view bounds from `[assistant.views]`, each absent one at its default.
fn view_limits(record: &ai6::AssistantViewLimits) -> Result<ViewLimits, String> {
    let mut limits = ViewLimits::default();
    for (key, value, limit) in [
        ("blocks", record.blocks, &mut limits.blocks),
        ("view_bytes", record.view_bytes, &mut limits.view_bytes),
        ("text_bytes", record.text_bytes, &mut limits.text_bytes),
        ("short_bytes", record.short_bytes, &mut limits.short_bytes),
        ("columns", record.columns, &mut limits.columns),
        ("rows", record.rows, &mut limits.rows),
        ("items", record.items, &mut limits.items),
        ("series", record.series, &mut limits.series),
        ("points", record.points, &mut limits.points),
        ("pie_slices", record.pie_slices, &mut limits.pie_slices),
        ("diff_bytes", record.diff_bytes, &mut limits.diff_bytes),
        ("fields", record.fields, &mut limits.fields),
        (
            "schedule_rows",
            record.schedule_rows,
            &mut limits.schedule_rows,
        ),
        ("graph_nodes", record.graph_nodes, &mut limits.graph_nodes),
        ("graph_edges", record.graph_edges, &mut limits.graph_edges),
        ("svg_bytes", record.svg_bytes, &mut limits.svg_bytes),
        (
            "svg_elements",
            record.svg_elements,
            &mut limits.svg_elements,
        ),
        ("svg_depth", record.svg_depth, &mut limits.svg_depth),
        (
            "navigate_label_bytes",
            record.navigate_label_bytes,
            &mut limits.navigate_label_bytes,
        ),
        (
            "svg_id_bytes",
            record.svg_id_bytes,
            &mut limits.svg_id_bytes,
        ),
        ("components", record.components, &mut limits.components),
        ("messages", record.messages, &mut limits.messages),
        ("depth", record.depth, &mut limits.depth),
        ("layouts", record.layouts, &mut limits.layouts),
        (
            "identifier_bytes",
            record.identifier_bytes,
            &mut limits.identifier_bytes,
        ),
    ] {
        if let Some(value) = value {
            *limit = usize::try_from(value)
                .ok()
                .filter(|value| *value >= 1)
                .ok_or_else(|| format!("assistant.views.{key} must be at least 1"))?;
        }
    }
    Ok(limits)
}

/// What the gateway holds per use from `record`: the login counts, the token and lease lifetimes
/// and the Station token and origin bounds.
#[derive(Clone, PartialEq)]
struct GatewayLive {
    login: LoginLimits,
    lifetimes: (Duration, Duration),
    secrets: (usize, ai6::Limit),
}

fn gateway_live(record: &UnexRecord) -> Result<GatewayLive, String> {
    Ok(GatewayLive {
        login: login_limits(record)?,
        lifetimes: (
            record.gateway.attach_token_ttl.0,
            record.gateway.write_lease_ttl.0,
        ),
        secrets: (
            usize::try_from(record.gateway.station_token_min_bytes).unwrap_or(usize::MAX),
            record.gateway.origin_bytes,
        ),
    })
}

fn login_limits(record: &UnexRecord) -> Result<LoginLimits, String> {
    let defaults = LoginLimits::default();
    let tries = |value: Option<u32>, default: NonZeroU32, key: &str| match value {
        Some(value) => {
            NonZeroU32::new(value).ok_or_else(|| format!("unex.{key} must be at least 1"))
        }
        None => Ok(default),
    };
    let address_header = record
        .client_address_header
        .as_deref()
        .map(|header| {
            axum::http::HeaderName::from_bytes(header.as_bytes()).map_err(|_| {
                "unex.client_address_header is not a valid HTTP header name".to_owned()
            })
        })
        .transpose()?;
    Ok(LoginLimits {
        per_address: tries(
            record.login_tries_per_address,
            defaults.per_address,
            "login_tries_per_address",
        )?,
        per_name: tries(
            record.login_tries_per_name,
            defaults.per_name,
            "login_tries_per_name",
        )?,
        address_header,
        name_bytes: record.login.name_bytes.or_max(),
        forget_every: u32::try_from(record.login.forget_every).unwrap_or(u32::MAX),
        address_window: record.login.address_window.0,
        name_window: record.login.name_window.0,
        pending_seconds: record.login.pending_seconds.0,
        pending_tries: u32::try_from(record.login.pending_tries).unwrap_or(u32::MAX),
        enrol_fresh_seconds: record.login.enrol_fresh_seconds.0,
        max_pins: usize::try_from(record.login.max_pins).unwrap_or(usize::MAX),
    })
}

/// The provider library policy, chosen as a Station chooses its own: the provider's `plugin`
/// records under `[unex.plugins] profile`; verified copies under the state directory's
/// `plugins/verified`.
fn plugin_policy(
    settings: &Settings,
    snapshot: &ai6::ConfigSnapshot,
) -> ai6::station::plugins::PluginPolicy {
    let policy = ai6::station::plugins::PluginPolicy::builder(
        snapshot.settings.pins.clone(),
        settings.state_dir.join("plugins").join("verified"),
    )
    .keep_verified(settings.located.value.unex.plugins.keep_verified());
    match settings.located.value.unex.plugins.profile {
        Some(profile) => policy.profile(profile),
        None => policy,
    }
    .build()
}

/// How the loaded Directory and Authorizer keep their answers; a lifetime past the default is
/// reported, since it widens the window in which a revocation is not yet seen.
fn access_cache(record: &UnexRecord) -> Result<CacheOptions, String> {
    let seconds = |value: Option<f64>, key: &str| {
        value
            .map(|seconds| {
                Duration::try_from_secs_f64(seconds)
                    .map_err(|_| format!("unex.{key}: seconds must be finite and not negative"))
            })
            .transpose()
    };
    let mut cache = CacheOptions::default();
    if let Some(ttl) = seconds(record.access_cache_ttl, "access_cache_ttl")? {
        cache = cache.ttl(ttl);
    }
    if let Some(ttl) = seconds(
        record.access_cache_negative_ttl,
        "access_cache_negative_ttl",
    )? {
        cache = cache.negative_ttl(ttl);
    }
    if let Some(entries) = record.access_cache_entries {
        cache = cache.max_entries(entries);
    }
    let default = CacheOptions::default();
    for (key, value, default) in [
        ("unex.access_cache_ttl", cache.ttl, default.ttl),
        (
            "unex.access_cache_negative_ttl",
            cache.negative_ttl,
            default.negative_ttl,
        ),
    ] {
        if value > default {
            log(
                "universal-exports",
                SettingsNotice::setting(
                    key,
                    format_args!("{value:?}"),
                    format_args!("{default:?}"),
                ),
            );
        }
    }
    Ok(cache)
}

/// Whether the `unex` record asks for user sign-in and access.
fn user_access_configured(record: &UnexRecord) -> bool {
    !record.authenticators.is_empty()
        || record.proxy_user_header.is_some()
        || record.directory.is_some()
        || record.authorizer.is_some()
}

/// The user access providers and the accounts provider, when there is one.
type Configured = (
    AccessProviders,
    Option<Arc<dyn ai6::Accounts>>,
    Vec<ai6::providers::ProviderEntry>,
    Arc<LiveSignIn>,
);

/// Builds a sign-in policy provider from the plugins the gateway loaded, its configuration
/// checked against the provider's own schema.
struct PluginPolicies {
    plugins: Arc<ai6::station::plugins::Plugins>,
    depth: ai6::Limit,
}

impl SignInLoader for PluginPolicies {
    fn load(
        &self,
        provider: &str,
        config: Option<&ai6::ProviderConfig>,
    ) -> Result<Arc<dyn ai6::directorates::m::access::SignInPolicy>, String> {
        let value = config
            .map(|object| {
                within_depth(object.value(), 0, self.depth).map(|()| object.value().clone())
            })
            .transpose()?;
        if let Some(value) = &value {
            self.plugins.check_settings(provider, value)?;
        }
        self.plugins
            .sign_in_policy(provider, value.as_ref())
            .map(Arc::from)
            .map_err(|error| error.to_string())
    }
}

/// The user access providers `snapshot` configures, with the accounts provider when there is
/// one; `None` without user access.
fn configured_access(
    settings: &Settings,
    snapshot: &ai6::ConfigSnapshot,
    live: &Arc<LiveAccess>,
    store: &Arc<dyn ConfigProvider>,
    registry: &Arc<dyn ai6::RegistryBackend>,
) -> Result<Option<Configured>, String> {
    let record = &snapshot.settings.unex;
    let needs_directory = user_access_configured(record) || snapshot.settings.access.is_some();
    if !needs_directory {
        return Ok(None);
    }
    let directory_id = record
        .directory
        .as_deref()
        .ok_or("unex.directory is required when user access is configured")?;
    if snapshot.settings.access.is_some() && record.authorizer.is_some() {
        return Err("configure either the access record or unex.authorizer".to_owned());
    }
    let plugins = Arc::new(
        plugin_policy(settings, snapshot).scan(&settings.located.value.unex.plugins.paths),
    );
    ai6::station::plugins::log_scan(plugins.scan_summary());
    let config = |provider: &str, value: &Option<ai6::ProviderConfig>| {
        provider_config(
            &plugins,
            &snapshot.settings.loadouts,
            record,
            provider,
            value,
        )
    };
    let directory_config = config(directory_id, &record.directory_config)?;
    let authorizer_config = config(
        record.authorizer.as_deref().unwrap_or_default(),
        &record.authorizer_config,
    )?;
    let sealer = Arc::new(factor_sealer(settings)?);
    let (people, keys, first_accounts, second) =
        sign_in_providers(&plugins, record, &config, registry, &sealer)?;
    let cache = access_cache(record)?;
    let directory: Arc<dyn Directory> = plugins
        .cached_directory(directory_id, directory_config.as_ref(), cache)
        .map_err(|error| error.to_string())?;
    // A certificate's claims are tied to an account through the Registry's pins, never cached.
    let directory: Arc<dyn Directory> = Arc::new(
        ai6::directorates::m::access::CertificateDirectory::new(directory, registry.clone()),
    );
    let authorizer: Arc<dyn Authorizer> = match &record.authorizer {
        Some(provider) => Arc::new(EitherAuthorizer {
            live: live.clone(),
            plugin: plugins
                .cached_authorizer(provider, authorizer_config.as_ref(), cache)
                .map_err(|error| error.to_string())?,
        }),
        None => live.clone(),
    };
    let accounts: Option<Arc<dyn ai6::Accounts>> = match record.accounts.as_deref() {
        Some(id) => {
            let wanted = config(id, &record.accounts_config)?;
            Some(
                plugins
                    .accounts(id, wanted.as_ref())
                    .map(Arc::from)
                    .map_err(|error| error.to_string())?,
            )
        }
        None => first_accounts,
    };
    let header = |header: &str| {
        axum::http::HeaderName::from_bytes(header.as_bytes())
            .map_err(|_| "unex.proxy_user_header is not a valid HTTP header name".to_owned())
    };
    let mut people = people.into_iter();
    let access = match (people.next(), record.proxy_user_header.as_deref()) {
        (Some((id, first)), Some(name)) => AccessProviders::new(first, directory, authorizer)
            .named(id)
            .proxy_identity(header(name)?, record.proxy_lookup_by.clone())
            .proxy_secret(proxy_secret(settings)?, proxy_secret_min(settings))?,
        (Some((id, first)), None) => AccessProviders::new(first, directory, authorizer).named(id),
        (None, Some(name)) => AccessProviders::from_reverse_proxy(
            directory,
            authorizer,
            header(name)?,
            record.proxy_lookup_by.clone(),
        )
        .proxy_secret(proxy_secret(settings)?, proxy_secret_min(settings))?,
        (None, None) if keys.is_some() => AccessProviders::keys_only(directory, authorizer),
        (None, None) => {
            return Err("configure unex.authenticators or unex.proxy_user_header".to_owned());
        }
    };
    let access = people.fold(access, |access, (id, authenticator)| {
        access.authenticator(authenticator).named(id)
    });
    let access = access.factor_sealer(sealer);
    let access = second.into_iter().fold(access, |access, (id, totp)| {
        access.second_factor(id, totp.clone(), Some(totp))
    });
    let access = match keys {
        Some(keys) => access.keys(keys),
        None => access,
    };
    let access = match record.page_authenticator.as_deref() {
        Some(id) => {
            let page_config = config(id, &record.page_authenticator_config)?;
            let page_authenticator = plugins
                .authenticator(id, page_config.as_ref())
                .map_err(|error| format!("unex.page_authenticator: {error}"))?;
            access
                .page_authenticator(Arc::from(page_authenticator))
                .page_authenticator_id(id)
        }
        None => access,
    };
    let sign_in = Arc::new(
        LiveSignIn::new(
            store.clone(),
            Arc::new(PluginPolicies {
                plugins: plugins.clone(),
                depth: record.provider_config_depth,
            }),
        )
        .providers(access.provider_ids()),
    );
    // Checked now, as the authenticators are: a policy that does not build stops the start.
    sign_in
        .apply(record.sign_in_policy.as_ref())
        .map_err(|reason| {
            let provider = record
                .sign_in_policy
                .as_ref()
                .map_or("", |policy| policy.provider.as_str());
            format!("unex.sign_in_policy ({provider}): {reason}")
        })?;
    if sign_in.offers_nothing() {
        eprintln!("{}", nothing_offered(access.has_keys()));
    }
    let access = access.sign_in(sign_in.clone());
    Ok(Some((access, accounts, plugins.catalog(), sign_in)))
}

/// What the `unex` record's sign-in providers come to: the people's, in order, the key
/// provider, and the accounts provider of the first that offers accounts.
type SignIn = (
    Vec<(String, Arc<dyn Authenticator>)>,
    Option<KeyProvider>,
    Option<Arc<dyn ai6::Accounts>>,
    Vec<(String, Arc<coqui_access_totp::TotpAccounts>)>,
);

/// Reads a provider's configuration from the record as a value.
type ConfigReader<'a> =
    dyn Fn(&str, &Option<ai6::ProviderConfig>) -> Result<Option<Value>, String> + 'a;

/// Builds each of `record.authenticators`, its configuration checked against the provider's own
/// schema. A provider that takes keys is the key provider, and answers only bearer keys; the
/// rest answer a name and a password.
fn sign_in_providers(
    plugins: &ai6::station::plugins::Plugins,
    record: &UnexRecord,
    config: &ConfigReader<'_>,
    registry: &Arc<dyn ai6::RegistryBackend>,
    sealer: &Arc<universal_exports::FactorSealer>,
) -> Result<SignIn, String> {
    let offered = plugins.account_managers();
    let mut second = Vec::new();
    let mut people: Vec<(String, Arc<dyn Authenticator>)> = Vec::new();
    let mut keys: Option<KeyProvider> = None;
    let mut accounts: Option<Arc<dyn ai6::Accounts>> = None;
    for (index, entry) in record.authenticators.iter().enumerate() {
        let id = entry.provider.as_str();
        let at = |reason: String| format!("unex.authenticators[{index}] ({id}): {reason}");
        if id == universal_exports::TOTP_PROVIDER {
            // Kept in the Registry so every gateway sharing it sees the same factors; never
            // asked for a first factor.
            let totp = universal_exports::totp_provider(registry, entry.config.as_ref(), sealer)
                .map_err(at)?;
            second.push((id.to_owned(), totp));
            continue;
        }
        let value = config(id, &entry.config).map_err(at)?;
        if let Some(value) = &value {
            plugins.check_settings(id, value).map_err(at)?;
        }
        let authenticator: Arc<dyn Authenticator> = plugins
            .authenticator(id, value.as_ref())
            .map(Arc::from)
            .map_err(|error| at(error.to_string()))?;
        let takes = authenticator
            .describe()
            .ok()
            .and_then(|description| description.takes);
        let kept = if offered.iter().any(|info| info.id == id) {
            Some(
                plugins
                    .accounts(id, value.as_ref())
                    .map(Arc::<dyn ai6::Accounts>::from)
                    .map_err(|error| at(error.to_string()))?,
            )
        } else {
            None
        };
        if takes.as_deref() == Some(ai6::directorates::m::access::takes::KEY) {
            if keys.is_some() {
                return Err(at("only one key provider may be listed".to_owned()));
            }
            let directory: Arc<dyn Directory> = plugins
                .directory(id, value.as_ref())
                .map(Arc::from)
                .map_err(|error| at(error.to_string()))?;
            let kept = kept.ok_or_else(|| at("a key provider must offer accounts".to_owned()))?;
            accounts = accounts.or_else(|| Some(kept.clone()));
            keys = Some(
                KeyProvider::new(authenticator, directory, kept)
                    .lifetime(record.key_ttl)
                    .use_precision(record.access_cache_ttl),
            );
        } else {
            accounts = accounts.or(kept);
            people.push((id.to_owned(), authenticator));
        }
    }
    Ok((people, keys, accounts, second))
}

/// The key `[unex] factor_key` names, which seals one-time code secrets; none seals nothing, and
/// no factor can then be set up or checked.
fn factor_sealer(settings: &Settings) -> Result<universal_exports::FactorSealer, String> {
    let key = settings
        .located
        .value
        .unex
        .factor_key
        .as_ref()
        .map(|secret| {
            secret
                .read()
                .map_err(|error| format!("[unex] factor_key: {error}"))
        })
        .transpose()?;
    let floor = usize::try_from(settings.located.factor_key_min_bytes()).unwrap_or(usize::MAX);
    let sealer = universal_exports::FactorSealer::new(key.as_ref().map(|key| key.as_str()), floor)
        .map_err(|error| format!("[unex] factor_key: {error}"))?;
    if let Some(why) = sealer.refusal()
        && key.is_some()
    {
        eprintln!("universal-exports: one-time codes cannot be set up: {why}");
    }
    Ok(sealer)
}

/// `[unex] proxy_secret_min_bytes`: the fewest bytes the proxy secret may hold.
fn proxy_secret_min(settings: &Settings) -> usize {
    usize::try_from(settings.located.proxy_secret_min_bytes()).unwrap_or(usize::MAX)
}

/// `[unex] proxy_secret`, which the reverse proxy sends in `X-AI6-Proxy-Secret`.
fn proxy_secret(settings: &Settings) -> Result<String, String> {
    let secret = settings
        .located
        .value
        .unex
        .proxy_secret
        .as_ref()
        .ok_or_else(|| {
            "a reverse-proxy identity needs [unex] proxy_secret, the secret the reverse proxy \
         sends in X-AI6-Proxy-Secret, so a client reaching the gateway's port directly cannot \
         assert an identity"
                .to_owned()
        })?;
    secret
        .read()
        .map(|value| value.as_str().to_owned())
        .map_err(|error| format!("[unex] proxy_secret: {error}"))
}

/// A provider's configuration from the record as a value, each credential field that holds a
/// secret reference replaced by what the reference reads. The literal exists in memory only,
/// wiped as the value is built. A field is a credential when the provider's schema marks it
/// sensitive or the record's `secret_fields` names it.
fn provider_config(
    plugins: &ai6::station::plugins::Plugins,
    catalog: &ai6::LoadoutCatalog,
    record: &UnexRecord,
    provider: &str,
    value: &Option<ai6::ProviderConfig>,
) -> Result<Option<Value>, String> {
    value
        .as_ref()
        .map(|settings| {
            let mut built = settings.value().clone();
            if let Some(map) = ai6::guatiao::TryAsMut::<ai6::guatiao::Map>::try_as_mut(&mut built) {
                ai6::directorates::m::provider_secrets::SecretBearing {
                    schema: plugins.config_schema(provider),
                    listed: &record.secret_fields,
                }
                .resolve(map, &|reference| {
                    read_reference(plugins, catalog, reference)
                })?;
            }
            within_depth(&built, 0, record.provider_config_depth)?;
            Ok(built)
        })
        .transpose()
}

/// What a secret reference reads. The gateway holds no Station's sealing key, so a `registry`
/// secret is refused; the reason it cannot be read is the gateway's own text, never a provider's.
fn read_reference(
    plugins: &ai6::station::plugins::Plugins,
    catalog: &ai6::LoadoutCatalog,
    reference: &ai6::bootstrap::SecretRef,
) -> Result<ai6::directorates::m::provider_secrets::Zeroizing<String>, String> {
    let source = match reference {
        ai6::bootstrap::SecretRef::Provider(source) => source.clone(),
        ai6::bootstrap::SecretRef::Named(name) => catalog.secret(name).source().clone(),
        _ => return Err("this kind of secret reference is not one the gateway reads".to_owned()),
    };
    if source.provider == ai6::directorates::q::secret_kind::REGISTRY_PROVIDER {
        return Err(
            "a secret kept in the Registry is sealed to Stations, and the gateway is none; name \
             a file, an environment variable or a loaded provider"
                .to_owned(),
        );
    }
    let built = plugins
        .secret_provider(&source.provider, None)
        .map_err(|_| format!("secret provider {:?} could not be built", source.provider))?;
    let keeper = ai6::SecretKeeper::new(built)?;
    keeper.check_fields(&source.fields)?;
    keeper
        .read(&source.key, &source.fields)
        .map(|read| {
            ai6::directorates::m::provider_secrets::Zeroizing::new(read.value.expose().clone())
        })
        .map_err(|_| {
            format!(
                "it could not be read from {:?}; the provider's reason is withheld",
                source.provider
            )
        })
}

/// Whether `value` nests no deeper than `most` values; the error names the bound.
fn within_depth(value: &Value, depth: usize, most: ai6::Limit) -> Result<(), String> {
    if !most.allows(depth) {
        return Err(format!(
            "provider configuration exceeds {most} nested values"
        ));
    }
    if let Some(items) = ai6::guatiao::TryAsRef::<ai6::guatiao::List>::try_as_ref(value) {
        for item in items.iter() {
            within_depth(item, depth + 1, most)?;
        }
    } else if let Some(entries) = ai6::guatiao::TryAsRef::<ai6::guatiao::Map>::try_as_ref(value) {
        for entry in entries.iter() {
            within_depth(entry.value(), depth + 1, most)?;
        }
    }
    Ok(())
}

/// Resolves at Ctrl-C, or on unix at SIGTERM, which a service manager stops the gateway with.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    interrupted = tokio::signal::ctrl_c() => {
                        if let Err(error) = interrupted {
                            eprintln!(
                                "universal-exports: could not install the Ctrl-C handler: {error}"
                            );
                            terminate.recv().await;
                        }
                    }
                    _ = terminate.recv() => {}
                }
                return;
            }
            Err(error) => {
                eprintln!("universal-exports: could not install the SIGTERM handler: {error}");
            }
        }
    }
    if let Err(error) = tokio::signal::ctrl_c().await {
        eprintln!("universal-exports: could not install the Ctrl-C handler: {error}");
    }
}

/// What a public link gives up when pages share the API's origin: an outsider then sees a page
/// she made under the app's own address.
/// What the agent link's per-address limits cannot do when a proxy is in front and the gateway is not
/// told where to read the client's address: a gateway with no TLS of its own serves behind one, since
/// its public origin is https.
fn agent_link_address_weakening(own_tls: bool, address_header: bool) -> Option<&'static str> {
    (!own_tls && !address_header).then_some(
        "the agent link route (/v1/assistant/agent-link) counts sockets, refused codes and places per \n         address, and with no `client_address_header` and no TLS of its own the gateway sees only its \n         proxy's address, so those limits count every client as one",
    )
}

fn public_pages_weakening(own_origin: bool, public: bool) -> Option<&'static str> {
    (public && !own_origin).then_some(
        "[assistant.pages] public is set to true (default false) with no [unex.pages] origin: a public link shows a page \
         Moneypenny made, to anyone holding it, under the app's own address",
    )
}

/// Refuses a `[unex.access] chief` entry that is not a named person, account or group.
fn check_host_chiefs(chiefs: &[String]) -> Result<(), String> {
    for subject in chiefs {
        if !matches!(
            subject.parse::<ai6::Subject>(),
            Ok(ai6::Subject::Account(_) | ai6::Subject::Person(_) | ai6::Subject::Group(_))
        ) {
            return Err(format!(
                "[unex.access] chief: {subject:?} must be a named person, account or group: account:<name>, person:<id> or group:<name>"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_host_chief_must_be_named_and_any_signed_in_is_refused_with_the_field() {
        let error = super::check_host_chiefs(&["any:signed-in".to_owned()]).unwrap_err();
        assert!(error.contains("[unex.access] chief"), "{error}");
        assert!(error.contains("named person"), "{error}");
        assert!(super::check_host_chiefs(&["person:ada".to_owned()]).is_ok());
    }

    #[test]
    fn a_public_link_on_the_apis_own_origin_is_a_weakening() {
        assert!(super::public_pages_weakening(false, true).is_some());
        assert!(super::public_pages_weakening(true, true).is_none());
        assert!(super::public_pages_weakening(false, false).is_none());
    }

    #[test]
    fn a_gateway_behind_a_proxy_that_cannot_tell_clients_apart_reports_the_agent_link_limits() {
        let line = super::agent_link_address_weakening(false, false).unwrap();
        assert!(line.contains("/v1/assistant/agent-link"), "{line}");
        assert!(super::agent_link_address_weakening(false, true).is_none());
        assert!(super::agent_link_address_weakening(true, false).is_none());
    }

    use super::*;
    use clap::CommandFactory;
    use std::collections::BTreeMap;

    #[test]
    fn a_stored_record_the_gateway_cannot_read_is_left_out_and_reported_degraded() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("operations.toml"),
            "[operation.G]\n[operation.H.workspace]\nmystery = 1\n",
        )
        .unwrap();
        let provider = ai6::FileProvider::new(root.path());
        assert!(
            provider.load("").is_err(),
            "a change is still checked whole"
        );
        let snapshot = provider
            .load_degraded("")
            .expect("the gateway starts without the record");
        assert!(snapshot.roster.operation("G").is_ok());

        let mut settings = Settings {
            located: ai6::bootstrap::Located::default(),
            state_dir: PathBuf::new(),
        };
        settings.located.refused.push(ai6::bootstrap::RefusedField {
            file: PathBuf::from("ai6.cfg"),
            field: "watch".to_owned(),
            reason: "is not read here: `[watch]` is now `[charge]`".to_owned(),
        });
        let degraded = degradations(&settings, &snapshot);
        let subjects: Vec<(&str, &str)> = degraded
            .iter()
            .map(|one| (one.kind.as_str(), one.subject.as_str()))
            .collect();
        assert_eq!(
            subjects,
            [
                ("bootstrap", "ai6.cfg: watch"),
                ("config-record", "operation H")
            ]
        );
        assert!(
            degraded[1].reason.contains("mystery"),
            "{}",
            degraded[1].reason
        );
    }

    #[tokio::test]
    async fn a_changed_unex_record_changes_a_running_gateways_limits_at_the_next_poll() {
        let root = tempfile::tempdir().unwrap();
        let provider: Arc<dyn ConfigProvider> = Arc::new(ai6::FileProvider::new(root.path()));
        let started = provider.load("").unwrap();
        let live = Arc::new(LiveAccess::new(provider.clone(), Vec::new(), None).unwrap());
        let registry: Arc<dyn ai6::RegistryBackend> =
            Arc::new(ai6::FileRegistry::open(root.path().join("registry")));
        let record = &started.settings.unex;
        let server = Gateway::with_registry(
            GatewayConfig::new(
                "https://gateway.test".to_owned(),
                "a station token of enough length".to_owned(),
                GatewayLimits::from(&record.gateway),
                record.gateway.attach_token_ttl.0,
                record.gateway.write_lease_ttl.0,
            )
            .unwrap()
            .unex_limits(record.limits()),
            registry.clone(),
        )
        .assistant_config(AssistantConfig::default());
        server.set_assistant(record.assistant, None);
        let gateway = server.config().clone();
        let default_page = gateway.unex().timeline.page;
        tokio::spawn(follow_policy(
            provider,
            live,
            None,
            false,
            Applied {
                registry,
                gateway: gateway.clone(),
                server: server.clone(),
            },
            started,
            Duration::from_millis(50),
        ));

        std::fs::write(
            root.path().join("unex.toml"),
            "[timeline]\npage = 7\n[gateway]\naccess_token_ttl = 90\nattach_token_ttl = 11\nruns = 3\n",
        )
        .unwrap();
        let mut waited = 0;
        while gateway.unex().timeline.page == default_page && waited < 200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            waited += 1;
        }
        let limits = gateway.unex();
        assert_eq!(limits.timeline.page, 7);
        assert_eq!(limits.gateway.access_token_ttl.0, Duration::from_secs(90));
        assert_eq!(gateway.attach_token_ttl(), Duration::from_secs(11));
        assert_eq!(
            limits.gateway.runs,
            ai6::UnexLimits::default().gateway.runs,
            "what the gateway sized when it started waits for a restart"
        );

        assert_eq!(server.assistant_agent().as_deref(), Some("moneypenny"));
        std::fs::write(
            root.path().join("unex.toml"),
            "assistant = true
assistant_agent = \"first\"
",
        )
        .unwrap();
        let mut waited = 0;
        while server.assistant_agent().as_deref() != Some("first") && waited < 200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            waited += 1;
        }
        assert_eq!(server.assistant_agent().as_deref(), Some("first"));
        std::fs::write(
            root.path().join("unex.toml"),
            "assistant = true
assistant_agent = \"second\"
",
        )
        .unwrap();
        let mut waited = 0;
        while server.assistant_agent().as_deref() != Some("second") && waited < 200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            waited += 1;
        }
        assert_eq!(server.assistant_agent().as_deref(), Some("second"));
        std::fs::write(
            root.path().join("unex.toml"),
            "assistant = false
",
        )
        .unwrap();
        let mut waited = 0;
        while server.assistant_agent().is_some() && waited < 200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            waited += 1;
        }
        assert_eq!(server.assistant_agent(), None);
    }

    #[test]
    fn command_definition_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn the_access_cache_defaults_to_seconds_and_reads_fractions_or_none() {
        let record = |json: serde_json::Value| -> UnexRecord {
            ai6::directorates::m::records::from_json(&json).unwrap()
        };
        assert_eq!(
            access_cache(&record(serde_json::json!({}))).unwrap(),
            CacheOptions::default()
        );
        let tuned = access_cache(&record(serde_json::json!({
            "access_cache_ttl": 0.5,
            "access_cache_negative_ttl": 0,
            "access_cache_entries": 10,
        })))
        .unwrap();
        assert_eq!(
            (tuned.ttl, tuned.negative_ttl, tuned.max_entries),
            (Duration::from_millis(500), Duration::ZERO, 10)
        );
        assert!(
            access_cache(&record(serde_json::json!({"access_cache_ttl": 60})))
                .unwrap()
                .exceeds_default()
        );
        assert!(access_cache(&record(serde_json::json!({"access_cache_ttl": -1}))).is_err());
        assert!(login_limits(&record(serde_json::json!({"login_tries_per_name": 0}))).is_err());
    }

    #[test]
    fn view_limits_default_and_read_each_setting_of_the_record() {
        let record = |json: serde_json::Value| -> ai6::AssistantSettings {
            ai6::read_definition::<ai6::AssistantSettings>(&json).unwrap()
        };
        assert_eq!(
            view_limits(record(serde_json::json!({})).views()).unwrap(),
            ViewLimits::default()
        );
        let tuned = record(serde_json::json!({"views": {
            "svg_bytes": 65536, "graph_nodes": 100, "svg_id_bytes": 16, "navigate_label_bytes": 200,
            "components": 500, "messages": 8, "depth": 6, "identifier_bytes": 64, "layouts": 5
        }}));
        let tuned = view_limits(tuned.views()).unwrap();
        assert_eq!(
            (
                tuned.svg_bytes,
                tuned.graph_nodes,
                tuned.svg_id_bytes,
                tuned.navigate_label_bytes,
                tuned.components,
                tuned.messages,
                tuned.depth,
                tuned.identifier_bytes,
                tuned.layouts
            ),
            (65536, 100, 16, 200, 500, 8, 6, 64, 5)
        );
        assert_eq!(ViewLimits::default().navigate_label_bytes, 120);
        assert_eq!(tuned.blocks, ViewLimits::default().blocks);
        let zero = record(serde_json::json!({"views": {"rows": 0}}));
        assert!(
            view_limits(zero.views())
                .unwrap_err()
                .contains("assistant.views.rows")
        );
        let refused = zero.validate().unwrap_err();
        assert!(refused.contains("assistant.views.rows"), "{refused}");
        assert!(
            ai6::read_definition::<ai6::AssistantSettings>(
                &serde_json::json!({"views": {"pixels": 1}})
            )
            .is_err(),
            "an unknown bound is refused"
        );
    }

    #[test]
    fn provider_config_rejects_more_than_sixty_four_nested_values() {
        let mut nested = Value::null();
        for _ in 0..=64 {
            let mut list = ai6::guatiao::List::new();
            list.push(nested);
            nested = list.into();
        }
        let mut map = ai6::guatiao::Map::new();
        map.set("nested", nested);
        let value = Value::from(map);
        let error = within_depth(&value, 0, ai6::Limit::at(64)).unwrap_err();
        assert!(error.contains("64 nested values"), "{error}");
        assert!(within_depth(&value, 0, ai6::Limit::UNBOUNDED).is_ok());
    }

    #[test]
    fn a_secret_reference_in_a_directory_record_is_read_and_a_literal_still_works() {
        use ai6::guatiao::FromValue;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ldap-bind");
        std::fs::write(&file, "from-the-file\n").unwrap();
        let record: UnexRecord = ai6::directorates::m::records::from_json(serde_json::json!({
            "secret_fields": ["bind_password", "token"],
            "directory_config": {
                "url": "ldaps://dc",
                "bind_password": {"provider": "file", "key": file.to_string_lossy()},
                "token": "a-literal-token",
            },
        }))
        .unwrap();
        let plugins = ai6::station::plugins::Plugins::scan(&[]);
        let catalog = ai6::LoadoutCatalog::default();
        let built = provider_config(
            &plugins,
            &catalog,
            &record,
            "ldap",
            &record.directory_config,
        )
        .unwrap()
        .unwrap();
        let fields = BTreeMap::<String, Value>::from_value(&built).unwrap();
        assert_eq!(
            String::from_value(&fields["bind_password"]).unwrap(),
            "from-the-file"
        );
        assert_eq!(
            String::from_value(&fields["token"]).unwrap(),
            "a-literal-token"
        );
        assert_eq!(String::from_value(&fields["url"]).unwrap(), "ldaps://dc");

        // A reference that cannot be read refuses, naming the field and no value.
        let missing: UnexRecord = ai6::directorates::m::records::from_json(serde_json::json!({
            "secret_fields": ["bind_password"],
            "directory_config": {
                "bind_password": {"provider": "file", "key": dir.path().join("none").to_string_lossy()},
            },
        }))
        .unwrap();
        let refused = provider_config(
            &plugins,
            &catalog,
            &missing,
            "ldap",
            &missing.directory_config,
        )
        .unwrap_err();
        assert!(refused.contains("bind_password"), "{refused}");
        // The Registry's own secrets are sealed to Stations; the gateway is none.
        let sealed: UnexRecord = ai6::directorates::m::records::from_json(serde_json::json!({
            "secret_fields": ["bind_password"],
            "directory_config": {"bind_password": {"provider": "registry", "key": "ldap"}},
        }))
        .unwrap();
        let refused = provider_config(
            &plugins,
            &catalog,
            &sealed,
            "ldap",
            &sealed.directory_config,
        )
        .unwrap_err();
        assert!(refused.contains("sealed to Stations"), "{refused}");
    }

    #[test]
    fn an_inline_credential_in_a_provider_config_is_a_weakening() {
        let record: UnexRecord = ai6::directorates::m::records::from_json(serde_json::json!({
            "directory_config": {"url": "ldaps://dc", "bind_password": "hunter2",
                                 "ca_file": "ca.pem", "password_file": "/run/pw"},
        }))
        .unwrap();
        let weakenings = record.weakenings();
        assert_eq!(weakenings.len(), 1, "{weakenings:?}");
        assert!(weakenings[0].contains("directory_config.bind_password"));
        assert!(weakenings[0].contains("secret reference"));
        assert!(!weakenings[0].contains("hunter2"));
        // A reference is no weakening, and a field the operator lists is one whatever its name.
        let referenced: UnexRecord = ai6::directorates::m::records::from_json(serde_json::json!({
            "secret_fields": ["pin"],
            "directory_config": {"bind_password": {"provider": "file", "key": "ldap-bind"},
                                 "pin": "1234"},
        }))
        .unwrap();
        let weakenings = referenced.weakenings();
        assert_eq!(weakenings.len(), 1, "{weakenings:?}");
        assert!(weakenings[0].contains("directory_config.pin"));
    }
}
