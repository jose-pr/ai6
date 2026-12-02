//! Per-Run authenticated MCP tools that act on a Theater through its environment.
//!
//! In remote-hands mode the harness runs on the Station and its own shell and file tools
//! are turned off, so everything it does to the Theater goes through these tools. They are
//! `coqui-acp-env`'s: the exec, file and edit tools of the Theater's `agentic-host`
//! environment, served over MCP here. Paths are the Theater's; a relative path is resolved
//! against the Mission's working directory there. Every command passes the green ink gate
//! first, as the environment's [`CallPolicy`]: the agent cannot route around it, because
//! this is the only way it runs anything.

use crate::station::limits::TheaterToolLimits;
use std::sync::Arc;
use std::time::Duration;

use axum::middleware;
use coqui_acp_api::jsonrpc::Carried;
use coqui_acp_api::mcp::ToolCall;
use coqui_acp_env::mcp::Access;
use coqui_acp_env::policy::{Action, Call, CallPolicy};
use coqui_acp_env::{Env, Limits};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager,
    tower::{StreamableHttpServerConfig, StreamableHttpService},
};
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde::Deserialize;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::cables_mcp::authorize;
use crate::directorates::m::approvals::{ActionScope, classify};
use crate::directorates::q::transport::{Capabilities, RunSpec, TransportClient, describe};
use crate::directorates::section_00::gate::{
    Answers, GateVerdict, GitOutput, GitRepository, decide,
};

/// Asks the Station whether a Mission's Agent may take steps now (`check_approval`).
pub(super) type StepCheck = Arc<dyn Fn(&[ActionScope]) -> Result<Answers, String> + Send + Sync>;

/// Time added to the longest command for the harness's MCP client, so the tool's own
/// timeout answers before the client gives up.
const ROUND_TRIP_MARGIN: Duration = Duration::from_secs(30);

/// The most milliseconds an MCP client's timer takes (a 32-bit signed count); an unlimited
/// `max_timeout` gets this.
const LONGEST_CLIENT_TIMEOUT_MS: u64 = i32::MAX as u64;

/// Milliseconds a harness's MCP client should wait for one tool call: the longest command
/// may take plus [`ROUND_TRIP_MARGIN`], at most [`LONGEST_CLIENT_TIMEOUT_MS`].
pub(super) fn client_timeout_ms(limits: &TheaterToolLimits) -> u64 {
    limits
        .max_timeout
        .get()
        .map_or(LONGEST_CLIENT_TIMEOUT_MS, |longest| {
            millis(longest.saturating_add(ROUND_TRIP_MARGIN)).min(LONGEST_CLIENT_TIMEOUT_MS)
        })
}

/// A local MCP listener bound to one Mission's Theater.
pub(super) struct Endpoint {
    token: String,
    url: String,
    timeout_ms: u64,
    server: JoinHandle<()>,
}

impl Endpoint {
    /// Starts the listener with no environment for its commands. `root` is the Mission's working directory on the
    /// Theater; the tools run within `limits` and read commands `nesting` levels deep for green ink.
    #[cfg(test)]
    pub(super) async fn start(
        client: Arc<TransportClient>,
        capabilities: Capabilities,
        root: Option<String>,
        check: StepCheck,
        limits: (TheaterToolLimits, usize),
    ) -> std::io::Result<Self> {
        let theater = Theater::open(client, root, check, limits, None)?;
        Self::serve(&theater, capabilities).await
    }

