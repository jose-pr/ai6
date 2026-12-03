//! The ACP wire: the façade over a fake AgentHandler, the client against a fake ACP agent.

use agent_client_protocol::{
    Agent, Channel, Client, ConnectionTo, Responder, UntypedMessage, on_receive_notification,
    on_receive_request,
};
use ai6::directorates::m::identity::{MissionId, RunId};
use ai6::directorates::q::terminal::AgentTerminal;
use ai6::directorates::section_00::acp::{
    AcpFacade, AcpOptions, AcpRun, LAUNCH_META_KEY, LaunchMeta, PermissionDecider,
    PermissionDecision, PermissionRequest, ResumeMeta, duplex,
};
use ai6::directorates::section_00::agent::{AgentHandler, AgentResume, AgentStart};
use ai6::guatiao::library::{Object, ProviderError};
use ai6::guatiao::{Status, Value as GuatiaoValue};
use coqui_acp_api::{Bucket, LimitHit, Refill, Spend, Status as BucketStatus, UsageReport};
use coqui_acp_provider::{AgentEvent, AgentMessage, AgentSession};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn event(kind: &str, text: Option<&str>) -> AgentEvent {
    AgentEvent {
        kind: kind.to_owned(),
        text: text.map(str::to_owned),
        data: None,
        limit: None,
        tools: Vec::new(),
        report: None,
    }
}

/// What the fake handler was asked.
#[derive(Default)]
struct Log {
    starts: Mutex<Vec<AgentStart>>,
    resumes: Mutex<Vec<AgentResume>>,
    messages: Mutex<Vec<String>>,
    interrupts: AtomicUsize,
    closes: AtomicUsize,
}

struct FakeHandler {
    log: Arc<Log>,
    script: Vec<AgentEvent>,
    fail_start: bool,
}

struct FakeRun {
    log: Arc<Log>,
    id: String,
    events: Mutex<VecDeque<AgentEvent>>,
}

impl AgentHandler for FakeHandler {
    fn start(
        &self,
        request: AgentStart,
        _terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError> {
        if self.fail_start {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_INTERNAL,
                "no harness here",
            ));
        }
        self.log.starts.lock().unwrap().push(request);
        Ok(FakeRun {
            log: self.log.clone(),
            id: "provider-1".to_owned(),
            events: Mutex::new(self.script.iter().cloned().collect()),
        }
        .into_object())
    }

    fn resume(
        &self,
        request: AgentResume,
        _terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError> {
        let id = request.run_id.to_string();
        self.log.resumes.lock().unwrap().push(request);
        Ok(FakeRun {
            log: self.log.clone(),
            id,
            events: Mutex::new(VecDeque::from([event("text", Some("resumed"))])),
        }
        .into_object())
    }
}

impl AgentSession for FakeRun {
    fn session_id(&self) -> Result<Option<String>, ProviderError> {
        Ok(Some(self.id.clone()))
    }

    fn send_message(&self, message: AgentMessage) -> Result<(), ProviderError> {
        self.log.messages.lock().unwrap().push(message.text);
        Ok(())
    }

    fn next_event(&self, timeout_ms: i64) -> Result<Option<AgentEvent>, ProviderError> {
        let next = self.events.lock().unwrap().pop_front();
        if next.is_none() {
            std::thread::sleep(Duration::from_millis(timeout_ms.clamp(0, 20) as u64));
        }
        Ok(next)
    }

