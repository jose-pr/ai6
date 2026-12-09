//! The terminal input people type, queued until the Station that holds the Run takes it.
//!
//! One queue serves every Station, and each input carries the Station its Run was registered by.
//! A Station takes only the input of its own Runs, so input typed into one Station's Run never
//! reaches another, over the link or over HTTP. An input whose Run no Station registered under a
//! known identity (the shared token, and the Registry names no Station for it) is open to any
//! Station that names itself and to a caller that names none.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;

use crate::AgentInput;

/// Whose input a taker may have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Taker<'a> {
    /// Anyone's: a caller that does not filter.
    Anyone,
    /// A Station's own, and the input of Runs nobody owns.
    Station(&'a str),
    /// Only the input of Runs nobody owns: a caller of the shared token that names no Station.
    Unowned,
}

impl Taker<'_> {
    fn takes(self, owner: Option<&str>) -> bool {
        match (self, owner) {
            (Self::Anyone, _) | (Self::Station(_), None) | (Self::Unowned, None) => true,
            (Self::Station(station), Some(owner)) => station == owner,
            (Self::Unowned, Some(_)) => false,
        }
    }
}

/// A bounded queue of input, each with the Station that owns its Run.
pub(crate) struct InputQueue {
    capacity: usize,
    items: Mutex<VecDeque<(Option<String>, AgentInput)>>,
    ready: Notify,
}

impl InputQueue {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            items: Mutex::new(VecDeque::new()),
            ready: Notify::new(),
        }
    }

    fn items(&self) -> std::sync::MutexGuard<'_, VecDeque<(Option<String>, AgentInput)>> {
        self.items.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues `input` for the Station `owner`; false when the queue is full.
    pub(crate) fn push(&self, owner: Option<String>, input: AgentInput) -> bool {
        {
            let mut items = self.items();
            if items.len() >= self.capacity {
                return false;
            }
            items.push_back((owner, input));
        }
        self.ready.notify_waiters();
        true
    }

    fn take(&self, taker: Taker<'_>) -> Option<AgentInput> {
        let mut items = self.items();
        let at = items
            .iter()
            .position(|(owner, _)| taker.takes(owner.as_deref()))?;
        items.remove(at).map(|(_, input)| input)
    }

    /// The next input `taker` may have, waiting at most `wait` for one.
    pub(crate) async fn next(&self, taker: Taker<'_>, wait: Duration) -> Option<AgentInput> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            // Listening before looking, so an input queued in between is not missed.
            let notified = self.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(input) = self.take(taker) {
                return Some(input);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.take(taker);
            }
        }
    }
}
