//! The messages of the link to a person's own agent (ACP v1) as typed values.
//!
//! What Moneypenny sends is written member for member as it always was (the SDK's
//! `ClientCapabilities` would add `fs` and `terminal` members to `initialize`). What the agent
//! sends is read leniently, as it always was: a member of another type counts as absent, so one
//! odd member never costs the rest of a message.

use agent_client_protocol::UntypedMessage;
use ai6::wire::OpaqueJson;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

// typed-boundary: free-form the SDK answers an untyped request with JSON text
pub(super) type Answer = serde_json::Value;

/// What the SDK handed back for an untyped request, held for typed reading.
pub(super) fn held(answer: Answer) -> OpaqueJson {
    OpaqueJson::capture(answer).expect("an answer is JSON")
}

/// `reply` as the answer to an untyped request.
pub(super) fn answer(reply: &PermissionReply) -> Answer {
    serde_json::to_value(reply).unwrap_or_default()
}

/// `value` as `T`, or `None` when it is something else.
pub(super) fn read<T: DeserializeOwned>(value: &OpaqueJson) -> Option<T> {
    value.clone().decode().ok()
}

/// `value` as the struct `T` when it is an object: a list is no message, whatever its members.
pub(super) fn object<T: DeserializeOwned>(value: &OpaqueJson) -> Option<T> {
    value.is_object().then(|| read(value)).flatten()
}

/// The parameters of a message from the agent as `T`; all absent when they are not an object.
pub(super) fn params<T: DeserializeOwned + Default>(message: &UntypedMessage) -> T {
    OpaqueJson::capture(message.params())
        .ok()
        .and_then(|params| object(&params))
        .unwrap_or_default()
}

/// A member read as `T` when it is one, and as absent otherwise.
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    Ok(Option::<OpaqueJson>::deserialize(deserializer)?.and_then(|member| read(&member)))
}

/// A list read member by member: one that is not a `T` is left out.
fn lenient_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    Ok(lenient::<_, Vec<OpaqueJson>>(deserializer)?
        .unwrap_or_default()
        .iter()
        .filter_map(read)
        .collect())
}

// What Moneypenny sends.

/// `{}`: the client advertises nothing.
#[derive(Serialize)]
pub(super) struct NoCapabilities {}

#[derive(Serialize)]
pub(super) struct ClientInfo {
    pub(super) name: &'static str,
    pub(super) version: &'static str,
}

/// `initialize`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Initialize {
    pub(super) protocol_version: u32,
    pub(super) client_capabilities: NoCapabilities,
    pub(super) client_info: ClientInfo,
}

#[derive(Serialize)]
pub(super) struct Header<'a> {
    pub(super) name: &'static str,
    pub(super) value: &'a str,
}

/// The HTTP MCP server a session is given: Moneypenny's own.
#[derive(Serialize)]
pub(super) struct McpServer<'a> {
    #[serde(rename = "type")]
    pub(super) kind: &'static str,
    pub(super) name: &'static str,
    pub(super) url: &'a str,
    pub(super) headers: Vec<Header<'a>>,
}

/// `session/new`, and `session/resume` and `session/load` with a `session_id`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OpenSession<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) session_id: Option<&'a str>,
    pub(super) cwd: &'static str,
    pub(super) mcp_servers: &'a [McpServer<'a>],
}

#[derive(Serialize)]
pub(super) struct TextBlock<'a> {
    #[serde(rename = "type")]
    pub(super) kind: &'static str,
    pub(super) text: &'a str,
}

/// `session/prompt`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Prompt<'a> {
    pub(super) session_id: &'a str,
    pub(super) prompt: [TextBlock<'a>; 1],
}

/// `session/cancel`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Cancel<'a> {
    pub(super) session_id: &'a str,
}

/// `session/set_mode`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetMode<'a> {
    pub(super) session_id: &'a str,
    pub(super) mode_id: &'a str,
}

/// `session/set_config_option`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetConfigOption<'a> {
    pub(super) session_id: &'a str,
    pub(super) config_id: &'a str,
    pub(super) value: &'a str,
}

/// The answer to `session/request_permission`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PermissionReply {
    pub(super) outcome: Chosen,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub(super) enum Chosen {
    Cancelled,
    Selected {
        #[serde(rename = "optionId")]
        option_id: String,
    },
}

impl PermissionReply {
    pub(super) fn cancelled() -> Self {
        Self {
            outcome: Chosen::Cancelled,
        }
    }

    /// The option `option_id`, or a cancellation when there is none.
    pub(super) fn selecting(option_id: Option<&str>) -> Self {
        Self {
            outcome: match option_id {
                Some(id) => Chosen::Selected {
                    option_id: id.to_owned(),
                },
                None => Chosen::Cancelled,
            },
        }
    }
}

// What the agent sends.

