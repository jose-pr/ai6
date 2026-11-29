//! Starts and resumes the Runs this Station supervises itself over ACP: each handler is
//! served by an in-process [`AcpFacade`], and the Station holds the [`AcpRun`] that drives
//! it, so every Run, local or remote, is controlled through one protocol.

use std::sync::{Arc, Mutex};

use guatiao::Status;
use guatiao::library::{Object, ProviderError};

use crate::directorates::q::terminal::AgentTerminal;
use crate::directorates::section_00::acp::{
    AcpFacade, AcpOptions, AcpRun, Elicitor, LAUNCH_META_KEY, LaunchMeta, PermissionDecider,
    ResumeMeta, ToolGate, UNBOUNDED_MS, duplex,
};
use crate::directorates::section_00::agent::{AgentHandler, AgentResume, AgentStart};
use coqui_acp_provider::AgentSession;

/// A façade over `handler` whose operation spawns through `terminal`, once, holding its messages for `gate`.
fn facade(
    handler: Box<dyn AgentHandler>,
    terminal: Object<dyn AgentTerminal>,
    gate: Option<Arc<dyn ToolGate>>,
) -> AcpFacade {
    let slot = Mutex::new(Some(terminal));
    let facade = AcpFacade::new(
        Arc::from(handler),
        Arc::new(move || {
            slot.lock()
                .ok()
                .and_then(|mut slot| slot.take())
                .ok_or_else(|| {
                    ProviderError::new(
                        Status::GUATIAO_ERR_INTERNAL,
                        "the terminal was already used",
                    )
                })
        }),
    );
    match gate {
        Some(gate) => facade.with_gate(gate),
        None => facade,
    }
}

/// What the Station waits for: a handler's start, resume and close have never had a limit
/// here, and the façade answers at once.
fn options(cwd: String, restricted: bool) -> AcpOptions {
    AcpOptions {
        cwd,
        restricted,
        request_timeout_ms: UNBOUNDED_MS,
        start_timeout_ms: UNBOUNDED_MS,
        close_grace_ms: UNBOUNDED_MS,
        ..AcpOptions::default()
    }
}

/// Starts `request` on `handler` and answers the Run driving it.
pub(crate) fn start(
    handler: Box<dyn AgentHandler>,
    terminal: Object<dyn AgentTerminal>,
    request: AgentStart,
) -> Result<Object<dyn AgentSession>, ProviderError> {
    start_deciding(handler, terminal, request, None)
}

/// [`start`], with `decider` answering the agent's permission requests when one is given.
pub(crate) fn start_deciding(
    handler: Box<dyn AgentHandler>,
    terminal: Object<dyn AgentTerminal>,
    request: AgentStart,
    decider: Option<Arc<dyn PermissionDecider>>,
) -> Result<Object<dyn AgentSession>, ProviderError> {
    start_gated(handler, terminal, request, decider, None)
}

/// [`start_deciding`], holding the first message until `gate` says the harness's own tools are taken over.
pub(crate) fn start_gated(
    handler: Box<dyn AgentHandler>,
    terminal: Object<dyn AgentTerminal>,
    request: AgentStart,
    decider: Option<Arc<dyn PermissionDecider>>,
    gate: Option<Arc<dyn ToolGate>>,
) -> Result<Object<dyn AgentSession>, ProviderError> {
    start_with(handler, terminal, request, decider, gate, None)
}

/// [`start_gated`], additionally declaring ACP `elicitation.form` when `elicitor` is set.
#[allow(dead_code)]
pub(crate) fn start_with(
    handler: Box<dyn AgentHandler>,
    terminal: Object<dyn AgentTerminal>,
    request: AgentStart,
    decider: Option<Arc<dyn PermissionDecider>>,
    gate: Option<Arc<dyn ToolGate>>,
    elicitor: Option<Arc<dyn Elicitor>>,
) -> Result<Object<dyn AgentSession>, ProviderError> {
    let facade = facade(handler, terminal, gate);
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    let mut options = options(
        request.working_directory.clone(),
        request.answer_only || request.assistant.is_some(),
    );
    if let Some(decider) = decider {
        options.decider = decider;
    }
    options.elicitor = elicitor;
    options.prompt = Some(request.prompt.clone());
    options.meta.insert(
        LAUNCH_META_KEY.to_owned(),
        LaunchMeta::from_start(&request).to_value(),
    );
    AcpRun::connect(client_end, options, None).map(AcpRun::into_handle)
}

/// Resumes `request` on `handler` and answers the Run driving it.
pub(crate) fn resume(
    handler: Box<dyn AgentHandler>,
    terminal: Object<dyn AgentTerminal>,
    request: AgentResume,
) -> Result<Object<dyn AgentSession>, ProviderError> {
    resume_deciding(handler, terminal, request, None)
}