    /// Serves `theater`'s tools over MCP behind a token of their own.
    async fn serve(theater: &Theater, capabilities: Capabilities) -> std::io::Result<Self> {
        let (env, policy) = (theater.env.clone(), theater.policy.clone());
        let root = theater.root.clone();
        let token = Uuid::new_v4().to_string();
        let timeout_ms = client_timeout_ms(&theater.limits);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let service = StreamableHttpService::<TheaterTools, LocalSessionManager>::new(
            move || {
                Ok(TheaterTools {
                    access: Arc::new(Access::with_policy(env.clone(), policy.clone())),
                    capabilities: capabilities.clone(),
                    root: root.clone(),
                })
            },
            Arc::new(LocalSessionManager::default()),
            StreamableHttpServerConfig::default(),
        );
        let router = axum::Router::new()
            .route_service("/mcp", service)
            .layer(middleware::from_fn_with_state(token.clone(), authorize));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            token,
            url: format!("http://{address}/mcp"),
            timeout_ms,
            server,
        })
    }

    pub(super) fn add_environment(
        &self,
        environment: &mut std::collections::BTreeMap<String, String>,
    ) {
        environment.insert("AI6_THEATER_MCP_URL".to_owned(), self.url.clone());
        environment.insert("AI6_THEATER_MCP_TOKEN".to_owned(), self.token.clone());
        environment.insert(
            "AI6_THEATER_MCP_TIMEOUT_MS".to_owned(),
            self.timeout_ms.to_string(),
        );
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// One Mission's Theater as its Run's harness acts on it: the environment, and the green ink gate every way of acting
/// is put to.
struct Theater {
    env: Arc<Env>,
    policy: Arc<GreenInk>,
    limits: TheaterToolLimits,
    root: Option<String>,
}

impl Theater {
    /// The Theater of `client` as a Mission at `root` sees it, with `environment` added to its commands.
    fn open(
        client: Arc<TransportClient>,
        root: Option<String>,
        check: StepCheck,
        (limits, nesting): (TheaterToolLimits, usize),
        environment: Option<std::collections::BTreeMap<String, String>>,
    ) -> std::io::Result<Self> {
        let provider = client
            .environment_in(root.as_deref(), &environment.unwrap_or_default())
            .ok_or_else(|| {
                std::io::Error::other("this Theater's transport has no environment to act on")
            })?;
        let env = Arc::new(Env::new("theater", provider).with_limits(tool_limits(&limits)));
        let policy = Arc::new(GreenInk {
            client,
            check,
            limits: limits.clone(),
            nesting,
            root: root.clone(),
        });
        Ok(Self {
            env,
            policy,
            limits,
            root,
        })
    }
}

/// How else than the tools a harness may be given a Theater, by what it has of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OwnWay {
    /// Only the tools.
    Tools,
    /// Codex: its own exec-server backend, an environment it registers, so every tool it has acts there.
    Native,
    /// Claude Code: its shell commands run in the Theater by a hook of its own, and its file tools are sent to the
    /// tools.
    TakeOver,
    /// Any ACP agent (the `acp` handler): its `fs/*` and `terminal/*` requests are answered from the Theater by a
    /// link on its connection, and it gets no tools.
    Served,
}

impl OwnWay {
    /// The way the handler `handler` prefers when it holds no Theater tools of its own to turn off.
    pub(super) fn of(handler: &str, desk: bool) -> Self {
        match (handler, desk) {
            (_, true) => Self::Tools,
            ("codex", false) => Self::Native,
            ("claude", false) => Self::TakeOver,
            ("acp", false) => Self::Served,
            _ => Self::Tools,
        }
    }
}

/// What a Run's harness is handed to act on its Theater: the tools endpoint always, and the harness's own way besides.
pub(super) struct Hands {
    /// Not for an agent whose own calls the Station answers: it is given no tools.
    tools: Option<Endpoint>,
    native: Option<(coqui_acp_codex::environment::ExecServer, String)>,
    take_over: Option<(Arc<TakeOverGate>, String)>,
    served: Option<Arc<coqui_acp_env::Link>>,
}

/// Whether the hook that turns Claude Code's shell tools to the Theater is in force: Claude Code's session reported
/// that it started with the plugin. A Run's first message waits for it, so no tool runs on the Station first.
pub(super) struct TakeOverGate {
    interception: coqui_acp_env::intercept::Interception,
    /// The name the interception knows the Run's plugin by.
    session: String,
    wait: crate::bounds::TimeLimit,
}

impl crate::directorates::section_00::acp::ToolGate for TakeOverGate {
    fn in_force(&self) -> bool {
        self.interception.started(&self.session)
    }

    fn wait(&self) -> Option<Duration> {
        self.wait.get()
    }
}

