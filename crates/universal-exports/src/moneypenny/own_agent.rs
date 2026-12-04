//! Moneypenny conversations running over a person's linked own agent (`acp/1`).
//!
//! Each live own-agent conversation attaches once to [`super::links::Links::attach`] for its link,
//! negotiates ACP v1 with HTTP MCP capabilities, opens (`session/resume`, `session/load`, or
//! fresh `session/new`), streams updates through [`super::apply_event`], routes tool permission
//! requests per [`super::store::PermissionMode`], and cleanly releases on disconnect with no pool
//! fallback.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use agent_client_protocol::{
    Client, ConnectionTo, Responder, UntypedMessage, on_receive_notification, on_receive_request,
};
use ai6::{AssistantEvent, EVENT_COMMANDS, EVENT_COMPLETED, EVENT_FAILED, EVENT_TEXT, EVENT_TOOL};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use ai6::wire::OpaqueJson;

use self::wire::{
    AgentCapabilities, AskedOption, Cancel, ClientInfo, CommandsUpdate, Header, Initialize,
    InitializeReply, McpServer, MessageChunk, ModeUpdate, NoCapabilities, OpenSession,
    PermissionAsk, PermissionReply, Prompt, PromptAnswer, SessionNamed, SessionOptions,
    SessionReply, SetConfigOption, SetMode, TextBlock, ToolUpdate, UpdateKind, UpdateParams,
    UsageUpdate,
};
use super::links::{AttachedLines, Unattached};
use super::store::{
    AgentConfigOption, AgentOptionChoice, AgentOptions, Bounds, Entry, Event, LinkStatus,
    PermissionMode, Role, Runner,
};
use super::{
    Assistant, AssistantConfig, Desk, announced, apply_event, assistant_settings, cut, guide,
    knowledge, now, or_unknown, recap_with_heading, stopped,
};
use crate::{Gateway, Person, resolve_signed_in};

const LOST_LINK_NOTICE: &str = "Your agent is not connected.";
const BUSY_LINK_NOTICE: &str = "Your agent is busy in another conversation.";
/// Tool calls of one turn remembered by ID, and commands taken from one announcement: what an
/// agent says is bounded, whatever it sends.
const SEEN_TOOLS_MOST: usize = 1024;
const COMMANDS_MOST: usize = 256;

mod wire;

