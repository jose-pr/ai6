//! Green ink records: an Agent's request to take one irreversible step, the decision on it,
//! and class authorisations (standing approvals of a kind of step).
//!
//! Every Station and Universal Exports read the same records, under the Registry lock:
//! `approvals/pending/OPERATION/ID.json` until a decision, then
//! `approvals/decided/OPERATION/ID.json`; `approvals/missions/OPERATION/MISSION.json` lists a
//! Mission's request IDs; `class-authorizations/OPERATION/ID.json` holds standing approvals. A
//! request that expired undecided stays decided as expired until a person re-arms it, which makes
//! it pending again.
//! Records are trusted like every other Registry record: the signer is whoever the writer
//! authenticated, and nothing is signed cryptographically.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use globset::Glob;
use guatiao::schema::read::{FieldRef, SchemaRef};
use guatiao::schema::{SchemaDoc, vocab};
use guatiao::value::read::bool_or;
use guatiao::{List, Map, TryAsRef, Value};
use guatiao_serde::{SerdeValue, Serializable};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use sha2::{Digest, Sha256};

use super::limits::ApprovalLimits;
use super::store::{FileRegistry, hex_digest, invalid_data, validate_registry_key};
use crate::bounds::Limit;
use crate::directorates::m::approvals::{ActionScope, clearance_at_least, valid_kind};
use crate::directorates::m::identity::{MissionId, RunId};

/// The signer of a request that expired without a decision.
pub const EXPIRY_SIGNER: &str = "expiry";

/// The `scope.kind` of an `ask_person` question: not a governed green ink step.
pub const QUESTION_KIND: &str = "question";

/// An Agent's JSON Schema for the questions a person answers.
#[derive(Debug, Clone)]
pub struct ApprovalForm(SchemaDoc);

impl ApprovalForm {
    /// The schema with its fields and annotations in declaration order.
    pub fn schema(&self) -> &SchemaDoc {
        &self.0
    }
}

impl From<SchemaDoc> for ApprovalForm {
    fn from(schema: SchemaDoc) -> Self {
        Self(schema)
    }
}

impl PartialEq for ApprovalForm {
    fn eq(&self, other: &Self) -> bool {
        // A retry of a revision can send the same object with a different key order.
        self.0 == other.0 || same_json(self, other)
    }
}

impl Serialize for ApprovalForm {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let schema = self.0.to_value().map_err(ser::Error::custom)?;
        Serializable::from(&schema).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ApprovalForm {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        SchemaDoc::from_value(&decode_approval_value(deserializer)?)
            .map(Self)
            .map_err(de::Error::custom)
    }
}

#[cfg(feature = "cables-mcp")]
impl schemars::JsonSchema for ApprovalForm {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AnyValue".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        // Keep the Cable tools' advertised argument schema. AI6 validates the supplied
        // schema against the approval policy when the Agent files the request.
        true.into()
    }
}

/// The person's answers, an object checked against the Agent's [`ApprovalForm`].
#[derive(Debug, Clone, Serialize)]
#[serde(transparent)]
pub struct ApprovalAnswers(SerdeValue);

impl ApprovalAnswers {
    /// The answers by field name, in the order they were supplied.
    pub fn as_map(&self) -> &Map {
        self.0.try_as_ref().expect("answers hold an object")
    }
}

impl Default for ApprovalAnswers {
    fn default() -> Self {
        Self(SerdeValue::new(Map::new().into()))
    }
}

impl PartialEq for ApprovalAnswers {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 || same_json(self, other)
    }
}

impl<'de> Deserialize<'de> for ApprovalAnswers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = decode_approval_value(deserializer)?;
        if TryAsRef::<Map>::try_as_ref(&value).is_none() {
            return Err(de::Error::custom("expected an object of form answers"));
        }
        Ok(Self(SerdeValue::new(value)))
    }
}

fn decode_approval_value<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
    // The JSON codec supplies the same key order and number representations as older
    // writers. Use Guatiao's default reader so data URI strings remain strings.
    let wire = crate::wire::OpaqueJson::deserialize(deserializer)?;
    guatiao_serde::from_serde(serde::de::IntoDeserializer::into_deserializer(
        wire.as_deserializer(),
    ))
    .map_err(de::Error::custom)
}

fn same_json(left: &impl Serialize, right: &impl Serialize) -> bool {
    match (serde_json::to_value(left), serde_json::to_value(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// An Agent's request to take one step that needs green ink.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRequest {
    /// `green-ink-` and the SHA-256 of the Operation, Run, scope and retry key.
    pub id: String,
    /// The Operation the Mission belongs to.
    pub operation: String,
    /// The Mission whose Agent asked.
    pub mission: MissionId,
    /// The Run that asked, bound to its authenticated tool endpoint.
    pub run: RunId,
    /// The Agent codename, supplied by AI6 rather than the request text.
    pub agent: String,
    /// The step.
    pub scope: ActionScope,
    /// Why the Agent asks, in its own words; shown to the signer, never audited.
    pub reason: String,
    /// When it asked, as Unix seconds.
    pub requested_at: f64,
    /// When the request expires as refused, as Unix seconds.
    pub expires_at: f64,
    /// For a Mission proposal (kind `proposal`), the role the proposed work asks for; a class
    /// authorisation covers it only when it is the parent Mission's role or one the class
    /// authorisation lists in `proposed_roles`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_role: Option<String>,
    /// Who last re-opened it after it expired undecided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rearmed: Option<Rearming>,
    /// What the request is about, for the signer to open; the Agent's own words and addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ApprovalLink>,
    /// Which revision of the request this is: 1, then one more each time the Agent asks again
    /// after a person sent it back.
    #[serde(default = "first_revision", skip_serializing_if = "is_first_revision")]
    pub revision: u32,
    /// The revisions before this one, oldest first, as they were asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<Revision>,
    /// What the person and the Agent said about the request, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thread: Vec<ThreadEntry>,
    /// Who is to act next; the Mission waits for a person only while it is them.
    #[serde(default, skip_serializing_if = "Awaiting::is_person")]
    pub awaiting: Awaiting,
    /// Options the Agent offered for this request; when non-empty, approving picks one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<ApprovalOption>,
    /// Whether this is an `ask_person` question with no green ink step behind it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub question: bool,
    /// Short heading for an `ask_person` question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// A JSON Schema (`guatiao-intake` form) asking questions to be answered by the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<ApprovalForm>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn first_revision() -> u32 {
    1
}

fn is_first_revision(revision: &u32) -> bool {
    *revision == 1
}

/// Who a pending request waits for.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Awaiting {
    /// A person decides, or answers.
    #[default]
    Person,
    /// The Agent answers a person's notes or message; its Mission works meanwhile.
    Agent,
}

impl Awaiting {
    fn is_person(&self) -> bool {
        *self == Self::Person
    }

    /// The wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Agent => "agent",
        }
    }
}

/// A revision of a request that a person sent back, kept as it was asked.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    /// Its number.
    pub revision: u32,
    /// The Agent's reason then.
    pub reason: String,
    /// The step's target then.
    pub target: String,
    /// The links then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ApprovalLink>,
    /// The options offered then, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<ApprovalOption>,
    /// The form schema asked then, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<ApprovalForm>,
    /// When it was asked, as Unix seconds.
    pub at: f64,
}

/// What a thread entry is.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadKind {
    /// A person's notes sending the request back to be asked again.
    Rework,
    /// A person's message, to be answered by the Agent.
    Say,
    /// The Agent's answer.
    Reply,
}

/// One message on a request.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadEntry {
    /// What it is.
    pub kind: ThreadKind,
    /// The authenticated person, or the Agent's codename.
    pub by: String,
    /// When, as Unix seconds.
    pub at: f64,
    /// The words; an Agent's are untrusted like its reason.
    pub text: String,
    /// The revision it was said about.
    pub revision: u32,
    /// For a person's entry, when the Agent was told, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_at: Option<f64>,
}

/// A change to a pending request: a person sends it back or talks about it, or the Agent
/// answers or asks again. See [`ApprovalStore::amend_approval`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum Amendment {
    /// A person's notes: the step is not approved and the Agent may ask again.
    Rework {
        /// The authenticated person.
        by: String,
        /// What to change.
        note: String,
        /// When, as Unix seconds.
        at: f64,
    },
    /// A person's message for the Agent to answer.
    Say {
        /// The authenticated person.
        by: String,
        /// What they say.
        text: String,
        /// When, as Unix seconds.
        at: f64,
    },
    /// The Agent's answer on the request.
    Reply {
        /// The Agent's codename.
        by: String,
        /// What it says.
        text: String,
        /// When, as Unix seconds.
        at: f64,
    },
    /// The Agent asks again after being sent back: the next revision.
    Revise(Revising),
    /// The Agent was told what the person said since it was last told.
    Told {
        /// When, as Unix seconds.
        at: f64,
    },
}

/// The Agent's next revision of a request.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct Revising {
    /// The Run asking again.
    pub run: RunId,
    /// The new reason.
    pub reason: String,
    /// The new target of the step; its kind stays.
    pub target: String,
    /// The new links.
    pub links: Vec<ApprovalLink>,
    /// The new options offered, if any.
    pub options: Vec<ApprovalOption>,
    /// The new form schema, if any.
    pub form: Option<ApprovalForm>,
    /// When it asks, as Unix seconds.
    pub at: f64,
    /// When the revision expires as refused, as Unix seconds.
    pub expires_at: f64,
}

impl Revising {
    /// The next revision, asked by `run` at `at` and waiting until `expires_at`.
    pub fn new(
        run: RunId,
        reason: impl Into<String>,
        target: impl Into<String>,
        links: Vec<ApprovalLink>,
        at: f64,
        expires_at: f64,
    ) -> Self {
        Self {
            run,
            reason: reason.into(),
            target: target.into(),
            links,
            options: Vec::new(),
            form: None,
            at,
            expires_at,
        }
    }

    /// Sets the options offered on the revised request.
    #[must_use]
    pub fn with_options(mut self, options: Vec<ApprovalOption>) -> Self {
        self.options = options;
        self
    }

    /// Sets the form schema on the revised request.
    #[must_use]
    pub fn with_form(mut self, form: Option<ApprovalForm>) -> Self {
        self.form = form;
        self
    }
}

/// One plan an Agent offers on a green ink request; approving picks one.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalOption {
    /// Short identifier unique within the request.
    pub id: String,
    /// Short title shown to the signer.
    pub title: String,
    /// Markdown detail explaining this plan (the Agent's own words).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// The step target this option covers if approved.
    pub target: String,
}

impl ApprovalOption {
    /// An option `id` with `title`, Markdown `detail` and step `target`.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
        target: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            detail: detail.into(),
            target: target.into(),
        }
    }

    fn validate(&self, kind: &str, limits: &ApprovalLimits) -> io::Result<()> {
        validate_registry_key(&self.id)?;
        if !limits.name_bytes.allows(self.id.len()) {
            return Err(invalid_input(&format!(
                "an option's id must be at most {} bytes",
                limits.name_bytes
            )));
        }
        if !valid_text(&self.title, limits.signer_bytes, false) {
            return Err(invalid_input(&format!(
                "an option's title must be 1 to {} bytes without control characters",
                limits.signer_bytes
            )));
        }
        if !self.detail.is_empty() && !valid_text(&self.detail, limits.reason_bytes, true) {
            return Err(invalid_input(&format!(
                "an option's detail must be at most {} bytes without control characters other than newlines",
                limits.reason_bytes
            )));
        }
        ActionScope::try_new(kind, &self.target)?;
        Ok(())
    }
}

/// An address an Agent gives with a request: a pull request, a build, a ticket.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalLink {
    /// What to call it.
    pub label: String,
    /// The `https` address.
    pub url: String,
}

impl ApprovalLink {
    /// A link to `url` called `label`.
    pub fn new(label: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            url: url.into(),
        }
    }

    fn validate(&self, limits: &ApprovalLimits) -> io::Result<()> {
        if !valid_text(&self.label, limits.link_label_bytes, false) {
            return Err(invalid_input(&format!(
                "a link's label must be 1 to {} bytes without control characters",
                limits.link_label_bytes
            )));
        }
        if !limits.link_url_bytes.allows(self.url.len()) || !is_plain_https(&self.url) {
            return Err(invalid_input(&format!(
                "a link's address must be https, name a host and carry no credentials, in at \
                 most {} bytes",
                limits.link_url_bytes
            )));
        }
        Ok(())
    }
}

/// Whether `url` is an `https` address with a host. A signer reads where a link goes from its
/// host, so credentials, which can put another name there, and what browsers read as a slash are
/// refused, as are spaces and control characters, which no address needs.
fn is_plain_https(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty()
        && !authority.contains('@')
        && !url.chars().any(|character| {
            character.is_control() || character.is_whitespace() || character == '\\'
        })
}

/// A person's re-opening of a request that expired undecided.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rearming {
    /// The authenticated person.
    pub by: String,
    /// When, as Unix seconds.
    pub at: f64,
    /// Why, in their words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// When the Mission's Station took it up, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_at: Option<f64>,
}

impl Rearming {
    /// `by`'s re-opening at `at`, for the reason in `note`.
    pub fn new(by: impl Into<String>, at: f64, note: Option<String>) -> Self {
        Self {
            by: by.into(),
            at,
            note,
            told_at: None,
        }
    }
}

impl ApprovalRequest {
    /// Adds what the request is about, for the signer to open.
    #[must_use]
    pub fn with_links(mut self, links: Vec<ApprovalLink>) -> Self {
        self.links = links;
        self
    }

    /// Offers plans for the signer to choose between when approving.
    #[must_use]
    pub fn with_options(mut self, options: Vec<ApprovalOption>) -> Self {
        self.options = options;
        self
    }

    /// Attaches a `guatiao-intake` form schema to be answered by the person.
    #[must_use]
    pub fn with_form(mut self, form: ApprovalForm) -> Self {
        self.form = Some(form);
        self
    }

    /// Marks this request as an `ask_person` question with `title`, with no green ink step.
    #[must_use]
    pub fn asking_question(mut self, title: impl Into<String>) -> Self {
        self.question = true;
        self.title = Some(title.into());
        self
    }

    /// Names the role a proposed Mission asks for.
    #[must_use]
    pub fn proposing_role(mut self, role: Option<String>) -> Self {
        self.proposed_role = role;
        self
    }

