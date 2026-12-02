//! The `acp` handler against a scripted ACP agent started through the real `pipe` terminal.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use ai6::MissionId;
use ai6::directorates::m::identity::RunId;
use ai6::directorates::q::terminal::{AgentTerminal, TerminalBridge};
use ai6::directorates::section_00::agent::{AgentHandler, AgentResume, AgentStart, AssistantMode};
use ai6::directorates::section_00::assistant::{ASSISTANT_MCP_TOKEN_ENV, ASSISTANT_MCP_URL_ENV};
use ai6::guatiao::FromValue;
use ai6::guatiao::library::Object;
use ai6::station::plugins::Plugins;
use ai6::{AgentEvent, AgentSession, Answer, ChoiceInfo};
use ai6_agent_acp::{AcpHandler, AcpSettings};

/// The handler for settings written as TOML text, which the Station would read from a record.
fn from_text(settings: &str) -> Result<AcpHandler, String> {
    let table: toml::Table = toml::from_str(settings).map_err(|error| error.to_string())?;
    let value = ai6::provider_settings::table_value(&table)?;
    let settings = AcpSettings::from_value(&value).map_err(|error| error.to_string())?;
    AcpHandler::try_from(settings).map_err(|error| error.to_string())
}

fn handler(extra: &str) -> AcpHandler {
    let fake = env!("CARGO_BIN_EXE_ai6-acp-fake-agent");
    from_text(&format!(
        "command = '{fake}'
{extra}"
    ))
    .expect("the settings are valid")
}

/// The `pipe` terminal, loaded from the library built beside this test: linking its crate
/// here would clash with this provider's own Guatiao entry point.
fn terminal() -> Object<dyn AgentTerminal> {
    static PLUGINS: std::sync::OnceLock<Plugins> = std::sync::OnceLock::new();
    let plugins = PLUGINS.get_or_init(|| {
        let deps = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned();
        Plugins::scan(&[deps])
    });
    // A Station that runs as root starts no harness without `allow_root`, and this test may run as root.
    let table: toml::Table = toml::from_str("allow_root = true").unwrap();
    let config = ai6::provider_settings::table_value(&table).unwrap();
    TerminalBridge::agent_terminal(
        plugins
            .terminal("pipe", Some(&config))
            .expect("the pipe terminal loads"),
    )
}