impl Hands {
    /// Opens the ways `way` names beside the tools.
    pub(super) async fn open(
        (client, capabilities): (Arc<TransportClient>, Capabilities),
        root: Option<String>,
        check: StepCheck,
        limits: (TheaterToolLimits, usize),
        environment: Option<std::collections::BTreeMap<String, String>>,
        way: OwnWay,
    ) -> std::io::Result<Self> {
        let theater = Theater::open(client, root, check, limits, environment)?;
        let tools = match way {
            OwnWay::Served => None,
            _ => Some(Endpoint::serve(&theater, capabilities).await?),
        };
        let native = match way {
            OwnWay::Native => {
                let server = coqui_acp_codex::environment::ExecServer::start(
                    theater.env.clone(),
                    theater.policy.clone(),
                )?;
                let cwd = theater.root.clone().unwrap_or_else(|| "/".to_owned());
                Some((server, cwd))
            }
            _ => None,
        };
        let take_over = match way {
            OwnWay::TakeOver => {
                let program = std::env::current_exe()?;
                let interception = coqui_acp_env::intercept::Interception::open(
                    theater.env.clone(),
                    Arc::new(coqui_acp_claude::environment::ClaudeHooks),
                    coqui_acp_env::intercept::Forwarder::new(program.to_string_lossy())
                        .label("ai6"),
                    theater.policy.clone(),
                    &[],
                )?;
                let session = Uuid::new_v4().to_string();
                let meta = interception
                    .plugin_for(&session, theater.root.as_deref().unwrap_or("/"))
                    .map_err(std::io::Error::other)?;
                // The Run's own name for the plugin: the start report and the policy's answers are found by it.
                interception.answered(&session, Some(&session));
                let folder = meta["claudeCode"]["options"]["plugins"][0]["path"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| std::io::Error::other("the hook's plugin names no folder"))?;
                let gate = TakeOverGate {
                    interception,
                    session,
                    wait: theater.limits.take_over_wait,
                };
                Some((Arc::new(gate), folder))
            }
            _ => None,
        };
        let served = match way {
            OwnWay::Served => coqui_acp_env::Link::builder()
                .serve(theater.env.clone())
                .policy(theater.policy.clone())
                .own_work(crate::station::served::own_work)
                .build()
                .map_err(std::io::Error::other)?,
            _ => None,
        };
        Ok(Self {
            tools,
            native,
            take_over,
            served,
        })
    }

    /// The link a Run's agent is served by, when its own calls are answered from the Theater.
    pub(super) fn served(&self) -> Option<Arc<coqui_acp_env::Link>> {
        self.served.clone()
    }

    /// The gate a Run's first message waits at, when its harness's own tools are taken over.
    pub(super) fn gate(&self) -> Option<Arc<dyn crate::directorates::section_00::acp::ToolGate>> {
        let (gate, _) = self.take_over.as_ref()?;
        Some(gate.clone())
    }

    /// What the harness needs to reach each way: the tools' endpoint, Codex's exec-server, Claude Code's plugin.
    pub(super) fn add_environment(
        &self,
        environment: &mut std::collections::BTreeMap<String, String>,
    ) {
        if let Some(tools) = &self.tools {
            tools.add_environment(environment);
        }
        if self.served.is_some() {
            environment.insert(
                crate::station::served::SERVED_ENV.to_owned(),
                "1".to_owned(),
            );
        }
        if let Some((server, cwd)) = &self.native {
            let registered = server.environment(NATIVE_ENVIRONMENT_ID, cwd);
            environment.insert("AI6_THEATER_EXEC_URL".to_owned(), registered.url.clone());
            environment.insert(
                "AI6_THEATER_EXEC_TOKEN".to_owned(),
                registered.bearer.clone(),
            );
            environment.insert("AI6_THEATER_EXEC_ID".to_owned(), registered.id.clone());
            environment.insert("AI6_THEATER_EXEC_CWD".to_owned(), registered.cwd.clone());
        }
        if let Some((gate, folder)) = &self.take_over {
            environment.insert("AI6_THEATER_PLUGIN_DIR".to_owned(), folder.clone());
            // The oldest Claude Code whose hook refuses a call when it fails; the handler refuses an older one.
            if let Some(version) = gate.interception.min_version() {
                environment.insert(
                    "AI6_THEATER_PLUGIN_MIN_VERSION".to_owned(),
                    version.to_owned(),
                );
            }
        }
    }
}

/// The name Codex knows the Theater by.
const NATIVE_ENVIRONMENT_ID: &str = "theater";

/// The tools' bounds, as `[theater_tools]` says them.
fn tool_limits(limits: &TheaterToolLimits) -> Limits {
    let bytes = |limit: crate::bounds::Limit| {
        limit.get().map_or(usize::MAX, |bytes| {
            usize::try_from(bytes).unwrap_or(usize::MAX)
        })
    };
    Limits::default()
        .exec_seconds(
            limits
                .max_timeout
                .get()
                .map_or(0, |longest| longest.as_secs()),
        )
        .message_bytes(bytes(limits.read_bytes))
        .output_bytes(bytes(limits.output_bytes))
}

