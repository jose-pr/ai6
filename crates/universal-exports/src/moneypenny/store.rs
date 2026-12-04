//! Conversations with Moneypenny, kept per person in the gateway's memory.
//!
//! A conversation remembers what was said (for the app to show again when the person comes
//! back), which Station runs its harness and which Run that harness is, so a
//! later message resumes it. It holds the person's access token while the person uses it:
//! the tools run with it, so they can do no more than the person could, and stop when the
//! person's sign-in ends.
//!
//! What it holds is bounded; every entry also goes to the durable log ([`super::log`]), with
//! the turn that ran it, and a conversation the gateway no longer holds is rebuilt from there.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::time::{Duration, Instant};

use ai6::wire::assistant_events::{
    ConversationMeta, NavigationEntry, NoticeEntry, PageEntry, PermissionCard, PersonEntry,
    ProposalCard, ViewEntry,
};
pub(crate) use ai6::wire::assistant_events::{LinkStatus, PermissionMode, ReadCall, Runner};
use ai6::{AccountRef, AssistantJob, AssistantLogEvent, AssistantSharedBase, AssistantTurn};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use super::actions::{Evidence, Proposal};

/// Who said an entry, or what it records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    /// The person.
    Person,
    /// Moneypenny's text.
    Moneypenny,
    /// Tools Moneypenny called, by name.
    Tools,
    /// A failure the person should see.
    Error,
    /// A change Moneypenny proposed; `data` is the proposal, kept current.
    Proposal,
    /// A view Moneypenny showed; `data` is `{id, view}`.
    View,
    /// A page Moneypenny offered to open; `data` is `{id, route, label}`, the route in its
    /// JSON form. The person opens it; following it only reads.
    Navigation,
    /// A page Moneypenny published; `data` is its summary (`id`, `kind`, `title`, `bytes`,
    /// `expires_at`, `feeds`). The person opens it in a browser tab.
    Page,
    /// An own-agent tool permission request; `data` holds its id, title, kind, input and status.
    Permission,
    /// What happened to the conversation itself, such as an answer the person stopped.
    Notice,
}

/// One choice inside an own agent's `configOptions` select entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AgentOptionChoice {
    pub(crate) value: String,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
}

/// One select option exposed by an own agent (`configOptions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AgentConfigOption {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) category: Option<String>,
    #[serde(rename = "currentValue")]
    pub(crate) current_value: String,
    pub(crate) options: Vec<AgentOptionChoice>,
}

/// What model, effort, config options and modes a connected own agent announced.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct AgentOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) config_options: Vec<AgentConfigOption>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) mode_ids: Vec<String>,
    /// The mode the agent says it is in, which a stricter choice of the person's may not have
    /// reached when it offers no mode of that name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) current_mode: Option<String>,
}

/// One item of a conversation as the app shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub(crate) role: Role,
    pub(crate) text: String,
    /// Unix seconds.
    pub(crate) at: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) data: Option<EntryData>,
}

/// The data of a visible entry. The enclosing role is its wire tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum EntryData {
    Person(PersonEntry),
    Notice(NoticeEntry),
    Proposal(Box<ProposalCard>),
    Permission(PermissionCard),
    View(ViewEntry),
    Navigation(NavigationEntry),
    Page(PageEntry),
}

impl EntryData {
    pub(crate) fn id(&self) -> Option<&str> {
        match self {
            Self::Person(_) | Self::Notice(_) => None,
            Self::Proposal(card) => Some(&card.id),
            Self::Permission(card) => Some(&card.id),
            Self::View(card) => Some(&card.id),
            Self::Navigation(card) => Some(&card.id),
            Self::Page(card) => Some(&card.id),
        }
    }
}

