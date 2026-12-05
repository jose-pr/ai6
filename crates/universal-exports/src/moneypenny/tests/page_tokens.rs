//! The token a page gives an agent it speaks to itself (`POST /v1/user/assistant/mcp-tokens`):
//! bound to one conversation of the person's, short lived, withdrawn on request, and never the
//! person's sign-in.

use ai6::wire::mcp_tokens::{McpToken, McpTokenRequest, McpTokenRevoked};

use super::links::{own_agent_config, route};
use super::*;

async fn mint(served: &Served, bearer: &str, conversation: &str) -> reqwest::Response {
    reqwest::Client::new()
        .post(route(served, "/v1/user/assistant/mcp-tokens"))
        .bearer_auth(bearer)
        .json(&McpTokenRequest {
            conversation: conversation.to_owned(),
        })
        .send()
        .await
        .unwrap()
}

async fn revoke(served: &Served, bearer: &str, id: &str) -> reqwest::Response {
    reqwest::Client::new()
        .delete(route(
            served,
            &format!("/v1/user/assistant/mcp-tokens/{id}"),
        ))
        .bearer_auth(bearer)
        .send()
        .await
        .unwrap()
}

async fn conversation_of(served: &Served, bearer: &str) -> (Socket, String) {
    let (socket, ready) = open(served, bearer).await;
    let id = ready["conversation"].as_str().unwrap().to_owned();
    (socket, id)
}

async fn listed(served: &Served, token: &str) -> u16 {
    mcp(served, token, "tools/list", json!({}))
        .await
        .status()
        .as_u16()
}

#[tokio::test]
async fn a_token_serves_the_conversation_it_was_asked_for_and_is_not_the_sign_in() {
    let served = served(AssistantConfig::default()).await;
    served.assistant.set_mcp_origin("https://unex.example");
    let (_socket, conversation) = conversation_of(&served, &served.operator).await;

    let response = mint(&served, &served.operator, &conversation).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let minted: McpToken = response.json().await.unwrap();
    assert_ne!(minted.token, served.operator, "never the sign-in bearer");
    assert_eq!(minted.url, "https://unex.example/v1/moneypenny/mcp");
    let lasts = minted.expires_at - now();
    assert!((295.0..=301.0).contains(&lasts), "{lasts}");

    // It opens her MCP as that conversation's person, and as an own agent: the proposing tools.
    assert_eq!(listed(&served, &minted.token).await, 200);
    let granted = served.assistant.grant(&minted.token).unwrap();
    assert_eq!(granted.conversation_id, conversation);
    assert_eq!(granted.person_id, "operator-007");
    let tools = mcp(&served, &minted.token, "tools/list", json!({}))
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "board"),
        "{tools}"
    );
    assert_eq!(
        call_tool(&served, &minted.token, "board", json!({})).await["isError"],
        false
    );

    // The audit says who minted for which conversation, and never the token.
    let minted_audit = audits(&served, "moneypenny.own_agent.token_minted");
    assert_eq!(minted_audit.len(), 1);
    assert!(minted_audit[0].target.contains(&conversation));
    assert!(!minted_audit[0].target.contains(&minted.token));
    assert_eq!(audits(&served, "moneypenny.own_agent.mcp").len(), 1);
}

#[tokio::test]
async fn another_person_s_conversation_and_an_unknown_one_are_refused() {
    let served = served(AssistantConfig::default()).await;
    let (_socket, conversation) = conversation_of(&served, &served.operator).await;
    // The administrator holds `assistant.own_agent`, and the conversation is not theirs.
    let refused = mint(&served, &served.admin, &conversation).await;
    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
    let unknown = mint(&served, &served.operator, "conversation-nope").await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    // Without the action, not even their own conversation gets one.
    let (_socket, theirs) = conversation_of(&served, &served.viewer).await;
    let forbidden = mint(&served, &served.viewer, &theirs).await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        mint(&served, "not-a-sign-in", &conversation).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert!(audits(&served, "moneypenny.own_agent.token_minted").is_empty());
}

