//! The ACP agent side over an [`AgentHandler`]: [`AcpFacade`].

use agent_client_protocol::schema::v1::{
    AuthMethod, AuthMethodAgent, AuthenticateRequest, AuthenticateResponse, CancelNotification,
    CloseSessionRequest, CloseSessionResponse, ContentBlock, ContentChunk, Cost,
    CreateElicitationRequest, CreateElicitationResponse, ElicitationFormMode, ElicitationSchema,
    ElicitationSessionScope, InitializeRequest, LoadSessionResponse, NewSessionRequest,
    NewSessionResponse, PromptRequest, PromptResponse, ResumeSessionRequest, SessionNotification,
    SessionUpdate, StopReason, ToolCall, ToolCallStatus, UsageUpdate,
};
use agent_client_protocol::{
    Agent, Client, ConnectTo, ConnectionTo, Error, Responder, UntypedMessage,
    on_receive_notification, on_receive_request,
};
use guatiao::library::{Object, ProviderError};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::meta::sdk_meta;
use super::{
    AcpExtras, EVENT_NOTIFICATION, EventNotice, LaunchMeta, ResumeMeta, initialize_reply,
    launch_of, read_params,
};
use crate::directorates::q::terminal::AgentTerminal;
use crate::directorates::section_00::agent::AgentHandler;
use coqui_acp_provider::{
    AgentEvent, AgentMessage, AgentSession, CANCELLED_EVENT, LIMIT_EVENT, TURN_CANCELLED,
};

/// Makes the terminal an operation's handler spawns through: one per start or resume.
pub type TerminalFactory =
    Arc<dyn Fn() -> Result<Object<dyn AgentTerminal>, ProviderError> + Send + Sync>;

/// Judges the `_meta` of an `authenticate` request.
pub type Credential = dyn Fn(&AcpExtras) -> bool + Send + Sync;

/// A method every client must authenticate with before it opens or resumes a run.
#[derive(Clone)]
pub struct FacadeAuth {
    /// The advertised method id.
    pub method: String,
    /// A name for people.
    pub name: String,
    /// Whether the `authenticate` request's `_meta` proves the client.
    pub check: Arc<Credential>,
}

/// Holds a Run's messages until the harness's own tools act on the Theater.
///
/// A harness that does its own shell and file work runs those tools where it runs, on the Station, unless a
/// hook turns them to the Theater. The façade starts such a Run with no message, waits until the gate says the
/// hook is in force, and only then sends the first one. A tool the harness calls before that ends the start.
pub trait ToolGate: Send + Sync {
    /// Whether the hook is in force: the harness reported that its session started with it.
    fn in_force(&self) -> bool;

    /// How long a start waits for the hook; `None` waits as long as it takes, and never goes on without it.
    fn wait(&self) -> Option<Duration>;
}

struct Operation {
    id: String,
    cwd: String,
    launch: Mutex<Option<LaunchMeta>>,
    run: Mutex<Option<Arc<Object<dyn AgentSession>>>>,
    /// `session/prompt` calls the current turn has yet to answer.
    pending: Mutex<Vec<Responder<PromptResponse>>>,
    sink: Mutex<Option<ConnectionTo<Client>>>,
    client_elicits: bool,
    stop: AtomicBool,
}

struct Inner {
    handler: Arc<dyn AgentHandler>,
    terminal: TerminalFactory,
    auth: Option<FacadeAuth>,
    gate: Option<Arc<dyn ToolGate>>,
    operations: Mutex<HashMap<String, Arc<Operation>>>,
}

/// Serves any [`AgentHandler`] as an ACP agent: one operation per ACP run, each started
/// on its first `session/prompt` from the [`LaunchMeta`] its `session/new` carried.
#[derive(Clone)]
pub struct AcpFacade {
    inner: Arc<Inner>,
}

