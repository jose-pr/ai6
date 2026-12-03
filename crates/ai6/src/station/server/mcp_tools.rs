//! Listing an MCP server's tools on request.
//!
//! Universal Exports holds a person's request until a Station takes it (`GET
//! /v1/station/mcp-tools/next`). The Station starts the `[mcp.<name>]` command as a Run would, with
//! the private environment a model look gets ([`models::base`]) and the secrets of the loadouts
//! that issue the server leased for this listing alone and revoked after it. It speaks MCP over
//! the server's standard input and output (`initialize`, `notifications/initialized`, then
//! `tools/list` for as many pages as the server has), stops the server, and answers. A server that
//! cannot be listed is the answer's `error`, in its own words where it gave any. What the server
//! says is data: no leased value stays in the answer, which is masked before it leaves.
//!
//! `[harness] mcp_tools_timeout` bounds the whole listing and `mcp_tools_bytes` each line the
//! server sends and the listing together; each refusal names its setting.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use coqui_acp_api::jsonrpc::{Carried, Message, Notification, Request, Response, RpcId};
use coqui_acp_api::mcp::ToolList;
use guatiao::value::convert::TryAsRef;
use guatiao::value::types::{List, Map, Text, Value as Node};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{DaemonState, credentials, models};
use crate::bounds::{Limit, TimeLimit};
use crate::directorates::q::SecretLease;
use crate::directorates::q::SecretLeaseRequest;
use crate::directorates::q::mcp_listing::{
    McpServerInfo, McpTool, McpToolsAnswer, McpToolsRequest,
};
use crate::directorates::q::outbound::{self, SecretSet};
use crate::mcp_client::{InitializeParams, InitializeResult, ListParams, Pong, ServerIdentity};

/// The protocol version this Station asks for; a server answers with the one it speaks.
const PROTOCOL_VERSION: &str = "2025-06-18";

/// What a listing found: whatever the server gave before it stopped, and why it stopped early.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Listed {
    pub(super) info: Option<McpServerInfo>,
    pub(super) tools: Vec<McpTool>,
    pub(super) error: Option<String>,
}

