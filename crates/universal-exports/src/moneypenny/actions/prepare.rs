//! What a proposal reads before the person is asked: the request as the route would see it, so
//! the card shows what confirming does and not only what she wrote. Every read is the person's
//! own, through the gateway's routes; a proposal whose preview cannot be made is not recorded.

use axum::http::{Method, StatusCode};
use serde::Deserialize;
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
        "propose_library_approval" => library_approval(gateway, bearer, draft)
            .await
            .map(|()| None),
        "propose_green_ink" => green_ink(gateway, bearer, input, draft).await.map(Some),
        "propose_key_revoke" => key_revoke(gateway, bearer, input, draft)
            .await
            .map(|()| None),
        "propose_oo_preferences" => oo_preferences(gateway, bearer, draft).await.map(|()| None),
        "propose_agent_link_accept" => agent_link_accept(gateway, bearer, input, draft)
            .await
            .map(|()| None),
        "propose_report_change" => report(gateway, bearer, input, draft).await.map(|()| None),
        "propose_agent_change" => agent_role(gateway, bearer, input, draft)
            .await
            .map(|()| None),
        "propose_compartment_change" => compartment(gateway, bearer, input, draft)
            .await
            .map(|()| None),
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

#[derive(Deserialize)]
struct LibraryPreview {
    applied: bool,
    changes: Vec<String>,
    weakened: Vec<String>,
    record_revision: String,
    publisher: Option<String>,
}

