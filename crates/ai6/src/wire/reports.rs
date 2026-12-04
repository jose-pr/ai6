//! What a person sends to file, revise, assess and reopen a Report and to clear a subject, and
//! what the gateway answers, each declared once for Universal Exports and `ai6ctl`.

use serde::{Deserialize, Serialize};

use crate::directorates::m::knowledge::{KnowledgeBrief, KnowledgeView};
use crate::directorates::m::reports::{LinkFiling, ReportFiling, ReportView, TearlineFiling};
use crate::directorates::registry::reports::{Reliability, ReportClearance};

/// The body of `POST /v1/reports`: the scope to file in beside the Report as it is filed. It
/// repeats [`ReportFiling`]'s fields so that a field no filing has is refused (serde does not
/// refuse one beside a flattened struct).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileReport {
    /// `operation:ID`, `station:ID` or `m`.
    pub scope: String,
    /// One line naming it.
    pub title: String,
    /// What was observed.
    pub text: String,
    /// One line saying what it is for.
    #[serde(default)]
    pub summary: Option<String>,
    /// Free words a search and a facet use.
    #[serde(default)]
    pub topics: Vec<String>,
    /// A short label; `finding` when left out.
    #[serde(default)]
    pub kind: Option<String>,
    /// `info`, `warning` or `critical`; `info` when left out.
    #[serde(default)]
    pub severity: Option<String>,
    /// From the deployment's priorities.
    #[serde(default)]
    pub priority: Option<String>,
    /// When it needs an answer by, as Unix seconds.
    #[serde(default)]
    pub deadline: Option<f64>,
    /// When the information is from, as Unix seconds.
    #[serde(default)]
    pub information_from: Option<f64>,
    /// Who passed it on to the filer.
    #[serde(default)]
    pub sub_source: Option<String>,
    /// From the deployment's classifications; unset is the lowest.
    #[serde(default)]
    pub classification: Option<String>,
    /// From the deployment's handlings.
    #[serde(default)]
    pub handling: Option<String>,
    /// Each one a reader must be read in to.
    #[serde(default)]
    pub compartments: Vec<String>,
    /// What those cleared for its own marking read in the Report's place.
    #[serde(default)]
    pub tearline: Option<TearlineFiling>,
    /// What it is tied to.
    #[serde(default)]
    pub links: Vec<LinkFiling>,
}

impl FileReport {
    /// `filing` to be filed in `scope`.
    pub fn of(scope: String, filing: ReportFiling) -> Self {
        Self {
            scope,
            title: filing.title,
            text: filing.text,
            summary: filing.summary,
            topics: filing.topics,
            kind: filing.kind,
            severity: filing.severity,
            priority: filing.priority,
            deadline: filing.deadline,
            information_from: filing.information_from,
            sub_source: filing.sub_source,
            classification: filing.classification,
            handling: filing.handling,
            compartments: filing.compartments,
            tearline: filing.tearline,
            links: filing.links,
        }
    }

    /// The scope and the Report as it is filed.
    pub fn split(self) -> (String, ReportFiling) {
        let filing = ReportFiling {
            title: self.title,
            text: self.text,
            summary: self.summary,
            topics: self.topics,
            kind: self.kind,
            severity: self.severity,
            priority: self.priority,
            deadline: self.deadline,
            information_from: self.information_from,
            sub_source: self.sub_source,
            classification: self.classification,
            handling: self.handling,
            compartments: self.compartments,
            tearline: self.tearline,
            links: self.links,
        };
        (self.scope, filing)
    }
}

/// A revision of what is known: the next revision of a memory, tradecraft, rule or contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    /// The revision the person read.
    pub revision: u64,
    /// One line naming it.
    pub title: String,
    /// Full body text.
    pub text: String,
    /// One line saying what it is for.
    #[serde(default)]
    pub summary: Option<String>,
    /// Free words a search and a facet use.
    #[serde(default)]
    pub topics: Vec<String>,
    /// `None` leaves them as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compartments: Option<Vec<String>>,
}

