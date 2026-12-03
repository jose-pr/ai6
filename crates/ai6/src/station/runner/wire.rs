//! The runner's ACP server: a Station connects over the loopback port, authenticates with the
//! runner's token, and drives the Runs the runner supervises as it would any ACP agent,
//! with the spooled events replayed to whoever attaches.

use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::v1::{
    AuthMethod, AuthMethodAgent, AuthenticateRequest, AuthenticateResponse, CloseSessionResponse,
    LoadSessionResponse, NewSessionRequest, NewSessionResponse, PromptRequest, PromptResponse,
    ResumeSessionRequest, StopReason,
};
use agent_client_protocol::{
    Agent, Client, ConnectionTo, Error, Responder, UntypedMessage, on_receive_notification,
    on_receive_request,
};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use super::{Hosted, Launch, RunReport, Runner, cable, lock_of};
use crate::directorates::section_00::acp::{
    AcpMeta, EVENT_NOTIFICATION, EventAck, EventNotice, InitializeReply, LaunchMeta,
    RUNNER_TOKEN_METHOD, ResumeMeta, UNBOUNDED_LINE_BYTES, ends_turn, initialize_reply, launch_of,
    prompt_text, read_params, reply,
};
use coqui_acp::lines::over_io;
use coqui_acp_provider::{AgentMessage, CANCELLED_EVENT};

#[derive(Serialize)]
#[serde(untagged)]
enum RunnerReply {
    Initialize(Box<InitializeReply>),
    Authenticate(AuthenticateResponse),
    Open(NewSessionResponse),
    Load(LoadSessionResponse),
    Close(CloseSessionResponse),
    Status(RunReport),
}

/// The AI6 control methods also accept the Run key under its original name.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunReference {
    #[serde(alias = "key")]
    session_id: String,
    #[serde(rename = "_meta", default)]
    meta: Option<AcpMeta>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct RunnerCredential {
    pub token: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Started<'a> {
    #[serde(flatten)]
    run: EventNotice<'a>,
    terminal: &'a str,
    handler: &'a str,
    last: u64,
}

#[derive(Serialize)]
struct Spooled<'a> {
    #[serde(flatten)]
    run: EventNotice<'a>,
    seq: u64,
    replay: bool,
}

/// The take-over notice predates the normal spool shape and still uses its legacy fields.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Detached<'a> {
    session_id: &'a str,
    event: DetachedEvent,
}

#[derive(Serialize)]
struct DetachedEvent {
    kind: &'static str,
    text: &'static str,
    data: (),
    limit: (),
    usage: (),
    tools: [&'static str; 0],
}

/// What one connection holds of one Run: its feeder, and the prompts it waits on.
pub(super) struct Binding {
    key: String,
    /// The `session/new` launch, until the first prompt starts the harness.
    launch: Mutex<Option<(LaunchMeta, String)>>,
    hosted: Mutex<Option<Arc<Hosted>>>,
    pending: Mutex<Vec<Responder<PromptResponse>>>,
    stop: AtomicBool,
    stream: TcpStream,
    cx: ConnectionTo<Client>,
    /// The harness's Cable requests this connection carries to its Station.
    cables: cable::Pending,
}

impl Binding {
    fn new(
        key: String,
        launch: Option<(LaunchMeta, String)>,
        hosted: Option<Arc<Hosted>>,
        stream: TcpStream,
        cx: ConnectionTo<Client>,
    ) -> Self {
        Self {
            key,
            launch: Mutex::new(launch),
            hosted: Mutex::new(hosted),
            pending: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
            stream,
            cx,
            cables: cable::Pending::default(),
        }
    }

    /// Stops feeding this connection; the Cable requests it carried end unanswered.
    fn release(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.cables.clear();
    }

