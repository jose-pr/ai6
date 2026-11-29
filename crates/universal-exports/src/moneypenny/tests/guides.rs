//! Her guides as MCP prompts and resources: read only, on every conversation, and nothing
//! outside the list.

use std::collections::BTreeSet;

use super::*;

async fn rpc(served: &Served, token: &str, method: &str, params: Value) -> Value {
    mcp(served, token, method, params)
        .await
        .json::<Value>()
        .await
        .unwrap()
}

#[tokio::test]
async fn the_guides_are_prompts_and_resources_a_harness_may_read_and_nothing_else_is() {
    let served = served(AssistantConfig::default()).await;
    let (_app, job) = accepted(&served, &served.viewer, "Hello.").await;
    let token = &job.mcp_token;

    let initialized = rpc(
        &served,
        token,
        "initialize",
        json!({"protocolVersion": "2025-06-18"}),
    )
    .await;
    let capabilities = &initialized["result"]["capabilities"];
    assert_eq!(capabilities["prompts"]["listChanged"], false);
    assert_eq!(capabilities["resources"]["subscribe"], false);

    let listed = rpc(&served, token, "prompts/list", json!({})).await;
    let names: Vec<&str> = listed["result"]["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|prompt| prompt["name"].as_str().unwrap())
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted);
    let topics: BTreeSet<&str> = super::super::guide::GUIDES
        .iter()
        .map(|(topic, _)| *topic)
        .collect();
    assert_eq!(names.iter().copied().collect::<BTreeSet<_>>(), topics);

    let got = rpc(&served, token, "prompts/get", json!({"name": "missions"})).await;
    let text = got["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert_eq!(Some(text), super::super::guide::guide("missions"));
    assert!(!text.starts_with("---"));
    let unknown = rpc(&served, token, "prompts/get", json!({"name": "secrets"})).await;
    assert_eq!(unknown["error"]["code"], -32602);

    let resources = rpc(&served, token, "resources/list", json!({})).await;
    let uris: Vec<&str> = resources["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|resource| resource["uri"].as_str().unwrap())
        .collect();
    assert_eq!(uris.len(), topics.len());
    for uri in &uris {
        let read = rpc(&served, token, "resources/read", json!({"uri": uri})).await;
        let contents = &read["result"]["contents"][0];
        assert_eq!(contents["uri"], *uri);
        assert_eq!(contents["mimeType"], "text/markdown");
        assert!(!contents["text"].as_str().unwrap().is_empty(), "{uri}");
    }
    for refused in [
        "ai6-guide://secrets",
        "ai6-guide://../../etc/passwd",
        "file:///etc/passwd",
        "ai6-guide://",
        "",
    ] {
        let read = rpc(&served, token, "resources/read", json!({"uri": refused})).await;
        assert_eq!(read["error"]["code"], -32002, "{refused}: {read}");
    }

    // Only a token a job carried reads them.
    let anonymous = mcp(&served, "made-up", "prompts/list", json!({})).await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}