/// A server started for a listing, stopped when this is dropped.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Result<String, String>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_reader: Option<std::thread::JoinHandle<()>>,
    deadline: Option<Instant>,
    timeout: TimeLimit,
    next_id: i64,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stdin = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(
        command: &[String],
        environment: &BTreeMap<String, String>,
        timeout: TimeLimit,
        bytes: Limit,
    ) -> Result<Self, String> {
        let (program, arguments) = command
            .split_first()
            .ok_or("the server has no command to start")?;
        let mut spawned = Command::new(program);
        spawned
            .args(arguments)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(home) = environment.get("HOME") {
            spawned.current_dir(home);
        }
        let mut child = spawned
            .spawn()
            .map_err(|error| format!("{program} could not be started: {error}"))?;
        let stdin = child.stdin.take();
        let (lines, received) = mpsc::channel();
        if let Some(stdout) = child.stdout.take() {
            std::thread::Builder::new()
                .name("ai6-mcp-tools".to_owned())
                .spawn(move || read_lines(stdout, bytes, &lines))
                .map_err(|error| error.to_string())?;
        }
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let mut stderr_reader = None;
        if let Some(mut output) = child.stderr.take() {
            let kept = stderr.clone();
            stderr_reader = std::thread::Builder::new()
                .name("ai6-mcp-tools-err".to_owned())
                .spawn(move || {
                    let mut chunk = [0_u8; 1024];
                    while let Ok(read) = output.read(&mut chunk) {
                        if read == 0 {
                            return;
                        }
                        if let Ok(mut kept) = kept.lock() {
                            kept.extend_from_slice(&chunk[..read]);
                            let over = kept.len().saturating_sub(4096);
                            kept.drain(..over);
                        }
                    }
                })
                .map(Some)
                .map_err(|error| error.to_string())?;
        }
        Ok(Self {
            child,
            stdin,
            lines: received,
            stderr,
            stderr_reader,
            deadline: timeout.get().map(|limit| Instant::now() + limit),
            timeout,
            next_id: 0,
        })
    }

    /// `reason`, with the tail of what the server wrote to its error output, which is often the
    /// reason itself.
    fn because(&mut self, reason: String) -> String {
        // A server that has stopped has said all it will; wait for the reader to have it.
        if self.child.try_wait().ok().flatten().is_some()
            && let Some(reader) = self.stderr_reader.take()
        {
            let _ = reader.join();
        }
        let said = self
            .stderr
            .lock()
            .map(|kept| String::from_utf8_lossy(&kept).trim().to_owned())
            .unwrap_or_default();
        if said.is_empty() {
            reason
        } else {
            format!("{reason}; its error output ended: {said}")
        }
    }

    fn send<M: Serialize>(&mut self, message: &M) -> Result<(), String> {
        let mut line = serde_json::to_string(message).map_err(|error| error.to_string())?;
        line.push('\n');
        let stdin = self.stdin.as_mut().ok_or("the server's input is closed")?;
        let written = stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.flush());
        written.map_err(|error| {
            // Let a server that just exited be seen as stopped.
            std::thread::sleep(std::time::Duration::from_millis(50));
            self.because(format!("the server stopped reading: {error}"))
        })
    }

    /// Sends a request and waits for its answer's `result`, read as `R`; an error answer is its
    /// message, and a result that is not what MCP defines for the method says which member.
    fn call<P: Serialize, R: DeserializeOwned>(
        &mut self,
        method: &str,
        params: &P,
    ) -> Result<R, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&Request::new(id, method, params))?;
        loop {
            let line = match self.deadline {
                Some(deadline) => self
                    .lines
                    .recv_timeout(deadline.saturating_duration_since(Instant::now())),
                None => self
                    .lines
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            let line = match line {
                Ok(Ok(line)) => line,
                Ok(Err(why)) => return Err(self.because(why)),
                Err(RecvTimeoutError::Timeout) => {
                    return Err(self.because(format!(
                        "the server did not answer {method} within {} s \
                         ([harness] mcp_tools_timeout)",
                        self.timeout.as_secs_f64()
                    )));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let status = self
                        .child
                        .try_wait()
                        .ok()
                        .flatten()
                        .map_or(String::new(), |status| format!(" ({status})"));
                    return Err(self.because(format!(
                        "the server stopped before it answered {method}{status}"
                    )));
                }
            };
            let Ok(message) = serde_json::from_str::<Message>(&line) else {
                continue;
            };
            match message {
                Message::Response(answer) if answer.id == Some(RpcId::Number(id)) => {
                    return serde_json::from_str::<Response<R>>(&line)
                        .map_err(|error| {
                            format!("the answer to {method} is not what MCP defines: {error}")
                        })?
                        .into_result()
                        .map_err(|error| {
                            format!("the server refused {method}: {}", error.message)
                        });
                }
                // A server's own request is answered when it is a ping and passed over otherwise.
                Message::Request(asked) if asked.method == "ping" => {
                    self.send(&Response::<Pong>::ok(asked.id, Pong {}))?;
                }
                _ => {}
            }
        }
    }
}

/// Reads `stdout` a line at a time; a line past `bytes` ends the reading with the setting named.
fn read_lines(stdout: impl Read, bytes: Limit, lines: &mpsc::Sender<Result<String, String>>) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut line = Vec::new();
        let most = bytes.get().unwrap_or(u64::MAX);
        let read = (&mut reader).take(most).read_until(b'\n', &mut line);
        match read {
            Ok(0) | Err(_) => return,
            Ok(_) if line.last() != Some(&b'\n') && line.len() as u64 >= most => {
                let _ = lines.send(Err(format!(
                    "the server sent a line longer than {most} bytes ([harness] mcp_tools_bytes)"
                )));
                return;
            }
            Ok(_) => {
                let text = String::from_utf8_lossy(&line).trim_end().to_owned();
                if lines.send(Ok(text)).is_err() {
                    return;
                }
            }
        }
    }
}

/// Starts `command`, lists its tools and stops it. Never fails: a server that cannot be started,
/// that refuses, that stops, or whose listing is too long is the `error`, with the tools it gave
/// first.
pub(super) fn list_tools(
    command: &[String],
    environment: &BTreeMap<String, String>,
    timeout: TimeLimit,
    bytes: Limit,
) -> Listed {
    let mut listed = Listed::default();
    let mut server = match Server::start(command, environment, timeout, bytes) {
        Ok(server) => server,
        Err(error) => {
            listed.error = Some(error);
            return listed;
        }
    };
    if let Err(error) = collect(&mut server, &mut listed, bytes) {
        listed.error = Some(error);
    }
    listed
}

