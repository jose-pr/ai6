// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The QEMU guest agent protocol: one JSON object per line over a socket, one request at a time.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use agentic_host::guatiao::Status;
use agentic_host::guatiao::library::ProviderError;
use serde_json::{Value, json};

/// A byte stream with a timeout on each read and write.
trait Stream: Read + Write + Send {
    fn set_timeout(&self, timeout: Duration) -> std::io::Result<()>;
}

impl Stream for TcpStream {
    fn set_timeout(&self, timeout: Duration) -> std::io::Result<()> {
        self.set_read_timeout(Some(timeout))?;
        self.set_write_timeout(Some(timeout))
    }
}

#[cfg(unix)]
impl Stream for std::os::unix::net::UnixStream {
    fn set_timeout(&self, timeout: Duration) -> std::io::Result<()> {
        self.set_read_timeout(Some(timeout))?;
        self.set_write_timeout(Some(timeout))
    }
}

/// Where the guest agent listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Endpoint {
    Tcp(String),
    #[cfg_attr(
        not(unix),
        allow(dead_code, reason = "a Unix socket needs a Unix host")
    )]
    Unix(String),
}

/// What went wrong in one exchange.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The connection failed, timed out, or the agent said something unreadable.
    Link(String),
    /// The agent answered with an error: its class and description.
    Agent(String),
}

impl Failure {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Link(why) | Self::Agent(why) => why,
        }
    }
}

struct Connection {
    stream: Box<dyn Stream>,
    /// Bytes read past the end of the last line.
    pending: Vec<u8>,
}

/// One guest agent, reached on demand and again after a failure.
pub(crate) struct Agent {
    endpoint: Endpoint,
    timeout: Duration,
    max_reply: usize,
    connection: Mutex<Option<Connection>>,
    next_id: AtomicU64,
}

