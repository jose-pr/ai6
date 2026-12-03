//! The Station's terminal, as the process `coqui-acp-claude` starts Claude Code through.
//!
//! The terminal may be a pseudo-terminal, whose output carries controls, breaks long lines and
//! echoes what is written to it, so the output is read through [`JsonLines`] and the echo of each
//! request is dropped before the driver reads it.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ai6::directorates::q::terminal::{
    AgentTerminal, ExitInfo, JsonLines, READ_TIMED_OUT, STREAM_COLS, Spec, StreamLine, TerminalRun,
};
use ai6::guatiao::library::Object;
use ai6::guatiao::{FromValue, ToValue};
use ai6::station::limits::TerminalOutputLimits;
use coqui_acp_claude::harness::process::{Exit, Launch, Process, Spawn, Spawned};
use serde::de::IgnoredAny;

/// How long one read of the terminal waits before it looks at whether the Run was ended.
const POLL_MS: i64 = 200;

/// How many written lines are remembered to drop their echo.
const ECHOES: usize = 64;

/// What the reader thread and the Run share about the terminal.
#[derive(Default)]
pub(crate) struct Link {
    /// Whether the line read last was rebuilt from the terminal's rendering rather than read as
    /// written ([`StreamLine::Json::rebuilt`]); an approval acts on the exact text only.
    pub rebuilt: AtomicBool,
    /// The text of the JSON line read last, as the terminal wrote it, controls removed.
    pub last: Mutex<Vec<u8>>,
    /// Set once the Run ended the program on purpose.
    killed: AtomicBool,
    /// The program's terminal, once started.
    run: OnceLock<Arc<Object<dyn TerminalRun>>>,
}

impl Link {
    /// Ends the program and everything it started.
    pub fn kill(&self) {
        self.killed.store(true, Ordering::Release);
        if let Some(run) = self.run.get() {
            let _ = run.kill();
        }
    }
}

/// Starts Claude Code on the Station's terminal provider.
pub(crate) struct TerminalSpawn {
    pub terminal: Object<dyn AgentTerminal>,
    pub environment: std::collections::BTreeMap<String, String>,
    pub limits: TerminalOutputLimits,
    pub link: Arc<Link>,
}

impl Spawn for TerminalSpawn {
    fn spawn(&self, launch: &Launch) -> io::Result<Spawned> {
        let mut argv = vec![launch.program.to_string_lossy().into_owned()];
        argv.extend(
            launch
                .args
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned()),
        );
        let spec = Spec {
            argv,
            cwd: launch
                .cwd
                .as_ref()
                .map(|cwd| cwd.to_string_lossy().into_owned()),
            env: Some(self.environment.clone()),
            rows: 24,
            cols: STREAM_COLS,
        };
        let value = spec.to_value().map_err(io::Error::other)?;
        let run = Arc::new(
            self.terminal
                .spawn(&value)
                .map_err(|error| io::Error::other(error.to_string()))?,
        );
        let _ = self.link.run.set(Arc::clone(&run));
        let echoes = Arc::new(Mutex::new(EchoLines::default()));
        Ok(Spawned::new(
            Box::new(Input {
                run: Arc::clone(&run),
                echoes: Arc::clone(&echoes),
            }),
            Box::new(Output {
                run: Arc::clone(&run),
                lines: JsonLines::new(&self.limits),
                chunk: vec![0; 8192],
                pending: Vec::new(),
                at: 0,
                ended: false,
                link: Arc::clone(&self.link),
                echoes,
            }),
            None,
            Box::new(Program {
                run,
                link: Arc::clone(&self.link),
            }),
        ))
    }
}

/// The lines written to Claude Code that its terminal may echo back, as the text written.
#[derive(Default)]
struct EchoLines(VecDeque<Vec<u8>>);

