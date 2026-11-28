// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! In-memory sources for tests (feature `testing`): nothing here touches a device or a network.
//!
//! The provider is built from a configuration naming a **link**: a shared in-memory endpoint a test reaches with
//! [`terminal_link`], so the test plays the far end (the device a console is wired to). [`library`] registers it with
//! `Registry::register_local`.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use guatiao::library::{Object, ProviderError};
use guatiao::{FromValue, Provider, Schema, Status, ToValue};

use crate::model::{Delivery, SourceInfo, TerminalExit, TerminalOpen};
use crate::terminal::{Terminal, TerminalSource};
use crate::unsupported;
use crate::vocab;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn registry<T>() -> &'static Mutex<BTreeMap<String, Arc<T>>>
where
    T: LinkKind,
{
    T::registry()
}

trait LinkKind: Sized + 'static {
    fn registry() -> &'static Mutex<BTreeMap<String, Arc<Self>>>;
    fn fresh() -> Self;
}

fn link<T: LinkKind>(name: &str) -> Arc<T> {
    Arc::clone(
        lock(registry::<T>())
            .entry(name.to_owned())
            .or_insert_with(|| Arc::new(T::fresh())),
    )
}

// ---------------------------------------------------------------------------------------------------------------
// Terminal

/// The far end of a fake terminal: what the device would write and read.
#[derive(Debug)]
pub struct TerminalLink {
    output: Mutex<VecDeque<u8>>,
    arrived: Condvar,
    typed: Mutex<Vec<u8>>,
    available: AtomicBool,
    ended: AtomicBool,
    opened: Mutex<u32>,
    killed: Mutex<u32>,
}

impl LinkKind for TerminalLink {
    fn registry() -> &'static Mutex<BTreeMap<String, Arc<Self>>> {
        static LINKS: Mutex<BTreeMap<String, Arc<TerminalLink>>> = Mutex::new(BTreeMap::new());
        &LINKS
    }

    fn fresh() -> Self {
        Self {
            output: Mutex::new(VecDeque::new()),
            arrived: Condvar::new(),
            typed: Mutex::new(Vec::new()),
            available: AtomicBool::new(true),
            ended: AtomicBool::new(false),
            opened: Mutex::new(0),
            killed: Mutex::new(0),
        }
    }
}

impl TerminalLink {
    /// The device writes `bytes`: the terminal's reader gets them.
    pub fn device_writes(&self, bytes: &[u8]) {
        lock(&self.output).extend(bytes.iter().copied());
        self.arrived.notify_all();
    }

    /// What was typed at the terminal so far, taken.
    pub fn typed(&self) -> Vec<u8> {
        core::mem::take(&mut *lock(&self.typed))
    }

    /// Waits up to `limit` for `typed` to hold `want`, answering what it held.
    pub fn typed_within(&self, want: &[u8], limit: Duration) -> Vec<u8> {
        let end = Instant::now() + limit;
        loop {
            let seen = lock(&self.typed).clone();
            if seen.windows(want.len().max(1)).any(|w| w == want) || Instant::now() >= end {
                return seen;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The device is gone (`false`) or back (`true`): `describe` says so at the next `info`.
    pub fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::Release);
    }

    /// The device closes its end: every open terminal reads the end.
    pub fn device_closes(&self) {
        self.ended.store(true, Ordering::Release);
        self.arrived.notify_all();
    }

    /// The device is open again for the next terminal.
    pub fn device_reopens(&self) {
        self.ended.store(false, Ordering::Release);
    }

    /// How many terminals were opened on it.
    pub fn opened(&self) -> u32 {
        *lock(&self.opened)
    }

    /// How many were killed (the host ended them).
    pub fn killed(&self) -> u32 {
        *lock(&self.killed)
    }
}

/// The in-memory link `name`, made on first use and shared by every source configured with it.
pub fn terminal_link(name: &str) -> Arc<TerminalLink> {
    link(name)
}

/// The settings of the fake terminal provider.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct FakeTerminalConfig {
    /// The in-memory link this source is wired to.
    pub link: String,
    /// A console: it starts no program, cannot resize and cannot be signalled. `false` is a terminal that does all.
    #[map(default = true)]
    pub console: bool,
}