impl Agent {
    pub(crate) fn new(endpoint: Endpoint, timeout: Duration, max_reply: usize) -> Self {
        Self {
            endpoint,
            timeout,
            max_reply,
            connection: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    /// The agent's address or socket path, for messages.
    pub(crate) fn place(&self) -> &str {
        match &self.endpoint {
            Endpoint::Tcp(address) => address,
            Endpoint::Unix(path) => path,
        }
    }

    /// Sends `command` and answers its `return` value. Calls are serialized: the agent answers one at a time.
    pub(crate) fn call(&self, command: &str, arguments: &Value) -> Result<Value, Failure> {
        let mut slot = self
            .connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(self.connect()?);
        }
        let connection = slot.as_mut().expect("connected above");
        let outcome = self.exchange(connection, command, arguments);
        if let Err(Failure::Link(_)) = &outcome {
            // The next call starts a new connection and synchronizes again.
            *slot = None;
        }
        outcome
    }

    fn connect(&self) -> Result<Connection, Failure> {
        let place = self.place().to_owned();
        let stream: Box<dyn Stream> = match &self.endpoint {
            Endpoint::Tcp(address) => Box::new(
                TcpStream::connect(address)
                    .map_err(|error| Failure::Link(format!("{place}: {error}")))?,
            ),
            #[cfg(unix)]
            Endpoint::Unix(path) => Box::new(
                std::os::unix::net::UnixStream::connect(path)
                    .map_err(|error| Failure::Link(format!("{place}: {error}")))?,
            ),
            #[cfg(not(unix))]
            Endpoint::Unix(path) => {
                return Err(Failure::Link(format!(
                    "{path}: a Unix socket needs a Unix host"
                )));
            }
        };
        stream
            .set_timeout(self.timeout)
            .map_err(|error| Failure::Link(format!("{place}: {error}")))?;
        let mut connection = Connection {
            stream,
            pending: Vec::new(),
        };
        // The agent may hold the tail of an earlier request: 0xFF makes it discard that, and a sync with a fresh ID
        // tells our reply from any left over (the agent also answers the 0xFF itself with a parse error, and an
        // answer of an earlier call may arrive first: both are skipped until the sync's own).
        let id =
            self.next_id.fetch_add(1, Ordering::Relaxed) ^ (u64::from(std::process::id()) << 20);
        let mut bytes = vec![0xFF];
        bytes.extend_from_slice(
            json!({ "execute": "guest-sync-delimited", "arguments": { "id": id } })
                .to_string()
                .as_bytes(),
        );
        bytes.push(b'\n');
        connection
            .stream
            .write_all(&bytes)
            .map_err(|error| Failure::Link(format!("{place}: {error}")))?;
        loop {
            let message = self.read_message(&mut connection).map_err(|failure| {
                Failure::Link(format!(
                    "{place}: the guest agent did not answer a sync: {}",
                    failure.text()
                ))
            })?;
            if message.get("return").and_then(Value::as_u64) == Some(id) {
                return Ok(connection);
            }
        }
    }

    fn exchange(
        &self,
        connection: &mut Connection,
        command: &str,
        arguments: &Value,
    ) -> Result<Value, Failure> {
        let mut line = json!({ "execute": command, "arguments": arguments }).to_string();
        line.push('\n');
        connection
            .stream
            .write_all(line.as_bytes())
            .map_err(|error| Failure::Link(format!("{}: {error}", self.place())))?;
        let message = self.read_message(connection)?;
        if let Some(value) = message.get("return") {
            return Ok(value.clone());
        }
        let error = message.get("error");
        let class = error
            .and_then(|error| error.get("class"))
            .and_then(Value::as_str)
            .unwrap_or("Error");
        let why = error
            .and_then(|error| error.get("desc"))
            .and_then(Value::as_str)
            .unwrap_or("the agent reported an error");
        Err(Failure::Agent(format!("{class}: {why}")))
    }

    /// The next message of the agent that is a reply (`return` or `error`); events and empty lines are skipped.
    fn read_message(&self, connection: &mut Connection) -> Result<Value, Failure> {
        loop {
            let line = self.read_line(connection)?;
            // A delimited reply starts with 0xFF bytes, which are not UTF-8.
            let start = line
                .iter()
                .position(|&byte| byte != 0xFF)
                .unwrap_or(line.len());
            let text = String::from_utf8_lossy(&line[start..]);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let Ok(message) = serde_json::from_str::<Value>(text) else {
                continue;
            };
            if message.get("return").is_some() || message.get("error").is_some() {
                return Ok(message);
            }
        }
    }

    /// One line, at most `max_reply` bytes long.
    fn read_line(&self, connection: &mut Connection) -> Result<Vec<u8>, Failure> {
        let mut chunk = [0_u8; 16 * 1024];
        loop {
            if let Some(end) = connection.pending.iter().position(|&byte| byte == b'\n') {
                let mut line: Vec<u8> = connection.pending.drain(..=end).collect();
                line.pop();
                return Ok(line);
            }
            if connection.pending.len() > self.max_reply {
                return Err(Failure::Link(format!(
                    "a reply is longer than max_reply ({} bytes)",
                    self.max_reply
                )));
            }
            let count = connection
                .stream
                .read(&mut chunk)
                .map_err(|error| Failure::Link(format!("{}: {error}", self.place())))?;
            if count == 0 {
                return Err(Failure::Link("the agent closed the connection".to_owned()));
            }
            connection.pending.extend_from_slice(&chunk[..count]);
        }
    }
}

/// A failure as a provider refusal: an unreachable agent is `GONE`, an agent's own error is `INTERNAL`.
pub(crate) fn refusal(failure: &Failure) -> ProviderError {
    match failure {
        Failure::Link(why) => agentic_host::unavailable(why),
        Failure::Agent(why) => {
            ProviderError::new(Status::GUATIAO_ERR_INTERNAL, &format!("io: {why}"))
        }
    }
}
