//! The page links the charges and sleepers tools add to each listed item, as fixed JSON.

use super::*;

fn shaped(name: &str, input: Value, listed: Value) -> Value {
    let call = ToolCall::raw(name, serde_json::from_value(input).unwrap());
    let tool = read_tools().iter().find(|tool| tool.name == name).unwrap();
    let post = tool
        .prepare(&call, routes::Limits::default())
        .unwrap()
        .post
        .unwrap();
    post(listed)
}

#[test]
fn listed_items_link_to_their_pages_as_the_fixture_records() {
    let long = "x".repeat(600);
    let charges = shaped(
        "charges",
        json!({}),
        json!([
            {"scope": "m"},
            {"scope": "operation:G", "state": "idle"},
            {"scope": "station:S1"},
            {"scope": "operation:G/1"},
            {"scope": format!("operation:{long}")},
            {"scope": 7},
            {"state": "no scope"},
        ]),
    );
    let sleepers = shaped(
        "sleepers",
        json!({"operation_id": "G"}),
        json!({"checked": 1, "sleepers": [
            {"name": "nap", "title": "Nightly"},
            {"name": "a b"},
            {"name": 7},
            {"name": null},
            {"title": "nameless"},
            {"name": long},
        ]}),
    );
    let text = format!(
        "{}\n{}\n",
        serde_json::to_string_pretty(&charges).unwrap(),
        serde_json::to_string_pretty(&sleepers).unwrap()
    );
    assert_eq!(
        text,
        include_str!("../../../tests/fixtures/shaped_links.txt"),
        "{text}"
    );
}
