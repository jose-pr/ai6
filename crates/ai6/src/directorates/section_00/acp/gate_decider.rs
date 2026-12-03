//! The green-ink gate as a [`PermissionDecider`]: an external agent's request to run a shell
//! command is judged by the same function a Claude Code `PreToolUse` hook calls.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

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

/// The command line an `execute` request names: a string `command`, or an argument vector.
fn command_of(input: &Value) -> Option<String> {
    let command = input.get("command").or_else(|| input.get("cmd"))?;
    match command {
        Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        Value::Array(parts) => {
            let parts: Option<Vec<&str>> = parts.iter().map(Value::as_str).collect();
            parts
                .filter(|parts| !parts.is_empty())
                .map(|parts| parts.join(" "))
        }
        _ => None,
    }
}

impl PermissionDecider for GateDecider {
    fn decide(&self, request: &PermissionRequest) -> PermissionDecision {
        if request.kind.as_deref() != Some("execute") {
            return PermissionDecision::Allow;
        }
        let Some(command) = request.raw_input.as_ref().and_then(command_of) else {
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
pub fn elicitation_to_schema(request: &Elicitation) -> Option<Value> {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for field in &request.fields {
        let mut prop = Map::new();
        if let Some(title) = &field.title {
            prop.insert("title".to_owned(), Value::String(title.clone()));
        }
        if let Some(description) = &field.description {
            prop.insert("description".to_owned(), Value::String(description.clone()));
        }
        match &field.kind {
            ElicitationFieldKind::Text {
                min_length,
                max_length,
                format,
                default,
            } => {
                prop.insert("type".to_owned(), Value::String("string".to_owned()));
                if let Some(min) = min_length {
                    prop.insert("minLength".to_owned(), json!(min));
                }
                if let Some(max) = max_length {
                    prop.insert("maxLength".to_owned(), json!(max));
                }
                if let Some(fmt) = format {
                    prop.insert("format".to_owned(), Value::String(fmt.clone()));
                }
                if let Some(def) = default {
                    prop.insert("default".to_owned(), Value::String(def.clone()));
                }
            }
            ElicitationFieldKind::Choice { options, default } => {
                prop.insert("type".to_owned(), Value::String("string".to_owned()));
                let one_of: Vec<Value> = options
                    .iter()
                    .map(|opt| {
                        let mut item = json!({ "const": opt.value, "title": opt.title });
                        if let Some(desc) = &opt.description {
                            item["description"] = Value::String(desc.clone());
                        }
                        item
                    })
                    .collect();
                prop.insert("oneOf".to_owned(), Value::Array(one_of));
                if let Some(def) = default {
                    prop.insert("default".to_owned(), Value::String(def.clone()));
                }
            }
            ElicitationFieldKind::Choices {
                options,
                min_items,
                max_items,
                default,
            } => {
                prop.insert("type".to_owned(), Value::String("array".to_owned()));
                let any_of: Vec<Value> = options
                    .iter()
                    .map(|opt| {
                        let mut item = json!({ "const": opt.value, "title": opt.title });
                        if let Some(desc) = &opt.description {
                            item["description"] = Value::String(desc.clone());
                        }
                        item
                    })
                    .collect();
                prop.insert(
                    "items".to_owned(),
                    json!({ "type": "string", "anyOf": any_of }),
                );
                if let Some(min) = min_items {
                    prop.insert("minItems".to_owned(), json!(min));
                }
                if let Some(max) = max_items {
                    prop.insert("maxItems".to_owned(), json!(max));
                }
                if let Some(def) = default {
                    prop.insert("default".to_owned(), json!(def));
                }
            }
            ElicitationFieldKind::Number {
                minimum,
                maximum,
                default,
            } => {
                prop.insert("type".to_owned(), Value::String("number".to_owned()));
                if let Some(min) = minimum {
                    prop.insert("minimum".to_owned(), json!(min));
                }
                if let Some(max) = maximum {
                    prop.insert("maximum".to_owned(), json!(max));
                }
                if let Some(def) = default {
                    prop.insert("default".to_owned(), json!(def));
                }
            }
            ElicitationFieldKind::Integer {
                minimum,
                maximum,
                default,
            } => {
                prop.insert("type".to_owned(), Value::String("integer".to_owned()));
                if let Some(min) = minimum {
                    prop.insert("minimum".to_owned(), json!(min));
                }
                if let Some(max) = maximum {
                    prop.insert("maximum".to_owned(), json!(max));
                }
                if let Some(def) = default {
                    prop.insert("default".to_owned(), json!(def));
                }
            }
            ElicitationFieldKind::Boolean { default } => {
                prop.insert("type".to_owned(), Value::String("boolean".to_owned()));
                if let Some(def) = default {
                    prop.insert("default".to_owned(), json!(def));
                }
            }
            _ => return None,
        }
        properties.insert(field.name.clone(), Value::Object(prop));
        if field.required {
            required.push(Value::String(field.name.clone()));
        }
    }
    let mut schema = Map::new();
    schema.insert("type".to_owned(), Value::String("object".to_owned()));
    if let Some(title) = &request.title {
        schema.insert("title".to_owned(), Value::String(title.clone()));
    }
    if let Some(desc) = &request.description {
        schema.insert("description".to_owned(), Value::String(desc.clone()));
    }
    schema.insert("properties".to_owned(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".to_owned(), Value::Array(required));
    }
    schema.insert("additionalProperties".to_owned(), Value::Bool(false));
    Some(Value::Object(schema))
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
        let args = json!({
            "title": title,
            "form": form,
            "reason": reason,
            "idempotency_key": key,
        });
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

fn read_reply(text: &str) -> Option<ElicitationAnswer> {
    let Ok(answer) = serde_json::from_str::<Value>(text) else {
        return Some(ElicitationAnswer::Cancel);
    };
    match answer.get("status").and_then(Value::as_str) {
        Some("approved") => Some(
            answer
                .get("answers")
                .and_then(Value::as_object)
                .map_or(ElicitationAnswer::Cancel, |map| {
                    ElicitationAnswer::Accept(map.clone())
                }),
        ),
        Some("rejected") => Some(ElicitationAnswer::Decline),
        Some("pending") => None,
        _ => Some(ElicitationAnswer::Cancel),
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
