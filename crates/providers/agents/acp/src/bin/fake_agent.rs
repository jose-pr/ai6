//! A scripted ACP agent on standard input and output, for the handler's tests. The script is
//! in its environment: `FAKE_ECHO_ENV=NAME` makes its reply carry that variable's value,
//! `FAKE_ASK=KIND` has it ask leave to use a tool of that kind and report the answer
//! (`FAKE_ASK_SESSION=ID` asks as that session, `FAKE_ASK_OPTIONS=JSON` offers those options),
//! `FAKE_ASK_TOKEN=1` puts the MCP server's authorization header in the tool's input,
//! `FAKE_ASK_FLOOD=N` sends N requests at once, `FAKE_ASK_TITLE=TEXT` and `FAKE_TOOL_TITLE=TEXT`
//! name the tool it asks about and the one it runs, `FAKE_COMMAND_PADDING=N` lengthens each
//! `FAKE_COMMANDS` description by N bytes, `FAKE_IDLE_UPDATES=N` volunteers N message chunks
//! after `session/new`, `FAKE_MODE_UPDATES=1` has `session/set_mode` report a `current_mode_update`,
//! `FAKE_UNASKED=KIND` runs such a tool without asking, `FAKE_COST=AMOUNT` reports a cost,
//! `FAKE_STOP=REASON` ends the turn with that stop reason, `FAKE_ERROR=1` fails the prompt,
//! `FAKE_ERROR_DATA=JSON` fails it as an internal error carrying that `data`,
//! `FAKE_MCP_LIST=1` has its reply carry the `mcpServers` of its `session/new` as JSON,
//! `FAKE_NO_HTTP=1` leaves out HTTP MCP support, `FAKE_INIT_DELAY_MS=N` delays `initialize`,
//! `FAKE_RESUME=1` advertises `session/resume`, `FAKE_DIE=1` exits mid-turn after writing
//! `FAKE_LAST_WORDS` (or its own) to standard error, and `FAKE_OPTIONS=1` says what a Run
//! can start with before any Run: a model option of two values, an effort option of two, and one
//! other option (`FAKE_MODES=1` adds two modes, else it says it has none to tell; `FAKE_SESSIONS=1`
//! lists one session, `FAKE_SESSIONS=more` gives a next page each time). `FAKE_COMMANDS=NAME,...`
//! advertises those slash commands (`available_commands_update`) when a session opens; a prompt
//! that is `/compact` or begins `/compact ` is then answered with `compacted:BEFORE->AFTER` and a
//! context-size update, and every `session/new` gives the next session id (`fake-1`, `fake-2`).
//!
//! `FAKE_AGENT_NAME=NAME` makes `initialize` say `agentInfo.name`. `FAKE_WORK_FILE=PATH` has it
//! write `worked` to PATH, as a real agent does: through the client's `fs/write_text_file` when
//! `initialize` said the client has it, else itself; `FAKE_WORK_RUN=PROGRAM ARG...` has it run the
//! command the same way (the client's `terminal/*`, else a process of its own); `FAKE_WORK_OWN=1`
//! makes both its own whatever the client offers. Its reply says `client_fs:BOOL client_terminal:BOOL`
//! (what the client offered), and `file:client|own|failed` and `run:client|own|failed:OUTPUT`.
//!
//! `FAKE_CABLES=JSON` has it use the `ai6-cables` MCP server its Run was given: it lists
//! the tools, then makes each call of the array (`{"tool", "args"}`), repeating one that has
//! `"until": TEXT` until the answers so far hold TEXT or `FAKE_CABLES_WAIT_MS` (30000) pass.
//! A call with `"reply_to": TEXT` is given the `cable_id` of a Cable read earlier whose body holds
//! TEXT. Its reply says `tools:NAME,...` and then `TOOL=>ANSWERS` for each call, on lines of their
//! own.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agent_client_protocol::{
    Agent, Client, ConnectionTo, Responder, UntypedMessage, on_receive_notification,
    on_receive_request,
};
use ai6::directorates::section_00::acp::UNBOUNDED_LINE_BYTES;
use coqui_acp::lines::over_io;
use serde_json::{Value, json};