    /// A request with an identity derived from the Run, the scope and a retry key, so
    /// asking again with the same key finds the same request. Its times are set by
    /// [`ApprovalRequest::expiring`].
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an Operation or Agent that is not a Registry key, an empty reason or
    /// retry key or one longer than `limits` allows, or a scope out of bounds.
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        operation: impl Into<String>,
        mission: MissionId,
        run: RunId,
        agent: impl Into<String>,
        scope: ActionScope,
        reason: impl Into<String>,
        idempotency_key: &str,
        limits: &ApprovalLimits,
    ) -> io::Result<Self> {
        let operation = operation.into();
        if !valid_text(idempotency_key, limits.idempotency_key_bytes, false) {
            return Err(invalid_input(&format!(
                "the idempotency key must be 1 to {} bytes without control characters",
                limits.idempotency_key_bytes
            )));
        }
        let mut digest = Sha256::new();
        for component in [
            operation.as_bytes(),
            run.as_str().as_bytes(),
            scope.kind.as_bytes(),
            scope.target.as_bytes(),
            idempotency_key.as_bytes(),
        ] {
            digest.update((component.len() as u64).to_be_bytes());
            digest.update(component);
        }
        let request = Self {
            id: format!("green-ink-{}", hex_digest(&digest.finalize())),
            operation,
            mission,
            run,
            agent: agent.into(),
            scope,
            reason: reason.into(),
            requested_at: 0.0,
            expires_at: 0.0,
            proposed_role: None,
            rearmed: None,
            links: Vec::new(),
            revision: 1,
            earlier: Vec::new(),
            thread: Vec::new(),
            awaiting: Awaiting::Person,
            options: Vec::new(),
            question: false,
            title: None,
            form: None,
        };
        request.validate_fields(limits)?;
        Ok(request)
    }

    /// Sets when the request was made and how long it waits for a decision.
    #[must_use]
    pub fn expiring(mut self, requested_at: f64, ttl: Duration) -> Self {
        self.requested_at = requested_at;
        self.expires_at = requested_at + ttl.as_secs_f64();
        self
    }

    fn validate_fields(&self, limits: &ApprovalLimits) -> io::Result<()> {
        validate_registry_key(&self.id)?;
        validate_registry_key(&self.operation)?;
        validate_registry_key(&self.agent)?;
        self.scope.validate()?;
        if !valid_text(&self.reason, limits.reason_bytes, true) {
            return Err(invalid_input(&format!(
                "the reason must be 1 to {} bytes without control characters other than newlines",
                limits.reason_bytes
            )));
        }
        if !limits.links.allows(self.links.len()) {
            return Err(invalid_input(&format!(
                "a request carries at most {} links",
                limits.links
            )));
        }
        for link in &self.links {
            link.validate(limits)?;
        }
        if !limits.options.allows(self.options.len()) {
            return Err(invalid_input(&format!(
                "a request offers at most {} options (registry.limits.approvals options)",
                limits.options
            )));
        }
        let mut seen = BTreeSet::new();
        for option in &self.options {
            option.validate(&self.scope.kind, limits)?;
            if !seen.insert(option.id.as_str()) {
                return Err(invalid_input(&format!(
                    "option {:?} appears more than once on the request",
                    option.id
                )));
            }
        }
        if self.question {
            let title = self.title.as_deref().unwrap_or("");
            if !valid_text(title, limits.signer_bytes, false) {
                return Err(invalid_input(&format!(
                    "a question's title must be 1 to {} bytes without control characters",
                    limits.signer_bytes
                )));
            }
            if !self.options.is_empty() {
                return Err(invalid_input("a question does not offer step options"));
            }
            if self.form.is_none() {
                return Err(invalid_input("a question requires a form"));
            }
        }
        if let Some(form) = &self.form {
            validate_form_schema(form, limits)?;
        }
        Ok(())
    }

    pub(crate) fn validate(&self, limits: &ApprovalLimits) -> io::Result<()> {
        self.validate_fields(limits)?;
        if !(self.requested_at.is_finite()
            && self.requested_at > 0.0
            && self.expires_at.is_finite()
            && self.expires_at > self.requested_at)
        {
            return Err(invalid_input(
                "a request needs a positive time and an expiry after it",
            ));
        }
        Ok(())
    }
}

/// What became of a request.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// A person or a class authorisation approved the step.
    Approved,
    /// A person refused it.
    Rejected,
    /// No one decided before the request expired; it counts as refused.
    Expired,
}

impl Decision {
    /// The wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Expired => "expired",
        }
    }
}

/// Who withdrew an approval or class authorisation, when and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revocation {
    /// The authenticated person.
    pub by: String,
    /// When, as Unix seconds.
    pub at: f64,
    /// Why, in their words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Revocation {
    /// `by`'s withdrawal at `at`, for the reason in `note`.
    pub fn new(by: impl Into<String>, at: f64, note: Option<String>) -> Self {
        Self {
            by: by.into(),
            at,
            note,
        }
    }
}

/// A decision on one request.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// The request decided.
    pub request: ApprovalRequest,
    /// The outcome.
    pub decision: Decision,
    /// The authenticated person who signed, `class:ID` for a class authorisation, or
    /// [`EXPIRY_SIGNER`].
    pub signer: String,
    /// When it was decided, as Unix seconds.
    pub at: f64,
    /// When an approval stops covering the step, as Unix seconds; unset otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<f64>,
    /// What the signer told the Agent, such as why a request was refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Set when an approval was withdrawn before it expired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<Revocation>,
    /// When the Station told the Agent, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notified_at: Option<f64>,
    /// When a green ink credential was leased against it, as Unix seconds; an approval unlocks
    /// one lease, on any Station, ever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spent_at: Option<f64>,
    /// When a gate first found the approval covering a step, as Unix seconds. An approval that
    /// lapses with neither this nor `spent_at` set was never used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_at: Option<f64>,
    /// Which offered option was approved, when the request offered options.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    /// Typed answers the person gave to the request's `form`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<ApprovalAnswers>,
}

impl Approval {
    /// Whether the approval covers its step at `now`: approved, not revoked, not expired.
    pub fn is_live(&self, now: f64) -> bool {
        self.decision == Decision::Approved
            && self.revoked.is_none()
            && self.expires_at.is_some_and(|expires| expires > now)
    }
}

/// A person's decision, as handed to [`ApprovalStore::decide_approval`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct Ruling {
    /// Approved or rejected.
    pub decision: Decision,
    /// The authenticated person.
    pub signer: String,
    /// When, as Unix seconds.
    pub at: f64,
    /// When an approval stops covering the step.
    pub expires_at: Option<f64>,
    /// What to tell the Agent.
    pub note: Option<String>,
    /// Which offered option the person approved, when the request offered options.
    pub option: Option<String>,
    /// Typed answers the person gave to the request's `form`, if any.
    pub answers: Option<ApprovalAnswers>,
}

impl Ruling {
    /// Approves until `expires_at`.
    pub fn approve(signer: impl Into<String>, at: f64, expires_at: f64) -> Self {
        Self {
            decision: Decision::Approved,
            signer: signer.into(),
            at,
            expires_at: Some(expires_at),
            note: None,
            option: None,
            answers: None,
        }
    }

    /// Refuses, optionally saying why.
    pub fn reject(signer: impl Into<String>, at: f64, note: Option<String>) -> Self {
        Self {
            decision: Decision::Rejected,
            signer: signer.into(),
            at,
            expires_at: None,
            note,
            option: None,
            answers: None,
        }
    }

    /// Adds a note for the Agent.
    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Approves the offered option `option`.
    #[must_use]
    pub fn with_option(mut self, option: impl Into<String>) -> Self {
        self.option = Some(option.into());
        self
    }

    /// Attaches validated form `answers` from the person.
    #[must_use]
    pub fn with_answers(mut self, answers: ApprovalAnswers) -> Self {
        self.answers = Some(answers);
        self
    }
}

/// A request waiting for a decision, or its decision.
#[derive(Debug, Clone, PartialEq)]
// A decision carries its whole request; boxing it would change every match on this public enum.
#[allow(clippy::large_enum_variant)]
pub enum ApprovalStatus {
    /// No decision yet.
    Pending(ApprovalRequest),
    /// Decided, or expired.
    Decided(Approval),
}

impl ApprovalStatus {
    /// The request either way.
    pub fn request(&self) -> &ApprovalRequest {
        match self {
            Self::Pending(request) => request,
            Self::Decided(approval) => &approval.request,
        }
    }

    /// `pending`, or the decision's spelling.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Pending(_) => "pending",
            Self::Decided(approval) => approval.decision.as_str(),
        }
    }
}

/// A standing approval of a kind of step: matching requests are approved without asking, until
/// it expires, runs out of uses or is revoked.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassAuthorization {
    /// `class-` and a random identity.
    pub id: String,
    /// The Operation it applies to.
    pub operation: String,
    /// The step kinds it covers.
    pub kinds: Vec<String>,
    /// A glob the request's target must match, such as `origin:refs/heads/ai6/*`.
    pub target_pattern: String,
    /// Agent codenames it covers; `*` is every Agent.
    #[serde(default)]
    pub agents: Vec<String>,
    /// Roles it covers: a Mission for one of them is covered whatever its Agent.
    #[serde(default)]
    pub roles: Vec<String>,
    /// The lowest Agent clearance it covers.
    pub clearance_min: String,
    /// How many requests it may approve; unlimited when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    /// How many it has approved.
    #[serde(default)]
    pub uses: u32,
    /// When it stops applying, as Unix seconds.
    pub expires_at: f64,
    /// The authenticated person who granted it.
    pub signer: String,
    /// When it was granted, as Unix seconds.
    pub created_at: f64,
    /// Set when it was withdrawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<Revocation>,
    /// For kind `proposal`: roles a proposed Mission may ask for besides its parent Mission's
    /// own role. Empty: only the parent's role, or none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposed_roles: Vec<String>,
}

impl ClassAuthorization {
    /// The roles, besides the parent Mission's own, a proposal it covers may ask for.
    #[must_use]
    pub fn for_proposed_roles(mut self, roles: Vec<String>) -> Self {
        self.proposed_roles = roles;
        self
    }

    /// Whether a request may use it: one that proposes no role, its parent Mission's own
    /// role (`role`) or one listed in `proposed_roles`.
    pub fn allows_proposed_role(&self, request: &ApprovalRequest, role: Option<&str>) -> bool {
        match request.proposed_role.as_deref() {
            None => true,
            Some(proposed) => {
                role == Some(proposed)
                    || self.proposed_roles.iter().any(|listed| listed == proposed)
            }
        }
    }

    /// A class authorisation of `kinds` on targets matching `target_pattern`, covering no
    /// Agent until [`ClassAuthorization::for_agents`] or [`ClassAuthorization::for_roles`]
    /// names some, for clearance `field` and above.
    pub fn new(
        operation: impl Into<String>,
        kinds: Vec<String>,
        target_pattern: impl Into<String>,
        signer: impl Into<String>,
        created_at: f64,
        expires_at: f64,
    ) -> Self {
        Self {
            id: format!("class-{}", uuid::Uuid::new_v4().simple()),
            operation: operation.into(),
            kinds,
            target_pattern: target_pattern.into(),
            agents: Vec::new(),
            roles: Vec::new(),
            clearance_min: "field".to_owned(),
            max_uses: None,
            uses: 0,
            expires_at,
            signer: signer.into(),
            created_at,
            revoked: None,
            proposed_roles: Vec::new(),
        }
    }

    /// The Agents it covers; `*` covers every Agent.
    #[must_use]
    pub fn for_agents(mut self, agents: Vec<String>) -> Self {
        self.agents = agents;
        self
    }

    /// The roles it covers.
    #[must_use]
    pub fn for_roles(mut self, roles: Vec<String>) -> Self {
        self.roles = roles;
        self
    }

    /// The lowest clearance it covers.
    #[must_use]
    pub fn with_clearance_min(mut self, clearance: impl Into<String>) -> Self {
        self.clearance_min = clearance.into();
        self
    }

    /// How many requests it may approve.
    #[must_use]
    pub fn with_max_uses(mut self, uses: u32) -> Self {
        self.max_uses = Some(uses);
        self
    }

    /// Whether it still approves: not revoked, not expired, uses left.
    pub fn is_live(&self, now: f64) -> bool {
        self.revoked.is_none()
            && self.expires_at > now
            && self.max_uses.is_none_or(|max| self.uses < max)
    }

    /// Whether it covers a request from `agent`, on a Mission for `role`, at `clearance`.
    pub fn covers(
        &self,
        agent: &str,
        role: Option<&str>,
        clearance: &str,
        scope: &ActionScope,
    ) -> bool {
        let named = |listed: &String| listed == "*" || listed == agent;
        let who = self.agents.iter().any(named)
            || role.is_some_and(|role| self.roles.iter().any(|listed| listed == role));
        who && clearance_at_least(clearance, &self.clearance_min)
            && self.kinds.contains(&scope.kind)
            && Glob::new(&self.target_pattern)
                .is_ok_and(|glob| glob.compile_matcher().is_match(&scope.target))
    }

    /// Checks the bounds of a record before it is stored.
    ///
    /// # Errors
    ///
    /// `InvalidInput` naming what is wrong: no kinds or an invalid one, a pattern that is not
    /// a glob, neither Agents nor roles, an unknown clearance, a non-positive use limit, an
    /// expiry not after the grant, or more entries or longer text than `limits` allows.
    pub fn validate(&self, limits: &ApprovalLimits) -> io::Result<()> {
        validate_registry_key(&self.id)?;
        validate_registry_key(&self.operation)?;
        let entries = limits.class_entries;
        if self.kinds.is_empty()
            || !entries.allows(self.kinds.len())
            || !self.kinds.iter().all(|kind| valid_kind(kind))
        {
            return Err(invalid_input(&format!(
                "a class authorisation names 1 to {entries} valid step kinds"
            )));
        }
        if !valid_text(&self.target_pattern, limits.pattern_bytes, false)
            || Glob::new(&self.target_pattern).is_err()
        {
            return Err(invalid_input(&format!(
                "the target pattern must be a glob of 1 to {} bytes",
                limits.pattern_bytes
            )));
        }
        let names = self.agents.iter().chain(&self.roles);
        if (self.agents.is_empty() && self.roles.is_empty())
            || !entries.allows(self.agents.len())
            || !entries.allows(self.roles.len())
            || names
                .clone()
                .any(|name| !valid_text(name, limits.name_bytes, false))
        {
            return Err(invalid_input(&format!(
                "a class authorisation covers 1 to {entries} Agents or roles"
            )));
        }
        if !entries.allows(self.proposed_roles.len())
            || self
                .proposed_roles
                .iter()
                .any(|name| !valid_text(name, limits.name_bytes, false))
        {
            return Err(invalid_input(&format!(
                "a class authorisation lists at most {entries} proposed roles"
            )));
        }
        if !clearance_at_least(&self.clearance_min, "desk") {
            return Err(invalid_input("clearance_min must be desk, field or 00"));
        }
        if self.max_uses == Some(0) {
            return Err(invalid_input("max_uses must be at least 1"));
        }
        if !valid_text(&self.signer, limits.signer_bytes, false) {
            return Err(invalid_input(&format!(
                "the signer must be 1 to {} bytes",
                limits.signer_bytes
            )));
        }
        if !(self.created_at.is_finite()
            && self.created_at > 0.0
            && self.expires_at.is_finite()
            && self.expires_at > self.created_at)
        {
            return Err(invalid_input(
                "a class authorisation needs a positive grant time and an expiry after it",
            ));
        }
        Ok(())
    }
}

