// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The provider's settings: every bound has a default and no floor but the value that cannot work.

use agentic_host::Interval;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::guatiao::{FromValue, Schema, ToValue};
use agentic_host_child::Pump;
use agentic_host_child::posix::refuse;

/// Which device, which `adb`, and the bounds of what is held and waited for.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::agentic_host::guatiao)]
pub struct AdbSettings {
    /// The device, as `adb devices` lists it (`emulator-5554`, `192.0.2.7:5555`). Absent: adb picks the only
    /// device and refuses when there are several. Never a word that starts with `-`.
    pub serial: Option<String>,
    /// The adb program, found on the `PATH` when it has no directory. Default `adb`.
    pub executable: Option<String>,
    /// How long `adb get-state` may take when a source describes itself. Not zero. Default `15s`.
    #[map(default = Interval::from_secs(15))]
    pub probe_timeout: Interval,
    /// How long a start believes that the last description found the device unreachable (a start never asks the
    /// device itself). `0s` never refuses a start. Default `2s`.
    #[map(default = Interval::from_secs(2))]
    pub probe_ttl: Interval,
    /// Chunks of output a program holds ahead of the reader; the pipe is not read while they are full. At least 1.
    /// Default `16`.
    #[map(default = 16)]
    pub queue_chunks: u64,
    /// Bytes one read of adb's output takes. At least 1. Default `65536`.
    #[map(default = 65_536)]
    pub chunk: u64,
    /// How long `kill` waits for the adb client to be collected once it has been ended. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    pub kill_wait: Interval,
    /// How many times the process table is read again for processes the client started while it is ended (Unix).
    /// Default `3`.
    #[map(default = 3)]
    pub kill_scans: u64,
    /// How long one file operation (a script run on the device) may take before it is ended and fails. Not zero.
    /// Default `60s`.
    #[map(default = Interval::from_secs(60))]
    pub files_deadline: Interval,
    /// The most bytes one file operation may print (a read, a listing) before it fails. Default `67108864`.
    #[map(default = 67_108_864)]
    pub files_max_output: u64,
}

impl Default for AdbSettings {
    fn default() -> Self {
        Self {
            serial: None,
            executable: None,
            probe_timeout: Interval::from_secs(15),
            probe_ttl: Interval::from_secs(2),
            queue_chunks: 16,
            chunk: 65_536,
            kill_wait: Interval::from_secs(5),
            kill_scans: 3,
            files_deadline: Interval::from_secs(60),
            files_max_output: 67_108_864,
        }
    }
}

impl AdbSettings {
    /// The adb program.
    pub(crate) fn executable(&self) -> String {
        self.executable.clone().unwrap_or_else(|| "adb".to_owned())
    }

    pub(crate) fn pump(&self) -> Pump {
        Pump::from_settings(
            self.queue_chunks,
            self.chunk,
            self.kill_wait.get(),
            self.kill_scans,
        )
        .unwrap_or_default()
    }

    /// A refusal naming the key when a value cannot work.
    pub(crate) fn check(&self) -> Result<(), ProviderError> {
        // A word that starts with `-` would be read by adb as an option.
        for (key, value) in [("serial", &self.serial), ("executable", &self.executable)] {
            if let Some(value) = value
                && (value.is_empty() || value.contains('\0'))
            {
                return Err(refuse(&format!("{key} is empty or holds a NUL byte")));
            }
        }
        if self
            .serial
            .as_deref()
            .is_some_and(|serial| serial.starts_with('-'))
        {
            return Err(refuse(
                "serial starts with `-`, which adb would read as an option",
            ));
        }
        for (key, time) in [
            ("probe_timeout", self.probe_timeout),
            ("files_deadline", self.files_deadline),
        ] {
            if time.get().is_zero() {
                return Err(Interval::zero_refused(key));
            }
        }
        Pump::from_settings(
            self.queue_chunks,
            self.chunk,
            self.kill_wait.get(),
            self.kill_scans,
        )
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_work() {
        let settings = AdbSettings::default();
        settings.check().unwrap();
        assert_eq!(settings.executable(), "adb");
    }

    #[test]
    fn a_value_that_cannot_work_is_refused_by_name() {
        for (settings, key) in [
            (
                AdbSettings {
                    serial: Some("-s".into()),
                    ..AdbSettings::default()
                },
                "serial",
            ),
            (
                AdbSettings {
                    serial: Some(String::new()),
                    ..AdbSettings::default()
                },
                "serial",
            ),
            (
                AdbSettings {
                    queue_chunks: 0,
                    ..AdbSettings::default()
                },
                "queue_chunks",
            ),
            (
                AdbSettings {
                    chunk: 0,
                    ..AdbSettings::default()
                },
                "chunk",
            ),
            (
                AdbSettings {
                    probe_timeout: Interval::from_secs(0),
                    ..AdbSettings::default()
                },
                "probe_timeout",
            ),
            (
                AdbSettings {
                    files_deadline: Interval::from_secs(0),
                    ..AdbSettings::default()
                },
                "files_deadline",
            ),
        ] {
            let error = settings.check().expect_err(key);
            assert!(error.message().contains(key), "{key}: {}", error.message());
        }
    }
}
