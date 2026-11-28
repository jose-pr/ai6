// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A short program run to its end, for the questions a provider asks its client (is the device there, which
//! architecture is it).

use std::time::{Duration, Instant};

use agentic_host::exec::{STDERR, STDOUT};
use agentic_host::guatiao::library::ProviderError;
use agentic_host::{Process, model::TerminalExit};

/// What a program printed and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Captured {
    /// Standard output, up to the bound.
    pub stdout: Vec<u8>,
    /// Standard error, up to the bound.
    pub stderr: Vec<u8>,
    /// How it ended; `None` when the deadline came first and the program was ended.
    pub exit: Option<TerminalExit>,
    /// Output past the bound was read and dropped.
    pub truncated: bool,
}

impl Captured {
    /// Whether the program ended with code 0.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.exit.as_ref().is_some_and(|exit| exit.code == Some(0))
    }

    /// Standard output as text, trimmed.
    #[must_use]
    pub fn out_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_owned()
    }

    /// Standard error as text, trimmed.
    #[must_use]
    pub fn err_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_owned()
    }
}

/// Reads both streams of `process` to their ends and collects its exit, within `timeout` (`None`: no limit). Output
/// past `max_output` bytes per stream is read and dropped. A program still running at the deadline is ended.
///
/// # Errors
///
/// What the process answers when a read or the ending fails.
pub fn capture(
    process: &dyn Process,
    timeout: Option<Duration>,
    max_output: usize,
) -> Result<Captured, ProviderError> {
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    let mut captured = Captured::default();
    let mut ended = [false, false];
    let mut buffer = vec![0_u8; 16 * 1024];
    while !(ended[0] && ended[1]) {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            process.kill()?;
            return Ok(captured);
        }
        for (at, stream) in [STDOUT, STDERR].into_iter().enumerate() {
            if ended[at] {
                continue;
            }
            let wait = if at == 0 { 20 } else { 0 };
            let read = process.read(stream, &mut buffer, wait)?;
            let Ok(count) = usize::try_from(read) else {
                ended[at] = true;
                continue;
            };
            let sink = if at == 0 {
                &mut captured.stdout
            } else {
                &mut captured.stderr
            };
            let room = max_output.saturating_sub(sink.len()).min(count);
            sink.extend_from_slice(&buffer[..room]);
            captured.truncated |= room < count;
        }
    }
    let left = deadline.map_or(Duration::from_secs(60), |deadline| {
        deadline.saturating_duration_since(Instant::now())
    });
    captured.exit = process.wait(u64::try_from(left.as_millis()).unwrap_or(u64::MAX))?;
    if captured.exit.is_none() {
        process.kill()?;
    }
    Ok(captured)
}