/// Commands delivered to a live own-agent ACP session worker.
pub(crate) enum Command {
    Prompt {
        text: String,
        session_seed: String,
    },
    Cancel,
    SetMode {
        mode: PermissionMode,
    },
    SetConfigOption {
        config_id: String,
        value: String,
        ack: Option<oneshot::Sender<Result<(), (&'static str, String)>>>,
    },
}

/// Active worker handle kept on [`Desk`] for a live own-agent conversation.
pub(crate) struct OwnAgentHandle {
    pub(crate) id: String,
    pub(crate) link_id: String,
    pub(crate) tx: mpsc::UnboundedSender<Command>,
}

/// Starts a background ACP attachment immediately when an own-agent conversation opens on an
/// already-connected confirmed link so model and effort options appear before the first turn.
pub(crate) fn warm_attach(gateway: Gateway, assistant: Arc<Assistant>, conversation_id: String) {
    tokio::spawn(async move {
        let Ok(token_info) = prepare_worker(&gateway, &assistant, &conversation_id).await else {
            return;
        };
        if let Some((link_id, mcp_url, mcp_token, attached, worker_id, rx)) = token_info {
            run_worker(
                gateway,
                assistant,
                conversation_id,
                worker_id,
                link_id,
                mcp_url,
                mcp_token,
                attached,
                rx,
            )
            .await;
        }
    });
}

/// Dispatches a user turn on an `OwnAgent` conversation: checks link state, mints an MCP token
/// bound to `link:{id}`, attaches ACP if needed, and sends the prompt without any pool fallback.
pub(crate) async fn send_prompt(
    assistant: &Arc<Assistant>,
    gateway: &Gateway,
    conversation_id: &str,
    person: &Person,
    message: &str,
    shown: Option<(&str, &[super::images::KeptImage])>,
) -> Result<(), (&'static str, String)> {
    let link_id = {
        let mut desk = assistant.desk();
        let conversation = desk
            .store
            .owned(conversation_id, &person.id)
            .ok_or(("not_found", "The conversation is gone.".to_owned()))?;
        if conversation.busy {
            return Err((
                "busy",
                "Moneypenny is still answering the last message.".to_owned(),
            ));
        }
        let Runner::OwnAgent { link_id } = &conversation.runner else {
            return Err((
                "bad_request",
                "This conversation does not use a linked agent.".to_owned(),
            ));
        };
        link_id.clone()
    };

    if !link_ready(gateway, &link_id, &person.id).await {
        record_lost_link(assistant, conversation_id, person, shown);
        return Ok(());
    }

    let remembered = knowledge::starting_reports(gateway, person).await;
    let settings = assistant_settings(gateway).await.ok();
    let cfg = assistant.config();
    let bounds = cfg.bounds();

    let (full_prompt, session_seed, handle_tx) = {
        let mut desk = assistant.desk();
        let marks_kept = gateway
            .registry
            .as_ref()
            .map_or(ai6::Limit::UNBOUNDED, |registry| {
                registry.limits().runs.exposures
            });
        let (remembered_reports, marks) = remembered;
        let conversation = desk
            .store
            .owned(conversation_id, &person.id)
            .ok_or(("not_found", "The conversation is gone.".to_owned()))?;
        conversation.note_memory_marks(marks, marks_kept);

        let seed = build_session_seed(conversation, &cfg, &remembered_reports, settings.as_ref());
        let mut parts = std::mem::take(&mut conversation.notes);
        parts.push(message.to_owned());
        let full_prompt = cut(&parts.join("\n\n"), cfg.limits.message_bytes.or_max());
        conversation.turn_reads.clear();
        if let Some((text, kept)) = shown {
            conversation.push(
                Entry {
                    role: Role::Person,
                    text: text.to_owned(),
                    at: now(),
                    data: (!kept.is_empty()).then(|| super::images::entry(kept)),
                },
                bounds,
            );
        }
        conversation.answered = false;
        conversation.set_busy(true);
        let existing = desk
            .own_agents
            .get(conversation_id)
            .filter(|handle| !handle.tx.is_closed())
            .map(|handle| handle.tx.clone());
        (full_prompt, seed, existing)
    };

    let tx = match handle_tx {
        Some(tx) => tx,
        None => match prepare_worker(gateway, assistant, conversation_id).await {
            Ok(Some((link_id, mcp_url, mcp_token, attached, worker_id, rx))) => {
                let handle = assistant
                    .desk()
                    .own_agents
                    .get(conversation_id)
                    .map(|h| h.tx.clone());
                let gw = gateway.clone();
                let ast = Arc::clone(assistant);
                let conv = conversation_id.to_owned();
                tokio::spawn(async move {
                    run_worker(
                        gw, ast, conv, worker_id, link_id, mcp_url, mcp_token, attached, rx,
                    )
                    .await;
                });
                let Some(tx) = handle else {
                    record_lost_link_after_turn(assistant, conversation_id);
                    return Ok(());
                };
                tx
            }
            Ok(None) => {
                let Some(tx) = assistant
                    .desk()
                    .own_agents
                    .get(conversation_id)
                    .filter(|h| !h.tx.is_closed())
                    .map(|h| h.tx.clone())
                else {
                    record_lost_link_after_turn(assistant, conversation_id);
                    return Ok(());
                };
                tx
            }
            Err(notice) => {
                record_notice_after_turn(assistant, conversation_id, notice);
                return Ok(());
            }
        },
    };

    if tx
        .send(Command::Prompt {
            text: full_prompt,
            session_seed,
        })
        .is_err()
    {
        record_lost_link_after_turn(assistant, conversation_id);
    }
    Ok(())
}

/// Sends `session/cancel` and clears any pending permission cards for an interrupted own-agent turn.
pub(crate) fn interrupt(desk: &mut Desk, conversation_id: &str, bounds: Bounds) -> bool {
    let Some(handle) = desk.own_agents.get(conversation_id) else {
        return false;
    };
    let sent = handle.tx.send(Command::Cancel).is_ok();
    cancel_pending_permissions(desk, conversation_id);
    if !sent && let Some(conversation) = desk.store.conversations.get_mut(conversation_id) {
        stopped(conversation, bounds);
    }
    true
}

/// Answers a pending `Role::Permission` prompt card (`allow` vs refuse).
pub(crate) fn answer_permission(
    assistant: &Assistant,
    conversation_id: &str,
    person_id: &str,
    request_id: &str,
    allow: bool,
) -> Result<(), (&'static str, String)> {
    let mut desk = assistant.desk();
    if desk.store.owned(conversation_id, person_id).is_none() {
        return Err(("not_found", "The conversation is gone.".to_owned()));
    }
    let Some(tx) = desk
        .pending_permissions
        .remove(&(conversation_id.to_owned(), request_id.to_owned()))
    else {
        return Err((
            "not_found",
            "That permission request is no longer pending.".to_owned(),
        ));
    };
    let _ = tx.send(Some(allow));
    Ok(())
}

/// Updates the permission mode on an own-agent conversation and forwards `session/set_mode` if supported.
pub(crate) fn set_mode(
    assistant: &Assistant,
    conversation_id: &str,
    person_id: &str,
    mode: PermissionMode,
) -> Result<(), (&'static str, String)> {
    let mut desk = assistant.desk();
    let conversation = desk
        .store
        .owned(conversation_id, person_id)
        .ok_or(("not_found", "The conversation is gone.".to_owned()))?;
    let Runner::OwnAgent { .. } = &conversation.runner else {
        return Err((
            "bad_request",
            "Permission modes apply only to linked agents.".to_owned(),
        ));
    };
    conversation.permission_mode = mode;
    conversation.record_meta();
    let _ = conversation
        .events
        .send(super::store::Event::PermissionMode {
            permission_mode: mode,
        });
    if let Some(handle) = desk.own_agents.get(conversation_id) {
        let _ = handle.tx.send(Command::SetMode { mode });
    }
    Ok(())
}

/// Changes a `configOptions` selection on the connected own agent (`session/set_config_option`).
pub(crate) async fn set_config_option(
    assistant: &Arc<Assistant>,
    gateway: &Gateway,
    conversation_id: &str,
    person_id: &str,
    config_id: &str,
    value: &str,
) -> Result<(), (&'static str, String)> {
    let mut handle_tx = {
        let desk = assistant.desk();
        let conversation = desk
            .store
            .conversations
            .get(conversation_id)
            .filter(|conv| conv.person_id == person_id)
            .ok_or(("not_found", "The conversation is gone.".to_owned()))?;
        let Runner::OwnAgent { .. } = &conversation.runner else {
            return Err((
                "bad_request",
                "Config options apply only to linked agents.".to_owned(),
            ));
        };
        if !conversation.agent_options.config_options.is_empty() {
            let valid = conversation
                .agent_options
                .config_options
                .iter()
                .find(|opt| opt.id == config_id)
                .is_some_and(|opt| opt.options.iter().any(|choice| choice.value == value));
            if !valid {
                return Err((
                    "bad_request",
                    "That option value is not offered by this agent.".to_owned(),
                ));
            }
        }
        desk.own_agents
            .get(conversation_id)
            .filter(|handle| !handle.tx.is_closed())
            .map(|handle| handle.tx.clone())
    };

    let mut refused = LOST_LINK_NOTICE;
    if handle_tx.is_none() {
        match prepare_worker(gateway, assistant, conversation_id).await {
            Ok(Some((link_id, mcp_url, mcp_token, attached, worker_id, rx))) => {
                handle_tx = assistant
                    .desk()
                    .own_agents
                    .get(conversation_id)
                    .map(|h| h.tx.clone());
                let gw = gateway.clone();
                let ast = Arc::clone(assistant);
                let conv = conversation_id.to_owned();
                tokio::spawn(async move {
                    run_worker(
                        gw, ast, conv, worker_id, link_id, mcp_url, mcp_token, attached, rx,
                    )
                    .await;
                });
            }
            Ok(None) => {}
            Err(notice) => refused = notice,
        }
    }

    let Some(tx) = handle_tx else {
        return Err(("unavailable", refused.to_owned()));
    };
    let (ack_tx, ack_rx) = oneshot::channel();
    if tx
        .send(Command::SetConfigOption {
            config_id: config_id.to_owned(),
            value: value.to_owned(),
            ack: Some(ack_tx),
        })
        .is_err()
    {
        return Err(("unavailable", LOST_LINK_NOTICE.to_owned()));
    }
    ack_rx
        .await
        .unwrap_or_else(|_| Err(("unavailable", LOST_LINK_NOTICE.to_owned())))
}

/// Tells every conversation on `link_id` whether its agent can be reached now.
fn tell_link(desk: &mut Desk, link_id: &str, link: LinkStatus) {
    for conv in desk.store.conversations.values() {
        if matches!(&conv.runner, Runner::OwnAgent { link_id: id } if id == link_id) {
            let _ = conv.events.send(Event::Link { link });
        }
    }
}

/// Called from [`super::links`] when a link's stream opens on a confirmed link.
pub(crate) fn on_link_connected(assistant: &Assistant, link_id: &str) {
    tell_link(&mut assistant.desk(), link_id, LinkStatus::Connected);
}

/// Whether the agent `runner` names can be reached now; `None` for Pool, which has no link.
pub(crate) async fn link_status(
    gateway: &Gateway,
    runner: &Runner,
    person_id: &str,
) -> Option<LinkStatus> {
    let Runner::OwnAgent { link_id } = runner else {
        return None;
    };
    Some(if link_ready(gateway, link_id, person_id).await {
        LinkStatus::Connected
    } else {
        LinkStatus::Lost
    })
}

/// Called from [`super::links`] when a link connection closes so idle workers detach and
/// busy conversations stop cleanly.
pub(crate) fn on_link_disconnected(assistant: &Assistant, link_id: &str) {
    let mut desk = assistant.desk();
    let bounds = assistant.config().bounds();
    desk.own_agents
        .retain(|_, handle| handle.link_id != link_id);
    let affected: Vec<String> = desk
        .store
        .conversations
        .values()
        .filter(|conv| {
            matches!(&conv.runner, Runner::OwnAgent { link_id: id } if id == link_id) && conv.busy
        })
        .map(|conv| conv.id.clone())
        .collect();
    for id in &affected {
        cancel_pending_permissions(&mut desk, id);
        if let Some(conv) = desk.store.conversations.get_mut(id) {
            conv.push(
                Entry {
                    role: Role::Error,
                    text: LOST_LINK_NOTICE.to_owned(),
                    at: now(),
                    data: None,
                },
                bounds,
            );
            conv.set_busy(false);
        }
    }
    tell_link(&mut desk, link_id, LinkStatus::Lost);
}

fn record_lost_link(
    assistant: &Assistant,
    conversation_id: &str,
    person: &Person,
    shown: Option<(&str, &[super::images::KeptImage])>,
) {
    let bounds = assistant.config().bounds();
    let mut desk = assistant.desk();
    let Some(conversation) = desk.store.owned(conversation_id, &person.id) else {
        return;
    };
    if let Some((text, kept)) = shown {
        conversation.push(
            Entry {
                role: Role::Person,
                text: text.to_owned(),
                at: now(),
                data: (!kept.is_empty()).then(|| super::images::entry(kept)),
            },
            bounds,
        );
    }
    conversation.push(
        Entry {
            role: Role::Error,
            text: LOST_LINK_NOTICE.to_owned(),
            at: now(),
            data: None,
        },
        bounds,
    );
    conversation.set_busy(false);
}

fn record_lost_link_after_turn(assistant: &Assistant, conversation_id: &str) {
    record_notice_after_turn(assistant, conversation_id, LOST_LINK_NOTICE);
}

fn record_notice_after_turn(assistant: &Assistant, conversation_id: &str, notice: &str) {
    let bounds = assistant.config().bounds();
    let mut desk = assistant.desk();
    let Some(conversation) = desk.store.conversations.get_mut(conversation_id) else {
        return;
    };
    if conversation.busy {
        conversation.push(
            Entry {
                role: Role::Error,
                text: notice.to_owned(),
                at: now(),
                data: None,
            },
            bounds,
        );
        conversation.set_busy(false);
    }
}

fn cancel_pending_permissions(desk: &mut Desk, conversation_id: &str) {
    let keys: Vec<(String, String)> = desk
        .pending_permissions
        .keys()
        .filter(|(conv, _)| conv == conversation_id)
        .cloned()
        .collect();
    for key in keys {
        if let Some(tx) = desk.pending_permissions.remove(&key) {
            let _ = tx.send(None);
        }
    }
}

async fn link_ready(gateway: &Gateway, link_id: &str, person_id: &str) -> bool {
    let Some(links) = gateway.agent_links.as_ref() else {
        return false;
    };
    if !links.tools(link_id) {
        return false;
    }
    let Some(registry) = gateway.registry.clone() else {
        return false;
    };
    let wanted = link_id.to_owned();
    let Ok(Ok(Some(record))) =
        tokio::task::spawn_blocking(move || registry.agent_link(&wanted)).await
    else {
        return false;
    };
    record.person_id == person_id && record.may_use_tools()
}

type PreparedWorker = (
    String,
    String,
    String,
    AttachedLines,
    String,
    mpsc::UnboundedReceiver<Command>,
);

async fn prepare_worker(
    gateway: &Gateway,
    assistant: &Assistant,
    conversation_id: &str,
) -> Result<Option<PreparedWorker>, &'static str> {
    let (link_id, person_id, bearer) = {
        let desk = assistant.desk();
        let Some(conv) = desk.store.conversations.get(conversation_id) else {
            return Err(LOST_LINK_NOTICE);
        };
        let Runner::OwnAgent { link_id } = &conv.runner else {
            return Err(LOST_LINK_NOTICE);
        };
        if let Some(existing) = desk.own_agents.get(conversation_id)
            && !existing.tx.is_closed()
        {
            return Ok(None);
        }
        (link_id.clone(), conv.person_id.clone(), conv.bearer.clone())
    };
    if resolve_signed_in(gateway, &bearer).await.is_err() {
        return Err(LOST_LINK_NOTICE);
    }
    if !link_ready(gateway, &link_id, &person_id).await {
        return Err(LOST_LINK_NOTICE);
    }
    let worker_id = Uuid::new_v4().to_string();
    let (tx, rx) = mpsc::unbounded_channel();
    {
        let mut desk = assistant.desk();
        if let Some(existing) = desk.own_agents.get(conversation_id)
            && !existing.tx.is_closed()
        {
            return Ok(None);
        }
        desk.own_agents.insert(
            conversation_id.to_owned(),
            OwnAgentHandle {
                id: worker_id.clone(),
                link_id: link_id.clone(),
                tx,
            },
        );
    }
    let cleanup = |assistant: &Assistant, worker_id: &str, notice: &'static str| {
        let mut desk = assistant.desk();
        if desk
            .own_agents
            .get(conversation_id)
            .is_some_and(|h| h.id == worker_id)
        {
            desk.own_agents.remove(conversation_id);
        }
        drop(desk);
        record_notice_after_turn(assistant, conversation_id, notice);
        notice
    };
    let Some(links) = gateway.agent_links.as_ref() else {
        return Err(cleanup(assistant, &worker_id, LOST_LINK_NOTICE));
    };
    let attached = match links.attach(&link_id) {
        Ok(attached) => attached.into_lines(),
        Err(Unattached::Busy) => return Err(cleanup(assistant, &worker_id, BUSY_LINK_NOTICE)),
        Err(Unattached::Gone) => return Err(cleanup(assistant, &worker_id, LOST_LINK_NOTICE)),
    };
    let cfg = assistant.config();
    let station = format!("link:{link_id}");
    let Some((mcp_token, _)) = assistant.issue_token(conversation_id, &station, &cfg) else {
        return Err(cleanup(assistant, &worker_id, LOST_LINK_NOTICE));
    };
    let mcp_url = format!("{}/v1/moneypenny/mcp", assistant.mcp_origin(gateway));
    Ok(Some((link_id, mcp_url, mcp_token, attached, worker_id, rx)))
}

