//! What a proposal shows the person before they confirm it: the kinds a tool may reach, what
//! the request would do, and what must still hold when they confirm.

use super::*;

fn write_tool(name: &str) -> &'static super::super::actions::WriteTool {
    super::super::actions::write_tools()
        .iter()
        .find(|tool| tool.name == name)
        .unwrap()
}

/// The proposals among the frames of a finished turn, oldest first.
fn proposals_in(frames: &[Value]) -> Vec<Value> {
    frames
        .iter()
        .filter(|frame| frame["type"] == "entry" && frame["entry"]["role"] == "proposal")
        .map(|frame| frame["entry"]["data"].clone())
        .collect()
}

/// The text of a tool call's answer.
fn said(answer: &Value) -> &str {
    answer["content"][0]["text"].as_str().unwrap_or_default()
}

#[test]
fn an_apply_takes_the_kinds_a_roster_edit_takes_and_no_other() {
    let apply = write_tool("propose_resources_apply");
    let current = ai6::AssistantSettings::default();
    for refused in [
        json!({"records": [{"kind": "secrets", "key": "k", "definition": {}}]}),
        json!({"records": [{"kind": "agents", "key": "a", "definition": {}},
                           {"kind": "unex", "key": "unex", "definition": {}}]}),
        json!({"records": [{"kind": "secret_providers", "key": "k", "definition": {}}]}),
        json!({"records": [{"kind": "agent", "key": "a", "definition": {}}]}),
        json!({"records": [{"kind": "agents", "key": "a", "definition": {}, "extra": 1}]}),
        json!({"records": [{"kind": "agents", "key": "a", "definition": []}]}),
        json!({"records": [{"kind": "assistant", "key": "moneypenny", "definition": {}}]}),
        json!({"records": [{"kind": "assistant", "key": "settings",
                            "definition": {"unknown": 1}}]}),
        json!({"records": [{"kind": "assistant", "key": "settings",
                            "definition": {"personal_repo": "ext::sh"}}]}),
    ] {
        assert!(
            apply.draft(&refused, "p", Some(&current)).is_err(),
            "{refused}"
        );
    }
    for kind in ["operations", "agents", "roles", "covers"] {
        let input = json!({"records": [{"kind": kind, "key": "k", "definition": {}}]});
        assert!(apply.draft(&input, "p", None).is_ok(), "{kind}");
    }
}

#[test]
fn an_apply_names_what_it_loosens_of_her_own_settings_as_a_roster_edit_does() {
    let apply = write_tool("propose_resources_apply");
    let loose = json!({"records": [
        {"kind": "agents", "key": "a", "definition": {}},
        {"kind": "assistant", "key": "settings", "definition": {"allow_elevated": true}},
    ]});
    let draft = apply
        .draft(&loose, "p", Some(&ai6::AssistantSettings::default()))
        .unwrap();
    assert!(
        draft
            .summary
            .contains("Weakens: assistant.allow_elevated = true"),
        "{}",
        draft.summary
    );
    let unknown = apply.draft(&loose, "p", None).unwrap_err();
    assert!(
        unknown.text.starts_with("Nothing was proposed"),
        "{}",
        unknown.text
    );
}

