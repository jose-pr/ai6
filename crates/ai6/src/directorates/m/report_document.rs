//! A Report read back from its Markdown document: the front matter is its fields, the body its
//! text.
//!
//! The gateway writes the document (`GET /v1/reports/{id}/document`); this reads one again, from
//! a file a person wrote or one exported earlier. It reads the form, not the meaning: which keys
//! may be set, which only repeat what the gateway owns, and what a change is allowed to touch is
//! the gateway's to decide.

use coqui_aos::{Case, Settings, read_front_matter};
use serde::{Deserialize, Deserializer, Serialize};

use crate::directorates::m::reports::ReportSight;
use crate::directorates::registry::logbook::Severity;
use crate::directorates::registry::reports::{
    Reliability, ReportAssessment, ReportFiler, ReportLink, ReportProposes, ReportResolution,
    ReportScope, ReportState, Tearline,
};

fn some_non_null<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// The front matter fields accepted on a Report Markdown document: what the gateway owns and what
/// a filer may set. Unknown fields (including `credibility`) are refused.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportFrontMatter {
    /// Owned: the Report's ID.
    #[serde(default, deserialize_with = "some_non_null")]
    pub id: Option<String>,
    /// Owned: current revision number.
    #[serde(default, deserialize_with = "some_non_null")]
    pub revision: Option<u64>,
    /// Owned: creation time as Unix seconds.
    #[serde(default, deserialize_with = "some_non_null")]
    pub created: Option<f64>,
    /// Owned: last-updated time as Unix seconds.
    #[serde(default, deserialize_with = "some_non_null")]
    pub updated: Option<f64>,
    /// Owned: who made the current revision.
    #[serde(default)]
    pub updated_by: Option<String>,
    /// Owned: who or what filed the Report.
    #[serde(default, deserialize_with = "some_non_null")]
    pub filer: Option<ReportFiler>,
    /// Owned: source key.
    #[serde(default, deserialize_with = "some_non_null")]
    pub source: Option<String>,
    /// Owned: source reliability rating.
    #[serde(default, deserialize_with = "some_non_null")]
    pub reliability: Option<Reliability>,
    /// Owned: sight level shown at export.
    #[serde(default, deserialize_with = "some_non_null")]
    pub sight: Option<ReportSight>,
    /// Owned: whether not written by a person.
    #[serde(default, deserialize_with = "some_non_null")]
    pub untrusted: Option<bool>,
    /// Owned: whether an exposed Run wrote it.
    #[serde(default, deserialize_with = "some_non_null")]
    pub exposed: Option<bool>,
    /// Owned: proposal target.
    #[serde(default)]
    pub proposes: Option<ReportProposes>,
    /// Owned: current Report state.
    #[serde(default, deserialize_with = "some_non_null")]
    pub state: Option<ReportState>,
    /// Owned: assessment verdict details.
    #[serde(default)]
    pub assessment: Option<ReportAssessment>,
    /// Owned: resolution details.
    #[serde(default)]
    pub resolution: Option<ReportResolution>,
    /// Settable: Report scope.
    #[serde(default, deserialize_with = "some_non_null")]
    pub scope: Option<ReportScope>,
    /// Settable: Report kind.
    #[serde(default)]
    pub kind: Option<String>,
    /// Settable: Report title.
    #[serde(default, deserialize_with = "some_non_null")]
    pub title: Option<String>,
    /// Settable: one-line summary.
    #[serde(default)]
    pub summary: Option<String>,
    /// Settable: topics.
    #[serde(default)]
    pub topics: Option<Vec<String>>,
    /// Settable: severity.
    #[serde(default, deserialize_with = "some_non_null")]
    pub severity: Option<Severity>,
    /// Settable: priority name.
    #[serde(default)]
    pub priority: Option<String>,
    /// Settable: deadline as Unix seconds.
    #[serde(default)]
    pub deadline: Option<f64>,
    /// Settable: time the information is from, as Unix seconds.
    #[serde(default)]
    pub from: Option<f64>,
    /// Settable: who passed the information on to the filer.
    #[serde(default)]
    pub sub_source: Option<String>,
    /// Settable: classification marking.
    #[serde(default)]
    pub classification: Option<String>,
    /// Settable: handling marking.
    #[serde(default)]
    pub handling: Option<String>,
    /// Settable: compartments.
    #[serde(default)]
    pub compartments: Option<Vec<String>>,
    /// Settable: releasable tearline.
    #[serde(default)]
    pub tearline: Option<Tearline>,
    /// Settable: links to Missions, Reports, decisions or evidence.
    #[serde(default)]
    pub links: Option<Vec<ReportLink>>,
}

/// A Report document: its front matter as fields and its body as text.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportDocument {
    /// The front matter's typed fields, without `author`.
    pub fields: ReportFrontMatter,
    /// The text: the body, led by the author's own front matter when the export kept it under
    /// `author`.
    pub text: String,
}