/// What a person assesses a Report as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssessRequest {
    /// `mission`, `duplicate`, `related`, `no_action`, `awaiting`, `later` or `decision`; for a
    /// proposal of a known kind, `accepted` or `no_action`.
    pub assessment: String,
    /// Why, kept apart from the Report's own words.
    pub reason: String,
    /// For duplicate or related: the Report, Mission or evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    /// For mission: the Mission proposed or amended for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission: Option<String>,
    /// For mission: the Agent role the first run of a Source item takes, one of the roster's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// For awaiting or decision: what is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// For awaiting: who or what is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    /// For awaiting: how far the question goes, a handling mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// For later: what it waits for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// For awaiting (its deadline) or later (its date): seconds from now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_seconds: Option<u64>,
    /// `1` to `6`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credibility: Option<u8>,
    /// From the deployment's priorities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// The probability yardstick's word for what the Report says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likelihood: Option<String>,
    /// `high`, `moderate` or `low`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<String>,
}

/// Why a Report comes back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReopenRequest {
    /// Why.
    pub reason: String,
}

/// The body of a clearance grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// The highest classification the subject reads.
    pub classification: String,
}

/// Reply for `GET /v1/reports?scope=...|mission=...`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportListReply {
    /// The Reports, each as far as the person may see it.
    pub reports: Vec<ReportView>,
    /// The deployment's priorities.
    pub priorities: Vec<String>,
    /// The deployment's classifications.
    pub classifications: Vec<String>,
    /// The deployment's handlings.
    pub handlings: Vec<String>,
}

/// Reply for `GET /v1/reports?words=...`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportSearchReply {
    /// What matched.
    pub reports: Vec<KnowledgeBrief>,
    /// How many matched.
    pub total: usize,
}

/// Reply for `GET /v1/reports`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ListReportsReply {
    /// A scope's Reports.
    Scope(ReportListReply),
    /// What a search found.
    Search(ReportSearchReply),
}

/// Reply for `POST /v1/reports`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FiledReport {
    /// An observation.
    Observation(ReportView),
    /// A memory, tradecraft, rule or contact.
    Knowledge(Box<KnowledgeView>),
}

/// Reply for `DELETE /v1/reports/{id}` when a memory was removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ForgottenReply {
    /// It was removed.
    Forgotten {
        /// Its ID.
        forgotten: String,
    },
    /// A proposal to remove it waits.
    Knowledge(Box<KnowledgeView>),
}

/// Reply for `GET /v1/reports/{id}/versions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionsReply {
    /// Each revision.
    pub versions: Vec<KnowledgeView>,
}

/// How a source earns its rating, as a deployment sets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRuleReply {
    /// Reports needed before a rating.
    pub min_reports: u32,
    /// What counts.
    pub counts: Vec<String>,
    /// What confirms.
    pub confirms: Vec<String>,
    /// The share of confirmations each band needs.
    pub bands: Vec<u8>,
}

/// Reply for `GET /v1/reports/sources/{key}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceStandingReply {
    /// The source's key.
    pub source: String,
    /// `A` to `F`.
    pub reliability: Reliability,
    /// The share confirmed.
    pub rated: f64,
    /// Reports counted.
    pub counted: u32,
    /// Reports confirmed.
    pub confirmed: u32,
    /// The deployment's rule.
    pub rule: SourceRuleReply,
    /// The closed Reports behind it that the person may read.
    pub reports: Vec<ReportView>,
}

/// Reply for `GET /v1/reports/clearances`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClearancesReply {
    /// The deployment's classifications.
    pub classifications: Vec<String>,
    /// Each subject's clearance.
    pub clearances: Vec<ReportClearance>,
}

/// Reply for `DELETE /v1/reports/clearances/{subject}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokedReply {
    /// Whether the subject held one.
    pub revoked: bool,
}
