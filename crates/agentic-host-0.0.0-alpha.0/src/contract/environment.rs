// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The suite of the environment kind.

use guatiao::Status;
use guatiao::library::{Object, ProviderError};

use super::{ContractSettings, status_of};
use crate::environment::{Call, Environment, State};
use crate::exec::{ExecSource, Process};
use crate::files::{Directory, FilesSource};
use crate::model::{ExecStart, SourceInfo, TerminalOpen};

/// An environment's programs, as an exec source the exec suite runs.
struct Programs<'a> {
    environment: &'a dyn Environment,
    info: SourceInfo,
}

impl ExecSource for Programs<'_> {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(self.info.clone())
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        self.environment.start(request)
    }
}

/// An environment's files, as a files source the files suite runs.
struct Files<'a> {
    environment: &'a dyn Environment,
    info: SourceInfo,
}

impl FilesSource for Files<'_> {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(self.info.clone())
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        self.environment.open_dir(path)
    }
}

fn unsupported_or_gone(what: &str, status: Option<Status>) {
    assert!(
        matches!(
            status,
            Some(Status::GUATIAO_ERR_UNSUPPORTED | Status::GUATIAO_ERR_GONE)
        ),
        "environment: {what} is not described and does not answer unsupported: {status:?}"
    );
}

/// The suite of the environment kind. `start` is a program that prints something and ends by itself there (run
/// through the exec suite when the environment describes `exec`); `files_root` is an empty directory there, in its
/// own syntax, for the files suite when it describes `files`. A part the caller gives nothing for is not exercised.
///
/// It checks that the description is usable ([`EnvironmentInfo::problem`](crate::EnvironmentInfo::problem)) and does
/// not change its title between calls; that the spawner it describes is the one [`Environment::spawner`] hands out
/// (same `os`, `arch` and `local`); that a part it does not describe, spawner included, answers `unsupported` (or
/// `GONE` when it is down); that a capability it does not declare is not served; and runs the exec and files suites
/// over the parts it describes.
///
/// # Panics
///
/// With a message naming what the environment got wrong.
pub fn environment(
    source: &dyn Environment,
    start: Option<&ExecStart>,
    files_root: Option<&str>,
    settings: &ContractSettings,
) {
    let info = source
        .describe()
        .unwrap_or_else(|error| panic!("environment: describe failed: {error:?}"));
    let again = source
        .describe()
        .unwrap_or_else(|error| panic!("environment: describe twice failed: {error:?}"));
    assert_eq!(
        info.problem(),
        None,
        "environment: the description is not usable"
    );
    assert_eq!(
        info.title, again.title,
        "environment: describe changes its title"
    );
    if info.state != State::Ready {
        assert!(
            info.detail.is_some(),
            "environment: a waiting or down environment says what to do or what failed"
        );
    }

    match (&info.exec, start) {
        (Some(exec), Some(start)) => super::exec(
            &Programs {
                environment: source,
                info: exec.clone(),
            },
            start,
            settings,
        ),
        (Some(_), None) => {}
        (None, _) => unsupported_or_gone(
            "start",
            source
                .start(ExecStart::default())
                .err()
                .as_ref()
                .map(status_of),
        ),
    }
    match (&info.files, files_root) {
        (Some(files), Some(root)) => super::files(
            &Files {
                environment: source,
                info: files.clone(),
            },
            root,
            settings,
        ),
        (Some(_), None) => {}
        (None, _) => unsupported_or_gone(
            "open_dir",
            source.open_dir(".").err().as_ref().map(status_of),
        ),
    }
    match &info.spawner {
        Some(described) => {
            let spawner = source.spawner().unwrap_or_else(|error| {
                panic!("environment: describes a spawner and spawner() failed: {error:?}")
            });
            let told = spawner.describe().unwrap_or_else(|error| {
                panic!("environment: its spawner cannot describe itself: {error:?}")
            });
            assert_eq!(
                (&told.os, &told.arch, told.local),
                (&described.os, &described.arch, described.local),
                "environment: the spawner it describes is not the one it hands out"
            );
        }
        None => unsupported_or_gone("spawner", source.spawner().err().as_ref().map(status_of)),
    }
    if info.terminal.is_none() {
        unsupported_or_gone(
            "open_terminal",
            source
                .open_terminal(TerminalOpen::default())
                .err()
                .as_ref()
                .map(status_of),
        );
    }
    let undeclared = "agentic-host-contract-no-such-capability";
    if !info.offers(undeclared) {
        let answer = source.call(Call::new(undeclared, "{}"));
        assert!(
            answer.is_err(),
            "environment: a capability it does not declare answered {answer:?}"
        );
    }
}
