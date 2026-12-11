// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The link to the node, made when first used and again after it is lost, and what is kept for the calls on it.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use agentic_host::environment::Approval;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::path::{Rules, Syntax};
use agentic_host::unavailable;
use bohio_client::connect::Connection;
use bohio_client::control::Control;
use bohio_client::dial::{Endpoint, ServerTrust};
use bohio_client::fs::Fs;
use bohio_client::link::Settings as LinkSettings;
use bohio_client::{Error, Open, Sourced};
use bohio_proto::info::Info;
use cabuya::auth::{Identity, Method, Proof, Trust};
use coqui_peer::PeerId;

use crate::node::error::{link_lost, provider_error};
use crate::node::settings::NodeSettings;

/// Why the node cannot be used now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unreachable {
    /// The path to it failed: nothing answered, or the transport failed.
    Down(String),
    /// It answered and ended the link before the proof was done: it does not accept this client's key yet (it lists it
    /// as waiting for an operator), or this client's pin of its key is wrong.
    Waiting {
        /// The words for a person, built from `client`.
        text: String,
        /// The id the node sees for this client's key, when this side holds the key.
        client: Option<String>,
    },
}

impl Unreachable {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Down(text) | Self::Waiting { text, .. } => text,
        }
    }
}

/// What the node's operator must allow this client for every part the provider serves.
pub(crate) const ALLOW: [&str; 5] = ["info", "fs.read", "fs.write", "exec", "shell"];

/// The command that approves `client` on the node, for the permissions in [`ALLOW`].
pub(crate) fn approve_command(client: &str) -> String {
    format!("bohio peer approve {client} --allow {}", ALLOW.join(","))
}

/// The approval to ask for: the id the node sees for `client` and the command that approves it.
pub(crate) fn approval(client: &str) -> Approval {
    Approval::new(client, ALLOW, approve_command(client))
}

/// The words of a node that does not accept this client's key, built from the approval.
fn not_accepted(client: &str) -> String {
    format!(
        "the node ended the link before the proof was done: it does not accept this client's key ({client}) yet. \
         An operator approves it on the node by running `{}`; or the pinned node id is not the one that answered",
        approve_command(client)
    )
}

/// The words of a grant that lacks `info`, built from the approval.
pub(crate) fn lacks_info(client: &str) -> String {
    format!(
        "the peer's grant on the node lacks `info`: an operator allows it on the node by running `{}`",
        approve_command(client)
    )
}

/// How to make the link again.
struct Dialer {
    endpoint: Endpoint,
    trust: ServerTrust,
    identity: std::path::PathBuf,
    server: Option<PeerId>,
    settings: LinkSettings,
    state: Mutex<DialState>,
}

#[derive(Default)]
struct DialState {
    connection: Option<Arc<Connection>>,
    failed: Option<(Instant, Unreachable)>,
}

enum Source {
    /// A link the host made and keeps: when it ends the environment is down.
    Held(Arc<dyn Open>),
    Dial(Box<Dialer>),
}

/// What the provider shares between its handles: the link, the control stream and what `info` said.
pub(crate) struct Core {
    pub(crate) settings: NodeSettings,
    source: Source,
    info: Mutex<Option<Arc<Info>>>,
    fs: Mutex<Option<Arc<Fs>>>,
}

impl core::fmt::Debug for Core {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.debug_struct("Core").finish_non_exhaustive()
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn refuse(message: String) -> ProviderError {
    ProviderError::new(
        agentic_host::guatiao::Status::GUATIAO_ERR_BAD_VALUE,
        &message,
    )
}

impl Core {
    /// An environment over a link the host holds.
    pub(crate) fn held(settings: NodeSettings, link: Arc<dyn Open>) -> Self {
        Self {
            settings,
            source: Source::Held(link),
            info: Mutex::new(None),
            fs: Mutex::new(None),
        }
    }

    /// An environment that dials; nothing is touched until the first use.
    pub(crate) fn dialing(settings: NodeSettings) -> Result<Self, ProviderError> {
        settings.check_reach()?;
        let text = settings.endpoint.as_deref().unwrap_or_default();
        let endpoint = Endpoint::parse(text)
            .map_err(|error| refuse(format!("endpoint `{text}` is not an endpoint: {error}")))?;
        let server = settings
            .server
            .as_deref()
            .map(|id| {
                id.parse::<PeerId>().map_err(|_| {
                    refuse("server is not a node id (`sha256:` and 64 hex digits)".to_owned())
                })
            })
            .transpose()?;
        if settings.unpinned {
            tracing::warn!("non-default: the node's key is not pinned (unpinned = true)");
        }
        let mut trust = ServerTrust::default();
        trust.ca_files = settings.ca_files.iter().map(Into::into).collect();
        for pin in &settings.pins {
            trust.pin(pin).map_err(|error| {
                refuse(format!("pins: `{pin}` is not a certificate hash: {error}"))
            })?;
        }
        let identity = settings.identity.clone().unwrap_or_default().into();
        Ok(Self {
            source: Source::Dial(Box::new(Dialer {
                endpoint,
                trust,
                identity,
                server,
                settings: LinkSettings::default(),
                state: Mutex::new(DialState::default()),
            })),
            settings,
            info: Mutex::new(None),
            fs: Mutex::new(None),
        })
    }

    /// The link, made when there is none that is up.
    pub(crate) fn reach(&self) -> Result<Arc<dyn Open>, Unreachable> {
        match &self.source {
            Source::Held(link) => {
                if link.is_up() {
                    Ok(Arc::clone(link))
                } else {
                    Err(Unreachable::Down(
                        "the link the host holds has ended".to_owned(),
                    ))
                }
            }
            Source::Dial(dialer) => self.dial(dialer),
        }
    }

