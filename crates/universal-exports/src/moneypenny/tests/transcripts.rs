//! Her conversation log: each entry kept with the turn that ran it, no secret in it, and a
//! conversation that outlives the gateway.

use ai6::{AccountRef, AssistantLogEntry, AssistantLogEvent, AssistantRun, RouteRef};

use super::*;

/// The log of `conversation` once it holds an entry `ready` accepts, waiting for the writer.
async fn logged(
    served: &Served,
    conversation: &str,
    ready: impl Fn(&[AssistantLogEntry]) -> bool,
) -> Vec<AssistantLogEntry> {
    for _ in 0..600 {
        let rows = served.registry.assistant_log(conversation).unwrap();
        if ready(&rows) {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the log of {conversation} never held what was asked")
}

#[tokio::test]
async fn a_flush_with_no_log_started_returns_at_once() {
    let assistant = super::super::Assistant::new(AssistantConfig::default());
    tokio::time::timeout(Duration::from_secs(60), assistant.flush_log())
        .await
        .expect("nothing to wait for");
}

#[tokio::test]
async fn a_stopping_gateway_keeps_what_her_log_still_queued() {
    let served = served(AssistantConfig::default()).await;
    let (mut app, ready) = open(&served, &served.operator).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    say(&mut app, "Keep this.", None).await;
    take(&served, "hq").await;
    served.assistant.flush_log().await;
    let kept = served.registry.assistant_log(&conversation).unwrap();
    assert_eq!(kept[0].text, "Keep this.", "kept before the flush returned");
}

/// A second gateway on the same Registry: the first one, restarted.
async fn restarted(served: &Served) -> (String, tokio::task::JoinHandle<()>) {
    restarted_with(served, AssistantConfig::default()).await
}

async fn restarted_with(
    served: &Served,
    config: AssistantConfig,
) -> (String, tokio::task::JoinHandle<()>) {
    let gateway = Gateway::with_access(
        GatewayConfig::new(
            "https://localhost",
            STATION_TOKEN,
            GatewayLimits::default(),
            Duration::from_secs(30),
            Duration::from_secs(30),
        )
        .unwrap(),
        Arc::new(served.registry.clone()),
        AccessProviders::new(
            Arc::new(People),
            Arc::new(People),
            Arc::new(
                access_from_text(
                    ai6::bootstrap::format::Format::Toml,
                    ROLES,
                    ai6::Limit::UNBOUNDED,
                )
                .unwrap(),
            ),
        ),
    )
    .with_assistant(config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = gateway.router();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (base, server)
}

/// Opens the app's socket at `base`, asking for `conversation`.
async fn reopen(base: &str, token: &str, conversation: &str) -> (Socket, Value) {
    let url = format!("{}/v1/user/moneypenny", base.replacen("http", "ws", 1));
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    socket
        .send(WsMessage::Text(
            json!({"type": "hello", "token": token, "conversation": conversation})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let ready = receive(&mut socket).await;
    (socket, ready)
}

#[tokio::test]
async fn a_pooled_turn_is_logged_with_its_pool_and_account_and_no_token_reaches_the_log() {
    let served = served(AssistantConfig::default()).await;
    let (mut app, ready) = open(&served, &served.operator).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    say(&mut app, "Which Stations are busy?", None).await;
    let job = take(&served, "hq").await;
    assert_eq!(
        report(
            &served,
            "hq",
            &job,
            Some(&job.job_id),
            vec![AssistantEvent::new(EVENT_ACCEPTED, None)]
        )
        .await,
        StatusCode::NO_CONTENT
    );
    // A tool argument that carries her own tool token, and the person's access token.
    call_tool(
        &served,
        &job.mcp_token,
        "board",
        json!({"note": format!("{} and {}", job.mcp_token, served.operator)}),
    )
    .await;
    let route = RouteRef::new("claude", Some("sonnet".to_owned()), Some("team".to_owned()));
    let text = AssistantEvent::new(EVENT_TEXT, Some("Two are busy.".to_owned()));
    let pooled = AssistantReport {
        route: Some(route.clone()),
        run: Some(AssistantRun {
            account: Some(AccountRef::new("team", "alice")),
            model: Some("sonnet".to_owned()),
            tokens: Some(321),
            cost_micro_usd: Some(1_250_000),
        }),
        station_id: "hq".to_owned(),
        conversation_id: conversation.clone(),
        job_id: None,
        run_id: Some("provider-pooled".to_owned()),
        events: vec![text, AssistantEvent::new(EVENT_COMPLETED, None)],
    };
    let posted = reqwest::Client::new()
        .post(format!("{}/v1/station/assistant/reports", served.base))
        .bearer_auth(STATION_TOKEN)
        .json(&pooled)
        .send()
        .await
        .unwrap();
    assert_eq!(posted.status(), StatusCode::NO_CONTENT);
    receive_until(&mut app, |frame| {
        frame["type"] == "busy" && frame["busy"] == false
    })
    .await;

    let rows = logged(&served, &conversation, |rows| {
        rows.iter().any(|row| row.kind() == "moneypenny")
    })
    .await;
    let kinds: Vec<&str> = rows.iter().map(|row| row.kind()).collect();
    assert_eq!(
        kinds,
        ["person", "tool_call", "tool_result", "moneypenny"],
        "{rows:#?}"
    );
    assert!(rows.iter().all(|row| row.person == "operator-007"));
    let answer = &rows[3];
    assert_eq!(answer.text, "Two are busy.");
    let turn = answer.turn.as_ref().unwrap();
    assert_eq!(turn.station.as_deref(), Some("hq"));
    assert_eq!(turn.run.as_deref(), Some("provider-pooled"));
    assert_eq!(turn.agent.as_deref(), Some("moneypenny"));
    assert_eq!(
        turn.route.as_ref().and_then(|route| route.pool.as_deref()),
        Some("team")
    );
    assert_eq!(turn.account, Some(AccountRef::new("team", "alice")));
    assert_eq!(
        (turn.model.as_deref(), turn.tokens),
        (Some("sonnet"), Some(321))
    );
    assert_eq!(turn.cost_micro_usd, Some(1_250_000));
    assert!(rows[0].turn.is_none(), "the person's words ran on no turn");
    assert_eq!(rows[1].text, "board");
    assert!(matches!(
        &rows[2].event,
        AssistantLogEvent::ToolResult(Some(_))
    ));
    let stored = serde_json::to_string(&rows).unwrap();
    assert!(!stored.contains(&job.mcp_token), "{stored}");
    assert!(!stored.contains(&served.operator), "{stored}");
    assert!(stored.contains("[redacted] and [redacted]"), "{stored}");
}

#[tokio::test]
async fn a_conversation_comes_back_after_a_restart_and_resumes_its_run() {
    let served = served(AssistantConfig::default()).await;
    let (mut app, ready) = open(&served, &served.operator).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    say(&mut app, "Remember the build.", None).await;
    let job = take(&served, "hq").await;
    report(
        &served,
        "hq",
        &job,
        Some(&job.job_id),
        vec![AssistantEvent::new(EVENT_ACCEPTED, None)],
    )
    .await;
    report(
        &served,
        "hq",
        &job,
        None,
        vec![
            AssistantEvent::new(EVENT_TEXT, Some("Noted.".to_owned())),
            AssistantEvent::new(EVENT_COMPLETED, None),
        ],
    )
    .await;
    receive_until(&mut app, |frame| {
        frame["type"] == "busy" && frame["busy"] == false
    })
    .await;
    logged(&served, &conversation, |rows| rows.len() >= 2).await;
    drop(app);

    let (base, server) = restarted(&served).await;
    let (mut app, ready) = reopen(&base, &served.operator, &conversation).await;
    assert_eq!(ready["conversation"], conversation.as_str(), "{ready}");
    let texts: Vec<&str> = ready["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["Remember the build.", "Noted."]);

    // Another person asking for it gets a conversation of their own.
    let (_other, theirs) = reopen(&base, &served.viewer, &conversation).await;
    assert_ne!(theirs["conversation"], conversation.as_str());
    assert_eq!(theirs["entries"].as_array().unwrap().len(), 0);

    // Its next message resumes the Run on the Station that ran it.
    say(&mut app, "And now?", None).await;
    let client = reqwest::Client::new();
    let next = loop {
        let response = client
            .get(format!(
                "{base}/v1/station/assistant/next?station=hq&wait_ms=1000"
            ))
            .bearer_auth(STATION_TOKEN)
            .send()
            .await
            .unwrap();
        if response.status() == StatusCode::OK {
            break response.json::<AssistantJob>().await.unwrap();
        }
    };
    assert_eq!(next.conversation_id, conversation);
    assert_eq!(next.run_id.as_deref(), Some("provider-assistant-1"));
    server.abort();
}

/// `GET` of `path` with `token`: the status and the body as JSON.
async fn read_as(served: &Served, token: &str, path: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .get(format!("{}{path}", served.base))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_missions_run_context_needs_run_context_on_its_operation_and_is_audited() {
    let served = served(AssistantConfig::default()).await;
    let content = "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n";
    served
        .registry
        .file_run_context(&ai6::RunContext::new(
            "run-g",
            ai6::ContextOwner::Mission {
                operation: "G".to_owned(),
                mission: "mission-g".to_owned(),
            },
            "worker",
            "claude",
            "claude-code-jsonl",
            ai6::ContextSource::Harness,
            100.0,
            content,
        ))
        .unwrap();
    let path = "/v1/user/operations/G/runs/run-g/context";
    let (status, context) = read_as(&served, &served.operator, path).await;
    assert_eq!(status, StatusCode::OK, "{context}");
    assert_eq!(context["format"], "claude-code-jsonl");
    assert_eq!(context["source"], "harness");
    assert_eq!(context["content"], content);
    assert_eq!(context["bytes"], content.len());
    let read = audits(&served, "run.context.read");
    assert_eq!(read.len(), 1);
    assert_eq!(
        (
            read[0].actor.as_str(),
            read[0].operation.as_str(),
            read[0].target.as_str()
        ),
        ("operator-007", "G", "run-g")
    );
    assert_eq!(read[0].resource.as_deref(), Some("mission:mission-g"));

    // Who may read the Mission may not read its context without the action.
    let (status, _) = read_as(&served, &served.viewer, path).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Asked through another Operation, or for a Run with none, there is nothing.
    let other = "/v1/user/operations/H/runs/run-g/context";
    assert_eq!(
        read_as(&served, &served.admin, other).await.0,
        StatusCode::NOT_FOUND
    );
    let none = "/v1/user/operations/G/runs/none/context";
    assert_eq!(
        read_as(&served, &served.operator, none).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(audits(&served, "run.context.read").len(), 1);
}

#[tokio::test]
async fn a_missions_ledger_needs_run_context_on_its_operation_and_is_audited() {
    let served = served(AssistantConfig::default()).await;
    let header = r#"{"format":"coqui-acp-history","version":1,"id":"5f0f6d6e-3f3c-4f1a-8a52-1c1e6f0b9a77","origin":{"harness":"ai6"}}"#;
    let lines: Vec<String> = [
        r#"{"method":"session/prompt","params":{"prompt":[{"text":"first","type":"text"}]}}"#,
        r#"{"method":"history/turn_end","params":{"stopReason":"end_turn"}}"#,
        r#"{"method":"history/compaction","params":{"summary":"SUMMARY"}}"#,
        r#"{"method":"session/prompt","params":{"prompt":[{"text":"second","type":"text"}]}}"#,
        r#"{"method":"history/turn_end","params":{"stopReason":"end_turn"}}"#,
    ]
    .map(str::to_owned)
    .to_vec();
    served
        .registry
        .append_run_ledger(&ai6::LedgerWrite::new(
            "mission-g",
            "G",
            header,
            &lines,
            100.0,
        ))
        .unwrap();
    let path = "/v1/user/operations/G/missions/mission-g/ledger";
    let (status, context) = read_as(&served, &served.operator, path).await;
    assert_eq!(status, StatusCode::OK, "{context}");
    assert_eq!(context["summary"], "SUMMARY");
    assert_eq!(context["lines"], 5);
    let content = context["content"].as_str().unwrap();
    assert!(
        content.contains("second") && !content.contains("first"),
        "{content}"
    );
    let (status, full) = read_as(&served, &served.operator, &format!("{path}?view=full")).await;
    assert_eq!(status, StatusCode::OK, "{full}");
    assert!(full["content"].as_str().unwrap().starts_with("{\"format\""));
    assert!(full["content"].as_str().unwrap().contains("first"));
    assert_eq!(
        read_as(&served, &served.operator, &format!("{path}?view=other"))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let read = audits(&served, "run.ledger.read");
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].resource.as_deref(), Some("mission:mission-g"));
    // Who may read the Mission may not read its ledger without the action; another
    // Operation, or a Mission with none, has nothing.
    assert_eq!(
        read_as(&served, &served.viewer, path).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        read_as(
            &served,
            &served.admin,
            "/v1/user/operations/H/missions/mission-g/ledger"
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        read_as(
            &served,
            &served.operator,
            "/v1/user/operations/G/missions/none/ledger"
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(audits(&served, "run.ledger.read").len(), 2);
}

#[tokio::test]
async fn a_person_reads_their_own_log_and_another_s_only_with_both_actions_on_the_record() {
    let served = served(AssistantConfig::default()).await;
    let (mut app, ready) = open(&served, &served.operator).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    say(&mut app, "What is the build doing?", None).await;
    let job = take(&served, "hq").await;
    report(
        &served,
        "hq",
        &job,
        Some(&job.job_id),
        vec![AssistantEvent::new(EVENT_ACCEPTED, None)],
    )
    .await;
    logged(&served, &conversation, |rows| !rows.is_empty()).await;
    served
        .registry
        .file_run_context(&ai6::RunContext::new(
            "provider-assistant-1",
            ai6::ContextOwner::Conversation {
                conversation: conversation.clone(),
            },
            "hq",
            "acp",
            ai6::CONTEXT_EVENTS_FORMAT,
            ai6::ContextSource::Events,
            100.0,
            "{\"kind\":\"text\",\"text\":\"Building.\"}\n",
        ))
        .unwrap();
    let log = format!("/v1/user/assistant/conversations/{conversation}/log");
    let context = format!("/v1/user/assistant/conversations/{conversation}/context");

    // Their own: no action, no audit.
    let (status, own) = read_as(&served, &served.operator, &log).await;
    assert_eq!(status, StatusCode::OK, "{own}");
    assert_eq!(own["person"], "operator-007");
    assert_eq!(own["entries"][0]["text"], "What is the build doing?");
    let (status, contexts) = read_as(&served, &served.operator, &context).await;
    assert_eq!(status, StatusCode::OK, "{contexts}");
    assert_eq!(contexts["contexts"][0]["source"], "events");
    assert_eq!(
        contexts["contexts"][0]["format"],
        ai6::CONTEXT_EVENTS_FORMAT
    );
    let mine = "/v1/user/assistant/conversations";
    let (status, listed) = read_as(&served, &served.operator, mine).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        listed["conversations"][0]["conversation"],
        conversation.as_str()
    );
    assert!(audits(&served, "assistant.log.read").is_empty());

    // Someone without the actions finds nothing, and nothing is audited.
    let operators = "/v1/user/assistant/conversations?person=operator-007";
    for token in [&served.member, &served.viewer] {
        assert_eq!(read_as(&served, token, &log).await.0, StatusCode::NOT_FOUND);
        assert_eq!(
            read_as(&served, token, &context).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            read_as(&served, token, operators).await.0,
            StatusCode::FORBIDDEN
        );
    }
    let (_, theirs) = read_as(&served, &served.member, mine).await;
    assert_eq!(
        theirs["conversations"],
        json!([]),
        "their own list is empty"
    );
    assert!(audits(&served, "assistant.log.read").is_empty());

    // With audit.read and run.context on config:assistant, it is read and audited.
    let (status, read) = read_as(&served, &served.admin, &log).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read["entries"], own["entries"]);
    assert_eq!(
        read_as(&served, &served.admin, &context).await.0,
        StatusCode::OK
    );
    let everyone = "/v1/user/assistant/conversations?everyone=true";
    let (status, listed) = read_as(&served, &served.admin, everyone).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["conversations"][0]["person"], "operator-007");
    let read = audits(&served, "assistant.log.read");
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].actor, "admin-007");
    assert_eq!(read[0].resource.as_deref(), Some("config:assistant"));
    assert_eq!(read[0].target, format!("operator-007 {conversation}"));
    assert_eq!(audits(&served, "assistant.context.read").len(), 1);
    assert_eq!(audits(&served, "assistant.log.list").len(), 1);
}

#[tokio::test]
async fn a_conversation_past_its_budget_refuses_the_next_message_with_the_reason() {
    let mut limits = AssistantLimits::default();
    limits.conversation_cost_micro_usd = Limit::at(1_000_000);
    let served = served(AssistantConfig::default().with_limits(limits).unwrap()).await;
    let (mut app, _) = open(&served, &served.operator).await;
    say(&mut app, "Summarize the board.", None).await;
    let job = take(&served, "hq").await;
    report(
        &served,
        "hq",
        &job,
        Some(&job.job_id),
        vec![AssistantEvent::new(EVENT_ACCEPTED, None)],
    )
    .await;
    let spent = AssistantReport {
        route: None,
        run: Some(AssistantRun {
            account: None,
            model: None,
            tokens: Some(4_000_000),
            cost_micro_usd: Some(1_250_000),
        }),
        station_id: "hq".to_owned(),
        conversation_id: job.conversation_id.clone(),
        job_id: None,
        run_id: Some("provider-spent".to_owned()),
        events: vec![
            AssistantEvent::new(EVENT_TEXT, Some("Done.".to_owned())),
            AssistantEvent::new(EVENT_COMPLETED, None),
        ],
    };
    let posted = reqwest::Client::new()
        .post(format!("{}/v1/station/assistant/reports", served.base))
        .bearer_auth(STATION_TOKEN)
        .json(&spent)
        .send()
        .await
        .unwrap();
    assert_eq!(posted.status(), StatusCode::NO_CONTENT);
    receive_until(&mut app, |frame| {
        frame["type"] == "busy" && frame["busy"] == false
    })
    .await;
    say(&mut app, "And again.", None).await;
    let frames = receive_until(&mut app, |frame| frame["type"] == "error").await;
    let refused = frames.last().unwrap();
    assert_eq!(refused["code"], "budget", "{refused}");
    let words = refused["message"].as_str().unwrap();
    assert!(words.contains("$1.25 of $1.00"), "{words}");
    assert!(nothing_for(&served, "hq").await, "no job was queued");
}

#[tokio::test]
async fn a_conversation_over_its_budget_is_still_refused_after_the_gateway_restarts() {
    let mut limits = AssistantLimits::default();
    limits.conversation_cost_micro_usd = Limit::at(1_000_000);
    let config = || {
        AssistantConfig::default()
            .with_limits(limits.clone())
            .unwrap()
    };
    let served = served(config()).await;
    let (mut app, ready) = open(&served, &served.operator).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    say(&mut app, "Summarize the board.", None).await;
    let job = take(&served, "hq").await;
    report(
        &served,
        "hq",
        &job,
        Some(&job.job_id),
        vec![AssistantEvent::new(EVENT_ACCEPTED, None)],
    )
    .await;
    let spent = AssistantReport {
        route: None,
        run: Some(AssistantRun {
            account: None,
            model: None,
            tokens: Some(4_000_000),
            cost_micro_usd: Some(1_250_000),
        }),
        station_id: "hq".to_owned(),
        conversation_id: conversation.clone(),
        job_id: None,
        run_id: Some("provider-spent".to_owned()),
        events: vec![
            AssistantEvent::new(EVENT_TEXT, Some("Done.".to_owned())),
            AssistantEvent::new(EVENT_COMPLETED, None),
        ],
    };
    reqwest::Client::new()
        .post(format!("{}/v1/station/assistant/reports", served.base))
        .bearer_auth(STATION_TOKEN)
        .json(&spent)
        .send()
        .await
        .unwrap();
    receive_until(&mut app, |frame| {
        frame["type"] == "busy" && frame["busy"] == false
    })
    .await;
    logged(&served, &conversation, |rows| {
        rows.iter().any(|row| {
            row.turn
                .as_ref()
                .is_some_and(|turn| turn.cost_micro_usd.is_some())
        })
    })
    .await;
    drop(app);

    let (base, server) = restarted_with(&served, config()).await;
    let (mut app, ready) = reopen(&base, &served.operator, &conversation).await;
    assert_eq!(ready["usage"]["cost_micro_usd"], 1_250_000, "{ready}");
    say(&mut app, "And again.", None).await;
    let frames = receive_until(&mut app, |frame| frame["type"] == "error").await;
    assert_eq!(frames.last().unwrap()["code"], "budget", "{frames:?}");
    server.abort();
}

#[tokio::test]
async fn the_log_is_read_no_further_back_than_the_bound_it_is_given() {
    let served = served(AssistantConfig::default()).await;
    for index in 0..20u32 {
        let row = AssistantLogEntry::new(
            "c-tail",
            "operator-007",
            AssistantLogEvent::Person(None),
            format!("row {index}"),
            1000.0 + f64::from(index),
        );
        served.registry.log_assistant_entry(&row).unwrap();
    }
    let newest = served
        .registry
        .assistant_log_tail("c-tail", ai6::Limit::at(1))
        .unwrap();
    assert_eq!(newest.len(), 1, "the newest is always taken, and no more");
    assert_eq!(newest[0].text, "row 19");
    let all = served
        .registry
        .assistant_log_tail("c-tail", ai6::Limit::UNBOUNDED)
        .unwrap();
    assert_eq!(all.len(), 20);
    assert_eq!(all[0].text, "row 0");
}

#[tokio::test]
async fn version_one_transcript_replies_keep_their_bytes() {
    use ai6::directorates::registry::assistant_log::AssistantLogStore;

    let served = served(AssistantConfig::default()).await;
    let row = r#"{"id":"row-1","conversation":"c-1","person":"operator-007","at":1.0,"kind":"person","text":"Hello"}"#;
    let entry = serde_json::from_str::<AssistantLogEntry>(row).unwrap();
    served.registry.log_assistant_entry(&entry).unwrap();
    served
        .registry
        .file_run_context(&ai6::RunContext::new(
            "run-1",
            ai6::ContextOwner::Conversation {
                conversation: "c-1".to_owned(),
            },
            "worker",
            "claude",
            "claude-code-jsonl",
            ai6::ContextSource::Harness,
            2.0,
            "hello",
        ))
        .unwrap();

    for (tail, fixture) in [
        (
            "log",
            concat!(
                r#"{"conversation":"c-1","person":"operator-007","entries":["#,
                r#"{"id":"row-1","conversation":"c-1","person":"operator-007","at":1.0,"kind":"person","text":"Hello"}]}"#
            ),
        ),
        (
            "context",
            r#"{"conversation":"c-1","person":"operator-007","contexts":[{"run":"run-1","owner":{"kind":"conversation","conversation":"c-1"},"station":"worker","handler":"claude","format":"claude-code-jsonl","source":"harness","filed_at":2.0,"bytes":5,"content":"hello"}]}"#,
        ),
        (
            "",
            r#"{"conversations":[{"conversation":"c-1","person":"operator-007","first_at":1.0,"last_at":1.0,"entries":1,"bytes":99}]}"#,
        ),
    ] {
        let response = reqwest::Client::new()
            .get(if tail.is_empty() {
                format!("{}/v1/user/assistant/conversations", served.base)
            } else {
                format!("{}/v1/user/assistant/conversations/c-1/{tail}", served.base)
            })
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.text().await.unwrap(), fixture);
        let reencoded = match tail {
            "log" => fixture_round_trip::<crate::transcripts::ConversationLog>(fixture),
            "context" => fixture_round_trip::<crate::transcripts::ConversationContexts>(fixture),
            _ => fixture_round_trip::<crate::transcripts::Conversations>(fixture),
        };
        assert_eq!(reencoded, fixture);
    }
}

fn fixture_round_trip<T: serde::de::DeserializeOwned + serde::Serialize>(fixture: &str) -> String {
    serde_json::to_string(&serde_json::from_str::<T>(fixture).unwrap()).unwrap()
}
