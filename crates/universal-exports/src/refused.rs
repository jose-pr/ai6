//! A refusal as the app shows it: `{"error": TEXT}` with its status.

use ai6::wire::OpaqueJson;
use ai6::wire::refusal::Refusal;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::ApiError;
use crate::reports::RevisionConflict;

/// What a route answers when it does not do what was asked.
#[derive(Debug)]
pub(crate) struct Refused {
    pub(crate) status: StatusCode,
    reason: Option<String>,
    /// The body some route's own type gave the refusal, kept as written.
    body: OpaqueJson,
}

impl Refused {
    /// The reason the body gives in `error`, when it gives one.
    pub(crate) fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        (self.status, Json(self.body)).into_response()
    }
}

impl From<ApiError> for Refused {
    fn from(error: ApiError) -> Self {
        refused(error.status, error.message)
    }
}

pub(crate) fn refused(status: StatusCode, error: impl Into<String>) -> Refused {
    let error = error.into();
    Refused {
        status,
        body: OpaqueJson::capture(Refusal {
            error: Some(error.clone()),
        })
        .unwrap_or_default(),
        reason: Some(error),
    }
}

/// A refusal because the record is at another revision than the caller read.
pub(crate) fn refused_at(status: StatusCode, error: String, revision: u64) -> Refused {
    Refused {
        status,
        body: OpaqueJson::capture(RevisionConflict {
            error: error.clone(),
            revision,
        })
        .unwrap_or_default(),
        reason: Some(error),
    }
}

pub(crate) fn refused_with(status: StatusCode, body: impl Serialize) -> Refused {
    Refused {
        status,
        body: OpaqueJson::capture(body).unwrap_or_default(),
        reason: None,
    }
}