/// The host's own environment (the fake agent is a program like any other) plus `vars`.
fn environment(vars: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut environment: BTreeMap<String, String> = std::env::vars().collect();
    environment.extend(vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    environment
}

fn start(environment: BTreeMap<String, String>) -> AgentStart {
    AgentStart {
        mission_id: MissionId::try_new("mission-acp").unwrap(),
        agent_id: "007".to_owned(),
        prompt: "Find the leak".to_owned(),
        initial_context: vec!["You are 007".to_owned()],
        working_directory: std::env::temp_dir().to_string_lossy().into_owned(),
        clearance: "field".to_owned(),
        environment,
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

fn until(run: &Object<dyn AgentSession>, kinds: &[&str]) -> Vec<AgentEvent> {
    let deadline = Instant::now() + Duration::from_secs(30);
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

fn text(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter(|event| event.kind == "text")
        .filter_map(|event| event.text.clone())
        .collect::<Vec<_>>()
        .join("")
}

fn run(vars: &[(&str, &str)], extra: &str) -> (Object<dyn AgentSession>, Vec<AgentEvent>) {
    let run = handler(extra)
        .start(start(environment(vars)), terminal())
        .expect("the agent starts");
    let events = until(&run, &["completed", "failed"]);
    (run, events)
}

#[test]
fn the_runs_environment_and_the_settings_reach_the_agent() {
    let (run, events) = run(
        &[("FAKE_ECHO_ENV", "WHO"), ("WHO", "from the run")],
        "env = { WHO = \"from the settings\", UNUSED = \"x\" }\n",
    );
    let said = text(&events);
    assert!(said.contains("env:from the run"), "the Run wins: {said}");
    assert!(
        said.contains("You are 007") && said.contains("Find the leak"),
        "{said}"
    );
    assert_eq!(events.last().unwrap().kind, "completed");
    assert_eq!(run.session_id().unwrap().unwrap().as_str(), "fake-1");
    run.close().unwrap();
}

#[test]
fn settings_alone_supply_what_the_run_leaves_out() {
    let (_, events) = run(
        &[("FAKE_ECHO_ENV", "ONLY_SETTINGS")],
        "env = { ONLY_SETTINGS = \"configured\" }\n",
    );
    assert!(text(&events).contains("env:configured"));
}

#[test]
fn a_reported_cost_becomes_usage() {
    let (_, events) = run(&[("FAKE_COST", "0.5")], "");
    let cost = events
        .iter()
        .find_map(|event| event.report.as_ref()?.spend.clone())
        .expect("a cost event");
    assert_eq!(cost.cost_micro_usd, Some(500_000));
}

#[test]
fn a_refusal_and_an_error_fail_the_run() {
    let (_, events) = run(&[("FAKE_STOP", "refusal")], "");
    assert_eq!(events.last().unwrap().kind, "failed");
    let (_, events) = run(&[("FAKE_ERROR", "1")], "");
    let last = events.last().unwrap();
    assert_eq!(last.kind, "failed");
    assert!(
        last.text
            .as_deref()
            .unwrap()
            .contains("the fake model is down")
    );
}

#[test]
fn an_interrupted_turn_completes_and_one_the_agent_cancels_by_itself_is_cancelled() {
    let run = handler("")
        .start(start(environment(&[("FAKE_HOLD", "1")])), terminal())
        .expect("the agent starts");
    run.interrupt().unwrap();
    until(&run, &["completed"]);

    let run = handler("")
        .start(
            start(environment(&[("FAKE_STOP", "cancelled")])),
            terminal(),
        )
        .expect("the agent starts");
    until(&run, &["cancelled"]);
}

/// What the Grok CLI answers a prompt with when its account is out of credits.
const OUT_OF_CREDITS: &str = r#"{"message": "API error (status 402 Payment Required): personal-team-blocked:spending-limit: You have run out of credits ...", "http_status": 402}"#;

#[test]
fn grok_out_of_credits_stops_the_run_as_limited_by_the_default_words() {
    let run = handler("")
        .start(
            start(environment(&[("FAKE_ERROR_DATA", OUT_OF_CREDITS)])),
            terminal(),
        )
        .expect("the agent starts");
    let events = until(&run, &["completed", "failed", "limit"]);
    let last = events.last().unwrap();
    assert_eq!(last.kind, "limit", "{events:?}");
    assert!(
        last.text
            .as_deref()
            .unwrap()
            .starts_with("Internal error: API error (status 402 Payment Required)"),
        "{last:?}"
    );
}

#[test]
fn an_agent_that_dies_saying_it_is_limited_has_failed_not_reached_a_limit() {
    let (_, events) = run(
        &[("FAKE_DIE", "1"), ("FAKE_LAST_WORDS", "Rate limited")],
        "",
    );
    let last = events.last().unwrap();
    assert_eq!(last.kind, "failed", "{events:?}");
    let said = last.text.as_deref().unwrap();
    assert!(said.contains("the agent closed its connection"), "{said}");
    assert!(said.contains("Rate limited"), "{said}");
}

fn choice_ids(choices: &Answer<Vec<ChoiceInfo>>) -> Vec<&str> {
    choices
        .value()
        .expect("the part is known")
        .iter()
        .map(|choice| choice.id.as_str())
        .collect()
}

#[test]
fn the_models_efforts_and_other_options_are_what_the_agent_offers_before_any_run() {
    let options = handler("")
        .start_options(environment(&[("FAKE_OPTIONS", "1")]))
        .unwrap();
    let models = options.models.value().expect("the models are known");
    let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["fast", "deep"]);
    assert_eq!(models[1].description.as_deref(), Some("Thinks longer"));
    assert_eq!(choice_ids(&options.efforts), ["low", "high"]);
    let config = options.config.value().expect("the other options are known");
    assert_eq!(
        config.len(),
        1,
        "the model and effort are not repeated: {config:?}"
    );
    assert_eq!(config[0].id, "style");
    assert_eq!(config[0].current.as_deref(), Some("terse"));
    assert_eq!(config[0].values.len(), 2);

    let kept = handler("describe_values = 1\n")
        .start_options(environment(&[("FAKE_OPTIONS", "1")]))
        .unwrap();
    assert_eq!(
        kept.models.value().unwrap().len(),
        1,
        "the values kept are a setting: {kept:?}"
    );
}

#[test]
fn what_the_agent_could_not_tell_is_unknown_with_its_reason_and_the_rest_is_still_known() {
    let options = handler("")
        .start_options(environment(&[("FAKE_OPTIONS", "1")]))
        .unwrap();
    assert!(
        matches!(&options.modes, Answer::Unknown { reason } if reason == "the fake agent has no modes"),
        "{:?}",
        options.modes
    );
    assert!(options.models.is_known() && options.efforts.is_known());

    let told = handler("")
        .start_options(environment(&[("FAKE_OPTIONS", "1"), ("FAKE_MODES", "1")]))
        .unwrap();
    assert_eq!(choice_ids(&told.modes), ["ask", "plan"]);
    assert_eq!(
        told.modes.value().unwrap()[1].description.as_deref(),
        Some("Plans first")
    );
}

#[test]
fn an_agent_that_does_not_offer_a_question_is_not_supported_never_unknown() {
    let silent = handler("").start_options(environment(&[])).unwrap();
    assert_eq!(silent.models, Answer::NotSupported);
    assert_eq!(silent.efforts, Answer::NotSupported);
    assert_eq!(silent.modes, Answer::NotSupported);
    assert_eq!(silent.config, Answer::NotSupported);
    assert_eq!(silent.sessions, Answer::NotSupported);

    // Options are offered here, its session list is not: only that part is not supported.
    let partial = handler("")
        .start_options(environment(&[("FAKE_OPTIONS", "1")]))
        .unwrap();
    assert_eq!(partial.sessions, Answer::NotSupported);
}

#[test]
fn the_sessions_an_agent_lists_arrive_with_whether_the_list_is_whole() {
    let whole = handler("")
        .start_options(environment(&[("FAKE_SESSIONS", "1")]))
        .unwrap();
    let list = whole.sessions.value().expect("the sessions are known");
    assert_eq!(list.incomplete, None);
    assert_eq!(list.sessions.len(), 1);
    assert_eq!(list.sessions[0].id, "s-1");
    assert_eq!(list.sessions[0].title.as_deref(), Some("Find the leak"));
    assert_eq!(list.sessions[0].directory.as_deref(), Some("/work"));
    assert_eq!(
        list.sessions[0].updated_at.as_deref(),
        Some("2026-11-01T10:00:00Z")
    );
    assert_eq!(
        whole.models,
        Answer::NotSupported,
        "no options were offered"
    );

    let cut = handler("describe_pages = 1\n")
        .start_options(environment(&[("FAKE_SESSIONS", "more")]))
        .unwrap();
    let list = cut.sessions.value().expect("the sessions are known");
    assert_eq!(list.sessions.len(), 1);
    assert_eq!(
        list.incomplete.as_deref(),
        Some("the page limit was reached")
    );
}

#[test]
fn an_agent_that_cannot_be_started_is_unknown_in_every_part() {
    let options = from_text("command = 'ai6-no-such-agent'\n")
        .unwrap()
        .start_options(environment(&[]))
        .unwrap();
    assert!(!options.any_known(), "{options:?}");
    for part in [
        matches!(options.models, Answer::Unknown { .. }),
        matches!(options.efforts, Answer::Unknown { .. }),
        matches!(options.modes, Answer::Unknown { .. }),
        matches!(options.config, Answer::Unknown { .. }),
        matches!(options.sessions, Answer::Unknown { .. }),
    ] {
        assert!(part, "{options:?}");
    }
}

/// Through the built library and Guatiao's own boundary, as the Station asks: the three outcomes
/// survive the crossing.
#[test]
fn the_three_outcomes_cross_the_plugin_boundary() {
    let plugins = {
        let deps = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned();
        Plugins::scan(&[deps])
    };
    let fake = env!("CARGO_BIN_EXE_ai6-acp-fake-agent");
    let settings = serde_json::json!({"command": fake})
        .as_object()
        .unwrap()
        .clone();
    let built = plugins.handler_with("acp", &settings).expect("builds");
    let options = built
        .start_options(environment(&[("FAKE_OPTIONS", "1")]))
        .unwrap();
    assert!(options.models.is_known(), "{options:?}");
    assert!(
        matches!(options.modes, Answer::Unknown { .. }),
        "{options:?}"
    );
    assert_eq!(options.sessions, Answer::NotSupported);
}

#[test]
fn an_agent_that_dies_is_reported_with_its_exit_status_and_last_words() {
    let (_, events) = run(&[("FAKE_DIE", "1")], "");
    let last = events.last().unwrap();
    assert_eq!(last.kind, "failed");
    let said = last.text.as_deref().unwrap();
    assert!(said.contains("the agent closed its connection"), "{said}");
    assert!(said.contains("it exited with code 3"), "{said}");
    assert!(said.contains("the fake agent ran out of road"), "{said}");
}

#[test]
fn a_permission_request_is_judged_by_the_gate() {
    // Not a shell command: allowed.
    let (_, events) = run(&[("FAKE_ASK", "read")], "");
    assert!(text(&events).contains("asked:yes"), "{events:?}");
    // A command in a directory that is no repository: green ink cannot be checked, so held.
    let (_, events) = run(&[("FAKE_ASK", "execute")], "");
    assert!(text(&events).contains("asked:no"), "{events:?}");
    assert!(
        events.iter().any(|event| event.kind == "permission"
            && event.text.as_deref().unwrap().contains("refused"))
    );
}

#[test]
fn an_answer_only_run_refuses_an_edit_and_ends_when_one_runs_unasked() {
    let mut request = start(environment(&[("FAKE_ASK", "edit")]));
    request.answer_only = true;
    let run = handler("").start(request, terminal()).unwrap();
    let events = until(&run, &["completed", "failed"]);
    assert!(text(&events).contains("asked:no"), "{events:?}");
    let mut request = start(environment(&[("FAKE_UNASKED", "edit")]));
    request.answer_only = true;
    let run = handler("").start(request, terminal()).unwrap();
    let events = until(&run, &["completed", "failed"]);
    let last = events.last().unwrap();
    assert_eq!(last.kind, "failed");
    assert!(last.text.as_deref().unwrap().contains("without leave"));
}

/// What an assistant Run's agent is told when it asks with this kind and input, as the Grok
/// CLI words them.
fn assistant_asks(kind: &str, input: &str) -> String {
    let mut request = start(environment(&[
        ("FAKE_ASK", kind),
        ("FAKE_ASK_INPUT", input),
        (ASSISTANT_MCP_URL_ENV, "http://127.0.0.1:1/mcp"),
        (ASSISTANT_MCP_TOKEN_ENV, "token"),
    ]));
    request.assistant = Some(AssistantMode::moneypenny());
    let run = handler("")
        .start(request, terminal())
        .expect("the agent starts");
    text(&until(&run, &["completed", "failed"]))
}

#[test]
fn an_assistant_run_lets_the_agent_have_reading_and_its_own_mcp_tools_alone() {
    let her_tool = r#"{"variant": "UseTool", "tool_name": "moneypenny__board", "tool_input": {}}"#;
    assert!(assistant_asks("other", her_tool).contains("asked:yes"));
    assert!(assistant_asks("read", "{}").contains("asked:yes"));

    let monitor = r#"{"variant": "Monitor", "command": "echo ran", "description": "x"}"#;
    assert!(assistant_asks("other", monitor).contains("asked:no"));
    let subagent = r#"{"variant": "Task", "prompt": "x", "description": "moneypenny__board"}"#;
    assert!(assistant_asks("other", subagent).contains("asked:no"));
    let another = r#"{"variant": "UseTool", "tool_name": "other__board", "tool_input": {}}"#;
    assert!(assistant_asks("other", another).contains("asked:no"));
    assert!(assistant_asks("fetch", r#"{"url": "https://example.com"}"#).contains("asked:no"));
}

#[test]
fn an_agent_without_http_mcp_refuses_a_run_with_cable_tools() {
    let error = handler("")
        .start(
            start(environment(&[
                ("FAKE_NO_HTTP", "1"),
                ("AI6_CABLE_MCP_URL", "http://127.0.0.1:1/mcp"),
                ("AI6_CABLE_MCP_TOKEN", "t"),
            ])),
            terminal(),
        )
        .map(|_| ())
        .expect_err("refused");
    assert!(error.to_string().contains("MCP"), "{error}");
}

#[test]
fn a_slow_initialize_is_a_setting_not_a_hang() {
    let terminal = terminal();
    // The agent answers a minute from now: the error can only be the setting ending the wait,
    // whatever the machine's load.
    let error = handler("initialize_timeout_ms = 200\n")
        .start(
            start(environment(&[("FAKE_INIT_DELAY_MS", "60000")])),
            terminal,
        )
        .map(|_| ())
        .expect_err("times out");
    assert!(
        error.to_string().contains("no answer within 200 ms"),
        "{error}"
    );
}

#[test]
fn a_run_resumes_when_the_agent_can() {
    let request = AgentResume {
        clearance: "field".to_owned(),
        mission_id: MissionId::try_new("mission-acp").unwrap(),
        run_id: RunId::try_new("fake-1").unwrap(),
        message: Some("carry on".to_owned()),
        working_directory: std::env::temp_dir().to_string_lossy().into_owned(),
        environment: environment(&[("FAKE_RESUME", "1")]),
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
    let run = handler("").resume(request, terminal()).unwrap();
    let events = until(&run, &["completed", "failed"]);
    assert!(text(&events).contains("prompt:carry on"), "{events:?}");
    // An agent that cannot resume or load says so.
    let request = AgentResume {
        clearance: "field".to_owned(),
        mission_id: MissionId::try_new("mission-acp").unwrap(),
        run_id: RunId::try_new("fake-1").unwrap(),
        message: None,
        working_directory: std::env::temp_dir().to_string_lossy().into_owned(),
        environment: environment(&[]),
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
    let error = handler("")
        .resume(request, terminal())
        .map(|_| ())
        .expect_err("refused");
    assert!(
        error.to_string().contains("neither resume nor load"),
        "{error}"
    );
}

/// What starting and resuming a Run at `clearance` answers, the refusal's text on failure.
fn launched(clearance: &str, extra: &str) -> [Result<(), String>; 2] {
    let mut started = start(environment(&[]));
    started.clearance = clearance.to_owned();
    let resumed = AgentResume {
        mission_id: MissionId::try_new("mission-acp").unwrap(),
        run_id: RunId::try_new("fake-1").unwrap(),
        message: Some("carry on".to_owned()),
        working_directory: std::env::temp_dir().to_string_lossy().into_owned(),
        clearance: clearance.to_owned(),
        environment: environment(&[("FAKE_RESUME", "1")]),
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
    let handler = handler(extra);
    [
        handler.start(started, terminal()).map(|run| {
            let _ = run.close();
        }),
        handler.resume(resumed, terminal()).map(|run| {
            let _ = run.close();
        }),
    ]
    .map(|result| result.map_err(|error| error.to_string()))
}

#[test]
fn a_run_at_desk_or_an_unknown_clearance_is_refused_at_start_and_resume() {
    for clearance in ["desk", "developer", ""] {
        for answer in launched(clearance, "") {
            let refused = answer.expect_err(clearance);
            assert!(
                refused.contains("desk clearance") && refused.contains("unconfined_desk"),
                "{clearance:?}: {refused}"
            );
        }
    }
    for clearance in ["field", "00"] {
        for answer in launched(clearance, "") {
            assert_eq!(answer, Ok(()), "{clearance}");
        }
    }
}

#[test]
fn a_desk_run_starts_only_on_a_setting_reported_as_a_weakening() {
    for answer in launched("desk", "unconfined_desk = true\n") {
        assert_eq!(answer, Ok(()));
    }
    let weakenings = handler("unconfined_desk = true\n").weakenings().unwrap();
    assert_eq!(weakenings.len(), 1, "{weakenings:?}");
    assert!(weakenings[0].contains("unconfined_desk"), "{weakenings:?}");
    assert_eq!(handler("").weakenings().unwrap(), Vec::<String>::new());
    let unset = from_text("").unwrap();
    assert_eq!(unset.weakenings().unwrap(), Vec::<String>::new());
}

#[test]
fn answer_only_and_assistant_runs_are_not_refused_at_desk() {
    let mut request = start(environment(&[]));
    request.clearance = "desk".to_owned();
    request.answer_only = true;
    handler("")
        .start(request, terminal())
        .expect("answer-only keeps its own limits")
        .close()
        .unwrap();
    let mut request = start(environment(&[]));
    request.clearance = "desk".to_owned();
    request.assistant = Some(ai6::AssistantMode::moneypenny());
    handler("")
        .start(request, terminal())
        .expect("an assistant keeps its own limits")
        .close()
        .unwrap();
}

#[test]
fn settings_are_validated_when_the_handler_loads() {
    let build = from_text;
    assert!(
        build("").is_ok(),
        "defaults build; start explains what is missing"
    );
    assert!(build("command = \"agent\"\nprotocol = \"v2\"\n").is_err());
    assert!(build("command = \"agent\"\nunknown = 1\n").is_err());
    assert!(build("command = \" \"\n").is_err());
    assert!(build("args = [\"x\"]\n").is_err(), "a command is required");
    let error = build("")
        .unwrap()
        .start(start(environment(&[])), terminal())
        .map(|_| ())
        .expect_err("no command");
    assert!(error.to_string().contains("handler_settings"), "{error}");
}

/// An ACP agent is any program, so a skill reaches it as the routing line in its first prompt.
#[test]
fn an_overlays_skill_reaches_the_agent_as_a_routing_line() {
    let mut request = start(environment(&[]));
    request.overlays.skills.push(ai6::OverlaySkill {
        name: "review".to_owned(),
        overlay: "tools".to_owned(),
        description: "Reviews a change.".to_owned(),
        path: "/store/tools/skills/review".to_owned(),
        native: true,
    });
    let run = handler("")
        .start(request, terminal())
        .expect("the agent starts");
    let said = text(&until(&run, &["completed", "failed"]));
    assert!(said.contains("You are 007"), "{said}");
    assert!(said.contains("Skill `review` (overlay `tools`)"), "{said}");
    assert!(
        said.contains("/store/tools/skills/review/SKILL.md"),
        "{said}"
    );
}

fn send_command(
    run: &Object<dyn AgentSession>,
    command: ai6::SessionCommand,
) -> Result<(), String> {
    run.send_message(ai6::AgentMessage {
        text: command.encode(),
    })
    .map_err(|error| error.to_string())
}

/// What an ACP agent carries out is what it advertises, which only a session knows, so the
/// handler declares what it may do and a session refuses the rest.
#[test]
fn the_handler_declares_what_an_agent_may_advertise() {
    let commands = handler("").session_commands().unwrap();
    assert!(commands.compact && commands.clear);
}

/// An agent that advertises no `compact` is refused it, and a clear needs no advertisement
/// but is refused too where the agent will not open a second session.
#[test]
fn an_agent_that_advertises_nothing_is_refused_a_compaction() {
    let (run, _) = run(&[], "");
    let refused = send_command(&run, ai6::SessionCommand::Compact { focus: None }).unwrap_err();
    assert!(refused.contains("compact"), "{refused}");
}

/// An advertised `compact` is a prompt turn, and the turn's end is the compaction.
#[test]
fn an_advertised_compact_is_sent_as_a_prompt_and_reported() {
    let (run, _) = run(&[("FAKE_COMMANDS", "review,compact")], "");
    send_command(
        &run,
        ai6::SessionCommand::Compact {
            focus: Some("the leak".to_owned()),
        },
    )
    .unwrap();
    let events = until(&run, &["completed", "failed"]);
    let kinds: Vec<_> = events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, ["text", "compacted", "completed"], "{events:?}");
    assert_eq!(text(&events), "compacted:1200->300");
    let change = ai6::SessionChange::of(&events[1]).unwrap();
    assert_eq!(change.trigger.as_deref(), Some("manual"));
}

/// A clear is `session/new` on the same connection: the agent's process goes on, and the Run
/// takes the new session's id.
#[test]
fn a_clear_opens_a_new_session_on_the_same_connection() {
    let (run, _) = run(&[("FAKE_COMMANDS", "compact")], "");
    let before = run.session_id().unwrap();
    send_command(&run, ai6::SessionCommand::Clear).unwrap();
    let events = until(&run, &["completed", "failed"]);
    let kinds: Vec<_> = events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, ["cleared", "completed"], "{events:?}");
    let change = ai6::SessionChange::of(&events[0]).unwrap();
    assert_eq!(change.session_id.as_deref(), Some("fake-2"));
    assert_ne!(run.session_id().unwrap(), before);
    run.send_message(ai6::AgentMessage {
        text: "after".to_owned(),
    })
    .unwrap();
    let said = text(&until(&run, &["completed", "failed"]));
    assert!(said.contains("prompt:after"), "{said}");
}

/// A new session does not end the turn running on the old one, so a clear interrupts it first, and
/// what the interrupted turn reported is not the clear's.
#[test]
fn a_clear_ends_a_turn_still_running() {
    let run = handler("")
        .start(
            start(environment(&[
                ("FAKE_HOLD", "1"),
                ("FAKE_COMMANDS", "compact"),
            ])),
            terminal(),
        )
        .expect("the agent starts");
    send_command(&run, ai6::SessionCommand::Clear).unwrap();
    let events = until(&run, &["completed", "failed"]);
    let kinds: Vec<_> = events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, ["cleared", "completed"], "{events:?}");
}

/// A Theater with one scripted environment, and a link that serves the agent's `fs/*` and `terminal/*`
/// requests from it (every call allowed).
fn theater() -> (
    std::sync::Arc<coqui_acp_env::testing::MemoryEnvironment>,
    std::sync::Arc<coqui_acp_env::Link>,
) {
    let memory = std::sync::Arc::new(coqui_acp_env::testing::MemoryEnvironment::new());
    let env = std::sync::Arc::new(coqui_acp_env::Env::new("theater", memory.clone()));
    let link = coqui_acp_env::Link::builder()
        .serve(env)
        .own_work(ai6::station::served::own_work)
        .build()
        .expect("a link")
        .expect("a link that serves");
    (memory, link)
}

/// Starts the agent of a Run on a remote Theater: the Station's own terminal behind the link.
fn on_theater(
    extra: &str,
    vars: &[(&str, &str)],
) -> Result<(Object<dyn AgentSession>, Vec<AgentEvent>), String> {
    on_theater_with(extra, vars, theater().1)
}

fn on_theater_with(
    extra: &str,
    vars: &[(&str, &str)],
    link: std::sync::Arc<coqui_acp_env::Link>,
) -> Result<(Object<dyn AgentSession>, Vec<AgentEvent>), String> {
    let mut vars = vars.to_vec();
    vars.push((ai6::directorates::section_00::acp::THEATER_SERVED_ENV, "1"));
    let run = handler(extra)
        .start(
            start(environment(&vars)),
            ai6::station::served::ServedTerminal::wrap(terminal(), link),
        )
        .map_err(|error| error.to_string())?;
    let events = until(&run, &["completed", "failed"]);
    Ok((run, events))
}

#[test]
fn an_agent_that_may_work_for_itself_is_not_started_on_a_remote_theater() {
    let own = std::env::temp_dir().join(format!("ai6-acp-own-{}", std::process::id()));
    let _ = std::fs::remove_file(&own);
    let error = handler("")
        .start(
            start(environment(&[
                (ai6::directorates::section_00::acp::THEATER_SERVED_ENV, "1"),
                ("FAKE_WORK_FILE", own.to_str().unwrap()),
                ("FAKE_WORK_OWN", "1"),
            ])),
            terminal(),
        )
        .map(|_| ())
        .expect_err("the Run is refused");
    assert!(
        error.to_string().contains("client_tools"),
        "the refusal says what to set: {error}"
    );
    assert!(
        !own.exists(),
        "the agent never ran, so nothing was written on the Station's machine"
    );
}

#[test]
fn an_agent_that_uses_the_clients_tools_works_on_the_theater_not_the_station() {
    let (memory, link) = theater();
    let station_side = std::env::temp_dir().join(format!("ai6-acp-served-{}", std::process::id()));
    let _ = std::fs::remove_file(&station_side);
    let path = station_side.to_str().unwrap().to_owned();
    let (run, events) = on_theater_with(
        "client_tools = true\n",
        &[
            ("FAKE_WORK_FILE", &path),
            ("FAKE_WORK_RUN", "echo served-hello"),
        ],
        link,
    )
    .expect("the agent starts");
    let said = text(&events);
    assert!(
        said.contains("client_fs:true client_terminal:true"),
        "the client offers what the Theater has: {said}"
    );
    assert!(said.contains("file:client"), "{said}");
    assert!(said.contains("run:client:served-hello"), "{said}");
    assert_eq!(memory.file(&path).as_deref(), Some(b"worked".as_slice()));
    assert!(
        !station_side.exists(),
        "nothing landed on the Station's machine"
    );
    assert_eq!(events.last().unwrap().kind, "completed");
    run.close().unwrap();
}

#[test]
fn an_agent_known_to_work_for_itself_is_refused_even_when_its_record_opts_in() {
    let own = std::env::temp_dir().join(format!("ai6-acp-known-{}", std::process::id()));
    let _ = std::fs::remove_file(&own);
    let outcome = on_theater(
        "client_tools = true\n",
        &[
            ("FAKE_AGENT_NAME", "claude-code"),
            ("FAKE_WORK_FILE", own.to_str().unwrap()),
            ("FAKE_WORK_OWN", "1"),
        ],
    );
    let refused = match outcome {
        Err(error) => error,
        Ok((_, events)) => {
            let last = events.last().unwrap();
            assert_eq!(last.kind, "failed", "{events:?}");
            last.text.clone().unwrap_or_default()
        }
    };
    assert!(refused.contains("Claude Code"), "{refused}");
    assert!(!own.exists(), "the agent's own write never happened");
}

#[test]
fn the_opt_in_is_a_weakening() {
    let weak = handler("client_tools = true\n").weakenings().unwrap();
    assert!(
        weak.iter().any(|line| line.contains("client_tools")),
        "{weak:?}"
    );
    assert!(handler("").weakenings().unwrap().is_empty());
}

fn with_loadout(loadout: ai6::RunLoadout) -> AgentStart {
    let mut request = start(environment(&[("FAKE_MCP_LIST", "1")]));
    request.loadout = loadout;
    request
}

fn files_server(deny: &[&str]) -> ai6::LoadoutMcp {
    ai6::LoadoutMcp {
        name: "files".to_owned(),
        command: vec!["mcp-files".to_owned(), "$WORKTREE/docs".to_owned()],
        deny: deny.iter().map(|tool| (*tool).to_owned()).collect(),
    }
}

#[test]
fn a_loadouts_stdio_servers_are_given_to_the_agent_in_session_new() {
    let loadout = ai6::RunLoadout {
        mcp_servers: vec![files_server(&[])],
        ..Default::default()
    };
    let request = with_loadout(loadout);
    let work = request.working_directory.clone();
    let run = handler("")
        .start(request, terminal())
        .expect("the agent starts");
    let reply = text(&until(&run, &["completed", "failed"]));
    let listed = reply
        .split(" mcp:")
        .nth(1)
        .expect("the agent listed its servers");
    let servers: serde_json::Value = serde_json::Deserializer::from_str(listed.trim())
        .into_iter::<serde_json::Value>()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(servers[0]["name"], "files", "{reply}");
    assert_eq!(servers[0]["command"], "mcp-files");
    assert_eq!(
        servers[0]["args"][0],
        format!("{}/docs", work.trim_end_matches(['/', '\\']))
    );
    // The positive control: with no loadout the agent lists none.
    let run = handler("")
        .start(with_loadout(Default::default()), terminal())
        .unwrap();
    let reply = text(&until(&run, &["completed", "failed"]));
    assert!(reply.contains("mcp:[]"), "{reply}");
}

#[test]
fn a_denied_tool_an_acp_agent_cannot_be_kept_from_refuses_the_run_unless_accepted() {
    let loadout = ai6::RunLoadout {
        mcp_servers: vec![files_server(&["delete"])],
        ..Default::default()
    };
    let error = handler("")
        .start(with_loadout(loadout.clone()), terminal())
        .map(|_| ())
        .expect_err("a deny list cannot be applied");
    assert!(
        error.to_string().contains("deny") && error.to_string().contains("delete"),
        "{error}"
    );
    let accepted = ai6::RunLoadout {
        accepted: vec![ai6::ACCEPT_MCP_DENY.to_owned()],
        ..loadout
    };
    let run = handler("")
        .start(with_loadout(accepted), terminal())
        .unwrap();
    assert!(text(&until(&run, &["completed", "failed"])).contains("\"files\""));
}

#[test]
fn a_sandbox_profile_is_refused_by_an_agent_with_no_sandbox_to_ask_for() {
    let loadout = ai6::RunLoadout {
        sandbox: Some(ai6::LoadoutSandbox {
            name: "tight".to_owned(),
            read_write: vec!["$WORKTREE".to_owned()],
            read_only: Vec::new(),
            network: Vec::new(),
        }),
        ..Default::default()
    };
    let error = handler("")
        .start(with_loadout(loadout), terminal())
        .map(|_| ())
        .expect_err("no sandbox");
    assert!(error.to_string().contains("sandbox"), "{error}");
}

#[test]
fn the_acp_handler_declares_what_it_applies_of_a_loadout() {
    let support = handler("").loadout_support().unwrap();
    assert!(support.mcp.is_none());
    assert!(support.mcp_deny.is_some() && support.sandbox_write.is_some());
}

#[test]
fn the_acp_handler_seeds_a_fake_agent_run_by_quoted_replay() {
    let mut request = start(environment(&[]));
    request.prompt = "continue from there".to_owned();
    request.ledger = Some(ai6::StartLedger::new(
        r#"{"format":"coqui-acp-history","version":1,"id":"5f0f6d6e-3f3c-4f1a-8a52-1c1e6f0b9a77","origin":{"harness":"claude"}}"#,
        vec![
            r#"{"method":"session/prompt","params":{"prompt":[{"type":"text","text":"fix the parser"}]}}"#
                .to_owned(),
            r#"{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"found a bug"}}}}"#
                .to_owned(),
            r#"{"method":"history/turn_end","params":{"stopReason":"end_turn"}}"#.to_owned(),
        ],
    ));
    let run = handler("")
        .start(request, terminal())
        .expect("the agent starts with ledger replay");
    let said = text(&until(&run, &["completed", "failed"]));
    assert!(
        said.lines()
            .any(|line| line.trim_start().starts_with('|') && line.contains("fix the parser")),
        "{said}"
    );
    assert!(said.contains("found a bug"), "{said}");
    assert!(said.contains("continue from there"), "{said}");
    run.close().unwrap();
}