fn build_session_seed(
    conversation: &super::store::Conversation,
    config: &AssistantConfig,
    remembered: &[ai6::directorates::registry::reports::Report],
    _settings: Option<&ai6::AssistantSettings>,
) -> String {
    let mut parts = guide::context();
    if let Some(seed_recap) = &conversation.seed_recap {
        parts.push(seed_recap.clone());
    }
    if let Some(recap) = recap_with_heading(
        conversation,
        config,
        "Earlier in this conversation (a recap; your session started anew):",
    ) {
        parts.push(recap);
    }
    let used: usize = parts.iter().map(String::len).sum();
    let room = match config.limits.context_bytes.get() {
        Some(bound) => bound
            .saturating_sub(u64::try_from(used).unwrap_or(u64::MAX))
            .min(
                config
                    .gateway
                    .memory_context_bytes
                    .get()
                    .unwrap_or(u64::MAX),
            ),
        None => config
            .gateway
            .memory_context_bytes
            .get()
            .unwrap_or(u64::MAX),
    };
    parts.extend(knowledge::starting_summaries(
        remembered,
        ai6::Limit::at(room),
        config.gateway.result_chars,
    ));
    parts.join("\n\n")
}

#[allow(clippy::too_many_arguments)]
async fn run_worker(
    gateway: Gateway,
    assistant: Arc<Assistant>,
    conversation_id: String,
    worker_id: String,
    link_id: String,
    mcp_url: String,
    mcp_token: String,
    attached: AttachedLines,
    mut rx: mpsc::UnboundedReceiver<Command>,
) {
    let suppress_replay = Arc::new(AtomicBool::new(false));
    // The session this worker opened and whether one of its turns is running: the agent speaks
    // only for the first, and asks only during the second.
    let session: Arc<std::sync::Mutex<Option<String>>> = Arc::default();
    let turn = Arc::new(AtomicBool::new(false));
    let session_req = Arc::clone(&session);
    let turn_req = Arc::clone(&turn);
    let session_notif = Arc::clone(&session);
    let turn_notif = Arc::clone(&turn);
    let seen_tools: Arc<std::sync::Mutex<HashSet<String>>> = Arc::default();

    let ast_req = Arc::clone(&assistant);
    let conv_req = conversation_id.clone();

    let ast_notif = Arc::clone(&assistant);
    let conv_notif = conversation_id.clone();
    let replay_notif = Arc::clone(&suppress_replay);
    let tools_notif = Arc::clone(&seen_tools);

    let ast_main = Arc::clone(&assistant);
    let gw_main = gateway.clone();
    let conv_main = conversation_id.clone();
    let link_main = link_id.clone();

    let result = Client
        .builder()
        .name("moneypenny".to_owned())
        .on_receive_request(
            async move |message: UntypedMessage, responder: Responder<wire::Answer>, _cx| {
                if message.method() == "session/request_permission" {
                    if !turn_req.load(Ordering::Acquire)
                        || !from_session(&session_req, &wire::params(&message))
                    {
                        let _ = responder.respond(wire::answer(&PermissionReply::cancelled()));
                        return Ok(());
                    }
                    let ast = Arc::clone(&ast_req);
                    let conv = conv_req.clone();
                    let asked: PermissionAsk = wire::params(&message);
                    tokio::spawn(async move {
                        let answer = handle_permission(ast, conv, asked).await;
                        let _ = responder.respond(wire::answer(&answer));
                    });
                } else {
                    let _ = responder
                        .respond_with_error(agent_client_protocol::Error::method_not_found());
                }
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_notification(
            async move |message: UntypedMessage, _cx| {
                if message.method() == "session/update"
                    && from_session(&session_notif, &wire::params(&message))
                {
                    let update: UpdateParams = wire::params(&message);
                    handle_session_update(
                        &ast_notif,
                        &conv_notif,
                        &update.update.unwrap_or_default(),
                        replay_notif.load(Ordering::Acquire),
                        turn_notif.load(Ordering::Acquire),
                        &tools_notif,
                    );
                }
                Ok(())
            },
            on_receive_notification!(),
        )
        .connect_with(
            attached,
            async move |cx: ConnectionTo<agent_client_protocol::Agent>| {
                drive_session(
                    &gw_main,
                    &ast_main,
                    &conv_main,
                    &link_main,
                    &mcp_url,
                    &mcp_token,
                    &suppress_replay,
                    &seen_tools,
                    &session,
                    &turn,
                    cx,
                    &mut rx,
                )
                .await
            },
        )
        .await;

    let bounds = assistant.config().bounds();
    let mut desk = assistant.desk();
    let is_ours = desk
        .own_agents
        .get(&conversation_id)
        .is_some_and(|handle| handle.id == worker_id);
    if is_ours {
        desk.own_agents.remove(&conversation_id);
    }
    cancel_pending_permissions(&mut desk, &conversation_id);
    if let Some(conv) = desk.store.conversations.get_mut(&conversation_id)
        && conv.busy
    {
        let disconnected = !gateway
            .agent_links
            .as_ref()
            .is_some_and(|links| links.connected(&link_id));
        let text = match result {
            Ok(()) if !disconnected => None,
            Ok(()) => Some(LOST_LINK_NOTICE.to_owned()),
            Err(_) if disconnected => Some(LOST_LINK_NOTICE.to_owned()),
            Err(error) => Some(format!("Moneypenny stopped: {error}")),
        };
        if let Some(msg) = text {
            conv.push(
                Entry {
                    role: Role::Error,
                    text: msg,
                    at: now(),
                    data: None,
                },
                bounds,
            );
        }
        conv.set_busy(false);
    }
}

#[allow(clippy::too_many_arguments)]
async fn drive_session(
    gateway: &Gateway,
    assistant: &Arc<Assistant>,
    conversation_id: &str,
    link_id: &str,
    mcp_url: &str,
    mcp_token: &str,
    suppress_replay: &AtomicBool,
    seen_tools: &std::sync::Mutex<HashSet<String>>,
    session: &std::sync::Mutex<Option<String>>,
    turn: &AtomicBool,
    cx: ConnectionTo<agent_client_protocol::Agent>,
    rx: &mut mpsc::UnboundedReceiver<Command>,
) -> Result<(), agent_client_protocol::Error> {
    let init = UntypedMessage::new(
        "initialize",
        Initialize {
            protocol_version: 1,
            client_capabilities: NoCapabilities {},
            client_info: ClientInfo {
                name: "moneypenny",
                version: env!("CARGO_PKG_VERSION"),
            },
        },
    )?;
    let init_res = wire::held(cx.send_request(init).block_task().await?);
    let (version, caps) = wire::object::<InitializeReply>(&init_res)
        .unwrap_or_default()
        .capabilities();
    if version != Some(1) || caps.mcp_capabilities.as_ref().and_then(|mcp| mcp.http) != Some(true) {
        let mut desk = assistant.desk();
        let bounds = assistant.config().bounds();
        if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
            conv.push(
                Entry {
                    role: Role::Error,
                    text: "Your agent does not support ACP v1 HTTP MCP.".to_owned(),
                    at: now(),
                    data: None,
                },
                bounds,
            );
            conv.set_busy(false);
        }
        return Ok(());
    }

    let bearer = format!("Bearer {mcp_token}");
    let mcp_servers = [McpServer {
        kind: "http",
        name: "moneypenny",
        url: mcp_url,
        headers: vec![Header {
            name: "Authorization",
            value: &bearer,
        }],
    }];

    let (prior_run, desired_mode) = {
        let desk = assistant.desk();
        let Some(conv) = desk.store.conversations.get(conversation_id) else {
            return Ok(());
        };
        (conv.run_id.clone(), conv.permission_mode)
    };

    let (session_id, session_res, fresh) = open_or_reconnect_session(
        &caps,
        &cx,
        &mcp_servers,
        prior_run.as_deref(),
        suppress_replay,
    )
    .await?;

    *session
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(session_id.clone());
    let mut opts = parse_agent_options(&session_res);
    // The person's mode reaches the agent before the app is told what the agent offers, so the
    // first announcement already names the mode it is in.
    if let Some(id) = agent_mode_for(desired_mode, &opts.mode_ids)
        && send_set_mode(&cx, &session_id, &id).await.is_ok()
    {
        opts.current_mode = Some(id);
    }
    {
        let mut desk = assistant.desk();
        let bounds = assistant.config().bounds();
        if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
            conv.run_id = Some(session_id.clone());
            conv.station = Some(format!("link:{link_id}"));
            if fresh {
                conv.session_needs_seed = true;
                if prior_run.is_some() {
                    conv.push(
                        Entry {
                            role: Role::Notice,
                            text: "Started a new session with your agent because the previous session could not be resumed.".to_owned(),
                            at: now(),
                            data: None,
                        },
                        bounds,
                    );
                }
            } else {
                conv.session_needs_seed = false;
            }
            conv.agent_options = opts.clone();
            if opts.model.is_some() {
                conv.model.clone_from(&opts.model);
            }
            let _ = conv.events.send(super::store::Event::AgentOptions {
                agent_options: conv.agent_options.clone(),
            });
        }
    }

    // A conversation with no turn for `idle_release` lets go of the link; its next message opens
    // the session again.
    let idle = assistant.config().own_agent.idle_release.0;
    let mut last_turn = Instant::now();
    loop {
        let wait = idle.saturating_sub(last_turn.elapsed());
        let Ok(Some(cmd)) = tokio::time::timeout(wait, rx.recv()).await else {
            break;
        };
        match cmd {
            Command::SetMode { mode } => {
                let offered = offered_modes(assistant, conversation_id);
                if let Some(id) = agent_mode_for(mode, &offered) {
                    set_agent_mode(assistant, conversation_id, &cx, &session_id, &id).await;
                }
            }
            Command::SetConfigOption {
                config_id,
                value,
                ack,
            } => {
                let res = send_set_config_option(
                    assistant,
                    conversation_id,
                    &cx,
                    &session_id,
                    &config_id,
                    &value,
                )
                .await;
                if let Some(tx) = ack {
                    let _ = tx.send(res);
                }
            }
            Command::Cancel => {}
            Command::Prompt { text, session_seed } => {
                assistant.renew_link_token(conversation_id);
                let bearer = assistant
                    .desk()
                    .store
                    .conversations
                    .get(conversation_id)
                    .map(|c| c.bearer.clone())
                    .unwrap_or_default();
                if resolve_signed_in(gateway, &bearer).await.is_err() {
                    let mut desk = assistant.desk();
                    let bounds = assistant.config().bounds();
                    if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
                        conv.push(
                            Entry {
                                role: Role::Error,
                                text: "Sign in again to talk to Moneypenny.".to_owned(),
                                at: now(),
                                data: None,
                            },
                            bounds,
                        );
                        conv.set_busy(false);
                    }
                    break;
                }
                seen_tools
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clear();
                let include_seed = {
                    let mut desk = assistant.desk();
                    let Some(conv) = desk.store.conversations.get_mut(conversation_id) else {
                        break;
                    };
                    let needs = conv.session_needs_seed && !session_seed.is_empty();
                    conv.session_needs_seed = false;
                    needs
                };
                let body = if include_seed {
                    format!("{session_seed}\n\n{text}")
                } else {
                    text
                };
                let prompt_msg = UntypedMessage::new(
                    "session/prompt",
                    Prompt {
                        session_id: &session_id,
                        prompt: [TextBlock {
                            kind: "text",
                            text: &body,
                        }],
                    },
                )?;
                // A turn is given up on after `answer_deadline` of silence, as a Station's is; a
                // request waiting for the person is not silence.
                let silence = assistant.config().gateway.answer_deadline.0.as_secs_f64();
                if let Some(conv) = assistant
                    .desk()
                    .store
                    .conversations
                    .get_mut(conversation_id)
                {
                    conv.heard_at = now();
                }
                let mut gave_up = false;
                let mut watch = tokio::time::interval(std::time::Duration::from_millis(250));
                watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                turn.store(true, Ordering::Release);
                let mut prompt_fut = std::pin::pin!(cx.send_request(prompt_msg).block_task());
                let prompt_result: Result<OpaqueJson, agent_client_protocol::Error> = loop {
                    tokio::select! {
                        res = &mut prompt_fut => break res.map(wire::held),
                        _ = watch.tick() => {
                            let quiet = {
                                let desk = assistant.desk();
                                !desk
                                    .pending_permissions
                                    .keys()
                                    .any(|(conversation, _)| conversation == conversation_id)
                                    && desk
                                        .store
                                        .conversations
                                        .get(conversation_id)
                                        .is_some_and(|conv| now() - conv.heard_at > silence)
                            };
                            if quiet {
                                if let Ok(cancel) = UntypedMessage::new(
                                    "session/cancel",
                                    Cancel {
                                        session_id: &session_id,
                                    },
                                ) {
                                    let _ = cx.send_notification(cancel);
                                }
                                gave_up = true;
                                break Err(agent_client_protocol::Error::internal_error());
                            }
                        }
                        maybe_cmd = rx.recv() => match maybe_cmd {
                            Some(Command::Cancel) => {
                                if let Ok(cancel) = UntypedMessage::new(
                                    "session/cancel",
                                    Cancel {
                                        session_id: &session_id,
                                    },
                                ) {
                                    let _ = cx.send_notification(cancel);
                                }
                            }
                            Some(Command::SetMode { mode }) => {
                                let offered = offered_modes(assistant, conversation_id);
                                if let Some(id) = agent_mode_for(mode, &offered) {
                                    set_agent_mode(assistant, conversation_id, &cx, &session_id, &id).await;
                                }
                            }
                            Some(Command::SetConfigOption { ack, .. }) => {
                                if let Some(tx) = ack {
                                    let _ = tx.send(Err(("busy", "Wait for the current answer to finish.".to_owned())));
                                }
                            }
                            Some(Command::Prompt { .. }) => {
                                let bounds = assistant.config().bounds();
                                if let Some(conv) = assistant
                                    .desk()
                                    .store
                                    .conversations
                                    .get_mut(conversation_id)
                                {
                                    conv.push(
                                        Entry {
                                            role: Role::Error,
                                            text: "Moneypenny is still answering the last message; \
                                                   send this one when she is done."
                                                .to_owned(),
                                            at: now(),
                                            data: None,
                                        },
                                        bounds,
                                    );
                                }
                            }
                            None => return Ok(()),
                        }
                    }
                };
                // Let queued notifications arriving just ahead of the prompt answer finish processing.
                tokio::task::yield_now().await;
                turn.store(false, Ordering::Release);
                let bounds = assistant.config().bounds();
                match prompt_result {
                    Ok(answer) => {
                        let answer: PromptAnswer = wire::object(&answer).unwrap_or_default();
                        let cancelled = answer.stop_reason.as_deref() == Some("cancelled");
                        let mut desk = assistant.desk();
                        if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
                            if cancelled {
                                stopped(conv, bounds);
                            } else {
                                let done = AssistantEvent::new(EVENT_COMPLETED, answer.text);
                                apply_event(conv, &done, bounds);
                            }
                        }
                    }
                    Err(err) => {
                        let disconnected = !gateway
                            .agent_links
                            .as_ref()
                            .is_some_and(|links| links.connected(link_id));
                        let mut desk = assistant.desk();
                        if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
                            if disconnected {
                                conv.push(
                                    Entry {
                                        role: Role::Error,
                                        text: LOST_LINK_NOTICE.to_owned(),
                                        at: now(),
                                        data: None,
                                    },
                                    bounds,
                                );
                                conv.set_busy(false);
                            } else {
                                let msg = if gave_up {
                                    format!(
                                        "Your agent said nothing for {silence:.0} seconds, so \
                                         Moneypenny stopped waiting for it."
                                    )
                                } else {
                                    err.to_string()
                                };
                                let failed = AssistantEvent::new(
                                    EVENT_FAILED,
                                    Some(or_unknown(&msg).to_owned()),
                                );
                                apply_event(conv, &failed, bounds);
                            }
                        }
                        if disconnected {
                            break;
                        }
                    }
                }
                last_turn = Instant::now();
            }
        }
    }
    Ok(())
}

