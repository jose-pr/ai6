// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The provider's settings: every bound has a default and no floor but the value that cannot work.

use agentic_host::Interval;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::guatiao::{FromValue, Schema, ToValue};
use agentic_host_child::Pump;
use agentic_host_child::posix::refuse;

/// Which distribution, which `wsl.exe`, and the bounds of what is held and waited for.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::agentic_host::guatiao)]
pub struct WslSettings {
    /// The distribution programs run in, as `wsl.exe -l` names it. Required to build the provider; the provider
    /// names it on every command and never touches another distribution. Never a word that starts with `-`.
    pub distribution: Option<String>,
    /// The user programs run as (`-u`). Default: the distribution's own default user.
    pub user: Option<String>,
    /// The `wsl.exe` program, found on the `PATH` when it has no directory. Default `wsl.exe`.
    pub executable: Option<String>,
    /// How long the check that the distribution answers may take when a source describes itself (it starts the
    /// distribution if it is stopped). Not zero. Default `60s`.
    #[map(default = Interval::from_secs(60))]
    pub probe_timeout: Interval,
    /// How long a start believes that the last description found the distribution unreachable (a start never asks
    /// the distribution itself). `0s` never refuses a start. Default `2s`.
    #[map(default = Interval::from_secs(2))]
    pub probe_ttl: Interval,
    /// Chunks of output a program holds ahead of the reader; the pipe is not read while they are full. At least 1.
    /// Default `16`.
    #[map(default = 16)]
    pub queue_chunks: u64,
    /// Bytes one read of `wsl.exe`'s output takes. At least 1. Default `65536`.
    #[map(default = 65_536)]
    pub chunk: u64,
    /// How long `kill` waits for `wsl.exe` to be collected once its tree has been ended. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    pub kill_wait: Interval,
    /// How long one file operation (a script run in the distribution) may take before it is ended and fails. Not
    /// zero. Default `60s`.
    #[map(default = Interval::from_secs(60))]
    pub files_deadline: Interval,
    /// The most bytes one file operation may print (a read, a listing) before it fails. Default `67108864`.
    #[map(default = 67_108_864)]
    pub files_max_output: u64,
}

impl Default for WslSettings {
    fn default() -> Self {
        Self {
            distribution: None,
            user: None,
            executable: None,
            probe_timeout: Interval::from_secs(60),
            probe_ttl: Interval::from_secs(2),
            queue_chunks: 16,
            chunk: 65_536,
            kill_wait: Interval::from_secs(5),
            files_deadline: Interval::from_secs(60),
            files_max_output: 67_108_864,
        }
    }
}

impl WslSettings {
    /// The `wsl.exe` program.
    pub(crate) fn executable(&self) -> String {
        self.executable
            .clone()
            .unwrap_or_else(|| "wsl.exe".to_owned())
    }

    /// The distribution, which `check` has seen is there.
    pub(crate) fn distribution(&self) -> &str {
        self.distribution.as_deref().unwrap_or_default()
    }

    pub(crate) fn pump(&self) -> Pump {
        Pump::from_settings(self.queue_chunks, self.chunk, self.kill_wait.get(), 0)
            .unwrap_or_default()
    }

    /// A refusal naming the key when a value cannot work.
    pub(crate) fn check(&self) -> Result<(), ProviderError> {
        if self.distribution.as_deref().is_none_or(str::is_empty) {
            return Err(refuse(
                "distribution is not set: the name `wsl.exe -l` shows",
            ));
        }
        // A word that starts with `-` would be read by wsl.exe as an option.
        for (key, value) in [
            ("distribution", &self.distribution),
            ("user", &self.user),
            ("executable", &self.executable),
        ] {
            if let Some(value) = value
                && (value.is_empty() || value.starts_with('-') || value.contains('\0'))
            {
                return Err(refuse(&format!(
                    "{key} must be a non-empty word that does not start with `-` and holds no NUL byte"
                )));
            }
        }
        for (key, time) in [
            ("probe_timeout", self.probe_timeout),
            ("files_deadline", self.files_deadline),
        ] {
            if time.get().is_zero() {
                return Err(Interval::zero_refused(key));
            }
        }
        Pump::from_settings(self.queue_chunks, self.chunk, self.kill_wait.get(), 0).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named() -> WslSettings {
        WslSettings {
            distribution: Some("FedoraLinux-44".into()),
            ..WslSettings::default()
        }
    }

    #[test]
    fn a_distribution_is_required_and_the_rest_defaults() {
        assert!(WslSettings::default().check().is_err());
        named().check().unwrap();
        assert_eq!(named().executable(), "wsl.exe");
    }

    #[test]
    fn a_value_that_cannot_work_is_refused_by_name() {
        for (settings, key) in [
            (
                WslSettings {
                    distribution: Some("-d".into()),
                    ..named()
                },
                "distribution",
            ),
            (
                WslSettings {
                    user: Some(String::new()),
                    ..named()
                },
                "user",
            ),
            (
                WslSettings {
                    executable: Some("-x".into()),
                    ..named()
                },
                "executable",
            ),
            (
                WslSettings {
                    queue_chunks: 0,
                    ..named()
                },
                "queue_chunks",
            ),
            (
                WslSettings {
                    chunk: 0,
                    ..named()
                },
                "chunk",
            ),
            (
                WslSettings {
                    probe_timeout: Interval::from_secs(0),
                    ..named()
                },
                "probe_timeout",
            ),
            (
                WslSettings {
                    files_deadline: Interval::from_secs(0),
                    ..named()
                },
                "files_deadline",
            ),
        ] {
            let error = settings.check().expect_err(key);
            assert!(error.message().contains(key), "{key}: {}", error.message());
        }
    }
}