/// What the harness is told about its tools and where it is working.
pub(super) fn instructions(root: Option<&str>, capabilities: &Capabilities) -> String {
    let place = match root {
        Some(root) => format!("Relative paths are resolved against {root} on the Theater."),
        None => "Relative paths are resolved against the Theater's login directory.".to_owned(),
    };
    let files = if capabilities.files {
        "fs_read, fs_write, edit, apply_patch and fs_list read, write, change and list files there. "
    } else {
        "This Theater's transport has no file access: use exec for files. "
    };
    format!(
        "Your work is on a remote Theater, not on this machine. Your own shell and file tools are \
         disabled; act on the Theater with the AI6 Theater tools. exec runs a program \
         there. {files}{place} Everything under your working directory on this machine is \
         scratch space the Theater never sees."
    )
}

/// The green ink gate as the Theater environment's policy: a command is read like a shell
/// line and put to the Station, which holds it unless the Agent may take its steps.
struct GreenInk {
    client: Arc<TransportClient>,
    check: StepCheck,
    limits: TheaterToolLimits,
    nesting: usize,
    root: Option<String>,
}

impl GreenInk {
    /// Lets `line`, run in `cwd` (the Mission's directory when none), through or says why not.
    fn gate(&self, line: &str, cwd: Option<&str>) -> Result<(), String> {
        let base = cwd.map(str::to_owned).or_else(|| self.root.clone());
        let repository = GitRepository::new(base, |args: &[String]| {
            theater_git(&self.client, args, &self.limits)
        });
        match decide(classify(line, &repository, self.nesting), |steps| {
            (self.check)(steps)
        }) {
            GateVerdict::Allow => Ok(()),
            GateVerdict::Hold(reason) => Err(reason),
        }
    }
}

impl CallPolicy for GreenInk {
    fn judge(&self, call: &Call<'_>) -> Result<(), String> {
        match call.action {
            // A script, or a program with its arguments quoted into the line a shell would read; a Codex
            // exec-server names its command as one text, which is the program.
            Action::Run {
                program,
                args,
                cwd,
                script,
            } => match script {
                Some(script) => self.gate(script, cwd),
                None if args.is_empty() => self.gate(program, cwd),
                None => {
                    let mut argv = vec![program.to_owned()];
                    argv.extend(args.iter().cloned());
                    self.gate(&command_line(&argv), cwd)
                }
            },
            Action::Shell { command } => self.gate(command, None),
            Action::Terminal { .. } => Err(
                "interactive terminals are off on this Theater: run commands with exec".to_owned(),
            ),
            _ => Ok(()),
        }
    }
}

/// A duration as the whole milliseconds a transport request takes.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Runs `git` with `args` on the Theater, within `limits`.
fn theater_git(
    client: &TransportClient,
    args: &[String],
    limits: &TheaterToolLimits,
) -> Result<GitOutput, String> {
    let mut argv = vec!["git".to_owned()];
    argv.extend(args.iter().cloned());
    let spec = RunSpec {
        argv,
        timeout_ms: millis(limits.git_timeout.0),
        max_output: limits.output_bytes.get().unwrap_or(u64::MAX),
        ..RunSpec::default()
    };
    let output = client.run(&spec).map_err(|error| describe(&error))?;
    Ok((
        output.code == Some(0) && !output.timed_out,
        String::from_utf8_lossy(&output.stdout.0).into_owned(),
    ))
}

/// `argv` as one command line the classifier reads like a shell.
fn command_line(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One session's tools: the environment's, behind the gate.
struct TheaterTools {
    access: Arc<Access>,
    capabilities: Capabilities,
    root: Option<String>,
}

impl ServerHandler for TheaterTools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(instructions(self.root.as_deref(), &self.capabilities))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        carry(&self.access.list())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let call = ToolCall {
            name: request.name.to_string(),
            arguments: request
                .arguments
                .map(|arguments| Carried::deserialize(serde_json::Value::Object(arguments)))
                .transpose()
                .map_err(|error| McpError::invalid_params(error.to_string(), None))?,
        };
        let access = self.access.clone();
        let answer = tokio::task::spawn_blocking(move || access.answer(&call))
            .await
            .map_err(|error| McpError::internal_error(error.to_string(), None))?;
        carry::<_, CallToolResult>(&answer).map(Into::into)
    }
}