/// [`resume`], with `decider` answering the agent's permission requests when one is given.
pub(crate) fn resume_deciding(
    handler: Box<dyn AgentHandler>,
    terminal: Object<dyn AgentTerminal>,
    request: AgentResume,
    decider: Option<Arc<dyn PermissionDecider>>,
) -> Result<Object<dyn AgentSession>, ProviderError> {
    resume_gated(handler, terminal, request, decider, None)
}

/// [`resume_deciding`], holding the resume's message until `gate` says the harness's own tools are taken over.
pub(crate) fn resume_gated(
    handler: Box<dyn AgentHandler>,
    terminal: Object<dyn AgentTerminal>,
    request: AgentResume,
    decider: Option<Arc<dyn PermissionDecider>>,
    gate: Option<Arc<dyn ToolGate>>,
) -> Result<Object<dyn AgentSession>, ProviderError> {
    let facade = facade(handler, terminal, gate);
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    let mut options = options(
        request.working_directory.clone(),
        request.answer_only || request.assistant.is_some(),
    );
    if let Some(decider) = decider {
        options.decider = decider;
    }
    options.resume = Some(request.run_id.to_string());
    options.meta.insert(
        LAUNCH_META_KEY.to_owned(),
        ResumeMeta::from_resume(&request).to_value(),
    );
    AcpRun::connect(client_end, options, None).map(AcpRun::into_handle)
}

/// Operator typing for a Run whose harness speaks JSON on plain pipes: raw terminal bytes
/// would corrupt its stream, so typed text becomes messages instead, one per line, and
/// Ctrl-C interrupts. Anything else a terminal sends (escape sequences, other control bytes)
/// is refused with a reason.
#[cfg(feature = "publisher")]
pub(crate) struct MessageInput {
    run: Arc<Mutex<Object<dyn AgentSession>>>,
    line: Mutex<Vec<u8>>,
    /// Runs before an interrupt reaches the harness, which may answer it at once.
    before_interrupt: Box<dyn Fn() + Send + Sync>,
}

#[cfg(feature = "publisher")]
impl MessageInput {
    pub(crate) fn new(
        run: Arc<Mutex<Object<dyn AgentSession>>>,
        before_interrupt: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            run,
            line: Mutex::new(Vec::new()),
            before_interrupt,
        }
    }
}

#[cfg(feature = "publisher")]
impl crate::directorates::q::terminal::TerminalInputTarget for MessageInput {
    fn write(&self, data: &[u8]) -> Result<(), &'static str> {
        const FAILED: &str = "terminal input failed";
        let mut line = self.line.lock().map_err(|_| FAILED)?;
        for &byte in data {
            match byte {
                b'\r' | b'\n' => {
                    if line.is_empty() {
                        continue;
                    }
                    let text = String::from_utf8(std::mem::take(&mut *line))
                        .map_err(|_| "this Run takes typed text, not raw bytes")?;
                    self.run
                        .lock()
                        .map_err(|_| FAILED)?
                        .send_message(coqui_acp_provider::AgentMessage { text })
                        .map_err(|_| FAILED)?;
                }
                0x03 => {
                    line.clear();
                    (self.before_interrupt)();
                    self.run
                        .lock()
                        .map_err(|_| FAILED)?
                        .interrupt()
                        .map_err(|_| FAILED)?;
                }
                0x08 | 0x7f => while line.pop().is_some_and(|last| (0x80..0xc0).contains(&last)) {},
                b'\t' | 0x20..=0x7e | 0x80..=0xff => line.push(byte),
                _ => {
                    line.clear();
                    return Err(
                        "this Run takes typed text messages; raw terminal input is not accepted",
                    );
                }
            }
        }
        Ok(())
    }

    fn resize(&self, _rows: i64, _cols: i64) -> Result<(), &'static str> {
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! A fake external ACP agent for Station tests: it asks leave to run one shell command and
    //! reports what it was answered.

    use std::sync::{Arc, Mutex};

    use agent_client_protocol::{
        Agent, Channel, Client, ConnectionTo, Responder, UntypedMessage, on_receive_request,
    };
    use serde_json::{Value, json};

    /// The client end of a connection to an agent that, on its first prompt, asks leave to run
    /// `command` and ends its turn; the answer it got is left in `outcome`.
    pub(crate) fn command_agent(
        command: &'static str,
        outcome: Arc<Mutex<Option<Value>>>,
    ) -> Channel {
        let (agent_end, client_end) = crate::directorates::section_00::acp::duplex();
        std::thread::spawn(move || {
            let _ = futures::executor::block_on(
                Agent
                    .builder()
                    .on_receive_request(
                        async move |message: UntypedMessage,
                                    responder: Responder<Value>,
                                    cx: ConnectionTo<Client>| {
                            let outcome = outcome.clone();
                            match message.method() {
                                "initialize" => responder.respond(
                                    json!({"protocolVersion": 1, "agentCapabilities": {}}),
                                ),
                                "session/new" => responder.respond(json!({"sessionId": "ext-1"})),
                                "session/prompt" => {
                                    std::thread::spawn(move || {
                                        let asked = UntypedMessage::new(
                                            "session/request_permission",
                                            json!({
                                                "sessionId": "ext-1",
                                                "toolCall": {
                                                    "toolCallId": "t1",
                                                    "title": "Run a command",
                                                    "kind": "execute",
                                                    "status": "pending",
                                                    "rawInput": {"command": command},
                                                },
                                                "options": [
                                                    {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                                                    {"optionId": "no", "name": "Reject", "kind": "reject_once"},
                                                ],
                                            }),
                                        )
                                        .expect("a well-formed request");
                                        let answer = futures::executor::block_on(
                                            cx.send_request(asked).block_task(),
                                        );
                                        *outcome.lock().unwrap() = answer.ok();
                                        let _ = responder.respond(json!({"stopReason": "end_turn"}));
                                    });
                                    Ok(())
                                }
                                _ => responder
                                    .respond_with_error(agent_client_protocol::Error::method_not_found()),
                            }
                        },
                        on_receive_request!(),
                    )
                    .connect_to(agent_end),
            );
        });
        client_end
    }
}