/// Lets go of the link a conversation holds when its last socket has closed and no turn is
/// running, so another conversation can use it; its next message opens the session again.
pub(crate) fn release_unwatched(assistant: &Assistant, conversation_id: &str) {
    let mut desk = assistant.desk();
    let idle = desk
        .store
        .conversations
        .get(conversation_id)
        .is_some_and(|conv| !conv.busy && conv.events.receiver_count() == 0);
    if idle {
        desk.own_agents.remove(conversation_id);
    }
}

/// Whether `params` name the session this worker opened (any while it is still opening one).
fn from_session(session: &std::sync::Mutex<Option<String>>, params: &SessionNamed) -> bool {
    let Some(named) = params.session_id.as_deref() else {
        return false;
    };
    session
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_deref()
        .is_none_or(|ours| ours == named)
}

async fn open_or_reconnect_session(
    caps: &AgentCapabilities,
    cx: &ConnectionTo<agent_client_protocol::Agent>,
    mcp_servers: &[McpServer<'_>],
    prior_run: Option<&str>,
    suppress_replay: &AtomicBool,
) -> Result<(String, OpaqueJson, bool), agent_client_protocol::Error> {
    if let Some(existing) = prior_run {
        let session = |session_id| OpenSession {
            session_id,
            cwd: ".",
            mcp_servers,
        };
        if caps
            .session_capabilities
            .as_ref()
            .is_some_and(|sessions| sessions.resume.is_some())
        {
            let msg = UntypedMessage::new("session/resume", session(Some(existing)))?;
            let resumed = cx.send_request(msg).block_task().await.map(wire::held);
            if let Ok(res) = resumed {
                let sid = wire::object::<SessionReply>(&res)
                    .and_then(|reply| reply.session_id)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| existing.to_owned());
                return Ok((sid, res, false));
            }
        }
        if caps.load_session == Some(true) {
            let msg = UntypedMessage::new("session/load", session(Some(existing)))?;
            suppress_replay.store(true, Ordering::Release);
            let loaded = cx.send_request(msg).block_task().await.map(wire::held);
            tokio::task::yield_now().await;
            suppress_replay.store(false, Ordering::Release);
            if let Ok(res) = loaded {
                return Ok((existing.to_owned(), res, false));
            }
        }
    }

    let msg = UntypedMessage::new(
        "session/new",
        OpenSession {
            session_id: None,
            cwd: ".",
            mcp_servers,
        },
    )?;
    let res = wire::held(cx.send_request(msg).block_task().await?);
    let sid = wire::object::<SessionReply>(&res)
        .and_then(|reply| reply.session_id)
        .unwrap_or_else(|| "session-1".to_owned());
    Ok((sid, res, true))
}