/// The answer to a prompt `FAKE_HOLD` keeps until `session/cancel`, as a real agent's model turn,
/// and whether that has arrived already.
type Held = Arc<Mutex<(Option<Responder<Value>>, bool)>>;

/// What the client's `initialize` said it has: `(fs.writeTextFile, terminal)`.
static CLIENT_HAS: Mutex<(bool, bool)> = Mutex::new((false, false));

/// How many sessions this process has opened; the current one is `fake-N`.
static SESSIONS: AtomicUsize = AtomicUsize::new(0);

fn session_id() -> String {
    format!("fake-{}", SESSIONS.load(Ordering::SeqCst).max(1))
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// A client of one MCP server over streamable HTTP, as much of it as the fake needs.
struct Mcp {
    url: String,
    headers: Vec<(String, String)>,
    run: Option<String>,
    agent: ureq::Agent,
    next: u64,
}

impl Mcp {
    /// The server named `name` among a Run's `mcpServers`.
    fn of(servers: &Value, name: &str) -> Option<Self> {
        let server = servers
            .as_array()?
            .iter()
            .find(|server| server["name"] == name)?;
        let headers = server["headers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|header| {
                Some((
                    header["name"].as_str()?.to_owned(),
                    header["value"].as_str()?.to_owned(),
                ))
            })
            .collect();
        Some(Self {
            url: server["url"].as_str()?.to_owned(),
            headers,
            run: None,
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into(),
            next: 1,
        })
    }

    /// Sends one JSON-RPC message; a request's answer, or `Null` for a notification.
    fn send(&mut self, method: &str, params: Value, notification: bool) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        let mut message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        if !notification {
            message["id"] = json!(id);
        }
        let mut request = self
            .agent
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        if let Some(run) = &self.run {
            request = request
                .header("mcp-session-id", run)
                .header("mcp-protocol-version", "2025-06-18");
        }
        let mut response = request
            .send(message.to_string())
            .map_err(|error| format!("{method}: {error}"))?;
        if let Some(run) = response.headers().get("mcp-session-id") {
            self.run = run.to_str().ok().map(str::to_owned);
        }
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|error| format!("{method}: {error}"))?;
        if notification {
            return Ok(Value::Null);
        }
        if status != 200 {
            return Err(format!("{method}: HTTP {status}: {body}"));
        }
        let answer = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .chain(std::iter::once(body.as_str()))
            .filter_map(|text| serde_json::from_str::<Value>(text.trim()).ok())
            .find(|value| value["id"] == json!(id))
            .ok_or_else(|| format!("{method}: no answer in {body:?}"))?;
        match answer.get("error") {
            Some(error) => Err(format!("{method}: {error}")),
            None => Ok(answer["result"].clone()),
        }
    }

    fn connect(&mut self) -> Result<Vec<String>, String> {
        self.send(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "ai6-acp-fake-agent", "version": "0"}}),
            false,
        )?;
        self.send("notifications/initialized", json!({}), true)?;
        let listed = self.send("tools/list", json!({}), false)?;
        Ok(listed["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect())
    }

    /// The text a tool call answers, an error's included.
    fn call(&mut self, tool: &str, args: &Value) -> String {
        match self.send(
            "tools/call",
            json!({"name": tool, "arguments": args}),
            false,
        ) {
            Ok(result) => result["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join(" "),
            Err(error) => format!("ERROR {error}"),
        }
    }
}

/// What `FAKE_CABLES` asks of the Cable tools, in the reply's words.
fn use_cables(servers: &Value, script: &str) -> String {
    let Ok(Value::Array(steps)) = serde_json::from_str::<Value>(script) else {
        return "cables:unreadable script".to_owned();
    };
    let Some(mut mcp) = Mcp::of(servers, "ai6-cables") else {
        return "cables:no ai6-cables server".to_owned();
    };
    let tools = match mcp.connect() {
        Ok(tools) => tools,
        Err(error) => return format!("cables:{error}"),
    };
    let wait = std::time::Duration::from_millis(
        var("FAKE_CABLES_WAIT_MS")
            .and_then(|value| value.parse().ok())
            .unwrap_or(30_000),
    );
    let mut lines = vec![format!("tools:{}", tools.join(","))];
    // A read hands each Cable over once, so a later step may wait for what an earlier one read.
    let mut seen = String::new();
    for step in steps {
        let tool = step["tool"].as_str().unwrap_or_default();
        let mut args = step.get("args").cloned().unwrap_or_else(|| json!({}));
        if let Some(text) = step["reply_to"].as_str()
            && let Some(cable) = cable_read(&lines, text)
        {
            args["cable_id"] = json!(cable);
        }
        let deadline = std::time::Instant::now() + wait;
        let mut answers = vec![mcp.call(tool, &args)];
        seen.push_str(&answers[0]);
        if let Some(until) = step["until"].as_str() {
            while !seen.contains(until) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let answer = mcp.call(tool, &args);
                seen.push_str(&answer);
                answers.push(answer);
            }
        }
        answers.retain(|answer| answer != "[]");
        lines.push(format!("{tool}=>{}", answers.join(" | ")));
    }
    lines.join("\n")
}