impl FileRegistry {
    fn read_json<T: for<'de> Deserialize<'de>>(&self, path: &Path) -> io::Result<Option<T>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !self
            .current_limits()
            .approvals
            .record_bytes
            .allows(bytes.len())
        {
            return Err(invalid_data("green ink record exceeds the size limit"));
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| invalid_data(format!("invalid green ink record: {error}")))
    }

    fn write_json(&self, path: &Path, value: &impl Serialize) -> io::Result<()> {
        let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
        if !self
            .current_limits()
            .approvals
            .record_bytes
            .allows(bytes.len())
        {
            return Err(invalid_data("green ink record exceeds the size limit"));
        }
        self.write_atomic(path, &bytes)
    }

    fn approvals_dir(&self, state: &str, operation: &str) -> PathBuf {
        self.root.join("approvals").join(state).join(operation)
    }

    fn mission_index(&self, operation: &str, mission: &str) -> PathBuf {
        self.approvals_dir("missions", operation)
            .join(format!("{mission}.json"))
    }

    fn class_dir(&self, operation: &str) -> PathBuf {
        self.root.join("class-authorizations").join(operation)
    }

    fn class_authorizations_locked(&self, operation: &str) -> io::Result<Vec<ClassAuthorization>> {
        let mut records = Vec::new();
        for path in json_files(&self.class_dir(operation))? {
            if let Ok(Some(record)) = self.read_json::<ClassAuthorization>(&path)
                && record.operation == operation
            {
                records.push(record);
            }
        }
        records.sort_by(|left, right| {
            left.created_at
                .total_cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(records)
    }

    /// The record of `id`, expiring a pending request at `now`; `now` of zero never expires.
    fn status_locked(
        &self,
        operation: &str,
        id: &str,
        now: f64,
    ) -> io::Result<Option<ApprovalStatus>> {
        let file = format!("{id}.json");
        if let Some(approval) =
            self.read_json::<Approval>(&self.approvals_dir("decided", operation).join(&file))?
        {
            return Ok(Some(ApprovalStatus::Decided(approval)));
        }
        let Some(request) = self
            .read_json::<ApprovalRequest>(&self.approvals_dir("pending", operation).join(&file))?
        else {
            return Ok(None);
        };
        if now > 0.0 && request.expires_at <= now {
            return self
                .expire_locked(&request)
                .map(|approval| Some(ApprovalStatus::Decided(approval)));
        }
        Ok(Some(ApprovalStatus::Pending(request)))
    }

    fn mission_approvals_locked(
        &self,
        operation: &str,
        mission: &str,
        now: f64,
    ) -> io::Result<Vec<ApprovalStatus>> {
        let ids = self
            .read_json::<Vec<String>>(&self.mission_index(operation, mission))?
            .unwrap_or_default();
        let mut statuses = Vec::new();
        for id in ids {
            if validate_registry_key(&id).is_ok()
                && let Some(status) = self.status_locked(operation, &id, now)?
            {
                statuses.push(status);
            }
        }
        Ok(statuses)
    }

    fn expire_locked(&self, request: &ApprovalRequest) -> io::Result<Approval> {
        let approval = expired(request);
        self.settle_locked(&approval)?;
        Ok(approval)
    }

    /// Writes the decision, then removes the pending request.
    fn settle_locked(&self, approval: &Approval) -> io::Result<()> {
        let operation = &approval.request.operation;
        let file = format!("{}.json", approval.request.id);
        self.write_json(
            &self.approvals_dir("decided", operation).join(&file),
            approval,
        )?;
        match fs::remove_file(self.approvals_dir("pending", operation).join(&file)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn index_locked(&self, request: &ApprovalRequest) -> io::Result<()> {
        let path = self.mission_index(&request.operation, request.mission.as_str());
        let mut ids = self.read_json::<Vec<String>>(&path)?.unwrap_or_default();
        if ids.contains(&request.id) {
            return Ok(());
        }
        let most = self.current_limits().approvals.mission_requests;
        if !most.allows(ids.len() + 1) {
            return Err(invalid_data(format!(
                "the Mission has made {most} green ink requests"
            )));
        }
        ids.push(request.id.clone());
        self.write_json(&path, &ids)
    }

    /// Removes every green ink request of `mission`, pending or decided, and its index, under
    /// the lock the caller holds. Returns how many requests there were.
    pub(super) fn purge_approvals_locked(&self, operation: &str, mission: &str) -> io::Result<u64> {
        validate_registry_key(operation)?;
        validate_registry_key(mission)?;
        let index = self.mission_index(operation, mission);
        let ids = self.read_json::<Vec<String>>(&index)?.unwrap_or_default();
        let mut removed = 0;
        for id in ids {
            if validate_registry_key(&id).is_err() {
                continue;
            }
            let file = format!("{id}.json");
            let decided = super::store::remove_existing(
                &self.approvals_dir("decided", operation).join(&file),
            )?;
            let pending = super::store::remove_existing(
                &self.approvals_dir("pending", operation).join(&file),
            )?;
            removed += u64::from(decided || pending);
        }
        super::store::remove_existing(&index)?;
        Ok(removed)
    }
}

/// The first open green ink request for a Mission, excluding questions.
pub(crate) fn first_open_decision(
    statuses: &[ApprovalStatus],
    waiting_for_person: bool,
) -> Option<&ApprovalRequest> {
    statuses
        .iter()
        .filter_map(|status| match status {
            ApprovalStatus::Pending(request)
                if !request.question
                    && (!waiting_for_person || request.awaiting == Awaiting::Person) =>
            {
                Some(request)
            }
            _ => None,
        })
        .min_by(|left, right| {
            left.requested_at
                .total_cmp(&right.requested_at)
                .then_with(|| left.id.cmp(&right.id))
        })
}

/// Why this Mission's route cannot start while its decision is with a person.
pub(crate) fn decision_pause(
    registry: &(impl ApprovalStore + ?Sized),
    operation: &str,
    mission: &str,
    now: f64,
) -> io::Result<Option<String>> {
    Ok(
        first_open_decision(&registry.mission_approvals(operation, mission, now)?, true)
            .map(|request| format!("paused: decision {} is open", request.id)),
    )
}

/// Green ink: approval requests, decisions and class authorisations.
pub trait ApprovalStore {
    /// Stores a request for green ink. Asking again with the same identity returns the
    /// record as it stands, pending or decided.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a request out of bounds or without times; `InvalidData` when the
    /// Operation already has 1,000 pending requests or the Mission 64 requests; I/O errors
    /// otherwise.
    fn request_approval(&self, request: &ApprovalRequest) -> io::Result<ApprovalStatus> {
        self.file_approval(request, false).map(|(status, _)| status)
    }

    /// Stores a request and reports whether it was newly filed. When `coalesce_incident`
    /// is set, checking for another open decision of this Mission and filing are atomic.
    /// Person questions are separate from green ink decisions.
    ///
    /// # Errors
    ///
    /// As [`ApprovalStore::request_approval`].
    fn file_approval(
        &self,
        request: &ApprovalRequest,
        coalesce_incident: bool,
    ) -> io::Result<(ApprovalStatus, bool)>;

    /// One request and its decision, if any; a pending request past its expiry is recorded
    /// as expired first.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an identity that is not a Registry key; I/O errors otherwise.
    fn approval(&self, operation: &str, id: &str, now: f64) -> io::Result<Option<ApprovalStatus>>;

    /// Every request of `kind` in the Operation, pending or decided, in no order. A pending
    /// request past its expiry is still listed pending: the caller reads `expires_at`.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an Operation that is not a Registry key; I/O errors otherwise.
    /// Unreadable records are skipped.
    fn step_requests(&self, operation: &str, kind: &str) -> io::Result<Vec<ApprovalStatus>>;

    /// The Operation's requests waiting for a decision, oldest first. Requests past their
    /// expiry are recorded as expired and left out.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an Operation that is not a Registry key; I/O errors otherwise.
    /// Unreadable request files are skipped.
    fn pending_approvals(&self, operation: &str, now: f64) -> io::Result<Vec<ApprovalRequest>>;

    /// Every request a Mission's Agents made in the Operation, with its decision, in the order
    /// they were made. Requests past their expiry are recorded as expired first.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an identity that is not a Registry key; I/O errors otherwise.
    fn mission_approvals(
        &self,
        operation: &str,
        mission: &str,
        now: f64,
    ) -> io::Result<Vec<ApprovalStatus>>;

    /// The live approval that covers `scope` for a Mission, if one exists
    /// ([`ActionScope::covers`]).
    ///
    /// # Errors
    ///
    /// As [`ApprovalStore::mission_approvals`].
    fn live_approval(
        &self,
        operation: &str,
        mission: &str,
        scope: &ActionScope,
        now: f64,
    ) -> io::Result<Option<Approval>>;

    /// Decides a pending request. Repeating the same decision returns the record.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown request; `AlreadyExists` when it was decided otherwise or
    /// expired before `ruling.at`; `InvalidInput` for an approval without an expiry after
    /// `ruling.at`, a ruling that is not approve or reject, or an oversized note or signer.
    fn decide_approval(&self, operation: &str, id: &str, ruling: &Ruling) -> io::Result<Approval>;

    /// Withdraws an approval before it expires. Revoking again returns the record as it was
    /// first revoked.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown or undecided request; `AlreadyExists` when it was not
    /// approved; `InvalidInput` for an oversized note; I/O errors otherwise.
    fn revoke_approval(
        &self,
        operation: &str,
        id: &str,
        revocation: &Revocation,
    ) -> io::Result<Approval>;

    /// The Operation's requests that expired undecided at `since` or later, the newest first, up
    /// to `[registry.limits.approvals] expired_listed`. Requests past their expiry at `now` are
    /// recorded as expired first.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an Operation that is not a Registry key; I/O errors otherwise.
    /// Unreadable records are skipped.
    fn expired_approvals(&self, operation: &str, since: f64, now: f64)
    -> io::Result<Vec<Approval>>;

    /// The Operation's requests a person rejected at `since` or later, the newest first, up to
    /// `[registry.limits.approvals] expired_listed`. Reopening one takes it out of the list.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an Operation that is not a Registry key; I/O errors otherwise.
    fn rejected_approvals(&self, operation: &str, since: f64) -> io::Result<Vec<Approval>>;

    /// Re-opens a request that expired undecided: it is pending again until `expires_at`, as the
    /// same request, and the Mission's Station takes it up.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown request; `AlreadyExists` when a person decided it or it is still
    /// waiting; `InvalidInput` for an expiry not after `rearming.at` or an oversized note;
    /// `InvalidData` when the Operation already has its most pending requests; I/O errors
    /// otherwise.
    fn rearm_approval(
        &self,
        operation: &str,
        id: &str,
        rearming: &Rearming,
        expires_at: f64,
    ) -> io::Result<ApprovalRequest>;

    /// Changes a pending request: a person's notes or message, the Agent's answer or its next
    /// revision, or the mark that the Agent was told. The request stays pending, and its expiry
    /// is its own (a revision sets a new one). Returns the request as it now stands.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown request; `AlreadyExists` for one already decided or expired;
    /// `InvalidInput` for a message or revision out of bounds, or a revision of a request no
    /// one sent back.
    fn amend_approval(
        &self,
        operation: &str,
        id: &str,
        amendment: &Amendment,
        now: f64,
    ) -> io::Result<ApprovalRequest>;

    /// Records that the Mission's Station took up a re-armed request.
    ///
    /// # Errors
    ///
    /// `NotFound` for a request that is not pending; I/O errors otherwise.
    fn mark_rearming_told(&self, operation: &str, id: &str, at: f64) -> io::Result<()>;

    /// Records that the Agent was told of a decision.
    ///
    /// # Errors
    ///
    /// `NotFound` for a request without a decision; I/O errors otherwise.
    fn mark_approval_notified(&self, operation: &str, id: &str, at: f64) -> io::Result<()>;

    /// Records that a green ink credential was leased against an approval. `true` the first
    /// time; `false` when it was already spent, or is not a live approval at `at`, so a Station
    /// that loses the race gives its lease back.
    ///
    /// # Errors
    ///
    /// `NotFound` for a request without a decision; I/O errors otherwise.
    fn spend_approval(&self, operation: &str, id: &str, at: f64) -> io::Result<bool>;

    /// Records that a gate found the approval covering a step, the first time only.
    ///
    /// # Errors
    ///
    /// `NotFound` for a request without a decision; I/O errors otherwise.
    fn mark_approval_used(&self, operation: &str, id: &str, at: f64) -> io::Result<()>;

    /// The Operation's approvals that lapsed in `(since, now]` with no step ever taken under
    /// them: approved, not revoked, never used or spent. Oldest first.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an Operation that is not a Registry key; I/O errors otherwise.
    /// Unreadable records are skipped.
    fn lapsed_approvals(&self, operation: &str, since: f64, now: f64) -> io::Result<Vec<Approval>>;

    /// Approves a new request with the first live class authorisation that covers it, counting
    /// one use. `None` when none covers it, or when the request is already stored.
    ///
    /// `role` is the Mission's role and `clearance` the Agent's. The approval lasts as long as
    /// the class authorisation and counts as already told to the Agent.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a request out of bounds; I/O errors otherwise.
    fn approve_by_class(
        &self,
        request: &ApprovalRequest,
        role: Option<&str>,
        clearance: &str,
        now: f64,
    ) -> io::Result<Option<Approval>>;

    /// Stores a new class authorisation.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a record out of bounds; `AlreadyExists` when its identity is taken;
    /// `InvalidData` when the Operation already holds 1,000; I/O errors otherwise.
    fn put_class_authorization(&self, record: &ClassAuthorization) -> io::Result<()>;

    /// The Operation's class authorisations, oldest first, revoked and expired ones included.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an Operation that is not a Registry key; I/O errors otherwise.
    fn class_authorizations(&self, operation: &str) -> io::Result<Vec<ClassAuthorization>>;

    /// Withdraws a class authorisation. Revoking again returns the record.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown identity; I/O errors otherwise.
    fn revoke_class_authorization(
        &self,
        operation: &str,
        id: &str,
        by: &str,
        at: f64,
    ) -> io::Result<ClassAuthorization>;
}

impl ApprovalStore for FileRegistry {
    fn file_approval(
        &self,
        request: &ApprovalRequest,
        coalesce_incident: bool,
    ) -> io::Result<(ApprovalStatus, bool)> {
        request.validate(&self.current_limits().approvals)?;
        let _lock = self.lock()?;
        if let Some(status) = self.status_locked(&request.operation, &request.id, 0.0)? {
            return Ok((status, false));
        }
        if coalesce_incident && !request.question {
            let statuses = self.mission_approvals_locked(
                &request.operation,
                request.mission.as_str(),
                request.requested_at,
            )?;
            if let Some(first) = first_open_decision(&statuses, false) {
                return Ok((ApprovalStatus::Pending(first.clone()), false));
            }
        }
        let pending = self.approvals_dir("pending", &request.operation);
        let most = self.current_limits().approvals.pending;
        if !most.allows(count_json(&pending)? + 1) {
            return Err(invalid_data(format!(
                "the Operation has {most} requests waiting for green ink"
            )));
        }
        self.index_locked(request)?;
        self.write_json(&pending.join(format!("{}.json", request.id)), request)?;
        Ok((ApprovalStatus::Pending(request.clone()), true))
    }

    fn approval(&self, operation: &str, id: &str, now: f64) -> io::Result<Option<ApprovalStatus>> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        let _lock = self.lock()?;
        self.status_locked(operation, id, now)
    }

    fn pending_approvals(&self, operation: &str, now: f64) -> io::Result<Vec<ApprovalRequest>> {
        validate_registry_key(operation)?;
        let _lock = self.lock()?;
        let mut waiting = Vec::new();
        for path in json_files(&self.approvals_dir("pending", operation))? {
            let Ok(Some(request)) = self.read_json::<ApprovalRequest>(&path) else {
                continue;
            };
            if request.operation != operation {
                continue;
            }
            if request.expires_at <= now {
                self.expire_locked(&request)?;
            } else {
                waiting.push(request);
            }
        }
        waiting.sort_by(|left, right| {
            left.requested_at
                .total_cmp(&right.requested_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(waiting)
    }

    fn step_requests(&self, operation: &str, kind: &str) -> io::Result<Vec<ApprovalStatus>> {
        validate_registry_key(operation)?;
        let _lock = self.lock()?;
        let mut found = Vec::new();
        for path in json_files(&self.approvals_dir("pending", operation))? {
            if let Ok(Some(request)) = self.read_json::<ApprovalRequest>(&path)
                && request.operation == operation
                && request.scope.kind == kind
            {
                found.push(ApprovalStatus::Pending(request));
            }
        }
        for path in json_files(&self.approvals_dir("decided", operation))? {
            if let Ok(Some(approval)) = self.read_json::<Approval>(&path)
                && approval.request.operation == operation
                && approval.request.scope.kind == kind
            {
                found.push(ApprovalStatus::Decided(approval));
            }
        }
        Ok(found)
    }

    fn mission_approvals(
        &self,
        operation: &str,
        mission: &str,
        now: f64,
    ) -> io::Result<Vec<ApprovalStatus>> {
        validate_registry_key(operation)?;
        validate_registry_key(mission)?;
        let _lock = self.lock()?;
        self.mission_approvals_locked(operation, mission, now)
    }

    fn live_approval(
        &self,
        operation: &str,
        mission: &str,
        scope: &ActionScope,
        now: f64,
    ) -> io::Result<Option<Approval>> {
        Ok(self
            .mission_approvals(operation, mission, now)?
            .into_iter()
            .find_map(|status| match status {
                ApprovalStatus::Decided(approval)
                    if !approval.request.question
                        && approval.request.scope.covers(scope)
                        && approval.is_live(now) =>
                {
                    Some(approval)
                }
                _ => None,
            }))
    }

    fn decide_approval(&self, operation: &str, id: &str, ruling: &Ruling) -> io::Result<Approval> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        validate_ruling(ruling, &self.current_limits().approvals)?;
        let _lock = self.lock()?;
        match self.status_locked(operation, id, ruling.at)? {
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no such green ink request",
            )),
            Some(ApprovalStatus::Decided(approval))
                if approval.decision == ruling.decision
                    && (ruling.option.is_none() || approval.option == ruling.option) =>
            {
                Ok(approval)
            }
            Some(ApprovalStatus::Decided(approval)) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("the request was already {}", approval.decision.as_str()),
            )),
            Some(ApprovalStatus::Pending(request)) => {
                let approval = ruled(request, ruling)?;
                self.settle_locked(&approval)?;
                Ok(approval)
            }
        }
    }

    fn revoke_approval(
        &self,
        operation: &str,
        id: &str,
        revocation: &Revocation,
    ) -> io::Result<Approval> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        validate_note(revocation.note.as_deref(), &self.current_limits().approvals)?;
        let _lock = self.lock()?;
        let path = self
            .approvals_dir("decided", operation)
            .join(format!("{id}.json"));
        let mut approval = self.read_json::<Approval>(&path)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no decided green ink request")
        })?;
        if approval.decision != Decision::Approved {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "only an approval can be revoked",
            ));
        }
        if approval.revoked.is_none() {
            approval.revoked = Some(revocation.clone());
            self.write_json(&path, &approval)?;
        }
        Ok(approval)
    }

    fn expired_approvals(
        &self,
        operation: &str,
        since: f64,
        now: f64,
    ) -> io::Result<Vec<Approval>> {
        self.pending_approvals(operation, now)?;
        let _lock = self.lock()?;
        let mut expired = Vec::new();
        for path in json_files(&self.approvals_dir("decided", operation))? {
            if let Ok(Some(approval)) = self.read_json::<Approval>(&path)
                && approval.request.operation == operation
            {
                expired.push(approval);
            }
        }
        Ok(newest_expired(
            expired,
            since,
            self.current_limits().approvals.expired_listed,
        ))
    }

    fn rejected_approvals(&self, operation: &str, since: f64) -> io::Result<Vec<Approval>> {
        validate_registry_key(operation)?;
        let _lock = self.lock()?;
        let mut found = Vec::new();
        for path in json_files(&self.approvals_dir("decided", operation))? {
            if let Ok(Some(approval)) = self.read_json::<Approval>(&path)
                && approval.request.operation == operation
            {
                found.push(approval);
            }
        }
        Ok(newest_rejected(
            found,
            since,
            self.current_limits().approvals.expired_listed,
        ))
    }

    fn rearm_approval(
        &self,
        operation: &str,
        id: &str,
        rearming: &Rearming,
        expires_at: f64,
    ) -> io::Result<ApprovalRequest> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        validate_rearming(rearming, expires_at, &self.current_limits().approvals)?;
        let _lock = self.lock()?;
        let approval = expired_undecided(self.status_locked(operation, id, rearming.at)?)?;
        let pending = self.approvals_dir("pending", operation);
        let most = self.current_limits().approvals.pending;
        if !most.allows(count_json(&pending)? + 1) {
            return Err(invalid_data(format!(
                "the Operation has {most} requests waiting for green ink"
            )));
        }
        let request = rearmed(approval.request, rearming, expires_at);
        // The pending record first: a request with both is read as decided, so a crash between
        // the two leaves it expired, to be re-armed again.
        let file = format!("{id}.json");
        self.write_json(&pending.join(&file), &request)?;
        fs::remove_file(self.approvals_dir("decided", operation).join(&file))?;
        Ok(request)
    }

    fn amend_approval(
        &self,
        operation: &str,
        id: &str,
        amendment: &Amendment,
        now: f64,
    ) -> io::Result<ApprovalRequest> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        let _lock = self.lock()?;
        let request = pending_for_amendment(self.status_locked(operation, id, now)?)?;
        let request = amended(request, amendment, &self.current_limits().approvals)?;
        self.write_json(
            &self
                .approvals_dir("pending", operation)
                .join(format!("{id}.json")),
            &request,
        )?;
        Ok(request)
    }

    fn mark_rearming_told(&self, operation: &str, id: &str, at: f64) -> io::Result<()> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        let _lock = self.lock()?;
        let path = self
            .approvals_dir("pending", operation)
            .join(format!("{id}.json"));
        let mut request = self.read_json::<ApprovalRequest>(&path)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no pending green ink request")
        })?;
        if let Some(rearming) = request.rearmed.as_mut().filter(|r| r.told_at.is_none()) {
            rearming.told_at = Some(at);
            self.write_json(&path, &request)?;
        }
        Ok(())
    }

    fn spend_approval(&self, operation: &str, id: &str, at: f64) -> io::Result<bool> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        let _lock = self.lock()?;
        let path = self
            .approvals_dir("decided", operation)
            .join(format!("{id}.json"));
        let mut approval = self.read_json::<Approval>(&path)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no decided green ink request")
        })?;
        if approval.spent_at.is_some() || !approval.is_live(at) {
            return Ok(false);
        }
        approval.spent_at = Some(at);
        self.write_json(&path, &approval)?;
        Ok(true)
    }

    fn mark_approval_notified(&self, operation: &str, id: &str, at: f64) -> io::Result<()> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        let _lock = self.lock()?;
        let path = self
            .approvals_dir("decided", operation)
            .join(format!("{id}.json"));
        let mut approval = self.read_json::<Approval>(&path)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no decided green ink request")
        })?;
        if approval.notified_at.is_none() {
            approval.notified_at = Some(at);
            self.write_json(&path, &approval)?;
        }
        Ok(())
    }

    fn mark_approval_used(&self, operation: &str, id: &str, at: f64) -> io::Result<()> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        let _lock = self.lock()?;
        let path = self
            .approvals_dir("decided", operation)
            .join(format!("{id}.json"));
        let mut approval = self.read_json::<Approval>(&path)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no decided green ink request")
        })?;
        if approval.used_at.is_none() {
            approval.used_at = Some(at);
            self.write_json(&path, &approval)?;
        }
        Ok(())
    }

    fn lapsed_approvals(&self, operation: &str, since: f64, now: f64) -> io::Result<Vec<Approval>> {
        validate_registry_key(operation)?;
        let _lock = self.lock()?;
        let mut found = Vec::new();
        for path in json_files(&self.approvals_dir("decided", operation))? {
            if let Ok(Some(approval)) = self.read_json::<Approval>(&path)
                && approval.request.operation == operation
            {
                found.push(approval);
            }
        }
        Ok(never_used(found, since, now))
    }

    fn approve_by_class(
        &self,
        request: &ApprovalRequest,
        role: Option<&str>,
        clearance: &str,
        now: f64,
    ) -> io::Result<Option<Approval>> {
        request.validate(&self.current_limits().approvals)?;
        let _lock = self.lock()?;
        if self
            .status_locked(&request.operation, &request.id, 0.0)?
            .is_some()
        {
            return Ok(None);
        }
        let classes = self.class_authorizations_locked(&request.operation)?;
        let Some((class, approval)) = match_class_approval(classes, request, role, clearance, now)
        else {
            return Ok(None);
        };
        self.write_json(
            &self
                .class_dir(&request.operation)
                .join(format!("{}.json", class.id)),
            &class,
        )?;
        self.index_locked(&approval.request)?;
        self.write_json(
            &self
                .approvals_dir("decided", &request.operation)
                .join(format!("{}.json", request.id)),
            &approval,
        )?;
        Ok(Some(approval))
    }

    fn put_class_authorization(&self, record: &ClassAuthorization) -> io::Result<()> {
        record.validate(&self.current_limits().approvals)?;
        let _lock = self.lock()?;
        let directory = self.class_dir(&record.operation);
        let path = directory.join(format!("{}.json", record.id));
        if path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the class authorisation identity is taken",
            ));
        }
        let most = self.current_limits().approvals.class_authorizations;
        if !most.allows(count_json(&directory)? + 1) {
            return Err(invalid_data(format!(
                "the Operation holds {most} class authorisations"
            )));
        }
        self.write_json(&path, record)
    }

    fn class_authorizations(&self, operation: &str) -> io::Result<Vec<ClassAuthorization>> {
        validate_registry_key(operation)?;
        self.class_authorizations_locked(operation)
    }

    fn revoke_class_authorization(
        &self,
        operation: &str,
        id: &str,
        by: &str,
        at: f64,
    ) -> io::Result<ClassAuthorization> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        let _lock = self.lock()?;
        let path = self.class_dir(operation).join(format!("{id}.json"));
        let mut record = self
            .read_json::<ClassAuthorization>(&path)?
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "no such class authorisation")
            })?;
        if record.revoked.is_none() {
            record.revoked = Some(Revocation::new(by, at, None));
            self.write_json(&path, &record)?;
        }
        Ok(record)
    }
}