/// Previews the approval as the person. Confirm sends the file, digest and trust they saw,
/// with the preview's revision and publisher for the route to check before it writes.
async fn library_approval(
    gateway: &Gateway,
    bearer: &str,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let (status, value) = ask(
        gateway,
        bearer,
        Method::POST,
        draft.call.path.clone(),
        draft.call.body.clone(),
    )
    .await?;
    if !status.is_success() {
        return Err(refused(tools::refusal(
            status,
            &value,
            gateway_limits(gateway).result_chars,
        )));
    }
    let preview: LibraryPreview = serde_json::from_value(value)
        .map_err(|_| refused("AI6 returned an incomplete library approval preview"))?;
    let body = draft
        .call
        .body
        .as_mut()
        .and_then(Value::as_object_mut)
        .ok_or_else(|| refused("the library approval has no request body"))?;
    if preview.applied
        || preview.record_revision.is_empty()
        || (body.get("trust").and_then(Value::as_str) == Some("publisher")
            && preview.publisher.as_deref().is_none_or(str::is_empty))
    {
        return Err(refused(
            "AI6 returned an incomplete library approval preview",
        ));
    }
    body.insert("confirm".to_owned(), json!(true));
    body.insert("record_revision".to_owned(), json!(preview.record_revision));
    if let Some(publisher) = preview.publisher {
        body.insert("publisher".to_owned(), json!(publisher));
    }
    for change in preview.changes {
        draft.summary.push_str(&format!(" {change}."));
    }
    if !preview.weakened.is_empty() {
        draft.summary.push_str(&format!(
            " Settings that differ from the default: {}.",
            preview.weakened.join(". ")
        ));
    }
    Ok(())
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

/// A value as one short line of a summary.
fn shown(value: &Value) -> String {
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    if text.chars().count() > 160 {
        let cut: String = text.chars().take(160).collect();
        format!("{cut}...")
    } else {
        text
    }
}

/// What each field of `new` comes to against `current` (`None` for a record that is not there
/// yet): `field: old -> new`, the fields that do not differ left out.
fn field_changes(current: Option<&Value>, new: &Map<String, Value>) -> Vec<String> {
    new.iter()
        .filter_map(|(field, value)| {
            let old = current.and_then(|current| current.get(field));
            (old != Some(value)).then(|| {
                format!(
                    "{field}: {} -> {}",
                    old.map_or_else(|| "none".to_owned(), shown),
                    shown(value)
                )
            })
        })
        .collect()
}

/// Reads `path` as the person; `None` for a record that is not there.
async fn read_record(
    gateway: &Gateway,
    bearer: &str,
    path: String,
) -> Result<Option<Value>, Outcome> {
    let (status, value) = ask(gateway, bearer, Method::GET, path, None).await?;
    match status {
        StatusCode::NOT_FOUND => Ok(None),
        status if status.is_success() => Ok(Some(value)),
        status => Err(refused(format!(
            "what this changes could not be read, so it could not be shown: {}",
            tools::refusal(status, &value, gateway_limits(gateway).result_chars)
        ))),
    }
}

/// `propose_report_change` of markings and of an assessment: the Report's title, state and what
/// the change comes to against what it holds now, and whether the markings declassify.
async fn report(
    gateway: &Gateway,
    bearer: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let change = input
        .get("change")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !["mark", "assess"].contains(&change) {
        return Ok(());
    }
    let id = input.get("id").and_then(Value::as_str).unwrap_or_default();
    let report = read_record(
        gateway,
        bearer,
        format!("/v1/reports/{}", tools::encode(id)),
    )
    .await?
    .ok_or_else(|| {
        refused(format!(
            "there is no Report {id:?}, or the person may not read it"
        ))
    })?;
    let title = report
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("untitled");
    let state = report.get("state").and_then(Value::as_str).unwrap_or("?");
    let body = draft
        .call
        .body
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if change == "assess" {
        let lines = field_changes(report.get("assessment"), &body);
        draft.summary = format!(
            "Assess Report {id} \"{title}\" ({state}): {}",
            if lines.is_empty() {
                "nothing differs from its assessment now".to_owned()
            } else {
                lines.join("; ")
            }
        );
        return Ok(());
    }
    let (settings, _) = crate::reports::rules_now(gateway).await.map_err(|_| {
        refused("the report settings could not be read, so the markings could not be judged")
    })?;
    let word =
        |value: &Value, name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
    let list = |value: &Value| -> Vec<String> {
        value
            .get("compartments")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|each| each.as_str().map(str::to_owned))
            .collect()
    };
    let mut lines = Vec::new();
    for name in ["classification", "handling"] {
        let (old, new) = (
            word(&report, name),
            word(&Value::Object(body.clone()), name),
        );
        if old != new {
            lines.push(format!(
                "{name}: {} -> {}",
                old.as_deref().unwrap_or("none"),
                new.as_deref().unwrap_or("none")
            ));
        }
    }
    let new_body = Value::Object(body.clone());
    let (before, after) = (list(&report), list(&new_body));
    let dropped: Vec<&String> = before.iter().filter(|name| !after.contains(name)).collect();
    let added: Vec<&String> = after.iter().filter(|name| !before.contains(name)).collect();
    if !dropped.is_empty() {
        lines.push(format!("compartments removed: {dropped:?}"));
    }
    if !added.is_empty() {
        lines.push(format!("compartments added: {added:?}"));
    }
    let (old_tearline, new_tearline) = (
        report.get("tearline").filter(|each| !each.is_null()),
        body.get("tearline").filter(|each| !each.is_null()),
    );
    if old_tearline != new_tearline {
        lines.push(format!(
            "tearline: {} -> {}",
            old_tearline.map_or_else(|| "none".to_owned(), shown),
            new_tearline.map_or_else(|| "none".to_owned(), shown)
        ));
    }
    let lowered = match (
        settings.rank(word(&report, "classification").as_deref()),
        settings.rank(word(&new_body, "classification").as_deref()),
    ) {
        (Some(old), Some(new)) => new < old,
        _ => false,
    };
    draft.summary = format!(
        "Mark Report {id} \"{title}\": {}",
        if lines.is_empty() {
            "no marking differs from its markings now".to_owned()
        } else {
            lines.join("; ")
        }
    );
    if lowered {
        draft
            .summary
            .push_str(". This DECLASSIFIES it: readers cleared for less may read it");
    }
    if !dropped.is_empty() {
        draft
            .summary
            .push_str(". Removing compartments lets readers who are not read in to them read it");
    }
    Ok(())
}