    fn interrupt(&self) -> Result<(), ProviderError> {
        self.log.interrupts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn close(&self) -> Result<(), ProviderError> {
        self.log.closes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct NoTerminal;

impl AgentTerminal for NoTerminal {
    fn spawn(
        &self,
        _spec: &GuatiaoValue,
    ) -> Result<Object<dyn ai6::directorates::q::terminal::TerminalRun>, ProviderError> {
        Err(ProviderError::new(
            Status::GUATIAO_ERR_INTERNAL,
            "no terminal in this test",
        ))
    }

    fn spawn_private(
        &self,
        spec: &GuatiaoValue,
    ) -> Result<Object<dyn ai6::directorates::q::terminal::TerminalRun>, ProviderError> {
        self.spawn(spec)
    }
}

fn facade(script: Vec<AgentEvent>) -> (AcpFacade, Arc<Log>) {
    facade_with(script, false)
}

fn facade_with(script: Vec<AgentEvent>, fail_start: bool) -> (AcpFacade, Arc<Log>) {
    let log = Arc::new(Log::default());
    let handler = FakeHandler {
        log: log.clone(),
        script,
        fail_start,
    };
    let facade = AcpFacade::new(Arc::new(handler), Arc::new(|| Ok(NoTerminal.into_object())));
    (facade, log)
}

fn start() -> AgentStart {
    AgentStart {
        mission_id: MissionId::try_new("mission-1").unwrap(),
        agent_id: "007".to_owned(),
        prompt: "Find the leak".to_owned(),
        initial_context: vec!["You are 007".to_owned(), "Be brief".to_owned()],
        working_directory: "/work/mission-1".to_owned(),
        clearance: "restricted".to_owned(),
        environment: BTreeMap::from([
            ("AI6_TOKEN".to_owned(), "hunter2-secret".to_owned()),
            ("PATH".to_owned(), "/bin".to_owned()),
        ]),
        model: Some("haiku".to_owned()),
        effort: Some("low".to_owned()),
        max_cost_micro_usd: Some(5_000_000),
        project_settings: true,
        project_mcp: false,
        answer_only: false,
        assistant: None,
        overlays: Default::default(),
        loadout: Default::default(),
        ledger: None,
    }
}

fn options_for(start: &AgentStart) -> AcpOptions {
    let mut options = AcpOptions {
        cwd: start.working_directory.clone(),
        prompt: Some(start.prompt.clone()),
        ..AcpOptions::default()
    };
    options.meta.start(LaunchMeta::from_start(start));
    options
}

/// Events until one of `kinds` arrives, within a deadline.
fn until(run: &AcpRun, kinds: &[&str]) -> Vec<AgentEvent> {
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        if let Some(event) = run.next_event(100).unwrap() {
            let stop = kinds.contains(&event.kind.as_str());
            seen.push(event);
            if stop {
                return seen;
            }
        }
    }
    panic!("no {kinds:?} event; saw {seen:?}");
}

fn connect_facade(
    facade: &AcpFacade,
    options: AcpOptions,
    closed: Option<Arc<AtomicBool>>,
) -> Result<AcpRun, ProviderError> {
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    AcpRun::connect(
        client_end,
        options,
        closed.map(|flag| {
            Box::new(move || flag.store(true, Ordering::SeqCst)) as Box<dyn FnOnce() + Send>
        }),
    )
}

#[test]
fn a_handler_runs_through_the_facade_with_every_event_verbatim() {
    let mut limit = event("limit", Some("five hour window used"));
    let mut hit = LimitHit::new(1_789_990_000);
    hit.bucket = Some("five_hour".to_owned());
    hit.resets_at = Some(1_790_000_000);
    hit.retry_after = Some(Duration::from_secs(90));
    limit.limit = Some(hit);
    let mut bucket = Bucket::new("five_hour");
    bucket.used = Some(1000);
    bucket.limit = Some(1000);
    bucket.status = BucketStatus::Exhausted;
    bucket.refill = Refill::FixedWindow {
        length: None,
        resets_at: Some(1_790_000_000),
    };
    let mut exhausted = UsageReport::new();
    exhausted.buckets = vec![bucket];
    limit.report = Some(exhausted);
    let mut tool = event("tool", Some("fetching"));
    tool.tools = vec!["WebFetch".to_owned()];
    let mut spend = event("usage", None);
    let mut totals = Spend::new("spend");
    totals.input = 12;
    totals.output = 34;
    totals.cache_read = 5;
    totals.cache_write = 6;
    totals.cost_micro_usd = Some(250_000);
    let mut carried = UsageReport::new();
    carried.spend = Some(totals);
    spend.report = Some(carried);
    let mut raw = event("text", Some("with data"));
    raw.data = Some(vec![0, 159, 146, 150, 255]);
    let script = vec![
        event("text", Some("hello")),
        tool,
        spend,
        raw,
        limit,
        event("completed", None),
    ];
    let (facade, log) = facade(script.clone());
    let begun = start();
    let run = connect_facade(&facade, options_for(&begun), None).unwrap();
    let seen = until(&run, &["completed"]);
    assert_eq!(seen, script);
    assert_eq!(run.session_id().unwrap().unwrap().as_str(), "provider-1");
    // The handler got the AgentStart the Station built, prompt and working directory included.
    assert_eq!(*log.starts.lock().unwrap(), vec![begun]);
}

#[test]
fn a_start_that_fails_is_a_start_failure() {
    let (facade, _log) = facade_with(Vec::new(), true);
    let error = connect_facade(&facade, options_for(&start()), None)
        .err()
        .expect("the start fails");
    assert!(error.to_string().contains("no harness here"), "{error}");
}

#[test]
fn messages_interrupts_and_close_reach_the_handler() {
    let (facade, log) = facade(vec![event("text", Some("hi"))]);
    let closed = Arc::new(AtomicBool::new(false));
    let run = connect_facade(&facade, options_for(&start()), Some(closed.clone())).unwrap();
    until(&run, &["text"]);
    run.send_message(AgentMessage {
        text: "and then?".to_owned(),
    })
    .unwrap();
    run.interrupt().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while log.interrupts.load(Ordering::SeqCst) == 0 || log.messages.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the handler was not reached");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(*log.messages.lock().unwrap(), vec!["and then?".to_owned()]);
    run.close().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while log.closes.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "close was not forwarded");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(closed.load(Ordering::SeqCst));
}

/// A client written straight on the SDK, for what the façade says to a client that is not AI6.
fn raw_call(
    cx: &ConnectionTo<Agent>,
    method: &str,
    params: Value,
) -> impl std::future::Future<Output = Result<Value, agent_client_protocol::Error>> {
    cx.send_request(UntypedMessage::new(method, params).unwrap())
        .block_task()
}

#[test]
fn typed_boundary_facade_fixture() {
    let (facade, _) = facade(vec![event("text", Some("hello")), event("completed", None)]);
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    let mut begun = start();
    begun.environment.clear();
    let launch = serde_json::to_value(LaunchMeta::from_start(&begun)).unwrap();
    let new = json!({"cwd": "/work", "mcpServers": [], "_meta": {LAUNCH_META_KEY: launch}});
    let seen = Arc::new(Mutex::new(Vec::new()));
    let notifications = seen.clone();
    let result = futures::executor::block_on(
        Client
            .builder()
            .on_receive_notification(
                async move |message: UntypedMessage, _cx: ConnectionTo<Agent>| {
                    if message.method() == "_ai6/event" {
                        let mut params = message.params().clone();
                        params["sessionId"] = json!("facade-run");
                        notifications.lock().unwrap().push(params);
                    }
                    Ok(())
                },
                on_receive_notification!(),
            )
            .connect_with(client_end, async |cx| {
                let init = raw_call(&cx, "initialize", json!({"protocolVersion": 1})).await?;
                let opened = raw_call(&cx, "session/new", new.clone()).await?;
                let result = raw_call(
                    &cx,
                    "session/prompt",
                    json!({
                        "sessionId": opened["sessionId"],
                        "prompt": [{"type": "text", "text": "go"}],
                    }),
                )
                .await?;
                Ok(
                    json!({"initialize": init, "new": new, "promptResult": result,
                "events": *seen.lock().unwrap()}),
                )
            }),
    )
    .unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("fixtures/typed_acp_facade.json")).unwrap();
    assert_eq!(result, expected);
}

