//! What a person sends to link, comment on, update and create issues for a Mission, and to decide
//! an issue proposal.

use serde::{Deserialize, Serialize};

use crate::directorates::registry::mission_issues::LinkRelation;

/// A question waiting for an answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionView {
    /// When it was asked, Unix seconds.
    pub asked_at: f64,
    /// When it stops waiting, Unix seconds.
    pub expires_at: f64,
}

/// The body of `POST .../missions/{mission}/issues`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkRequest {
    /// `TRACKER:ITEM`.
    pub issue: String,
    /// `related` (the default), `child`, `parent` or `mirror`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<LinkRelation>,
}

/// The body of `POST .../missions/{mission}/issues/{issue}/comments`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommentRequest {
    /// The comment.
    pub body: String,
}

/// The body of `POST .../missions/{mission}/issues/{issue}/update`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRequest {
    /// Labels to add.
    #[serde(default)]
    pub add_labels: Vec<String>,
    /// Labels to remove.
    #[serde(default)]
    pub remove_labels: Vec<String>,
    /// The workflow transition to make.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<String>,
    /// Close the issue.
    #[serde(default)]
    pub close: bool,
    /// Reopen the issue.
    #[serde(default)]
    pub reopen: bool,
    /// Assignees to add.
    #[serde(default)]
    pub add_assignees: Vec<String>,
    /// Assignees to remove.
    #[serde(default)]
    pub remove_assignees: Vec<String>,
}

/// The body of `POST .../issues`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRequest {
    /// The tracker instance to create it in.
    pub tracker: String,
    /// Its title.
    pub title: String,
    /// Its body.
    #[serde(default)]
    pub body: String,
    /// Its labels.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Its type, when the tracker has them.
    pub issue_type: Option<String>,
    /// Its priority, when the tracker has them.
    pub priority: Option<String>,
    /// The linked issue it is a child of, as `TRACKER:ITEM`; needs `mission`.
    pub parent: Option<String>,
    /// The Mission to link it to.
    pub mission: Option<String>,
}

/// The body of `POST .../issue-proposals/{id}/approve`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveRequest {
    /// Add the intake labels to what it creates; needs `mission.create` too.
    #[serde(default)]
    pub mark_ready: bool,
}

/// The body of `POST .../issue-proposals/{id}/reject`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RejectRequest {
    /// Why, for the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What an outbox entry of kind `link` holds for a link a person made: the Headquarters Station
/// reads the issue before it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvePayload {
    /// Always `true`: the entry exists to resolve the link.
    pub resolve: bool,
}

/// The state an `update` sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateState {
    /// Close the issue.
    Closed,
    /// Reopen the issue.
    Open,
}

/// What an outbox entry of kind `update` holds: the members of an [`UpdateRequest`] the
/// tracker is written with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePayload {
    /// Labels to add.
    pub add_labels: Vec<String>,
    /// Labels to remove.
    pub remove_labels: Vec<String>,
    /// The workflow transition to make.
    pub transition: Option<String>,
    /// Assignees to add.
    pub add_assignees: Vec<String>,
    /// Assignees to remove.
    pub remove_assignees: Vec<String>,
    /// The state to set: closing wins over reopening when a request asks for both.
    pub state: Option<UpdateState>,
}

impl UpdatePayload {
    /// The payload that queues `request`.
    #[must_use]
    pub fn of(request: &UpdateRequest) -> Self {
        Self {
            add_labels: request.add_labels.clone(),
            remove_labels: request.remove_labels.clone(),
            transition: request.transition.clone(),
            add_assignees: request.add_assignees.clone(),
            remove_assignees: request.remove_assignees.clone(),
            state: if request.close {
                Some(UpdateState::Closed)
            } else if request.reopen {
                Some(UpdateState::Open)
            } else {
                None
            },
        }
    }
}
