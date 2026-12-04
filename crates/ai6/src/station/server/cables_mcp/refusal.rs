//! What a tool answers when it refuses a call.

use serde::Serialize;

/// A refused call: `{"status":"refused","reason":...}`.
#[derive(Serialize)]
pub(super) struct Refusal<'a> {
    status: &'static str,
    reason: &'a str,
}

impl<'a> Refusal<'a> {
    /// The refusal for `reason`.
    pub(super) fn new(reason: &'a str) -> Self {
        Self {
            status: "refused",
            reason,
        }
    }

    /// The text a tool answers with.
    pub(super) fn text(reason: &str) -> String {
        serde_json::to_string(&Refusal::new(reason)).unwrap_or_else(|_| "refused".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_names_the_status_then_the_reason() {
        assert_eq!(
            Refusal::text("a \"quoted\" reason"),
            r#"{"status":"refused","reason":"a \"quoted\" reason"}"#
        );
    }
}