/// Reads `markdown` as a Report document.
///
/// A body that opened with front matter of its own was exported as the front matter key `author`
/// (the author's words, as text); it is put back in front of the body, so the text is what was
/// filed.
///
/// # Errors
///
/// Why it is not a Report document: no front matter, front matter that does not read as a
/// mapping, a body cut short (`truncated: true`), an `author` that is not text, or unknown or
/// malformed front matter fields.
pub fn read(markdown: &str) -> Result<ReportDocument, String> {
    let read = read_front_matter(markdown.as_bytes(), &Settings::default());
    if read.case != Case::Mapping {
        return Err(match read.error {
            Some(error) => format!("the front matter does not read: {error}"),
            None => "a Report document opens with front matter between --- lines".to_owned(),
        });
    }
    let mut raw = read.data.unwrap_or_default();
    let offset = read
        .body_offset
        .filter(|offset| markdown.is_char_boundary(*offset))
        .unwrap_or(markdown.len());
    let body = &markdown[offset..];
    // One blank line separates the front matter from the body.
    let body = body
        .strip_prefix("\r\n")
        .or_else(|| body.strip_prefix('\n'))
        .unwrap_or(body);
    if matches!(
        raw.remove("truncated").map(serde_json::from_value::<bool>),
        Some(Ok(true))
    ) {
        return Err("this document was cut short; its text is not all there".to_owned());
    }
    let text = match raw
        .remove("author")
        .map(serde_json::from_value::<Option<String>>)
    {
        None | Some(Ok(None)) => body.to_owned(),
        Some(Ok(Some(author))) => {
            format!("---\n{}\n---\n{body}", author.trim_end_matches('\n'))
        }
        Some(Err(_)) => return Err("author is the body's own front matter, as text".to_owned()),
    };
    let fields: ReportFrontMatter = serde_json::from_value(raw.into())
        .map_err(|error| format!("the front matter does not read: {error}"))?;
    Ok(ReportDocument { fields, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_front_matter_is_the_fields_and_the_body_the_text() {
        let document = read(
            "---\nkind: \"tradecraft\"\ntopics: [\"a\",\"b\"]\nrevision: 3\n---\n\nFirst.\n\nSecond.",
        )
        .unwrap();
        assert_eq!(document.fields.kind.as_deref(), Some("tradecraft"));
        assert_eq!(document.fields.revision, Some(3));
        assert_eq!(
            document.fields.topics.as_deref(),
            Some(&["a".to_owned(), "b".to_owned()][..])
        );
        assert_eq!(document.text, "First.\n\nSecond.");
    }

    #[test]
    fn the_authors_own_front_matter_goes_back_in_front_of_the_body() {
        let document =
            read("---\nkind: \"memory\"\nauthor: |2\n  tags: x\n\n  more: y\n---\n\nBody").unwrap();
        assert_eq!(document.text, "---\ntags: x\n\nmore: y\n---\nBody");
    }

    #[test]
    fn what_is_not_a_whole_report_document_is_refused() {
        assert!(read("no front matter").is_err());
        assert!(read("---\nkind: [\n---\n\nx").is_err());
        assert!(read("---\ntruncated: true\n---\n\nx").is_err());
        assert!(read("---\nauthor: 3\n---\n\nx").is_err());
    }

    #[test]
    fn malformed_front_matter_field_is_refused() {
        assert!(read("---\nrevision: \"three\"\n---\n\nBody").is_err());
        assert!(read("---\nseverity: \"dire\"\n---\n\nBody").is_err());
    }

    #[test]
    fn fixed_markdown_report_document_reads_owned_and_settable_fields() {
        let doc = concat!(
            "---\n",
            "id: \"report-1\"\n",
            "scope: \"operation:G\"\n",
            "kind: \"tradecraft\"\n",
            "title: \"Guide\"\n",
            "summary: \"One line\"\n",
            "topics: [\"a\", \"b\"]\n",
            "source: \"person:alice\"\n",
            "filer: {\"type\":\"person\",\"person\":\"alice\"}\n",
            "sub_source: \"desk\"\n",
            "from: 100.5\n",
            "links: [{\"kind\":\"mission\",\"id\":\"G-1\"}]\n",
            "severity: \"warning\"\n",
            "reliability: \"A\"\n",
            "classification: \"restricted\"\n",
            "handling: \"operation\"\n",
            "compartments: [\"KESTREL\"]\n",
            "tearline: {\"text\":\"safe\",\"classification\":\"unclassified\",\"compartments\":[\"KESTREL\"]}\n",
            "priority: \"high\"\n",
            "deadline: 200.0\n",
            "state: \"standing\"\n",
            "proposes: {\"target\":\"r0\",\"revision\":1}\n",
            "revision: 3\n",
            "updated_by: \"person:alice\"\n",
            "created: 10.0\n",
            "updated: 20.0\n",
            "exposed: false\n",
            "untrusted: false\n",
            "sight: \"content\"\n",
            "---\n\nBody.\n",
        );
        let parsed = read(doc).unwrap();
        assert_eq!(parsed.fields.id.as_deref(), Some("report-1"));
        assert_eq!(
            parsed.fields.scope,
            Some(ReportScope::Operation("G".to_owned()))
        );
        assert_eq!(parsed.fields.revision, Some(3));
        assert_eq!(
            parsed.fields.topics.as_deref(),
            Some(&["a".to_owned(), "b".to_owned()][..])
        );
        assert_eq!(parsed.text, "Body.\n");
    }
}
