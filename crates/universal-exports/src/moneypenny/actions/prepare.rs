//! What a proposal reads before the person is asked: the request as the route would see it, so
//! the card shows what confirming does and not only what she wrote. Every read is the person's
//! own, through the gateway's routes; a proposal whose preview cannot be made is not recorded.

use ai6::wire::OpaqueJson;
use axum::http::{Method, StatusCode};
use serde::de::{DeserializeOwned, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::more::{GreenInkDecision, ReportChange};
use super::{Call, Draft, Guard, Named, Preview};
use crate::Gateway;
use crate::moneypenny::gateway_limits;
use crate::moneypenny::tools::{self, Outcome};

/// Why nothing was proposed, for her to tell the person.
fn refused(why: impl std::fmt::Display) -> Outcome {
    Outcome::error(format!("Nothing was proposed: {why}"))
}

/// The members of a record body the person is shown or a route replies with, in the order they
/// were written. The values are the record's own, which AI6 shows and forwards but does not
/// interpret here.
#[derive(Debug, Default, Clone, PartialEq)]
struct Fields(Vec<(String, OpaqueJson)>);

impl Fields {
    fn get(&self, name: &str) -> Option<&OpaqueJson> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    fn insert(&mut self, name: &str, value: impl Serialize) {
        let value = OpaqueJson::capture(value).expect("a body member is written as JSON");
        match self.0.iter_mut().find(|(key, _)| key == name) {
            Some((_, held)) => *held = value,
            None => self.0.push((name.to_owned(), value)),
        }
    }

    /// The member `name` when it is text.
    fn word(&self, name: &str) -> Option<String> {
        self.get(name).and_then(text)
    }
}

impl Serialize for Fields {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> Visitor<'de> for Members {
            type Value = Fields;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields, A::Error> {
                let mut fields = Fields::default();
                while let Some((key, value)) = map.next_entry::<String, OpaqueJson>()? {
                    match fields.0.iter_mut().find(|(held, _)| *held == key) {
                        Some((_, held)) => *held = value,
                        None => fields.0.push((key, value)),
                    }
                }
                Ok(fields)
            }
        }
        deserializer.deserialize_map(Members)
    }
}

/// `value` as the type a route documents, or `None` when it is not one.
fn read<T: DeserializeOwned>(value: &OpaqueJson) -> Option<T> {
    value.clone().decode().ok()
}

/// `value` as text, or `None` when it is something else.
fn text(value: &OpaqueJson) -> Option<String> {
    read(value)
}

/// The text members of a list `value`, and none when it is not a list.
fn strings(value: Option<&OpaqueJson>) -> Vec<String> {
    value
        .and_then(read::<Vec<OpaqueJson>>)
        .unwrap_or_default()
        .iter()
        .filter_map(text)
        .collect()
}

/// The answer of a route that must hold what the card is made of, or why the card cannot be.
fn expect<T: DeserializeOwned>(value: &OpaqueJson, what: &str) -> Result<T, Outcome> {
    read(value).ok_or_else(|| refused(format!("AI6 returned an unreadable {what}")))
}

