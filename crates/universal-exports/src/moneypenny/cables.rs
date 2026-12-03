//! Moneypenny's Cables, as Universal Exports keeps them in line.
//!
//! The Station serves her Cable tools; Universal Exports decides what they may do. Each job
//! carries the Operations where the person holds `cable.send` or `cable.read` (at most
//! `[assistant.limits] cable_grants`). A Station asks again before each Cable call
//! (`GET /v1/station/assistant/cables`), so a permission lost mid-turn stops it. Every Cable she
//! sends reaches the app as a proposal, because a Cable reaches other people and Agents: the
//! person confirms it (audited `moneypenny.confirmed`, then sent by the Station that holds it)
//! or cancels it. Every Cable sent for the person is audited `moneypenny.cable.sent`, with the
//! person as actor.

mod own;

pub(super) use own::{is_cable_tool, listings as own_listings};

use std::collections::BTreeSet;
use std::time::Duration;

use ai6::Authorizer;
use ai6::{
    AssistantCable, AssistantCableDecision, AssistantCableGrant, AssistantEvent, AuditRecord,
    EVENT_CABLE_PROPOSAL, EVENT_CABLE_SENT, Limit,
};
use axum::http::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use super::actions::{self, CableHold, Draft, Proposal, Scope};
use super::store::{Bounds, Conversation, Entry, Role};
use super::tools::Call;
use super::{
    Assistant, AssistantConfig, Control, audit, control_job, digest, now, proposals_full,
    room_for_proposal,
};
use crate::{Gateway, authorize_resource_action, resolve_signed_in};

/// What to do once the desk lock is released: audit records to write and notes to give
/// Moneypenny with a message of their own (conversation, person, note).
#[derive(Default)]
pub(super) struct After {
    audits: Vec<AuditRecord>,
    notes: Vec<(String, String, String)>,
    /// Held Cables to drop, by conversation, that could not become proposals.
    discards: Vec<(String, CableHold)>,
}