impl AcpFacade {
    /// A façade over `handler`, whose operations spawn through `terminal`.
    pub fn new(handler: Arc<dyn AgentHandler>, terminal: TerminalFactory) -> Self {
        Self {
            inner: Arc::new(Inner {
                handler,
                terminal,
                auth: None,
                gate: None,
                operations: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Requires clients to authenticate before opening a run.
    #[must_use]
    pub fn with_auth(self, auth: FacadeAuth) -> Self {
        let inner = &*self.inner;
        Self {
            inner: Arc::new(Inner {
                handler: inner.handler.clone(),
                terminal: inner.terminal.clone(),
                auth: Some(auth),
                gate: inner.gate.clone(),
                operations: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Holds each run's messages until `gate` says the harness's own tools are taken over, and ends a run whose
    /// harness calls a tool before.
    #[must_use]
    pub fn with_gate(self, gate: Arc<dyn ToolGate>) -> Self {
        let inner = &*self.inner;
        Self {
            inner: Arc::new(Inner {
                handler: inner.handler.clone(),
                terminal: inner.terminal.clone(),
                auth: inner.auth.clone(),
                gate: Some(gate),
                operations: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Sends `elicitation/create` in form mode to the ACP client of `session_id` when the client
    /// declared `clientCapabilities.elicitation.form`; returns `None` if it did not.
    pub fn elicit_form(
        &self,
        session_id: &str,
        message: &str,
        requested_schema: ElicitationSchema,
    ) -> Option<Result<CreateElicitationResponse, String>> {
        let op = self
            .inner
            .operations
            .lock()
            .ok()
            .and_then(|ops| ops.get(session_id).cloned())?;
        if !op.client_elicits {
            return None;
        }
        let cx = op.sink.lock().ok().and_then(|sink| sink.clone())?;
        let request = CreateElicitationRequest::new(
            ElicitationFormMode::new(
                ElicitationSessionScope::new(session_id.to_owned()),
                requested_schema,
            ),
            message,
        );
        Some(
            futures::executor::block_on(cx.send_request(request).block_task())
                .map_err(|error| error.to_string()),
        )
    }

    /// Serves one connection until its transport closes, on a thread of its own.
    pub fn serve(&self, transport: impl ConnectTo<Agent> + 'static) -> std::thread::JoinHandle<()> {
        let inner = self.inner.clone();
        std::thread::Builder::new()
            .name("ai6-acp-facade".to_owned())
            .spawn(move || {
                let authenticated = Arc::new(AtomicBool::new(inner.auth.is_none()));
                let client_elicits = Arc::new(AtomicBool::new(false));
                let for_requests = inner.clone();
                let for_notifications = inner.clone();
                let _ = futures::executor::block_on(
                    Agent
                        .builder()
                        .name("ai6-facade")
                        .on_receive_request(
                            async move |message: UntypedMessage,
                                        responder: Responder,
                                        cx: ConnectionTo<Client>| {
                                handle_request(
                                    &for_requests,
                                    &authenticated,
                                    &client_elicits,
                                    message,
                                    responder,
                                    cx,
                                );
                                Ok(())
                            },
                            on_receive_request!(),
                        )
                        .on_receive_notification(
                            async move |message: UntypedMessage, _cx: ConnectionTo<Client>| {
                                handle_notification(&for_notifications, &message);
                                Ok(())
                            },
                            on_receive_notification!(),
                        )
                        .connect_to(transport),
                );
            })
            .expect("a thread can be spawned")
    }
}

pub(crate) fn prompt_text(params: PromptRequest) -> String {
    params
        .prompt
        .into_iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.text),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn reply<T: Serialize>(responder: Responder, response: Result<T, Error>) {
    let response = response.and_then(|value| {
        serde_json::to_value(value).map_err(|error| Error::internal_error().data(error.to_string()))
    });
    let _ = match response {
        Ok(value) => responder.respond(value),
        Err(error) => responder.respond_with_error(error),
    };
}

fn failure(error: &ProviderError) -> Error {
    Error::internal_error().data(error.to_string())
}

fn operation(inner: &Inner, id: &str) -> Result<Arc<Operation>, Error> {
    inner
        .operations
        .lock()
        .ok()
        .and_then(|operations| operations.get(id).cloned())
        .ok_or_else(|| Error::resource_not_found(Some(id.to_owned())))
}

fn handle_request(
    inner: &Arc<Inner>,
    authenticated: &AtomicBool,
    client_elicits: &AtomicBool,
    message: UntypedMessage,
    responder: Responder,
    cx: ConnectionTo<Client>,
) {
    match message.method() {
        "initialize" => {
            let declares_form = read_params::<InitializeRequest>(&message)
                .ok()
                .and_then(|request| request.client_capabilities.elicitation)
                .is_some_and(|elicitation| elicitation.form.is_some());
            client_elicits.store(declares_form, Ordering::SeqCst);
            let methods = inner
                .auth
                .iter()
                .map(|auth| {
                    AuthMethod::Agent(AuthMethodAgent::new(auth.method.clone(), auth.name.clone()))
                })
                .collect();
            reply(responder, Ok(initialize_reply("ai6", methods)));
        }
        "authenticate" => reply(responder, authenticate(inner, authenticated, &message)),
        _ if !authenticated.load(Ordering::SeqCst) => {
            let _ = responder.respond_with_error(Error::auth_required());
        }
        "session/new" => reply(
            responder,
            read_params(&message).and_then(|params| {
                new_run(inner, client_elicits.load(Ordering::SeqCst), params, &cx)
            }),
        ),
        "session/prompt" => prompt(inner, &message, responder.cast(), cx),
        "session/resume" | "session/load" => resume(inner, &message, responder.cast(), cx),
        "session/close" => close(inner, &message, responder.cast()),
        _ => {
            let _ = responder.respond_with_error(Error::method_not_found());
        }
    }
}

fn handle_notification(inner: &Arc<Inner>, message: &UntypedMessage) {
    if message.method() != "session/cancel" {
        return;
    }
    let Ok(cancel) = read_params::<CancelNotification>(message) else {
        return;
    };
    let Ok(operation) = operation(inner, &cancel.session_id.0) else {
        return;
    };
    std::thread::spawn(move || {
        if let Some(run) = operation.run.lock().ok().and_then(|run| run.clone()) {
            let _ = run.interrupt();
        }
        answer_all(&operation, |responder| {
            responder.respond(PromptResponse::new(StopReason::Cancelled))
        });
    });
}

fn authenticate(
    inner: &Inner,
    authenticated: &AtomicBool,
    message: &UntypedMessage,
) -> Result<AuthenticateResponse, Error> {
    let Some(auth) = &inner.auth else {
        return Ok(AuthenticateResponse::new());
    };
    let accepted = read_params::<AuthenticateRequest>(message)
        .ok()
        .is_some_and(|request| {
            request.method_id.0.as_ref() == auth.method
                && request
                    .meta
                    .and_then(|meta| {
                        meta.into_iter()
                            .map(|(key, raw)| {
                                crate::wire::OpaqueJson::capture(raw)
                                    .ok()
                                    .map(|body| (key, body))
                            })
                            .collect::<Option<AcpExtras>>()
                    })
                    .is_some_and(|extras| (auth.check)(&extras))
        });
    if accepted {
        authenticated.store(true, Ordering::SeqCst);
        Ok(AuthenticateResponse::new())
    } else {
        Err(Error::auth_required().data("the credential was not accepted"))
    }
}

fn new_run(
    inner: &Arc<Inner>,
    client_elicits: bool,
    params: NewSessionRequest,
    cx: &ConnectionTo<Client>,
) -> Result<NewSessionResponse, Error> {
    let launch: LaunchMeta = launch_of(params.meta.as_ref())?;
    let cwd = params.cwd.to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    let operation = Arc::new(Operation {
        id: id.clone(),
        cwd,
        launch: Mutex::new(Some(launch)),
        run: Mutex::new(None),
        pending: Mutex::new(Vec::new()),
        sink: Mutex::new(Some(cx.clone())),
        client_elicits,
        stop: AtomicBool::new(false),
    });
    inner
        .operations
        .lock()
        .map_err(|_| Error::internal_error())?
        .insert(id.clone(), operation);
    Ok(NewSessionResponse::new(id))
}

fn prompt(
    inner: &Arc<Inner>,
    message: &UntypedMessage,
    responder: Responder<PromptResponse>,
    cx: ConnectionTo<Client>,
) {
    let (operation, params) = match read_params::<PromptRequest>(message)
        .and_then(|params| Ok((operation(inner, &params.session_id.0)?, params)))
    {
        Ok(parsed) => parsed,
        Err(error) => {
            let _ = responder.respond_with_error(error);
            return;
        }
    };
    let text = prompt_text(params);
    if let Ok(mut sink) = operation.sink.lock() {
        *sink = Some(cx);
    }
    if let Ok(mut pending) = operation.pending.lock() {
        pending.push(responder);
    }
    let inner = inner.clone();
    std::thread::spawn(move || {
        let outcome = send_or_start(&inner, &operation, text);
        if let Err(error) = outcome {
            answer_all(&operation, |responder| {
                responder.respond_with_error(error.clone())
            });
        }
    });
}

/// Starts the operation on the first prompt, else submits the prompt to it.
fn send_or_start(
    inner: &Arc<Inner>,
    operation: &Arc<Operation>,
    text: String,
) -> Result<(), Error> {
    let existing = operation.run.lock().ok().and_then(|run| run.clone());
    if let Some(run) = existing {
        return run
            .send_message(AgentMessage { text })
            .map_err(|error| failure(&error));
    }
    let launch = operation
        .launch
        .lock()
        .map_err(|_| Error::internal_error())?
        .take()
        .ok_or_else(|| Error::internal_error().data("the operation is already starting"))?;
    let terminal = (inner.terminal)().map_err(|error| failure(&error))?;
    // Under a gate the handler starts with nothing to send: the first message goes once the hook is in force.
    let first = if inner.gate.is_some() {
        String::new()
    } else {
        text.clone()
    };
    let start = launch.into_start(first, operation.cwd.clone());
    let run = inner
        .handler
        .start(start, terminal)
        .map_err(|error| failure(&error))?;
    let run = Arc::new(run);
    let backlog = hold(inner, &run)?;
    attach(inner, operation, run.clone(), backlog);
    if inner.gate.is_some() {
        run.send_message(AgentMessage { text })
            .map_err(|error| failure(&error))?;
    }
    Ok(())
}

/// How often a held start looks at the harness and at the gate.
const HOLD_POLL: Duration = Duration::from_millis(50);

/// Under a gate, waits until the harness's tools are taken over, answering the events that arrive meanwhile
/// (to be told after the start). Ends `run` and fails when the harness calls a tool first, when it fails, or
/// when the wait ends; no message has reached it.
fn hold(inner: &Inner, run: &Arc<Object<dyn AgentSession>>) -> Result<Vec<AgentEvent>, Error> {
    let Some(gate) = &inner.gate else {
        return Ok(Vec::new());
    };
    let deadline = gate
        .wait()
        .and_then(|wait| Instant::now().checked_add(wait));
    let mut backlog = Vec::new();
    let refused = |why: String| {
        eprintln!("ai6: {why}");
        let _ = run.interrupt();
        let _ = run.close();
        Error::internal_error().data(why)
    };
    while !gate.in_force() {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(refused(
                "the hook that turns the harness's tools to the Theater did not report within the \
                 wait; the Run was not started, and nothing ran on the Station"
                    .to_owned(),
            ));
        }
        match run.next_event(HOLD_POLL.as_millis() as i64) {
            Ok(Some(event)) if !event.tools.is_empty() || event.kind == "tool" => {
                return Err(refused(format!(
                    "the harness called {} before the take-over of its tools was in force; the \
                     Run was ended",
                    if event.tools.is_empty() {
                        "a tool".to_owned()
                    } else {
                        event.tools.join(", ")
                    }
                )));
            }
            Ok(Some(event)) if matches!(event.kind.as_str(), "failed" | "blown") => {
                return Err(refused(event.text.unwrap_or_else(|| {
                    "the harness failed before it was ready".to_owned()
                })));
            }
            Ok(Some(event)) => backlog.push(event),
            Ok(None) => {}
            Err(error) => return Err(refused(error.to_string())),
        }
    }
    Ok(backlog)
}

fn resume(
    inner: &Arc<Inner>,
    message: &UntypedMessage,
    responder: Responder<LoadSessionResponse>,
    cx: ConnectionTo<Client>,
) {
    let inner = inner.clone();
    let params = read_params::<ResumeSessionRequest>(message);
    std::thread::spawn(move || {
        let outcome = (|| {
            let params = params?;
            let id = params.session_id.0.to_string();
            if let Some(live) = inner
                .operations
                .lock()
                .ok()
                .and_then(|operations| operations.get(&id).cloned())
            {
                if let Ok(mut sink) = live.sink.lock() {
                    *sink = Some(cx.clone());
                }
                return Ok(LoadSessionResponse::new());
            }
            let mut meta: ResumeMeta = launch_of(params.meta.as_ref())?;
            // Under a gate its message goes once the hook is in force, as the first message of a start does.
            let held = if inner.gate.is_some() {
                meta.message.take()
            } else {
                None
            };
            let cwd = params.cwd.to_string_lossy().into_owned();
            let terminal = (inner.terminal)().map_err(|error| failure(&error))?;
            let run = inner
                .handler
                .resume(meta.into_resume(cwd.clone()), terminal)
                .map_err(|error| failure(&error))?;
            let run = Arc::new(run);
            let backlog = hold(&inner, &run)?;
            let operation = Arc::new(Operation {
                id: id.clone(),
                cwd,
                launch: Mutex::new(None),
                run: Mutex::new(None),
                pending: Mutex::new(Vec::new()),
                sink: Mutex::new(Some(cx.clone())),
                client_elicits: false,
                stop: AtomicBool::new(false),
            });
            inner
                .operations
                .lock()
                .map_err(|_| Error::internal_error())?
                .insert(id, operation.clone());
            attach(&inner, &operation, run.clone(), backlog);
            if let Some(text) = held {
                run.send_message(AgentMessage { text })
                    .map_err(|error| failure(&error))?;
            }
            Ok(LoadSessionResponse::new())
        })();
        let _ = match outcome {
            Ok(value) => responder.respond(value),
            Err(error) => responder.respond_with_error(error),
        };
    });
}

fn close(inner: &Arc<Inner>, message: &UntypedMessage, responder: Responder<CloseSessionResponse>) {
    let operation = match read_params::<CloseSessionRequest>(message)
        .and_then(|params| operation(inner, &params.session_id.0))
    {
        Ok(operation) => operation,
        Err(error) => {
            let _ = responder.respond_with_error(error);
            return;
        }
    };
    let inner = inner.clone();
    std::thread::spawn(move || {
        operation.stop.store(true, Ordering::SeqCst);
        let run = operation.run.lock().ok().and_then(|run| run.clone());
        let closed = run.map_or(Ok(()), |run| run.close());
        if let Ok(mut operations) = inner.operations.lock() {
            operations.remove(&operation.id);
        }
        answer_all(&operation, |responder| {
            responder.respond(PromptResponse::new(StopReason::Cancelled))
        });
        let _ = match closed {
            Ok(()) => responder.respond(CloseSessionResponse::new()),
            Err(error) => responder.respond_with_error(failure(&error)),
        };
    });
}

fn answer_all(
    operation: &Operation,
    answer: impl Fn(Responder<PromptResponse>) -> Result<(), Error>,
) {
    let pending = operation
        .pending
        .lock()
        .map(|mut pending| std::mem::take(&mut *pending))
        .unwrap_or_default();
    for responder in pending {
        let _ = answer(responder);
    }
}

/// Keeps the started operation and pumps its events to the client until it is closed.
fn attach(
    inner: &Arc<Inner>,
    operation: &Arc<Operation>,
    run: Arc<Object<dyn AgentSession>>,
    backlog: Vec<AgentEvent>,
) {
    if let Ok(mut slot) = operation.run.lock() {
        *slot = Some(run.clone());
    }
    let provider = run.session_id().ok().flatten();
    notify(operation, &provider, None);
    let operation = operation.clone();
    let inner = inner.clone();
    std::thread::Builder::new()
        .name("ai6-acp-pump".to_owned())
        .spawn(move || {
            let mut backlog = backlog.into_iter();
            while !operation.stop.load(Ordering::SeqCst) {
                let polled = match backlog.next() {
                    Some(event) => Ok(Some(event)),
                    None => run.next_event(100),
                };
                // After the read: a harness's first event may be what reports its Run, and
                // nothing else may follow it for a whole model turn.
                let provider = run.session_id().ok().flatten();
                match polled {
                    Ok(Some(event)) => {
                        notify(&operation, &provider, Some(&event));
                        end_turn(&operation, &provider, &event);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let event = AgentEvent {
                            kind: "failed".to_owned(),
                            text: Some(error.to_string()),
                            data: None,
                            limit: None,
                            tools: Vec::new(),
                            report: None,
                        };
                        notify(&operation, &provider, Some(&event));
                        end_turn(&operation, &provider, &event);
                        break;
                    }
                }
            }
            if let Ok(mut operations) = inner.operations.lock() {
                operations.remove(&operation.id);
            }
        })
        .ok();
}

/// A terminal event answers the prompts waiting on the turn.
fn end_turn(operation: &Operation, provider: &Option<String>, event: &AgentEvent) {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct TurnMeta<'a> {
        provider_id: Option<&'a str>,
    }
    let reason = match event.kind.as_str() {
        "completed" => StopReason::EndTurn,
        LIMIT_EVENT => StopReason::Refusal,
        CANCELLED_EVENT => StopReason::Cancelled,
        "blocked" if event.text.as_deref() == Some(TURN_CANCELLED) => StopReason::Cancelled,
        "failed" | "blown" => {
            let text = event.text.clone().unwrap_or_else(|| event.kind.clone());
            answer_all(operation, |responder| {
                responder.respond_with_error(Error::internal_error().data(text.clone()))
            });
            return;
        }
        _ => return,
    };
    let meta = sdk_meta(&TurnMeta {
        provider_id: provider.as_deref(),
    })
    .expect("provider metadata serializes");
    let response = PromptResponse::new(reason).meta(meta);
    answer_all(operation, |responder| responder.respond(response.clone()));
}

/// Sends `event` as [`EVENT_NOTIFICATION`] and as the standard updates ACP has for it; no
/// event marks the start of the operation.
fn notify(operation: &Operation, provider: &Option<String>, event: Option<&AgentEvent>) {
    let Some(cx) = operation.sink.lock().ok().and_then(|sink| sink.clone()) else {
        return;
    };
    if let Ok(message) = UntypedMessage::new(
        EVENT_NOTIFICATION,
        EventNotice {
            session_id: &operation.id,
            provider_id: provider.as_deref(),
            event,
        },
    ) {
        let _ = cx.send_notification(message);
    }
    let Some(event) = event else {
        return;
    };
    let send = |update| {
        let _ = cx.send_notification(SessionNotification::new(operation.id.clone(), update));
    };
    if event.kind == "text"
        && let Some(text) = &event.text
    {
        send(SessionUpdate::AgentMessageChunk(ContentChunk::new(
            ContentBlock::from(text.clone()),
        )));
    }
    for tool in &event.tools {
        send(SessionUpdate::ToolCall(
            ToolCall::new(uuid::Uuid::new_v4().to_string(), tool.clone())
                .status(ToolCallStatus::InProgress),
        ));
    }
    if let Some(usage) = crate::directorates::medical::usage::spend_of(event)
        && let Some(cost) = usage.cost_micro_usd.filter(|cost| *cost > 0)
    {
        send(SessionUpdate::UsageUpdate(
            UsageUpdate::new(
                usage.input + usage.output + usage.cache_read + usage.cache_write,
                0,
            )
            .cost(Cost::new(cost as f64 / 1_000_000.0, "USD")),
        ));
    }
}
