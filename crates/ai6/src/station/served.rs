//! An ACP agent whose file and shell work is served from a Theater.
//!
//! A generic ACP agent (the `acp` handler) runs on the Station, and the Station is its client.
//! An agent asks its client for `fs/*` and `terminal/*` when the client says it has them; the
//! Station says so only through a [`Link`], which answers those calls from the Theater's
//! environment (every call put to the Run's policy) and leaves the agent's connection
//! otherwise as it is. [`ServedTerminal`] puts the link between the Station and the agent's
//! process, where the agent's lines pass.
//!
//! The Station cannot tell an agent that uses these calls from one that does its file and
//! shell work itself, so the handler starts such a Run only when its Agent says it uses
//! them, and a name in [`own_work`] is refused whatever its record says.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use coqui_acp_env::{EnvLayer, Link};
use coqui_transport::{Channel, Failure};
use guatiao::Status;
use guatiao::Value;
use guatiao::library::{Object, ProviderError};

use crate::directorates::q::terminal::{AgentTerminal, READ_TIMED_OUT, TerminalRun};

pub use crate::directorates::section_00::acp::THEATER_SERVED_ENV as SERVED_ENV;

/// How long the pump waits for the client's next message before looking at the agent's lines.
const TICK: Duration = Duration::from_millis(10);

/// How long the agent's reader waits for output before it looks at whether the Run ended.
const READ_WAIT_MS: i64 = 200;

/// The name for people of an agent that does its own file and shell work, found from the name
/// it gives itself in `initialize` (`agentInfo.name`): AI6's own harnesses, which have handlers
/// that turn their tools to a Theater, started here as a program the Station cannot do that for.
#[must_use]
pub fn own_work(name: &str) -> Option<String> {
    const HARNESSES: [(&str, &str); 4] = [
        ("claude", "Claude Code"),
        ("codex", "Codex"),
        ("gemini", "Gemini CLI"),
        ("antigravity", "Antigravity CLI"),
    ];
    let lower = name.to_lowercase();
    HARNESSES
        .iter()
        .find(|(word, _)| lower.contains(word))
        .map(|(_, title)| (*title).to_owned())
}

/// The client's end of the link, as a [`Channel`]: what the agent says that the link does not
/// answer waits here for the handler to read, and what the handler writes waits for the pump.
#[derive(Default)]
struct Port {
    state: Mutex<PortState>,
    wake: Condvar,
    closed: AtomicBool,
}

#[derive(Default)]
struct PortState {
    /// Messages for the client (the handler), in order.
    to_client: VecDeque<Vec<u8>>,
    /// Messages from the client, in order.
    from_client: VecDeque<Vec<u8>>,
}

impl Port {
    fn lock(&self) -> std::sync::MutexGuard<'_, PortState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// What the client wrote, waiting at most `timeout` (for ever when none).
    fn client_wrote(&self, timeout: Option<Duration>) -> Result<Option<Vec<u8>>, Failure> {
        let until = timeout.map(|timeout| Instant::now() + timeout);
        let mut state = self.lock();
        loop {
            if let Some(message) = state.from_client.pop_front() {
                return Ok(Some(message));
            }
            if self.is_closed() {
                return Ok(None);
            }
            state = match until {
                None => self
                    .wake
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                Some(until) => {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(Failure::Timeout);
                    }
                    self.wake
                        .wait_timeout(state, left)
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .0
                }
            };
        }
    }

    /// The next message for the client, waiting at most `wait`; `None` once the port is closed and drained.
    fn for_client(&self, wait: Duration) -> Result<Option<Vec<u8>>, Failure> {
        let until = Instant::now() + wait;
        let mut state = self.lock();
        loop {
            if let Some(message) = state.to_client.pop_front() {
                return Ok(Some(message));
            }
            if self.is_closed() {
                return Ok(None);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Failure::Timeout);
            }
            state = self
                .wake
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    fn write_from_client(&self, message: Vec<u8>) {
        self.lock().from_client.push_back(message);
        self.wake.notify_all();
    }
}

impl Channel for Port {
    fn send(&self, message: &[u8]) -> Result<(), Failure> {
        if self.is_closed() {
            return Err(Failure::Cancelled);
        }
        self.lock().to_client.push_back(message.to_vec());
        self.wake.notify_all();
        Ok(())
    }

    fn receive(&self, timeout: Option<Duration>) -> Result<Option<Vec<u8>>, Failure> {
        self.client_wrote(timeout)
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.wake.notify_all();
    }
}

/// An agent's process as the handler reads it, with `link` between: the handler's lines go through
/// the link to the agent, and the agent's lines through it to the handler.
struct ServedRun {
    process: Arc<Object<dyn TerminalRun>>,
    port: Arc<Port>,
    /// What the handler wrote of a line that is not whole yet.
    partial: Mutex<Vec<u8>>,
    /// What of a message for the handler a read did not take.
    unread: Mutex<Vec<u8>>,
}

impl ServedRun {
    fn start(process: Object<dyn TerminalRun>, link: Arc<Link>) -> Self {
        let process = Arc::new(process);
        let port = Arc::new(Port::default());
        let (lines, heard) = channel();
        let reader = process.clone();
        let reading = port.clone();
        std::thread::spawn(move || read_lines(&reader, &reading, &lines));
        let (writer, pumped) = (process.clone(), port.clone());
        std::thread::spawn(move || pump(&writer, &pumped, &link, &heard));
        Self {
            process,
            port,
            partial: Mutex::new(Vec::new()),
            unread: Mutex::new(Vec::new()),
        }
    }
}

