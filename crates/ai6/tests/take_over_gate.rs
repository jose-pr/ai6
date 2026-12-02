//! A Run whose harness's own tools are turned to a Theater by a hook: its first message waits for the hook.
//!
//! The stand-in harness does what an unguarded one does: it runs a tool at once, on the machine it runs on,
//! the moment it is given a message (or, for one test, on its own). `native` records every run of that kind;
//! the hook being in force is what would have sent the call to the Theater instead.

use ai6::directorates::m::identity::{MissionId, RunId};
use ai6::directorates::q::terminal::AgentTerminal;
use ai6::directorates::section_00::acp::{
    AcpFacade, AcpOptions, AcpRun, LAUNCH_META_KEY, LaunchMeta, ResumeMeta, ToolGate, duplex,
};
use ai6::directorates::section_00::agent::{AgentHandler, AgentResume, AgentStart};
use ai6::guatiao::library::{Object, ProviderError};
use ai6::guatiao::{Status, Value as GuatiaoValue};
use coqui_acp_provider::{AgentEvent, AgentMessage, AgentSession};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The hook, as the harness's report that it started with it.
struct Hook {
    reported: AtomicBool,
    wait: Option<Duration>,
}

impl ToolGate for Hook {
    fn in_force(&self) -> bool {
        self.reported.load(Ordering::SeqCst)
    }

    fn wait(&self) -> Option<Duration> {
        self.wait
    }
}

fn hook(wait: Option<Duration>) -> Arc<Hook> {
    Arc::new(Hook {
        reported: AtomicBool::new(false),
        wait,
    })
}

/// What the stand-in harness did.
#[derive(Default)]
struct World {
    /// The prompts of the starts and the messages of the resumes it was given.
    handed: Mutex<Vec<String>>,
    /// `(message, hook in force when it arrived)`.
    messages: Mutex<Vec<(String, bool)>>,
    /// Tools it ran on this machine: what a hook that is not in force lets happen.
    native: Mutex<Vec<String>>,
    interrupts: AtomicUsize,
    closes: AtomicUsize,
}

struct Harness {
    world: Arc<World>,
    hook: Arc<Hook>,
    /// Events it emits on its own as soon as it starts.
    script: Vec<AgentEvent>,
    /// Whether it runs `Bash` on every message it is given, as an unguarded one does.
    runs_bash: bool,
}

struct Session {
    world: Arc<World>,
    hook: Arc<Hook>,
    events: Mutex<VecDeque<AgentEvent>>,
    runs_bash: bool,
}

fn tool(name: &str) -> AgentEvent {
    AgentEvent {
        kind: "tool".to_owned(),
        text: None,
        data: None,
        limit: None,
        tools: vec![name.to_owned()],
        report: None,
    }
}

impl Harness {
    fn session(&self, first: Option<String>, id: &str) -> Object<dyn AgentSession> {
        let session = Session {
            world: self.world.clone(),
            hook: self.hook.clone(),
            events: Mutex::new(self.script.iter().cloned().collect()),
            runs_bash: self.runs_bash,
        };
        if let Some(text) = first {
            session.take(text);
        }
        let _ = id;
        session.into_object()
    }
}

impl Session {
    fn take(&self, text: String) {
        let ready = self.hook.in_force();
        self.world.messages.lock().unwrap().push((text, ready));
        if self.runs_bash && !ready {
            self.world.native.lock().unwrap().push("Bash".to_owned());
        }
    }
}