fn collect(server: &mut Server, listed: &mut Listed, bytes: Limit) -> Result<(), String> {
    let hello: InitializeResult = server.call(
        "initialize",
        &InitializeParams::new(PROTOCOL_VERSION, "ai6", env!("CARGO_PKG_VERSION")),
    )?;
    listed.info = hello
        .server_info
        .and_then(|info| info.read::<ServerIdentity>().ok())
        .map(|identity| McpServerInfo {
            name: identity.name,
            version: identity.version,
        });
    server.send(&Notification::<Carried>::bare("notifications/initialized"))?;
    let mut cursor: Option<String> = None;
    let mut held = 0_usize;
    loop {
        let page: ToolList = server.call(
            "tools/list",
            &ListParams {
                cursor: cursor.as_deref(),
            },
        )?;
        for tool in page.tools {
            held = held.saturating_add(serde_json::to_string(&tool).map_or(0, |text| text.len()));
            if !bytes.allows(held) {
                return Err(format!(
                    "the listing is longer than {} bytes ([harness] mcp_tools_bytes); the tools \
                     before it are shown",
                    bytes.get().unwrap_or(u64::MAX)
                ));
            }
            listed.tools.push(McpTool {
                name: tool.name,
                description: Some(tool.description).filter(|description| !description.is_empty()),
                input_schema: tool.input_schema,
            });
        }
        match page.next_cursor {
            Some(next) if cursor.as_deref() != Some(next.as_str()) => cursor = Some(next),
            Some(_) => {
                return Err("the server repeated a page cursor, so its list has no end".into());
            }
            None => return Ok(()),
        }
    }
}

/// `text` with every leased value, and anything shaped like a credential, replaced.
fn masked(text: &str, set: &SecretSet) -> String {
    outbound::mask(text, set)
}

/// `value` with every text and every key masked.
fn mask_schema(value: &Node, set: &SecretSet) -> Node {
    if let Some(text) = TryAsRef::<str>::try_as_ref(value) {
        return Node::from(Text::new(&masked(text, set)));
    }
    if let Some(items) = TryAsRef::<List>::try_as_ref(value) {
        let mut out = List::new();
        for item in items.iter() {
            out.push(mask_schema(item, set));
        }
        return Node::from(out);
    }
    if let Some(members) = TryAsRef::<Map>::try_as_ref(value) {
        let mut out = Map::new();
        for member in members.iter() {
            out.set(&masked(member.key(), set), mask_schema(member.value(), set));
        }
        return Node::from(out);
    }
    value.clone()
}

/// `answer` with nothing the set holds left in it.
pub(super) fn mask_answer(answer: &mut McpToolsAnswer, set: &SecretSet) {
    if let Some(error) = &mut answer.error {
        *error = masked(error, set);
    }
    if let Some(info) = &mut answer.server_info {
        info.name = masked(&info.name, set);
        info.version = info.version.as_deref().map(|version| masked(version, set));
    }
    for tool in &mut answer.tools {
        tool.name = masked(&tool.name, set);
        tool.description = tool
            .description
            .as_deref()
            .map(|description| masked(description, set));
        tool.input_schema = Carried::new(mask_schema(&tool.input_schema, set));
    }
}

/// Leases revoked when dropped.
struct Held(Vec<SecretLease>);

impl Drop for Held {
    fn drop(&mut self) {
        for lease in self.0.drain(..) {
            if let Err(error) = lease.revoke() {
                eprintln!(
                    "ai6: a credential lease for an MCP tool listing was not revoked: {error}"
                );
            }
        }
    }
}

/// Answers `request` from this Station: what the server lists, or why it cannot be listed here.
pub(super) fn answer(state: &DaemonState, request: &McpToolsRequest) -> McpToolsAnswer {
    let mut answer = McpToolsAnswer {
        server: request.server.clone(),
        station_id: state.station_id.clone(),
        at: state.clock.now() as f64,
        server_info: None,
        tools: Vec::new(),
        error: None,
    };
    let mut values: Vec<String> = Vec::new();
    // Leases are revoked when `held` drops, after the listing and before the answer is masked.
    let mut held = Held(Vec::new());
    match list_here(state, request, &mut held, &mut values) {
        Ok(listed) => {
            answer.server_info = listed.info;
            answer.tools = listed.tools;
            answer.error = listed.error;
        }
        Err(error) => answer.error = Some(error),
    }
    drop(held);
    let set = SecretSet::new(values, state.station.limits().secrets.min_matched_bytes);
    mask_answer(&mut answer, &set);
    answer
}