/// The `cable_id` of a Cable among the reply lines' reads whose body holds `text`.
fn cable_read(lines: &[String], text: &str) -> Option<String> {
    lines
        .iter()
        .filter_map(|line| line.strip_prefix("read_cables=>"))
        .flat_map(|answers| answers.split(" | "))
        .filter_map(|answer| serde_json::from_str::<Vec<Value>>(answer).ok())
        .flatten()
        .find(|cable| {
            cable["body"]
                .as_str()
                .is_some_and(|body| body.contains(text))
        })
        .and_then(|cable| cable["cable_id"].as_str().map(str::to_owned))
}

fn use_moneypenny_mcp(servers: &Value, script: &str) -> String {
    let Ok(steps) = serde_json::from_str::<Vec<Value>>(script) else {
        return "moneypenny:unreadable script".to_owned();
    };
    let Some(mut mcp) = Mcp::of(servers, "moneypenny") else {
        return "moneypenny:no moneypenny server".to_owned();
    };
    let tools = match mcp.connect() {
        Ok(tools) => tools,
        Err(error) => return format!("moneypenny:{error}"),
    };
    let mut lines = vec![format!("tools:{}", tools.join(","))];
    for step in steps {
        let tool = step["tool"].as_str().unwrap_or_default();
        let args = step.get("args").cloned().unwrap_or_else(|| json!({}));
        let answer = mcp.call(tool, &args);
        lines.push(format!("{tool}=>{answer}"));
    }
    lines.join("\n")
}

/// The active model, effort and mode across calls in this process.
struct SettingsState {
    model: String,
    effort: String,
    style: String,
    mode: String,
}

fn settings_state() -> &'static Mutex<SettingsState> {
    static STATE: std::sync::OnceLock<Mutex<SettingsState>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| {
        let initial_mode = var("FAKE_MODE_IDS")
            .and_then(|ids| ids.split(',').next().map(str::trim).map(str::to_owned))
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| "ask".to_owned());
        Mutex::new(SettingsState {
            model: "fast".to_owned(),
            effort: "low".to_owned(),
            style: "terse".to_owned(),
            mode: initial_mode,
        })
    })
}

fn options_payload() -> Value {
    let state = settings_state().lock().unwrap();
    let mut answer = json!({
        "configOptions": [
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": state.model,
                "options": [
                    {"value": "fast", "name": "Fast"},
                    {"value": "deep", "name": "Deep", "description": "Thinks longer"},
                ],
            },
            {
                "id": "effort",
                "name": "Effort",
                "category": "thought_level",
                "type": "select",
                "currentValue": state.effort,
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "high", "name": "High"},
                ],
            },
            {
                "id": "style",
                "name": "Style",
                "type": "select",
                "currentValue": state.style,
                "options": [{"value": "terse", "name": "Terse"}, {"value": "plain", "name": "Plain"}],
            },
        ],
    });
    if let Some(ids) = var("FAKE_MODE_IDS") {
        let available: Vec<Value> = ids
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| json!({"id": id, "name": id}))
            .collect();
        answer["modes"] = json!({
            "currentModeId": state.mode,
            "availableModes": available,
        });
    } else if var("FAKE_MODES").is_some() {
        answer["modes"] = json!({
            "currentModeId": state.mode,
            "availableModes": [
                {"id": "ask", "name": "Ask"},
                {"id": "plan", "name": "Plan", "description": "Plans first"},
            ],
        });
    } else {
        answer["unknown"] = json!({"modes": "the fake agent has no modes"});
    }
    answer
}