/// The answer to `initialize`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct InitializeReply {
    #[serde(deserialize_with = "lenient")]
    pub(super) protocol_version: Option<u64>,
    #[serde(deserialize_with = "lenient")]
    pub(super) agent_capabilities: Option<AgentCapabilities>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AgentCapabilities {
    #[serde(deserialize_with = "lenient")]
    pub(super) mcp_capabilities: Option<McpCapabilities>,
    #[serde(deserialize_with = "lenient")]
    pub(super) session_capabilities: Option<SessionCapabilities>,
    #[serde(deserialize_with = "lenient")]
    pub(super) load_session: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct McpCapabilities {
    #[serde(deserialize_with = "lenient")]
    pub(super) http: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct SessionCapabilities {
    /// Present (and not null) when the agent can resume a session.
    pub(super) resume: Option<OpaqueJson>,
}

impl InitializeReply {
    pub(super) fn capabilities(self) -> (Option<u64>, AgentCapabilities) {
        (
            self.protocol_version,
            self.agent_capabilities.unwrap_or_default(),
        )
    }
}

/// The session an agent opened or took back.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct SessionReply {
    #[serde(deserialize_with = "lenient")]
    pub(super) session_id: Option<String>,
}

/// What a session offers: its config options and its modes.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct SessionOptions {
    #[serde(deserialize_with = "lenient_list")]
    pub(super) config_options: Vec<ConfigItem>,
    #[serde(deserialize_with = "lenient")]
    pub(super) modes: Option<Modes>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Modes {
    #[serde(deserialize_with = "lenient")]
    pub(super) current_mode_id: Option<String>,
    #[serde(deserialize_with = "lenient_list")]
    pub(super) available_modes: Vec<ModeItem>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct ModeItem {
    #[serde(deserialize_with = "lenient")]
    pub(super) id: Option<String>,
}

/// One config option the agent offers.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ConfigItem {
    #[serde(rename = "type", deserialize_with = "lenient")]
    pub(super) kind: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) id: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) name: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) category: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) current_value: Option<String>,
    #[serde(deserialize_with = "lenient_list")]
    pub(super) options: Vec<ConfigChoice>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct ConfigChoice {
    #[serde(deserialize_with = "lenient")]
    pub(super) value: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) name: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) description: Option<String>,
}

/// The answer to `session/prompt`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct PromptAnswer {
    #[serde(deserialize_with = "lenient")]
    pub(super) stop_reason: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) text: Option<String>,
}

/// The session a message from the agent names.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct SessionNamed {
    #[serde(deserialize_with = "lenient")]
    pub(super) session_id: Option<String>,
}

/// `session/update`'s parameters.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct UpdateParams {
    pub(super) update: Option<OpaqueJson>,
}

/// How an update names itself.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct UpdateKind {
    #[serde(deserialize_with = "lenient")]
    pub(super) session_update: Option<String>,
}

/// An `agent_message_chunk`.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct MessageChunk {
    #[serde(deserialize_with = "lenient")]
    pub(super) content: Option<Content>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Content {
    #[serde(rename = "type", deserialize_with = "lenient")]
    pub(super) kind: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) text: Option<String>,
}

/// A `tool_call` or `tool_call_update`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ToolUpdate {
    #[serde(deserialize_with = "lenient")]
    pub(super) tool_call_id: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) title: Option<String>,
}

/// A `current_mode_update`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ModeUpdate {
    #[serde(deserialize_with = "lenient")]
    pub(super) current_mode_id: Option<String>,
}

/// An `available_commands_update`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct CommandsUpdate {
    #[serde(deserialize_with = "lenient")]
    pub(super) available_commands: Option<Vec<OpaqueJson>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Command {
    #[serde(deserialize_with = "lenient")]
    pub(super) name: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) description: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) input: Option<CommandInput>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct CommandInput {
    #[serde(deserialize_with = "lenient")]
    pub(super) hint: Option<String>,
}

/// A `usage_update`.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct UsageUpdate {
    #[serde(deserialize_with = "lenient")]
    pub(super) used: Option<u64>,
    #[serde(deserialize_with = "lenient")]
    pub(super) cost: Option<Cost>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Cost {
    #[serde(deserialize_with = "lenient")]
    pub(super) amount: Option<f64>,
}

/// `session/request_permission`'s parameters.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct PermissionAsk {
    #[serde(deserialize_with = "lenient")]
    pub(super) tool_call: Option<AskedTool>,
    #[serde(deserialize_with = "lenient_list")]
    pub(super) options: Vec<AskedOption>,
}

