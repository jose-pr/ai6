//! What a proposal reads before the person is asked: the request as the route would see it, so
//! the card shows what confirming does and not only what she wrote. Every read is the person's
//! own, through the gateway's routes; a proposal whose preview cannot be made is not recorded.

use axum::http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use super::{Call, Draft, Guard};
use crate::Gateway;
use crate::moneypenny::gateway_limits;
use crate::moneypenny::tools::{self, Outcome};

/// Why nothing was proposed, for her to tell the person.
fn refused(why: impl std::fmt::Display) -> Outcome {
    Outcome::error(format!("Nothing was proposed: {why}"))
}

/// Reads what `draft` shows more of, after the person's rights to it are checked. `input` is
/// the tool's checked input. The guard, when there is one, is what must still hold when the
/// person confirms ([`recheck`]).
pub(crate) async fn prepare(
    gateway: &Gateway,
    bearer: &str,
    tool: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<Option<Guard>, Outcome> {
    match tool {
        "propose_resources_apply" => apply(gateway, bearer, input, draft).await.map(|()| None),
        "propose_green_ink" => green_ink(gateway, bearer, input, draft).await.map(Some),
        _ => Ok(None),
    }
}

/// Whether what the person was shown still holds: the request a [`Guard`] names reads as it did
/// when the proposal was made. The text is why not.
pub(crate) async fn recheck(gateway: &Gateway, bearer: &str, guard: &Guard) -> Result<(), String> {
    match guard {
        Guard::GreenInk {
            operation,
            request,
            digest,
        } => {
            let now = read_request(gateway, bearer, operation, request).await?;
            if now.digest == *digest {
                Ok(())
            } else {
                Err(format!(
                    "Green ink request {request} is not what the proposal showed any more (it \
                     was decided, expired, reopened or asked again). Nothing was signed; ask for \
                     a new proposal."
                ))
            }
        }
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

/// A green ink request as the person is shown it: who asks for which step on what, in which
/// Mission, and a digest of everything the gateway said of it.
struct Seen {
    agent: String,
    kind: String,
    target: String,
    mission: String,
    /// When it expires undecided, as Unix seconds, when the route said.
    expires_at: Option<f64>,
    /// The options the Agent offered: ID, title and target.
    options: Vec<(String, String, String)>,
    digest: String,
}

/// A string field of `value`, empty when it has none.
fn field(value: &Value, name: &str) -> String {
    value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Reads green ink request `request` of `operation` as the person: among the requests waiting
/// for a decision first, else as the document the route serves of any request, decided or not.
async fn read_request(
    gateway: &Gateway,
    bearer: &str,
    operation: &str,
    request: &str,
) -> Result<Seen, String> {
    let base = format!("/v1/user/operations/{}/green-ink", tools::encode(operation));
    let chars = gateway_limits(gateway).result_chars;
    let get = |path: String| async move {
        let call = Call {
            method: Method::GET,
            path,
            body: None,
        };
        match tools::route(gateway, bearer, &call).await {
            Ok((status, value)) if status.is_success() => Ok(value),
            Ok((status, value)) => Err(tools::refusal(status, &value, chars)),
            Err(error) => Err(format!("The request to AI6 failed: {error}")),
        }
    };
    let waiting = get(base.clone()).await?;
    if let Some(found) = waiting
        .as_array()
        .into_iter()
        .flatten()
        .find(|found| found.get("id").and_then(Value::as_str) == Some(request))
    {
        let options = found
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|option| {
                (
                    field(option, "id"),
                    field(option, "title"),
                    field(option, "target"),
                )
            })
            .collect();
        return Ok(Seen {
            agent: field(found, "agent"),
            kind: field(&found["scope"], "kind"),
            target: field(&found["scope"], "target"),
            mission: field(found, "mission"),
            expires_at: found.get("expires_at").and_then(Value::as_f64),
            options,
            digest: crate::moneypenny::digest(&found.to_string()),
        });
    }
    let document = get(format!("{base}/{}/document", tools::encode(request))).await?;
    let markdown = document
        .get("markdown")
        .and_then(Value::as_str)
        .ok_or("The request has no document.")?;
    let front: Map<String, Value> = markdown
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---"))
        .map(|(front, _)| front)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(": ")?;
            let value = serde_json::from_str(value).unwrap_or_else(|_| json!(value));
            Some((key.trim().to_owned(), value))
        })
        .collect();
    let front = Value::Object(front);
    Ok(Seen {
        agent: field(&front, "agent"),
        kind: field(&front, "step"),
        target: field(&front, "target"),
        mission: field(&front, "mission"),
        expires_at: front.get("expires_at").and_then(Value::as_f64),
        options: Vec::new(),
        digest: crate::moneypenny::digest(markdown),
    })
}

/// `propose_green_ink`: reads the request and puts what the Green ink dialog shows into the
/// summary: the Agent, the step and its target (the chosen option's title and target when it
/// offers options), the Mission, when it expires and how long an approval or reopening lasts.
async fn green_ink(
    gateway: &Gateway,
    bearer: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<Guard, Outcome> {
    let text = |name| input.get(name).and_then(Value::as_str).unwrap_or_default();
    let (operation, request, change) = (text("operation_id"), text("request_id"), text("change"));
    let seen = read_request(gateway, bearer, operation, request)
        .await
        .map_err(refused)?;
    let body = draft.call.body.clone().unwrap_or_default();
    let target = match body.get("option").and_then(Value::as_str) {
        Some(option) => {
            let (_, title, target) = seen
                .options
                .iter()
                .find(|(id, _, _)| id == option)
                .ok_or_else(|| refused(format!("the request offers no option {option:?}")))?;
            format!("{title} ({target})")
        }
        None => seen.target.clone(),
    };
    for shown in [&seen.agent, &seen.kind, &target, &seen.mission] {
        super::hidden_characters(&Value::String(shown.clone()), "the request").map_err(|why| {
            refused(format!(
                "{why}, so it cannot be shown whole; the person reads it in the app"
            ))
        })?;
    }
    let step = format!(
        "{} {} {target} in Mission {}",
        seen.agent, seen.kind, seen.mission
    );
    let lasts = |name: &str, otherwise: &str| match body.get(name).and_then(Value::as_u64) {
        Some(seconds) => format!("{seconds} seconds"),
        None => otherwise.to_owned(),
    };
    let mut summary = match change {
        "approve" => format!(
            "Sign in green ink: let {step}. The approval lasts {}",
            lasts("expires_in_secs", "the Operation's default lifetime")
        ),
        "answer" => format!("Answer the form of {step}"),
        "reject" => format!("Refuse {step}"),
        "rework" => format!("Send {step} back to the Agent to rework"),
        "say" => format!("Say to the Agent about {step}; the request stays pending"),
        "rearm" => format!(
            "Open {step} again; it waits {}",
            lasts("expires_in_secs", "as long as it first waited")
        ),
        "revoke" => format!("Revoke the approval of {step}"),
        _ => return Err(refused("unknown change")),
    };
    if let Some(at) = seen.expires_at {
        summary.push_str(&format!(". The request expires at Unix time {at:.0}"));
    }
    summary.push_str(&format!(
        " (request {request}, Operation {operation}; {change}: {body})"
    ));
    draft.summary = summary;
    Ok(Guard::GreenInk {
        operation: operation.to_owned(),
        request: request.to_owned(),
        digest: seen.digest,
    })
}