fn update(cx: &ConnectionTo<Client>, update: Value) {
    if let Ok(message) = UntypedMessage::new(
        "session/update",
        json!({"sessionId": session_id(), "update": update}),
    ) {
        let _ = cx.send_notification(message);
    }
}

/// Sends `FAKE_COMMANDS` as the agent's command list, right after `session/new` answers, as Grok does.
fn advertise(cx: &ConnectionTo<Client>) {
    if let Some(names) = var("FAKE_COMMANDS") {
        let commands: Vec<Value> = names
            .split(',')
            .map(|name| {
                let padding = "x".repeat(
                    var("FAKE_COMMAND_PADDING")
                        .and_then(|bytes| bytes.parse().ok())
                        .unwrap_or(0),
                );
                json!({"name": name, "description": format!("the fake {name}{padding}")})
            })
            .collect();
        update(
            cx,
            json!({"sessionUpdate": "available_commands_update", "availableCommands": commands}),
        );
    }
    // `FAKE_IDLE_UPDATES=N`: N message chunks the agent volunteers outside any turn.
    if let Some(count) = var("FAKE_IDLE_UPDATES").and_then(|count| count.parse::<usize>().ok()) {
        for index in 0..count {
            update(
                cx,
                json!({"sessionUpdate": "agent_message_chunk",
                       "content": {"type": "text", "text": format!("IDLE-SPAM-{index}")}}),
            );
        }
    }
}

/// A request to the client, and its answer.
fn ask_client(cx: &ConnectionTo<Client>, method: &str, params: Value) -> Result<Value, String> {
    let asked = UntypedMessage::new(method, params).map_err(|error| error.to_string())?;
    futures::executor::block_on(cx.send_request(asked).block_task())
        .map_err(|error| error.to_string())
}