#[cfg(all(test, feature = "publisher"))]
mod tests {
    use super::*;
    use crate::directorates::q::terminal::TerminalInputTarget;
    use coqui_acp_provider::{AgentEvent, AgentMessage};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Recorder {
        messages: Mutex<Vec<String>>,
        interrupts: AtomicUsize,
    }

    struct Recording(Arc<Recorder>);

    impl AgentSession for Recording {
        fn session_id(&self) -> Result<Option<String>, ProviderError> {
            Ok(None)
        }

        fn send_message(&self, message: AgentMessage) -> Result<(), ProviderError> {
            self.0.messages.lock().unwrap().push(message.text);
            Ok(())
        }

        fn next_event(&self, _timeout_ms: i64) -> Result<Option<AgentEvent>, ProviderError> {
            Ok(None)
        }

        fn interrupt(&self) -> Result<(), ProviderError> {
            self.0.interrupts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn close(&self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    #[test]
    fn operator_typing_for_a_json_harness_becomes_messages_and_never_raw_bytes() {
        let recorder = Arc::new(Recorder::default());
        let run: Object<dyn AgentSession> = Recording(recorder.clone()).into_object();
        let held = Arc::new(AtomicUsize::new(0));
        let input = MessageInput::new(Arc::new(Mutex::new(run)), {
            let held = held.clone();
            Box::new(move || {
                held.fetch_add(1, Ordering::SeqCst);
            })
        });
        // Typed in pieces, with a correction, then Enter.
        input.write(b"hel").unwrap();
        input.write(b"lo!\x7f world\r").unwrap();
        input.write("caf\u{e9}\n".as_bytes()).unwrap();
        assert_eq!(
            *recorder.messages.lock().unwrap(),
            vec!["hello world".to_owned(), "caf\u{e9}".to_owned()]
        );
        // Enter on an empty line sends nothing; Ctrl-C interrupts.
        input.write(b"\r\r").unwrap();
        input.write(b"\x03").unwrap();
        assert_eq!(recorder.messages.lock().unwrap().len(), 2);
        assert_eq!(recorder.interrupts.load(Ordering::SeqCst), 1);
        assert_eq!(held.load(Ordering::SeqCst), 1, "the Mission is held first");
        // An escape sequence (an arrow key) or another control byte is refused, and what was
        // typed before it is dropped, not sent.
        input.write(b"half").unwrap();
        let error = input.write(b"\x1b[A").unwrap_err();
        assert!(error.contains("typed text"), "{error}");
        input.write(b"\r").unwrap();
        assert_eq!(recorder.messages.lock().unwrap().len(), 2);
        assert!(input.resize(24, 80).is_ok());
    }
}

#[cfg(test)]
mod elicitation_tests {
    use super::*;
    use crate::directorates::section_00::acp::{Elicitation, ElicitationAnswer, Elicitor};

    struct FixedElicitor;

    impl Elicitor for FixedElicitor {
        fn elicit(&self, request: &Elicitation) -> ElicitationAnswer {
            let mut answer = serde_json::Map::new();
            answer.insert(
                "env".to_owned(),
                serde_json::Value::String(
                    request
                        .fields
                        .first()
                        .map(|_| "staging".to_owned())
                        .unwrap_or_default(),
                ),
            );
            answer.insert("count".to_owned(), serde_json::json!(3));
            ElicitationAnswer::Accept(answer)
        }
    }

    #[test]
    fn facade_elicits_in_form_mode_only_when_the_client_declares_it() {
        use crate::directorates::section_00::agent::AgentHandler;
        use agent_client_protocol::{
            Agent, Client, ConnectTo, ConnectionTo, Responder, UntypedMessage, on_receive_request,
        };

        struct StubHandler;
        impl AgentHandler for StubHandler {
            fn provider_id(&self) -> &'static str {
                "stub"
            }
            fn start(
                &self,
                _request: AgentStart,
                _terminal: Object<dyn AgentTerminal>,
            ) -> Result<Object<dyn AgentSession>, ProviderError> {
                Err(ProviderError::new(Status::GUATIAO_ERR_INTERNAL, "unused"))
            }
            fn resume(
                &self,
                _request: AgentResume,
                _terminal: Object<dyn AgentTerminal>,
            ) -> Result<Object<dyn AgentSession>, ProviderError> {
                Err(ProviderError::new(Status::GUATIAO_ERR_INTERNAL, "unused"))
            }
        }

        // Without clientCapabilities.elicitation.form, elicit_form returns None.
        let (agent_end, client_end) = duplex();
        let facade = AcpFacade::new(
            Arc::new(StubHandler),
            Arc::new(|| {
                Err(ProviderError::new(
                    Status::GUATIAO_ERR_INTERNAL,
                    "no terminal",
                ))
            }),
        );
        facade.serve(agent_end);
        let run = AcpRun::connect(client_end, AcpOptions::default(), None).unwrap();
        let id = run.session_id().unwrap().unwrap();
        assert!(
            facade
                .elicit_form(
                    &id,
                    "pick",
                    serde_json::json!({"type": "object", "properties": {}})
                )
                .is_none()
        );
        drop(run);

        // With an elicitor set, AcpRun declares elicitation.form and answers elicitation/create.
        let (agent_end, client_end) = duplex();
        let answer_slot = Arc::new(Mutex::new(None));
        let answer_out = answer_slot.clone();
        std::thread::spawn(move || {
            let _ = futures::executor::block_on(
                Agent
                    .builder()
                    .on_receive_request(
                        async move |message: UntypedMessage,
                                    responder: Responder<serde_json::Value>,
                                    cx: ConnectionTo<Client>| {
                            let answer_out = answer_out.clone();
                            match message.method() {
                                "initialize" => {
                                    assert!(
                                        message
                                            .params()
                                            .pointer("/clientCapabilities/elicitation/form")
                                            .is_some_and(serde_json::Value::is_object),
                                        "{:?}",
                                        message.params()
                                    );
                                    responder.respond(serde_json::json!({
                                        "protocolVersion": 1,
                                        "agentCapabilities": {}
                                    }))
                                }
                                "session/new" => responder.respond(serde_json::json!({"sessionId": "s1"})),
                                "session/prompt" => {
                                    std::thread::spawn(move || {
                                        let asked = UntypedMessage::new(
                                            "elicitation/create",
                                            serde_json::json!({
                                                "sessionId": "s1",
                                                "mode": "form",
                                                "message": "Deploy target?",
                                                "requestedSchema": {
                                                    "type": "object",
                                                    "properties": {
                                                        "env": { "type": "string", "enum": ["staging", "prod"] },
                                                        "count": { "type": "integer", "minimum": 1 }
                                                    },
                                                    "required": ["env", "count"]
                                                }
                                            }),
                                        )
                                        .unwrap();
                                        let reply = futures::executor::block_on(
                                            cx.send_request(asked).block_task(),
                                        );
                                        *answer_out.lock().unwrap() = reply.ok();
                                        let _ = responder.respond(serde_json::json!({"stopReason": "end_turn"}));
                                    });
                                    Ok(())
                                }
                                _ => responder
                                    .respond_with_error(agent_client_protocol::Error::method_not_found()),
                            }
                        },
                        on_receive_request!(),
                    )
                    .connect_to(agent_end),
            );
        });
        let opts = AcpOptions {
            prompt: Some("go".to_owned()),
            elicitor: Some(Arc::new(FixedElicitor)),
            ..AcpOptions::default()
        };
        let run = AcpRun::connect(client_end, opts, None).unwrap();
        let mut got = None;
        for _ in 0..40 {
            let _ = run.next_event(50);
            if let Some(ans) = answer_slot.lock().unwrap().clone() {
                got = Some(ans);
                break;
            }
        }
        let got = got.expect("elicitation/create answer");
        assert_eq!(got["action"], "accept");
        assert_eq!(got["content"]["env"], "staging");
        assert_eq!(got["content"]["count"], 3);
    }
}