fn list_here(
    state: &DaemonState,
    request: &McpToolsRequest,
    held: &mut Held,
    values: &mut Vec<String>,
) -> Result<Listed, String> {
    let Some((catalog, broker)) = credentials::listing_broker(state) else {
        return Err("this Station has no loadouts, so it has no MCP servers to start".to_owned());
    };
    let server = catalog
        .mcp_servers()
        .find(|server| server.name() == request.server)
        .ok_or_else(|| format!("this Station has no [mcp.{}]", request.server))?;
    let limits = state.station.limits();
    let mut environment = models::base(state);
    for loadout in catalog
        .loadouts()
        .filter(|loadout| loadout.mcp_names().iter().any(|name| name == server.name()))
    {
        // A secret that waits on green ink is leased to a Run under an approval, never to a look.
        let names: Vec<String> = loadout
            .secret_names()
            .iter()
            .filter(|name| !catalog.secret(name).green_ink())
            .cloned()
            .collect();
        if names.is_empty() {
            continue;
        }
        let lease = SecretLeaseRequest::with_ttl(
            state.station_id.clone(),
            format!("mcp-tools-{}", request.id),
            limits.secrets.lease_ttl.0,
        )
        .map_err(|error| error.to_string())?;
        let lease = broker
            .lease_names(loadout, &names, lease)
            .map_err(|error| {
                format!(
                    "the secrets of loadout {:?} could not be leased: {error}",
                    loadout.agent()
                )
            })?;
        for name in &names {
            let definition = catalog.secret(name);
            lease
                .with_secret(name, |value| {
                    values.push(value.to_owned());
                    environment.insert(definition.env().to_owned(), value.to_owned());
                })
                .map_err(|error| error.to_string())?;
        }
        held.0.push(lease);
    }
    Ok(list_tools(
        server.command(),
        &environment,
        limits.harness.mcp_tools_timeout,
        limits.harness.mcp_tools_bytes,
    ))
}

/// Starts taking requests from Universal Exports when the Station publishes to it. Any Station
/// takes a request that names none, and only the one named takes one that does.
#[cfg(feature = "publisher")]
pub(super) fn spawn(state: &DaemonState) -> std::io::Result<()> {
    use std::sync::atomic::Ordering;

    use crate::station::publisher::gateway_agent;

    let Some(publisher) = &state.publisher else {
        return Ok(());
    };
    let (origin, token, tls) = publisher.link();
    let base = state.clone();
    std::thread::Builder::new()
        .name("ai6-mcp-tools-poll".to_owned())
        .spawn(move || {
            while !base.stopping.load(Ordering::Acquire) {
                let state = base.current();
                let limits = state.station.limits();
                let wait = limits.sources.read_wait.0;
                let agent = gateway_agent(&tls, wait + wait);
                let Some(request) = next(&agent, &origin, &token, &state, wait) else {
                    continue;
                };
                let answered = answer(&state, &request);
                give(
                    &agent,
                    &origin,
                    &token,
                    &state.station_id,
                    &request.id,
                    &answered,
                );
            }
        })?;
    Ok(())
}

/// The next request Universal Exports holds for this Station, waiting up to `wait`; `None` when
/// there is none or it could not be asked, after a pause.
#[cfg(feature = "publisher")]
fn next(
    agent: &ureq::Agent,
    origin: &url::Url,
    token: &str,
    state: &DaemonState,
    wait: std::time::Duration,
) -> Option<McpToolsRequest> {
    let pause = || std::thread::sleep(state.station.limits().scheduler.interval.0);
    let mut endpoint = origin.join("v1/station/mcp-tools/next").ok()?;
    endpoint
        .query_pairs_mut()
        .append_pair("station", &state.station_id)
        .append_pair("wait_ms", &wait.as_millis().to_string());
    let response = agent
        .get(endpoint.as_str())
        .header("Authorization", &format!("Bearer {token}"))
        .call();
    let mut response = match response {
        Ok(response) if response.status().as_u16() == 200 => response,
        Ok(response) if response.status().as_u16() == 204 => return None,
        _ => {
            pause();
            return None;
        }
    };
    let body = response
        .body_mut()
        .with_config()
        .limit(
            state
                .station
                .limits()
                .sources
                .read_bytes
                .get()
                .unwrap_or(u64::MAX),
        )
        .read_to_vec()
        .ok()?;
    serde_json::from_slice(&body).ok()
}

/// Sends the answer to request `id`.
#[cfg(feature = "publisher")]
fn give(
    agent: &ureq::Agent,
    origin: &url::Url,
    token: &str,
    station: &str,
    id: &str,
    answered: &McpToolsAnswer,
) {
    let Ok(mut endpoint) = origin.join("v1/station/mcp-tools/") else {
        return;
    };
    if let Ok(mut segments) = endpoint.path_segments_mut() {
        segments.pop_if_empty().push(id).push("result");
    }
    endpoint.query_pairs_mut().append_pair("station", station);
    if let Err(error) = agent
        .post(endpoint.as_str())
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(answered)
    {
        eprintln!("ai6: an MCP tool listing could not be answered: {error}");
    }
}

#[cfg(test)]
mod tests;