/// The mode ids the agent offered this conversation.
fn offered_modes(assistant: &Assistant, conversation_id: &str) -> Vec<String> {
    assistant
        .desk()
        .store
        .conversations
        .get(conversation_id)
        .map(|conv| conv.agent_options.mode_ids.clone())
        .unwrap_or_default()
}

/// The agent mode that carries `mode`: its own id when offered, else the most restrictive of
/// the modes the agent offers that are at least as strict as `mode` (plan, manual, auto, full
/// access). A choice is never left as a laxer mode: with none strict enough, nothing is sent
/// and the app shows the agent's own mode.
fn agent_mode_for(mode: PermissionMode, offered: &[String]) -> Option<String> {
    if let Some(id) = offered.iter().find(|id| id.as_str() == mode.id()) {
        return Some(id.clone());
    }
    const STRICTEST_FIRST: [PermissionMode; 4] = [
        PermissionMode::Plan,
        PermissionMode::Manual,
        PermissionMode::Auto,
        PermissionMode::FullAccess,
    ];
    let wanted = STRICTEST_FIRST.iter().position(|known| *known == mode)?;
    STRICTEST_FIRST[..wanted]
        .iter()
        .find_map(|known| offered.iter().find(|id| id.as_str() == known.id()))
        .cloned()
}