    fn dial(&self, dialer: &Dialer) -> Result<Arc<dyn Open>, Unreachable> {
        let mut state = lock(&dialer.state);
        if let Some(connection) = &state.connection {
            if connection.is_up() {
                return Ok(Arc::clone(connection) as Arc<dyn Open>);
            }
            state.connection = None;
            *lock(&self.fs) = None;
        }
        if let Some((at, why)) = &state.failed
            && at.elapsed() < self.settings.reconnect_after.get()
        {
            return Err(why.clone());
        }
        match self.connect(dialer) {
            Ok(connection) => {
                state.failed = None;
                state.connection = Some(Arc::clone(&connection));
                Ok(connection as Arc<dyn Open>)
            }
            Err(why) => {
                state.failed = Some((Instant::now(), why.clone()));
                Err(why)
            }
        }
    }

    fn connect(&self, dialer: &Dialer) -> Result<Arc<Connection>, Unreachable> {
        let down = |text: String| Unreachable::Down(text);
        let identity = Identity::open_or_create(Path::new(&dialer.identity), Method::DEFAULT)
            .map_err(|error| down(format!("the client key cannot be used: {error}")))?;
        let client = identity.peer_id().to_string();
        let trust = dialer.server.map_or_else(
            || Trust::asked(|_, _, _| true),
            |server| Trust::pinned([server]),
        );
        let proof = Proof::builder(identity)
            .responders(trust)
            .build()
            .map_err(|error| down(format!("the proof cannot be built: {error}")))?;
        let timeout = self.settings.connect_timeout.get();
        let channel = dialer
            .endpoint
            .dial_with(timeout, &dialer.settings, &dialer.trust)
            .map_err(|error| down(format!("{} does not answer: {error}", dialer.endpoint)))?;
        let waiting = || Unreachable::Waiting {
            text: not_accepted(&client),
            client: Some(client.clone()),
        };
        match Connection::over(channel, &proof, &dialer.settings) {
            Ok(connection) => {
                // A node that does not know this key lets the proof finish and then ends the link: ask once, which
                // needs no permission, to tell that from a link that is up.
                let hello = Control::open(&connection)
                    .and_then(|control| control.hello("agentic-host-bohio", Some(timeout)));
                match hello {
                    Err(Error::Closed | Error::Transport(_) | Error::Link(_)) => Err(waiting()),
                    _ => Ok(Arc::new(connection)),
                }
            }
            Err(Error::Transport(_)) => Err(waiting()),
            Err(error) => Err(down(format!("the link could not be made: {error}"))),
        }
    }

    /// The id the node sees for the key this environment dials with; none over a link the host holds.
    pub(crate) fn client(&self) -> Option<String> {
        match &self.source {
            Source::Held(_) => None,
            Source::Dial(dialer) => {
                Identity::open_or_create(Path::new(&dialer.identity), Method::DEFAULT)
                    .ok()
                    .map(|identity| identity.peer_id().to_string())
            }
        }
    }

    /// The link as a provider error when it cannot be had.
    pub(crate) fn open(&self) -> Result<Arc<dyn Open>, ProviderError> {
        self.reach().map_err(|why| unavailable(why.text()))
    }

    /// The link a files stream opens on: the named files source when the settings name one.
    pub(crate) fn files_link(&self) -> Result<Arc<dyn Open>, ProviderError> {
        let link = self.open()?;
        Ok(match &self.settings.files_source {
            Some(name) => Arc::new(Sourced::shared(link, name.clone())),
            None => link,
        })
    }

    /// The control stream with its files calls, opened on first use and again after one ended.
    pub(crate) fn fs(&self) -> Result<Arc<Fs>, ProviderError> {
        let mut held = lock(&self.fs);
        if let Some(fs) = held.as_ref()
            && !fs.control().is_closed()
        {
            return Ok(Arc::clone(fs));
        }
        let link = self.files_link()?;
        let fs = Fs::connect(&*link)
            .map_err(|error| provider_error(&error))?
            .with_timeout(Some(self.settings.call_timeout.get()));
        let fs = Arc::new(fs);
        *held = Some(Arc::clone(&fs));
        Ok(fs)
    }

    /// Runs one call on the control stream; a lost link or a closed stream makes the next call open another.
    pub(crate) fn call<T>(
        &self,
        run: impl FnOnce(&Fs) -> Result<T, Error>,
    ) -> Result<T, ProviderError> {
        let fs = self.fs()?;
        run(&fs).map_err(|error| {
            if link_lost(&error) || matches!(error, Error::Closed) {
                *lock(&self.fs) = None;
            }
            provider_error(&error)
        })
    }

    /// What `info` says now, kept for the calls that need the system's words.
    pub(crate) fn refresh_info(&self) -> Result<Arc<Info>, ProviderError> {
        let timeout = self.settings.call_timeout.get();
        let info = self.call(|fs| fs.control().info(Some(timeout)))?;
        let info = Arc::new(info);
        *lock(&self.info) = Some(Arc::clone(&info));
        Ok(info)
    }

    /// What `info` said last, asked for once when never.
    pub(crate) fn info(&self) -> Result<Arc<Info>, ProviderError> {
        if let Some(info) = lock(&self.info).as_ref() {
            return Ok(Arc::clone(info));
        }
        self.refresh_info()
    }

    /// The node's path rules, from the system it said it runs on.
    pub(crate) fn rules(&self) -> Result<Rules, ProviderError> {
        Ok(Rules::for_os(&self.info()?.os))
    }

    /// The node's path separator.
    pub(crate) fn separator(&self) -> Result<char, ProviderError> {
        Ok(match self.rules()?.syntax {
            Syntax::Windows => '\\',
            _ => '/',
        })
    }
}
