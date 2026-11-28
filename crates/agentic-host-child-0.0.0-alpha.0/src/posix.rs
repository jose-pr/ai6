// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An [`ExecStart`] as the words of a program on a POSIX system, for a client that runs one command there.

use agentic_host::emulate::quote;
use agentic_host::guatiao::Status;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::model::ExecStart;

/// A `BAD_VALUE` refusal with this text.
#[must_use]
pub fn refuse(text: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, text)
}

/// Whether `name` can be an environment variable's name.
#[must_use]
pub fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

/// What a request asks of a POSIX target, with its environment changes reduced to the last change of each name.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Invocation {
    /// The working directory, when the request names one.
    pub cwd: Option<String>,
    /// Start from an empty environment.
    pub clear_env: bool,
    /// Variables set, in order.
    pub set: Vec<(String, String)>,
    /// Variables removed (empty when `clear_env`, which removes them all).
    pub unset: Vec<String>,
    /// The program and its arguments; a script is `shell -c script`.
    pub argv: Vec<String>,
}

impl std::fmt::Debug for Invocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invocation")
            .field("cwd", &self.cwd)
            .field("clear_env", &self.clear_env)
            .field(
                "set",
                &self.set.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            )
            .field("unset", &self.unset)
            .field("argv", &self.argv.len())
            .finish()
    }
}

impl Invocation {
    /// Reads `request`.
    ///
    /// # Errors
    ///
    /// `BAD_VALUE` for a request that names nothing to run or both a program and a script, a shell that is not a
    /// POSIX one (`sh`, `bash`, `zsh`), a name that is not a variable's, a `listed` program (this target offers no
    /// listed lookup) and a NUL byte anywhere.
    pub fn of(request: &ExecStart) -> Result<Self, ProviderError> {
        let argv = match (&request.shell, &request.script, request.argv.is_empty()) {
            (None, None, false) => request.argv.clone(),
            (Some(shell), Some(script), true) => match shell.as_str() {
                "sh" | "bash" | "zsh" => vec![shell.clone(), "-c".to_owned(), script.clone()],
                other => {
                    return Err(refuse(&format!(
                        "this target runs sh, bash or zsh scripts, not {other}"
                    )));
                }
            },
            (None, None, true) => return Err(refuse("the request names nothing to run")),
            _ => return Err(refuse("a request is a program or a script, not both")),
        };
        if request.listed {
            return Err(refuse(
                "this target cannot look a listed program up on the host's PATH",
            ));
        }
        let mut changes: Vec<(String, Option<String>)> = Vec::new();
        for change in &request.env {
            if !is_name(&change.name) {
                return Err(refuse(&format!(
                    "{:?} is not an environment variable name",
                    change.name
                )));
            }
            let value = change.value.as_ref().map(|value| value.expose().clone());
            changes.retain(|(name, _)| name != &change.name);
            changes.push((change.name.clone(), value));
        }
        let mut set = Vec::new();
        let mut unset = Vec::new();
        for (name, value) in changes {
            match value {
                Some(value) => set.push((name, value)),
                None if !request.clear_env => unset.push(name),
                None => {}
            }
        }
        let invocation = Self {
            cwd: request.cwd.clone(),
            clear_env: request.clear_env,
            set,
            unset,
            argv,
        };
        let texts = invocation.argv.iter().chain(invocation.cwd.iter()).chain(
            invocation
                .set
                .iter()
                .flat_map(|(name, value)| [name, value]),
        );
        if texts.into_iter().any(|text| text.contains('\0')) {
            return Err(refuse("a NUL byte cannot be passed to a program"));
        }
        Ok(invocation)
    }

    /// The command's words: the program and its arguments, behind `env` when the environment must change. With
    /// `with_sets` false the variables set are left out (the client passes them another way, as `docker exec -e
    /// NAME` does from its own environment).
    ///
    /// # Errors
    ///
    /// `BAD_VALUE` when `env` would read the program's own name as an option or an assignment.
    pub fn words(&self, with_sets: bool) -> Result<Vec<String>, ProviderError> {
        let sets = with_sets && !self.set.is_empty();
        if !(self.clear_env || sets || !self.unset.is_empty()) {
            return Ok(self.argv.clone());
        }
        let program = &self.argv[0];
        if program.starts_with('-') || program.contains('=') {
            return Err(refuse(
                "with an environment change the program's name cannot start with `-` or hold `=`",
            ));
        }
        let mut words = vec!["env".to_owned()];
        if self.clear_env {
            words.push("-i".to_owned());
        }
        for name in &self.unset {
            words.extend(["-u".to_owned(), name.clone()]);
        }
        if sets {
            words.extend(
                self.set
                    .iter()
                    .map(|(name, value)| format!("{name}={value}")),
            );
        }
        words.extend(self.argv.iter().cloned());
        Ok(words)
    }

    /// One line a POSIX shell runs: `cd DIR && exec WORDS`, every word quoted.
    ///
    /// # Errors
    ///
    /// As [`Invocation::words`].
    pub fn line(&self) -> Result<String, ProviderError> {
        let words: Vec<String> = self.words(true)?.iter().map(|word| quote(word)).collect();
        let command = format!("exec {}", words.join(" "));
        Ok(match &self.cwd {
            Some(cwd) => format!("cd {} && {command}", quote(cwd)),
            None => command,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentic_host::model::EnvVar;

    #[test]
    fn a_request_becomes_one_quoted_line() {
        let request = ExecStart::argv(["echo", "it's"])
            .cwd("/tmp")
            .env(EnvVar::set("A", "1"))
            .env(EnvVar::set("B", "2"))
            .env(EnvVar::remove("B"));
        let line = Invocation::of(&request).unwrap().line().unwrap();
        assert_eq!(
            line,
            "cd '/tmp' && exec 'env' '-u' 'B' 'A=1' 'echo' 'it'\\''s'"
        );
    }

    #[test]
    fn a_script_runs_in_its_shell_and_a_foreign_shell_is_refused() {
        let line = Invocation::of(&ExecStart::script("bash", "echo $0"))
            .unwrap()
            .line()
            .unwrap();
        assert_eq!(line, "exec 'bash' '-c' 'echo $0'");
        assert!(Invocation::of(&ExecStart::script("cmd", "dir")).is_err());
    }

    #[test]
    fn what_cannot_be_said_is_refused() {
        assert!(Invocation::of(&ExecStart::argv(Vec::<String>::new())).is_err());
        assert!(Invocation::of(&ExecStart::argv(["a\0b"])).is_err());
        let bad_name = ExecStart::argv(["x"]).env(EnvVar::set("A=B", "1"));
        assert!(Invocation::of(&bad_name).is_err());
        let dash = ExecStart::argv(["-x"]).clear_env(true);
        assert!(Invocation::of(&dash).unwrap().words(true).is_err());
    }

    #[test]
    fn values_stay_out_of_the_words_when_the_client_passes_them() {
        let request = ExecStart::argv(["x"]).env(EnvVar::set("TOKEN", "s3cret"));
        let invocation = Invocation::of(&request).unwrap();
        assert_eq!(invocation.words(false).unwrap(), vec!["x".to_owned()]);
        assert!(!format!("{invocation:?}").contains("s3cret"));
    }
}