/// The pending request in `status`, or why it cannot be amended.
pub(super) fn pending_for_amendment(status: Option<ApprovalStatus>) -> io::Result<ApprovalRequest> {
    match status {
        None => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no such green ink request",
        )),
        Some(ApprovalStatus::Pending(request)) => Ok(request),
        Some(ApprovalStatus::Decided(approval)) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("the request was already {}", approval.decision.as_str()),
        )),
    }
}

/// `request` changed by `amendment`: what a pending request becomes when a person sends it back
/// or talks about it, or its Agent answers or asks again.
pub(super) fn amended(
    mut request: ApprovalRequest,
    amendment: &Amendment,
    limits: &ApprovalLimits,
) -> io::Result<ApprovalRequest> {
    match amendment {
        Amendment::Rework { by, note, at } => {
            request.say(ThreadKind::Rework, by, note, *at, limits)?;
            request.awaiting = Awaiting::Agent;
        }
        Amendment::Say { by, text, at } => {
            request.say(ThreadKind::Say, by, text, *at, limits)?;
            request.awaiting = Awaiting::Agent;
        }
        Amendment::Reply { by, text, at } => {
            request.say(ThreadKind::Reply, by, text, *at, limits)?;
            request.awaiting = Awaiting::Person;
        }
        Amendment::Told { at } => {
            for entry in request
                .thread
                .iter_mut()
                .filter(|entry| entry.kind != ThreadKind::Reply && entry.told_at.is_none())
            {
                entry.told_at = Some(*at);
            }
        }
        Amendment::Revise(revising) => {
            if request.awaiting != Awaiting::Agent {
                return Err(invalid_input(
                    "the request was not sent back, so there is nothing to ask again",
                ));
            }
            let scope = ActionScope::try_new(&request.scope.kind, &revising.target)?;
            request.earlier.push(Revision {
                revision: request.revision,
                reason: std::mem::replace(&mut request.reason, revising.reason.clone()),
                target: std::mem::replace(&mut request.scope.target, scope.target),
                links: std::mem::replace(&mut request.links, revising.links.clone()),
                options: std::mem::replace(&mut request.options, revising.options.clone()),
                form: std::mem::replace(&mut request.form, revising.form.clone()),
                at: request.requested_at,
            });
            request.revision += 1;
            request.run = revising.run.clone();
            request.requested_at = revising.at;
            request.expires_at = revising.expires_at;
            request.awaiting = Awaiting::Person;
            request.validate(limits)?;
        }
    }
    Ok(request)
}