impl Drop for ServedRun {
    fn drop(&mut self) {
        self.port.close();
    }
}

/// The agent's output as lines, to the pump; ends when the agent's output does.
fn read_lines(
    process: &Object<dyn TerminalRun>,
    port: &Port,
    lines: &std::sync::mpsc::Sender<Vec<u8>>,
) {
    let mut buffer = [0_u8; 8192];
    let mut held: Vec<u8> = Vec::new();
    while !port.is_closed() {
        match process.read(&mut buffer, READ_WAIT_MS) {
            Ok(READ_TIMED_OUT) => {}
            Ok(count) => {
                let Ok(count) = usize::try_from(count).map(|count| count.min(buffer.len())) else {
                    break;
                };
                if count == 0 {
                    break;
                }
                held.extend_from_slice(&buffer[..count]);
                while let Some(end) = held.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = held.drain(..=end).take(end).collect();
                    if lines.send(line).is_err() {
                        return;
                    }
                }
            }
            Err(_) => break,
        }
    }
    if !held.is_empty() {
        let _ = lines.send(held);
    }
}

/// Moves lines between the agent and the client through the link until either ends.
fn pump(
    process: &Object<dyn TerminalRun>,
    port: &Port,
    link: &Arc<Link>,
    heard: &Receiver<Vec<u8>>,
) {
    let layer = EnvLayer::new(port, Some(link));
    'run: loop {
        loop {
            match heard.try_recv() {
                Ok(line) => {
                    // What the link serves is answered to the agent; the rest goes to the client.
                    if layer.send(&line).is_err() {
                        break 'run;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'run,
            }
        }
        match layer.receive(Some(TICK)) {
            Ok(Some(mut message)) => {
                message.push(b'\n');
                if process.write(&message).is_err() {
                    break;
                }
            }
            Err(Failure::Timeout) => {}
            Ok(None) | Err(_) => break,
        }
    }
    port.close();
}

impl TerminalRun for ServedRun {
    fn pid(&self) -> i64 {
        self.process.pid()
    }

    fn read(&self, dst: &mut [u8], timeout_ms: i64) -> Result<i64, ProviderError> {
        let mut unread = self
            .unread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if unread.is_empty() {
            let wait = Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0));
            match self.port.for_client(wait) {
                Ok(Some(mut message)) => {
                    message.push(b'\n');
                    *unread = message;
                }
                Ok(None) => return Ok(0),
                Err(_) => return Ok(READ_TIMED_OUT),
            }
        }
        let count = unread.len().min(dst.len());
        dst[..count].copy_from_slice(&unread[..count]);
        unread.drain(..count);
        Ok(i64::try_from(count).unwrap_or(0))
    }

    fn write(&self, data: &[u8]) -> Result<(), ProviderError> {
        if self.port.is_closed() {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_INTERNAL,
                "the agent's connection is closed",
            ));
        }
        let mut partial = self
            .partial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        partial.extend_from_slice(data);
        while let Some(end) = partial.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = partial.drain(..=end).take(end).collect();
            self.port.write_from_client(line);
        }
        Ok(())
    }

    fn resize(&self, rows: i64, cols: i64) -> Result<(), ProviderError> {
        self.process.resize(rows, cols)
    }

    fn kill(&self) -> Result<(), ProviderError> {
        self.port.close();
        self.process.kill()
    }

    fn exit_status(&self, timeout_ms: i64) -> Result<Value, ProviderError> {
        self.process.exit_status(timeout_ms)
    }
}

/// A terminal whose one agent process speaks through a [`Link`].
pub struct ServedTerminal {
    inner: Object<dyn AgentTerminal>,
    /// Taken by the one process this terminal starts: a link serves one connection.
    link: Mutex<Option<Arc<Link>>>,
}

impl ServedTerminal {
    /// `inner`, with the agent it starts served by `link`.
    #[must_use]
    pub fn wrap(inner: Object<dyn AgentTerminal>, link: Arc<Link>) -> Object<dyn AgentTerminal> {
        Self {
            inner,
            link: Mutex::new(Some(link)),
        }
        .into_object()
    }
}

impl AgentTerminal for ServedTerminal {
    fn spawn(&self, spec: &Value) -> Result<Object<dyn TerminalRun>, ProviderError> {
        let link = self
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .ok_or_else(|| {
                ProviderError::new(
                    Status::GUATIAO_ERR_UNSUPPORTED,
                    "a Theater's link serves one agent, and this Run already started it",
                )
            })?;
        let process = self.inner.spawn(spec)?;
        Ok(ServedRun::start(process, link).into_object())
    }

    fn spawn_private(&self, spec: &Value) -> Result<Object<dyn TerminalRun>, ProviderError> {
        self.inner.spawn_private(spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_harnesses_with_handlers_of_their_own_are_known_by_name() {
        assert_eq!(own_work("claude-code").as_deref(), Some("Claude Code"));
        assert_eq!(own_work("Codex CLI").as_deref(), Some("Codex"));
        assert_eq!(own_work("grok"), None);
    }
}
