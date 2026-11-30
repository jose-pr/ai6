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
