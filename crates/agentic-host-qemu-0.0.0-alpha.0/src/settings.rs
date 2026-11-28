// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The provider's settings: every bound has a default and no floor but the value that cannot work.

use agentic_host::Interval;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::guatiao::{FromValue, Schema, ToValue};
use agentic_host_child::posix::refuse;

use crate::agent::Endpoint;
use crate::exec::Bounds;

/// Where the guest agent listens, and the bounds of what is held and waited for.
///
/// The agent has no authentication: whoever reaches its socket runs programs in the guest. Name a Unix socket or a
/// loopback address.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::agentic_host::guatiao)]
pub struct QemuSettings {
    /// `host:port` of the agent's TCP chardev (`-chardev socket,host=...,port=...`). Exactly one of `address` and
    /// `socket` is set.
    pub address: Option<String>,
    /// Path of the agent's Unix socket chardev (`-chardev socket,path=...`); a Unix host only.
    pub socket: Option<String>,
    /// How long one reply of the agent may take (a connection's sync, `guest-exec`, one status). Not zero. Default
    /// `30s`.
    #[map(default = Interval::from_secs(30))]
    pub reply_timeout: Interval,
    /// The first pause between two looks at a running program's status; it doubles up to `poll_max`. Not zero.
    /// Default `10ms`.
    #[map(default = Interval::from_millis(10))]
    pub poll_min: Interval,
    /// The longest pause between two looks at a running program's status. Not below `poll_min`. Default `250ms`.
    #[map(default = Interval::from_millis(250))]
    pub poll_max: Interval,
    /// How long `kill` and `signal` wait for the guest to run `kill` and for the program to be reported ended. Not
    /// zero. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    pub kill_wait: Interval,
    /// The most bytes of one reply line of the agent that are read (a program's output comes in one reply, base64).
    /// Default `134217728`.
    #[map(default = 134_217_728)]
    pub max_reply: u64,
    /// The most bytes of each output stream of one program that are kept. Default `67108864`.
    #[map(default = 67_108_864)]
    pub max_output: u64,
    /// The most bytes of standard input held for one program before it starts (the files source's writes). Default
    /// `67108864`.
    #[map(default = 67_108_864)]
    pub max_input: u64,
    /// How long one file operation (a script run in the guest) may take before it fails. Not zero. Default `60s`.
    #[map(default = Interval::from_secs(60))]
    pub files_deadline: Interval,
    /// The most bytes one file operation may print (a read, a listing) before it fails. Default `67108864`.
    #[map(default = 67_108_864)]
    pub files_max_output: u64,
}

impl Default for QemuSettings {
    fn default() -> Self {
        Self {
            address: None,
            socket: None,
            reply_timeout: Interval::from_secs(30),
            poll_min: Interval::from_millis(10),
            poll_max: Interval::from_millis(250),
            kill_wait: Interval::from_secs(5),
            max_reply: 134_217_728,
            max_output: 67_108_864,
            max_input: 67_108_864,
            files_deadline: Interval::from_secs(60),
            files_max_output: 67_108_864,
        }
    }
}

fn clamp(bytes: u64) -> usize {
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

impl QemuSettings {
    /// The endpoint, which `check` has seen is exactly one.
    pub(crate) fn endpoint(&self) -> Endpoint {
        match (&self.address, &self.socket) {
            (Some(address), None) => Endpoint::Tcp(address.clone()),
            (_, Some(socket)) => Endpoint::Unix(socket.clone()),
            (None, None) => Endpoint::Unix(String::new()),
        }
    }

    pub(crate) fn bounds(&self) -> Bounds {
        Bounds {
            poll_min: self.poll_min.get(),
            poll_max: self.poll_max.get().max(self.poll_min.get()),
            kill_wait: self.kill_wait.get(),
            max_output: clamp(self.max_output),
            max_input: clamp(self.max_input),
        }
    }

    pub(crate) fn max_reply(&self) -> usize {
        clamp(self.max_reply)
    }

    /// A refusal naming the key when a value cannot work.
    pub(crate) fn check(&self) -> Result<(), ProviderError> {
        match (&self.address, &self.socket) {
            (Some(_), Some(_)) | (None, None) => {
                return Err(refuse("set exactly one of `address` and `socket`"));
            }
            (Some(address), None) => {
                let ok = address
                    .rsplit_once(':')
                    .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok());
                if !ok {
                    return Err(refuse("address must be host:port"));
                }
            }
            (None, Some(socket)) => {
                if socket.is_empty() || socket.contains('\0') {
                    return Err(refuse("socket must be a path"));
                }
                if cfg!(not(unix)) {
                    return Err(refuse("socket needs a Unix host; use `address` here"));
                }
            }
        }
        for (key, time) in [
            ("reply_timeout", self.reply_timeout),
            ("poll_min", self.poll_min),
            ("kill_wait", self.kill_wait),
            ("files_deadline", self.files_deadline),
        ] {
            if time.get().is_zero() {
                return Err(Interval::zero_refused(key));
            }
        }
        if self.poll_max.get() < self.poll_min.get() {
            return Err(refuse("poll_max is shorter than poll_min"));
        }
        if self.max_reply == 0 {
            return Err(refuse("max_reply is 0: no reply could be read"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tcp() -> QemuSettings {
        QemuSettings {
            address: Some("127.0.0.1:4444".into()),
            ..QemuSettings::default()
        }
    }

    #[test]
    fn exactly_one_endpoint_is_needed() {
        tcp().check().unwrap();
        assert!(QemuSettings::default().check().is_err());
        let both = QemuSettings {
            socket: Some("/tmp/qga.sock".into()),
            ..tcp()
        };
        assert!(both.check().is_err());
        for bad in ["nohost", ":4444", "h:port"] {
            let settings = QemuSettings {
                address: Some(bad.into()),
                ..QemuSettings::default()
            };
            assert!(settings.check().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_value_that_cannot_work_is_refused_by_name() {
        for (settings, key) in [
            (
                QemuSettings {
                    reply_timeout: Interval::from_secs(0),
                    ..tcp()
                },
                "reply_timeout",
            ),
            (
                QemuSettings {
                    poll_min: Interval::from_secs(0),
                    ..tcp()
                },
                "poll_min",
            ),
            (
                QemuSettings {
                    kill_wait: Interval::from_secs(0),
                    ..tcp()
                },
                "kill_wait",
            ),
            (
                QemuSettings {
                    files_deadline: Interval::from_secs(0),
                    ..tcp()
                },
                "files_deadline",
            ),
            (
                QemuSettings {
                    poll_max: Interval::from_millis(1),
                    ..tcp()
                },
                "poll_max",
            ),
            (
                QemuSettings {
                    max_reply: 0,
                    ..tcp()
                },
                "max_reply",
            ),
        ] {
            let error = settings.check().expect_err(key);
            assert!(error.message().contains(key), "{key}: {}", error.message());
        }
    }
}