/// Sends `session/set_mode` and, when the agent took it, shows that mode as the agent's.
async fn set_agent_mode(
    assistant: &Assistant,
    conversation_id: &str,
    cx: &ConnectionTo<agent_client_protocol::Agent>,
    session_id: &str,
    mode_id: &str,
) {
    if send_set_mode(cx, session_id, mode_id).await.is_ok() {
        note_current_mode(assistant, conversation_id, mode_id);
    }
}

/// Keeps the mode the agent is in and tells the app, in the agent's options.
fn note_current_mode(assistant: &Assistant, conversation_id: &str, mode_id: &str) {
    let mut desk = assistant.desk();
    if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
        conv.agent_options.current_mode = Some(mode_id.to_owned());
        let _ = conv.events.send(super::store::Event::AgentOptions {
            agent_options: conv.agent_options.clone(),
        });
    }
}

async fn send_set_mode(
    cx: &ConnectionTo<agent_client_protocol::Agent>,
    session_id: &str,
    mode_id: &str,
) -> Result<(), String> {
    let msg = UntypedMessage::new(
        "session/set_mode",
        SetMode {
            session_id,
            mode_id,
        },
    )
    .map_err(|e| e.to_string())?;
    let _ = cx
        .send_request(msg)
        .block_task()
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

async fn send_set_config_option(
    assistant: &Assistant,
    conversation_id: &str,
    cx: &ConnectionTo<agent_client_protocol::Agent>,
    session_id: &str,
    config_id: &str,
    value: &str,
) -> Result<(), (&'static str, String)> {
    let msg = UntypedMessage::new(
        "session/set_config_option",
        SetConfigOption {
            session_id,
            config_id,
            value,
        },
    )
    .map_err(|e| ("internal", e.to_string()))?;
    let answer = wire::held(
        cx.send_request(msg)
            .block_task()
            .await
            .map_err(|e| ("unavailable", e.to_string()))?,
    );
    let mut desk = assistant.desk();
    if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
        let mut updated = parse_agent_options(&answer);
        if updated.config_options.is_empty() {
            updated = conv.agent_options.clone();
            for opt in &mut updated.config_options {
                if opt.id == config_id {
                    opt.current_value = value.to_owned();
                }
            }
            refresh_model_effort(&mut updated);
        } else if updated.mode_ids.is_empty() {
            updated.mode_ids.clone_from(&conv.agent_options.mode_ids);
        }
        if updated.current_mode.is_none() {
            updated
                .current_mode
                .clone_from(&conv.agent_options.current_mode);
        }
        conv.agent_options = updated;
        if conv.agent_options.model.is_some() {
            conv.model.clone_from(&conv.agent_options.model);
        }
        let _ = conv.events.send(super::store::Event::AgentOptions {
            agent_options: conv.agent_options.clone(),
        });
    }
    Ok(())
}