impl ApprovalRequest {
    fn say(
        &mut self,
        kind: ThreadKind,
        by: &str,
        text: &str,
        at: f64,
        limits: &ApprovalLimits,
    ) -> io::Result<()> {
        if !valid_text(by, limits.signer_bytes, false) {
            return Err(invalid_input(&format!(
                "the speaker must be 1 to {} bytes",
                limits.signer_bytes
            )));
        }
        if !at.is_finite() || at <= 0.0 {
            return Err(invalid_input("a message needs a positive time"));
        }
        let said: usize = self.thread.iter().map(|entry| entry.text.len()).sum();
        if !valid_text(text, limits.thread_bytes, true)
            || !limits.thread_bytes.allows(said + text.len())
        {
            return Err(invalid_input(&format!(
                "a message must not be empty or hold control characters other than newlines, \
                 and a request's thread holds at most {} bytes (registry.limits.approvals \
                 thread_bytes)",
                limits.thread_bytes
            )));
        }
        self.thread.push(ThreadEntry {
            kind,
            by: by.to_owned(),
            at,
            text: text.to_owned(),
            revision: self.revision,
            told_at: None,
        });
        Ok(())
    }
}

/// What a request that expired undecided is once re-armed.
pub(super) fn rearmed(
    mut request: ApprovalRequest,
    rearming: &Rearming,
    expires_at: f64,
) -> ApprovalRequest {
    request.expires_at = expires_at;
    request.rearmed = Some(rearming.clone());
    request
}

/// Of the decided `approvals`, those that lapsed in `(since, now]` unused, oldest first.
pub(super) fn never_used(approvals: Vec<Approval>, since: f64, now: f64) -> Vec<Approval> {
    let mut lapsed: Vec<Approval> = approvals
        .into_iter()
        .filter(|approval| {
            !approval.request.question
                && approval.decision == Decision::Approved
                && approval.revoked.is_none()
                && approval.spent_at.is_none()
                && approval.used_at.is_none()
                && approval
                    .expires_at
                    .is_some_and(|expires| expires > since && expires <= now)
        })
        .collect();
    lapsed.sort_by(|left, right| {
        left.expires_at
            .partial_cmp(&right.expires_at)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.request.id.cmp(&right.request.id))
    });
    lapsed
}

/// The record of a request `status` found expired undecided or rejected, the only kinds a person
/// may re-arm.
pub(super) fn expired_undecided(status: Option<ApprovalStatus>) -> io::Result<Approval> {
    match status {
        None => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no such green ink request",
        )),
        Some(ApprovalStatus::Decided(approval))
            if matches!(approval.decision, Decision::Expired | Decision::Rejected) =>
        {
            Ok(approval)
        }
        Some(ApprovalStatus::Decided(approval)) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("the request was {}", approval.decision.as_str()),
        )),
        Some(ApprovalStatus::Pending(_)) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the request is still waiting",
        )),
    }
}

/// Of the decided `approvals`, those that expired undecided at `since` or later, the newest
/// `most` first.
pub(super) fn newest_expired(approvals: Vec<Approval>, since: f64, most: Limit) -> Vec<Approval> {
    newest_decided(approvals, Decision::Expired, since, most)
}

/// Of the decided `approvals`, those a person rejected at `since` or later, the newest `most`
/// first.
pub(super) fn newest_rejected(approvals: Vec<Approval>, since: f64, most: Limit) -> Vec<Approval> {
    newest_decided(approvals, Decision::Rejected, since, most)
}

fn newest_decided(
    approvals: Vec<Approval>,
    decision: Decision,
    since: f64,
    most: Limit,
) -> Vec<Approval> {
    let mut expired: Vec<Approval> = approvals
        .into_iter()
        .filter(|approval| approval.decision == decision && approval.at >= since)
        .collect();
    expired.sort_by(|left, right| {
        right
            .at
            .total_cmp(&left.at)
            .then_with(|| left.request.id.cmp(&right.request.id))
    });
    expired.truncate(most.or_max());
    expired
}

pub(super) fn validate_note(note: Option<&str>, limits: &ApprovalLimits) -> io::Result<()> {
    if note.is_some_and(|note| !valid_text(note, limits.note_bytes, true)) {
        return Err(invalid_input(&format!(
            "the note must be 1 to {} bytes without control characters other than newlines",
            limits.note_bytes
        )));
    }
    Ok(())
}

pub(super) fn validate_rearming(
    rearming: &Rearming,
    expires_at: f64,
    limits: &ApprovalLimits,
) -> io::Result<()> {
    validate_note(rearming.note.as_deref(), limits)?;
    if !valid_text(&rearming.by, limits.signer_bytes, false) {
        return Err(invalid_input(&format!(
            "the person must be 1 to {} bytes",
            limits.signer_bytes
        )));
    }
    if !(rearming.at.is_finite()
        && rearming.at > 0.0
        && expires_at.is_finite()
        && expires_at > rearming.at)
    {
        return Err(invalid_input(
            "re-arming needs a positive time and an expiry after it",
        ));
    }
    Ok(())
}

/// The record of a request no one decided before it expired: refused, signed by
/// [`EXPIRY_SIGNER`] at its expiry.
pub(super) fn expired(request: &ApprovalRequest) -> Approval {
    Approval {
        request: request.clone(),
        decision: Decision::Expired,
        signer: EXPIRY_SIGNER.to_owned(),
        at: request.expires_at,
        expires_at: None,
        note: None,
        revoked: None,
        notified_at: None,
        spent_at: None,
        used_at: None,
        option: None,
        answers: None,
    }
}

/// The record of a person's ruling on a pending request.
pub(super) fn ruled(mut request: ApprovalRequest, ruling: &Ruling) -> io::Result<Approval> {
    let option = match (ruling.decision, ruling.option.as_deref()) {
        (Decision::Approved, Some(id)) if !request.options.is_empty() => {
            let picked = request
                .options
                .iter()
                .find(|opt| opt.id == id)
                .ok_or_else(|| invalid_input(&format!("the request has no option {id:?}")))?;
            request.scope.target = picked.target.clone();
            Some(picked.id.clone())
        }
        (Decision::Approved, None) if !request.options.is_empty() => {
            return Err(invalid_input("choose an option on the request to approve"));
        }
        (Decision::Approved, Some(_)) => {
            return Err(invalid_input("this request offers no options"));
        }
        (_, Some(_)) => {
            return Err(invalid_input("only an approval chooses an option"));
        }
        (_, None) => None,
    };
    let answers = match (ruling.decision, &request.form, &ruling.answers) {
        (Decision::Approved, Some(schema), Some(answers)) => {
            validate_form_answers(schema, answers)?;
            Some(answers.clone())
        }
        (Decision::Approved, Some(_), None) if request.question => {
            return Err(invalid_input("provide answers to the question's form"));
        }
        (Decision::Approved, Some(schema), None) => {
            validate_form_answers(schema, &ApprovalAnswers::default())?;
            None
        }
        (Decision::Approved, None, Some(_)) => {
            return Err(invalid_input("this request has no form to answer"));
        }
        (_, _, Some(_)) => {
            return Err(invalid_input(
                "only an approval or answer carries form answers",
            ));
        }
        (_, _, None) => None,
    };
    Ok(Approval {
        request,
        decision: ruling.decision,
        signer: ruling.signer.clone(),
        at: ruling.at,
        expires_at: ruling.expires_at,
        note: ruling.note.clone(),
        revoked: None,
        notified_at: None,
        spent_at: None,
        used_at: None,
        option,
        answers,
    })
}

/// The approval a class authorisation gives a request at `now`: it lasts as long as the
/// class and counts as already told to the Agent.
pub(super) fn class_approval(
    request: &ApprovalRequest,
    class: &ClassAuthorization,
    option: Option<String>,
    now: f64,
) -> Approval {
    Approval {
        request: request.clone(),
        decision: Decision::Approved,
        signer: format!("class:{}", class.id),
        at: now,
        expires_at: Some(class.expires_at),
        note: None,
        revoked: None,
        notified_at: Some(now),
        spent_at: None,
        used_at: None,
        option,
        answers: None,
    }
}

/// Finds the first live class authorisation covering `request` (or, when `request.options` is
/// non-empty, its first covered option) and returns the incremented class and approval.
pub(super) fn match_class_approval(
    classes: Vec<ClassAuthorization>,
    request: &ApprovalRequest,
    role: Option<&str>,
    clearance: &str,
    now: f64,
) -> Option<(ClassAuthorization, Approval)> {
    if request.question || request.form.is_some() {
        return None;
    }
    let matches = |class: &ClassAuthorization, scope: &ActionScope| {
        class.is_live(now)
            && class.covers(&request.agent, role, clearance, scope)
            && class.allows_proposed_role(request, role)
    };
    if request.options.is_empty() {
        let mut class = classes
            .into_iter()
            .find(|class| matches(class, &request.scope))?;
        class.uses += 1;
        let approval = class_approval(request, &class, None, now);
        return Some((class, approval));
    }
    for option in &request.options {
        let scope = ActionScope {
            kind: request.scope.kind.clone(),
            target: option.target.clone(),
        };
        if let Some(mut class) = classes.iter().find(|class| matches(class, &scope)).cloned() {
            class.uses += 1;
            let mut approved = request.clone();
            approved.scope.target = option.target.clone();
            let approval = class_approval(&approved, &class, Some(option.id.clone()), now);
            return Some((class, approval));
        }
    }
    None
}

pub(super) fn validate_ruling(ruling: &Ruling, limits: &ApprovalLimits) -> io::Result<()> {
    if !valid_text(&ruling.signer, limits.signer_bytes, false) {
        return Err(invalid_input(&format!(
            "the signer must be 1 to {} bytes",
            limits.signer_bytes
        )));
    }
    if !ruling.at.is_finite() || ruling.at <= 0.0 {
        return Err(invalid_input("a decision needs a positive time"));
    }
    if ruling
        .note
        .as_deref()
        .is_some_and(|note| !valid_text(note, limits.note_bytes, true))
    {
        return Err(invalid_input(&format!(
            "the note must be 1 to {} bytes without control characters other than newlines",
            limits.note_bytes
        )));
    }
    match (ruling.decision, ruling.expires_at) {
        (Decision::Approved, Some(expires)) if expires.is_finite() && expires > ruling.at => Ok(()),
        (Decision::Approved, _) => Err(invalid_input("an approval needs an expiry after it")),
        (Decision::Rejected, None) => Ok(()),
        (Decision::Rejected, Some(_)) => Err(invalid_input("a refusal has no expiry")),
        (Decision::Expired, _) => Err(invalid_input("expiry is recorded by the Registry")),
    }
}

fn valid_text(value: &str, max_bytes: Limit, multiline: bool) -> bool {
    !value.trim().is_empty()
        && max_bytes.allows(value.len())
        && !value
            .chars()
            .any(|character| character.is_control() && !(multiline && "\n\t".contains(character)))
}