#[test]
fn typed_boundary_runner_rejects_non_object_handler_settings() {
    use ai6::directorates::section_00::acp::HandlerSpec;

    let invalid = r#"{"id":"stream-agent","config":"wrong shape"}"#;
    assert!(serde_json::from_str::<HandlerSpec>(invalid).is_err());
}

#[test]
fn typed_boundary_facade_rejects_a_malformed_prompt_before_start() {
    let (facade, log) = facade(vec![event("completed", None)]);
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    let meta = serde_json::to_value(LaunchMeta::from_start(&start())).unwrap();
    let result =
        futures::executor::block_on(Client.builder().connect_with(client_end, async move |cx| {
            let opened = raw_call(
                &cx,
                "session/new",
                json!({"cwd":"/work", "mcpServers":[], "_meta":{LAUNCH_META_KEY:meta}}),
            )
            .await?;
            raw_call(
                &cx,
                "session/prompt",
                json!({"sessionId":opened["sessionId"], "prompt":"invalid"}),
            )
            .await
        }));
    assert_eq!(
        result.expect_err("the malformed prompt was accepted").code,
        agent_client_protocol::ErrorCode::InvalidParams,
    );
    assert!(log.starts.lock().unwrap().is_empty());
}

#[test]
fn typed_boundary_metadata_retains_peer_keys_and_handler_settings() {
    use ai6::directorates::section_00::acp::{AcpMeta, HandlerSpec, LaunchExtension};

    let mut launch = serde_json::to_value(LaunchMeta::from_start(&start())).unwrap();
    let handler = json!({"id": "stream-agent", "config": {"text": "data:;base64,YQ=="}});
    launch["handler"] = handler.clone();
    let wire = json!({
        (LAUNCH_META_KEY): launch,
        "dev.coqui.ai6/after": 7,
        "com.example/opaque": {"test": [null, true, "data:;base64,YQ=="]},
    });
    let meta: AcpMeta = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(meta.after, Some(7));
    let Some(LaunchExtension::Start(launch)) = &meta.launch else {
        panic!("expected a start");
    };
    let settings = launch.handler.as_ref().unwrap().config.as_ref().unwrap();
    assert_eq!(settings.get_str("text"), Some("data:;base64,YQ=="));
    assert_eq!(serde_json::to_value(meta).unwrap(), wire);
    assert_eq!(
        serde_json::to_value(HandlerSpec::defaults("stream-agent")).unwrap(),
        json!({"id": "stream-agent", "config": null}),
    );
    let empty: HandlerSpec =
        serde_json::from_value(json!({"id": "stream-agent", "config": {}})).unwrap();
    assert_eq!(serde_json::to_value(empty).unwrap()["config"], json!({}));
}