    /// Carries a harness's Cable request to this connection's Station, unless the connection
    /// was let go.
    pub(super) fn open_cable(self: &Arc<Self>, request: &cable::Request) -> Option<cable::Opened> {
        if self.stop.load(Ordering::SeqCst) {
            return None;
        }
        let message = UntypedMessage::new(cable::REQUEST, request).ok()?;
        let answers = self.cables.add(request.id);
        if self.cx.send_notification(message).is_err() {
            self.cables.remove(request.id);
            return None;
        }
        let (binding, id) = (Arc::downgrade(self), request.id);
        Some(cable::Opened {
            answers,
            cancel: Box::new(move || {
                let Some(binding) = binding.upgrade() else {
                    return;
                };
                binding.cables.remove(id);
                if let Ok(message) = UntypedMessage::new(
                    cable::CANCEL,
                    cable::Cancel {
                        run_id: binding.key.clone(),
                        id,
                    },
                ) {
                    let _ = binding.cx.send_notification(message);
                }
            }),
        })
    }
}

struct Connection {
    runner: Runner,
    token: String,
    handle: tokio::runtime::Handle,
    authenticated: AtomicBool,
    stream: TcpStream,
    binding: Mutex<Option<Arc<Binding>>>,
}

/// Serves one accepted connection until it closes, on the calling thread.
pub(super) fn serve_connection(
    runner: Runner,
    token: String,
    handle: tokio::runtime::Handle,
    stream: TcpStream,
) {
    let (Ok(reader), Ok(writer), Ok(kept)) =
        (stream.try_clone(), stream.try_clone(), stream.try_clone())
    else {
        return;
    };
    let Ok((lines, _)) = over_io(reader, writer, 0, UNBOUNDED_LINE_BYTES) else {
        return;
    };
    let connection = Arc::new(Connection {
        runner,
        token,
        handle,
        authenticated: AtomicBool::new(false),
        stream: kept,
        binding: Mutex::new(None),
    });
    let for_requests = connection.clone();
    let for_notifications = connection.clone();
    let _ = futures::executor::block_on(
        Agent
            .builder()
            .name("ai6-runner")
            .on_receive_request(
                async move |message: UntypedMessage,
                            responder: Responder,
                            cx: ConnectionTo<Client>| {
                    handle_request(&for_requests, message, responder, cx);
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
            .connect_to(lines),
    );
    let bound = lock_of(&connection.binding).clone();
    if let Some(binding) = bound {
        unbind(&connection, &binding);
    }
}

/// Lets `binding` go: the connection no longer holds its Run, unless another took it.
fn unbind(connection: &Connection, binding: &Arc<Binding>) {
    binding.release();
    {
        let mut held = lock_of(&connection.binding);
        if held.as_ref().is_some_and(|held| Arc::ptr_eq(held, binding)) {
            *held = None;
        }
    }
    let mut bindings = lock_of(&connection.runner.inner.bindings);
    if bindings
        .get(&binding.key)
        .is_some_and(|bound| Arc::ptr_eq(bound, binding))
    {
        bindings.remove(&binding.key);
    }
}

fn not_found(key: &str) -> Error {
    Error::resource_not_found(Some(key.to_owned()))
}

fn handle_request(
    connection: &Arc<Connection>,
    message: UntypedMessage,
    responder: Responder,
    cx: ConnectionTo<Client>,
) {
    let connection = connection.clone();
    // Starting a harness must leave the ACP dispatch loop free to carry its requests.
    std::thread::spawn(move || {
        let mut slot = Some(responder);
        let outcome = dispatch(&connection, &message, &mut slot, &cx);
        if let (Some(outcome), Some(responder)) = (outcome, slot) {
            reply(responder, outcome);
        }
    });
}

/// Answers one request; `None` when a prompt keeps its responder until its turn ends.
fn dispatch(
    connection: &Arc<Connection>,
    message: &UntypedMessage,
    slot: &mut Option<Responder>,
    cx: &ConnectionTo<Client>,
) -> Option<Result<RunnerReply, Error>> {
    match message.method() {
        "initialize" => {
            return Some(Ok(RunnerReply::Initialize(Box::new(initialize_reply(
                "ai6-runner",
                vec![AuthMethod::Agent(AuthMethodAgent::new(
                    RUNNER_TOKEN_METHOD,
                    "Runner token",
                ))],
            )))));
        }
        "authenticate" => {
            return Some(authenticate(connection, message).map(RunnerReply::Authenticate));
        }
        _ if !connection.authenticated.load(Ordering::SeqCst) => {
            return Some(Err(Error::auth_required()));
        }
        _ => {}
    }
    let runner = &connection.runner;
    Some(match message.method() {
        "_ai6/run_status" => (|| {
            let RunReference {
                session_id: key, ..
            } = read_params(message)?;
            let hosted = runner.hosted(&key).ok_or_else(|| not_found(&key))?;
            Ok(RunnerReply::Status(hosted.report()))
        })(),
        "session/new" => (|| {
            let params: NewSessionRequest = read_params(message)?;
            let launch: LaunchMeta = launch_of(params.meta.as_ref())?;
            let key = launch
                .key
                .clone()
                .ok_or_else(|| Error::invalid_params().data("the launch names no Run key"))?;
            let cwd = params.cwd.to_string_lossy().into_owned();
            bind(
                connection,
                Arc::new(Binding::new(
                    key.clone(),
                    Some((launch, cwd)),
                    None,
                    connection
                        .stream
                        .try_clone()
                        .map_err(|error| Error::internal_error().data(error.to_string()))?,
                    cx.clone(),
                )),
            );
            Ok(RunnerReply::Open(NewSessionResponse::new(key)))
        })(),
        "session/prompt" => {
            prompt(connection, message, slot.take()?.cast());
            return None;
        }
        "session/resume" => (|| {
            let params: ResumeSessionRequest = read_params(message)?;
            let meta: ResumeMeta = launch_of(params.meta.as_ref())?;
            let key = meta
                .key
                .clone()
                .ok_or_else(|| Error::invalid_params().data("the launch names no Run key"))?;
            let cwd = params.cwd.to_string_lossy().into_owned();
            let spec = meta
                .handler
                .clone()
                .ok_or_else(|| Error::invalid_params().data("the launch names no handler"))?;
            let (pinned, cables) = (meta.terminal.clone(), meta.cables);
            // Bound before the harness starts, so the Cable requests it makes as it starts
            // reach this connection's Station.
            let binding = Arc::new(Binding::new(
                key.clone(),
                None,
                None,
                connection
                    .stream
                    .try_clone()
                    .map_err(|error| Error::internal_error().data(error.to_string()))?,
                cx.clone(),
            ));
            bind(connection, binding.clone());
            let hosted = match connection.handle.block_on(runner.launch(
                &key,
                &spec,
                pinned.as_deref(),
                Launch::Resume(meta.into_resume(cwd)),
                cables,
            )) {
                Ok(hosted) => hosted,
                Err(reason) => {
                    unbind(connection, &binding);
                    return Err(Error::internal_error().data(reason));
                }
            };
            *lock_of(&binding.hosted) = Some(hosted.clone());
            feed(connection, &binding, &hosted, 0);
            Ok(RunnerReply::Open(NewSessionResponse::new(key)))
        })(),
        "session/load" => (|| {
            let RunReference {
                session_id: key,
                meta,
            } = read_params(message)?;
            let hosted = runner.hosted(&key).ok_or_else(|| not_found(&key))?;
            let after = meta
                .and_then(|meta| meta.after)
                .unwrap_or_else(|| lock_of(&hosted.spool).cursor());
            let binding = Arc::new(Binding::new(
                key.to_owned(),
                None,
                Some(hosted.clone()),
                connection
                    .stream
                    .try_clone()
                    .map_err(|error| Error::internal_error().data(error.to_string()))?,
                cx.clone(),
            ));
            bind(connection, binding.clone());
            feed(connection, &binding, &hosted, after);
            Ok(RunnerReply::Load(LoadSessionResponse::new()))
        })(),
        "session/close" => (|| {
            let RunReference {
                session_id: key, ..
            } = read_params(message)?;
            let hosted = runner.hosted(&key).ok_or_else(|| not_found(&key))?;
            hosted.close();
            Ok(RunnerReply::Close(CloseSessionResponse::new()))
        })(),
        _ => Err(Error::method_not_found()),
    })
}

fn authenticate(
    connection: &Connection,
    message: &UntypedMessage,
) -> Result<AuthenticateResponse, Error> {
    let right = read_params::<AuthenticateRequest>(message)
        .ok()
        .is_some_and(|auth| {
            auth.method_id.0.as_ref() == RUNNER_TOKEN_METHOD
                && auth
                    .meta
                    .and_then(|meta| {
                        RunnerCredential::deserialize(serde::de::value::MapDeserializer::<
                            _,
                            serde_json::Error,
                        >::new(
                            meta.into_iter()
                        ))
                        .ok()
                    })
                    .is_some_and(|credential| {
                        credential.token.len() == connection.token.len()
                            && bool::from(
                                credential
                                    .token
                                    .as_bytes()
                                    .ct_eq(connection.token.as_bytes()),
                            )
                    })
        });
    if right {
        connection.authenticated.store(true, Ordering::SeqCst);
        Ok(AuthenticateResponse::new())
    } else {
        Err(Error::auth_required().data("a valid runner token is required"))
    }
}

/// Makes `binding` the connection's Run; a connection that held another Run for the
/// same key is told and closed, so the newer one wins.
fn bind(connection: &Arc<Connection>, binding: Arc<Binding>) {
    let superseded =
        lock_of(&connection.runner.inner.bindings).insert(binding.key.clone(), binding.clone());
    if let Some(old) = superseded
        && !Arc::ptr_eq(&old, &binding)
    {
        old.release();
        if let Ok(message) = UntypedMessage::new(
            EVENT_NOTIFICATION,
            Detached {
                session_id: &old.key,
                event: DetachedEvent {
                    kind: super::DETACHED_EVENT,
                    text: "another connection took this Run over",
                    data: (),
                    limit: (),
                    usage: (),
                    tools: [],
                },
            },
        ) {
            let _ = old.cx.send_notification(message);
        }
        // The notice is written before the socket closes under it.
        let stream = old.stream.try_clone();
        let close_wait = connection.runner.inner.limits.superseded_close_wait.0;
        std::thread::spawn(move || {
            std::thread::sleep(close_wait);
            if let Ok(stream) = stream {
                let _ = stream.shutdown(Shutdown::Both);
            }
        });
    }
    *lock_of(&connection.binding) = Some(binding);
}

fn prompt(
    connection: &Arc<Connection>,
    message: &UntypedMessage,
    responder: Responder<PromptResponse>,
) {
    let fail = |responder: Responder<PromptResponse>, error: Error| {
        let _ = responder.respond_with_error(error);
    };
    let params: PromptRequest = match read_params(message) {
        Ok(params) => params,
        Err(error) => return fail(responder, error),
    };
    let key = params.session_id.0.clone();
    let Some(binding) = lock_of(&connection.binding)
        .clone()
        .filter(|binding| binding.key == key.as_ref())
    else {
        return fail(responder, not_found(&key));
    };
    let text = prompt_text(params);
    let hosted = lock_of(&binding.hosted).clone();
    match hosted {
        Some(hosted) => {
            let sent = hosted.with_harness(|harness| {
                harness
                    .send_message(AgentMessage { text })
                    .map_err(|error| crate::directorates::q::transport::describe(&error))
            });
            match sent {
                Ok(()) => lock_of(&binding.pending).push(responder),
                Err(reason) => fail(responder, Error::internal_error().data(reason)),
            }
        }
        None => {
            let Some((launch, cwd)) = lock_of(&binding.launch).take() else {
                return fail(
                    responder,
                    Error::internal_error().data("the Run is already starting"),
                );
            };
            let Some(spec) = launch.handler.clone() else {
                return fail(
                    responder,
                    Error::invalid_params().data("the launch names no handler"),
                );
            };
            let (pinned, cables) = (launch.terminal.clone(), launch.cables);
            let start = launch.into_start(text, cwd);
            match connection.handle.block_on(connection.runner.launch(
                &binding.key,
                &spec,
                pinned.as_deref(),
                Launch::Start(start),
                cables,
            )) {
                Ok(hosted) => {
                    lock_of(&binding.pending).push(responder);
                    *lock_of(&binding.hosted) = Some(hosted.clone());
                    feed(connection, &binding, &hosted, 0);
                }
                Err(reason) => fail(responder, Error::internal_error().data(reason)),
            }
        }
    }
}

fn handle_notification(connection: &Arc<Connection>, message: &UntypedMessage) {
    if !connection.authenticated.load(Ordering::SeqCst) {
        return;
    }
    match message.method() {
        cable::ANSWER => {
            let Ok(answer) = read_params::<cable::Answer>(message) else {
                return;
            };
            let bound = lock_of(&connection.binding)
                .clone()
                .filter(|binding| binding.key == answer.run_id);
            if let Some(binding) = bound {
                binding.cables.deliver(answer);
            }
        }
        "_ai6/ack" => {
            let Ok(EventAck {
                session_id: key,
                seq,
            }) = read_params(message)
            else {
                return;
            };
            if let Some(hosted) = connection.runner.hosted(&key)
                && let Err(error) = lock_of(&hosted.spool).acknowledge(seq)
            {
                eprintln!("ai6 runner: Run {key:?} cursor not written: {error}");
            }
        }
        "session/cancel" => {
            let Ok(RunReference {
                session_id: key, ..
            }) = read_params(message)
            else {
                return;
            };
            let Some(hosted) = connection.runner.hosted(&key) else {
                return;
            };
            let binding = lock_of(&connection.binding).clone();
            std::thread::spawn(move || {
                let _ = hosted.with_harness(|harness| {
                    harness
                        .interrupt()
                        .map_err(|error| crate::directorates::q::transport::describe(&error))
                });
                if let Some(binding) = binding {
                    answer(&binding, |responder| {
                        responder.respond(PromptResponse::new(StopReason::Cancelled))
                    });
                }
            });
        }
        _ => {}
    }
}

fn answer(binding: &Binding, reply: impl Fn(Responder<PromptResponse>) -> Result<(), Error>) {
    for responder in std::mem::take(&mut *lock_of(&binding.pending)) {
        let _ = reply(responder);
    }
}

/// Sends `binding`'s connection the Run's start marker and every spooled event after
/// `after`, then follows the spool live until the connection is superseded or closes.
fn feed(connection: &Arc<Connection>, binding: &Arc<Binding>, hosted: &Arc<Hosted>, after: u64) {
    let limits = connection.runner.inner.limits.clone();
    let (binding, hosted) = (binding.clone(), hosted.clone());
    std::thread::Builder::new()
        .name(format!("ai6-runner-feed-{}", binding.key))
        .spawn(move || {
            let provider = || lock_of(&hosted.run_id).as_ref().map(ToString::to_string);
            let id = provider();
            send_event(
                &binding.cx,
                Started {
                    run: EventNotice {
                        session_id: &binding.key,
                        provider_id: id.as_deref(),
                        event: None,
                    },
                    terminal: &hosted.terminal,
                    handler: &hosted.handler,
                    last: lock_of(&hosted.spool).last(),
                },
            );
            let replay_until = lock_of(&hosted.spool).last();
            let mut sent = after;
            loop {
                if binding.stop.load(Ordering::SeqCst) {
                    break;
                }
                let spooled = lock_of(&hosted.spool).after(sent, limits.replay_batch);
                if spooled.is_empty() {
                    if hosted.ended.load(Ordering::Acquire) && sent >= lock_of(&hosted.spool).last()
                    {
                        break;
                    }
                    std::thread::sleep(limits.feed_poll.0);
                    continue;
                }
                for entry in spooled {
                    sent = entry.seq;
                    let last = ends_turn(&entry.event);
                    let kind = entry.event.kind.clone();
                    let text = entry.event.text.clone();
                    let id = provider();
                    send_event(
                        &binding.cx,
                        Spooled {
                            run: EventNotice {
                                session_id: &binding.key,
                                provider_id: id.as_deref(),
                                event: Some(&entry.event),
                            },
                            seq: entry.seq,
                            replay: entry.seq <= replay_until && after < replay_until,
                        },
                    );
                    if last && entry.seq > replay_until {
                        match kind.as_str() {
                            "completed" => answer(&binding, |responder| {
                                responder.respond(PromptResponse::new(StopReason::EndTurn))
                            }),
                            CANCELLED_EVENT | "blocked" => answer(&binding, |responder| {
                                responder.respond(PromptResponse::new(StopReason::Cancelled))
                            }),
                            _ => answer(&binding, |responder| {
                                responder.respond_with_error(
                                    Error::internal_error().data(text.clone().unwrap_or_default()),
                                )
                            }),
                        }
                    }
                }
            }
        })
        .ok();
}

fn send_event(cx: &ConnectionTo<Client>, params: impl Serialize) {
    if let Ok(message) = UntypedMessage::new(EVENT_NOTIFICATION, params) {
        let _ = cx.send_notification(message);
    }
}
