// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs a program with a deadline, a value on its standard input and its standard output kept
//! in memory that is wiped when dropped.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

/// What a finished program left.
pub(crate) struct Finished {
    /// The exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    /// What it wrote to standard output.
    pub stdout: Zeroizing<Vec<u8>>,
    /// Whether it wrote anything to standard error. The text is never kept: it is the program's
    /// own words, and nothing here could tell whether they quote an argument.
    pub complained: bool,
}

/// Why a program did not finish.
pub(crate) enum Unfinished {
    /// It could not be started.
    Start(std::io::ErrorKind),
    /// It ran past the deadline and was killed.
    Timeout,
}

/// Runs `program` with `args`, `stdin` on its standard input.
pub(crate) fn run(
    program: &str,
    args: &[&str],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<Finished, Unfinished> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Unfinished::Start(error.kind()))?;
    let writer = stdin.map(|bytes| {
        let mut pipe = child.stdin.take();
        let bytes = Zeroizing::new(bytes.to_vec());
        thread::spawn(move || {
            if let Some(pipe) = pipe.as_mut() {
                let _ = pipe.write_all(&bytes);
            }
            // Dropping the pipe closes it: the program reads to the end.
        })
    });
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
        !bytes.is_empty()
    });
    let deadline = Instant::now() + timeout;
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
    // A program that ran out of time may have left a child holding its pipes: the readers are
    // not waited for then, and end by themselves.
    let Some(status) = status else {
        return Err(Unfinished::Timeout);
    };
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    Ok(Finished {
        code: status.code(),
        stdout: stdout.join().unwrap_or_default(),
        complained: stderr.join().unwrap_or(false),
    })
}
