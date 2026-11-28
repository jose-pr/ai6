// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a failed call of the client is to a host of the kinds: a status and, for files and programs, a word.

use agentic_host::files::{failure, word};
use agentic_host::guatiao::Status;
use agentic_host::guatiao::library::ProviderError;
use agentic_host::unavailable;
use bohio_client::Error;
use bohio_proto::{ErrorBody, ErrorCode};
use coqui_transport::Failure;

/// The node's text for the failures its answer code does not tell apart (a node's own wording, tested against one).
const NOT_A_DIRECTORY: &str = "a name on the path is not a directory";
const IS_A_DIRECTORY: &str = "the path is a directory";
const NOT_EMPTY: &str = "the directory is not empty";

/// The word of a node's answer, for files and for starting programs.
fn word_of(body: &ErrorBody) -> &'static str {
    match body.code {
        ErrorCode::NotFound => word::NOT_FOUND,
        ErrorCode::Denied => word::DENIED,
        ErrorCode::Exists => word::EXISTS,
        ErrorCode::OutsideRoot => word::OUTSIDE,
        ErrorCode::Unsupported => word::UNSUPPORTED,
        ErrorCode::BadRequest => match body.message.as_str() {
            NOT_A_DIRECTORY => word::NOT_A_DIRECTORY,
            IS_A_DIRECTORY => word::IS_A_DIRECTORY,
            NOT_EMPTY => word::NOT_EMPTY,
            _ => word::INVALID,
        },
        _ => word::IO,
    }
}

/// A failure of a call, as the kinds report it. A node that is gone, busy or unreachable is `GONE`; a refusal the
/// node's grant made (a stream it would not open) is `denied`. Never carries a key or a path.
pub(crate) fn provider_error(error: &Error) -> ProviderError {
    match error {
        Error::Remote(body) => match body.code {
            ErrorCode::Busy | ErrorCode::InUse => ProviderError::new(
                Status::GUATIAO_ERR_BUSY,
                &format!("{}: {}", word::IO, body.message),
            ),
            ErrorCode::Unavailable | ErrorCode::Unreachable | ErrorCode::Refused => {
                unavailable(&body.message)
            }
            _ => failure(word_of(body), &body.message),
        },
        Error::Transport(Failure::Permission) => failure(
            word::DENIED,
            "the node would not open the stream: the peer's grant lacks what this needs",
        ),
        Error::Transport(Failure::Timeout) | Error::Timeout => {
            failure(word::IO, "the node did not answer in time")
        }
        Error::Transport(_) | Error::Closed | Error::Link(_) => {
            unavailable("the link to the node is down")
        }
        Error::Compression(_) | Error::Protocol(_) | Error::WrongKind { .. } => {
            failure(word::IO, "the node's answer could not be used")
        }
        Error::Local(_) | Error::Screen(_) | Error::Mismatch | Error::NothingOutstanding | _ => {
            failure(word::IO, "the call failed")
        }
    }
}

/// Whether the link itself is gone, so the next use should make another.
pub(crate) fn link_lost(error: &Error) -> bool {
    matches!(error, Error::Closed | Error::Link(_))
        || matches!(
            error,
            Error::Transport(failure) if *failure != Failure::Permission && *failure != Failure::Timeout
        )
}

/// A refusal of a request this environment cannot carry.
pub(crate) fn unsupported(what: &str) -> ProviderError {
    failure(word::UNSUPPORTED, what)
}

/// A request that cannot be served as written.
pub(crate) fn invalid(what: &str) -> ProviderError {
    failure(word::INVALID, what)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nodes_answers_are_the_words_a_host_reads() {
        let body = |code, message: &str| Error::Remote(ErrorBody::new(code, message));
        let word_of = |error: Error| {
            agentic_host::files::failure_kind(&provider_error(&error)).expect("a word")
        };
        assert_eq!(word_of(body(ErrorCode::NotFound, "x")), word::NOT_FOUND);
        assert_eq!(word_of(body(ErrorCode::OutsideRoot, "x")), word::OUTSIDE);
        assert_eq!(
            word_of(body(ErrorCode::BadRequest, NOT_EMPTY)),
            word::NOT_EMPTY
        );
        assert_eq!(
            word_of(body(ErrorCode::BadRequest, IS_A_DIRECTORY)),
            word::IS_A_DIRECTORY
        );
        assert_eq!(
            word_of(body(ErrorCode::BadRequest, "anything else")),
            word::INVALID
        );
        assert_eq!(word_of(Error::Transport(Failure::Permission)), word::DENIED);
        assert_eq!(
            provider_error(&Error::Closed).status,
            Status::GUATIAO_ERR_GONE
        );
    }

    #[test]
    fn only_a_lost_link_asks_for_another() {
        assert!(link_lost(&Error::Closed));
        assert!(link_lost(&Error::Transport(Failure::PathLost)));
        assert!(!link_lost(&Error::Transport(Failure::Permission)));
        assert!(!link_lost(&Error::Timeout));
        assert!(!link_lost(&Error::Remote(ErrorBody::new(
            ErrorCode::NotFound,
            "x"
        ))));
    }
}