impl AgentHandler for Harness {
    fn start(
        &self,
        request: AgentStart,
        _terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError> {
        self.world
            .handed
            .lock()
            .unwrap()
            .push(request.prompt.clone());
        // Like the Claude handler: a prompt it is handed is sent at once, an empty one is not.
        let first = (!request.prompt.is_empty()).then_some(request.prompt);
        Ok(self.session(first, "provider-1"))
    }

    fn resume(
        &self,
        request: AgentResume,
        _terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError> {
        self.world
            .handed
            .lock()
            .unwrap()
            .push(request.message.clone().unwrap_or_default());
        Ok(self.session(request.message, request.run_id.as_str()))
    }
}

impl AgentSession for Session {
    fn session_id(&self) -> Result<Option<String>, ProviderError> {
        Ok(Some("provider-1".to_owned()))
    }

    fn send_message(&self, message: AgentMessage) -> Result<(), ProviderError> {
        self.take(message.text);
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
        self.world.interrupts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn close(&self) -> Result<(), ProviderError> {
        self.world.closes.fetch_add(1, Ordering::SeqCst);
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

fn gated(wait: Option<Duration>, script: Vec<AgentEvent>) -> (AcpFacade, Arc<World>, Arc<Hook>) {
    let world = Arc::new(World::default());
    let hook = hook(wait);
    let harness = Harness {
        world: world.clone(),
        hook: hook.clone(),
        script,
        runs_bash: true,
    };
    let facade = AcpFacade::new(Arc::new(harness), Arc::new(|| Ok(NoTerminal.into_object())))
        .with_gate(hook.clone());
    (facade, world, hook)
}

fn start() -> AgentStart {
    AgentStart {
        mission_id: MissionId::try_new("mission-1").unwrap(),
        agent_id: "007".to_owned(),
        prompt: "Find the leak".to_owned(),
        initial_context: Vec::new(),
        working_directory: "/work/mission-1".to_owned(),
        clearance: "field".to_owned(),
        environment: BTreeMap::new(),
        model: None,
        effort: None,
        max_cost_micro_usd: None,
        project_settings: false,
        project_mcp: false,
        answer_only: false,
        assistant: None,
        overlays: Default::default(),
        loadout: Default::default(),
        ledger: None,
    }
}

fn connect(facade: &AcpFacade, options: AcpOptions) -> Result<AcpRun, ProviderError> {
    let (agent_end, client_end) = duplex();
    facade.serve(agent_end);
    AcpRun::connect(client_end, options, None)
}

fn start_options(begun: &AgentStart) -> AcpOptions {
    let mut options = AcpOptions {
        cwd: begun.working_directory.clone(),
        prompt: Some(begun.prompt.clone()),
        ..AcpOptions::default()
    };
    options.meta.insert(
        LAUNCH_META_KEY.to_owned(),
        LaunchMeta::from_start(begun).to_value(),
    );
    options
}

fn resume_options(message: Option<&str>) -> AcpOptions {
    let resume = AgentResume {
        mission_id: MissionId::try_new("mission-1").unwrap(),
        run_id: RunId::try_new("provider-1").unwrap(),
        message: message.map(str::to_owned),
        working_directory: "/work/mission-1".to_owned(),
        clearance: "field".to_owned(),
        environment: BTreeMap::new(),
        model: None,
        effort: None,
        max_cost_micro_usd: None,
        project_settings: false,
        project_mcp: false,
        answer_only: false,
        assistant: None,
        initial_context: Vec::new(),
        overlays: Default::default(),
        loadout: Default::default(),
    };
    let mut options = AcpOptions {
        cwd: resume.working_directory.clone(),
        resume: Some("provider-1".to_owned()),
        ..AcpOptions::default()
    };
    options.meta.insert(
        LAUNCH_META_KEY.to_owned(),
        ResumeMeta::from_resume(&resume).to_value(),
    );
    options
}

/// Waits for `done` within a deadline.
fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_hook_that_never_reports_ends_the_start_before_any_tool_runs_here() {
    let (facade, world, _hook) = gated(Some(Duration::from_millis(300)), Vec::new());
    let error = connect(&facade, start_options(&start()))
        .err()
        .expect("the start fails");
    assert!(error.to_string().contains("did not report"), "{error}");
    assert!(
        world.messages.lock().unwrap().is_empty(),
        "no message reached the harness"
    );
    assert!(
        world.native.lock().unwrap().is_empty(),
        "no tool ran on the Station"
    );
    assert_eq!(*world.handed.lock().unwrap(), vec![String::new()]);
    assert!(
        world.closes.load(Ordering::SeqCst) >= 1,
        "the harness was ended"
    );
}

#[test]
fn a_hook_that_reports_lets_the_first_message_through() {
    let (facade, world, hook) = gated(Some(Duration::from_secs(20)), Vec::new());
    let reporter = {
        let hook = hook.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            hook.reported.store(true, Ordering::SeqCst);
        })
    };
    let run = connect(&facade, start_options(&start())).expect("the start succeeds");
    reporter.join().unwrap();
    eventually("the first message", || {
        !world.messages.lock().unwrap().is_empty()
    });
    assert_eq!(
        *world.messages.lock().unwrap(),
        vec![("Find the leak".to_owned(), true)],
        "the message went after the hook reported"
    );
    assert!(world.native.lock().unwrap().is_empty());
    drop(run);
}

#[test]
fn with_no_limit_the_start_waits_for_the_hook_and_never_goes_on_without_it() {
    let (facade, world, hook) = gated(None, Vec::new());
    let (sender, received) = std::sync::mpsc::channel();
    let begun = start();
    std::thread::spawn(move || {
        let _ = sender.send(connect(&facade, start_options(&begun)).map(drop));
    });
    assert!(
        received.recv_timeout(Duration::from_millis(800)).is_err(),
        "still waiting"
    );
    assert!(world.messages.lock().unwrap().is_empty());
    assert!(world.native.lock().unwrap().is_empty());
    hook.reported.store(true, Ordering::SeqCst);
    received
        .recv_timeout(Duration::from_secs(20))
        .expect("the start ends")
        .expect("and succeeds");
    eventually("the first message", || {
        !world.messages.lock().unwrap().is_empty()
    });
    assert!(world.native.lock().unwrap()[..].is_empty());
}

#[test]
fn a_tool_called_before_the_hook_is_in_force_is_cancelled_and_fails_the_start() {
    // A harness that acts on its own, with no message: it calls Edit first.
    let (facade, world, _hook) = gated(Some(Duration::from_secs(20)), vec![tool("Edit")]);
    let error = connect(&facade, start_options(&start()))
        .err()
        .expect("the start fails");
    let text = error.to_string();
    assert!(text.contains("Edit") && text.contains("before"), "{text}");
    assert!(
        world.interrupts.load(Ordering::SeqCst) >= 1,
        "it was cancelled"
    );
    assert!(world.closes.load(Ordering::SeqCst) >= 1, "and ended");
    assert!(world.messages.lock().unwrap().is_empty());
}

#[test]
fn a_resumed_run_holds_its_message_for_the_hook_the_same_way() {
    let (facade, world, _hook) = gated(Some(Duration::from_millis(300)), Vec::new());
    assert!(connect(&facade, resume_options(Some("continue"))).is_err());
    assert!(world.messages.lock().unwrap().is_empty());
    assert!(world.native.lock().unwrap().is_empty());

    let (facade, world, hook) = gated(Some(Duration::from_secs(20)), Vec::new());
    hook.reported.store(true, Ordering::SeqCst);
    let run = connect(&facade, resume_options(Some("continue"))).expect("it resumes");
    eventually("the message", || !world.messages.lock().unwrap().is_empty());
    assert_eq!(
        *world.messages.lock().unwrap(),
        vec![("continue".to_owned(), true)]
    );
    assert_eq!(
        *world.handed.lock().unwrap(),
        vec![String::new()],
        "the handler was handed no message to send itself"
    );
    drop(run);
}