fn invalid_input(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Checks a `guatiao-intake` JSON Schema for a request's `form`: object with declared properties,
/// within `limits.form_fields`, and with no `x-sensitive` or `writeOnly` fields (those belong to
/// `secret_request`).
///
/// # Errors
///
/// `InvalidInput` naming the violation.
pub fn validate_form_schema(form: &ApprovalForm, limits: &ApprovalLimits) -> io::Result<()> {
    let schema_value = form.schema().to_value().map_err(form_error)?;
    let schema = SchemaRef::new(&schema_value)
        .ok_or_else(|| invalid_input("a form must be a JSON Schema object"))?;
    if let Some(kind) = form
        .schema()
        .extra(vocab::TYPE)
        .and_then(TryAsRef::<str>::try_as_ref)
        && kind != vocab::TYPE_OBJECT
    {
        return Err(invalid_input("a form schema's type must be \"object\""));
    }
    let Some(properties) = schema_properties(schema_map(schema)) else {
        return Err(invalid_input(
            "a form schema must declare its questions in properties",
        ));
    };
    if properties.is_empty() {
        return Err(invalid_input(
            "a form schema must declare at least one field in properties",
        ));
    }
    let mut field_count = 0usize;
    walk_form_schema(schema, 0, &mut field_count)?;
    if !limits.form_fields.allows(field_count) {
        return Err(invalid_input(&format!(
            "a form asks at most {} fields (registry.limits.approvals form_fields)",
            limits.form_fields
        )));
    }
    let generated =
        guatiao_intake::for_schema(schema, guatiao::Alloc::rust()).map_err(form_error)?;
    let form_ref = guatiao_intake::FormRef::new(&generated)
        .ok_or_else(|| invalid_input("the form schema could not be turned into a form"))?;
    guatiao_intake::check(schema, form_ref).map_err(form_error)?;
    Ok(())
}

fn schema_map(schema: SchemaRef<'_>) -> &Map {
    schema
        .as_value()
        .try_as_ref()
        .expect("a SchemaRef holds an object")
}

fn schema_properties(map: &Map) -> Option<&Map> {
    map.get(vocab::PROPERTIES)
        .and_then(TryAsRef::<Map>::try_as_ref)
}

fn form_error(error: impl std::fmt::Display) -> io::Error {
    invalid_input(&error.to_string())
}

fn walk_form_schema(
    schema: SchemaRef<'_>,
    depth: usize,
    field_count: &mut usize,
) -> io::Result<()> {
    let map = schema_map(schema);
    let field = FieldRef::new("", schema.as_value()).expect("a SchemaRef is a field schema");
    if field.is_sensitive() || bool_or(map.get(vocab::WRITE_ONLY), false) {
        return Err(invalid_input(
            "a form field marked x-sensitive or writeOnly is not accepted here; use \
             secret_request for secrets",
        ));
    }
    // Include every declared property in the bound, including a false boolean schema,
    // which the borrowed schema model omits from its iterable fields.
    if let Some(props) = schema_properties(map) {
        *field_count = field_count.saturating_add(props.len());
    }
    // The policy covers every nested schema, including those in combinators and extensions.
    for entry in map.entries() {
        walk_form_member(entry.value(), depth + 1, field_count)?;
    }
    Ok(())
}

fn walk_form_member(value: &Value, depth: usize, field_count: &mut usize) -> io::Result<()> {
    if depth >= guatiao::value::error::MAX_DEPTH as usize {
        return Err(invalid_input("the form schema is nested too deeply"));
    }
    if let Some(schema) = SchemaRef::new(value) {
        walk_form_schema(schema, depth, field_count)?;
    } else if let Some(items) = TryAsRef::<List>::try_as_ref(value) {
        for child in items.iter() {
            walk_form_member(child, depth + 1, field_count)?;
        }
    }
    Ok(())
}

/// Checks `answers` against `schema` (`guatiao::schema`), refusing missing required fields,
/// wrong types/bounds, or undeclared keys unless `additionalProperties` allows them.
///
/// # Errors
///
/// `InvalidInput` naming the first field that does not fit.
pub fn validate_form_answers(form: &ApprovalForm, answers: &ApprovalAnswers) -> io::Result<()> {
    let schema_value = form.schema().to_value().map_err(form_error)?;
    let schema_ref = SchemaRef::new(&schema_value)
        .ok_or_else(|| invalid_input("the request's form is not a schema object"))?;
    guatiao::schema::validate::validate_map(schema_ref, &answers.0).map_err(form_error)?;
    let additional = form.schema().extra(vocab::ADDITIONAL_PROPERTIES);
    let open =
        additional.and_then(TryAsRef::<Map>::try_as_ref).is_some() || bool_or(additional, false);
    if !open {
        for entry in answers.as_map().entries() {
            let key = entry.key();
            if schema_ref.find(key).is_none() {
                let known: Vec<&str> = schema_ref.fields().map(|field| field.key()).collect();
                return Err(invalid_input(&format!(
                    "unknown field '{key}'; known fields are: {}",
                    known.join(", ")
                )));
            }
        }
    }
    Ok(())
}

fn json_files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension == "json")
        {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

fn count_json(directory: &Path) -> io::Result<usize> {
    json_files(directory).map(|paths| paths.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::suite::{Store, backend_tests};

    backend_tests!(
        one_incident_files_one_request_on_concurrent_stations,
        an_approval_is_spent_once_and_only_while_live,
        stations_spending_one_approval_at_once_have_one_winner,
        a_request_is_approved_and_then_found_by_its_scope,
        expired_and_revoked_approvals_do_not_match,
        an_undecided_request_expires_as_refused,
        a_class_authorisation_matches_by_kind_glob_and_agent_and_stops_at_max_uses,
        a_class_authorisation_covers_roles_and_stops_when_revoked_or_expired,
        requests_are_bounded,
        an_expired_request_lists_as_expired_and_not_pending,
        a_rearmed_request_is_pending_and_decidable,
        only_an_expired_undecided_request_is_rearmed,
        requests_are_listed_by_the_kind_of_step,
        a_revocation_keeps_its_note,
        a_request_with_links_round_trips,
        a_request_is_sent_back_talked_over_and_asked_again,
        a_request_with_options_picks_one_and_covers_only_it,
        a_request_form_validates_schema_answers_and_refuses_secrets,
    );

    const NOW: f64 = 1_800_000_000.0;
    const HOUR: Duration = Duration::from_secs(3600);

    fn approval_json_compatibility(
        registry: &dyn ApprovalStore,
        stored: impl Fn(&str, &str) -> String,
    ) {
        // Deliberately submit keys out of order and cover a nested schema, an extension,
        // a boolean, a whole float and text that looks like a data URI.
        let form = serde_json::from_str(
            r#"{
            "type":"object",
            "x-display":"plain",
            "required":["zone","layout"],
            "properties":{
                "zone":{"type":"string","title":"Zone"},
                "layout":{"type":"object","properties":{
                    "wide":{"type":"boolean"},
                    "scale":{"type":"number"}
                },"required":["wide","scale"]}
            }
        }"#,
        )
        .unwrap();
        let asked = request("fixed-form", QUESTION_KIND, "Display settings")
            .asking_question("Display settings")
            .with_form(form);
        registry.request_approval(&asked).unwrap();
        let mut fixtures = include_str!("fixtures/approval_records.jsonl").lines();
        let pending = fixtures.next().unwrap();
        assert_eq!(stored("pending", &asked.id), pending);
        let read = registry.approval("G", &asked.id, 0.0).unwrap().unwrap();
        assert_eq!(serde_json::to_string(read.request()).unwrap(), pending);

        let answers = serde_json::from_str(
            r#"{"zone":"data:;base64,YQ==","layout":{"wide":true,"scale":2.0}}"#,
        )
        .unwrap();
        registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("ana", NOW + 1.0, NOW + 60.0).with_answers(answers),
            )
            .unwrap();
        let decided = fixtures.next().unwrap();
        assert_eq!(stored("decided", &asked.id), decided);
        let Some(ApprovalStatus::Decided(read)) = registry.approval("G", &asked.id, 0.0).unwrap()
        else {
            panic!("the stored decision is readable");
        };
        assert_eq!(serde_json::to_string(&read).unwrap(), decided);
    }

    #[test]
    fn approval_json_compatibility_refuses_non_schema_form() {
        let pending = include_str!("fixtures/approval_records.jsonl")
            .lines()
            .next()
            .unwrap();
        let mut record: serde_json::Value = serde_json::from_str(pending).unwrap();
        for invalid in [
            serde_json::json!([]),
            serde_json::json!(17),
            serde_json::json!("wrong shape"),
        ] {
            record["form"] = invalid;
            let error = serde_json::from_value::<ApprovalRequest>(record.clone()).unwrap_err();
            assert!(
                error.to_string().contains("a schema is a map or a boolean"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_reordered_form_matches_the_original_request() {
        let original = serde_json::from_str(
            r#"{"type":"object","properties":{"zone":{"type":"string","title":"Zone"}}}"#,
        )
        .unwrap();
        let reordered = serde_json::from_str(
            r#"{"properties":{"zone":{"title":"Zone","type":"string"}},"type":"object"}"#,
        )
        .unwrap();
        let asked = request("form-retry", QUESTION_KIND, "Display settings");
        assert_eq!(
            asked.clone().with_form(original),
            asked.with_form(reordered)
        );
    }

    #[test]
    fn approval_json_compatibility_on_file() {
        let dir = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(dir.path());
        approval_json_compatibility(&registry, |state, id| {
            fs::read_to_string(
                registry
                    .approvals_dir(state, "G")
                    .join(format!("{id}.json")),
            )
            .unwrap()
        });
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn approval_json_compatibility_on_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("registry.db");
        let registry =
            super::super::sql::SqlRegistry::open(&format!("sqlite:{}", path.display())).unwrap();
        let connection = rusqlite::Connection::open(path).unwrap();
        approval_json_compatibility(&registry, |state, id| {
            connection.query_row(
                "SELECT record FROM ai6_approvals WHERE operation = 'G' AND id = ?1 AND state = ?2",
                [id, state],
                |row| row.get(0),
            ).unwrap()
        });
    }

    fn one_incident_files_one_request_on_concurrent_stations(store: &dyn Store) {
        let first = store.handle();
        let second = store.handle();
        let start = std::sync::Barrier::new(2);
        let result = std::thread::scope(|threads| {
            let push = threads.spawn(|| {
                let ask = request("first", "push", "main");
                start.wait();
                first.file_approval(&ask, true).unwrap()
            });
            let merge = threads.spawn(|| {
                let ask = request("later", "merge", "PR 7");
                start.wait();
                second.file_approval(&ask, true).unwrap()
            });
            [push.join().unwrap(), merge.join().unwrap()]
        });
        assert_eq!(result.iter().filter(|(_, filed)| *filed).count(), 1);
        assert_eq!(result[0].0.request().id, result[1].0.request().id);
        assert_eq!(
            decision_pause(first.as_ref(), "G", "mission-1", NOW).unwrap(),
            Some(format!(
                "paused: decision {} is open",
                result[0].0.request().id
            ))
        );
        assert!(
            decision_pause(first.as_ref(), "G", "mission-1", NOW + HOUR.as_secs_f64())
                .unwrap()
                .is_none()
        );
    }

    fn an_expired_request_lists_as_expired_and_not_pending(store: &dyn Store) {
        let registry = store.handle();
        let first = request("first", "push", "origin:refs/heads/main").expiring(NOW, HOUR);
        let second = request("second", "merge", "PR 7").expiring(NOW + 10.0, HOUR);
        let live = request("live", "merge", "PR 8").expiring(NOW + 7200.0, HOUR);
        for asked in [&first, &second, &live] {
            registry.request_approval(asked).unwrap();
        }
        let later = NOW + 7200.0;
        assert_eq!(
            registry.pending_approvals("G", later).unwrap(),
            vec![live.clone()]
        );
        let expired = registry.expired_approvals("G", 0.0, later).unwrap();
        assert_eq!(
            expired
                .iter()
                .map(|approval| (approval.request.id.as_str(), approval.decision))
                .collect::<Vec<_>>(),
            [
                (second.id.as_str(), Decision::Expired),
                (first.id.as_str(), Decision::Expired),
            ],
            "the newest first"
        );
        assert_eq!(expired[0].signer, EXPIRY_SIGNER);
        let since = registry
            .expired_approvals("G", first.expires_at + 1.0, later)
            .unwrap();
        assert_eq!(since.len(), 1);
        assert_eq!(since[0].request.id, second.id);
        assert!(
            registry
                .expired_approvals("L", 0.0, later)
                .unwrap()
                .is_empty()
        );

        // One a person refused is decided, not expired, and a sweep finds an expiry it has not
        // yet recorded.
        let refused = request("refused", "merge", "PR 9").expiring(later, HOUR);
        registry.request_approval(&refused).unwrap();
        registry
            .decide_approval("G", &refused.id, &Ruling::reject("p", later + 1.0, None))
            .unwrap();
        let swept = registry
            .expired_approvals("G", 0.0, later + 2.0 * 3600.0)
            .unwrap();
        assert_eq!(swept[0].request.id, live.id, "{swept:?}");
        assert!(
            swept.iter().all(|a| a.request.id != refused.id),
            "{swept:?}"
        );
    }

    fn a_rearmed_request_is_pending_and_decidable(store: &dyn Store) {
        let registry = store.handle();
        let asked = request("rearm", "push", "origin:refs/heads/main").expiring(NOW, HOUR);
        registry.request_approval(&asked).unwrap();
        let later = NOW + 7200.0;
        assert!(registry.pending_approvals("G", later).unwrap().is_empty());
        assert_eq!(
            registry
                .decide_approval("G", &asked.id, &Ruling::approve("p", later, later + 60.0))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists,
            "an expired request cannot be decided"
        );

        let rearming = Rearming::new("person-m", later, Some("back from leave".to_owned()));
        let reopened = registry
            .rearm_approval("G", &asked.id, &rearming, later + 3600.0)
            .unwrap();
        assert_eq!(reopened.id, asked.id);
        assert_eq!(reopened.requested_at, asked.requested_at);
        assert_eq!(reopened.expires_at, later + 3600.0);
        assert_eq!(reopened.rearmed.as_ref(), Some(&rearming));

        assert_eq!(
            registry.pending_approvals("G", later).unwrap(),
            vec![reopened.clone()]
        );
        assert!(
            registry
                .expired_approvals("G", 0.0, later)
                .unwrap()
                .is_empty()
        );
        let statuses = registry.mission_approvals("G", "mission-1", later).unwrap();
        assert!(matches!(statuses.as_slice(), [ApprovalStatus::Pending(_)]));

        registry
            .mark_rearming_told("G", &asked.id, later + 1.0)
            .unwrap();
        let told = registry.pending_approvals("G", later).unwrap();
        assert_eq!(told[0].rearmed.as_ref().unwrap().told_at, Some(later + 1.0));
        registry
            .mark_rearming_told("G", &asked.id, later + 2.0)
            .unwrap();
        assert_eq!(
            registry.pending_approvals("G", later).unwrap()[0]
                .rearmed
                .as_ref()
                .unwrap()
                .told_at,
            Some(later + 1.0),
            "the first time stands"
        );

        let decided = registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("signer", later + 3.0, later + 60.0),
            )
            .unwrap();
        assert_eq!(decided.decision, Decision::Approved);
        assert_eq!(decided.notified_at, None, "the Agent is told again");
        assert!(decided.is_live(later + 4.0));
        assert_eq!(decided.request.rearmed.unwrap().by, "person-m");

        // Left undecided again, it expires again and may be re-armed again.
        let twice = request("twice", "merge", "PR 1").expiring(NOW, HOUR);
        registry.request_approval(&twice).unwrap();
        registry
            .rearm_approval(
                "G",
                &twice.id,
                &Rearming::new("p", later, None),
                later + 10.0,
            )
            .unwrap();
        let swept = registry.expired_approvals("G", 0.0, later + 20.0).unwrap();
        assert_eq!(swept[0].request.id, twice.id);
        assert_eq!(swept[0].at, later + 10.0);
        registry
            .rearm_approval(
                "G",
                &twice.id,
                &Rearming::new("p", later + 20.0, None),
                later + 30.0,
            )
            .unwrap();
    }

    fn only_an_expired_undecided_request_is_rearmed(store: &dyn Store) {
        let registry = store.handle();
        let at = NOW + 7200.0;
        let rearming = Rearming::new("p", at, None);
        let rearm = |id: &str| registry.rearm_approval("G", id, &rearming, at + 60.0);
        assert_eq!(
            rearm("green-ink-none").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );

        let waiting = request("waiting", "push", "origin:refs/heads/main").expiring(at, HOUR);
        registry.request_approval(&waiting).unwrap();
        assert_eq!(
            rearm(&waiting.id).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );

        let approved = request("approved", "merge", "PR 2").expiring(at - 10.0, HOUR);
        registry.request_approval(&approved).unwrap();
        registry
            .decide_approval("G", &approved.id, &Ruling::approve("p", at, at + 60.0))
            .unwrap();
        assert_eq!(
            rearm(&approved.id).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );

        // A rejection stands until a person reopens it, as the same request.
        let refused = request("refused", "merge", "PR 4").expiring(at - 10.0, HOUR);
        registry.request_approval(&refused).unwrap();
        registry
            .decide_approval("G", &refused.id, &Ruling::reject("p", at, None))
            .unwrap();
        let reopened = rearm(&refused.id).unwrap();
        assert_eq!(reopened.id, refused.id);
        assert!(matches!(
            registry.approval("G", &refused.id, at).unwrap(),
            Some(ApprovalStatus::Pending(_))
        ));

        let lapsed = request("lapsed", "merge", "PR 3").expiring(NOW, HOUR);
        registry.request_approval(&lapsed).unwrap();
        for (bad, expires) in [
            (Rearming::new("p", at, None), at),
            (Rearming::new(" ", at, None), at + 60.0),
            (Rearming::new("p", 0.0, None), 60.0),
            (Rearming::new("p", at, Some(" ".to_owned())), at + 60.0),
        ] {
            assert_eq!(
                registry
                    .rearm_approval("G", &lapsed.id, &bad, expires)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput,
                "{bad:?}"
            );
        }
        assert_eq!(
            registry
                .mark_rearming_told("G", "green-ink-none", at)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    fn requests_are_listed_by_the_kind_of_step(store: &dyn Store) {
        let registry = store.handle();
        let waiting = request("listed-a", "release", "tag v1").expiring(NOW, HOUR);
        let decided = request("listed-b", "release", "tag v2").expiring(NOW, HOUR);
        let other = request("listed-c", "merge", "PR 1").expiring(NOW, HOUR);
        for asked in [&waiting, &decided, &other] {
            registry.request_approval(asked).unwrap();
        }
        registry
            .decide_approval("G", &decided.id, &Ruling::reject("p", NOW + 1.0, None))
            .unwrap();
        let mut found: Vec<(String, &'static str)> = registry
            .step_requests("G", "release")
            .unwrap()
            .iter()
            .map(|status| (status.request().id.clone(), status.name()))
            .collect();
        found.sort();
        let mut expected = vec![
            (waiting.id.clone(), "pending"),
            (decided.id.clone(), "rejected"),
        ];
        expected.sort();
        assert_eq!(found, expected);
    }

    fn a_request_is_sent_back_talked_over_and_asked_again(store: &dyn Store) {
        let registry = store.handle();
        let asked = request("rework", "merge", "PR 42");
        registry.request_approval(&asked).unwrap();
        let again = |at: f64| {
            Amendment::Revise(Revising::new(
                RunId::try_new("provider-id-2").unwrap(),
                "Split as asked",
                "PR 43",
                Vec::new(),
                at,
                at + 3600.0,
            ))
        };
        // Nothing to ask again until a person sent it back.
        let early = registry
            .amend_approval("G", &asked.id, &again(NOW + 5.0), NOW + 5.0)
            .unwrap_err();
        assert_eq!(early.kind(), io::ErrorKind::InvalidInput);

        let sent = registry
            .amend_approval(
                "G",
                &asked.id,
                &Amendment::Rework {
                    by: "ana".into(),
                    note: "split the pull request".into(),
                    at: NOW + 10.0,
                },
                NOW + 10.0,
            )
            .unwrap();
        assert_eq!(sent.awaiting, Awaiting::Agent);
        assert_eq!((sent.revision, sent.thread.len()), (1, 1));
        assert_eq!(sent.thread[0].kind, ThreadKind::Rework);
        assert_eq!(sent.thread[0].told_at, None);

        let told = registry
            .amend_approval(
                "G",
                &asked.id,
                &Amendment::Told { at: NOW + 11.0 },
                NOW + 11.0,
            )
            .unwrap();
        assert_eq!(told.thread[0].told_at, Some(NOW + 11.0));

        let replied = registry
            .amend_approval(
                "G",
                &asked.id,
                &Amendment::Reply {
                    by: "007".into(),
                    text: "which part first?".into(),
                    at: NOW + 20.0,
                },
                NOW + 20.0,
            )
            .unwrap();
        assert_eq!(replied.awaiting, Awaiting::Person);
        let said = registry
            .amend_approval(
                "G",
                &asked.id,
                &Amendment::Say {
                    by: "ana".into(),
                    text: "the docs".into(),
                    at: NOW + 25.0,
                },
                NOW + 25.0,
            )
            .unwrap();
        assert_eq!(said.awaiting, Awaiting::Agent);

        let revised = registry
            .amend_approval("G", &asked.id, &again(NOW + 30.0), NOW + 30.0)
            .unwrap();
        assert_eq!(revised.id, asked.id);
        assert_eq!(revised.revision, 2);
        assert_eq!(revised.awaiting, Awaiting::Person);
        assert_eq!(revised.scope.target, "PR 43");
        assert_eq!(revised.reason, "Split as asked");
        assert_eq!(revised.expires_at, NOW + 30.0 + 3600.0);
        assert_eq!(revised.thread.len(), 3);
        assert_eq!(revised.earlier.len(), 1);
        assert_eq!(revised.earlier[0].revision, 1);
        assert_eq!(revised.earlier[0].target, "PR 42");
        assert_eq!(revised.earlier[0].reason, "the release is ready");
        let waiting = registry.pending_approvals("G", NOW + 31.0).unwrap();
        assert_eq!(waiting, std::slice::from_ref(&revised));

        // An approval after the thread signs the latest revision only.
        let decided = registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("ana", NOW + 40.0, NOW + 400.0),
            )
            .unwrap();
        assert_eq!(decided.request.revision, 2);
        assert_eq!(decided.request.scope.target, "PR 43");
        let found = registry
            .live_approval(
                "G",
                "mission-1",
                &ActionScope::try_new("merge", "PR 42").unwrap(),
                NOW + 41.0,
            )
            .unwrap();
        assert!(found.is_none(), "revision 1's step is not covered");
        assert!(
            registry
                .live_approval("G", "mission-1", &decided.request.scope, NOW + 41.0)
                .unwrap()
                .is_some()
        );
        let late = registry
            .amend_approval(
                "G",
                &asked.id,
                &Amendment::Say {
                    by: "ana".into(),
                    text: "too late".into(),
                    at: NOW + 50.0,
                },
                NOW + 50.0,
            )
            .unwrap_err();
        assert_eq!(late.kind(), io::ErrorKind::AlreadyExists);
        let unknown = registry
            .amend_approval("G", "green-ink-none", &Amendment::Told { at: NOW }, NOW)
            .unwrap_err();
        assert_eq!(unknown.kind(), io::ErrorKind::NotFound);

        // A thread has a bound, named by its setting.
        let chatty = request("chatty", "merge", "PR 44");
        registry.request_approval(&chatty).unwrap();
        let most = ApprovalLimits::default().thread_bytes.or_max();
        let refused = registry
            .amend_approval(
                "G",
                &chatty.id,
                &Amendment::Say {
                    by: "ana".into(),
                    text: "w".repeat(most + 1),
                    at: NOW + 60.0,
                },
                NOW + 60.0,
            )
            .unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::InvalidInput);
        assert!(refused.to_string().contains("thread_bytes"), "{refused}");
        let fits = Amendment::Say {
            by: "ana".into(),
            text: "w".repeat(most),
            at: NOW + 61.0,
        };
        registry
            .amend_approval("G", &chatty.id, &fits, NOW + 61.0)
            .unwrap();
        assert!(
            registry
                .amend_approval("G", &chatty.id, &fits, NOW + 62.0)
                .is_err()
        );
    }

    fn a_request_with_links_round_trips(store: &dyn Store) {
        let registry = store.handle();
        let links = vec![
            ApprovalLink::new("PR 42", "https://github.com/o/n/pull/42"),
            ApprovalLink::new("Build", "https://ci.example/build/7?step=2#log"),
        ];
        let asked = request("linked", "merge", "PR 42")
            .with_links(links.clone())
            .expiring(NOW, HOUR);
        registry.request_approval(&asked).unwrap();
        assert_eq!(
            registry.pending_approvals("G", NOW).unwrap()[0].links,
            links
        );
        let decided = registry
            .decide_approval("G", &asked.id, &Ruling::approve("p", NOW + 1.0, NOW + 60.0))
            .unwrap();
        assert_eq!(decided.request.links, links);

        // The largest request the default limits let through still fits its record.
        let limits = ApprovalLimits::default();
        let most = vec![
            ApprovalLink::new(
                "l".repeat(limits.link_label_bytes.or_max()),
                format!(
                    "https://h/{}",
                    "u".repeat(limits.link_url_bytes.or_max() - 10)
                ),
            );
            limits.links.or_max()
        ];
        let full = ApprovalRequest::try_new(
            "G",
            MissionId::try_new("mission-1").unwrap(),
            RunId::try_new("provider-id-1").unwrap(),
            "007",
            ActionScope::try_new("merge", "PR 43").unwrap(),
            "r".repeat(limits.reason_bytes.or_max()),
            "full",
            &limits,
        )
        .unwrap()
        .with_links(most)
        .expiring(NOW, HOUR);
        registry.request_approval(&full).unwrap();
        registry
            .decide_approval(
                "G",
                &full.id,
                &Ruling::approve("p", NOW + 1.0, NOW + 60.0)
                    .with_note("n".repeat(limits.note_bytes.or_max())),
            )
            .unwrap();
    }

    #[test]
    fn links_are_checked() {
        let limits = ApprovalLimits::default();
        let with = |link: ApprovalLink| {
            request("link", "merge", "PR 1")
                .with_links(vec![link])
                .expiring(NOW, HOUR)
                .validate(&limits)
        };
        for url in [
            "https://a.example",
            "https://a.example/x?y=1#z",
            "https://a.example:8443/x",
        ] {
            assert!(with(ApprovalLink::new("ok", url)).is_ok(), "{url}");
        }
        for url in [
            "http://a.example/x",
            "HTTPS://a.example/x",
            "ftp://a.example/x",
            "javascript:alert(1)",
            "https://",
            "https:///x",
            "https://user:pw@a.example/x",
            "https://a.example@evil.example/x",
            "https://a.example\\@evil.example/x",
            "https://a.example/x y",
            "https://a.example/\nx",
            "/relative",
            "",
        ] {
            assert_eq!(
                with(ApprovalLink::new("bad", url)).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{url}"
            );
        }
        for label in ["", " ", "a\nb"] {
            assert!(with(ApprovalLink::new(label, "https://a.example")).is_err());
        }
        let too_many = vec![ApprovalLink::new("l", "https://a.example"); 9];
        assert!(
            request("many", "merge", "PR 1")
                .with_links(too_many)
                .expiring(NOW, HOUR)
                .validate(&limits)
                .is_err()
        );
    }

    fn a_revocation_keeps_its_note(store: &dyn Store) {
        let registry = store.handle();
        let asked = request("revoked", "push", "origin:refs/heads/main").expiring(NOW, HOUR);
        registry.request_approval(&asked).unwrap();
        registry
            .decide_approval("G", &asked.id, &Ruling::approve("p", NOW + 1.0, NOW + 60.0))
            .unwrap();
        let first = Revocation::new("person-q", NOW + 2.0, Some("wrong branch".to_owned()));
        let revoked = registry.revoke_approval("G", &asked.id, &first).unwrap();
        assert_eq!(revoked.revoked.as_ref(), Some(&first));
        let again = registry
            .revoke_approval("G", &asked.id, &Revocation::new("other", NOW + 3.0, None))
            .unwrap();
        assert_eq!(again.revoked.as_ref(), Some(&first), "the first one stands");
        let bad = Revocation::new("p", NOW, Some("x".repeat(100_000)));
        assert_eq!(
            registry
                .revoke_approval("G", &asked.id, &bad)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    fn request(key: &str, kind: &str, target: &str) -> ApprovalRequest {
        ApprovalRequest::try_new(
            "G",
            MissionId::try_new("mission-1").unwrap(),
            RunId::try_new("provider-id-1").unwrap(),
            "007",
            ActionScope::try_new(kind, target).unwrap(),
            "the release is ready",
            key,
            &ApprovalLimits::default(),
        )
        .unwrap()
        .expiring(NOW, HOUR)
    }

    fn an_approval_is_spent_once_and_only_while_live(store: &dyn Store) {
        let registry = store.handle();
        let asked = request("release-1", "release", "tag v1");
        registry.request_approval(&asked).unwrap();
        assert!(
            registry.spend_approval("G", &asked.id, NOW).is_err(),
            "an undecided request cannot be spent"
        );
        registry
            .decide_approval("G", &asked.id, &Ruling::approve("m", NOW, NOW + 60.0))
            .unwrap();
        assert!(
            !registry.spend_approval("G", &asked.id, NOW + 61.0).unwrap(),
            "expired"
        );
        assert!(registry.spend_approval("G", &asked.id, NOW + 1.0).unwrap());
        assert!(
            !registry.spend_approval("G", &asked.id, NOW + 2.0).unwrap(),
            "the second Station to spend it loses"
        );
        // Another handle on the same Registry, as after a restart, sees the use.
        let reopened = store.handle();
        let Some(ApprovalStatus::Decided(approval)) =
            reopened.approval("G", &asked.id, NOW + 3.0).unwrap()
        else {
            panic!("the request is decided");
        };
        assert_eq!(approval.spent_at, Some(NOW + 1.0));
        assert!(!reopened.spend_approval("G", &asked.id, NOW + 3.0).unwrap());
    }

    fn stations_spending_one_approval_at_once_have_one_winner(store: &dyn Store) {
        let registry = store.handle();
        let asked = request("release-2", "release", "tag v2");
        registry.request_approval(&asked).unwrap();
        registry
            .decide_approval("G", &asked.id, &Ruling::approve("m", NOW, NOW + 60.0))
            .unwrap();
        let spenders = (0..4)
            .map(|_| {
                let station = store.handle();
                let id = asked.id.clone();
                std::thread::spawn(move || station.spend_approval("G", &id, NOW + 1.0).unwrap())
            })
            .collect::<Vec<_>>();
        let won = spenders
            .into_iter()
            .map(|spender| spender.join().unwrap())
            .filter(|won| *won)
            .count();
        assert_eq!(won, 1);
    }

    fn a_request_is_approved_and_then_found_by_its_scope(store: &dyn Store) {
        let registry = store.handle();
        let asked = request("push-1", "push", "origin:refs/heads/main");
        let status = registry.request_approval(&asked).unwrap();
        assert_eq!(status, ApprovalStatus::Pending(asked.clone()));
        assert_eq!(
            registry.request_approval(&asked).unwrap().name(),
            "pending",
            "asking again finds the same request"
        );
        assert_eq!(
            registry.pending_approvals("G", NOW).unwrap(),
            std::slice::from_ref(&asked)
        );
        let scope = asked.scope.clone();
        assert!(
            registry
                .live_approval("G", "mission-1", &scope, NOW)
                .unwrap()
                .is_none()
        );

        let approved = registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("operator-m", NOW + 1.0, NOW + 600.0),
            )
            .unwrap();
        assert_eq!(approved.signer, "operator-m");
        assert!(
            registry
                .pending_approvals("G", NOW + 2.0)
                .unwrap()
                .is_empty()
        );
        let live = registry
            .live_approval("G", "mission-1", &scope, NOW + 2.0)
            .unwrap()
            .expect("the approval covers its scope");
        assert_eq!(live.request.id, asked.id);
        let other = ActionScope::try_new("push", "origin:refs/heads/develop").unwrap();
        assert!(
            registry
                .live_approval("G", "mission-1", &other, NOW + 2.0)
                .unwrap()
                .is_none()
        );
        assert!(
            registry
                .live_approval("L", "mission-1", &scope, NOW + 2.0)
                .unwrap()
                .is_none()
        );

        // The same decision again is harmless; the other one is refused.
        registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("operator-m", NOW + 3.0, NOW + 600.0),
            )
            .unwrap();
        let refused = registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::reject("operator-q", NOW + 3.0, None),
            )
            .unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            registry.request_approval(&asked).unwrap().name(),
            "approved",
            "asking again after the decision returns it"
        );
    }

    fn expired_and_revoked_approvals_do_not_match(store: &dyn Store) {
        let registry = store.handle();
        let asked = request("push-2", "push", "main");
        registry.request_approval(&asked).unwrap();
        registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("operator-m", NOW + 1.0, NOW + 60.0),
            )
            .unwrap();
        let scope = asked.scope.clone();
        assert!(
            registry
                .live_approval("G", "mission-1", &scope, NOW + 59.0)
                .unwrap()
                .is_some()
        );
        assert!(
            registry
                .live_approval("G", "mission-1", &scope, NOW + 60.0)
                .unwrap()
                .is_none(),
            "an approval past its expiry"
        );

        let again = request("push-3", "push", "main");
        registry.request_approval(&again).unwrap();
        registry
            .decide_approval(
                "G",
                &again.id,
                &Ruling::approve("operator-m", NOW + 1.0, NOW + 600.0),
            )
            .unwrap();
        let after_first = NOW + 61.0;
        assert_eq!(
            registry
                .live_approval("G", "mission-1", &scope, after_first)
                .unwrap()
                .map(|approval| approval.request.id),
            Some(again.id.clone())
        );
        let revoked = registry
            .revoke_approval(
                "G",
                &again.id,
                &Revocation::new("operator-q", after_first, None),
            )
            .unwrap();
        assert_eq!(revoked.revoked.as_ref().unwrap().by, "operator-q");
        assert!(
            registry
                .live_approval("G", "mission-1", &scope, after_first + 1.0)
                .unwrap()
                .is_none()
        );
    }

    fn an_undecided_request_expires_as_refused(store: &dyn Store) {
        let registry = store.handle();
        let asked = request("delete-1", "delete", "origin:refs/heads/old");
        registry.request_approval(&asked).unwrap();
        let later = NOW + HOUR.as_secs_f64();
        assert!(registry.pending_approvals("G", later).unwrap().is_empty());
        let Some(ApprovalStatus::Decided(expired)) =
            registry.approval("G", &asked.id, later).unwrap()
        else {
            panic!("the request is decided by its expiry");
        };
        assert_eq!(
            (expired.decision, expired.signer.as_str()),
            (Decision::Expired, EXPIRY_SIGNER)
        );
        let late = registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("operator-m", later + 1.0, later + 60.0),
            )
            .unwrap_err();
        assert_eq!(late.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            registry
                .mission_approvals("G", "mission-1", later)
                .unwrap()
                .len(),
            1
        );
        registry
            .mark_approval_notified("G", &asked.id, later)
            .unwrap();
        let Some(ApprovalStatus::Decided(told)) = registry.approval("G", &asked.id, later).unwrap()
        else {
            panic!("still decided");
        };
        assert_eq!(told.notified_at, Some(later));
    }

    fn a_class_authorisation_matches_by_kind_glob_and_agent_and_stops_at_max_uses(
        store: &dyn Store,
    ) {
        let registry = store.handle();
        let class = ClassAuthorization::new(
            "G",
            vec!["push".to_owned()],
            "origin:refs/heads/ai6/*",
            "operator-m",
            NOW,
            NOW + 3600.0,
        )
        .for_agents(vec!["007".to_owned()])
        .with_max_uses(2);
        registry.put_class_authorization(&class).unwrap();

        let wrong_kind = request("merge-1", "merge", "origin:refs/heads/ai6/one");
        assert!(
            registry
                .approve_by_class(&wrong_kind, None, "field", NOW)
                .unwrap()
                .is_none()
        );
        let wrong_target = request("push-main", "push", "origin:refs/heads/main");
        assert!(
            registry
                .approve_by_class(&wrong_target, None, "field", NOW)
                .unwrap()
                .is_none()
        );
        let mut other_agent = request("push-008", "push", "origin:refs/heads/ai6/one");
        other_agent.agent = "008".to_owned();
        assert!(
            registry
                .approve_by_class(&other_agent, None, "field", NOW)
                .unwrap()
                .is_none()
        );
        let first = request("push-a", "push", "origin:refs/heads/ai6/one");
        assert!(
            registry
                .approve_by_class(&first, None, "desk", NOW)
                .unwrap()
                .is_none(),
            "below the class authorisation's clearance"
        );

        let approved = registry
            .approve_by_class(&first, None, "field", NOW)
            .unwrap()
            .expect("covered by the class authorisation");
        assert_eq!(approved.signer, format!("class:{}", class.id));
        assert!(approved.is_live(NOW + 1.0));
        assert!(
            registry
                .approve_by_class(&first, None, "field", NOW)
                .unwrap()
                .is_none(),
            "a request already stored is not counted twice"
        );
        let second = request("push-b", "push", "origin:refs/heads/ai6/two/deep");
        assert!(
            registry
                .approve_by_class(&second, None, "00", NOW)
                .unwrap()
                .is_some()
        );
        let third = request("push-c", "push", "origin:refs/heads/ai6/three");
        assert!(
            registry
                .approve_by_class(&third, None, "field", NOW)
                .unwrap()
                .is_none(),
            "max_uses is spent"
        );
        assert_eq!(registry.class_authorizations("G").unwrap()[0].uses, 2);
    }

    fn a_class_authorisation_covers_roles_and_stops_when_revoked_or_expired(store: &dyn Store) {
        let registry = store.handle();
        let class = ClassAuthorization::new(
            "G",
            vec!["merge".to_owned()],
            "PR *",
            "operator-m",
            NOW,
            NOW + 100.0,
        )
        .for_roles(vec!["reviewer".to_owned()]);
        registry.put_class_authorization(&class).unwrap();
        let asked = request("merge-1", "merge", "PR 42");
        assert!(
            registry
                .approve_by_class(&asked, None, "field", NOW)
                .unwrap()
                .is_none()
        );
        assert!(
            registry
                .approve_by_class(&asked, Some("reviewer"), "field", NOW + 100.0)
                .unwrap()
                .is_none(),
            "expired"
        );
        registry
            .revoke_class_authorization("G", &class.id, "operator-q", NOW + 1.0)
            .unwrap();
        assert!(
            registry
                .approve_by_class(&asked, Some("reviewer"), "field", NOW + 2.0)
                .unwrap()
                .is_none(),
            "revoked"
        );

        for bad in [
            ClassAuthorization::new("G", vec![], "*", "m", NOW, NOW + 1.0)
                .for_agents(vec!["*".to_owned()]),
            ClassAuthorization::new("G", vec!["push".to_owned()], "*", "m", NOW, NOW + 1.0),
            ClassAuthorization::new("G", vec!["push".to_owned()], "[", "m", NOW, NOW + 1.0)
                .for_agents(vec!["*".to_owned()]),
            ClassAuthorization::new("G", vec!["push".to_owned()], "*", "m", NOW, NOW)
                .for_agents(vec!["*".to_owned()]),
            ClassAuthorization::new("G", vec!["push".to_owned()], "*", "m", NOW, NOW + 1.0)
                .for_agents(vec!["*".to_owned()])
                .with_clearance_min("root"),
        ] {
            assert_eq!(
                registry.put_class_authorization(&bad).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    fn requests_are_bounded(store: &dyn Store) {
        let mission = MissionId::try_new("mission-1").unwrap();
        let run = RunId::try_new("provider-id-1").unwrap();
        let scope = ActionScope::try_new("push", "main").unwrap();
        let attempt = |agent: &str, reason: &str, key: &str| {
            ApprovalRequest::try_new(
                "G",
                mission.clone(),
                run.clone(),
                agent,
                scope.clone(),
                reason,
                key,
                &ApprovalLimits::default(),
            )
        };
        assert!(attempt("007", "line one\nline two", "key").is_ok());
        assert!(attempt("007", " ", "key").is_err());
        assert!(attempt("007", "reason", "").is_err());
        assert!(attempt("../007", "reason", "key").is_err());
        assert!(attempt("007", &"x".repeat(2_048 + 1), "key").is_err());
        let registry = store.handle();
        let untimed = attempt("007", "reason", "key").unwrap();
        assert_eq!(
            registry.request_approval(&untimed).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    fn a_request_with_options_picks_one_and_covers_only_it(store: &dyn Store) {
        let registry = store.handle();
        let options = vec![
            ApprovalOption::new(
                "a",
                "Push main",
                "Push directly to **main**.",
                "origin:refs/heads/main",
            ),
            ApprovalOption::new(
                "b",
                "Push release",
                "Push to **release** instead.",
                "origin:refs/heads/release",
            ),
        ];
        let asked = request("opts-1", "push", "origin:refs/heads/main")
            .with_options(options.clone())
            .expiring(NOW, HOUR);
        registry.request_approval(&asked).unwrap();
        let pending = registry.pending_approvals("G", NOW + 1.0).unwrap();
        assert_eq!(pending[0].options, options);

        // Approving without picking or picking an unknown option is refused.
        assert_eq!(
            registry
                .decide_approval(
                    "G",
                    &asked.id,
                    &Ruling::approve("ana", NOW + 2.0, NOW + 60.0)
                )
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            registry
                .decide_approval(
                    "G",
                    &asked.id,
                    &Ruling::approve("ana", NOW + 2.0, NOW + 60.0).with_option("z"),
                )
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        let decided = registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("ana", NOW + 3.0, NOW + 600.0).with_option("b"),
            )
            .unwrap();
        assert_eq!(decided.option.as_deref(), Some("b"));
        assert_eq!(decided.request.scope.target, "origin:refs/heads/release");
        assert!(
            registry
                .live_approval(
                    "G",
                    "mission-1",
                    &ActionScope::try_new("push", "origin:refs/heads/main").unwrap(),
                    NOW + 4.0
                )
                .unwrap()
                .is_none()
        );
        assert!(
            registry
                .live_approval(
                    "G",
                    "mission-1",
                    &ActionScope::try_new("push", "origin:refs/heads/release").unwrap(),
                    NOW + 4.0
                )
                .unwrap()
                .is_some()
        );

        // A class authorisation covering only option b approves only option b.
        let class = ClassAuthorization::new(
            "G",
            vec!["push".to_owned()],
            "origin:refs/heads/ai6/*",
            "ana",
            NOW,
            NOW + 600.0,
        )
        .for_agents(vec!["007".to_owned()]);
        registry.put_class_authorization(&class).unwrap();
        let class_asked = request("opts-class", "push", "origin:refs/heads/main")
            .with_options(vec![
                ApprovalOption::new("a", "Main", "", "origin:refs/heads/main"),
                ApprovalOption::new("b", "Docs", "", "origin:refs/heads/ai6/docs"),
            ])
            .expiring(NOW, HOUR);
        let auto = registry
            .approve_by_class(&class_asked, None, "field", NOW + 5.0)
            .unwrap()
            .expect("option b matches the class authorisation");
        assert_eq!(auto.option.as_deref(), Some("b"));
        assert_eq!(auto.request.scope.target, "origin:refs/heads/ai6/docs");

        // More than `options` limit is refused naming the setting.
        let most = ApprovalLimits::default().options.or_max();
        let too_many: Vec<ApprovalOption> = (0..=most)
            .map(|i| {
                ApprovalOption::new(
                    format!("o{i}"),
                    format!("Plan {i}"),
                    "",
                    format!("origin:refs/heads/b{i}"),
                )
            })
            .collect();
        let err = ApprovalRequest::try_new(
            "G",
            MissionId::try_new("mission-1").unwrap(),
            RunId::try_new("run-1").unwrap(),
            "007",
            ActionScope::try_new("push", "origin:refs/heads/b0").unwrap(),
            "choose",
            "opts-too-many",
            &ApprovalLimits::default(),
        )
        .unwrap()
        .with_options(too_many)
        .expiring(NOW, HOUR)
        .validate(&ApprovalLimits::default())
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("options"), "{err}");
    }

    fn a_request_form_validates_schema_answers_and_refuses_secrets(store: &dyn Store) {
        let registry = store.handle();
        let schema = serde_json::from_value(serde_json::json!({
            "type": "object",
            "properties": {
                "target_env": {
                    "type": "string",
                    "title": "Environment",
                    "enum": ["staging", "production"]
                },
                "replicas": {
                    "type": "integer",
                    "title": "Replicas",
                    "minimum": 1,
                    "maximum": 10
                }
            },
            "required": ["target_env", "replicas"]
        }))
        .unwrap();
        let asked = request("form-1", QUESTION_KIND, "Deploy parameters")
            .asking_question("Deploy parameters")
            .with_form(schema)
            .expiring(NOW, HOUR);
        registry.request_approval(&asked).unwrap();
        let pending = registry.pending_approvals("G", NOW + 1.0).unwrap();
        assert!(pending[0].question);
        assert_eq!(pending[0].title.as_deref(), Some("Deploy parameters"));

        // Missing or wrong-typed answers are refused.
        for bad in [
            serde_json::json!({ "target_env": "staging" }),
            serde_json::json!({ "target_env": "staging", "replicas": "three" }),
            serde_json::json!({ "target_env": "invalid", "replicas": 2 }),
            serde_json::json!({ "target_env": "staging", "replicas": 2, "extra": true }),
        ] {
            let answers = serde_json::from_value(bad.clone()).unwrap();
            assert_eq!(
                registry
                    .decide_approval(
                        "G",
                        &asked.id,
                        &Ruling::approve("ana", NOW + 2.0, NOW + 60.0).with_answers(answers),
                    )
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput,
                "{bad}"
            );
        }

        let good: ApprovalAnswers = serde_json::from_value(
            serde_json::json!({ "target_env": "production", "replicas": 3 }),
        )
        .unwrap();
        let decided = registry
            .decide_approval(
                "G",
                &asked.id,
                &Ruling::approve("ana", NOW + 3.0, NOW + 600.0).with_answers(good.clone()),
            )
            .unwrap();
        assert_eq!(decided.answers.as_ref(), Some(&good));
        // A question is not green ink: `live_approval` and `lapsed_approvals` ignore it.
        assert!(
            registry
                .live_approval(
                    "G",
                    "mission-1",
                    &ActionScope::try_new(QUESTION_KIND, "Deploy parameters").unwrap(),
                    NOW + 4.0,
                )
                .unwrap()
                .is_none()
        );
        assert!(
            registry
                .lapsed_approvals("G", 0.0, NOW + 700.0)
                .unwrap()
                .is_empty()
        );

        // Sensitive fields (`x-sensitive` and `writeOnly`) are refused pointing to `secret_request`.
        for key in ["x-sensitive", "writeOnly"] {
            let sensitive = serde_json::from_value(serde_json::json!({
                "type": "object",
                "properties": {
                    "token": { "type": "string", key: true }
                }
            }))
            .unwrap();
            let err = validate_form_schema(&sensitive, &ApprovalLimits::default()).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
            assert!(err.to_string().contains("secret_request"), "{err}");
        }

        // More than `form_fields` fields is refused naming the setting.
        let most = ApprovalLimits::default().form_fields.or_max();
        let mut props = serde_json::Map::new();
        for i in 0..=most {
            props.insert(format!("f{i}"), serde_json::json!({ "type": "string" }));
        }
        let too_many =
            serde_json::from_value(serde_json::json!({ "type": "object", "properties": props }))
                .unwrap();
        let err = validate_form_schema(&too_many, &ApprovalLimits::default()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("form_fields"), "{err}");
    }
}
