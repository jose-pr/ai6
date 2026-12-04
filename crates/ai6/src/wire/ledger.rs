//! The Run ledger of a Mission as Universal Exports serves it.

use serde::{Deserialize, Serialize};

/// What the Registry keeps of a Mission's ledger, apart from its lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerRecord {
    /// The Mission's UID.
    pub mission: String,
    /// The Mission's Operation.
    pub operation: String,
    /// When it was last written, as Unix seconds.
    pub updated_at: f64,
    /// How many lines were cut from its start.
    pub cut: u64,
    /// How many lines it holds.
    pub lines: usize,
}

/// `GET /v1/user/operations/{operation}/missions/{mission}/ledger`: every line, or the current
/// context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LedgerView {
    /// `?view=full`.
    Full {
        /// The ledger's record.
        #[serde(flatten)]
        record: LedgerRecord,
        /// The size of `content`.
        bytes: usize,
        /// Every line.
        content: String,
    },
    /// `?view=context`: the latest compaction summary and the lines after it.
    Context {
        /// The ledger's record.
        #[serde(flatten)]
        record: LedgerRecord,
        /// The latest compaction summary.
        summary: Option<String>,
        /// The ledger line `content` starts at.
        first_line: u64,
        /// Whether `content` ends inside a turn.
        mid_turn: bool,
        /// The lines after the summary.
        content: String,
    },
}

impl LedgerView {
    /// The compaction summary, in a context view that has one.
    pub fn summary(&self) -> Option<&str> {
        match self {
            Self::Full { .. } => None,
            Self::Context { summary, .. } => summary.as_deref(),
        }
    }

    /// The lines the view holds.
    pub fn content(&self) -> &str {
        match self {
            Self::Full { content, .. } | Self::Context { content, .. } => content,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_view_and_a_context_view_read_back_as_sent() {
        for text in [
            r#"{"mission":"m-1","operation":"G","updated_at":1.0,"cut":0,"lines":1,"bytes":5,"content":"line\n"}"#,
            r#"{"mission":"m-1","operation":"G","updated_at":1.0,"cut":2,"lines":1,"summary":"so far","first_line":2,"mid_turn":false,"content":"line"}"#,
        ] {
            let view: LedgerView = serde_json::from_str(text).unwrap();
            assert_eq!(serde_json::to_string(&view).unwrap(), text);
        }
    }

    #[test]
    fn only_a_context_view_has_a_summary() {
        let full: LedgerView = serde_json::from_str(
            r#"{"mission":"m","operation":"G","updated_at":1.0,"cut":0,"lines":0,"bytes":0,"content":""}"#,
        )
        .unwrap();
        assert_eq!(full.summary(), None);
        let context: LedgerView = serde_json::from_str(
            r#"{"mission":"m","operation":"G","updated_at":1.0,"cut":0,"lines":0,"summary":"s","first_line":0,"mid_turn":true,"content":"c"}"#,
        )
        .unwrap();
        assert_eq!((context.summary(), context.content()), (Some("s"), "c"));
    }
}
