//! A stand-in for the `claude` and `codex` programs that the provider's tests run.
//!
//! `login --with-api-key` reads the key from standard input and keeps it in `auth.json` of `CODEX_HOME`, as Codex does;
//! a key that starts with `refused` is refused. Every other invocation (Codex's app server, Claude Code's stream) ends
//! at once with status 1, which the provider answers as a models listing it could not make. Each invocation appends its
//! arguments and the names (never the values) of its environment to the file `FAKE_HARNESS_LOG` names, or else to
//! `fake-harness.log` in `CODEX_HOME`, when either is set.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let log_path = std::env::var_os("FAKE_HARNESS_LOG")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("CODEX_HOME").map(|home| PathBuf::from(home).join("fake-harness.log"))
        });
    if let Some(path) = log_path
        && let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let names: Vec<String> = std::env::vars_os()
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        let _ = writeln!(log, "args={arguments:?} env_names={names:?}");
    }
    if arguments != ["login", "--with-api-key"] {
        eprintln!("this stand-in runs no session");
        return ExitCode::from(1);
    }
    let Some(home) = std::env::var_os("CODEX_HOME").map(PathBuf::from) else {
        eprintln!("no home");
        return ExitCode::from(1);
    };
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return ExitCode::from(1);
    }
    let key = input.trim();
    if key.is_empty() || key.starts_with("refused") {
        eprintln!("Error: the key was not accepted");
        return ExitCode::from(1);
    }
    let stored = format!("{{\"OPENAI_API_KEY\":\"{key}\"}}");
    if std::fs::write(home.join("auth.json"), stored).is_err() {
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
