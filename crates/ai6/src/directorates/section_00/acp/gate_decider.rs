//! The green-ink gate as a [`PermissionDecider`]: an external agent's request to run a shell
//! command is judged by the same function a Claude Code `PreToolUse` hook calls.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use guatiao::schema::{SchemaDoc, vocab};
use guatiao::{List, Map, Value};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

use crate::directorates::registry::approvals::{ApprovalAnswers, ApprovalForm};

use super::{
    Elicitation, ElicitationAnswer, ElicitationFieldKind, Elicitor, PermissionDecider,
    PermissionDecision, PermissionRequest,
};
use crate::directorates::section_00::gate::{GateClient, GateVerdict, gate};

/// Asks the Station, through the Run's own Cable endpoint, whether a command may run.
///
/// A request for a tool that is not a shell command (`read`, `edit`, `search`, ...) is
/// allowed: green ink governs the steps a command takes, as it does for a hook. An `execute`
/// request that names no command is refused.
#[derive(Debug)]
pub struct GateDecider {
    client: Option<GateClient>,
    cwd: PathBuf,
}

impl GateDecider {
    /// A decider for a Run started with `environment`, whose commands run in `cwd`. Without
    /// a Cable endpoint in the environment, a governed step is held.
    pub fn from_environment(
        environment: &BTreeMap<String, String>,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            client: GateClient::from_environment(environment),
            cwd: cwd.into(),
        }
    }
}

/// The shell command input each harness supplies, with the original alternate key.
#[derive(Deserialize)]
struct ExecuteInput {
    #[serde(default)]
    command: CommandLine,
    #[serde(default)]
    cmd: CommandLine,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum CommandLine {
    Text(String),
    Parts(Vec<String>),
    Invalid(IgnoredAny),
    #[default]
    Missing,
}

impl ExecuteInput {
    fn command(self) -> Option<String> {
        let command = match self.command {
            CommandLine::Missing => self.cmd,
            command => command,
        };
        match command {
            CommandLine::Text(text) if !text.trim().is_empty() => Some(text),
            CommandLine::Parts(parts) if !parts.is_empty() => Some(parts.join(" ")),
            _ => None,
        }
    }
}

impl PermissionDecider for GateDecider {
    fn decide(&self, request: &PermissionRequest) -> PermissionDecision {
        if request.kind.as_deref() != Some("execute") {
            return PermissionDecision::Allow;
        }
        let Some(command) = request
            .raw_input
            .as_ref()
            .and_then(|input| ExecuteInput::deserialize(input).ok())
            .and_then(ExecuteInput::command)
        else {
            return PermissionDecision::Deny(
                "Green ink: the request names no command, so it is held.".to_owned(),
            );
        };
        match gate(&command, Some(&self.cwd), self.client.as_ref()) {
            GateVerdict::Allow => PermissionDecision::Allow,
            GateVerdict::Hold(reason) => PermissionDecision::Deny(reason),
        }
    }
}

/// Converts an ACP [`Elicitation`] into a JSON Schema object suitable for `ask_person` and
/// `guatiao-intake` forms; returns `None` if any field is of an unsupported kind.
pub fn elicitation_to_schema(request: &Elicitation) -> Option<ApprovalForm> {
    let mut root = Map::new();
    root.set(vocab::TYPE, "object");
    root.set(vocab::PROPERTIES, Map::new());
    let mut schema = SchemaDoc::from_value(&root.into()).ok()?;
    schema.set_title(request.title.as_deref());
    schema.set_description(request.description.as_deref());
    for field in &request.fields {
        let mut member = field_schema(&field.kind)?;
        member.set_title(field.title.as_deref());
        member.set_description(field.description.as_deref());
        schema.insert_property(&field.name, member, field.required);
    }
    keyword(&mut schema, vocab::ADDITIONAL_PROPERTIES, false);
    Some(schema.into())
}

fn keyword(schema: &mut SchemaDoc, key: &str, value: impl Into<Value>) {
    schema
        .set_extra(key, value)
        .expect("an unreserved schema keyword");
}

fn typed_schema(kind: &str) -> SchemaDoc {
    let mut schema = SchemaDoc::new();
    keyword(&mut schema, vocab::TYPE, kind);
    schema
}

fn optional(schema: &mut SchemaDoc, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        keyword(schema, key, value);
    }
}

fn choices(options: &[super::ElicitationChoice]) -> Option<List> {
    options
        .iter()
        .map(|option| {
            let mut choice = SchemaDoc::new();
            keyword(&mut choice, vocab::CONST, option.value.as_str());
            choice.set_title(Some(&option.title));
            choice.set_description(option.description.as_deref());
            choice.to_value().ok()
        })
        .collect()
}

