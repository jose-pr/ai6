//! `ai6ctl stations pair`: enroll and pair peer Stations through Universal Exports.
//!
//! Each verb hits `/v1/user/stations/pairing/*`, targeting `--station` or the active Headquarters
//! Station when omitted, and needs `station.enroll` on `station:<id>`.

use ai6::wire::pairing::{ApproveBody, DeviceBody, InviteBody, SubmitBody};
use ai6::{PairingDevice, PairingInvitation, PairingShownPin, PairingStatus};
use clap::Subcommand;
use reqwest::{Client, Method, Url};

use crate::access::{exchange_typed_or, exchange_unit, url};
use crate::plain;

#[derive(Debug, Subcommand)]
pub(crate) enum StationsCommand {
    /// Remove a Station's enrolled link key (needs config.manage on the Station): its links end
    /// within the gateways' recheck, and it enrols again by its next request.
    Unlink {
        /// The Station whose link key is removed.
        station: String,
    },
    /// Pair peer Stations through Universal Exports (needs station.enroll on the target Station).
    Pair {
        /// Target Station ID (Headquarters when omitted).
        #[arg(long, global = true)]
        station: Option<String>,
        #[command(subcommand)]
        command: PairCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum PairCommand {
    /// Mint an invitation secret and `ai6-join:` link on the Station.
    Invite {
        /// How many times the invitation may be used.
        #[arg(long, default_value_t = 1)]
        uses: u32,
        /// How long the invitation remains valid (e.g. 90, 30m, 1h, 7d).
        #[arg(long, default_value = "1h")]
        valid_for: String,
        /// Note stored with the invitation record on the Station.
        #[arg(long)]
        label: Option<String>,
        /// Optional peer address placed after `@` in the generated link.
        #[arg(long)]
        address: Option<String>,
    },
    /// Show a pairing PIN on the Station, or withdraw the current one with `--clear`.
    Pin {
        /// Withdraw the currently shown PIN instead of minting a new one.
        #[arg(long)]
        clear: bool,
    },
    /// Show non-secret pairing status and waiting PIN slots, or inspect a device-flow CODE.
    Pending {
        /// Device-flow code to inspect (`id`, `source` and untrusted claimed `label`).
        code: Option<String>,
    },
    /// Submit a PIN shown by a joining Station (read from a hidden prompt or standard input).
    Submit {
        /// Waiting PIN slot number when multiple slots are open.
        #[arg(long)]
        slot: Option<u8>,
    },
    /// Approve a waiting device-flow joiner by its user code and inspected peer id.
    Approve {
        /// User code shown by the joining Station.
        code: String,
        /// Peer id returned when inspecting `CODE` (`pending CODE`).
        #[arg(long, value_name = "PEER_ID")]
        peer_id: String,
    },
    /// Deny a waiting device-flow joiner by its user code.
    Deny {
        /// User code shown by the joining Station.
        code: String,
    },
}

/// `ai6ctl stations unlink STATION`: removes the Station's enrolled link key.
pub(crate) async fn run_unlink(
    client: &Client,
    server: &Url,
    token: &str,
    station: &str,
) -> Result<(), String> {
    let target = url(server, &["stations", station, "link"])?;
    exchange_unit(client, token, Method::DELETE, target, None::<&()>).await?;
    println!("removed the link key of Station {}", plain(station));
    Ok(())
}

fn pairing_url(server: &Url, tail: &[&str], station: Option<&str>) -> Result<Url, String> {
    let mut segments = vec!["stations", "pairing"];
    segments.extend_from_slice(tail);
    let mut target = url(server, &segments)?;
    if let Some(station) = station {
        target.query_pairs_mut().append_pair("station", station);
    }
    Ok(target)
}

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

fn device_lines(device: &PairingDevice) -> String {
    format!(
        "  Station  {}\n  Station record  {}\n  from     {}\n  label    {:?} (the joiner's own claim: it proves nothing)\n",
        plain(&device.id),
        plain(&device.station_id),
        plain(device.source.as_deref().unwrap_or("an address not shown")),
        plain(&device.label),
    )
}

#[cfg(unix)]
struct EchoGuard(bool);

#[cfg(unix)]
impl EchoGuard {
    fn suppress() -> Self {
        let suppressed = std::process::Command::new("stty")
            .arg("-echo")
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        Self(suppressed)
    }
}

#[cfg(unix)]
impl Drop for EchoGuard {
    fn drop(&mut self) {
        if self.0 {
            let _ = std::process::Command::new("stty")
                .arg("echo")
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

fn read_pin_from_stdin() -> Result<String, String> {
    use std::io::{BufRead as _, IsTerminal as _, Write as _};
    let stdin = std::io::stdin();
    let mut line = String::new();
    if stdin.is_terminal() {
        eprint!("PIN: ");
        let _ = std::io::stderr().flush();
        #[cfg(unix)]
        let _echo = EchoGuard::suppress();
        stdin
            .lock()
            .read_line(&mut line)
            .map_err(|_| "could not read PIN from standard input".to_owned())?;
        eprintln!();
    } else {
        stdin
            .lock()
            .read_line(&mut line)
            .map_err(|_| "could not read PIN from standard input".to_owned())?;
    }
    let pin = line.trim().to_owned();
    if pin.is_empty() {
        return Err("PIN cannot be empty".to_owned());
    }
    Ok(pin)
}

const UNEXPECTED: &str = "Universal Exports returned an unexpected pairing answer";

async fn answer<T: serde::de::DeserializeOwned>(
    (client, token): (&Client, &str),
    (method, target): (Method, Url),
    body: Option<&impl serde::Serialize>,
) -> Result<T, String> {
    exchange_typed_or(client, token, (method, target, None), body, UNEXPECTED).await
}

pub(crate) async fn run_pair(
    client: &Client,
    server: &Url,
    token: &str,
    station: Option<String>,
    command: PairCommand,
) -> Result<(), String> {
    let station_ref = station.as_deref();
    let with = (client, token);
    match command {
        PairCommand::Invite {
            uses,
            valid_for,
            label,
            address,
        } => {
            ai6::parse_pairing_duration(&valid_for)?;
            if uses == 0 {
                return Err("--uses must be at least 1".to_owned());
            }
            let target = pairing_url(server, &["invite"], station_ref)?;
            let body = InviteBody {
                station_id: station.clone(),
                uses: Some(uses),
                valid_for: Some(valid_for),
                label,
                address,
            };
            let answer: PairingInvitation =
                answer(with, (Method::POST, target), Some(&body)).await?;
            println!(
                "Station {}: invitation {} for {} use(s), good for {}.\n\
                 Hand this link to the joining Station's operator by a channel only they can read; \
                 whoever holds it before it is used up or expires can join:\n{}\n\
                 There: ai6 peer join LINK",
                plain(&answer.station_id),
                plain(&answer.id),
                answer.uses,
                plain(&answer.valid_for),
                plain(&answer.link),
            );
        }
        PairCommand::Pin { clear: true } => {
            let target = pairing_url(server, &["pin"], station_ref)?;
            exchange_unit(client, token, Method::DELETE, target, None::<&()>).await?;
            println!("The shown PIN is withdrawn.");
        }
        PairCommand::Pin { clear: false } => {
            let target = pairing_url(server, &["pin"], station_ref)?;
            let answer: PairingShownPin = answer(with, (Method::POST, target), None::<&()>).await?;
            println!(
                "Station {}: PIN {} ({} tries). Type it at the joining Station: \
                 ai6 peer join --pin PIN ADDRESS",
                plain(&answer.station_id),
                plain(&answer.pin),
                answer.pin_attempts,
            );
        }
        PairCommand::Pending { code: Some(code) } => {
            let target = pairing_url(server, &["devices", "inspect"], station_ref)?;
            let body = DeviceBody {
                station_id: None,
                code,
            };
            let device: PairingDevice = answer(with, (Method::POST, target), Some(&body)).await?;
            println!(
                "A Station waits with that code:\n{}Use ai6ctl stations pair approve CODE --peer-id ID or deny CODE.",
                device_lines(&device),
            );
        }
        PairCommand::Pending { code: None } => {
            let target = pairing_url(server, &[], station_ref)?;
            let status: PairingStatus = answer(with, (Method::GET, target), None::<&()>).await?;
            if !status.listening {
                println!(
                    "Station {} has no peer listener active (set [station.peers] listen).",
                    plain(&status.station_id)
                );
                return Ok(());
            }
            println!(
                "Station {} ({}) pairs by: invitation {}, device flow {}, PIN {}{}.",
                plain(&status.station_id),
                plain(status.peer_id.as_deref().unwrap_or("?")),
                on_off(status.options.invitation),
                on_off(status.options.device),
                on_off(status.options.pin),
                status
                    .listen
                    .as_deref()
                    .map_or_else(String::new, |addr| format!(
                        ", listening on {}",
                        plain(addr)
                    )),
            );
            if let Some(pin) = &status.pin {
                println!("A PIN is currently active (expires at {:.0}).", pin.expires);
            }
            for slot in &status.slots {
                println!(
                    "PIN slot {}: Station {}{}",
                    slot.slot,
                    plain(&slot.id),
                    slot.source
                        .as_deref()
                        .map_or_else(String::new, |src| format!(" from {}", plain(src))),
                );
            }
            for weakened in &status.peers_weakened {
                println!("  weakened: {}", plain(weakened));
            }
        }
        PairCommand::Submit { slot } => {
            let pin = read_pin_from_stdin()?;
            let target = pairing_url(server, &["submit"], station_ref)?;
            let body = SubmitBody {
                station_id: station.clone(),
                slot,
                pin,
            };
            exchange_unit(client, token, Method::POST, target, Some(&body)).await?;
            println!("PIN accepted for waiting slot.");
        }
        PairCommand::Approve { code, peer_id } => {
            let target = pairing_url(server, &["devices", "approve"], station_ref)?;
            let body = ApproveBody {
                station_id: None,
                code,
                expected_peer_id: peer_id,
            };
            let device: PairingDevice = answer(with, (Method::POST, target), Some(&body)).await?;
            print!("Approved:\n{}", device_lines(&device));
        }
        PairCommand::Deny { code } => {
            let target = pairing_url(server, &["devices", "deny"], station_ref)?;
            let body = DeviceBody {
                station_id: None,
                code,
            };
            let device: PairingDevice = answer(with, (Method::POST, target), Some(&body)).await?;
            print!("Denied:\n{}", device_lines(&device));
        }
    }
    Ok(())
}