/// The Operations where `person` may send or read Cables: those the Stations check in with,
/// at most `most`, in order. Empty when the gateway has no Registry or authorizer.
pub(super) async fn grants(
    gateway: &Gateway,
    person: &ai6::Person,
    most: Limit,
) -> Vec<AssistantCableGrant> {
    let (Some(registry), Ok(authorizer)) = (gateway.registry.clone(), gateway.authorizer()) else {
        return Vec::new();
    };
    let person = person.clone();
    tokio::task::spawn_blocking(move || {
        let records = registry.stations(Duration::MAX).ok()?;
        let tree = crate::tree::OperationTree::from_check_ins(&records);
        let operations: BTreeSet<String> = records
            .into_iter()
            .flat_map(|station| station.into_check_in().common.operations)
            .filter(|operation| ai6::directorates::section_00::assistant::valid_identity(operation))
            .collect();
        let mut grants = Vec::new();
        for operation in operations {
            let allowed = |action: &str| {
                authorizer
                    .authorize(crate::tree::operation_request(
                        person.clone(),
                        action,
                        &operation,
                        &tree,
                    ))
                    .is_ok_and(|decision| decision.allowed)
            };
            if !most.allows(grants.len() + 1) {
                break;
            }
            let (send, read) = (allowed("cable.send"), allowed("cable.read"));
            if send || read {
                grants.push(AssistantCableGrant {
                    operation,
                    send,
                    read,
                });
            }
        }
        Some(grants)
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default()
}

/// Records one Cable event of a Station's report in the conversation, refusing a proposed
/// body past the `cables` record's `body_bytes` ([`AssistantConfig::with_cable_limits`]).
pub(super) fn apply(
    conversation: &mut Conversation,
    event: &AssistantEvent,
    station: &str,
    bounds: Bounds,
    config: &AssistantConfig,
    after: &mut After,
) {
    match event.kind.as_str() {
        EVENT_CABLE_PROPOSAL => {
            if let Some(cable) = &event.cable {
                propose(conversation, cable, station, bounds, config, after);
            }
        }
        EVENT_CABLE_SENT => {
            if let Some(cable) = &event.cable {
                sent(conversation, cable, config, after);
            }
        }
        _ => {}
    }
}

/// A Cable the Station holds becomes a proposal the person confirms or cancels.
fn propose(
    conversation: &mut Conversation,
    cable: &AssistantCable,
    station: &str,
    bounds: Bounds,
    config: &AssistantConfig,
    after: &mut After,
) {
    let Some(body) = cable.body.clone() else {
        return;
    };
    let valid = ai6::directorates::section_00::assistant::valid_identity;
    // What the person sees is everything the Station will send, and the digest the Station
    // checks at confirmation is computed here again from exactly that.
    let shown = json!({
        "operation": cable.operation,
        "recipient": cable.recipient,
        "ttl_seconds": cable.ttl_seconds,
        "body": body,
    });
    if !valid(&cable.id)
        || !valid(&cable.operation)
        || !valid(&cable.target)
        || !valid(&cable.recipient)
        || cable.request_digest() != cable.digest
        || !config.cable_body_bytes.allows(body.len())
        || actions::hidden_characters(&shown, "cable").is_err()
        || actions::hidden_characters(&Value::String(cable.target.clone()), "target").is_err()
    {
        conversation.push(
            Entry {
                role: Role::Error,
                text: "Moneypenny asked to send a Cable that cannot be shown as it is; it was \
                       not sent."
                    .to_owned(),
                at: now(),
                data: None,
            },
            bounds,
        );
        return;
    }
    let hold = CableHold {
        held_id: cable.id.clone(),
        digest: cable.digest.clone(),
        station: station.to_owned(),
    };
    if !room_for_proposal(conversation, &config.gateway) {
        // The Station drops what cannot be shown; nothing waits unseen.
        conversation.push(
            Entry {
                role: Role::Error,
                text: format!(
                    "Moneypenny asked to send a Cable, but {}",
                    proposals_full(&config.gateway)
                ),
                at: now(),
                data: None,
            },
            bounds,
        );
        after.discards.push((conversation.id.clone(), hold));
        return;
    }
    let reply = cable.target.starts_with("reply:");
    let lifetime = match cable.ttl_seconds {
        Some(ttl) => format!("{ttl} seconds"),
        None => format!("{} seconds", config.cable_default_ttl.0.as_secs_f64()),
    };
    let summary = format!(
        "{} {} in Operation {}, valid for {lifetime}, held because Moneypenny has read text \
         from outside AI6",
        if reply { "Reply" } else { "Send a Cable to" },
        if reply {
            format!(
                "to Cable {} (to {})",
                cable.target.trim_start_matches("reply:"),
                cable.recipient
            )
        } else {
            cable.recipient.clone()
        },
        cable.operation
    );
    let proposal = Proposal {
        id: format!("proposal-{}", Uuid::new_v4().simple()),
        tool: if reply {
            "reply_to_cable"
        } else {
            "send_cable"
        },
        draft: Draft {
            call: Call {
                method: Method::from_bytes(b"CABLE").unwrap_or(Method::POST),
                path: cable.target.clone(),
                body: Some(
                    ai6::wire::OpaqueJson::capture(&shown).expect("a cable is written as JSON"),
                ),
            },
            scope: Scope::Operation(cable.operation.clone()),
            action: "cable.send",
            summary: summary.clone(),
        },
        status: "pending",
        created_at: now(),
        run: digest(&conversation.bearer),
        result: None,
        receipt: None,
        work: None,
        cable: Some(hold),
        own_cable: None,
        evidence: conversation.evidence(),
        guard: None,
    };
    conversation.push(
        Entry {
            role: Role::Proposal,
            text: summary,
            at: proposal.created_at,
            data: Some(super::store::EntryData::Proposal(Box::new(
                proposal.shown(),
            ))),
        },
        bounds,
    );
    conversation.proposals.push(proposal);
}

/// A Cable left for the person: audited, and the proposal it answers is done.
fn sent(
    conversation: &mut Conversation,
    cable: &AssistantCable,
    config: &AssistantConfig,
    after: &mut After,
) {
    let Some(cable_id) = cable.cable_id.clone() else {
        return;
    };
    after.audits.push(AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: conversation.person_id.clone(),
        action: "moneypenny.cable.sent".to_owned(),
        operation: cable.operation.clone(),
        resource: None,
        target: super::cut(
            &format!("{} {cable_id}", conversation.id),
            config.gateway.audit_target_bytes.or_max(),
        ),
        at: now(),
    });
    let held = conversation.proposals.iter().find(|proposal| {
        proposal.status == "confirming"
            && proposal
                .cable
                .as_ref()
                .is_some_and(|hold| hold.held_id == cable.id)
    });
    if let Some(proposal) = held.map(|proposal| proposal.id.clone()) {
        finish(
            conversation,
            &proposal,
            Ok(format!("Sent as Cable {cable_id}.")),
            after,
        );
    }
}

/// Sets a Cable proposal's outcome and tells Moneypenny: with her next message when she is
/// answering, else with one of its own.
fn finish(
    conversation: &mut Conversation,
    proposal_id: &str,
    outcome: Result<String, String>,
    after: &mut After,
) {
    let Some(proposal) = conversation
        .proposals
        .iter_mut()
        .find(|proposal| proposal.id == proposal_id)
    else {
        return;
    };
    let (status, result) = match outcome {
        Ok(text) => ("done", text),
        Err(text) => ("failed", text),
    };
    proposal.status = status;
    proposal.result = Some(result.clone());
    let shown = proposal.clone();
    conversation.show_proposal(&shown);
    let note = format!(
        "[App: the person confirmed {}: {status}. {result}]",
        shown.id
    );
    if conversation.busy {
        conversation.notes.push(note);
    } else {
        after.notes.push((
            conversation.id.clone(),
            conversation.person_id.clone(),
            note,
        ));
    }
}

/// The Station's answer to a confirmed Cable: refused, the proposal failed with its reason;
/// taken, it is done (its `cable_sent` event, sent first, says as what).
pub(super) fn answered(
    conversation: &mut Conversation,
    proposal_id: &str,
    refused: Option<String>,
    after: &mut After,
) {
    let confirming = conversation
        .proposals
        .iter()
        .any(|proposal| proposal.id == proposal_id && proposal.status == "confirming");
    if !confirming {
        return;
    }
    let outcome = match refused {
        Some(reason) => Err(format!("Not sent: {}", super::or_unknown(&reason))),
        None => Ok("Sent.".to_owned()),
    };
    finish(conversation, proposal_id, outcome, after);
}

impl Assistant {
    /// Whether the person of `conversation_id` holds `cable.send` and `cable.read` on
    /// `operation` now: neither once their sign-in has ended, or for an Operation that is not a
    /// valid identity.
    pub(super) async fn cable_permissions(
        &self,
        gateway: &Gateway,
        conversation_id: &str,
        operation: &str,
    ) -> (bool, bool) {
        let Some(token) = self
            .desk()
            .store
            .conversations
            .get(conversation_id)
            .map(|conversation| conversation.bearer.clone())
        else {
            return (false, false);
        };
        if !ai6::directorates::section_00::assistant::valid_identity(operation) {
            return (false, false);
        }
        let Ok(person) = resolve_signed_in(gateway, &token).await else {
            return (false, false);
        };
        let Ok(authorizer) = gateway.authorizer() else {
            return (false, false);
        };
        let Ok(tree) = crate::operation_tree(gateway).await else {
            return (false, false);
        };
        let operation = operation.to_owned();
        tokio::task::spawn_blocking(move || {
            let allowed = |action: &str| {
                authorizer
                    .authorize(crate::tree::operation_request(
                        person.clone(),
                        action,
                        &operation,
                        &tree,
                    ))
                    .is_ok_and(|decision| decision.allowed)
            };
            (allowed("cable.send"), allowed("cable.read"))
        })
        .await
        .unwrap_or((false, false))
    }

    /// Writes the audit records and gives Moneypenny the notes `after` collected.
    pub(super) async fn follow_up(&self, gateway: &Gateway, after: After) {
        if let Some(registry) = gateway.registry.clone()
            && !after.audits.is_empty()
        {
            let audits = after.audits;
            let written = tokio::task::spawn_blocking(move || {
                audits
                    .iter()
                    .try_for_each(|record| registry.record_audit(record))
            })
            .await;
            if !matches!(written, Ok(Ok(()))) {
                eprintln!("universal-exports: an audit record of Moneypenny's Cables was lost");
            }
        }
        for (conversation, hold) in after.discards {
            let held = hold.held_id.clone();
            self.discard_cable(&conversation, &held, hold);
        }
        for (conversation, person, note) in after.notes {
            let _ = self
                .queue(gateway, &conversation, &person, &note, None)
                .await;
        }
    }

    /// Runs a confirmed Cable proposal: checks the person still holds `cable.send`, audits
    /// the confirmation, then asks the Station that holds the Cable to send it.
    pub(super) async fn confirm_cable(
        &self,
        gateway: &Gateway,
        conversation_id: &str,
        person: &ai6::Person,
        proposal: &Proposal,
        hold: CableHold,
    ) {
        let resource = proposal.draft.scope.resource();
        let failure =
            if authorize_resource_action(gateway, person.clone(), resource.clone(), "cable.send")
                .await
                .is_err()
            {
                Some(format!(
                    "Refused: the person may not cable.send on {resource}, so nothing was sent."
                ))
            } else {
                let target = format!(
                    "{conversation_id} {} {} {}",
                    proposal.id, proposal.tool, proposal.draft.call.path
                );
                let operation = match &proposal.draft.scope {
                    Scope::Operation(operation) => operation.clone(),
                    Scope::Resource(_) => String::new(),
                };
                // Recorded before it is sent: a confirmation that cannot be audited is not.
                audit(
                    gateway,
                    person,
                    "moneypenny.confirmed",
                    operation,
                    None,
                    &target,
                )
                .await
                .err()
            };
        let mut after = After::default();
        {
            let mut desk = self.desk();
            let agent_id = self.config().agent_id.clone();
            let Some(conversation) = desk.store.owned(conversation_id, &person.id) else {
                return;
            };
            if let Some(reason) = failure {
                finish(conversation, &proposal.id, Err(reason), &mut after);
            } else {
                let control = Control::CableConfirm(proposal.id.clone());
                let mut job = control_job(conversation, &agent_id, &control, None);
                job.cable_confirm = Some(AssistantCableDecision {
                    id: hold.held_id,
                    digest: hold.digest,
                });
                // The Station refuses it once the answer timeout has passed, so a late one
                // sends nothing; the proposal fails half as long again after that.
                let timeout = self.config().gateway.answer_timeout.0.as_secs_f64();
                job.token_expires_at = now() + timeout;
                desk.cable_deadlines.insert(
                    job.job_id.clone(),
                    (
                        conversation_id.to_owned(),
                        proposal.id.clone(),
                        now() + timeout * 1.5,
                    ),
                );
                desk.controlling
                    .insert(job.job_id.clone(), (hold.station.clone(), control));
                desk.controls.push((hold.station, job));
            }
        }
        self.ready.notify_waiters();
        self.follow_up(gateway, after).await;
    }

    /// Gives up on confirmed Cables whose Station has not answered within one and a half answer
    /// timeouts: their jobs are withdrawn and the proposals fail. A Station refuses a
    /// confirmation past its `token_expires_at`, one answer timeout, in any case.
    pub(super) async fn expire_confirms(&self, gateway: &Gateway) {
        let now = now();
        let mut after = After::default();
        {
            let mut desk = self.desk();
            let late: Vec<String> = desk
                .cable_deadlines
                .iter()
                .filter(|(_, (_, _, until))| *until <= now)
                .map(|(job, _)| job.clone())
                .collect();
            for job in late {
                let Some((conversation, proposal, _)) = desk.cable_deadlines.remove(&job) else {
                    continue;
                };
                desk.controlling.remove(&job);
                desk.controls.retain(|(_, queued)| queued.job_id != job);
                if let Some(conversation) = desk.store.conversations.get_mut(&conversation) {
                    answered(
                        conversation,
                        &proposal,
                        Some("no Station sent it in time".to_owned()),
                        &mut after,
                    );
                }
            }
        }
        self.follow_up(gateway, after).await;
    }

    /// Asks the Station holding a cancelled Cable proposal's Cable to drop it.
    pub(super) fn discard_cable(&self, conversation_id: &str, proposal_id: &str, hold: CableHold) {
        {
            let mut desk = self.desk();
            let agent_id = self.config().agent_id.clone();
            let Some(conversation) = desk.store.conversations.get(conversation_id) else {
                return;
            };
            let control = Control::CableDiscard(proposal_id.to_owned());
            let mut job = control_job(conversation, &agent_id, &control, None);
            job.cable_discard = Some(AssistantCableDecision {
                id: hold.held_id,
                digest: hold.digest,
            });
            desk.controlling
                .insert(job.job_id.clone(), (hold.station.clone(), control));
            desk.controls.push((hold.station, job));
        }
        self.ready.notify_waiters();
    }
}