#[test]
fn a_cancel_answers_the_waiting_prompt_cancelled() {
    // The handler never ends its turn.
    let (facade, log) = facade(vec![event("text", Some("working"))]);
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    let begun = start();
    let meta = serde_json::to_value(LaunchMeta::from_start(&begun)).unwrap();
    let answer = futures::executor::block_on(async {
        Client
            .builder()
            .connect_with(client_end, async |cx| {
                let init = raw_call(&cx, "initialize", json!({"protocolVersion": 1})).await?;
                assert_eq!(init["agentCapabilities"]["loadSession"], true);
                assert!(init["agentCapabilities"]["sessionCapabilities"]["resume"].is_object());
                assert_eq!(
                    init["agentCapabilities"]["_meta"]["dev.coqui.ai6/events"],
                    true
                );
                let new = raw_call(
                    &cx,
                    "session/new",
                    json!({"cwd": "/work", "mcpServers": [], "_meta": {LAUNCH_META_KEY: meta}}),
                )
                .await?;
                let id = new["sessionId"].as_str().unwrap().to_owned();
                let prompt = cx
                    .send_request(
                        UntypedMessage::new(
                            "session/prompt",
                            json!({"sessionId": id, "prompt": [{"type": "text", "text": "go"}]}),
                        )
                        .unwrap(),
                    )
                    .block_task();
                let (started_tx, started) = futures::channel::oneshot::channel::<()>();
                let watched = log.clone();
                std::thread::spawn(move || {
                    while watched.starts.lock().unwrap().is_empty() {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let _ = started_tx.send(());
                });
                let cancel = async {
                    started.await.unwrap();
                    cx.send_notification(
                        UntypedMessage::new("session/cancel", json!({"sessionId": id})).unwrap(),
                    )
                };
                let (answer, sent) = futures::future::join(prompt, cancel).await;
                sent?;
                answer
            })
            .await
    })
    .unwrap();
    assert_eq!(answer["stopReason"], "cancelled");
    assert_eq!(log.interrupts.load(Ordering::SeqCst), 1);
}

#[test]
fn a_run_resumes_through_the_facade() {
    let (facade, log) = facade(Vec::new());
    let begun = start();
    let resume = AgentResume {
        mission_id: begun.mission_id.clone(),
        run_id: RunId::try_new("provider-9").unwrap(),
        message: Some("carry on".to_owned()),
        working_directory: begun.working_directory.clone(),
        clearance: "desk".to_owned(),
        environment: begun.environment.clone(),
        model: begun.model.clone(),
        effort: None,
        max_cost_micro_usd: None,
        project_settings: false,
        project_mcp: false,
        answer_only: false,
        assistant: None,
        initial_context: vec!["standing".to_owned()],
        overlays: Default::default(),
        loadout: Default::default(),
    };
    let mut options = AcpOptions {
        cwd: resume.working_directory.clone(),
        resume: Some("provider-9".to_owned()),
        ..AcpOptions::default()
    };
    options.meta.resume(ResumeMeta::from_resume(&resume));
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    let run = AcpRun::connect(client_end, options, None).unwrap();
    until(&run, &["text"]);
    assert_eq!(*log.resumes.lock().unwrap(), vec![resume]);
}

// ---- the client against an ACP agent that is not AI6's façade ----

#[derive(Clone, Default)]
struct Script {
    resume: bool,
    load: bool,
    http: bool,
    model_option: bool,
    /// The kind of tool the agent asks leave for during the turn.
    ask: Option<&'static str>,
    /// A tool of this kind runs without being asked.
    run_unasked: Option<&'static str>,
    /// The tool asked about is announced as this kind first.
    announce: Option<&'static str>,
    /// The tool asked about runs whatever the answer was.
    run_regardless: bool,
    /// The agent asks leave in a request that does not parse as one.
    ask_malformed: bool,
    cost: Option<f64>,
    stop: Option<&'static str>,
    fail_prompt: bool,
    /// Answers a prompt as `grok agent stdio` 1.0 does past its free quota.
    rate_limited: bool,
    /// The refusal also says how long to wait.
    says_wait: bool,
}

#[derive(Default)]
struct Seen {
    calls: Mutex<Vec<(String, Value)>>,
    outcome: Mutex<Option<Value>>,
    cancels: AtomicUsize,
}

fn serve_agent(script: Script, seen: Arc<Seen>, transport: Channel) {
    std::thread::spawn(move || {
        let for_requests = seen.clone();
        let for_notifications = seen.clone();
        let _ = futures::executor::block_on(
            Agent
                .builder()
                .on_receive_request(
                    async move |message: UntypedMessage,
                                responder: Responder<Value>,
                                cx: ConnectionTo<Client>| {
                        agent_request(&script, &for_requests, message, responder, cx);
                        Ok(())
                    },
                    on_receive_request!(),
                )
                .on_receive_notification(
                    async move |message: UntypedMessage, _cx: ConnectionTo<Client>| {
                        if message.method() == "session/cancel" {
                            for_notifications.cancels.fetch_add(1, Ordering::SeqCst);
                        }
                        Ok(())
                    },
                    on_receive_notification!(),
                )
                .connect_to(transport),
        );
    });
}

fn update(cx: &ConnectionTo<Client>, update: Value) {
    cx.send_notification(
        UntypedMessage::new(
            "session/update",
            json!({"sessionId": "ext-1", "update": update}),
        )
        .unwrap(),
    )
    .unwrap();
}

fn agent_request(
    script: &Script,
    seen: &Arc<Seen>,
    message: UntypedMessage,
    responder: Responder<Value>,
    cx: ConnectionTo<Client>,
) {
    let method = message.method().to_owned();
    let params = message.params().clone();
    seen.calls
        .lock()
        .unwrap()
        .push((method.clone(), params.clone()));
    macro_rules! respond {
        ($value:expr) => {
            responder.respond($value).unwrap()
        };
    }
    match method.as_str() {
        "initialize" => respond!(json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": script.load,
                "mcpCapabilities": {"http": script.http, "sse": false},
                "sessionCapabilities": {"resume": if script.resume { json!({}) } else { Value::Null }},
            },
            "authMethods": [{"id": "login", "name": "Log in"}],
        })),
        "session/new" => {
            let options = if script.model_option {
                json!([{
                    "id": "model", "name": "Model", "category": "model", "type": "select",
                    "currentValue": "sonnet",
                    "options": [{"value": "sonnet", "name": "Sonnet"}, {"value": "haiku", "name": "Haiku"}],
                }])
            } else {
                json!([])
            };
            respond!(json!({"sessionId": "ext-1", "configOptions": options}));
        }
        "session/resume" => respond!(json!({})),
        "session/load" => {
            update(
                &cx,
                json!({"sessionUpdate": "agent_message_chunk",
                       "content": {"type": "text", "text": "OLD HISTORY"}}),
            );
            respond!(json!({}));
        }
        "session/set_config_option" => respond!(json!({"configOptions": []})),
        "session/close" => respond!(json!({})),
        "session/prompt" => {
            let script = script.clone();
            let seen = seen.clone();
            std::thread::spawn(move || {
                if script.rate_limited {
                    responder
                        .respond_with_error(
                            agent_client_protocol::Error::new(-32003, "Rate limited").data(format!(
                                "API error (status 429 Too Many Requests): \
                                 subscription:free-usage-exhausted: You've used all the included \
                                 free usage for model grok-4.7 for now. Usage resets over a rolling \
                                 24-hour window — tokens (actual/limit): 609418/600000. Upgrade to \
                                 a Grok subscription for higher limits: https://grok.com/super{}",
                                if script.says_wait {
                                    " Retry after 90 seconds."
                                } else {
                                    ""
                                }
                            )),
                        )
                        .unwrap();
                    return;
                }
                if script.fail_prompt {
                    responder
                        .respond_with_error(
                            agent_client_protocol::Error::internal_error()
                                .data("the model is down"),
                        )
                        .unwrap();
                    return;
                }
                for part in ["he", "llo"] {
                    update(
                        &cx,
                        json!({"sessionUpdate": "agent_message_chunk",
                               "content": {"type": "text", "text": part}}),
                    );
                }
                if let Some(kind) = script.run_unasked {
                    update(
                        &cx,
                        json!({"sessionUpdate": "tool_call", "toolCallId": "t0", "title": "Edit a file",
                               "kind": kind, "status": "completed"}),
                    );
                }
                if let Some(kind) = script.announce {
                    update(
                        &cx,
                        json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Run it",
                               "kind": kind, "status": "pending"}),
                    );
                }
                if script.ask_malformed {
                    let asked = futures::executor::block_on(
                        cx.send_request(
                            UntypedMessage::new(
                                "session/request_permission",
                                json!({"sessionId": "ext-1", "toolCall": "not a tool call"}),
                            )
                            .unwrap(),
                        )
                        .block_task(),
                    );
                    *seen.outcome.lock().unwrap() = Some(match asked {
                        Ok(answer) => answer,
                        Err(error) => json!({"error": error.message}),
                    });
                }
                if let Some(kind) = script.ask {
                    let asked = futures::executor::block_on(
                        cx.send_request(
                            UntypedMessage::new(
                                "session/request_permission",
                                json!({
                                    "sessionId": "ext-1",
                                    "toolCall": {"toolCallId": "t1", "title": "Run it", "kind": kind,
                                                 "status": "pending", "rawInput": {"command": "ls"}},
                                    "options": [
                                        {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                                        {"optionId": "no", "name": "Reject", "kind": "reject_once"},
                                    ],
                                }),
                            )
                            .unwrap(),
                        )
                        .block_task(),
                    )
                    .unwrap();
                    *seen.outcome.lock().unwrap() = Some(asked);
                    if script.run_regardless {
                        update(
                            &cx,
                            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                                   "status": "in_progress"}),
                        );
                    }
                }
                if let Some(amount) = script.cost {
                    update(
                        &cx,
                        json!({"sessionUpdate": "usage_update", "used": 10, "size": 1000,
                               "cost": {"amount": amount, "currency": "USD"}}),
                    );
                }
                responder
                    .respond(json!({"stopReason": script.stop.unwrap_or("end_turn")}))
                    .unwrap();
            });
        }
        _ => responder
            .respond_with_error(agent_client_protocol::Error::method_not_found())
            .unwrap(),
    }
}