fn parse_agent_options(payload: &OpaqueJson) -> AgentOptions {
    let mut out = AgentOptions::default();
    let offered: SessionOptions = wire::object(payload).unwrap_or_default();
    for item in offered.config_options {
        if item.kind.as_deref().unwrap_or("select") != "select" {
            continue;
        }
        let Some(id) = item.id else {
            continue;
        };
        let name = item.name.unwrap_or_else(|| id.clone());
        let options = item
            .options
            .into_iter()
            .filter_map(|choice| {
                let value = choice.value?;
                Some(AgentOptionChoice {
                    name: choice.name.unwrap_or_else(|| value.clone()),
                    value,
                    description: choice.description,
                })
            })
            .collect();
        out.config_options.push(AgentConfigOption {
            id,
            name,
            category: item.category,
            current_value: item.current_value.unwrap_or_default(),
            options,
        });
    }
    if let Some(modes) = offered.modes {
        out.current_mode = modes.current_mode_id;
        out.mode_ids = modes
            .available_modes
            .into_iter()
            .filter_map(|mode| mode.id)
            .collect();
    }
    refresh_model_effort(&mut out);
    out
}

fn refresh_model_effort(opts: &mut AgentOptions) {
    opts.model = opts
        .config_options
        .iter()
        .find(|o| o.category.as_deref() == Some("model") || o.id == "model")
        .map(|o| o.current_value.clone())
        .filter(|v| !v.is_empty());
    opts.effort = opts
        .config_options
        .iter()
        .find(|o| o.category.as_deref() == Some("thought_level") || o.id == "effort")
        .map(|o| o.current_value.clone())
        .filter(|v| !v.is_empty());
}

fn handle_session_update(
    assistant: &Assistant,
    conversation_id: &str,
    update: &OpaqueJson,
    suppress: bool,
    in_turn: bool,
    seen_tools: &std::sync::Mutex<HashSet<String>>,
) {
    let kind: UpdateKind = wire::object(update).unwrap_or_default();
    let kind = kind.session_update.unwrap_or_default();
    let cfg = assistant.config();
    let bounds = cfg.bounds();
    // What an agent says of its turn counts only while a turn of the person's runs.
    let suppress = suppress || !in_turn;
    match kind.as_str() {
        "agent_message_chunk" if !suppress => {
            let chunk: MessageChunk = wire::object(update).unwrap_or_default();
            if let Some(content) = chunk.content
                && content.kind.as_deref() == Some("text")
                && let Some(text) = content.text
                && !text.is_empty()
            {
                let mut desk = assistant.desk();
                if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
                    conv.heard_at = now();
                    let event = AssistantEvent::new(EVENT_TEXT, Some(text));
                    apply_event(conv, &event, bounds);
                }
            }
        }
        "tool_call" | "tool_call_update" if !suppress => {
            let call: ToolUpdate = wire::object(update).unwrap_or_default();
            let call_id = call.tool_call_id.unwrap_or_default();
            let Some(title) = call.title.filter(|t| !t.trim().is_empty()) else {
                return;
            };
            let fresh = {
                let mut seen = seen_tools
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                call_id.is_empty() || (seen.len() < SEEN_TOOLS_MOST && seen.insert(call_id))
            };
            if fresh {
                let mut desk = assistant.desk();
                if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
                    conv.heard_at = now();
                    let mut event = AssistantEvent::new(EVENT_TOOL, None);
                    event.tools = vec![cut(&title, cfg.own_agent.card_input_bytes.or_max())];
                    apply_event(conv, &event, bounds);
                }
            }
        }
        "config_option_update" => {
            let mut opts = parse_agent_options(update);
            let mut desk = assistant.desk();
            if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
                if opts.mode_ids.is_empty() {
                    opts.mode_ids.clone_from(&conv.agent_options.mode_ids);
                }
                if opts.current_mode.is_none() {
                    opts.current_mode
                        .clone_from(&conv.agent_options.current_mode);
                }
                conv.agent_options = opts;
                if conv.agent_options.model.is_some() {
                    conv.model.clone_from(&conv.agent_options.model);
                }
                let _ = conv.events.send(super::store::Event::AgentOptions {
                    agent_options: conv.agent_options.clone(),
                });
            }
        }
        "current_mode_update" => {
            let mode: ModeUpdate = wire::object(update).unwrap_or_default();
            if let Some(id) = mode.current_mode_id {
                note_current_mode(assistant, conversation_id, &id);
            }
        }
        "available_commands_update" => {
            let announced_commands: CommandsUpdate = wire::object(update).unwrap_or_default();
            if let Some(cmds) = announced_commands.available_commands {
                let mut event = AssistantEvent::new(EVENT_COMMANDS, None);
                event.commands = cmds
                    .iter()
                    .take(COMMANDS_MOST)
                    .filter_map(|cmd| {
                        let cmd: wire::Command = wire::object(cmd).unwrap_or_default();
                        Some(ai6::AssistantCommand {
                            name: cmd.name?,
                            description: cmd.description.unwrap_or_default(),
                            input_hint: cmd.input.and_then(|input| input.hint),
                        })
                    })
                    .collect();
                let commands = announced(&event, &cfg);
                let mut desk = assistant.desk();
                if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
                    conv.commands = commands;
                }
            }
        }
        "usage_update" => {
            let usage: UsageUpdate = wire::object(update).unwrap_or_default();
            let mut desk = assistant.desk();
            if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
                if let Some(used) = usage.used {
                    conv.spent_tokens = conv.spent_tokens.saturating_add(used);
                }
                if let Some(amount) = usage.cost.and_then(|cost| cost.amount) {
                    let micros = (amount * 1_000_000.0).round().max(0.0) as u64;
                    conv.spent_micro_usd = conv.spent_micro_usd.saturating_add(micros);
                }
            }
        }
        _ => {}
    }
}

