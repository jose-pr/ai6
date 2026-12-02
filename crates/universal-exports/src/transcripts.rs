//! Reading what was said and done in a Run: Moneypenny's conversation log and each
//! Run's harness context, as the Registry keeps them.
//!
//! - `GET /v1/user/operations/{operation_id}/runs/{run_id}/context`: a Mission's
//!   Run's context, with `run.context` on the Operation; audited
//!   `run.context.read`.
//! - `GET /v1/user/assistant/conversations[?person=ID|?everyone=true]`: the person's own
//!   conversations in the log, or another's (or everyone's) with `audit.read` and
//!   `run.context` on `config:assistant`; audited `assistant.log.list`.
//! - `GET /v1/user/assistant/conversations/{id}/log`: a conversation's entries, each with the
//!   turn that ran it.
//! - `GET /v1/user/assistant/conversations/{id}/context`: the contexts of its harnesses'
//!   Runs.
//!
//! A person reads their own conversations freely. Another person's needs both actions on
//! `config:assistant`, and the read is audited (`assistant.log.read`,
//! `assistant.context.read`) before anything is read. A conversation that is not there, and
//! another person's to someone without the actions, answer the same `404`.

use ai6::{AssistantConversation, AssistantLogEntry, AuditRecord, Person, RunContext};
use ai6_diptel::OperationId;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ApiError, Gateway, authorize_operation_action, authorize_resource_action, bearer, resolve_user,
    unix_timestamp,
};

/// Where the actions that read another person's conversations are held.
const ASSISTANT_RESOURCE: &str = "config:assistant";
/// Reads what an agent was given and did in a Run.
pub(crate) const RUN_CONTEXT: &str = "run.context";
/// Reads the audit trail; with [`RUN_CONTEXT`], another person's conversations.
const AUDIT_READ: &str = "audit.read";

/// A context as the app reads it: its record, and its content as kept.
#[derive(Serialize, Deserialize)]
pub(crate) struct ContextReply {
    #[serde(flatten)]
    record: RunContext,
    bytes: usize,
    content: String,
}