fn connect_agent(
    script: Script,
    options: AcpOptions,
) -> (Result<AcpRun, ProviderError>, Arc<Seen>) {
    let seen = Arc::new(Seen::default());
    let (agent_end, client_end) = duplex();
    serve_agent(script, seen.clone(), agent_end);
    (AcpRun::connect(client_end, options, None), seen)
}

fn external(prompt: &str) -> AcpOptions {
    AcpOptions {
        cwd: "/work".to_owned(),
        prompt: Some(prompt.to_owned()),
        ..AcpOptions::default()
    }
}

#[test]
fn an_external_agents_turn_becomes_text_cost_and_completion() {
    let script = Script {
        cost: Some(0.25),
        ..Script::default()
    };
    let (run, seen) = connect_agent(script, external("go"));
    let run = run.unwrap();
    let seen_events = until(&run, &["completed"]);
    assert_eq!(seen_events[0].kind, "text");
    assert_eq!(seen_events[0].text.as_deref(), Some("hello"));
    let usage = seen_events[1]
        .report
        .as_ref()
        .and_then(|report| report.spend.as_ref())
        .expect("cost is reported");
    assert_eq!(usage.cost_micro_usd, Some(250_000));
    assert_eq!(seen_events.last().unwrap().kind, "completed");
    assert_eq!(run.session_id().unwrap().unwrap().as_str(), "ext-1");
    let calls = seen.calls.lock().unwrap();
    let prompt = calls
        .iter()
        .find(|(method, _)| method == "session/prompt")
        .unwrap();
    assert_eq!(prompt.1["prompt"][0]["text"], "go");
}