impl Role {
    fn log_event(self, data: Option<&EntryData>) -> AssistantLogEvent {
        match data {
            Some(EntryData::Person(data)) => AssistantLogEvent::Person(Some(data.clone())),
            Some(EntryData::Notice(data)) => AssistantLogEvent::Notice(Some(data.clone())),
            Some(EntryData::Proposal(card)) => AssistantLogEvent::Proposal(Some(card.clone())),
            Some(EntryData::Permission(card)) => AssistantLogEvent::Permission(Some(card.clone())),
            Some(EntryData::View(card)) => AssistantLogEvent::View(Some(card.clone())),
            Some(EntryData::Navigation(card)) => AssistantLogEvent::Navigation(Some(card.clone())),
            Some(EntryData::Page(card)) => AssistantLogEvent::Page(Some(card.clone())),
            None => match self {
                Self::Person => AssistantLogEvent::Person(None),
                Self::Moneypenny => AssistantLogEvent::Moneypenny,
                Self::Tools => AssistantLogEvent::Tools,
                Self::Error => AssistantLogEvent::Error,
                Self::Notice => AssistantLogEvent::Notice(None),
                Self::Proposal => AssistantLogEvent::Proposal(None),
                Self::Permission => AssistantLogEvent::Permission(None),
                Self::View => AssistantLogEvent::View(None),
                Self::Navigation => AssistantLogEvent::Navigation(None),
                Self::Page => AssistantLogEvent::Page(None),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Usage {
    pub(crate) tokens: u64,
    pub(crate) cost_micro_usd: u64,
}

/// Messages the gateway sends to the conversation socket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Event {
    Ready {
        conversation: String,
        entries: Vec<Entry>,
        earlier: usize,
        busy: bool,
        runner: Runner,
        /// Whether the own agent is reachable; absent on a Pool conversation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<LinkStatus>,
        permission_mode: PermissionMode,
        agent_options: AgentOptions,
        usage: Usage,
        view_limits: super::views::ViewLimits,
    },
    Entry {
        entry: Box<Entry>,
    },
    Append {
        text: String,
    },
    Proposal {
        proposal: Box<ProposalCard>,
    },
    Permission {
        permission: PermissionCard,
    },
    Busy {
        busy: bool,
    },
    /// The own agent's link went down or came back.
    Link {
        link: LinkStatus,
    },
    PermissionMode {
        permission_mode: PermissionMode,
    },
    AgentOptions {
        agent_options: AgentOptions,
    },
    Reveal {
        proposal: String,
        secret: String,
    },
    Error {
        code: String,
        message: String,
    },
    Interrupt {
        stopping: bool,
    },
}

/// A message on its way to a Station.
#[derive(Debug, Clone)]
pub(crate) struct Pending {
    pub(crate) job: AssistantJob,
    /// The Station the job is queued for or was taken by.
    pub(crate) station: Option<String>,
    /// When a Station took it from its queue, Unix seconds.
    pub(crate) taken_at: Option<f64>,
    /// When it was queued for its Station, Unix seconds.
    pub(crate) queued_at: f64,
    /// Stations that refused it, and the last reason.
    pub(crate) refused_by: Vec<String>,
    pub(crate) reason: Option<String>,
}

pub(crate) struct Conversation {
    pub(crate) id: String,
    pub(crate) person_id: String,
    pub(crate) updated_at: f64,
    pub(crate) entries: VecDeque<Entry>,
    /// The Station that runs (or last ran) the harness.
    pub(crate) station: Option<String>,
    /// The Run of the harness, for a resume.
    pub(crate) run_id: Option<String>,
    /// The route that Run runs on, when the assistant Agent has routes.
    pub(crate) route: Option<ai6::RouteRef>,
    /// A message is being answered.
    pub(crate) busy: bool,
    /// Moneypenny wrote text since the person's last message.
    pub(crate) answered: bool,
    pub(crate) pending: Option<Pending>,
    /// The person's access token, as last presented; the tools run with it.
    pub(crate) bearer: String,
    pub(crate) events: broadcast::Sender<Event>,
    /// What Moneypenny is told with the next message (proposals confirmed or cancelled).
    pub(crate) notes: Vec<String>,
    pub(crate) proposals: Vec<Proposal>,
    /// A harness runs for the conversation on `station`, as far as the gateway knows.
    pub(crate) live: bool,
    /// When a Station last reported on the conversation, Unix seconds.
    pub(crate) heard_at: f64,
    /// The person stopped the answer and it has not ended yet.
    pub(crate) stopping: bool,
    /// The MCP token the conversation's harness was given, the Station it was given for, and
    /// when it expires; reused for later messages to that Station while it lasts.
    pub(crate) token: Option<(String, String, f64)>,
    /// The size of `entries`, as the app is sent them, in bytes.
    pub(crate) bytes: usize,
    /// The read tools called since the person's last message, oldest first, at most
    /// `[assistant.gateway] proposal_reads`: what a proposal made now is based on.
    pub(crate) turn_reads: Vec<ReadCall>,
    /// How the memory entries she was shown here were marked: each `memory:<id>` of one an exposed
    /// Run wrote. What she writes from this conversation carries them.
    pub(crate) memory_marks: Vec<String>,
    /// What the Station running the harness reported each shared change call was made from,
    /// oldest first, until the call takes it; at most `[assistant.limits] shared_bases`.
    pub(crate) shared_bases: VecDeque<AssistantSharedBase>,
    /// The Station that took a message the person then stopped, until it takes another: its
    /// harness is cut off from her Cables, and the only reports taken from it are the Cables
    /// it sent meanwhile, for the audit log.
    pub(crate) cut_off: Option<String>,
    /// Where each entry is kept for good; `None` without a Registry.
    pub(crate) log: Option<super::log::Sink>,
    /// Rows an own agent's conversation may log a minute, and the minute so far.
    pub(crate) log_cap: ai6::Limit,
    log_window: Option<(Instant, usize)>,
    /// The roster Agent that is Moneypenny.
    pub(crate) agent: Option<String>,
    /// The pool account and model the harness last reported running on.
    pub(crate) account: Option<AccountRef>,
    pub(crate) model: Option<String>,
    /// While a Station's report is applied: that Station, and the tokens it reported, which
    /// the first entry it adds carries.
    pub(crate) reporting: Option<(String, Option<u64>, Option<u64>)>,
    /// Tokens and millionths of a dollar the conversation's harnesses have reported in all.
    pub(crate) spent_tokens: u64,
    pub(crate) spent_micro_usd: u64,
    /// The commands the harness last announced.
    pub(crate) commands: Vec<ai6::AssistantCommand>,
    /// Where the conversation runs (`Pool` or `OwnAgent`).
    pub(crate) runner: Runner,
    /// Permission handling mode for `OwnAgent` runs.
    pub(crate) permission_mode: PermissionMode,
    /// Model, effort and config options announced by the own agent.
    pub(crate) agent_options: AgentOptions,
    /// Transcript summary carried forward from a predecessor conversation ("New conversation from this one").
    pub(crate) seed_recap: Option<String>,
    /// True until the opening prompt of the current own-agent ACP session includes guide/recap/memory context.
    pub(crate) session_needs_seed: bool,
}

/// How much one conversation keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Bounds {
    /// Entries kept, newest first.
    pub(crate) entries: usize,
    /// Bytes of entries kept, newest first.
    pub(crate) bytes: usize,
}

/// The size an entry adds to a conversation, as sent to the app.
pub(crate) fn entry_bytes(entry: &Entry) -> usize {
    serde_json::to_vec(entry).map_or(0, |bytes| bytes.len())
}

impl fmt::Debug for Conversation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Conversation")
            .field("id", &self.id)
            .field("person_id", &self.person_id)
            .field("entries", &self.entries.len())
            .field("station", &self.station)
            .field("busy", &self.busy)
            .field("bearer", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl Conversation {
    /// Keeps `marks` with those already on it, at most `kept` in all.
    pub(crate) fn note_memory_marks(&mut self, marks: Vec<String>, kept: ai6::Limit) {
        for mark in marks {
            if !self.memory_marks.contains(&mark) && kept.allows(self.memory_marks.len() + 1) {
                self.memory_marks.push(mark);
            }
        }
    }

    /// A new conversation whose open sockets may fall `buffer` events behind.
    pub(crate) fn new(
        id: String,
        person_id: String,
        bearer: String,
        now: f64,
        buffer: usize,
    ) -> Self {
        Self {
            id,
            person_id,
            updated_at: now,
            entries: VecDeque::new(),
            station: None,
            run_id: None,
            route: None,
            busy: false,
            answered: false,
            pending: None,
            bearer,
            events: broadcast::channel(buffer).0,
            notes: Vec::new(),
            proposals: Vec::new(),
            live: false,
            heard_at: now,
            stopping: false,
            token: None,
            bytes: 0,
            turn_reads: Vec::new(),
            memory_marks: Vec::new(),
            shared_bases: VecDeque::new(),
            cut_off: None,
            log: None,
            log_cap: ai6::Limit::UNBOUNDED,
            log_window: None,
            agent: None,
            account: None,
            model: None,
            reporting: None,
            spent_tokens: 0,
            spent_micro_usd: 0,
            commands: Vec::new(),
            runner: Runner::Pool,
            permission_mode: PermissionMode::Manual,
            agent_options: AgentOptions::default(),
            seed_recap: None,
            session_needs_seed: true,
        }
    }

    /// Takes what a Station's `report` says its harness runs on, and has the entries it adds
    /// carry that Station and its tokens until [`Conversation::reporting`] is cleared.
    pub(crate) fn hear_run(&mut self, report: &ai6::AssistantReport) {
        if let Some(run) = &report.run {
            if run.account.is_some() {
                self.account.clone_from(&run.account);
            }
            if run.model.is_some() {
                self.model.clone_from(&run.model);
            }
        }
        let tokens = report.run.as_ref().and_then(|run| run.tokens);
        let cost = report.run.as_ref().and_then(|run| run.cost_micro_usd);
        self.spent_tokens = self.spent_tokens.saturating_add(tokens.unwrap_or(0));
        self.spent_micro_usd = self.spent_micro_usd.saturating_add(cost.unwrap_or(0));
        self.reporting = Some((report.station_id.clone(), tokens, cost));
    }

    /// The turn the harness is on, as far as the gateway knows: the Station reporting now or
    /// the one running it, its Run, route, account and model.
    fn turn(&mut self) -> AssistantTurn {
        let (station, tokens, cost) = match &mut self.reporting {
            Some((station, tokens, cost)) => (Some(station.clone()), tokens.take(), cost.take()),
            None => (
                match &self.runner {
                    Runner::Pool => self.station.clone(),
                    Runner::OwnAgent { link_id } => Some(format!("link:{link_id}")),
                },
                None,
                None,
            ),
        };
        let mut turn = AssistantTurn::default();
        turn.station = station;
        turn.run.clone_from(&self.run_id);
        turn.agent.clone_from(&self.agent);
        turn.route.clone_from(&self.route);
        turn.account.clone_from(&self.account);
        turn.model.clone_from(&self.model);
        turn.tokens = tokens;
        turn.cost_micro_usd = cost;
        turn
    }

    /// Keeps a `kind` entry in the durable log, with the turn when `harness` (it came from her
    /// harness or her tools). The person's access token and the tool token are taken out of it
    /// first, wherever they appear.
    pub(crate) fn record(&mut self, event: AssistantLogEvent, text: &str, harness: bool) {
        // Only what the agent caused counts against the cap.
        if self.log.is_none() || (harness && !self.log_row_allowed()) {
            return;
        }
        let turn = harness.then(|| self.turn());
        let secrets = self.secrets();
        let mut entry = ai6::AssistantLogEntry::new(
            self.id.as_str(),
            self.person_id.as_str(),
            event.for_log(&|text| super::log::redact(text, &secrets)),
            super::log::redact(text, &secrets),
            self.updated_at.max(super::now()),
        );
        if let Some(turn) = turn {
            entry = entry.with_turn(turn);
        }
        if let Some(log) = &self.log {
            log.send(entry);
        }
    }

    /// Keeps the runner, permission mode and recap for the next gateway.
    pub(crate) fn record_meta(&mut self) {
        self.record(
            AssistantLogEvent::Meta(Some(ConversationMeta {
                runner: self.runner.clone(),
                permission_mode: self.permission_mode,
                seed_recap: self.seed_recap.clone(),
            })),
            "",
            false,
        );
    }

    /// The person's access token and the tool token, which no entry may carry.
    pub(crate) fn secrets(&self) -> Vec<String> {
        [
            Some(self.bearer.clone()),
            self.token.as_ref().map(|token| token.0.clone()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Whether another row the agent caused may be logged now: an own agent's conversation
    /// writes at most `[assistant.own_agent] log_rows_per_minute` of them a minute, however much
    /// it says.
    fn log_row_allowed(&mut self) -> bool {
        if !matches!(self.runner, Runner::OwnAgent { .. }) {
            return true;
        }
        let (since, rows) = self.log_window.get_or_insert_with(|| (Instant::now(), 0));
        if since.elapsed() >= Duration::from_secs(60) {
            *since = Instant::now();
            *rows = 0;
        }
        *rows += 1;
        self.log_cap.allows(*rows)
    }

    /// Remembers that read tool `tool` was called with these identifier arguments, until the
    /// person's next message.
    pub(crate) fn note_read(
        &mut self,
        tool: &str,
        ids: BTreeMap<String, String>,
        gateway: &ai6::AssistantGatewayLimits,
    ) {
        if gateway.proposal_reads.allows(self.turn_reads.len() + 1) {
            self.turn_reads.push(ReadCall {
                tool: tool.to_owned(),
                ids,
            });
        }
    }

    /// What a proposal made now rests on: the reads of this turn.
    pub(crate) fn evidence(&self) -> Evidence {
        Evidence {
            read: self.turn_reads.clone(),
        }
    }

    /// Keeps the shared bases a Station reported, dropping the oldest past `most` and any
    /// [`AssistantSharedBase::validate`] refuses.
    pub(crate) fn keep_shared_bases(&mut self, reported: &[AssistantSharedBase], most: ai6::Limit) {
        for base in reported.iter().take(most.or_max()) {
            if base.validate().is_ok() {
                while !most.allows(self.shared_bases.len() + 1)
                    && self.shared_bases.pop_front().is_some()
                {}
                self.shared_bases.push_back(base.clone());
            }
        }
    }

    /// Takes the base reported for the call that changes `path` of `group`'s repository to
    /// the text whose hex SHA-256 is `content`.
    pub(crate) fn take_shared_base(
        &mut self,
        group: &str,
        path: &str,
        content: &str,
    ) -> Option<AssistantSharedBase> {
        let index = self
            .shared_bases
            .iter()
            .position(|base| base.group == group && base.path == path && base.content == content)?;
        self.shared_bases.remove(index)
    }

    /// Adds an entry, keeping the newest that fit `bounds`, and tells the app.
    pub(crate) fn push(&mut self, entry: Entry, bounds: Bounds) {
        self.updated_at = entry.at;
        if self.log.is_some() {
            // The person's own words, and what the gateway says of itself, ran on no turn.
            let harness = self.reporting.is_some()
                || !matches!(entry.role, Role::Person | Role::Error | Role::Notice);
            self.record(
                entry.role.log_event(entry.data.as_ref()),
                &entry.text,
                harness,
            );
        }
        let _ = self.events.send(Event::Entry {
            entry: Box::new(entry.clone()),
        });
        self.bytes += entry_bytes(&entry);
        self.entries.push_back(entry);
        while self.entries.len() > bounds.entries
            || (self.bytes > bounds.bytes && self.entries.len() > 1)
        {
            if let Some(dropped) = self.entries.pop_front() {
                self.bytes = self.bytes.saturating_sub(entry_bytes(&dropped));
            }
        }
    }

    /// Adds `more` to the end of her last entry when that is her own words and nothing else
    /// came after it: the pieces one answer arrives in are one entry. Returns whether it did.
    pub(crate) fn extend_last(&mut self, more: &str) -> bool {
        let Some(last) = self.entries.back_mut() else {
            return false;
        };
        if last.role != Role::Moneypenny || last.data.is_some() {
            return false;
        }
        let before = entry_bytes(last);
        last.text.push_str(more);
        let after = entry_bytes(last);
        self.bytes = self.bytes.saturating_sub(before) + after;
        true
    }

    /// [`Self::extend_last`] for a live answer: the piece is also kept in the durable log and
    /// the app is told.
    pub(crate) fn append_to_last(&mut self, more: &str) -> bool {
        if !self.extend_last(more) {
            return false;
        }
        self.record(AssistantLogEvent::Moneypenny, more, true);
        let _ = self.events.send(Event::Append {
            text: more.to_owned(),
        });
        true
    }

    fn update_card(&mut self, role: Role, shown: EntryData) {
        if let Some(entry) = self.entries.iter_mut().rev().find(|entry| {
            entry.role == role
                && entry
                    .data
                    .as_ref()
                    .is_some_and(|data| data.id() == shown.id())
        }) {
            let before = entry_bytes(entry);
            entry.data = Some(shown);
            self.bytes = (self.bytes + entry_bytes(entry)).saturating_sub(before);
        }
    }

    /// Shows a proposal's new status in its entry and tells the app.
    pub(crate) fn show_proposal(&mut self, proposal: &Proposal) {
        let shown = proposal.shown();
        self.update_card(Role::Proposal, EntryData::Proposal(Box::new(shown.clone())));
        self.record(
            AssistantLogEvent::ProposalStatus(Some(Box::new(shown.clone()))),
            "",
            false,
        );
        let _ = self.events.send(Event::Proposal {
            proposal: Box::new(shown),
        });
    }

    /// Shows an own-agent permission card's updated status in its entry and tells the app.
    pub(crate) fn show_permission(&mut self, card: PermissionCard) {
        self.update_card(Role::Permission, EntryData::Permission(card.clone()));
        self.record(
            AssistantLogEvent::PermissionStatus(Some(card.clone())),
            "",
            false,
        );
        let _ = self.events.send(Event::Permission { permission: card });
    }

    /// Records whether a message is being answered and tells the app.
    pub(crate) fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        if !busy {
            self.stopping = false;
        }
        let _ = self.events.send(Event::Busy { busy });
    }

    /// Whether the tool token with this digest still serves past its time: it is the one the
    /// conversation holds, and its answer runs with the Station heard from within `deadline`
    /// seconds. A turn may outlast its token, and `answer_deadline` bounds only its silence.
    /// Own-agent link tokens never outlast their link or expiration.
    pub(crate) fn outlasts_its_token(&self, token_digest: &str, now: f64, deadline: f64) -> bool {
        if matches!(self.runner, Runner::OwnAgent { .. }) {
            return false;
        }
        self.busy
            && !self.stopping
            && now - self.heard_at <= deadline
            && self
                .token
                .as_ref()
                .is_some_and(|(token, _, _)| super::digest(token) == token_digest)
    }
}

/// Every conversation, bounded per person, in total and by age.
#[derive(Debug, Default)]
pub(crate) struct Store {
    pub(crate) conversations: HashMap<String, Conversation>,
}

impl Store {
    /// Drops conversations untouched for `max_age` seconds, then the oldest of `person`'s past
    /// `per_person - 1` and the oldest of all past `total - 1`, so one more fits.
    pub(crate) fn make_room(
        &mut self,
        person: &str,
        now: f64,
        max_age: f64,
        per_person: usize,
        total: usize,
    ) {
        self.conversations
            .retain(|_, conversation| now - conversation.updated_at <= max_age);
        let oldest = |conversations: &HashMap<String, Conversation>, person: Option<&str>| {
            conversations
                .values()
                .filter(|conversation| person.is_none_or(|p| conversation.person_id == p))
                .filter(|conversation| !conversation.busy)
                .min_by(|a, b| a.updated_at.total_cmp(&b.updated_at))
                .map(|conversation| conversation.id.clone())
        };
        while self
            .conversations
            .values()
            .filter(|conversation| conversation.person_id == person)
            .count()
            >= per_person
        {
            let Some(id) = oldest(&self.conversations, Some(person)) else {
                break;
            };
            self.conversations.remove(&id);
        }
        while self.conversations.len() >= total {
            let Some(id) = oldest(&self.conversations, None) else {
                break;
            };
            self.conversations.remove(&id);
        }
    }

    /// Keeps `person`'s conversations within `budget` bytes in all: their oldest views give
    /// way first (the entry stays, saying it was removed), then their oldest entries.
    pub(crate) fn trim_person(&mut self, person: &str, budget: usize) {
        let total = |store: &Self| -> usize {
            store
                .conversations
                .values()
                .filter(|conversation| conversation.person_id == person)
                .map(|conversation| conversation.bytes)
                .sum()
        };
        while total(self) > budget {
            let oldest_view = self
                .conversations
                .values()
                .filter(|conversation| conversation.person_id == person)
                .flat_map(|conversation| {
                    conversation
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(_, entry)| entry.role == Role::View && entry.data.is_some())
                        .map(|(index, entry)| (entry.at, conversation.id.clone(), index))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, id, index)) = oldest_view
                && let Some(conversation) = self.conversations.get_mut(&id)
                && let Some(entry) = conversation.entries.get_mut(index)
            {
                let before = entry_bytes(entry);
                entry.data = None;
                entry.text = "(an older view was removed to save space)".to_owned();
                conversation.bytes =
                    (conversation.bytes + entry_bytes(entry)).saturating_sub(before);
                continue;
            }
            let oldest = self
                .conversations
                .values_mut()
                .filter(|conversation| {
                    conversation.person_id == person && !conversation.entries.is_empty()
                })
                .min_by(|a, b| a.updated_at.total_cmp(&b.updated_at));
            let Some(conversation) = oldest else {
                return;
            };
            if let Some(dropped) = conversation.entries.pop_front() {
                conversation.bytes = conversation.bytes.saturating_sub(entry_bytes(&dropped));
            }
        }
    }

    /// The conversation `id` when it is `person`'s.
    pub(crate) fn owned(&mut self, id: &str, person: &str) -> Option<&mut Conversation> {
        self.conversations
            .get_mut(id)
            .filter(|conversation| conversation.person_id == person)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with(conversations: &[(&str, &str, f64)]) -> Store {
        let mut store = Store::default();
        for (id, person, at) in conversations {
            store.conversations.insert(
                (*id).to_owned(),
                Conversation::new((*id).to_owned(), (*person).to_owned(), "t".into(), *at, 256),
            );
        }
        store
    }

    #[test]
    fn room_is_made_by_age_then_per_person_then_in_total() {
        let mut store = store_with(&[
            ("old", "a", 1.0),
            ("a1", "a", 100.0),
            ("a2", "a", 200.0),
            ("b1", "b", 150.0),
        ]);
        store.make_room("a", 300.0, 250.0, 2, 10);
        let mut kept: Vec<_> = store.conversations.keys().cloned().collect();
        kept.sort();
        assert_eq!(kept, ["a2", "b1"], "too old, then the oldest of a's");
        store.make_room("c", 300.0, 250.0, 2, 2);
        let mut kept: Vec<_> = store.conversations.keys().cloned().collect();
        kept.sort();
        assert_eq!(kept, ["a2"], "the oldest of all");
        assert!(store.owned("a2", "b").is_none(), "another person's");
        assert!(store.owned("a2", "a").is_some());
    }

    #[test]
    fn entries_are_bounded_and_the_bearer_is_never_printed() {
        let mut conversation = Conversation::new("c".into(), "p".into(), "secret".into(), 1.0, 256);
        for at in 0..5 {
            conversation.push(
                Entry {
                    role: Role::Person,
                    text: at.to_string(),
                    at: f64::from(at),
                    data: None,
                },
                Bounds {
                    entries: 3,
                    bytes: usize::MAX,
                },
            );
        }
        let texts: Vec<_> = conversation
            .entries
            .iter()
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(texts, ["2", "3", "4"]);
        assert!(!format!("{conversation:?}").contains("secret"));
    }

    fn view(at: f64, size: usize) -> Entry {
        Entry {
            role: Role::View,
            text: String::new(),
            at,
            data: Some(EntryData::View(ViewEntry {
                id: format!("view-{at}"),
                view: ai6::wire::OpaqueJson::capture(serde_json::json!({"text": "x".repeat(size)}))
                    .expect("a view is JSON"),
                marks: Vec::new(),
            })),
        }
    }

    #[test]
    fn bytes_are_bounded_per_conversation_and_per_person_views_first() {
        let unbounded = Bounds {
            entries: usize::MAX,
            bytes: usize::MAX,
        };
        let mut conversation = Conversation::new("c".into(), "p".into(), "t".into(), 1.0, 256);
        for at in 0..4 {
            conversation.push(
                view(f64::from(at), 1_000),
                Bounds {
                    entries: usize::MAX,
                    bytes: 2_500,
                },
            );
        }
        assert_eq!(conversation.entries.len(), 2, "the oldest views went");
        assert!(conversation.bytes <= 2_500);

        let mut store = Store::default();
        for (id, first) in [("a", 0.0), ("b", 10.0)] {
            let mut conversation = Conversation::new(id.into(), "p".into(), "t".into(), first, 256);
            conversation.push(view(first, 1_000), unbounded);
            conversation.push(
                Entry {
                    role: Role::Person,
                    text: "hello".into(),
                    at: first + 1.0,
                    data: None,
                },
                unbounded,
            );
            store.conversations.insert(id.into(), conversation);
        }
        store.trim_person("p", 1_500);
        let a = &store.conversations["a"];
        assert!(
            a.entries[0].data.is_none(),
            "the oldest view of all went first"
        );
        assert!(a.entries[0].text.contains("removed"));
        assert!(store.conversations["b"].entries[0].data.is_some());
        let total: usize = store.conversations.values().map(|c| c.bytes).sum();
        assert!(total <= 1_500, "{total}");
    }
}

#[cfg(test)]
#[test]
fn version_one_conversation_entries_are_replayed_as_sent() {
    let fixture = r#"[{"id":"row-1","conversation":"c-1","person":"eve","at":1.0,"kind":"person","text":"Hello"},{"id":"row-2","conversation":"c-1","person":"eve","at":2.0,"kind":"moneypenny","text":"Hi"},{"id":"row-3","conversation":"c-1","person":"eve","at":3.0,"kind":"moneypenny","text":" there"},{"id":"row-4","conversation":"c-1","person":"eve","at":4.0,"kind":"view","text":"Results","data":{"id":"view-1","view":{"version":1,"title":"Results","blocks":[{"kind":"text","markdown":"A result"}]}}}]"#;
    let rows: Vec<ai6::AssistantLogEntry> = serde_json::from_str(fixture).unwrap();
    assert_eq!(serde_json::to_string(&rows).unwrap(), fixture);
    let conversation = super::log::rebuild(
        &rows,
        "",
        Bounds {
            entries: 8,
            bytes: 16_384,
        },
        8,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_string(&conversation.entries).unwrap(),
        r#"[{"role":"person","text":"Hello","at":1.0},{"role":"moneypenny","text":"Hi there","at":2.0},{"role":"view","text":"Results","at":4.0,"data":{"id":"view-1","view":{"version":1,"title":"Results","blocks":[{"kind":"text","markdown":"A result"}]}}}]"#
    );
}

#[cfg(test)]
#[test]
fn version_one_conversation_stream_frames_keep_their_bytes() {
    for fixture in [
        r#"{"type":"entry","entry":{"role":"view","text":"Results","at":1.0,"data":{"id":"v-1","view":{"version":1,"title":"Results","blocks":[{"kind":"table","columns":["Name","Number"],"rows":[["A",9007199254740993],["B",null]]}]}}}}"#,
        r#"{"type":"append","text":" more"}"#,
        r#"{"type":"permission","permission":{"id":"p-1","title":"Read","kind":"read","input":null,"status":"allowed","allow_label":"Allow once","refuse_label":"Refuse"}}"#,
        r#"{"type":"busy","busy":false}"#,
    ] {
        let event: Event = serde_json::from_str(fixture).unwrap();
        assert_eq!(serde_json::to_string(&event).unwrap(), fixture);
    }
}
