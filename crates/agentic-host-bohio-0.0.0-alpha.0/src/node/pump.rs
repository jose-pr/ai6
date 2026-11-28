// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The thread that reads a program's or terminal's frames off the link into bounded queues a caller reads with a wait.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use agentic_host::guatiao::library::ProviderError;
use agentic_host::model::{Delivery, TerminalExit};
use bohio_client::Error;
use bohio_proto::signal::Signalled;

use crate::node::error::provider_error;

/// How long the pump waits for a frame before it looks at whether it was asked to stop, and a full queue before it
/// looks again.
const LOOK: Duration = Duration::from_millis(50);

/// One frame of the node's stream, whichever kind of stream it is.
pub(crate) enum Frame {
    /// Output of stream 0 (standard output, or the terminal) or 1 (standard error).
    Output(usize, Vec<u8>),
    Signalled(Signalled),
    Exit(TerminalExit),
}

/// Where a pump gets its frames.
pub(crate) trait Source: Send + 'static {
    /// The next frame within `wait`: `Ok(None)` when nothing came, `Err(None)` when the stream ended in order.
    fn next(&mut self, wait: Duration) -> Result<Option<Frame>, Option<Error>>;
}

#[derive(Default)]
struct Queue {
    chunks: VecDeque<(Vec<u8>, usize)>,
}

impl Queue {
    fn read(&mut self, dst: &mut [u8]) -> usize {
        let mut given = 0;
        while given < dst.len() {
            let Some((bytes, at)) = self.chunks.front_mut() else {
                break;
            };
            let take = (bytes.len() - *at).min(dst.len() - given);
            dst[given..given + take].copy_from_slice(&bytes[*at..*at + take]);
            *at += take;
            given += take;
            if *at == bytes.len() {
                self.chunks.pop_front();
            }
        }
        given
    }
}

#[derive(Default)]
struct State {
    queues: [Queue; 2],
    exit: Option<TerminalExit>,
    /// Why the stream ended without an exit, as a refusal for every later call.
    failure: Option<ProviderError>,
    signalled: VecDeque<Signalled>,
}

/// What the reader thread shares with the handle.
pub(crate) struct Pump {
    state: Mutex<State>,
    changed: Condvar,
    stop: AtomicBool,
    capacity: usize,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Pump {
    /// Starts the thread that moves `source`'s frames into queues of at most `capacity` chunks.
    pub(crate) fn start(
        mut source: impl Source,
        capacity: usize,
    ) -> std::io::Result<(Arc<Self>, JoinHandle<()>)> {
        let pump = Arc::new(Self {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
            capacity: capacity.max(1),
        });
        let thread = std::thread::Builder::new()
            .name("agentic-host-bohio-pump".to_owned())
            .spawn({
                let pump = Arc::clone(&pump);
                move || pump.run(&mut source)
            })?;
        Ok((pump, thread))
    }

    fn run(&self, source: &mut impl Source) {
        while !self.stop.load(Ordering::SeqCst) {
            match source.next(LOOK) {
                Ok(None) => {}
                Ok(Some(Frame::Output(stream, bytes))) => {
                    if !self.push(stream.min(1), bytes) {
                        return;
                    }
                }
                Ok(Some(Frame::Signalled(signalled))) => {
                    lock(&self.state).signalled.push_back(signalled);
                    self.changed.notify_all();
                }
                Ok(Some(Frame::Exit(exit))) => {
                    lock(&self.state).exit = Some(exit);
                    self.changed.notify_all();
                    return;
                }
                Err(None) => {
                    let mut state = lock(&self.state);
                    if state.exit.is_none() {
                        state.exit = Some(TerminalExit::new(None, None));
                    }
                    drop(state);
                    self.changed.notify_all();
                    return;
                }
                Err(Some(Error::Timeout)) => {}
                Err(Some(error)) => {
                    let mut state = lock(&self.state);
                    state.failure = Some(provider_error(&error));
                    drop(state);
                    self.changed.notify_all();
                    return;
                }
            }
        }
    }

    /// Queues a chunk, waiting while the queue is full; `false` once told to stop.
    fn push(&self, stream: usize, bytes: Vec<u8>) -> bool {
        if bytes.is_empty() {
            return true;
        }
        let mut state = lock(&self.state);
        while state.queues[stream].chunks.len() >= self.capacity {
            if self.stop.load(Ordering::SeqCst) {
                return false;
            }
            state = self
                .changed
                .wait_timeout(state, LOOK)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        state.queues[stream].chunks.push_back((bytes, 0));
        drop(state);
        self.changed.notify_all();
        true
    }

    /// Reads up to `dst.len()` bytes of `stream`, waiting up to `wait` for the first: the count, `0` when none came in
    /// time and `-1` when the stream has ended and been read to its end.
    pub(crate) fn read(
        &self,
        stream: usize,
        dst: &mut [u8],
        wait: Duration,
    ) -> Result<i64, ProviderError> {
        let until = Instant::now() + wait;
        let mut state = lock(&self.state);
        loop {
            if !dst.is_empty() {
                let count = state.queues[stream.min(1)].read(dst);
                if count > 0 {
                    drop(state);
                    self.changed.notify_all();
                    return Ok(i64::try_from(count).unwrap_or(i64::MAX));
                }
            }
            if state.exit.is_some() || state.failure.is_some() {
                // The exit frame follows every output frame, so nothing more can arrive.
                return match &state.failure {
                    Some(failure) => Err(ProviderError::new(failure.status, failure.message())),
                    None => Ok(-1),
                };
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(0);
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// The exit, waiting up to `wait` for it.
    pub(crate) fn wait(&self, wait: Duration) -> Result<Option<TerminalExit>, ProviderError> {
        let until = Instant::now() + wait;
        let mut state = lock(&self.state);
        loop {
            if let Some(exit) = &state.exit {
                return Ok(Some(exit.clone()));
            }
            if let Some(failure) = &state.failure {
                return Err(ProviderError::new(failure.status, failure.message()));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// Records the exit of a program the node did not report ending (it was asked to end and did not say), so that
    /// every later answer is the same.
    pub(crate) fn settle(&self, exit: TerminalExit) -> TerminalExit {
        let mut state = lock(&self.state);
        let exit = state.exit.get_or_insert(exit).clone();
        drop(state);
        self.changed.notify_all();
        exit
    }

    /// The node's answer to the signal just sent, waiting up to `wait`: whether it delivered it.
    pub(crate) fn delivery(&self, wait: Duration) -> Delivery {
        let until = Instant::now() + wait;
        let mut state = lock(&self.state);
        loop {
            if let Some(answer) = state.signalled.pop_front() {
                return Delivery::new(answer.delivered, false, answer.message.as_deref());
            }
            if state.exit.is_some() || state.failure.is_some() {
                return Delivery::new(false, true, None);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Delivery::new(
                    false,
                    false,
                    Some("the node did not answer the signal in time"),
                );
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// Tells the thread to stop and wakes whoever waits.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.changed.notify_all();
    }
}