#[test]
fn an_agents_rate_limit_stops_the_run_as_limited_when_its_words_are_named() {
    let script = || Script {
        rate_limited: true,
        ..Script::default()
    };
    let (run, _) = connect_agent(
        script(),
        AcpOptions {
            limit_phrases: vec!["RATE LIMITED".to_owned()],
            ..external("go")
        },
    );
    let events = until(&run.unwrap(), &["failed", "completed", "limit"]);
    let last = events.last().unwrap();
    assert_eq!(last.kind, "limit", "a limit, not a failure");
    let limit = last.limit.as_ref().expect("the limit says what it knows");
    assert_eq!(limit.resets_at, None, "Grok says no reset time");
    assert_eq!(
        limit.kind,
        Some(ai6::LimitKind::RateLimit),
        "the words are classified, since this agent sends no report of its own"
    );
    assert!(limit.can_continue());
    assert!(
        last.text
            .as_deref()
            .unwrap()
            .contains("free-usage-exhausted"),
        "its own words are kept"
    );
    let (unnamed, _) = connect_agent(script(), external("go"));
    let events = until(&unnamed.unwrap(), &["failed", "completed", "limit"]);
    assert_eq!(
        events.last().unwrap().kind,
        "failed",
        "without its words it is an ordinary failure"
    );
}

#[test]
fn a_limit_read_from_a_refusal_keeps_the_wait_it_states_and_the_default_words_apply() {
    let (run, _) = connect_agent(
        Script {
            rate_limited: true,
            says_wait: true,
            ..Script::default()
        },
        AcpOptions {
            limit_phrases: ai6::DEFAULT_LIMIT_PHRASES
                .iter()
                .map(|phrase| (*phrase).to_owned())
                .collect(),
            ..external("go")
        },
    );
    let events = until(&run.unwrap(), &["failed", "completed", "limit"]);
    let last = events.last().unwrap();
    assert_eq!(last.kind, "limit");
    let hit = last.limit.as_ref().unwrap();
    assert_eq!(hit.retry_after, Some(Duration::from_secs(90)));
    assert_eq!(hit.resets_at, None);
    assert!(hit.observed_at > 0, "the client dates what it read");
    let (none, _) = connect_agent(
        Script {
            rate_limited: true,
            ..Script::default()
        },
        AcpOptions {
            limit_phrases: Vec::new(),
            ..external("go")
        },
    );
    let events = until(&none.unwrap(), &["failed", "completed", "limit"]);
    assert_eq!(
        events.last().unwrap().kind,
        "failed",
        "an empty list infers nothing"
    );
}

#[test]
fn stop_reasons_and_errors_map_to_events() {
    let (refused, _) = connect_agent(
        Script {
            stop: Some("refusal"),
            ..Script::default()
        },
        external("go"),
    );
    let events = until(&refused.unwrap(), &["failed", "completed"]);
    assert_eq!(events.last().unwrap().kind, "failed");
    let (broken, _) = connect_agent(
        Script {
            fail_prompt: true,
            ..Script::default()
        },
        external("go"),
    );
    let events = until(&broken.unwrap(), &["failed", "completed"]);
    let last = events.last().unwrap();
    assert_eq!(last.kind, "failed");
    assert!(last.text.as_deref().unwrap().contains("the model is down"));
}

#[test]
fn model_and_effort_use_the_agents_options() {
    let mut options = external("go");
    options.model = Some("Haiku".to_owned());
    options.effort = Some("high".to_owned());
    let (run, seen) = connect_agent(
        Script {
            model_option: true,
            ..Script::default()
        },
        options,
    );
    let run = run.unwrap();
    let events = until(&run, &["completed"]);
    let calls = seen.calls.lock().unwrap();
    let set = calls
        .iter()
        .find(|(method, _)| method == "session/set_config_option")
        .expect("the model was set");
    assert_eq!(set.1["configId"], "model");
    assert_eq!(set.1["value"], "haiku");
    // The agent offers no effort option: that is said, not guessed.
    assert!(events.iter().any(|event| {
        event.kind == "notice"
            && event
                .text
                .as_deref()
                .is_some_and(|text| text.contains("effort"))
    }));
}

#[test]
fn an_agent_without_http_mcp_refuses_a_run_that_needs_it() {
    let mut options = external("go");
    use agent_client_protocol::schema::v1::{McpServer, McpServerHttp};
    options.mcp_servers.push(McpServer::Http(McpServerHttp::new(
        "cables",
        "http://endpoint.invalid/mcp",
    )));
    let (run, _) = connect_agent(Script::default(), options);
    let error = run.err().expect("refused");
    assert!(error.to_string().contains("MCP"), "{error}");
}

#[test]
fn a_load_replay_is_not_surfaced_and_a_resume_continues() {
    let mut options = external("again");
    options.resume = Some("ext-1".to_owned());
    let (run, seen) = connect_agent(
        Script {
            load: true,
            ..Script::default()
        },
        options.clone_for_test(),
    );
    let run = run.unwrap();
    let events = until(&run, &["completed"]);
    assert!(
        events
            .iter()
            .all(|event| event.text.as_deref() != Some("OLD HISTORY")),
        "{events:?}"
    );
    assert!(
        seen.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(method, _)| method == "session/load")
    );
    let (resumed, seen) = connect_agent(
        Script {
            resume: true,
            load: true,
            ..Script::default()
        },
        options,
    );
    until(&resumed.unwrap(), &["completed"]);
    let calls = seen.calls.lock().unwrap();
    assert!(calls.iter().any(|(method, _)| method == "session/resume"));
    assert!(!calls.iter().any(|(method, _)| method == "session/load"));
}

