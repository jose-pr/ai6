//! `ai6ctl agent dial` and `ai6ctl agent pair`: a person's own agent reached over a proven
//! coqui-agentic-peer link, with ACP lines on this command's standard input and output.
//!
//! A program that speaks ACP and has no peer-link transport of its own (Outer Office on the
//! desktop) starts this command as a child. The proof, the pairing and the relay are the
//! bridge's; nothing here reads an ACP message.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agentic_peer::home;
use cabuya::Error;
use cabuya::auth::{self, Method, Proof, Sealed, Trust};
use clap::Subcommand;
use coqui_acp_bridge::agent::{Agent, Process, Spawned, Spawner};
use coqui_acp_bridge::pairing::{self, PairDial};
use coqui_acp_bridge::relay::{LinkEnd, relay};
use coqui_peer_webcrypto::PeerId;
use coqui_transport::{Channel as _, Failure};
use coqui_transport_web::websocket::{Dialer, Frames};
use coqui_transport_web::{Dialer as _, Kind, Limits};
use url::Url;

/// The longest line the agent may write, as the bridge's own `dial` allows.
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Subcommand)]
pub(crate) enum AgentCommand {
    /// Connect to an agent's link, prove its key, and carry its ACP lines on standard input and
    /// output until either ends.
    ///
    /// The remote must prove a key named by --peer, or accepted by the trust store of
    /// --trust-store, or the command ends with an error and writes nothing to standard output.
    /// An address alone is never trusted. Standard output holds only the agent's ACP lines;
    /// what the command says of itself goes to standard error. It does not reconnect: the
    /// program that started it starts it again. The identity and trust store are those of the
    /// directory AGENTIC_PEER_HOME names, else this user's; a program that keeps its own sets
    /// that variable. Does not use the Universal Exports origin or token; the global --ca-file
    /// is the roots a wss:// link's certificate must chain to.
    Dial(DialArgs),
    /// Pair with an agent's waiting `pair-accept` using the PIN it shows, and keep its key.
    ///
    /// The PIN is read from --pin-file, else from the first line of standard input; it is
    /// never an argument, never written anywhere and never printed. Prints the agent's peer ID
    /// on standard output, and records it in the trust store (--store, else the directory
    /// AGENTIC_PEER_HOME names, else this user's) so a later `agent dial` may name it.
    Pair(PairDial),
}

#[derive(Debug, clap::Args)]
pub(crate) struct DialArgs {
    /// The agent's link: wss://, or ws:// on loopback.
    url: Url,
    /// This side's identity file, whose key's method is the one it proves by (default: the
    /// home's, made the first time).
    #[arg(long)]
    identity: Option<PathBuf>,
    /// The method of a new identity: noise (the default) or webcrypto. An existing key keeps its
    /// own, and naming another is refused.
    #[arg(long)]
    method: Option<Method>,
    /// The agent's peer id, pinned, repeatable. Exactly one of --peer and --trust-store.
    #[arg(long = "peer", required_unless_present = "trust_store")]
    peers: Vec<PeerId>,
    /// A trust store whose accepted peers the agent may prove, as `agent pair` records them.
    #[arg(long, conflicts_with = "peers")]
    trust_store: Option<PathBuf>,
    /// Seconds to wait for the connection to open.
    #[arg(long, value_name = "SECONDS", default_value_t = 10)]
    dial_timeout_seconds: u64,
    /// Seconds the agent has to finish proving itself once connected.
    #[arg(long, value_name = "SECONDS", default_value_t = 15)]
    proof_timeout_seconds: u64,
    /// The longest line the agent may write, in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = MAX_LINE_BYTES)]
    max_line_bytes: usize,
}

/// Runs the command; it returns only with the reason it stopped, or `Ok` when the link or the
/// caller's input ended in order.
pub(crate) async fn run(
    command: AgentCommand,
    ca_file: Option<std::path::PathBuf>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || match command {
        AgentCommand::Dial(args) => dial(&args, ca_file.as_deref()),
        AgentCommand::Pair(args) => match pairing::join(&args)? {
            0 => Ok(()),
            code => Err(format!("pairing ended with status {code}")),
        },
    })
    .await
    .map_err(|_| "the agent command failed".to_owned())?
}

/// This process's own standard input and output as the agent the relay talks to: what the agent
/// says is what the caller writes, and what the link carries back is written to the caller.
struct OwnStdio;

/// Set once the caller closed standard input, which is how the caller ends the command.
#[derive(Debug)]
struct Caller {
    gone: Arc<AtomicBool>,
}

struct Watched<R> {
    inner: R,
    gone: Arc<AtomicBool>,
}

impl<R: Read> Read for Watched<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer);
        if matches!(read, Ok(0) | Err(_)) {
            self.gone.store(true, Ordering::SeqCst);
        }
        read
    }
}