/// `propose_agent_change` setting a role: what its fields come to against the role now.
async fn agent_role(
    gateway: &Gateway,
    bearer: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    if input.get("change").and_then(Value::as_str) != Some("set_role") {
        return Ok(());
    }
    let text = |name| input.get(name).and_then(Value::as_str).unwrap_or_default();
    let (operation, role) = (text("operation_id"), text("role"));
    let roles = read_record(
        gateway,
        bearer,
        format!(
            "/v1/user/operations/{}/agent-roles",
            tools::encode(operation)
        ),
    )
    .await?;
    let current = roles
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|each| each.get("id").and_then(Value::as_str) == Some(role));
    let body = draft
        .call
        .body
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let lines = field_changes(current, &body);
    draft.summary = format!(
        "Set Agent role {role} in Operation {operation} ({}): {}",
        if current.is_some() {
            "changes the role"
        } else {
            "a new role"
        },
        if lines.is_empty() {
            "nothing differs from the role now".to_owned()
        } else {
            lines.join("; ")
        }
    );
    Ok(())
}

/// `propose_compartment_change` setting a compartment: what its fields come to against the
/// record now.
async fn compartment(
    gateway: &Gateway,
    bearer: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    if input.get("change").and_then(Value::as_str) != Some("put") {
        return Ok(());
    }
    let id = input.get("id").and_then(Value::as_str).unwrap_or_default();
    let current = read_record(
        gateway,
        bearer,
        format!("/v1/user/compartments/{}", tools::encode(id)),
    )
    .await?;
    let body = draft
        .call
        .body
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let lines = field_changes(current.as_ref(), &body);
    draft.summary = format!(
        "Set compartment {id} ({}): {}",
        if current.is_some() {
            "changes it"
        } else {
            "a new compartment"
        },
        if lines.is_empty() {
            "nothing differs from the record now".to_owned()
        } else {
            lines.join("; ")
        }
    );
    Ok(())
}

/// Every leaf of `value` by its dotted path (`appearance.theme`); a non-object is one leaf.
fn leaves(prefix: &str, value: &Value, into: &mut Map<String, Value>) {
    match value.as_object() {
        Some(object) if !object.is_empty() => {
            for (key, inner) in object {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                leaves(&path, inner, into);
            }
        }
        _ => {
            into.insert(prefix.to_owned(), value.clone());
        }
    }
}

/// `propose_oo_preferences`: the person's saved preferences, read as them, against what the
/// route will write. The route replaces the whole record, so a field left out is reset and is
/// shown as such.
async fn oo_preferences(gateway: &Gateway, bearer: &str, draft: &mut Draft) -> Result<(), Outcome> {
    let current = read_record(gateway, bearer, "/v1/user/oo-preferences".to_owned())
        .await?
        .and_then(|read| read.get("settings").cloned())
        .filter(|settings| !settings.is_null());
    let (mut before, mut after) = (Map::new(), Map::new());
    if let Some(current) = &current {
        leaves("", current, &mut before);
    }
    leaves(
        "",
        draft.call.body.as_ref().unwrap_or(&Value::Null),
        &mut after,
    );
    let mut lines = field_changes(Some(&Value::Object(before.clone())), &after);
    // `field_changes` reads a dotted name as one key, which is what `before` holds.
    lines.extend(
        before
            .keys()
            .filter(|field| !after.contains_key(*field))
            .map(|field| format!("{field}: {} -> default", shown(&before[field]))),
    );
    draft.summary = format!(
        "Replace the person's Outer Office preferences ({}): {}",
        if current.is_some() {
            "changes what they saved"
        } else {
            "they saved none"
        },
        if lines.is_empty() {
            "nothing differs from what they saved".to_owned()
        } else {
            lines.join("; ")
        }
    );
    Ok(())
}