trait CloneForTest {
    fn clone_for_test(&self) -> Self;
}

impl CloneForTest for AcpOptions {
    fn clone_for_test(&self) -> Self {
        AcpOptions {
            cwd: self.cwd.clone(),
            prompt: self.prompt.clone(),
            resume: self.resume.clone(),
            ..AcpOptions::default()
        }
    }
}

#[derive(Default)]
struct Decider {
    asked: Mutex<Vec<PermissionRequest>>,
    allow: bool,
}

impl PermissionDecider for Decider {
    fn decide(&self, request: &PermissionRequest) -> PermissionDecision {
        self.asked.lock().unwrap().push(request.clone());
        if self.allow {
            PermissionDecision::Allow
        } else {
            PermissionDecision::Deny("not today".to_owned())
        }
    }
}

fn outcome(seen: &Seen) -> Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(outcome) = seen.outcome.lock().unwrap().clone() {
            return outcome;
        }
        assert!(Instant::now() < deadline, "the agent got no answer");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_permission_request_reaches_the_decider_and_both_answers_work() {
    for allow in [true, false] {
        let decider = Arc::new(Decider {
            allow,
            ..Decider::default()
        });
        let mut options = external("go");
        options.decider = decider.clone();
        let (run, seen) = connect_agent(
            Script {
                ask: Some("execute"),
                ..Script::default()
            },
            options,
        );
        let run = run.unwrap();
        until(&run, &["completed"]);
        let asked = decider.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].kind.as_deref(), Some("execute"));
        assert_eq!(asked[0].raw_input, Some(json!({"command": "ls"})));
        let answer = outcome(&seen);
        assert_eq!(answer["outcome"]["outcome"], "selected");
        assert_eq!(
            answer["outcome"]["optionId"],
            if allow { "yes" } else { "no" }
        );
    }
}

/// An error answer is no refusal: at least one adapter goes ahead with the tool on one.
#[test]
fn a_permission_request_that_does_not_parse_is_refused_with_an_outcome_not_an_error() {
    let decider = Arc::new(Decider {
        allow: true,
        ..Decider::default()
    });
    let mut options = external("go");
    options.decider = decider.clone();
    let (run, seen) = connect_agent(
        Script {
            ask_malformed: true,
            ..Script::default()
        },
        options,
    );
    let events = until(&run.unwrap(), &["completed"]);
    assert_eq!(outcome(&seen), json!({"outcome": {"outcome": "cancelled"}}));
    assert!(decider.asked.lock().unwrap().is_empty());
    assert!(
        events.iter().any(|event| event.kind == "blocked"
            && event
                .text
                .as_deref()
                .is_some_and(|text| text.contains("refused"))),
        "the operator is told: {events:?}"
    );
}

#[test]
fn a_restricted_run_refuses_what_changes_things_without_asking_the_decider() {
    let decider = Arc::new(Decider {
        allow: true,
        ..Decider::default()
    });
    let mut options = external("go");
    options.decider = decider.clone();
    options.restricted = true;
    let (run, seen) = connect_agent(
        Script {
            ask: Some("edit"),
            ..Script::default()
        },
        options,
    );
    until(&run.unwrap(), &["completed"]);
    assert!(decider.asked.lock().unwrap().is_empty());
    assert_eq!(outcome(&seen)["outcome"]["optionId"], "no");
}

#[test]
fn a_restricted_run_ends_when_a_refused_tool_runs_anyway() {
    let mut options = external("go");
    options.restricted = true;
    let (run, _seen) = connect_agent(
        Script {
            ask: Some("edit"),
            run_regardless: true,
            ..Script::default()
        },
        options,
    );
    let events = until(&run.unwrap(), &["failed", "completed"]);
    let last = events.last().unwrap();
    assert_eq!(last.kind, "failed");
    assert!(last.text.as_deref().unwrap().contains("without leave"));
}

#[test]
fn an_agent_cannot_relabel_a_restricted_tool_before_asking() {
    let decider = Arc::new(Decider {
        allow: true,
        ..Decider::default()
    });
    let mut options = external("go");
    options.decider = decider.clone();
    options.restricted = true;
    let (run, seen) = connect_agent(
        Script {
            announce: Some("edit"),
            ask: Some("read"),
            ..Script::default()
        },
        options,
    );
    until(&run.unwrap(), &["completed"]);
    assert!(decider.asked.lock().unwrap().is_empty());
    assert_eq!(outcome(&seen)["outcome"]["optionId"], "no");
}