fn finished() -> ExitStatus {
    #[cfg(unix)]
    {
        std::os::unix::process::ExitStatusExt::from_raw(0)
    }
    #[cfg(windows)]
    {
        std::os::windows::process::ExitStatusExt::from_raw(0)
    }
}

impl Process for Caller {
    fn id(&self) -> u32 {
        // Not a process of its own: the bridge's helper that ends a group is never started for it.
        0
    }

    fn peek(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(self.gone.load(Ordering::SeqCst).then(finished))
    }

    fn end_group(&mut self) {}

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.peek()
    }

    fn kill(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        Ok(finished())
    }
}

impl Spawner for OwnStdio {
    fn spawn(&self, _program: &OsStr, _args: &[OsString]) -> io::Result<Spawned> {
        let gone = Arc::new(AtomicBool::new(false));
        Ok(Spawned {
            process: Box::new(Caller {
                gone: Arc::clone(&gone),
            }),
            input: Box::new(io::stdout()),
            output: Box::new(Watched {
                inner: io::stdin(),
                gone,
            }),
        })
    }
}

fn dial(args: &DialArgs, ca_file: Option<&std::path::Path>) -> Result<(), String> {
    let identity =
        home::identity(args.identity.as_deref(), args.method).map_err(|e| e.to_string())?;
    // What the person checks against the key they pinned.
    eprintln!("this side's peer ID: {}", identity.peer_id());
    let (trust, store) = match &args.trust_store {
        Some(path) => {
            let store = Arc::new(home::store(Some(path)).map_err(|e| e.to_string())?);
            (Trust::Store(store.as_ref().clone()), Some(store))
        }
        None => (Trust::pinned(args.peers.iter().copied()), None),
    };
    let method = Proof::builder(identity)
        .responders(trust)
        .build()
        .map_err(|e| e.to_string())?;
    eprintln!("proving by {}", method.method());

    let mut limits = Limits::default();
    limits.max_message = auth::MAX_PROOF_MESSAGE;
    let mut dialer = Dialer::builder().limits(limits).frames(Frames::Binary);
    if args.url.scheme() == "wss" {
        dialer = dialer.tls(tls_client(ca_file)?);
    }
    let mut dialer = dialer.build().map_err(|e| e.to_string())?;
    let channel = dialer
        .dial(
            Kind::WebSocket,
            &args.url,
            Duration::from_secs(args.dial_timeout_seconds),
        )
        .map_err(|failure| match failure {
            Failure::Certificate => "the remote certificate is not accepted".to_owned(),
            failure => format!("could not connect: {failure}"),
        })?;
    let proved = auth::prove_out(
        &method,
        &channel,
        Duration::from_secs(args.proof_timeout_seconds),
        method.method().record_length(args.max_line_bytes),
    );
    let established = match proved {
        Ok(established) => established,
        Err(Error::Proof(why)) => {
            channel.close();
            return Err(format!("the remote did not prove itself: {why}"));
        }
        Err(error) => {
            channel.close();
            return Err(format!("the proof did not finish: {error}"));
        }
    };
    // Only now does anything of the agent reach standard output.
    eprintln!("connected to {}", established.peer);
    let agent = Agent::spawn_with(&OwnStdio, OsStr::new("stdio"), &[], args.max_line_bytes)
        .map_err(|e| e.to_string())?;
    let peer = established.peer;
    let sealed = Sealed::new(&channel, established.session);
    let sealed = match &store {
        Some(store) => {
            let store = Arc::clone(store);
            sealed.with_check(move || store.is_accepted(&peer))
        }
        None => sealed,
    };
    let end = relay(&sealed, &agent);
    sealed.close();
    channel.close();
    let _ = io::stdout().flush();
    match end {
        LinkEnd::AgentEnded | LinkEnd::PeerClosed => Ok(()),
        LinkEnd::AgentStuck => Err("the caller stopped reading the agent's lines".to_owned()),
        LinkEnd::Failed(Failure::Permission) => {
            Err("the remote peer is no longer accepted".to_owned())
        }
        end => Err(format!("the link ended: {end:?}")),
    }
}

/// The TLS settings of a wss:// link: the in-band proof, not the certificate, decides who the
/// remote is, unless `ca_file` names roots that must vouch for it.
fn tls_client(ca_file: Option<&std::path::Path>) -> Result<Arc<rustls::ClientConfig>, String> {
    let trust = match ca_file {
        Some(file) => coqui_peer_tls::Trust::Roots(coqui_peer_tls::Roots::bundle_file(file)),
        None => coqui_peer_tls::Trust::AnyWithKeyProof,
    };
    let built = coqui_peer_tls::ClientBuilder::new()
        .server(trust)
        .build()
        .map_err(|error| error.to_string())?;
    Ok(Arc::new(built.config))
}