#[cfg(feature = "cli")]
#[tokio::test]
async fn an_apply_shows_what_each_record_comes_to_and_what_it_loosens_and_stores_nothing() {
    use ai6::{ConfigProvider, ConfigRecord, SqlProvider};

    let directory = tempfile::tempdir().unwrap();
    let location = format!("sqlite:{}", directory.path().join("roster.db").display());
    let source = Arc::new(SqlProvider::open(&location).unwrap());
    source
        .put(
            ConfigRecord::Operation,
            &ai6::ConfigScope::Global,
            "G",
            &json!({"roster": ["007"]}),
        )
        .unwrap();
    source
        .put(
            ConfigRecord::Agent,
            &ai6::ConfigScope::Global,
            "007",
            &json!({"handler": "mock-agent", "priority": 1}),
        )
        .unwrap();
    let served = served_with(
        tuned(|limits| limits.apply_records = ai6::Limit::at(2)),
        Some(source.clone()),
    )
    .await;
    let (mut app, job) = accepted(&served, &served.operator, "Apply these.").await;
    let token = &job.mcp_token;
    let revision = source.revision("").unwrap();

    let mixed = call_tool(
        &served,
        token,
        "propose_resources_apply",
        json!({"records": [
            {"kind": "agents", "key": "008", "definition": {"handler": "mock-agent"}},
            {"kind": "agents", "key": "007",
             "definition": {"handler": "mock-agent", "priority": 5}},
        ]}),
    )
    .await;
    assert_eq!(mixed["isError"], false, "{mixed}");
    let loose = call_tool(
        &served,
        token,
        "propose_resources_apply",
        json!({"records": [
            {"kind": "assistant", "key": "settings", "definition": {"allow_elevated": true}},
        ]}),
    )
    .await;
    assert_eq!(loose["isError"], false, "{loose}");

    // More records than the deployment allows, a kind the roster route serves but she may not
    // propose, and a record the roster would refuse are not proposals.
    let many = call_tool(
        &served,
        token,
        "propose_resources_apply",
        json!({"records": [
            {"kind": "agents", "key": "a1", "definition": {"handler": "mock-agent"}},
            {"kind": "agents", "key": "a2", "definition": {"handler": "mock-agent"}},
            {"kind": "agents", "key": "a3", "definition": {"handler": "mock-agent"}},
        ]}),
    )
    .await;
    assert_eq!(many["isError"], true, "{many}");
    assert!(said(&many).contains("at most 2 records"), "{}", said(&many));
    let secrets = call_tool(
        &served,
        token,
        "propose_resources_apply",
        json!({"records": [{"kind": "secrets", "key": "k", "definition": {}}]}),
    )
    .await;
    assert_eq!(secrets["isError"], true, "{secrets}");
    let bad = call_tool(
        &served,
        token,
        "propose_resources_apply",
        json!({"records": [{"kind": "agents", "key": "009", "definition": {"clearance": "root"}}]}),
    )
    .await;
    assert_eq!(bad["isError"], true, "{bad}");
    assert!(said(&bad).contains("would refuse"), "{}", said(&bad));

    let frames = finish(&served, &mut app, &job).await;
    let proposals = proposals_in(&frames);
    assert_eq!(proposals.len(), 2, "{proposals:?}");
    let shown = proposals[0]["summary"].as_str().unwrap();
    assert!(shown.contains("008: created"), "{shown}");
    assert!(shown.contains("007: changed"), "{shown}");
    let loosened = proposals[1]["summary"].as_str().unwrap();
    assert!(
        loosened.contains("Weakens: assistant.allow_elevated = true"),
        "{loosened}"
    );
    assert_eq!(
        loosened.matches("allow_elevated").count(),
        1,
        "named once: {loosened}"
    );
    assert!(source.load("").unwrap().roster.agent(None, "008").is_err());
    assert_eq!(source.revision("").unwrap(), revision);
}

/// A green ink request of Agent 007 to push `origin/main` in Mission `mission-g`, waiting.
fn waiting(
    served: &Served,
    retry: &str,
    options: Vec<ai6::ApprovalOption>,
) -> ai6::ApprovalRequest {
    let now = crate::unix_timestamp().ok().unwrap();
    let request = ai6::ApprovalRequest::try_new(
        "G",
        ai6::MissionId::try_new("mission-g").unwrap(),
        ai6::RunId::try_new("run-g").unwrap(),
        "007",
        ai6::ActionScope::try_new("push", "origin/main").unwrap(),
        "Ship the fix.",
        retry,
        &Default::default(),
    )
    .unwrap()
    .with_options(options)
    .expiring(now, Duration::from_secs(3600));
    served.registry.request_approval(&request).unwrap();
    request
}