fn field_schema(kind: &ElicitationFieldKind) -> Option<SchemaDoc> {
    Some(match kind {
        ElicitationFieldKind::Text {
            min_length,
            max_length,
            format,
            default,
        } => {
            let mut schema = typed_schema("string");
            optional(&mut schema, vocab::MIN_LENGTH, *min_length);
            optional(&mut schema, vocab::MAX_LENGTH, *max_length);
            optional(&mut schema, vocab::FORMAT, format.as_deref());
            optional(&mut schema, vocab::DEFAULT, default.as_deref());
            schema
        }
        ElicitationFieldKind::Choice { options, default } => {
            let mut schema = typed_schema("string");
            keyword(&mut schema, vocab::ONE_OF, choices(options)?);
            optional(&mut schema, vocab::DEFAULT, default.as_deref());
            schema
        }
        ElicitationFieldKind::Choices {
            options,
            min_items,
            max_items,
            default,
        } => {
            let mut schema = typed_schema("array");
            let mut items = typed_schema("string");
            keyword(&mut items, vocab::ANY_OF, choices(options)?);
            schema.set_items(items);
            optional(&mut schema, vocab::MIN_ITEMS, *min_items);
            optional(&mut schema, vocab::MAX_ITEMS, *max_items);
            optional(
                &mut schema,
                "default",
                default
                    .as_ref()
                    .map(|items| items.iter().map(String::as_str).collect::<List>()),
            );
            schema
        }
        ElicitationFieldKind::Number {
            minimum,
            maximum,
            default,
        } => {
            let mut schema = typed_schema("number");
            // The JSON encoder wrote non-finite numbers as null.
            let finite = |number: f64| Value::try_from(number).unwrap_or_else(|_| Value::null());
            optional(&mut schema, vocab::MINIMUM, minimum.map(finite));
            optional(&mut schema, vocab::MAXIMUM, maximum.map(finite));
            optional(&mut schema, vocab::DEFAULT, default.map(finite));
            schema
        }
        ElicitationFieldKind::Integer {
            minimum,
            maximum,
            default,
        } => {
            let mut schema = typed_schema("integer");
            optional(&mut schema, vocab::MINIMUM, *minimum);
            optional(&mut schema, vocab::MAXIMUM, *maximum);
            optional(&mut schema, vocab::DEFAULT, *default);
            schema
        }
        ElicitationFieldKind::Boolean { default } => {
            let mut schema = typed_schema("boolean");
            optional(&mut schema, vocab::DEFAULT, *default);
            schema
        }
        _ => return None,
    })
}

#[derive(Serialize)]
struct AskPerson {
    title: String,
    form: ApprovalForm,
    reason: String,
    idempotency_key: String,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum QuestionReply {
    Approved { answers: ApprovalAnswers },
    Pending,
    Rejected,
    Expired,
}

fn read_reply(text: &str) -> Option<ElicitationAnswer> {
    match serde_json::from_str::<QuestionReply>(text) {
        Ok(QuestionReply::Pending) => None,
        Ok(QuestionReply::Rejected) => Some(ElicitationAnswer::Decline),
        Ok(QuestionReply::Approved { answers }) => Some(
            serde_json::to_value(answers)
                .and_then(serde_json::Map::deserialize)
                .map(ElicitationAnswer::Accept)
                .unwrap_or(ElicitationAnswer::Cancel),
        ),
        _ => Some(ElicitationAnswer::Cancel),
    }
}

/// Bridges an ACP agent's `elicitation/create` (form mode) to the Station's `ask_person` tool
/// over the Run's Cable endpoint, waiting until the person answers.
#[derive(Debug)]
pub struct GateElicitor {
    client: GateClient,
    next_id: AtomicU64,
}

impl GateElicitor {
    /// An elicitor for a Run started with `environment`; `None` without a Cable endpoint.
    pub fn from_environment(environment: &BTreeMap<String, String>) -> Option<Self> {
        GateClient::from_environment(environment).map(|client| Self {
            client,
            next_id: AtomicU64::new(1),
        })
    }
}

impl Elicitor for GateElicitor {
    fn elicit(&self, request: &Elicitation) -> ElicitationAnswer {
        let Some(form) = elicitation_to_schema(request) else {
            return ElicitationAnswer::Cancel;
        };
        let title = request
            .title
            .clone()
            .unwrap_or_else(|| "Question from agent".to_owned());
        let reason = if request.message.trim().is_empty() {
            title.clone()
        } else {
            request.message.clone()
        };
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let key = format!(
            "elicit-{}-{}-{seq}",
            request.session_id,
            request.tool_call_id.as_deref().unwrap_or("form")
        );
        let args = AskPerson {
            title,
            form,
            reason,
            idempotency_key: key,
        };
        loop {
            let Ok(text) = self.client.call_tool("ask_person", &args) else {
                return ElicitationAnswer::Cancel;
            };
            if let Some(answer) = read_reply(&text) {
                return answer;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[test]
fn typed_boundary_gate_reply_fixture() {
    let fixtures: Vec<serde_json::Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/typed_acp_gate.json"
    )))
    .unwrap();
    let decoded: Vec<_> = fixtures
        .iter()
        .map(|reply| read_reply(&reply.to_string()))
        .collect();
    assert_eq!(
        decoded,
        [
            None,
            Some(ElicitationAnswer::Accept(
                fixtures[1]["answers"].as_object().unwrap().clone()
            )),
            Some(ElicitationAnswer::Decline),
            Some(ElicitationAnswer::Cancel),
        ]
    );
}
