//! What a proposal reads before the person is asked: the request as the route would see it, so
//! the card shows what confirming does and not only what she wrote. Every read is the person's
//! own, through the gateway's routes; a proposal whose preview cannot be made is not recorded.

use axum::http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use super::{Call, Draft};
use crate::Gateway;
use crate::moneypenny::gateway_limits;
use crate::moneypenny::tools::{self, Outcome};

/// Why nothing was proposed, for her to tell the person.
fn refused(why: impl std::fmt::Display) -> Outcome {
    Outcome::error(format!("Nothing was proposed: {why}"))
}

/// Reads what `draft` shows more of, after the person's rights to it are checked. `input` is
/// the tool's checked input.
pub(crate) async fn prepare(
    gateway: &Gateway,
    bearer: &str,
    tool: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    match tool {
        "propose_resources_apply" => apply(gateway, bearer, input, draft).await,
        _ => Ok(()),
    }
}

/// Asks the route as the person: its status and answer, or why it could not be asked.
async fn ask(
    gateway: &Gateway,
    bearer: &str,
    method: Method,
    path: String,
    body: Option<Value>,
) -> Result<(StatusCode, Value), Outcome> {
    tools::route(gateway, bearer, &Call { method, path, body })
        .await
        .map_err(|error| refused(format!("the request to AI6 failed: {error}")))
}

/// `propose_resources_apply`: runs the apply as a dry run and puts what each record would come to
/// and what it loosens into the summary. The records must be few enough to read.
async fn apply(
    gateway: &Gateway,
    bearer: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let records = input
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let limits = gateway_limits(gateway);
    if !limits.apply_records.allows(records.len()) {
        return Err(Outcome::error(format!(
            "INVALID_INPUT: an apply holds at most {} records, and this holds {}; propose \
             fewer at a time",
            limits.apply_records,
            records.len()
        )));
    }
    let (status, value) = ask(
        gateway,
        bearer,
        Method::POST,
        draft.call.path.clone(),
        Some(json!({"records": records, "dry_run": true})),
    )
    .await?;
    if status == StatusCode::UNPROCESSABLE_ENTITY {
        let reason = value
            .get("refused")
            .and_then(Value::as_str)
            .unwrap_or("no reason given");
        return Err(refused(format!(
            "the roster would refuse these records: {reason}"
        )));
    }
    if !status.is_success() {
        return Err(Outcome::error(tools::refusal(
            status,
            &value,
            limits.result_chars,
        )));
    }
    let came_to: Vec<String> = value
        .get("records")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|record| {
            let word = |name| record.get(name).and_then(Value::as_str).unwrap_or("?");
            format!("{}/{}: {}", word("kind"), word("key"), word("change"))
        })
        .collect();
    // What the draft already named of her own settings, and what the route adds.
    let mut weakens: Vec<String> = draft
        .summary
        .split_once(". Weakens: ")
        .map(|(_, named)| named.split("; ").map(str::to_owned).collect())
        .unwrap_or_default();
    for line in value
        .get("weakened")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !weakens.iter().any(|named| named == line) {
            weakens.push(line.to_owned());
        }
    }
    draft.summary = format!(
        "Apply {} roster records at once ({})",
        records.len(),
        came_to.join("; ")
    );
    if !weakens.is_empty() {
        draft
            .summary
            .push_str(&format!(". Weakens: {}", weakens.join("; ")));
    }
    Ok(())
}