impl EchoLines {
    /// Remembers a written line when it is JSON.
    fn remember(&mut self, data: &[u8]) {
        let line = data.trim_ascii_end();
        if serde_json::from_slice::<IgnoredAny>(line).is_err() {
            return;
        }
        if self.0.len() >= ECHOES {
            self.0.pop_front();
        }
        self.0.push_back(line.to_vec());
    }

    /// Whether `text` is the echo of a written line, which is then forgotten. The terminal echoes
    /// the bytes it was given, so the text is the one written.
    fn take(&mut self, text: &[u8]) -> bool {
        let text = text.trim_ascii_end();
        match self.0.iter().position(|echo| echo == text) {
            Some(at) => {
                self.0.remove(at);
                true
            }
            None => false,
        }
    }
}

type Echoes = Arc<Mutex<EchoLines>>;

/// Claude Code's standard input: what is written is also remembered, for the terminal's echo.
struct Input {
    run: Arc<Object<dyn TerminalRun>>,
    echoes: Echoes,
}

impl Write for Input {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if let Ok(mut echoes) = self.echoes.lock() {
            echoes.remember(data);
        }
        self.run
            .write(data)
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Claude Code's output as the lines it wrote: controls removed, a line the terminal broke
/// joined, the echo of what was written dropped.
struct Output {
    run: Arc<Object<dyn TerminalRun>>,
    lines: JsonLines,
    chunk: Vec<u8>,
    pending: Vec<u8>,
    at: usize,
    ended: bool,
    link: Arc<Link>,
    echoes: Echoes,
}

impl Output {
    /// Takes one line as the bytes the driver reads next; `false` for an echo, which is dropped.
    fn take(&mut self, line: StreamLine) -> bool {
        match line {
            StreamLine::Json { text, rebuilt, .. } => {
                if let Ok(mut echoes) = self.echoes.lock()
                    && echoes.take(&text)
                {
                    return false;
                }
                self.link.rebuilt.store(rebuilt, Ordering::Release);
                if let Ok(mut last) = self.link.last.lock() {
                    last.clone_from(&text);
                }
                self.pending = text;
            }
            StreamLine::Text(text) => self.pending = text.into_bytes(),
        }
        self.pending.push(b'\n');
        self.at = 0;
        true
    }
}

impl Read for Output {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.at < self.pending.len() {
                let count = buffer.len().min(self.pending.len() - self.at);
                buffer[..count].copy_from_slice(&self.pending[self.at..self.at + count]);
                self.at += count;
                return Ok(count);
            }
            if let Some(line) = self.lines.next_line() {
                self.take(line);
                continue;
            }
            if self.ended {
                match self.lines.finish() {
                    Some(line) => {
                        self.take(line);
                        continue;
                    }
                    None => return Ok(0),
                }
            }
            let count = self
                .run
                .read(&mut self.chunk, POLL_MS)
                .map_err(|error| io::Error::other(error.to_string()))?;
            if count == READ_TIMED_OUT {
                // A terminal may keep its output open for good once the program is ended.
                if self.link.killed.load(Ordering::Acquire) {
                    self.ended = true;
                }
                continue;
            }
            match usize::try_from(count) {
                Ok(0) => self.ended = true,
                Ok(count) => self.lines.push(&self.chunk[..count]),
                Err(_) => {
                    return Err(io::Error::other(
                        "the terminal returned an invalid read count",
                    ));
                }
            }
        }
    }
}

/// The program, as far as the driver needs it.
struct Program {
    run: Arc<Object<dyn TerminalRun>>,
    link: Arc<Link>,
}

impl Process for Program {
    fn kill(&self) -> io::Result<()> {
        self.link.killed.store(true, Ordering::Release);
        self.run
            .kill()
            .map_err(|error| io::Error::other(error.to_string()))
    }

