//! What a conversation on Pool sends the app: the frames of an own-agent conversation grew, and
//! these did not.

use super::*;

/// The frame with what differs from run to run set to a fixed word.
fn scrubbed(mut frame: Value) -> Value {
    if frame.get("conversation").is_some() {
        frame["conversation"] = json!("<id>");
    }
    if let Some(entry) = frame.get_mut("entry") {
        entry["at"] = json!(0);
    }
    frame
}

#[tokio::test]
async fn a_pool_conversation_sends_the_frames_it_always_did() {
    let served = served(AssistantConfig::default()).await;
    let (mut app, ready) = open(&served, &served.operator).await;
    say(&mut app, "hello", None).await;
    let mut seen = vec![ready];
    seen.extend(
        receive_until(&mut app, |frame| {
            frame["type"] == "busy" && frame["busy"] == true
        })
        .await,
    );
    let frames = Value::Array(seen.into_iter().map(scrubbed).collect());
    let recorded: Value = serde_json::from_str(include_str!("fixtures/pool_frames.json")).unwrap();
    assert_eq!(
        frames,
        recorded,
        "a Pool conversation's frames changed:\n{}",
        serde_json::to_string_pretty(&frames).unwrap()
    );
}
