// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Secret Service through `secret-tool`. An entry is the attributes `service` and
//! `account`; the value goes in and comes out on standard input and output, never in an
//! argument.

use std::time::Duration;

use zeroize::Zeroizing;

use crate::proc::{Unfinished, run};
use crate::{Store, StoreError};

/// The Secret Service by way of the `secret-tool` program.
#[derive(Debug)]
pub(crate) struct SecretTool {
    program: String,
    timeout: Duration,
}

impl SecretTool {
    pub(crate) fn new(program: &str, timeout: Duration) -> Self {
        Self {
            program: program.to_owned(),
            timeout,
        }
    }

    fn unfinished(&self, what: &str, why: Unfinished) -> StoreError {
        StoreError(match why {
            Unfinished::Start(kind) => format!(
                "{what}: {} could not be started ({kind}); is libsecret's secret-tool installed?",
                self.program
            ),
            Unfinished::Timeout => format!(
                "{what}: {} did not answer within {} seconds",
                self.program,
                self.timeout.as_secs()
            ),
        })
    }
}

impl Store for SecretTool {
    fn get(&self, service: &str, key: &str) -> Result<Option<Zeroizing<String>>, StoreError> {
        let what = "reading from the Secret Service";
        let done = run(
            &self.program,
            &["lookup", "service", service, "account", key],
            None,
            self.timeout,
        )
        .map_err(|why| self.unfinished(what, why))?;
        match (done.code, done.stdout.is_empty(), done.complained) {
            (Some(0), false, _) => {
                let text = String::from_utf8(done.stdout.to_vec())
                    .map(Zeroizing::new)
                    .map_err(|_| StoreError(format!("{what}: the entry is not UTF-8 text")))?;
                Ok(Some(text))
            }
            // No match is exit 1 with nothing on either stream; a bus that cannot be reached
            // says so on standard error.
            (Some(0 | 1), true, false) => Ok(None),
            (code, _, _) => Err(StoreError(format!(
                "{what}: {} failed (exit {}); is a Secret Service running and unlocked?",
                self.program,
                code.map_or_else(|| "by signal".to_owned(), |code| code.to_string())
            ))),
        }
    }

    fn put(&self, service: &str, key: &str, value: &str) -> Result<(), StoreError> {
        let what = "keeping in the Secret Service";
        let label = format!("{service}: {key}");
        let done = run(
            &self.program,
            &[
                "store", "--label", &label, "service", service, "account", key,
            ],
            Some(value.as_bytes()),
            self.timeout,
        )
        .map_err(|why| self.unfinished(what, why))?;
        match done.code {
            Some(0) => Ok(()),
            code => Err(StoreError(format!(
                "{what}: {} failed (exit {}); is a Secret Service running and unlocked?",
                self.program,
                code.map_or_else(|| "by signal".to_owned(), |code| code.to_string())
            ))),
        }
    }
}