#[tokio::test]
async fn a_green_ink_proposal_shows_what_the_dialog_shows_and_is_refused_for_what_is_not_there() {
    let served = served(AssistantConfig::default()).await;
    let request = waiting(
        &served,
        "a",
        vec![ai6::ApprovalOption::new(
            "safe",
            "Push the reviewed branch",
            "detail",
            "origin/review",
        )],
    );
    let (mut app, job) = accepted(&served, &served.operator, "Decide.").await;
    let token = &job.mcp_token;
    let approve = call_tool(
        &served,
        token,
        "propose_green_ink",
        json!({"operation_id": "G", "request_id": request.id, "change": "approve",
               "body": {"option": "safe", "expires_in_secs": 600, "note": "ok"}}),
    )
    .await;
    assert_eq!(approve["isError"], false, "{approve}");
    let reject = call_tool(
        &served,
        token,
        "propose_green_ink",
        json!({"operation_id": "G", "request_id": request.id, "change": "reject"}),
    )
    .await;
    assert_eq!(reject["isError"], false, "{reject}");
    for refused in [
        json!({"operation_id": "G", "request_id": request.id, "change": "approve",
               "body": {"option": "nothing"}}),
        json!({"operation_id": "G", "request_id": "green-ink-not-there", "change": "approve"}),
    ] {
        let answer = call_tool(&served, token, "propose_green_ink", refused).await;
        assert_eq!(answer["isError"], true, "{answer}");
    }
    let frames = finish(&served, &mut app, &job).await;
    let proposals = proposals_in(&frames);
    assert_eq!(proposals.len(), 2, "{proposals:?}");
    let approving = proposals[0]["summary"].as_str().unwrap();
    for shown in [
        "007 push Push the reviewed branch (origin/review) in Mission mission-g",
        "600 seconds",
        "expires at Unix time",
    ] {
        assert!(approving.contains(shown), "{shown}: {approving}");
    }
    let refusing = proposals[1]["summary"].as_str().unwrap();
    assert!(
        refusing.starts_with("Refuse 007 push origin/main in Mission mission-g"),
        "{refusing}"
    );
}

#[tokio::test]
async fn a_green_ink_proposal_is_signed_only_while_the_request_is_what_the_person_was_shown() {
    let served = served(AssistantConfig::default()).await;
    let steady = waiting(&served, "steady", Vec::new());
    let moved = waiting(&served, "moved", Vec::new());
    let (mut app, job) = accepted(&served, &served.operator, "Decide.").await;
    for request in [&steady, &moved] {
        let proposed = call_tool(
            &served,
            &job.mcp_token,
            "propose_green_ink",
            json!({"operation_id": "G", "request_id": request.id, "change": "approve"}),
        )
        .await;
        assert_eq!(proposed["isError"], false, "{proposed}");
    }
    let frames = finish(&served, &mut app, &job).await;
    let proposals = proposals_in(&frames);
    // Another person's decision lands between the proposal and the Confirm.
    let rejected = reqwest::Client::new()
        .post(format!(
            "{}/v1/user/operations/G/green-ink/{}/reject",
            served.base, moved.id
        ))
        .bearer_auth(&served.operator)
        .json(&json!({"reason": "no"}))
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::OK);
    for (proposal, outcome) in [(&proposals[1], "failed"), (&proposals[0], "done")] {
        app.send(WsMessage::Text(
            json!({"type": "confirm", "proposal": proposal["id"]})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let frames = receive_until(&mut app, |frame| {
            frame["type"] == "proposal"
                && frame["proposal"]["status"] != "pending"
                && frame["proposal"]["status"] != "confirming"
        })
        .await;
        let settled = proposal_of(&frames);
        assert_eq!(settled["status"], outcome, "{settled}");
        if outcome == "failed" {
            assert!(
                settled["result"]
                    .as_str()
                    .unwrap()
                    .contains("not what the proposal showed"),
                "{settled}"
            );
        }
    }
    // Only the request that held was signed, and only it was audited as confirmed.
    assert_eq!(audits(&served, "green_ink.approved").len(), 1);
    assert_eq!(audits(&served, "moneypenny.confirmed").len(), 1);
}