/// `propose_agent_link_accept`: the pending link must be one of the person's own, and the card names
/// its label and the relay key's peer ID, which the person compares with the one the relay printed
/// before confirming: that comparison is what stops a stranger's relay becoming theirs.
async fn agent_link_accept(
    gateway: &Gateway,
    bearer: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let wanted = input
        .get("link_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let path = "/v1/user/assistant/agent-links".to_owned();
    let (status, value) = ask(gateway, bearer, Method::GET, path, None).await?;
    if !status.is_success() {
        return Err(refused(tools::refusal(
            status,
            &value,
            gateway_limits(gateway).result_chars,
        )));
    }
    let found = value
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|each| each.get("link_id").and_then(Value::as_str) == Some(wanted))
        .ok_or_else(|| {
            refused(format!(
                "there is no link {wanted:?} among the person's own; agent_links lists them"
            ))
        })?;
    if found.get("pending") != Some(&Value::Bool(true)) || !found["revoked_at"].is_null() {
        return Err(refused(format!(
            "the link {wanted:?} is not waiting for the person's confirmation"
        )));
    }
    draft.summary = format!(
        "Confirm the pending link {wanted} \"{}\" to the person's own agent. Its relay key is {}: \
         compare it with the peer ID the relay printed (\"this agent's peer ID\") and confirm only \
         if they are the same, since a confirmed link may be given tools",
        field(found, "label"),
        field(found, "peer_id"),
    );
    Ok(())
}

/// `propose_key_revoke`: the key must be one the person may see (their own, or anyone's for an
/// account manager), and the summary names its owner and name.
async fn key_revoke(
    gateway: &Gateway,
    bearer: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let key = input.get("id").and_then(Value::as_str).unwrap_or_default();
    let mut found = None;
    for path in ["/v1/user/keys", "/v1/user/keys?all=true"] {
        let (status, value) = ask(gateway, bearer, Method::GET, path.to_owned(), None).await?;
        if !status.is_success() {
            // The listing of everyone's keys is for account managers; for others it is refused.
            if path.ends_with("all=true") {
                break;
            }
            return Err(refused(tools::refusal(
                status,
                &value,
                gateway_limits(gateway).result_chars,
            )));
        }
        found = value
            .as_array()
            .into_iter()
            .flatten()
            .find(|each| each.get("id").and_then(Value::as_str) == Some(key))
            .cloned();
        if found.is_some() {
            break;
        }
    }
    let found = found.ok_or_else(|| {
        refused(format!(
            "there is no API key {key:?} among those the person may revoke; keys lists them"
        ))
    })?;
    let text = |name| field(&found, name);
    draft.summary = format!(
        "Revoke API key {key} \"{}\" of {} ({})",
        text("name"),
        text("owner_name"),
        text("owner_id")
    );
    Ok(())
}

/// What a proposal's scope and action are, when they depend on a record: a Report's change needs
/// the control of the scope the Report is filed in, which is read from the Report as the person
/// reads it and never taken from her words. Runs before the person's rights are checked.
pub(crate) async fn resolve(
    gateway: &Gateway,
    bearer: &str,
    tool: &str,
    input: &Map<String, Value>,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let change = input
        .get("change")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if tool != "propose_report_change" || !["reopen", "mark", "assess"].contains(&change) {
        return Ok(());
    }
    let id = input.get("id").and_then(Value::as_str).unwrap_or_default();
    let report = read_record(
        gateway,
        bearer,
        format!("/v1/reports/{}", tools::encode(id)),
    )
    .await?
    .ok_or_else(|| {
        refused(format!(
            "there is no Report {id:?}, or the person may not read it"
        ))
    })?;
    let scope = report
        .get("scope")
        .and_then(Value::as_str)
        .ok_or_else(|| refused("the Report names no scope"))?;
    let (rights, action) = super::more::control_of(scope).map_err(|_| {
        refused(format!(
            "a Report of scope {scope:?} is changed in the app, not through a proposal"
        ))
    })?;
    draft.scope = rights;
    draft.action = action;
    Ok(())
}