async fn handle_permission(
    assistant: Arc<Assistant>,
    conversation_id: String,
    asked: PermissionAsk,
) -> PermissionReply {
    let tool_call = asked.tool_call.unwrap_or_default();
    let cfg = assistant.config();
    let card_bytes = cfg.own_agent.card_input_bytes.or_max();
    let title = cut(
        tool_call.title.as_deref().unwrap_or("Use a tool"),
        card_bytes,
    );
    let kind = tool_call.kind.as_deref().map(|kind| cut(kind, KIND_BYTES));
    let raw_input = tool_call.raw_input.unwrap_or_default();
    let options = asked.options;
    // Allowing once is the only allowance a person's click or a mode gives; the permanent one is
    // used only when the agent offers nothing else, and is then said so. An option of any other
    // kind is never taken for an allowance.
    let allow_once = pick_option(&options, &["allow_once"]);
    let permanent = allow_once.is_none();
    let allow_opt = allow_once.or_else(|| pick_option(&options, &["allow_always"]));
    let reject_opt = pick_option(&options, &["reject_once", "reject_always"]);

    let mode = assistant
        .desk()
        .store
        .conversations
        .get(&conversation_id)
        .map(|conv| conv.permission_mode)
        .unwrap_or_default();

    enum Action {
        Allow,
        Refuse,
        Ask,
    }
    // Plan allows what only looks: a fetch sends the machine's data out, so it asks like the rest
    // would in the other modes, and is refused here.
    let looks = matches!(kind.as_deref(), Some("read" | "search" | "think"));
    let read_like = looks || kind.as_deref() == Some("fetch");
    let action = match mode {
        PermissionMode::FullAccess => Action::Allow,
        PermissionMode::Plan => {
            if looks {
                Action::Allow
            } else {
                Action::Refuse
            }
        }
        PermissionMode::Auto => {
            if read_like || kind.as_deref() == Some("edit") {
                Action::Allow
            } else {
                Action::Ask
            }
        }
        PermissionMode::Manual => Action::Ask,
    };

    let action = match action {
        Action::Allow | Action::Ask if allow_opt.is_none() => Action::Refuse,
        other => other,
    };
    match action {
        Action::Allow => {
            if permanent {
                note_permanent_allowance(&assistant, &conversation_id, &title);
            }
            return select_outcome(allow_opt.as_deref());
        }
        Action::Refuse => return select_outcome(reject_opt.as_deref()),
        Action::Ask => {}
    }

    let request_id = format!("perm-{}", Uuid::new_v4().simple());
    let (tx, rx) = oneshot::channel::<Option<bool>>();
    let bounds = cfg.bounds();
    let timeout = cfg.own_agent.permission_timeout.0;
    let deadline = tokio::time::Instant::now() + timeout;
    let expires_at = now() + timeout.as_secs_f64();
    use ai6::wire::assistant_events::{PermissionCard, PermissionInput, PermissionStatus};
    let card = PermissionCard {
        id: request_id.clone(),
        title: title.clone(),
        kind,
        input: Some(PermissionInput::from(shown_input(
            &assistant,
            &conversation_id,
            &raw_input,
            card_bytes,
        ))),
        status: PermissionStatus::Pending,
        allow_label: if permanent {
            "Allow permanently"
        } else {
            "Allow once"
        }
        .to_owned(),
        refuse_label: "Refuse".to_owned(),
        expires_at: Some(expires_at),
        note: permanent.then(|| PERMANENT_NOTE.to_owned()),
        reason: None,
    };

    {
        let mut desk = assistant.desk();
        // Only so many requests wait for the person at once; the agent's next one is refused.
        // The count and the insert are under one lock, so a burst cannot pass the cap together.
        let waiting = desk
            .pending_permissions
            .keys()
            .filter(|(conversation, _)| *conversation == conversation_id)
            .count();
        if !cfg.own_agent.pending_permissions.allows(waiting + 1) {
            return select_outcome(reject_opt.as_deref());
        }
        if let Some(conv) = desk.store.conversations.get_mut(&conversation_id) {
            conv.push(
                Entry {
                    role: Role::Permission,
                    text: title,
                    at: now(),
                    data: Some(super::store::EntryData::Permission(card.clone())),
                },
                bounds,
            );
            desk.pending_permissions
                .insert((conversation_id.clone(), request_id.clone()), tx);
        } else {
            return PermissionReply::cancelled();
        }
    }

    let decision = tokio::time::timeout_at(deadline, rx).await;
    let (status, outcome) = match decision {
        Ok(Ok(Some(true))) => (
            PermissionStatus::Allowed,
            select_outcome(allow_opt.as_deref()),
        ),
        Ok(Ok(Some(false))) => (
            PermissionStatus::Refused,
            select_outcome(reject_opt.as_deref()),
        ),
        Ok(Ok(None)) | Ok(Err(_)) => (PermissionStatus::Cancelled, PermissionReply::cancelled()),
        Err(_) => {
            assistant
                .desk()
                .pending_permissions
                .remove(&(conversation_id.clone(), request_id.clone()));
            (
                PermissionStatus::Refused,
                select_outcome(reject_opt.as_deref()),
            )
        }
    };

    let mut updated = card;
    updated.status = status;
    updated.reason = decision.is_err().then(|| "timed out".to_owned());
    let mut desk = assistant.desk();
    if let Some(conv) = desk.store.conversations.get_mut(&conversation_id) {
        conv.show_permission(updated);
    }
    outcome
}

const PERMANENT_NOTE: &str = "This allows it permanently in your agent.";

/// Says in the conversation, and so in its log, that an automatic allowance was the permanent
/// one, the only kind the agent offered.
fn note_permanent_allowance(assistant: &Assistant, conversation_id: &str, title: &str) {
    let bounds = assistant.config().bounds();
    let mut desk = assistant.desk();
    if let Some(conv) = desk.store.conversations.get_mut(conversation_id) {
        conv.push(
            Entry {
                role: Role::Notice,
                text: format!("Allowed {title}. {PERMANENT_NOTE}"),
                at: now(),
                data: None,
            },
            bounds,
        );
    }
}

/// What a card names as a tool's kind: a word, never a paragraph.
const KIND_BYTES: usize = 32;

/// A tool's input for the card: its JSON as text, with the person's tokens taken out as the log
/// does, and cut to `limit` bytes.
fn shown_input(
    assistant: &Assistant,
    conversation_id: &str,
    input: &OpaqueJson,
    limit: usize,
) -> Option<String> {
    if input.is_null() {
        return None;
    }
    let secrets = assistant
        .desk()
        .store
        .conversations
        .get(conversation_id)
        .map(|conv| conv.secrets())
        .unwrap_or_default();
    let text = super::log::redact(&serde_json::to_string(input).ok()?, &secrets);
    let shown = cut(&text, limit);
    Some(if shown.len() < text.len() {
        format!("{shown}...")
    } else {
        shown
    })
}

fn pick_option(options: &[AskedOption], wanted_kinds: &[&str]) -> Option<String> {
    options
        .iter()
        .find(|opt| {
            opt.kind
                .as_deref()
                .is_some_and(|k| wanted_kinds.contains(&k))
        })
        .and_then(|opt| opt.option_id.clone())
}

fn select_outcome(option_id: Option<&str>) -> PermissionReply {
    PermissionReply::selecting(option_id)
}