/// What `FAKE_WORK_FILE` and `FAKE_WORK_RUN` ask of the agent, in the reply's words.
fn do_work(cx: &ConnectionTo<Client>) -> String {
    let (client_fs, client_terminal) = *CLIENT_HAS.lock().unwrap();
    let own = var("FAKE_WORK_OWN").is_some();
    let mut said = format!(" client_fs:{client_fs} client_terminal:{client_terminal}");
    if let Some(path) = var("FAKE_WORK_FILE") {
        let how = if client_fs && !own {
            ask_client(
                cx,
                "fs/write_text_file",
                json!({"sessionId": session_id(), "path": path, "content": "worked"}),
            )
            .map(|_| "client")
        } else {
            std::fs::write(&path, "worked")
                .map(|()| "own")
                .map_err(|error| error.to_string())
        };
        said.push_str(&format!(" file:{}", how.unwrap_or("failed")));
    }
    if let Some(command) = var("FAKE_WORK_RUN") {
        let mut words = command.split_whitespace().map(str::to_owned);
        let program = words.next().unwrap_or_default();
        let args: Vec<String> = words.collect();
        let (how, output) = if client_terminal && !own {
            let run = ask_client(
                cx,
                "terminal/create",
                json!({"sessionId": session_id(), "command": program, "args": args}),
            )
            .and_then(|made| {
                let id = made["terminalId"].as_str().unwrap_or_default().to_owned();
                ask_client(
                    cx,
                    "terminal/wait_for_exit",
                    json!({"sessionId": session_id(), "terminalId": id}),
                )?;
                let output = ask_client(
                    cx,
                    "terminal/output",
                    json!({"sessionId": session_id(), "terminalId": id}),
                )?;
                Ok(output["output"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_owned())
            });
            ("client", run)
        } else {
            let run = std::process::Command::new(&program)
                .args(&args)
                .output()
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
                .map_err(|error| error.to_string());
            ("own", run)
        };
        match output {
            Ok(output) => said.push_str(&format!(" run:{how}:{output}")),
            Err(error) => said.push_str(&format!(" run:failed:{error}")),
        }
    }
    said
}

fn handle(
    message: UntypedMessage,
    responder: Responder<Value>,
    cx: ConnectionTo<Client>,
    cwd: &Arc<std::sync::Mutex<String>>,
    held: &Held,
    servers: &Arc<Mutex<Value>>,
) {
    let params = message.params().clone();
    match message.method() {
        "initialize" => {
            let client = &params["clientCapabilities"];
            *CLIENT_HAS.lock().unwrap() = (
                client["fs"]["writeTextFile"] == json!(true),
                client["terminal"] == json!(true),
            );
            let delay = var("FAKE_INIT_DELAY_MS")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(delay));
                let protocol = var("FAKE_PROTOCOL_VERSION")
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(1);
                let mut answer = json!({
                    "protocolVersion": protocol,
                    "agentCapabilities": {
                        "mcpCapabilities": {"http": var("FAKE_NO_HTTP").is_none()},
                        "sessionCapabilities": {
                            "resume": if var("FAKE_RESUME").is_some() { json!({}) } else { Value::Null },
                            "list": if var("FAKE_SESSIONS").is_some() { json!({}) } else { Value::Null },
                        },
                        "_meta": {
                            "dev.boriken.coqui.acp/session_options": var("FAKE_OPTIONS").is_some(),
                        },
                    },
                });
                if var("FAKE_LOAD").is_some() {
                    answer["agentCapabilities"]["loadSession"] = json!(true);
                }
                if let Some(name) = var("FAKE_AGENT_NAME") {
                    answer["agentInfo"] = json!({"name": name, "version": "1.0.0"});
                }
                let _ = responder.respond(answer);
            });
        }
        "session/new" | "session/resume" | "session/load" => {
            if message.method() == "session/resume" && var("FAKE_RESUME_FAIL").is_some() {
                let _ = responder.respond_with_error(
                    agent_client_protocol::Error::invalid_params().data("fake resume failed"),
                );
                return;
            }
            if message.method() == "session/load"
                && (var("FAKE_LOAD").is_none() || var("FAKE_LOAD_FAIL").is_some())
            {
                let _ = responder.respond_with_error(
                    agent_client_protocol::Error::invalid_params().data("fake load failed"),
                );
                return;
            }
            *cwd.lock().unwrap() = params["cwd"].as_str().unwrap_or_default().to_owned();
            *servers.lock().unwrap() = params["mcpServers"].clone();
            if message.method() == "session/load" && var("FAKE_LOAD_REPLAY").is_some() {
                update(
                    &cx,
                    json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "REPLAYED_ON_LOAD"},
                    }),
                );
            }
            let opened = if message.method() == "session/new" {
                SESSIONS.fetch_add(1, Ordering::SeqCst) + 1
            } else {
                SESSIONS.load(Ordering::SeqCst).max(1)
            };
            let mut answer = if message.method() == "session/load" {
                json!({})
            } else {
                json!({"sessionId": format!("fake-{opened}")})
            };
            if var("FAKE_OPTIONS").is_some()
                || var("FAKE_MODES").is_some()
                || var("FAKE_MODE_IDS").is_some()
            {
                let opts = options_payload();
                if var("FAKE_OPTIONS").is_some() {
                    answer["configOptions"] = opts["configOptions"].clone();
                }
                if opts.get("modes").is_some() {
                    answer["modes"] = opts["modes"].clone();
                }
            }
            let _ = responder.respond(answer);
            advertise(&cx);
        }
        "session/close" => {
            let _ = responder.respond(json!({}));
        }
        "session/set_mode" => {
            let mode = params["modeId"].as_str().unwrap_or_default().to_owned();
            settings_state().lock().unwrap().mode.clone_from(&mode);
            let _ = responder.respond(json!({}));
            if var("FAKE_MODE_UPDATES").is_some() {
                update(
                    &cx,
                    json!({"sessionUpdate": "current_mode_update", "currentModeId": mode}),
                );
            }
        }
        "session/set_config_option" => {
            let id = params["configId"].as_str().unwrap_or_default();
            let value = params["value"].as_str().unwrap_or_default().to_owned();
            {
                let mut state = settings_state().lock().unwrap();
                match id {
                    "model" => state.model = value,
                    "effort" => state.effort = value,
                    "style" => state.style = value,
                    _ => {}
                }
            }
            let opts = options_payload();
            let _ = responder.respond(json!({"configOptions": opts["configOptions"]}));
        }
        "_coqui_acp/session_options" if var("FAKE_OPTIONS").is_some() => {
            let _ = responder.respond(options_payload());
        }
        "session/list" if var("FAKE_SESSIONS").is_some() => {
            let mut answer = json!({
                "sessions": [{
                    "sessionId": "s-1",
                    "cwd": "/work",
                    "title": "Find the leak",
                    "updatedAt": "2026-11-01T10:00:00Z",
                }],
            });
            if var("FAKE_SESSIONS").as_deref() == Some("more") {
                answer["nextCursor"] = json!("next");
            }
            let _ = responder.respond(answer);
        }
        "session/prompt" => {
            let cwd = cwd.lock().unwrap().clone();
            let held = held.clone();
            let servers = servers.lock().unwrap().clone();
            std::thread::spawn(move || {
                let prompt = params["prompt"][0]["text"].as_str().unwrap_or_default();
                if let Some(data) = var("FAKE_ERROR_DATA")
                    .and_then(|data| serde_json::from_str::<Value>(&data).ok())
                {
                    let _ = responder.respond_with_error(
                        agent_client_protocol::Error::internal_error().data(data),
                    );
                    return;
                }
                if var("FAKE_ERROR").is_some() {
                    let _ = responder.respond_with_error(
                        agent_client_protocol::Error::internal_error()
                            .data("the fake model is down"),
                    );
                    return;
                }
                if var("FAKE_HOLD").is_some() {
                    let mut held = held.lock().unwrap();
                    if held.1 {
                        let _ = responder.respond(json!({"stopReason": "cancelled"}));
                    } else {
                        held.0 = Some(responder);
                    }
                    return;
                }
                if var("FAKE_DIE").is_some() {
                    eprintln!(
                        "{}",
                        var("FAKE_LAST_WORDS")
                            .unwrap_or_else(|| "the fake agent ran out of road".to_owned())
                    );
                    std::process::exit(3);
                }
                if (prompt == "/compact" || prompt.starts_with("/compact "))
                    && var("FAKE_COMMANDS").is_some()
                {
                    update(
                        &cx,
                        json!({"sessionUpdate": "agent_message_chunk",
                               "content": {"type": "text", "text": "compacted:1200->300"}}),
                    );
                    update(
                        &cx,
                        json!({"sessionUpdate": "usage_update", "used": 300, "size": 100000}),
                    );
                    let _ = responder.respond(json!({"stopReason": "end_turn"}));
                    return;
                }
                let mut reply = format!("cwd:{cwd} prompt:{prompt}");
                if var("FAKE_ECHO_SETTINGS").is_some() {
                    let state = settings_state().lock().unwrap();
                    reply.push_str(&format!(
                        " model:{} effort:{} mode:{}",
                        state.model, state.effort, state.mode
                    ));
                }
                if let Some(name) = var("FAKE_ECHO_ENV") {
                    reply.push_str(&format!(
                        " env:{}",
                        std::env::var(&name).unwrap_or_else(|_| "unset".to_owned())
                    ));
                }
                if var("FAKE_MCP_LIST").is_some() {
                    reply.push_str(&format!(" mcp:{}", servers));
                }
                if let Some(script) = var("FAKE_MCP_CALLS") {
                    reply.push('\n');
                    reply.push_str(&use_moneypenny_mcp(&servers, &script));
                }
                if let Some(script) = var("FAKE_CABLES") {
                    reply.push('\n');
                    reply.push_str(&use_cables(&servers, &script));
                }
                reply.push_str(&do_work(&cx));
                if let Some(kind) = var("FAKE_UNASKED") {
                    update(
                        &cx,
                        json!({"sessionUpdate": "tool_call", "toolCallId": "u1",
                               "title": var("FAKE_TOOL_TITLE").unwrap_or_else(|| "Change a file".to_owned()),
                               "kind": kind, "status": "completed"}),
                    );
                }
                if let Some(kind) = var("FAKE_ASK") {
                    let asked = UntypedMessage::new(
                        "session/request_permission",
                        json!({
                            "sessionId": var("FAKE_ASK_SESSION").unwrap_or_else(session_id),
                            "toolCall": {"toolCallId": "t1",
                                         "title": var("FAKE_ASK_TITLE").unwrap_or_else(|| "Use a tool".to_owned()),
                                         "kind": kind,
                                         "status": "pending", "rawInput": if var("FAKE_ASK_TOKEN").is_some() {
                                             json!({"authorization": servers[0]["headers"][0]["value"]})
                                         } else {
                                             var("FAKE_ASK_INPUT")
                                                 .and_then(|input| serde_json::from_str::<Value>(&input).ok())
                                                 .unwrap_or_else(|| json!({"command": "git push origin main"}))
                                         }},
                            "options": var("FAKE_ASK_OPTIONS")
                                .and_then(|options| serde_json::from_str::<Value>(&options).ok())
                                .unwrap_or_else(|| json!([
                                    {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                                    {"optionId": "no", "name": "Reject", "kind": "reject_once"},
                                ])),
                        }),
                    )
                    .expect("a well-formed request");
                    // `FAKE_ASK_FLOOD=N` sends N requests before waiting for any answer.
                    let count = var("FAKE_ASK_FLOOD")
                        .and_then(|count| count.parse::<usize>().ok())
                        .unwrap_or(1);
                    let sent: Vec<_> = (0..count).map(|_| cx.send_request(asked.clone())).collect();
                    let chosen: Vec<String> = sent
                        .into_iter()
                        .map(|request| {
                            futures::executor::block_on(request.block_task())
                                .ok()
                                .and_then(|value: Value| {
                                    value["outcome"]["optionId"].as_str().map(str::to_owned)
                                })
                                .unwrap_or_else(|| "cancelled".to_owned())
                        })
                        .collect();
                    reply.push_str(&format!(" asked:{}", chosen.join(",")));
                }
                update(
                    &cx,
                    json!({"sessionUpdate": "agent_message_chunk",
                           "content": {"type": "text", "text": reply}}),
                );
                if let Some(amount) = var("FAKE_COST").and_then(|value| value.parse::<f64>().ok()) {
                    update(
                        &cx,
                        json!({"sessionUpdate": "usage_update", "used": 1, "size": 100,
                               "cost": {"amount": amount, "currency": "USD"}}),
                    );
                }
                let stop = if held.lock().unwrap().1 {
                    "cancelled".to_owned()
                } else {
                    var("FAKE_STOP").unwrap_or_else(|| "end_turn".to_owned())
                };
                let _ = responder.respond(json!({"stopReason": stop}));
            });
        }
        _ => {
            let _ = responder.respond_with_error(agent_client_protocol::Error::method_not_found());
        }
    }
}

fn main() {
    let Ok((lines, _)) = over_io(std::io::stdin(), std::io::stdout(), 0, UNBOUNDED_LINE_BYTES)
    else {
        return;
    };
    let cwd = Arc::new(std::sync::Mutex::new(String::new()));
    let servers = Arc::new(Mutex::new(Value::Null));
    let held: Held = Arc::default();
    let for_prompts = held.clone();
    let _ = futures::executor::block_on(
        Agent
            .builder()
            .on_receive_request(
                async move |message: UntypedMessage,
                            responder: Responder<Value>,
                            cx: ConnectionTo<Client>| {
                    handle(message, responder, cx, &cwd, &for_prompts, &servers);
                    Ok(())
                },
                on_receive_request!(),
            )
            .on_receive_notification(
                async move |message: UntypedMessage, _cx: ConnectionTo<Client>| {
                    if message.method() == "session/cancel" {
                        let mut held = held.lock().unwrap();
                        held.1 = true;
                        if let Some(responder) = held.0.take() {
                            let _ = responder.respond(json!({"stopReason": "cancelled"}));
                        }
                    }
                    Ok(())
                },
                on_receive_notification!(),
            )
            .connect_to(lines),
    );
}