/// Reads what `draft` shows more of after the person's rights to it are checked.
pub(crate) async fn prepare(
    gateway: &Gateway,
    bearer: &str,
    preview: &Preview,
    draft: &mut Draft,
) -> Result<Option<Guard>, Outcome> {
    match preview {
        Preview::Apply { records } => apply(gateway, bearer, *records, draft).await?,
        Preview::Library => library_approval(gateway, bearer, draft).await?,
        Preview::GreenInk(decision) => {
            return green_ink(gateway, bearer, decision, draft).await.map(Some);
        }
        Preview::Key(key) => key_revoke(gateway, bearer, key, draft).await?,
        Preview::Preferences => oo_preferences(gateway, bearer, draft).await?,
        Preview::Link(link) => agent_link_accept(gateway, bearer, link, draft).await?,
        Preview::Report {
            id,
            change: ReportChange::Mark,
        } => report(gateway, bearer, id, false, draft).await?,
        Preview::Report {
            id,
            change: ReportChange::Assess,
        } => report(gateway, bearer, id, true, draft).await?,
        Preview::AgentRole { operation, role } => {
            agent_role(gateway, bearer, operation, role, draft).await?
        }
        Preview::Compartment(id) => compartment(gateway, bearer, id, draft).await?,
        Preview::Report { .. } | Preview::None => {}
    }
    Ok(None)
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
    body: Option<OpaqueJson>,
) -> Result<(StatusCode, OpaqueJson), Outcome> {
    let (status, answer) = tools::route(gateway, bearer, &Call { method, path, body })
        .await
        .map_err(|error| refused(format!("the request to AI6 failed: {error}")))?;
    let answer = OpaqueJson::capture(answer).expect("a route's answer is JSON");
    Ok((status, answer))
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
    let preview: LibraryPreview = read(&value)
        .ok_or_else(|| refused("AI6 returned an incomplete library approval preview"))?;
    let mut body: Fields = draft
        .call
        .body
        .as_ref()
        .and_then(read)
        .ok_or_else(|| refused("the library approval has no request body"))?;
    if preview.applied
        || preview.record_revision.is_empty()
        || (body.word("trust").as_deref() == Some("publisher")
            && preview.publisher.as_deref().is_none_or(str::is_empty))
    {
        return Err(refused(
            "AI6 returned an incomplete library approval preview",
        ));
    }
    body.insert("confirm", true);
    body.insert("record_revision", &preview.record_revision);
    if let Some(publisher) = &preview.publisher {
        body.insert("publisher", publisher);
    }
    draft.call.body = Some(OpaqueJson::capture(&body).expect("a body is written as JSON"));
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

/// What the roster route answers an apply run as a dry run, as far as the card shows it.
#[derive(Deserialize)]
struct DryApply {
    #[serde(default)]
    records: Vec<DryRecord>,
    #[serde(default)]
    weakened: Vec<String>,
}

/// One record of a dry run: its kind, key and what applying it would do.
#[derive(Deserialize)]
struct DryRecord {
    kind: Option<String>,
    key: Option<String>,
    change: Option<String>,
}

/// The reason a dry run refused the records.
#[derive(Deserialize)]
struct DryRefusal {
    refused: Option<String>,
}

/// `propose_resources_apply`: runs the apply as a dry run and puts what each record would come to
/// and what it loosens into the summary. The records must be few enough to read.
async fn apply(
    gateway: &Gateway,
    bearer: &str,
    records: usize,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let limits = gateway_limits(gateway);
    if !limits.apply_records.allows(records) {
        return Err(Outcome::error(format!(
            "INVALID_INPUT: an apply holds at most {} records, and this holds {}; propose \
             fewer at a time",
            limits.apply_records, records
        )));
    }
    let mut body: Fields = draft
        .call
        .body
        .as_ref()
        .and_then(read)
        .expect("an apply sends its records");
    body.insert("dry_run", true);
    let (status, value) = ask(
        gateway,
        bearer,
        Method::POST,
        draft.call.path.clone(),
        Some(OpaqueJson::capture(&body).expect("a body is written as JSON")),
    )
    .await?;
    if status == StatusCode::UNPROCESSABLE_ENTITY {
        let reason = read::<DryRefusal>(&value)
            .and_then(|answer| answer.refused)
            .unwrap_or_else(|| "no reason given".to_owned());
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
    let dry: DryApply = expect(&value, "dry run of the apply")?;
    let came_to: Vec<String> = dry
        .records
        .iter()
        .map(|record| {
            let word = |name: &Option<String>| name.as_deref().unwrap_or("?").to_owned();
            format!(
                "{}/{}: {}",
                word(&record.kind),
                word(&record.key),
                word(&record.change)
            )
        })
        .collect();
    // What the draft already named of her own settings, and what the route adds.
    let mut weakens: Vec<String> = draft
        .summary
        .split_once(". Weakens: ")
        .map(|(_, named)| named.split("; ").map(str::to_owned).collect())
        .unwrap_or_default();
    for line in dry.weakened {
        if !weakens.contains(&line) {
            weakens.push(line);
        }
    }
    draft.summary = format!(
        "Apply {} roster records at once ({})",
        records,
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

/// The ID of a green ink request among those waiting.
#[derive(Deserialize)]
struct WaitingId {
    id: Option<String>,
}

/// A green ink request waiting for a decision, as the route lists it.
#[derive(Deserialize)]
struct Waiting {
    agent: Option<String>,
    scope: Option<RequestScope>,
    mission: Option<String>,
    expires_at: Option<f64>,
    #[serde(default)]
    options: Vec<WaitingOption>,
}

/// The step a request asks for and what it is on.
#[derive(Deserialize)]
struct RequestScope {
    kind: Option<String>,
    target: Option<String>,
}

/// One option an Agent offered with a request.
#[derive(Deserialize)]
struct WaitingOption {
    id: Option<String>,
    title: Option<String>,
    target: Option<String>,
}

/// The document the route serves of any request.
#[derive(Deserialize)]
struct RequestDocument {
    markdown: Option<String>,
}

/// The head of a request's document, as far as the card shows it.
#[derive(Default)]
struct Front {
    agent: String,
    step: String,
    target: String,
    mission: String,
    expires_at: Option<f64>,
}

/// A front matter value: JSON when it parses as JSON, else the text itself.
fn front_value(value: &str) -> OpaqueJson {
    serde_json::from_str(value)
        .unwrap_or_else(|_| OpaqueJson::capture(value).expect("text is written as JSON"))
}

impl Front {
    fn read(markdown: &str) -> Self {
        let mut front = Self::default();
        let lines = markdown
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---"))
            .map(|(front, _)| front)
            .unwrap_or_default()
            .lines();
        for line in lines {
            let Some((key, value)) = line.split_once(": ") else {
                continue;
            };
            let value = front_value(value);
            let word = || text(&value).unwrap_or_default();
            match key.trim() {
                "agent" => front.agent = word(),
                "step" => front.step = word(),
                "target" => front.target = word(),
                "mission" => front.mission = word(),
                "expires_at" => front.expires_at = read(&value),
                _ => {}
            }
        }
        front
    }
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
            Ok((status, value)) if status.is_success() => {
                Ok(OpaqueJson::capture(value).expect("a route's answer is JSON"))
            }
            Ok((status, value)) => Err(tools::refusal(status, &value, chars)),
            Err(error) => Err(format!("The request to AI6 failed: {error}")),
        }
    };
    let waiting = get(base.clone()).await?;
    if let Some(found) = read::<Vec<OpaqueJson>>(&waiting)
        .unwrap_or_default()
        .into_iter()
        .find(|found| {
            read::<WaitingId>(found).is_some_and(|each| each.id.as_deref() == Some(request))
        })
    {
        let seen: Waiting = read(&found).ok_or("The request is not readable.")?;
        let scope = seen.scope.unwrap_or(RequestScope {
            kind: None,
            target: None,
        });
        let options = seen
            .options
            .into_iter()
            .map(|option| {
                (
                    option.id.unwrap_or_default(),
                    option.title.unwrap_or_default(),
                    option.target.unwrap_or_default(),
                )
            })
            .collect();
        return Ok(Seen {
            agent: seen.agent.unwrap_or_default(),
            kind: scope.kind.unwrap_or_default(),
            target: scope.target.unwrap_or_default(),
            mission: seen.mission.unwrap_or_default(),
            expires_at: seen.expires_at,
            options,
            digest: crate::moneypenny::digest(
                &serde_json::to_string(&found).map_err(|error| error.to_string())?,
            ),
        });
    }
    let document = get(format!("{base}/{}/document", tools::encode(request))).await?;
    let markdown = read::<RequestDocument>(&document)
        .and_then(|document| document.markdown)
        .ok_or("The request has no document.")?;
    let front = Front::read(&markdown);
    Ok(Seen {
        agent: front.agent,
        kind: front.step,
        target: front.target,
        mission: front.mission,
        expires_at: front.expires_at,
        options: Vec::new(),
        digest: crate::moneypenny::digest(&markdown),
    })
}

/// `propose_green_ink`: reads the request and puts what the Green ink dialog shows into the
/// summary: the Agent, the step and its target (the chosen option's title and target when it
/// offers options), the Mission, when it expires and how long an approval or reopening lasts.
async fn green_ink(
    gateway: &Gateway,
    bearer: &str,
    decision: &super::GreenInkPreview,
    draft: &mut Draft,
) -> Result<Guard, Outcome> {
    let operation = &decision.operation;
    let request = &decision.request;
    let change = decision.change;
    let seen = read_request(gateway, bearer, operation, request)
        .await
        .map_err(refused)?;
    let body = draft.call.body.clone().unwrap_or_default();
    let target = match decision.option.as_deref() {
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
        super::hidden_text(shown, "the request").map_err(|why| {
            refused(format!(
                "{why}, so it cannot be shown whole; the person reads it in the app"
            ))
        })?;
    }
    let step = format!(
        "{} {} {target} in Mission {}",
        seen.agent, seen.kind, seen.mission
    );
    let lasts = |otherwise: &str| match decision.expires_in_secs {
        Some(seconds) => format!("{seconds} seconds"),
        None => otherwise.to_owned(),
    };
    let mut summary = match change {
        GreenInkDecision::Approve => format!(
            "Sign in green ink: let {step}. The approval lasts {}",
            lasts("the Operation's default lifetime")
        ),
        GreenInkDecision::Answer => format!("Answer the form of {step}"),
        GreenInkDecision::Reject => format!("Refuse {step}"),
        GreenInkDecision::Rework => format!("Send {step} back to the Agent to rework"),
        GreenInkDecision::Say => {
            format!("Say to the Agent about {step}; the request stays pending")
        }
        GreenInkDecision::Rearm => format!(
            "Open {step} again; it waits {}",
            lasts("as long as it first waited")
        ),
        GreenInkDecision::Revoke => format!("Revoke the approval of {step}"),
    };
    if let Some(at) = seen.expires_at {
        summary.push_str(&format!(". The request expires at Unix time {at:.0}"));
    }
    let change = change.as_str();
    let body = serde_json::to_string(&body).map_err(refused)?;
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

/// A member's value as one short line of a summary.
fn shown(value: &OpaqueJson) -> String {
    let text = text(value)
        .unwrap_or_else(|| serde_json::to_string(value).expect("a held value is written as JSON"));
    if text.chars().count() > 160 {
        let cut: String = text.chars().take(160).collect();
        format!("{cut}...")
    } else {
        text
    }
}

/// What each field of `new` comes to against `current` (`None` for a record that is not there
/// yet): `field: old -> new`, the fields that do not differ left out.
fn field_changes(current: Option<&Fields>, new: &Fields) -> Vec<String> {
    new.0
        .iter()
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
) -> Result<Option<OpaqueJson>, Outcome> {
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

/// A Report as the person reads it, as far as a change of it is shown.
#[derive(Deserialize)]
struct ReportRead {
    title: Option<String>,
    state: Option<String>,
    classification: Option<String>,
    handling: Option<String>,
    compartments: Option<Vec<OpaqueJson>>,
    tearline: Option<OpaqueJson>,
    assessment: Option<OpaqueJson>,
    scope: Option<String>,
}

/// The Report `id` as the person reads it.
async fn read_report(gateway: &Gateway, bearer: &str, id: &str) -> Result<ReportRead, Outcome> {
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
    expect(&report, "Report")
}

/// `propose_report_change` of markings and of an assessment: the Report's title, state and what
/// the change comes to against what it holds now, and whether the markings declassify.
async fn report(
    gateway: &Gateway,
    bearer: &str,
    id: &str,
    assess: bool,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let report = read_report(gateway, bearer, id).await?;
    let title = report.title.as_deref().unwrap_or("untitled");
    let state = report.state.as_deref().unwrap_or("?");
    let body: Fields = draft.call.body.as_ref().and_then(read).unwrap_or_default();
    if assess {
        let lines = field_changes(
            report.assessment.as_ref().and_then(read::<Fields>).as_ref(),
            &body,
        );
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
    let mut lines = Vec::new();
    for (name, old, new) in [
        (
            "classification",
            report.classification.clone(),
            body.word("classification"),
        ),
        ("handling", report.handling.clone(), body.word("handling")),
    ] {
        if old != new {
            lines.push(format!(
                "{name}: {} -> {}",
                old.as_deref().unwrap_or("none"),
                new.as_deref().unwrap_or("none")
            ));
        }
    }
    let before: Vec<String> = report
        .compartments
        .iter()
        .flatten()
        .filter_map(text)
        .collect();
    let after = strings(body.get("compartments"));
    let dropped: Vec<&String> = before.iter().filter(|name| !after.contains(name)).collect();
    let added: Vec<&String> = after.iter().filter(|name| !before.contains(name)).collect();
    if !dropped.is_empty() {
        lines.push(format!("compartments removed: {dropped:?}"));
    }
    if !added.is_empty() {
        lines.push(format!("compartments added: {added:?}"));
    }
    let (old_tearline, new_tearline) = (
        report.tearline.as_ref().filter(|each| !each.is_null()),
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
        settings.rank(report.classification.as_deref()),
        settings.rank(body.word("classification").as_deref()),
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

/// The ID of a record among those a route lists.
#[derive(Deserialize)]
struct RecordId {
    id: Option<String>,
}

/// `propose_agent_change` setting a role: what its fields come to against the role now.
async fn agent_role(
    gateway: &Gateway,
    bearer: &str,
    operation: &str,
    role: &str,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let roles = read_record(
        gateway,
        bearer,
        format!(
            "/v1/user/operations/{}/agent-roles",
            tools::encode(operation)
        ),
    )
    .await?;
    let current: Option<Fields> = roles
        .as_ref()
        .and_then(read::<Vec<OpaqueJson>>)
        .into_iter()
        .flatten()
        .find(|each| read::<RecordId>(each).is_some_and(|each| each.id.as_deref() == Some(role)))
        .and_then(|found| read(&found));
    let body: Fields = draft.call.body.as_ref().and_then(read).unwrap_or_default();
    let lines = field_changes(current.as_ref(), &body);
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
    id: &str,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let current = read_record(
        gateway,
        bearer,
        format!("/v1/user/compartments/{}", tools::encode(id)),
    )
    .await?
    .map(|record| read::<Fields>(&record).unwrap_or_default());
    let body: Fields = draft.call.body.as_ref().and_then(read).unwrap_or_default();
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
fn leaves(prefix: &str, value: &OpaqueJson, into: &mut Fields) {
    match read::<Fields>(value) {
        Some(object) if !object.0.is_empty() => {
            for (key, inner) in &object.0 {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                leaves(&path, inner, into);
            }
        }
        _ => {
            match into.0.iter_mut().find(|(key, _)| key == prefix) {
                Some((_, held)) => *held = value.clone(),
                None => into.0.push((prefix.to_owned(), value.clone())),
            };
        }
    }
}

/// The record `GET /v1/user/oo-preferences` answers.
#[derive(Deserialize)]
struct PreferencesRead {
    settings: Option<OpaqueJson>,
}

/// `propose_oo_preferences`: the person's saved preferences, read as them, against what the
/// route will write. The route replaces the whole record, so a field left out is reset and is
/// shown as such.
async fn oo_preferences(gateway: &Gateway, bearer: &str, draft: &mut Draft) -> Result<(), Outcome> {
    let current = read_record(gateway, bearer, "/v1/user/oo-preferences".to_owned())
        .await?
        .and_then(|record| read::<PreferencesRead>(&record))
        .and_then(|read| read.settings);
    let (mut before, mut after) = (Fields::default(), Fields::default());
    if let Some(current) = &current {
        leaves("", current, &mut before);
    }
    leaves("", &draft.call.body.clone().unwrap_or_default(), &mut after);
    let mut lines = field_changes(Some(&before), &after);
    // `field_changes` reads a dotted name as one key, which is what `before` holds.
    lines.extend(
        before
            .0
            .iter()
            .filter(|(field, _)| after.get(field).is_none())
            .map(|(field, held)| format!("{field}: {} -> default", shown(held))),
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

/// The links the route lists of the person's own agent.
#[derive(Deserialize, Default)]
struct LinksRead {
    #[serde(default)]
    links: Vec<OpaqueJson>,
}

/// One link of the person's own agent.
#[derive(Deserialize)]
struct LinkRead {
    link_id: Option<String>,
    pending: Option<bool>,
    revoked_at: Option<OpaqueJson>,
    label: Option<String>,
    peer_id: Option<String>,
}

/// `propose_agent_link_accept`: the pending link must be one of the person's own, and the card names
/// its label and the relay key's peer ID, which the person compares with the one the relay printed
/// before confirming: that comparison is what stops a stranger's relay becoming theirs.
async fn agent_link_accept(
    gateway: &Gateway,
    bearer: &str,
    wanted: &str,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let path = "/v1/user/assistant/agent-links".to_owned();
    let (status, value) = ask(gateway, bearer, Method::GET, path, None).await?;
    if !status.is_success() {
        return Err(refused(tools::refusal(
            status,
            &value,
            gateway_limits(gateway).result_chars,
        )));
    }
    let found = read::<LinksRead>(&value)
        .unwrap_or_default()
        .links
        .iter()
        .filter_map(read::<LinkRead>)
        .find(|each| each.link_id.as_deref() == Some(wanted))
        .ok_or_else(|| {
            refused(format!(
                "there is no link {wanted:?} among the person's own; agent_links lists them"
            ))
        })?;
    if found.pending != Some(true) || found.revoked_at.is_some() {
        return Err(refused(format!(
            "the link {wanted:?} is not waiting for the person's confirmation"
        )));
    }
    draft.summary = format!(
        "Confirm the pending link {wanted} \"{}\" to the person's own agent. Its relay key is {}: \
         compare it with the peer ID the relay printed (\"this agent's peer ID\") and confirm only \
         if they are the same, since a confirmed link may be given tools",
        found.label.unwrap_or_default(),
        found.peer_id.unwrap_or_default(),
    );
    Ok(())
}

/// One personal key as the route lists it, as far as the card names it.
#[derive(Deserialize)]
struct KeyRead {
    id: Option<String>,
    name: Option<String>,
    owner_name: Option<String>,
    owner_id: Option<String>,
}

/// `propose_key_revoke`: the key must be one the person may see (their own, or anyone's for an
/// account manager), and the summary names its owner and name.
async fn key_revoke(
    gateway: &Gateway,
    bearer: &str,
    key: &str,
    draft: &mut Draft,
) -> Result<(), Outcome> {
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
        found = read::<Vec<OpaqueJson>>(&value)
            .unwrap_or_default()
            .iter()
            .filter_map(read::<KeyRead>)
            .find(|each| each.id.as_deref() == Some(key));
        if found.is_some() {
            break;
        }
    }
    let found = found.ok_or_else(|| {
        refused(format!(
            "there is no API key {key:?} among those the person may revoke; keys lists them"
        ))
    })?;
    draft.summary = format!(
        "Revoke API key {key} \"{}\" of {} ({})",
        found.name.unwrap_or_default(),
        found.owner_name.unwrap_or_default(),
        found.owner_id.unwrap_or_default()
    );
    Ok(())
}

/// What a proposal's scope and action are, when they depend on a record: a Report's change needs
/// the control of the scope the Report is filed in, which is read from the Report as the person
/// reads it and never taken from her words. Runs before the person's rights are checked.
pub(crate) async fn resolve(
    gateway: &Gateway,
    bearer: &str,
    preview: &Preview,
    draft: &mut Draft,
) -> Result<(), Outcome> {
    let Preview::Report { id, .. } = preview else {
        return Ok(());
    };
    let report = read_report(gateway, bearer, id).await?;
    let scope = report
        .scope
        .as_deref()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn held(text: &str) -> OpaqueJson {
        front_value(text)
    }

    #[test]
    fn fields_keep_the_order_they_were_written_in() {
        let fields: Fields = read(&held(r#"{"b": 1, "a": {"c": 2}}"#)).unwrap();
        assert_eq!(
            fields
                .0
                .iter()
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(
            serde_json::to_string(&fields).unwrap(),
            r#"{"b":1,"a":{"c":2}}"#
        );
        assert!(read::<Fields>(&held("[1]")).is_none());
    }

    #[test]
    fn the_front_of_a_request_reads_text_and_numbers_and_keeps_the_last_of_a_key() {
        let front = Front::read(
            "---\nagent: \"007\"\nstep: push\nagent: 8\ntarget: 5\nexpires_at: 1700000000.5\n---\nbody",
        );
        // A number is not text, and the later line wins.
        assert_eq!(front.agent, "");
        assert_eq!(front.step, "push");
        assert_eq!(front.target, "");
        assert_eq!(front.expires_at, Some(1_700_000_000.5));
    }

    #[test]
    fn a_dry_run_that_is_not_the_documented_shape_makes_no_card() {
        for malformed in [
            r#""text""#,
            r#"{"records": 3}"#,
            r#"{"records": [{"kind": 1}]}"#,
        ] {
            let answer = expect::<DryApply>(&held(malformed), "dry run of the apply");
            let Err(outcome) = answer else {
                panic!("{malformed} was read");
            };
            assert!(
                format!("{outcome:?}").contains("unreadable dry run"),
                "{outcome:?}"
            );
        }
        let ok = expect::<DryApply>(&held(r#"{"records": [{"kind": "agent"}]}"#), "dry run");
        assert!(ok.is_ok());
    }
}
