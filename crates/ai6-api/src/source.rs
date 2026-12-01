//! The Source kind: a tracker or CI system that supplies work, and the items it hands over.
//!
//! A [`Source`] provider polls one external system for work. The Station turns each
//! [`SourceItem`] into a queued brief; what is written back to a tracker goes through the
//! [`Tracker`](crate::tracker::Tracker) kind.

use guatiao::library::ProviderError;
use guatiao::{FromValue, Schema, ToValue};
use serde::{Deserialize, Serialize};

/// One unit of work found at a source.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct SourceItem {
    /// The provider-local identity, stable across polls (for example `owner/repo#12`).
    pub id: String,
    /// The item title as written at the source. Untrusted text.
    pub title: String,
    /// The item description as written at the source. Untrusted text.
    pub body: String,
    /// A link to the item.
    pub url: Option<String>,
    /// Labels or tags currently on the item.
    pub labels: Vec<String>,
    /// The author's name at the source.
    pub author: Option<String>,
    /// When the source last changed the item, as the provider spells it (ISO 8601).
    pub updated: String,
    /// The item's short code at the tracker, as a person writes it: `AI6-64`, `63`. It goes
    /// into the Mission ID, made safe there; `None` uses the item's `id` instead.
    pub code: Option<String>,
    /// What names the tracker for a `code` that does not name it itself (`gh` for GitHub's
    /// `63`); `None` for one that does (Jira's `AI6-64`). The Station replaces it with the
    /// instance's name when the provider has several instances in the Operation.
    pub code_tag: Option<String>,
    /// The event the item reports, in the provider's words (`check_failed`), when it is one.
    /// An item that reports an event an authorized Sleeper waits for fires that Sleeper and
    /// is not a Report of its own. Set only by the provider, never from the item's text.
    pub event: Option<String>,
}

/// A request for the items that changed since a cursor.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct SourcePoll {
    /// The cursor returned by the previous poll; `None` on the first poll.
    pub cursor: Option<String>,
}

/// The items found by one poll and where to resume.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct SourceBatch {
    /// Items that match the Operation's filters, oldest change first.
    pub items: Vec<SourceItem>,
    /// The cursor to present on the next poll; `None` keeps the stored one.
    pub cursor: Option<String>,
}

/// What one Source instance's own settings say, which the Station cannot read from a key it
/// does not know the name of: the provider answers, with no request to the tracker.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct SourceFacts {
    /// The `https` page of the repository or project, or a Jira site's root; `None` when the
    /// provider names none, or the instance is not served over `https`.
    pub web: Option<String>,
    /// The project's key at the tracker, when it has one (a Jira project's); `None` for a
    /// repository, or an instance that reads by query alone.
    pub project: Option<String>,
    /// The labels an item needs to be taken in. An Agent never sets one, and nothing AI6 creates
    /// carries one by itself.
    #[map(default)]
    pub intake_labels: Vec<String>,
    /// The host names the tracker is reached at and writes its links to, which an Agent's links
    /// may name.
    #[map(default)]
    pub hosts: Vec<String>,
    /// The environment variables its credentials are read from, and the ones the tracker's own
    /// command line tools read: a Run is given none of them and their values are masked.
    #[map(default)]
    pub credential_variables: Vec<String>,
}

/// A tracker or CI system that supplies work. What is written back to a tracker goes through
/// the [`Tracker`](super::tracker::Tracker) kind.
#[guatiao::kind(name = "ai6_source")]
pub trait Source: Send + Sync {
    /// What this instance's settings say of its web page, intake labels, hosts and credential
    /// variables, with no request to the tracker. The default says nothing.
    fn facts(&self) -> Result<SourceFacts, ProviderError> {
        Ok(SourceFacts::default())
    }

    /// Returns the items that changed since `request.cursor` and match the filters the
    /// provider was configured with. Blocks for the duration of the network exchange.
    fn poll(&self, request: SourcePoll) -> Result<SourceBatch, ProviderError>;

    /// The page where people read this instance's issues as a board, from its own settings and
    /// with no request to the tracker; `None` when the provider names none.
    fn board_url(&self) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }

    /// The text of the project's issue templates, read through the tracker: a hidden comment an
    /// item carries from one of them is the template's own, and vetting does not hold it.
    /// Empty when the provider has no templates or the project has none.
    fn issue_templates(&self) -> Result<Vec<String>, ProviderError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A changed required signature affects every built source provider.
    #[test]
    fn floor_hashes_are_pinned() {
        assert_eq!(SourceVtable::FLOOR_HASH, 2228427855);
    }
}
