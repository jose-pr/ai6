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

/// The text of `listed` after the read tool `name` shaped it, as it is shown to her.
fn shaped_text(name: &str, input: &str, listed: &str) -> String {
    let call = ToolCall::raw(name, serde_json::from_str(input).unwrap());
    let tool = read_tools().iter().find(|tool| tool.name == name).unwrap();
    let post = tool
        .prepare(&call, routes::Limits::default())
        .unwrap()
        .post
        .unwrap();
    serde_json::to_string_pretty(&post(serde_json::from_str(listed).unwrap())).unwrap()
}

const CHARGES: &str = r#"[
  {"scope":"m","agent":"007","route":{"handler":"claude","model":"opus","routes":2},"configured":true,"station":"S1","held":true,"lease_expires":1700000100.5,"last_wake":1700000000.0,"next_wake":1700003600.0,"context_tokens":1200,"last_turn":"woke for a cable","last_ended":"completed","running":true,"turns_last_hour":2,"can_converse":true,"can_interrupt":false,"pending_messages":3,"pending_messages_more":true},
  {"scope":"operation:G","configured":false,"held":false,"turns_last_hour":0,"can_converse":false,"can_interrupt":false},
  {"scope":"station:S1","route":{"routes":1},"configured":true,"held":false,"turns_last_hour":1,"can_converse":true,"can_interrupt":true},
  {"scope":"operation:G/1","configured":true,"held":false,"turns_last_hour":0,"can_converse":false,"can_interrupt":false}
]"#;

const SLEEPERS: &str = r#"{"operation_id":"G","sleepers":[
  {"name":"nap","title":"Nightly","trigger":"schedule","schedule":"0 3 * * *","on":null,"agent":"007","role":null,"stations":["S1"],"standing":true,"resume":false,"enabled":true,"authorization":"authorized","authorized_by":"alice","next_window":1700003600,"last":{"window":"20261025T0300Z","fired_at":1700000000,"mission_id":"m-1","handle":"nap.1","state":"done","reason":null},"not_fired":null,"run_now_waiting":false},
  {"name":"a b","title":"Spaced","trigger":"event","schedule":"","on":"source:gh:push","agent":null,"role":"reviewer","stations":[],"standing":false,"resume":true,"enabled":false,"authorization":"changed","authorized_by":null,"next_window":null,"last":null,"not_fired":"disabled","run_now_waiting":true}
]}"#;

const MISSIONS: &str = r#"[
  {"operation_id":"G","mission_id":"m1","handle":"first","runs":[{"operation_id":"G","mission_id":"m1","run_id":"r1","state":"failed","reason":null,"sequence":4,"updated_at":10.5,"exposure":["brief:source"],"station_id":"S1","agent":"007"}],"brief":null,"usage":null,"history":[],"revision":3},
  {"operation_id":"G","mission_id":"m2","handle":"second","runs":[{"operation_id":"G","mission_id":"m2","run_id":"r2","state":null,"reason":"green-ink","sequence":0,"updated_at":null,"exposure":[],"station_id":null,"agent":null}],"brief":null,"usage":null,"history":[]},
  {"operation_id":"L","mission_id":"m3","handle":"third","runs":[],"brief":null,"usage":null,"history":[],"pending":null}
]"#;

fn refusal(station: &str, revision: u32) -> String {
    format!(
        r#"{{"id":"config_refused:{station}:{revision}","kind":"config_refused","condition":"current","title":"Station {station} refused a configuration (revision {revision})","detail":"configuration revision {revision}: no","entity":{{"kind":"station","id":"{station}","station_id":"{station}"}},"route":{{"page":"stations","station_id":"{station}","tab":"settings"}},"link":"app:/stations?station_id={station}&tab=settings","scope":"station:{station}","checked_at":1700000000.5,"observed_at":1699999990.0,"revision":"{revision}","editor":{{"page":"stations","station_id":"{station}","section":"configuration"}},"editor_link":"app:/stations?station_id={station}&section=configuration"}}"#
    )
}

fn summary() -> String {
    let blocked = r#"{"id":"blocked_run:G:r1","kind":"blocked_run","condition":"current","title":"Run r1 is blocked","entity":{"kind":"run","id":"r1","operation_id":"G"},"route":{"page":"missions","operation_id":"G","mission_id":"m1"},"link":"app:/missions?operation_id=G&mission_id=m1","scope":"operation:G","checked_at":1700000000.5,"since":1699999000.0}"#;
    format!(
        r#"{{"checked_at":1700000000.5,"scope":{{"kind":"all","operations":["G"],"stations":["worker","other"],"label":"All accessible Operations"}},"items":[{},{},{}],"omitted":0,"coverage":[{{"source":"stations","label":"Stations","status":"checked","checked":["all"],"not_permitted":[],"unavailable":[],"checked_at":1700000000.5}},{{"source":"runs","label":"Runs","status":"partial","checked":["operation:G"],"not_permitted":[],"unavailable":["operation:L"],"checked_at":1700000000.5}},{{"source":"audit","label":"Configuration refusal history","status":"partial","checked":["station:worker"],"not_permitted":["station:other"],"unavailable":["station:far"],"checked_at":1700000000.5}}],"complete":false,"clear":false,"current":3,"unverified":0,"historical":0,"headline":"3 items need attention now in All accessible Operations."}}"#,
        refusal("worker", 78),
        refusal("other", 5),
        blocked
    )
}

#[test]
fn the_replies_the_gateway_gives_are_shaped_as_the_fixture_records() {
    let text = [
        shaped_text("charges", "{}", CHARGES),
        shaped_text("sleepers", r#"{"operation_id":"G"}"#, SLEEPERS),
        shaped_text("missions", r#"{"operation_id":"G"}"#, MISSIONS),
        shaped_text("missions", r#"{"text":"R2","state":["working"]}"#, MISSIONS),
        shaped_text("config_refusals", "{}", &summary()),
        shaped_text(
            "config_refusals",
            r#"{"station_id":"other"}"#,
            &summary(),
        ),
    ]
    .join("\n");
    assert_eq!(
        format!("{text}\n"),
        include_str!("../../../tests/fixtures/shaped_replies.txt"),
        "{text}"
    );
}
