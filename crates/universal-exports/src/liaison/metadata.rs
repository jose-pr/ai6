//! The members of an A2A message's and task's `metadata` that Liaison reads and writes. Any other
//! member a peer sends is its own and is neither read nor kept.

use coqui_a2a::model::Object;
use serde::{Deserialize, Deserializer, Serialize};

/// The members Liaison puts in `metadata`, and the one it reads.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Members {
    /// The addressee a message names, or the one a task answers for. A member that is not text
    /// names nobody.
    #[serde(
        default,
        deserialize_with = "text",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) addressee: Option<String>,
    /// Who sent a reply, as the Agent that wrote it is known here.
    #[serde(
        default,
        deserialize_with = "text",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) from: Option<String>,
}

fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Member {
        Text(String),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Member::deserialize(deserializer)? {
        Member::Text(text) => Some(text),
        Member::Other(_) => None,
    })
}

impl Members {
    /// The addressee `metadata` names, when it names one in text.
    pub(super) fn addressee_in(metadata: &Object) -> Option<String> {
        Self::deserialize(metadata).ok()?.addressee
    }

    /// These members as the object an A2A message or task carries.
    pub(super) fn into_object(self) -> Option<Object> {
        serde_json::to_value(self)
            .ok()
            .and_then(|written| written.as_object().cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_addressee_is_the_member_the_cards_prompt_names() {
        let object = Members {
            addressee: Some("agent:G/007".to_owned()),
            from: Some("007".to_owned()),
        }
        .into_object()
        .unwrap();
        assert_eq!(
            object.keys().map(String::as_str).collect::<Vec<_>>(),
            [super::super::ADDRESSEE_MEMBER, "from"]
        );
        assert_eq!(
            Members::addressee_in(&object).as_deref(),
            Some("agent:G/007")
        );
    }
}