/// The tool call a permission is asked for. Its input is the agent's own and passes through.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AskedTool {
    #[serde(deserialize_with = "lenient")]
    pub(super) title: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) kind: Option<String>,
    pub(super) raw_input: Option<OpaqueJson>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AskedOption {
    #[serde(deserialize_with = "lenient")]
    pub(super) kind: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub(super) option_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sent(message: impl Serialize) -> serde_json::Value {
        UntypedMessage::new("m", message).unwrap().params().clone()
    }

    #[test]
    fn what_moneypenny_sends_is_what_it_always_sent() {
        let servers = [McpServer {
            kind: "http",
            name: "moneypenny",
            url: "http://gateway.test/mcp",
            headers: vec![Header {
                name: "Authorization",
                value: "Bearer t0k",
            }],
        }];
        let listed = json!([{
            "type": "http",
            "name": "moneypenny",
            "url": "http://gateway.test/mcp",
            "headers": [{"name": "Authorization", "value": "Bearer t0k"}],
        }]);
        assert_eq!(
            sent(Initialize {
                protocol_version: 1,
                client_capabilities: NoCapabilities {},
                client_info: ClientInfo {
                    name: "moneypenny",
                    version: "9.9.9",
                },
            }),
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {"name": "moneypenny", "version": "9.9.9"},
            })
        );
        assert_eq!(
            sent(OpenSession {
                session_id: Some("s-1"),
                cwd: ".",
                mcp_servers: &servers,
            }),
            json!({"sessionId": "s-1", "cwd": ".", "mcpServers": listed})
        );
        assert_eq!(
            sent(OpenSession {
                session_id: None,
                cwd: ".",
                mcp_servers: &servers,
            }),
            json!({"cwd": ".", "mcpServers": listed})
        );
        assert_eq!(
            sent(Prompt {
                session_id: "s-1",
                prompt: [TextBlock {
                    kind: "text",
                    text: "hello",
                }],
            }),
            json!({"sessionId": "s-1", "prompt": [{"type": "text", "text": "hello"}]})
        );
        assert_eq!(
            sent(Cancel { session_id: "s-1" }),
            json!({"sessionId": "s-1"})
        );
        assert_eq!(
            sent(SetMode {
                session_id: "s-1",
                mode_id: "plan",
            }),
            json!({"sessionId": "s-1", "modeId": "plan"})
        );
        assert_eq!(
            sent(SetConfigOption {
                session_id: "s-1",
                config_id: "model",
                value: "fast",
            }),
            json!({"sessionId": "s-1", "configId": "model", "value": "fast"})
        );
        assert_eq!(
            answer(&PermissionReply::cancelled()),
            json!({"outcome": {"outcome": "cancelled"}})
        );
        assert_eq!(
            answer(&PermissionReply::selecting(Some("allow-1"))),
            json!({"outcome": {"outcome": "selected", "optionId": "allow-1"}})
        );
        assert_eq!(
            answer(&PermissionReply::selecting(None)),
            json!({"outcome": {"outcome": "cancelled"}})
        );
    }

    fn heard<T: DeserializeOwned + Default>(message: serde_json::Value) -> T {
        object(&OpaqueJson::capture(message).unwrap()).unwrap_or_default()
    }

    #[test]
    fn what_the_agent_sends_is_read_member_by_member() {
        let reply: InitializeReply = heard(json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "mcpCapabilities": {"http": true},
                "sessionCapabilities": {"resume": {}},
                "loadSession": true,
            },
        }));
        let (version, caps) = reply.capabilities();
        assert_eq!(version, Some(1));
        assert_eq!(caps.mcp_capabilities.and_then(|mcp| mcp.http), Some(true));
        assert!(caps.session_capabilities.unwrap().resume.is_some());
        assert_eq!(caps.load_session, Some(true));

        // A member of another type is absent, and costs nothing else.
        let odd: InitializeReply = heard(json!({
            "protocolVersion": "1",
            "agentCapabilities": {"mcpCapabilities": {"http": "yes"}, "loadSession": true},
        }));
        let (version, caps) = odd.capabilities();
        assert_eq!(version, None);
        assert_eq!(caps.mcp_capabilities.and_then(|mcp| mcp.http), None);
        assert_eq!(caps.load_session, Some(true));
        let none: InitializeReply = heard(json!([1]));
        assert_eq!(none.capabilities().0, None);

        let options: SessionOptions = heard(json!({
            "configOptions": [
                {"id": "model", "name": 5, "category": "model", "currentValue": "fast",
                 "options": [{"value": "fast"}, {"name": "no value"}, {"value": "slow", "name": "Slow"}]},
                {"name": "no id"},
                "not an object",
            ],
            "modes": {"currentModeId": "plan", "availableModes": [{"id": "plan"}, {"id": 3}, {}]},
        }));
        assert_eq!(options.config_options.len(), 2);
        let model = &options.config_options[0];
        assert_eq!(
            (model.id.as_deref(), model.name.as_deref()),
            (Some("model"), None)
        );
        assert_eq!(model.options.len(), 3);
        let modes = options.modes.unwrap();
        assert_eq!(modes.current_mode_id.as_deref(), Some("plan"));
        assert_eq!(
            modes
                .available_modes
                .iter()
                .map(|mode| mode.id.as_deref())
                .collect::<Vec<_>>(),
            [Some("plan"), None, None]
        );

        let ask: PermissionAsk = heard(json!({
            "toolCall": {"title": "Run it", "kind": 7, "rawInput": {"cmd": "ls"}},
            "options": [{"kind": "allow_once", "optionId": "a"}, 5],
        }));
        let tool = ask.tool_call.unwrap();
        assert_eq!((tool.title.as_deref(), tool.kind), (Some("Run it"), None));
        assert!(tool.raw_input.is_some());
        assert_eq!(ask.options.len(), 1);
        let usage: UsageUpdate = heard(json!({"used": 5.5, "cost": {"amount": 2}}));
        assert_eq!(usage.used, None);
        assert_eq!(usage.cost.and_then(|cost| cost.amount), Some(2.0));
    }
}