/// One of `coqui-acp-api`'s MCP structs as the `rmcp` struct of the same wire shape, which the transport
/// serves.
fn carry<F: serde::Serialize, T: serde::de::DeserializeOwned>(from: &F) -> Result<T, McpError> {
    serde_json::to_value(from)
        .and_then(serde_json::from_value)
        .map_err(|error| McpError::internal_error(error.to_string(), None))
}

#[cfg(test)]
mod tests {
    use coqui_acp_env::testing::MemoryEnvironment;
    use rmcp::ServiceExt;
    use rmcp::model::{CallToolRequestParams, ContentBlock};
    use rmcp::transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    };

    use super::*;
    use crate::station::transports::testing::DirTransport;

    /// A Station whose policy lets the Agent take every step.
    fn unchecked() -> StepCheck {
        Arc::new(|steps| {
            Ok(steps
                .iter()
                .map(|_| ("not_required".to_owned(), None))
                .collect())
        })
    }

    /// A tool's answer as `(is_error, text)`.
    async fn call(
        client: &rmcp::service::RunningService<rmcp::RoleClient, ()>,
        tool: &'static str,
        arguments: serde_json::Value,
    ) -> (bool, String) {
        let response = client
            .call_tool(
                CallToolRequestParams::new(tool)
                    .with_arguments(serde_json::from_value(arguments).unwrap()),
            )
            .await
            .unwrap();
        let [ContentBlock::Text(text)] = response.content.as_slice() else {
            panic!("a tool answers one text block");
        };
        (response.is_error == Some(true), text.text.clone())
    }

    async fn connect(endpoint: &Endpoint) -> rmcp::service::RunningService<rmcp::RoleClient, ()> {
        let denied = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(endpoint.url.clone()),
        );
        assert!(
            ().serve(denied).await.is_err(),
            "the endpoint needs its token"
        );
        let wrong = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(endpoint.url.clone())
                .auth_header(format!("{}x", endpoint.token)),
        );
        assert!(().serve(wrong).await.is_err(), "and only its token");
        ().serve(StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(endpoint.url.clone())
                .auth_header(endpoint.token.clone()),
        ))
        .await
        .unwrap()
    }

    #[test]
    fn the_client_waits_for_the_longest_command_and_a_margin() {
        let mut limits = TheaterToolLimits::default();
        assert_eq!(client_timeout_ms(&limits), (3_600 + 30) * 1_000);
        limits.max_timeout = crate::bounds::TimeLimit::secs(90);
        assert_eq!(client_timeout_ms(&limits), 120_000);
        limits.max_timeout = crate::bounds::TimeLimit::UNBOUNDED;
        assert_eq!(client_timeout_ms(&limits), LONGEST_CLIENT_TIMEOUT_MS);
        limits.max_timeout = crate::bounds::TimeLimit::secs(u64::MAX / 4);
        assert_eq!(client_timeout_ms(&limits), LONGEST_CLIENT_TIMEOUT_MS);
    }

    fn client_over(
        memory: &Arc<MemoryEnvironment>,
        theater: &std::path::Path,
    ) -> (Arc<TransportClient>, Capabilities) {
        let transport = DirTransport::new(theater).with_environment(memory.clone());
        let capabilities = transport.capabilities_model();
        (
            Arc::new(TransportClient::new(Box::new(transport))),
            capabilities,
        )
    }

    #[tokio::test]
    async fn the_environment_carries_the_client_timeout_of_the_limits() {
        let theater = tempfile::tempdir().unwrap();
        let memory = Arc::new(MemoryEnvironment::new());
        let (client, capabilities) = client_over(&memory, theater.path());
        let limits = TheaterToolLimits {
            max_timeout: crate::bounds::TimeLimit::secs(600),
            ..TheaterToolLimits::default()
        };
        let endpoint = Endpoint::start(client, capabilities, None, unchecked(), (limits, 4))
            .await
            .unwrap();
        let mut environment = std::collections::BTreeMap::new();
        endpoint.add_environment(&mut environment);
        assert_eq!(environment["AI6_THEATER_MCP_TIMEOUT_MS"], "630000");
        assert_eq!(environment["AI6_THEATER_MCP_URL"], endpoint.url);
    }

    #[tokio::test]
    async fn a_taken_over_runs_gate_opens_only_when_the_hook_reports_it_started() {
        let theater = tempfile::tempdir().unwrap();
        let memory = Arc::new(MemoryEnvironment::new());
        let (client, capabilities) = client_over(&memory, theater.path());
        let limits = TheaterToolLimits {
            take_over_wait: crate::bounds::TimeLimit::secs(7),
            ..TheaterToolLimits::default()
        };
        let hands = Hands::open(
            (client, capabilities),
            Some("/work".to_owned()),
            unchecked(),
            (limits, 4),
            None,
            OwnWay::TakeOver,
        )
        .await
        .unwrap();
        let gate = hands.gate().expect("a taken-over Run has a gate");
        assert!(!gate.in_force(), "nothing reported yet");
        assert_eq!(gate.wait(), Some(Duration::from_secs(7)));

        let mut environment = std::collections::BTreeMap::new();
        hands.add_environment(&mut environment);
        assert_eq!(
            environment["AI6_THEATER_PLUGIN_MIN_VERSION"],
            coqui_acp_claude::environment::ClaudeHooks::hook()
                .min_version
                .unwrap()
        );
        let folder = std::path::PathBuf::from(&environment["AI6_THEATER_PLUGIN_DIR"]);
        let hooks = std::fs::read_to_string(folder.join("hooks/hooks.json")).unwrap();
        assert!(
            hooks.contains("SessionStart") && hooks.contains("env-start"),
            "the plugin reports the start: {hooks}"
        );

        // What Claude Code's start hook runs: the forwarder, with the session's payload.
        let channel = folder.join("channel.json");
        let code = tokio::task::spawn_blocking(move || {
            coqui_acp_env::intercept::forward(
                "ai6",
                coqui_acp_env::intercept::KIND_START,
                &channel,
                None,
                std::io::empty(),
                &mut Vec::new(),
                &mut Vec::new(),
            )
        })
        .await
        .unwrap();
        assert_eq!(code, 0);
        assert!(gate.in_force(), "the hook reported");
    }

    #[tokio::test]
    async fn only_a_taken_over_run_has_a_gate() {
        let theater = tempfile::tempdir().unwrap();
        let memory = Arc::new(MemoryEnvironment::new());
        for way in [OwnWay::Native, OwnWay::Tools] {
            let (client, capabilities) = client_over(&memory, theater.path());
            let hands = Hands::open(
                (client, capabilities),
                None,
                unchecked(),
                (TheaterToolLimits::default(), 4),
                None,
                way,
            )
            .await
            .unwrap();
            assert!(hands.gate().is_none());
        }
    }

    #[test]
    fn an_acp_agent_is_served_and_the_harnesses_with_hooks_keep_theirs() {
        assert_eq!(OwnWay::of("acp", false), OwnWay::Served);
        // A desk or read Run is given only the tools, which the `acp` handler refuses.
        assert_eq!(OwnWay::of("acp", true), OwnWay::Tools);
        assert_eq!(OwnWay::of("claude", false), OwnWay::TakeOver);
        assert_eq!(OwnWay::of("codex", false), OwnWay::Native);
        assert_eq!(OwnWay::of("anything-else", false), OwnWay::Tools);
    }

    #[tokio::test]
    async fn a_served_run_has_a_link_and_no_tools() {
        let theater = tempfile::tempdir().unwrap();
        let memory = Arc::new(MemoryEnvironment::new());
        let (client, capabilities) = client_over(&memory, theater.path());
        let hands = Hands::open(
            (client, capabilities),
            Some("/work".to_owned()),
            unchecked(),
            (TheaterToolLimits::default(), 4),
            None,
            OwnWay::Served,
        )
        .await
        .unwrap();
        assert!(hands.served().is_some());
        assert!(hands.gate().is_none());
        let mut environment = std::collections::BTreeMap::new();
        hands.add_environment(&mut environment);
        assert_eq!(environment[crate::station::served::SERVED_ENV], "1");
        assert!(
            !environment.contains_key("AI6_THEATER_MCP_URL"),
            "an agent served by a link is given no tools: {environment:?}"
        );
        for way in [OwnWay::Native, OwnWay::Tools] {
            let (client, capabilities) = client_over(&memory, theater.path());
            let other = Hands::open(
                (client, capabilities),
                None,
                unchecked(),
                (TheaterToolLimits::default(), 4),
                None,
                way,
            )
            .await
            .unwrap();
            assert!(other.served().is_none());
        }
    }

    #[tokio::test]
    async fn a_transport_with_no_environment_starts_no_tools() {
        let theater = tempfile::tempdir().unwrap();
        let transport = DirTransport::new(theater.path());
        let capabilities = transport.capabilities_model();
        let client = Arc::new(TransportClient::new(Box::new(transport)));
        let refused = Endpoint::start(
            client,
            capabilities,
            None,
            unchecked(),
            (TheaterToolLimits::default(), 4),
        )
        .await;
        assert!(refused.is_err());
    }

    #[tokio::test]
    async fn the_tools_act_on_the_theater_and_nothing_lands_on_the_station() {
        let theater = tempfile::tempdir().unwrap();
        let station = tempfile::tempdir().unwrap();
        let memory = Arc::new(MemoryEnvironment::new());
        let (client, capabilities) = client_over(&memory, theater.path());
        let endpoint = Endpoint::start(
            client,
            capabilities,
            Some("/work".to_owned()),
            unchecked(),
            (TheaterToolLimits::default(), 4),
        )
        .await
        .unwrap();
        let tools = connect(&endpoint).await;

        let names = tools
            .list_all_tools()
            .await
            .unwrap()
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect::<Vec<_>>();
        for wanted in [
            "exec",
            "fs_read",
            "fs_write",
            "edit",
            "apply_patch",
            "fs_list",
        ] {
            assert!(
                names.iter().any(|name| name == wanted),
                "{wanted}: {names:?}"
            );
        }

        let (failed, _) = call(
            &tools,
            "fs_write",
            serde_json::json!({"path": "src/main.rs", "content": "fn main() {}\n"}),
        )
        .await;
        assert!(!failed);
        assert_eq!(
            memory.file("/work/src/main.rs").as_deref(),
            Some(b"fn main() {}\n".as_slice()),
            "a relative path is the Mission's directory on the Theater"
        );
        assert_eq!(
            std::fs::read_dir(station.path()).unwrap().count(),
            0,
            "the Station's disk is untouched"
        );

        let (failed, read) = call(
            &tools,
            "fs_read",
            serde_json::json!({"path": "src/main.rs"}),
        )
        .await;
        assert!(!failed);
        assert!(read.contains("fn main() {}"), "{read}");
        let (failed, listing) = call(&tools, "fs_list", serde_json::json!({"path": "src"})).await;
        assert!(!failed);
        assert!(listing.contains("main.rs"), "{listing}");

        let (failed, output) = call(
            &tools,
            "exec",
            serde_json::json!({"program": "echo", "args": ["built"]}),
        )
        .await;
        assert!(!failed);
        assert!(output.contains("built"), "{output}");

        let (failed, _) = call(&tools, "fs_read", serde_json::json!({"path": "nope.txt"})).await;
        assert!(failed, "a missing file is a refusal");
        tools.cancel().await.unwrap();
    }

    #[tokio::test]
    async fn a_command_the_gate_holds_never_reaches_the_theater() {
        let theater = tempfile::tempdir().unwrap();
        let memory = Arc::new(MemoryEnvironment::new());
        let (client, capabilities) = client_over(&memory, theater.path());
        let asked = Arc::new(std::sync::Mutex::new(0_usize));
        let counted = asked.clone();
        let refusing: StepCheck = Arc::new(move |_| {
            *counted.lock().unwrap() += 1;
            Err("the Station says wait".to_owned())
        });
        let endpoint = Endpoint::start(
            client,
            capabilities,
            Some("/work".to_owned()),
            refusing,
            (TheaterToolLimits::default(), 4),
        )
        .await
        .unwrap();
        let tools = connect(&endpoint).await;
        let (failed, text) = call(
            &tools,
            "exec",
            serde_json::json!({"program": "git", "args": ["push", "origin", "refs/heads/main"]}),
        )
        .await;
        assert!(failed, "{text}");
        assert!(*asked.lock().unwrap() >= 1, "the Station was asked");
        assert!(
            !memory.log().iter().any(|line| line.starts_with("spawn")),
            "nothing ran on the Theater: {:?}",
            memory.log()
        );
        let (failed, text) = call(&tools, "terminal_open", serde_json::json!({})).await;
        assert!(failed && text.contains("terminals are off"), "{text}");
        tools.cancel().await.unwrap();
    }

    #[test]
    fn a_transport_without_files_points_the_harness_at_exec() {
        let capabilities = Capabilities {
            run: true,
            ..Capabilities::default()
        };
        assert!(instructions(None, &capabilities).contains("use exec for files"));
    }
}