    fn try_wait(&self) -> io::Result<Option<Exit>> {
        // A terminal that cannot say makes the driver stop asking.
        let status = self
            .run
            .exit_status(0)
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(ExitInfo::from_value(&status)
            .ok()
            .filter(|exit| !exit.running)
            .map(|exit| {
                Exit::new(
                    exit.code.map(|code| code as i32),
                    exit.signal.map(|signal| signal as i32),
                )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_line_is_dropped_once_when_the_terminal_echoes_it() {
        let mut echoes = EchoLines::default();
        echoes.remember(b"{\"type\":\"user\",\"message\":\"hi\"}\n");
        assert!(
            !echoes.take(b"{\"type\":\"system\"}"),
            "another line is no echo"
        );
        assert!(echoes.take(b"{\"type\":\"user\",\"message\":\"hi\"}"));
        assert!(
            !echoes.take(b"{\"type\":\"user\",\"message\":\"hi\"}"),
            "an echo is dropped once: the same line read again is Claude Code's own"
        );
    }

    #[test]
    fn only_json_is_remembered_and_only_so_many_lines() {
        let mut echoes = EchoLines::default();
        echoes.remember(b"not json\n");
        assert!(!echoes.take(b"not json"));
        for number in 0..=ECHOES {
            echoes.remember(format!("{{\"n\":{number}}}\n").as_bytes());
        }
        assert!(!echoes.take(b"{\"n\":0}"), "the oldest line was forgotten");
        assert!(echoes.take(format!("{{\"n\":{ECHOES}}}").as_bytes()));
    }

    /// A program on the real `pty` provider that echoes each line it reads, ended `\r\n` as a
    /// terminal that renders its input does, and then writes a line of its own.
    #[cfg(unix)]
    #[test]
    fn a_pty_program_that_echoes_a_written_line_has_the_echo_dropped() {
        use ai6::directorates::q::terminal::TerminalBridge;
        use ai6::station::limits::TerminalOutputLimits;
        use ai6::station::plugins::Plugins;
        use std::io::BufRead;

        const SCRIPT: &str = r#"n=0; while IFS= read -r line; do n=$((n+1)); printf '%s\r\n' "$line"; printf '{"own":%s}\n' "$n"; done"#;
        // The provider is loaded as a plugin from beside the test binary, as the Station does: two
        // providers cannot be linked into one binary.
        let beside = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned();
        let configs = std::collections::BTreeMap::from([(
            "pty".to_owned(),
            ai6::ChosenSettings::from_serde(&serde_json::json!({ "allow_root": true })).unwrap(),
        )]);
        let provider = Plugins::scan(&[beside])
            .with_provider_configs(configs)
            .terminal("pty", None)
            .expect("the pty terminal provider is built beside the test binary");
        let terminal = TerminalBridge::agent_terminal(provider);
        let link = Arc::new(Link::default());
        let spawn = TerminalSpawn {
            terminal,
            environment: Default::default(),
            limits: TerminalOutputLimits::default(),
            link: Arc::clone(&link),
        };
        let launch = Launch::new("/bin/sh").arg("-c").arg(SCRIPT);
        let spawned = spawn.spawn(&launch).expect("the pty starts the program");
        let Spawned {
            mut stdin,
            stdout,
            process,
            ..
        } = spawned;
        let done = Arc::new(AtomicBool::new(false));
        let watchdog = {
            let (done, link) = (Arc::clone(&done), Arc::clone(&link));
            std::thread::spawn(move || {
                for _ in 0..300 {
                    if done.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                link.kill();
            })
        };
        let mut stdout = io::BufReader::new(stdout);
        let written = [
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"a\nb \u001b é \"q\""}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"second"}}"#,
        ];
        for (number, line) in written.iter().enumerate() {
            stdin.write_all(format!("{line}\n").as_bytes()).unwrap();
            let mut read = String::new();
            stdout.read_line(&mut read).unwrap();
            assert_eq!(
                read.trim_end(),
                format!("{{\"own\":{}}}", number + 1),
                "the echo of {line} was dropped and only the program's own line read"
            );
        }
        done.store(true, Ordering::Release);
        let _ = process.kill();
        watchdog.join().unwrap();
    }
}