/// A terminal source over a [`TerminalLink`].
#[derive(Debug, Clone, Default, Provider)]
#[provider(
    TerminalSource,
    id = "fake_terminal",
    name = "fake terminal",
    crate = ::guatiao,
    config = FakeTerminalConfig
)]
pub struct FakeTerminal {
    link: Option<Arc<TerminalLink>>,
    console: bool,
}

impl TryFrom<FakeTerminalConfig> for FakeTerminal {
    type Error = ProviderError;

    fn try_from(config: FakeTerminalConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            link: Some(terminal_link(&config.link)),
            console: config.console,
        })
    }
}

impl FakeTerminal {
    fn link(&self) -> Result<&Arc<TerminalLink>, ProviderError> {
        self.link
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no link"))
    }
}

impl TerminalSource for FakeTerminal {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let link = self.link()?;
        let info = if self.console {
            SourceInfo::new(
                "fake_terminal",
                &[vocab::terminal::READ, vocab::terminal::WRITE],
                &[
                    vocab::terminal::RESIZE,
                    vocab::terminal::SIGNALS,
                    vocab::terminal::EXIT_STATUS,
                    vocab::terminal::PROGRAMS,
                    vocab::terminal::BREAK,
                ],
            )
        } else {
            SourceInfo::new(
                "fake_terminal",
                &[
                    vocab::terminal::READ,
                    vocab::terminal::WRITE,
                    vocab::terminal::RESIZE,
                    vocab::terminal::SIGNALS,
                    vocab::terminal::PROGRAMS,
                ],
                &[vocab::terminal::BREAK],
            )
        };
        Ok(if link.available.load(Ordering::Acquire) {
            info
        } else {
            info.unavailable("the fake device is unplugged")
        })
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let link = self.link()?;
        if !link.available.load(Ordering::Acquire) {
            return Err(crate::unavailable("the fake device is unplugged"));
        }
        if self.console && request.program.is_some() {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "this console starts no program",
            ));
        }
        *lock(&link.opened) += 1;
        Ok(FakeSession {
            link: Arc::clone(link),
            console: self.console,
            done: AtomicBool::new(false),
            size: Mutex::new((request.cols, request.rows)),
        }
        .into_object())
    }
}

struct FakeSession {
    link: Arc<TerminalLink>,
    console: bool,
    done: AtomicBool,
    size: Mutex<(u16, u16)>,
}

impl Terminal for FakeSession {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        let end = Instant::now() + Duration::from_millis(wait_ms);
        let mut output = lock(&self.link.output);
        loop {
            if !output.is_empty() {
                let count = dst.len().min(output.len());
                for slot in dst.iter_mut().take(count) {
                    *slot = output.pop_front().unwrap_or(0);
                }
                return Ok(i64::try_from(count).unwrap_or(i64::MAX));
            }
            if self.done.load(Ordering::Acquire) || self.link.ended.load(Ordering::Acquire) {
                return Ok(-1);
            }
            let now = Instant::now();
            if now >= end {
                return Ok(0);
            }
            output = self
                .link
                .arrived
                .wait_timeout(output, end - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        if self.done.load(Ordering::Acquire) || self.link.ended.load(Ordering::Acquire) {
            return Err(crate::unavailable("the fake device closed"));
        }
        lock(&self.link.typed).extend_from_slice(data);
        Ok(data.len() as u64)
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        if !self.done.swap(true, Ordering::AcqRel) {
            *lock(&self.link.killed) += 1;
        }
        self.link.arrived.notify_all();
        Ok(TerminalExit::default())
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(
            (!self.console && self.done.load(Ordering::Acquire)).then_some(TerminalExit {
                code: Some(0),
                signal: None,
            }),
        )
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        if self.console {
            return Err(unsupported("a console has no size"));
        }
        *lock(&self.size) = (cols, rows);
        Ok(())
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        if self.console {
            return Err(unsupported("a console has no program to signal"));
        }
        Ok(Delivery {
            delivered: matches!(name, "interrupt" | "terminate" | "hangup" | "quit" | "kill"),
            ended: false,
            message: None,
        })
    }
}

guatiao::local_providers!(
    id = "agentic-host-testing",
    version = env!("CARGO_PKG_VERSION"),
    providers = [FakeTerminal]
);
