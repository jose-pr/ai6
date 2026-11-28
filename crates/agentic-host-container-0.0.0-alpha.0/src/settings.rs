// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The provider's settings: every bound has a default and no floor but the value that cannot work.

use agentic_host::Interval;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::guatiao::{FromValue, Schema, ToValue};
use agentic_host_child::Pump;
use agentic_host_child::posix::refuse;

/// Which container, which engine, and the bounds of what is held and waited for.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::agentic_host::guatiao)]
pub struct ContainerSettings {
    /// The running container, by name or ID. Required to build the provider; never a word that starts with `-`.
    pub container: Option<String>,
    /// The engine's command-line client, found on the `PATH` when it has no directory: `docker`, or `podman` (which
    /// takes the same words). Default `docker`.
    pub engine: Option<String>,
    /// The user programs run as (`-u`), as `NAME`, `UID` or `UID:GID`. Default: the container's own.
    pub user: Option<String>,
    /// How long `inspect` may take when a source describes itself. Not zero. Default `20s`.
    #[map(default = Interval::from_secs(20))]
    pub probe_timeout: Interval,
    /// How long a start believes that the last description found the container unreachable (a start never asks
    /// the container itself). `0s` never refuses a start. Default `2s`.
    #[map(default = Interval::from_secs(2))]
    pub probe_ttl: Interval,
    /// Chunks of output a program holds ahead of the reader; the pipe is not read while they are full. At least 1.
    /// Default `16`.
    #[map(default = 16)]
    pub queue_chunks: u64,
    /// Bytes one read of the engine's output takes. At least 1. Default `65536`.
    #[map(default = 65_536)]
    pub chunk: u64,
    /// How long `kill` waits for the engine's client to be collected once it has been ended. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    pub kill_wait: Interval,
    /// How many times the process table is read again for processes the client started while it is ended (Unix).
    /// Default `3`.
    #[map(default = 3)]
    pub kill_scans: u64,
    /// How long one file operation (a script run in the container) may take before it is ended and fails. Not zero.
    /// Default `60s`.
    #[map(default = Interval::from_secs(60))]
    pub files_deadline: Interval,
    /// The most bytes one file operation may print (a read, a listing) before it fails. Default `67108864`.
    #[map(default = 67_108_864)]
    pub files_max_output: u64,
}

impl Default for ContainerSettings {
    fn default() -> Self {
        Self {
            container: None,
            engine: None,
            user: None,
            probe_timeout: Interval::from_secs(20),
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

impl ContainerSettings {
    /// The engine's program.
    pub(crate) fn engine(&self) -> String {
        self.engine.clone().unwrap_or_else(|| "docker".to_owned())
    }

    /// The container, which `check` has seen is there.
    pub(crate) fn container(&self) -> &str {
        self.container.as_deref().unwrap_or_default()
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
        if self.container.as_deref().is_none_or(str::is_empty) {
            return Err(refuse(
                "container is not set: the running container's name or ID",
            ));
        }
        // A word that starts with `-` would be read by the engine as an option.
        for (key, value) in [
            ("container", &self.container),
            ("engine", &self.engine),
            ("user", &self.user),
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

    fn named() -> ContainerSettings {
        ContainerSettings {
            container: Some("build".into()),
            ..ContainerSettings::default()
        }
    }

    #[test]
    fn a_container_is_required_and_the_rest_defaults() {
        assert!(ContainerSettings::default().check().is_err());
        named().check().unwrap();
        assert_eq!(named().engine(), "docker");
    }

    #[test]
    fn a_value_that_cannot_work_is_refused_by_name() {
        for (settings, key) in [
            (
                ContainerSettings {
                    container: Some("-x".into()),
                    ..named()
                },
                "container",
            ),
            (
                ContainerSettings {
                    engine: Some("-x".into()),
                    ..named()
                },
                "engine",
            ),
            (
                ContainerSettings {
                    user: Some(String::new()),
                    ..named()
                },
                "user",
            ),
            (
                ContainerSettings {
                    queue_chunks: 0,
                    ..named()
                },
                "queue_chunks",
            ),
            (
                ContainerSettings {
                    chunk: 0,
                    ..named()
                },
                "chunk",
            ),
            (
                ContainerSettings {
                    probe_timeout: Interval::from_secs(0),
                    ..named()
                },
                "probe_timeout",
            ),
            (
                ContainerSettings {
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
