// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The two small vocabularies a caller hands to the tree code: what a tree does when its host dies, and the
//! signals a process group is sent.

#![forbid(unsafe_code)]

/// What happens to a program's tree when the host that started it dies without ending it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OnHostDeath {
    /// The tree is killed (Unix: `SIGKILL` to its process group; Windows: the Job Object is closed).
    #[default]
    Kill,
    /// The process group is sent `SIGTERM`; a program that handles or ignores it lives on. Windows has no
    /// `SIGTERM` and treats this as [`OnHostDeath::Kill`].
    Term,
    /// The tree is left running.
    Leave,
}

impl OnHostDeath {
    /// The word a request spells it as.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Kill => "kill",
            Self::Term => "term",
            Self::Leave => "leave",
        }
    }

    /// The policy `word` names (`kill`, `term` or `leave`), or `None` for any other text.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Kill, Self::Term, Self::Leave]
            .into_iter()
            .find(|policy| policy.name() == word)
    }
}

/// A signal a process group can be sent, spelled as the words `interrupt`, `terminate`, `hangup`, `quit`, `user1`,
/// `user2` and `kill`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// `SIGINT`: stop what you are doing.
    Interrupt,
    /// `SIGTERM`: end, and clean up.
    Terminate,
    /// `SIGHUP`: the terminal went away.
    Hangup,
    /// `SIGQUIT`: end and dump.
    Quit,
    /// `SIGUSR1`.
    User1,
    /// `SIGUSR2`.
    User2,
    /// `SIGKILL`: ends the tree and cannot be handled.
    Kill,
}

impl Signal {
    /// Every signal.
    pub const ALL: [Self; 7] = [
        Self::Interrupt,
        Self::Terminate,
        Self::Hangup,
        Self::Quit,
        Self::User1,
        Self::User2,
        Self::Kill,
    ];

    /// The word that names the signal.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Interrupt => "interrupt",
            Self::Terminate => "terminate",
            Self::Hangup => "hangup",
            Self::Quit => "quit",
            Self::User1 => "user1",
            Self::User2 => "user2",
            Self::Kill => "kill",
        }
    }

    /// The signal `word` names, or `None` for any other text.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|signal| signal.name() == word)
    }
}

#[cfg(test)]
mod tests {
    use super::{OnHostDeath, Signal};

    #[test]
    fn every_word_parses_back_to_what_named_it() {
        for signal in Signal::ALL {
            assert_eq!(Signal::parse(signal.name()), Some(signal));
        }
        for policy in [OnHostDeath::Kill, OnHostDeath::Term, OnHostDeath::Leave] {
            assert_eq!(OnHostDeath::parse(policy.name()), Some(policy));
        }
        assert_eq!(Signal::parse("KILL"), None);
        assert_eq!(OnHostDeath::parse(""), None);
        assert_eq!(OnHostDeath::default(), OnHostDeath::Kill);
    }
}