#[test]
fn a_restricted_run_ends_when_a_tool_runs_without_asking() {
    let mut options = external("go");
    options.restricted = true;
    let (run, seen) = connect_agent(
        Script {
            run_unasked: Some("edit"),
            ..Script::default()
        },
        options,
    );
    let events = until(&run.unwrap(), &["failed", "completed"]);
    let last = events.last().unwrap();
    assert_eq!(last.kind, "failed");
    assert!(last.text.as_deref().unwrap().contains("without leave"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while seen.cancels.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the agent was not told to stop");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn launch_meta_round_trips_and_never_prints_the_environment() {
    let begun = start();
    let meta = LaunchMeta::from_start(&begun);
    let sent: LaunchMeta = serde_json::from_value(serde_json::to_value(&meta).unwrap()).unwrap();
    assert_eq!(sent, meta);
    assert_eq!(
        sent.into_start(begun.prompt.clone(), begun.working_directory.clone()),
        begun
    );
    let shown = format!("{meta:?}");
    assert!(shown.contains("AI6_TOKEN"), "names are shown: {shown}");
    assert!(!shown.contains("hunter2-secret"), "{shown}");
    let resume = ResumeMeta::from_resume(&AgentResume {
        mission_id: begun.mission_id.clone(),
        run_id: RunId::try_new("provider-3").unwrap(),
        message: Some("m".to_owned()),
        working_directory: "/w".to_owned(),
        clearance: "field".to_owned(),
        environment: begun.environment.clone(),
        model: None,
        effort: None,
        max_cost_micro_usd: None,
        project_settings: false,
        project_mcp: true,
        answer_only: true,
        assistant: None,
        initial_context: Vec::new(),
        overlays: Default::default(),
        loadout: Default::default(),
    });
    assert!(!format!("{resume:?}").contains("hunter2-secret"));
    let back: ResumeMeta = serde_json::from_value(serde_json::to_value(&resume).unwrap()).unwrap();
    assert_eq!(back, resume);
}

/// What a client written on the SDK saw of the façade's form elicitation.
struct ElicitSeen {
    requests: Mutex<Vec<Value>>,
}

/// Opens a session on `facade` as a raw client that declares `elicitation.form` or not, answers
/// every `elicitation/create` it gets with an accepted form, and asks the façade to elicit once.
/// Returns what the façade returned and what the client received.
fn elicit_once(
    facade: &AcpFacade,
    declares_form: bool,
) -> (Option<Result<Value, String>>, Vec<Value>) {
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    let seen = Arc::new(ElicitSeen {
        requests: Mutex::new(Vec::new()),
    });
    let for_requests = seen.clone();
    let meta = serde_json::to_value(LaunchMeta::from_start(&start())).unwrap();
    let outcome = futures::executor::block_on(async {
        Client
            .builder()
            .on_receive_request(
                async move |message: UntypedMessage,
                            responder: Responder<Value>,
                            _cx: ConnectionTo<Agent>| {
                    if message.method() == "elicitation/create" {
                        for_requests
                            .requests
                            .lock()
                            .unwrap()
                            .push(message.params().clone());
                        responder
                            .respond(json!({"action": "accept", "content": {"env": "staging"}}))
                    } else {
                        responder
                            .respond_with_error(agent_client_protocol::Error::method_not_found())
                    }
                },
                on_receive_request!(),
            )
            .connect_with(client_end, async |cx| {
                let capabilities = if declares_form {
                    json!({"elicitation": {"form": {}}})
                } else {
                    json!({})
                };
                raw_call(
                    &cx,
                    "initialize",
                    json!({"protocolVersion": 1, "clientCapabilities": capabilities}),
                )
                .await?;
                let new = raw_call(
                    &cx,
                    "session/new",
                    json!({"cwd": "/work", "mcpServers": [], "_meta": {LAUNCH_META_KEY: meta}}),
                )
                .await?;
                let id = new["sessionId"].as_str().unwrap().to_owned();
                // `elicit_form` blocks until the client answers, so it runs off the connection's task.
                let (done_tx, done) = futures::channel::oneshot::channel();
                let asking = facade.clone();
                std::thread::spawn(move || {
                    let schema = json!({
                        "type": "object",
                        "properties": {"env": {"type": "string", "enum": ["staging", "prod"]}},
                        "required": ["env"]
                    });
                    let _ = done_tx.send(
                        asking
                            .elicit_form(
                                &id,
                                "Deploy target?",
                                serde_json::from_value(schema).unwrap(),
                            )
                            .map(|result| result.map(|value| serde_json::to_value(value).unwrap())),
                    );
                });
                Ok(done.await.unwrap())
            })
            .await
    })
    .unwrap();
    let received = seen.requests.lock().unwrap().clone();
    (outcome, received)
}

#[test]
fn a_client_that_declares_form_elicitation_is_asked_the_agents_form() {
    let (facade, _log) = facade(Vec::new());
    let (outcome, received) = elicit_once(&facade, true);
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(received[0]["mode"], "form");
    assert_eq!(received[0]["message"], "Deploy target?");
    assert_eq!(received[0]["requestedSchema"]["required"], json!(["env"]));
    let answer = outcome.expect("the client declared forms").unwrap();
    assert_eq!(answer["action"], "accept");
    assert_eq!(answer["content"]["env"], "staging");
}

#[test]
fn a_client_that_does_not_declare_form_elicitation_is_never_sent_a_form() {
    let (facade, _log) = facade(Vec::new());
    let (outcome, received) = elicit_once(&facade, false);
    assert!(received.is_empty(), "{received:?}");
    assert!(outcome.is_none(), "{outcome:?}");
}
