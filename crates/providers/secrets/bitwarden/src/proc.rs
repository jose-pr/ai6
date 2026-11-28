// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs `bw` with a deadline: credentials go in its environment, and what it writes is kept in
//! memory that is wiped when dropped.

use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::{Call, Outcome, RunError, Runner};

/// The variables `bw` reads a credential from. An inherited one is removed before a call sets
/// its own, so a call never runs on a credential it was not given.
const CREDENTIAL_VARIABLES: [&str; 4] = [
    "BW_SESSION",
    "BW_PASSWORD",
    "BW_CLIENTID",
    "BW_CLIENTSECRET",
];

/// The real `bw` program.
#[derive(Debug)]
pub(crate) struct Cli {
    pub program: String,
    pub timeout: Duration,
}

impl Runner for Cli {
    fn run(&self, call: &Call) -> Result<Outcome, RunError> {
        let mut command = Command::new(&self.program);
        command
            .args(&call.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in CREDENTIAL_VARIABLES {
            command.env_remove(name);
        }
        for (name, value) in &call.env {
            command.env(name, value.as_str());
        }
        let mut child = command.spawn().map_err(|error| {
            RunError(format!(
                "{} could not be started ({}); is the Bitwarden CLI installed?",
                self.program,
                error.kind()
            ))
        })?;
        let mut out = child.stdout.take();
        let mut err = child.stderr.take();
        let stdout = thread::spawn(move || {
            let mut bytes = Zeroizing::new(Vec::new());
            if let Some(out) = out.as_mut() {
                let _ = out.read_to_end(&mut bytes);
            }
            bytes
        });
        let stderr = thread::spawn(move || {
            let mut bytes = Zeroizing::new(Vec::new());
            if let Some(err) = err.as_mut() {
                let _ = err.read_to_end(&mut bytes);
            }
            bytes
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        // A program that ran out of time may have left a child holding its pipes: the readers
        // are not waited for then, and end by themselves.
        let Some(status) = status else {
            return Err(RunError(format!(
                "{} did not answer within {} seconds",
                self.program,
                self.timeout.as_secs()
            )));
        };
        Ok(Outcome {
            ok: status.success(),
            stdout: stdout.join().unwrap_or_default(),
            stderr: stderr.join().unwrap_or_default(),
        })
    }
}