impl From<RunContext> for ContextReply {
    fn from(mut record: RunContext) -> Self {
        let content = std::mem::take(&mut record.content);
        Self {
            record,
            bytes: content.len(),
            content,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct LedgerRecord {
    mission: String,
    operation: String,
    updated_at: f64,
    cut: u64,
    lines: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum LedgerView {
    Full {
        #[serde(flatten)]
        record: LedgerRecord,
        bytes: usize,
        content: String,
    },
    Context {
        #[serde(flatten)]
        record: LedgerRecord,
        summary: Option<String>,
        first_line: u64,
        mid_turn: bool,
        content: String,
    },
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Conversations {
    conversations: Vec<AssistantConversation>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ConversationLog {
    conversation: String,
    person: String,
    entries: Vec<AssistantLogEntry>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ConversationContexts {
    conversation: String,
    person: String,
    contexts: Vec<ContextReply>,
}

/// Records `action` by `person` before the read it audits; nothing is read when it cannot be.
async fn audit(
    gateway: &Gateway,
    person: &Person,
    action: &str,
    operation: Option<&str>,
    resource: String,
    target: String,
) -> Result<(), ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let most = crate::moneypenny::gateway_limits(gateway)
        .audit_target_bytes
        .or_max();
    let mut target = target;
    if target.len() > most {
        let mut end = most;
        while !target.is_char_boundary(end) {
            end -= 1;
        }
        target.truncate(end);
    }
    let record = AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: crate::actor_of(person),
        action: action.to_owned(),
        operation: operation.unwrap_or_default().to_owned(),
        resource: Some(resource),
        target,
        at: unix_timestamp().unwrap_or(0.0),
    };
    tokio::task::spawn_blocking(move || registry.record_audit(&record))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::unavailable())
}

/// Whether `person` may read another person's conversations: `audit.read` and
/// `run.context` on `config:assistant`.
async fn reads_others(gateway: &Gateway, person: &Person) -> Result<(), ApiError> {
    for action in [AUDIT_READ, RUN_CONTEXT] {
        authorize_resource_action(
            gateway,
            person.clone(),
            ASSISTANT_RESOURCE.to_owned(),
            action,
        )
        .await?;
    }
    Ok(())
}

/// `GET /v1/user/operations/{operation_id}/runs/{run_id}/context`.
pub(crate) async fn mission_context(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, run_id)): Path<(String, String)>,
) -> Result<Json<ContextReply>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, RUN_CONTEXT).await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let wanted = run_id.clone();
    let context = tokio::task::spawn_blocking(move || registry.run_context(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .filter(|context| context.operation() == Some(operation.as_str()))
        .ok_or_else(ApiError::not_found)?;
    let mission = match &context.owner {
        ai6::ContextOwner::Mission { mission, .. } => mission.clone(),
        _ => return Err(ApiError::not_found()),
    };
    audit(
        &gateway,
        &person,
        "run.context.read",
        Some(operation.as_str()),
        format!("mission:{mission}"),
        run_id,
    )
    .await?;
    Ok(Json(context.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LedgerQuery {
    /// `context` (default): the latest compaction summary and the turns after it; `full`: every
    /// line the ledger holds.
    view: Option<String>,
}

/// `GET /v1/user/operations/{operation_id}/missions/{mission_id}/ledger`.
pub(crate) async fn mission_ledger(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, mission_id)): Path<(String, String)>,
    Query(query): Query<LedgerQuery>,
) -> Result<Json<LedgerView>, ApiError> {
    let full = match query.view.as_deref() {
        None | Some("context") => false,
        Some("full") => true,
        Some(_) => return Err(ApiError::bad_request()),
    };
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, RUN_CONTEXT).await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let wanted = mission_id.clone();
    let ledger = tokio::task::spawn_blocking(move || registry.run_ledger(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .filter(|ledger| ledger.operation == operation.as_str())
        .ok_or_else(ApiError::not_found)?;
    audit(
        &gateway,
        &person,
        "run.ledger.read",
        Some(operation.as_str()),
        format!("mission:{mission_id}"),
        mission_id.clone(),
    )
    .await?;
    let record = LedgerRecord {
        mission: ledger.mission.clone(),
        operation: ledger.operation.clone(),
        updated_at: ledger.updated_at,
        cut: ledger.cut,
        lines: ledger.lines.len(),
    };
    let view = if full {
        let content = ledger.text();
        LedgerView::Full {
            record,
            bytes: content.len(),
            content,
        }
    } else {
        let context = ledger.context().map_err(|_| ApiError::internal())?;
        LedgerView::Context {
            record,
            summary: context.summary,
            first_line: context.first_line,
            mid_turn: context.mid_turn,
            content: context.lines.join("\n"),
        }
    };
    Ok(Json(view))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConversationsQuery {
    /// Another person's conversations.
    person: Option<String>,
    /// Everyone's conversations.
    #[serde(default)]
    everyone: bool,
}

/// `GET /v1/user/assistant/conversations`.
pub(crate) async fn conversations(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<ConversationsQuery>,
) -> Result<Json<Conversations>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let whose = match (query.everyone, query.person) {
        (true, Some(_)) => return Err(ApiError::bad_request()),
        (true, None) => None,
        (false, Some(other)) if other != person.id => {
            if !ai6::directorates::section_00::assistant::valid_identity(&other) {
                return Err(ApiError::bad_request());
            }
            Some(other)
        }
        (false, _) => Some(person.id.clone()),
    };
    if whose.as_deref() != Some(person.id.as_str()) {
        reads_others(&gateway, &person).await?;
        audit(
            &gateway,
            &person,
            "assistant.log.list",
            None,
            ASSISTANT_RESOURCE.to_owned(),
            whose.clone().unwrap_or_else(|| "everyone".to_owned()),
        )
        .await?;
    }
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let listed =
        tokio::task::spawn_blocking(move || registry.assistant_conversations(whose.as_deref()))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|_| ApiError::internal())?;
    Ok(Json(Conversations {
        conversations: listed,
    }))
}

/// The person whose conversation `id` is, by its log; `None` when the log has none of it.
async fn owner_of(gateway: &Gateway, id: &str) -> Result<Option<String>, ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let wanted = id.to_owned();
    let conversations = tokio::task::spawn_blocking(move || registry.assistant_log(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(conversations.first().map(|entry| entry.person.clone()))
}

/// Settles whether `person` may read conversation `id`, auditing `action` when it is another
/// person's; answers whose it is.
async fn may_read(
    gateway: &Gateway,
    person: &Person,
    id: &str,
    action: &str,
) -> Result<String, ApiError> {
    let owner = owner_of(gateway, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if owner != person.id {
        reads_others(gateway, person)
            .await
            .map_err(|_| ApiError::not_found())?;
        audit(
            gateway,
            person,
            action,
            None,
            ASSISTANT_RESOURCE.to_owned(),
            format!("{owner} {id}"),
        )
        .await?;
    }
    Ok(owner)
}

/// `GET /v1/user/assistant/conversations/{id}/log`.
pub(crate) async fn conversation_log(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<ConversationLog>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let owner = may_read(&gateway, &person, &id, "assistant.log.read").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let wanted = id.clone();
    let entries = tokio::task::spawn_blocking(move || registry.assistant_log(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(Json(ConversationLog {
        conversation: id,
        person: owner,
        entries,
    }))
}

/// `GET /v1/user/assistant/conversations/{id}/context`.
pub(crate) async fn conversation_context(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<ConversationContexts>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let owner = may_read(&gateway, &person, &id, "assistant.context.read").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let wanted = id.clone();
    let contexts = tokio::task::spawn_blocking(move || registry.conversation_contexts(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(Json(ConversationContexts {
        conversation: id,
        person: owner,
        contexts: contexts.into_iter().map(ContextReply::from).collect(),
    }))
}

/// `GET /v1/user/assistant/conversations/{id}/transcript`: downloads a conversation's
/// transcript as Markdown (`Content-Disposition: attachment`).
pub(crate) async fn conversation_transcript(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let in_memory = gateway
        .assistant()
        .and_then(|assistant| assistant.snapshot_entries(&id, &person.id));
    let entries = if let Some(entries) = in_memory {
        entries
    } else {
        let _owner = may_read(&gateway, &person, &id, "assistant.transcript.read").await?;
        let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
        let wanted = id.clone();
        // What a conversation keeps in memory is what a transcript of it holds: the newest
        // entries that fit the gateway's bounds, however much the log has gathered. The log is
        // read no further back than those bounds.
        let bounds = gateway.assistant().map_or_else(
            || crate::moneypenny::AssistantConfig::default().bounds(),
            |assistant| assistant.config().bounds(),
        );
        let read_bytes = ai6::Limit::at(u64::try_from(bounds.bytes).unwrap_or(u64::MAX));
        let rows =
            tokio::task::spawn_blocking(move || registry.assistant_log_tail(&wanted, read_bytes))
                .await
                .map_err(|_| ApiError::internal())?
                .map_err(|_| ApiError::internal())?;
        let rebuilt = crate::moneypenny::log::rebuild(&rows, "", bounds, 1)
            .ok_or_else(ApiError::not_found)?;
        rebuilt.entries.into_iter().collect()
    };

    let markdown = format_transcript_markdown(&id, &entries);
    let safe_id: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let disposition = format!("attachment; filename=\"transcript-{safe_id}.md\"");
    let disposition_header =
        HeaderValue::from_str(&disposition).map_err(|_| ApiError::internal())?;
    Ok((
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("text/markdown; charset=utf-8"),
            ),
            (CONTENT_DISPOSITION, disposition_header),
            (CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        markdown,
    )
        .into_response())
}

fn format_transcript_markdown(id: &str, entries: &[crate::moneypenny::store::Entry]) -> String {
    use crate::moneypenny::store::Role;

    let mut out = format!("# Conversation {id}\n\n");
    for entry in entries {
        let heading = match entry.role {
            Role::Person => "Person",
            Role::Moneypenny => "Moneypenny",
            Role::Tools => "Tools",
            Role::Error => "Error",
            Role::Proposal => "Proposal",
            Role::Permission => "Permission",
            Role::View => "View",
            Role::Navigation => "Navigation",
            Role::Page => "Page",
            Role::Notice => "Notice",
        };
        out.push_str(&format!("## {heading}\n\n"));
        // Fenced as text, so what an agent wrote cannot make a heading of its own.
        if !entry.text.trim().is_empty() {
            let fence = safe_fence(&entry.text);
            out.push_str(&format!("{fence}text\n{}\n{fence}\n\n", entry.text));
        }
        if let Some(data) = &entry.data {
            let body = serde_json::to_string_pretty(data).unwrap_or_default();
            let fence = safe_fence(&body);
            out.push_str(&format!("{fence}json\n{body}\n{fence}\n\n"));
        }
    }
    out
}

fn safe_fence(text: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

#[cfg(test)]
#[test]
fn version_one_ledger_replies_round_trip() {
    for fixture in [
        r#"{"mission":"m-1","operation":"G","updated_at":1.0,"cut":0,"lines":1,"bytes":5,"content":"line\n"}"#,
        r#"{"mission":"m-1","operation":"G","updated_at":1.0,"cut":2,"lines":1,"summary":null,"first_line":2,"mid_turn":false,"content":"line"}"#,
    ] {
        let reply: LedgerView = serde_json::from_str(fixture).unwrap();
        assert_eq!(serde_json::to_string(&reply).unwrap(), fixture);
    }
}