#[tokio::test]
async fn a_token_lapses_after_page_token_ttl_and_a_revoked_one_is_refused() {
    let served = served(own_agent_config(json!({"page_token_ttl": 60}))).await;
    let (_socket, conversation) = conversation_of(&served, &served.operator).await;
    let first: McpToken = mint(&served, &served.operator, &conversation)
        .await
        .json()
        .await
        .unwrap();
    let lasts = first.expires_at - now();
    assert!((55.0..=61.0).contains(&lasts), "{lasts}");
    let second: McpToken = mint(&served, &served.operator, &conversation)
        .await
        .json()
        .await
        .unwrap();
    assert_ne!(first.id, second.id);

    // Another person cannot withdraw it; its owner can, once.
    assert_eq!(
        revoke(&served, &served.admin, &first.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(listed(&served, &first.token).await, 200);
    let gone = revoke(&served, &served.operator, &first.id).await;
    assert_eq!(gone.status(), StatusCode::OK);
    assert_eq!(gone.json::<McpTokenRevoked>().await.unwrap().id, first.id);
    assert_eq!(listed(&served, &first.token).await, 401);
    assert_eq!(
        revoke(&served, &served.operator, &first.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(listed(&served, &second.token).await, 200);
    assert_eq!(
        audits(&served, "moneypenny.own_agent.token_revoked").len(),
        1
    );

    // Past its life the other is refused too.
    {
        let mut desk = served.assistant.desk();
        for grant in desk.tokens.values_mut() {
            grant.expires_at = now() - 1.0;
        }
    }
    assert_eq!(listed(&served, &second.token).await, 401);
}

#[tokio::test]
async fn a_conversation_holds_page_tokens_up_to_the_cap_and_the_oldest_goes() {
    let served = served(own_agent_config(json!({"page_tokens": 2}))).await;
    let (_socket, conversation) = conversation_of(&served, &served.operator).await;
    let mut tokens = Vec::new();
    for _ in 0..3 {
        let minted: McpToken = mint(&served, &served.operator, &conversation)
            .await
            .json()
            .await
            .unwrap();
        // Each mints a later expiry than the one before it.
        tokio::time::sleep(Duration::from_millis(5)).await;
        tokens.push(minted);
    }
    assert_eq!(listed(&served, &tokens[0].token).await, 401);
    assert_eq!(listed(&served, &tokens[1].token).await, 200);
    assert_eq!(listed(&served, &tokens[2].token).await, 200);
}

#[tokio::test]
async fn a_page_token_is_no_station_s_and_leaves_a_pool_conversation_s_token_alone() {
    let served = served(AssistantConfig::default()).await;
    let (_socket, conversation) = conversation_of(&served, &served.operator).await;
    let minted: McpToken = mint(&served, &served.operator, &conversation)
        .await
        .json()
        .await
        .unwrap();
    // A job for a Station issues a token of its own; the page's token is not taken by it.
    let config = served.assistant.config();
    let issued = served
        .assistant
        .issue_token(&conversation, "worker", &config)
        .unwrap();
    assert_ne!(issued.0, minted.token);
    assert_eq!(listed(&served, &minted.token).await, 200);
    assert_eq!(listed(&served, &issued.0).await, 200);
    let granted = served.assistant.grant(&minted.token).unwrap();
    assert!(granted.station.starts_with(PAGE_STATION));
}

#[tokio::test]
async fn a_page_token_publishes_and_deletes_only_as_proposals_the_person_confirms() {
    let served = served(AssistantConfig::default()).await;
    let (_socket, conversation) = conversation_of(&served, &served.operator).await;
    let minted: McpToken = mint(&served, &served.operator, &conversation)
        .await
        .json()
        .await
        .unwrap();
    let pages = served.gateway.pages.clone().unwrap();

    // A new page waits as a draft: nothing is published by the agent itself.
    let proposed = call_tool(
        &served,
        &minted.token,
        "publish_page",
        json!({"kind": "file", "title": "Notes", "content": "x", "format": "text"}),
    )
    .await;
    assert!(said(&proposed).contains("Proposed as page"), "{proposed}");
    assert!(pages.of("operator-007").is_empty());

    // A Station's harness publishes at once; the page token cannot delete what it made.
    let config = served.assistant.config();
    let (station_token, _) = served
        .assistant
        .issue_token(&conversation, "worker", &config)
        .unwrap();
    let made = call_tool(
        &served,
        &station_token,
        "publish_page",
        json!({"kind": "file", "title": "Made", "content": "x", "format": "text"}),
    )
    .await;
    let id = published_id(&made);
    assert_eq!(pages.of("operator-007").len(), 1);
    let deleted = call_tool(&served, &minted.token, "unpublish_page", json!({"id": id})).await;
    assert!(said(&deleted).contains("Proposed deleting"), "{deleted}");
    assert_eq!(pages.of("operator-007").len(), 1, "{deleted}");
}

#[tokio::test]
async fn a_page_token_stops_working_when_the_person_loses_the_own_agent_action() {
    let served = served(AssistantConfig::default()).await;
    let (_socket, conversation) = conversation_of(&served, &served.operator).await;
    let minted: McpToken = mint(&served, &served.operator, &conversation)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(listed(&served, &minted.token).await, 200);

    served
        .denied
        .lock()
        .unwrap()
        .push("assistant.own_agent@operator-007".to_owned());
    assert_eq!(listed(&served, &minted.token).await, 401);
    let refused = mcp(
        &served,
        &minted.token,
        "tools/call",
        json!({"name": "board", "arguments": {}}),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

    // The action back, the same token (it did not lapse) serves again.
    served.denied.lock().unwrap().clear();
    assert_eq!(listed(&served, &minted.token).await, 200);
}
