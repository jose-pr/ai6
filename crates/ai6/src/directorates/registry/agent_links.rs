//! Links to a person's own agent: which relay key is whose.
//!
//! A person proves a relay is theirs with a one-time code, once; the relay's public key id is
//! then the credential, and the record here says whose key it is. Nothing reversible is kept:
//! no code, no secret and no key material, only the key's public id and, until it is used, the
//! SHA-256 of a code. A revoked link stays as a record, so the person can see what was closed,
//! until it is older than `[registry.limits.agent_links] revoked_keep`. A new link is pending
//! until its person confirms it. Files: `agent-links/ID.json`, `agent-link-codes/DIGEST.json`.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::limits::AgentLinkLimits;
use super::store::{FileRegistry, invalid_data, validate_registry_key};
use crate::bounds::Limit;

/// A link between a person and their own agent's relay, as the Registry keeps it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentLinkRecord {
    /// The link's ID.
    pub link_id: String,
    /// The ID of the person the link acts for.
    pub person_id: String,
    /// What the person called the relay.
    pub label: String,
    /// The relay's public key id, `sha256:HEX`.
    pub peer_id: String,
    /// When the code bound the relay, as Unix seconds.
    pub created_at: f64,
    /// When the person confirmed the link, as Unix seconds; `None` while it is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_at: Option<f64>,
    /// When the relay last connected, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<f64>,
    /// When the person revoked the link, as Unix seconds; `None` while it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<f64>,
}

impl AgentLinkRecord {
    /// A link `link_id` binding `peer_id` to `person_id`, labelled `label`, made at `created_at`
    /// and pending.
    pub fn new(
        link_id: impl Into<String>,
        person_id: impl Into<String>,
        label: impl Into<String>,
        peer_id: impl Into<String>,
        created_at: f64,
    ) -> Self {
        Self {
            link_id: link_id.into(),
            person_id: person_id.into(),
            label: label.into(),
            peer_id: peer_id.into(),
            created_at,
            confirmed_at: None,
            last_seen: None,
            revoked_at: None,
        }
    }

    /// Whether the person has revoked the link.
    pub fn revoked(&self) -> bool {
        self.revoked_at.is_some()
    }

    /// Whether the person has yet to confirm the link. A pending link may connect and is given
    /// no tools.
    pub fn pending(&self) -> bool {
        self.confirmed_at.is_none()
    }

    /// Whether the link may be given tools: the person confirmed it and has not revoked it. A
    /// pending link connects and is given none; the conversation reads this and nothing else.
    pub fn may_use_tools(&self) -> bool {
        !self.pending() && !self.revoked()
    }

    /// Whether the link was never confirmed and has waited longer than `ttl` at `now`: it no
    /// longer counts, and the next bind removes it.
    pub fn lapsed(&self, now: f64, ttl: crate::bounds::TimeLimit) -> bool {
        self.pending() && !self.revoked() && !ttl.allows_secs(now - self.created_at)
    }

    /// Checks the record's bounds.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an ID that is not a Registry key, an empty or oversized text, or a
    /// time that is not finite and positive.
    pub fn validate(&self, limits: &AgentLinkLimits) -> io::Result<()> {
        validate_registry_key(&self.link_id)?;
        let bounded = |text: &str| {
            !text.trim().is_empty()
                && limits.text_bytes.allows(text.len())
                && !text.contains(char::is_control)
        };
        let time = |at: f64| at.is_finite() && at > 0.0;
        if !bounded(&self.person_id)
            || !bounded(&self.label)
            || !bounded(&self.peer_id)
            || !time(self.created_at)
            || !self.confirmed_at.is_none_or(time)
            || !self.last_seen.is_none_or(time)
            || !self.revoked_at.is_none_or(time)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an agent link needs a person, a label and a peer ID, each in bounds",
            ));
        }
        Ok(())
    }
}

/// How an attempt to bind a relay ended.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentLinkBind {
    /// The link was stored.
    Bound,
    /// The person already holds as many links as they may; nothing was stored.
    PersonFull,
    /// A link that stands already binds this peer; nothing was stored.
    PeerTaken,
}

/// How an attempt to bind a relay by a code ended.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum CodeBind {
    /// The code was spent and the link stored.
    Bound(AgentLinkRecord),
    /// No such code. Nothing changed.
    UnknownCode,
    /// The code had lapsed; it is spent.
    ExpiredCode,
    /// The code's person already holds as many links as they may; the code is spent.
    PersonFull(String),
    /// A link that stands already binds this key; the code is spent.
    PeerTaken(String),
}

/// One stored link row as a bind sees it: readable, or not, with the columns that name it.
pub(super) enum Stored {
    Link(AgentLinkRecord),
    /// Only the SQL Registry has the columns that name a row it cannot read.
    #[cfg_attr(not(any(feature = "sqlite", feature = "postgres")), allow(dead_code))]
    Unreadable {
        person: String,
        peer: String,
    },
}

impl Stored {
    fn standing(&self) -> bool {
        match self {
            Self::Link(link) => !link.revoked(),
            Self::Unreadable { .. } => true,
        }
    }

    fn person(&self) -> &str {
        match self {
            Self::Link(link) => &link.person_id,
            Self::Unreadable { person, .. } => person,
        }
    }

    fn peer(&self) -> &str {
        match self {
            Self::Link(link) => &link.peer_id,
            Self::Unreadable { peer, .. } => peer,
        }
    }
}

/// Decides a bind against the links already stored: any link that stands binding the same key,
/// and the person's standing links, an unreadable row counting as standing. Both backends call
/// it inside their own lock or transaction.
///
/// # Errors
///
/// `InvalidData` past `links`, which counts the links that stand and no revoked one.
pub(super) fn decide_bind(
    stored: &[Stored],
    link: &AgentLinkRecord,
    per_person: Limit,
    links: Limit,
) -> io::Result<AgentLinkBind> {
    let standing: Vec<&Stored> = stored.iter().filter(|row| row.standing()).collect();
    if standing.iter().any(|row| row.peer() == link.peer_id) {
        return Ok(AgentLinkBind::PeerTaken);
    }
    let person = standing
        .iter()
        .filter(|row| row.person() == link.person_id)
        .count();
    if !per_person.allows(person + 1) {
        return Ok(AgentLinkBind::PersonFull);
    }
    if !links.allows(standing.len() + 1) {
        return Err(invalid_data("too many agent links"));
    }
    Ok(AgentLinkBind::Bound)
}

/// The links of `stored` to remove at `now`: revoked ones older than `keep`, and pending ones that
/// waited longer than `pending_ttl`.
pub(super) fn past_keeping(
    stored: &[Stored],
    now: f64,
    keep: crate::bounds::TimeLimit,
    pending_ttl: crate::bounds::TimeLimit,
) -> Vec<String> {
    stored
        .iter()
        .filter_map(|row| match row {
            Stored::Link(link) => (link
                .revoked_at
                .is_some_and(|at| !keep.allows_secs(now - at))
                || link.lapsed(now, pending_ttl))
            .then(|| link.link_id.clone()),
            Stored::Unreadable { .. } => None,
        })
        .collect()
}

/// The link a peer ID names among `stored`: the one that stands, else the latest revoked.
pub(super) fn for_peer(stored: Vec<AgentLinkRecord>, peer_id: &str) -> Option<AgentLinkRecord> {
    stored
        .into_iter()
        .filter(|link| link.peer_id == peer_id)
        .max_by(|left, right| {
            (!left.revoked())
                .cmp(&!right.revoked())
                .then(left.created_at.total_cmp(&right.created_at))
        })
}

/// Whether a use at `at` is worth writing: the last one was more than `within` seconds ago.
pub(super) fn touches(link: &AgentLinkRecord, at: f64, within: f64) -> bool {
    link.last_seen.is_none_or(|last| at - last > within)
}

/// A code waiting to be used: whose it is and when it lapses. Its key is the SHA-256 of the code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredCode {
    pub(super) person_id: String,
    pub(super) expires_at: f64,
}

/// Links to people's own agents.
pub trait AgentLinkStore {
    /// Stores `link` as a new link, unless `link.person_id` already holds `per_person` links that
    /// stand or a link that stands already binds `link.peer_id`; a row that cannot be read counts
    /// as standing. The check and the write are one step, so two relays binding together cannot
    /// pass the bound between them. Revoked links older than `revoked_keep` are removed.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a record out of bounds ([`AgentLinkRecord::validate`]); `InvalidData`
    /// past `[registry.limits.agent_links] links` standing links; I/O errors otherwise.
    fn bind_agent_link(
        &self,
        link: &AgentLinkRecord,
        per_person: Limit,
    ) -> io::Result<AgentLinkBind>;

    /// Keeps the code whose SHA-256 is `digest` for `person_id` until `expires_at`, replacing the
    /// person's earlier code and dropping every code that lapsed before `now`. Gateways that
    /// share a Registry share its codes.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a digest that is not a Registry key or an empty person; I/O errors
    /// otherwise.
    fn put_agent_link_code(
        &self,
        digest: &str,
        person_id: &str,
        expires_at: f64,
        now: f64,
    ) -> io::Result<()>;

    /// The person the code `digest` was made for, when it stands at `now`; the code is not spent.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a digest that is not a Registry key; I/O errors otherwise.
    fn agent_link_code_person(&self, digest: &str, now: f64) -> io::Result<Option<String>>;

    /// Spends the code `digest` without binding anything.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a digest that is not a Registry key; I/O errors otherwise.
    fn remove_agent_link_code(&self, digest: &str) -> io::Result<()>;

    /// Spends the code `digest` and stores a new link of the code's person for `peer_id`, in one
    /// write: the code is gone in every outcome, and a link exists only when it was good. The
    /// bounds are those of [`bind_agent_link`](Self::bind_agent_link).
    ///
    /// # Errors
    ///
    /// As `bind_agent_link`.
    fn bind_agent_link_by_code(
        &self,
        digest: &str,
        link_id: &str,
        label: &str,
        peer_id: &str,
        now: f64,
        per_person: Limit,
    ) -> io::Result<CodeBind>;

    /// The link `link_id`, or `None` when there is none.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an ID that is not a Registry key; I/O errors otherwise.
    fn agent_link(&self, link_id: &str) -> io::Result<Option<AgentLinkRecord>>;

    /// Every link, or those of person `person`, oldest first, revoked ones included.
    /// Unreadable records are skipped.
    ///
    /// # Errors
    ///
    /// I/O errors.
    fn agent_links(&self, person: Option<&str>) -> io::Result<Vec<AgentLinkRecord>>;

    /// The link of the relay key `peer_id`: the one that stands, else the latest revoked, else
    /// `None`.
    ///
    /// # Errors
    ///
    /// I/O errors.
    fn agent_link_for_peer(&self, peer_id: &str) -> io::Result<Option<AgentLinkRecord>>;

    /// Revokes the link `link_id` at `at` and returns it, or `None` when there is none. A link
    /// already revoked keeps its first time.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an ID that is not a Registry key; I/O errors otherwise.
    fn revoke_agent_link(&self, link_id: &str, at: f64) -> io::Result<Option<AgentLinkRecord>>;

    /// Confirms the link `link_id` at `at` and returns it, or `None` when there is none. A link
    /// already confirmed keeps its first time; a revoked one is not confirmed.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an ID that is not a Registry key; I/O errors otherwise.
    fn confirm_agent_link(&self, link_id: &str, at: f64) -> io::Result<Option<AgentLinkRecord>>;

    /// Records that the relay of link `link_id` connected at `at`, unless its last time is at
    /// most `within` seconds before; true when it wrote. A link with no record is not an error.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for an ID that is not a Registry key; I/O errors otherwise.
    fn touch_agent_link(&self, link_id: &str, at: f64, within: f64) -> io::Result<bool>;
}

impl FileRegistry {
    fn agent_links_root(&self) -> PathBuf {
        self.root.join("agent-links")
    }

    fn agent_link_path(&self, link_id: &str) -> PathBuf {
        self.agent_links_root().join(format!("{link_id}.json"))
    }

    fn agent_link_codes_root(&self) -> PathBuf {
        self.root.join("agent-link-codes")
    }

    fn agent_link_code_path(&self, digest: &str) -> PathBuf {
        self.agent_link_codes_root().join(format!("{digest}.json"))
    }

    fn read_agent_link(&self, link_id: &str) -> io::Result<Option<AgentLinkRecord>> {
        match fs::read(self.agent_link_path(link_id)) {
            Ok(bytes) => parse_agent_link(&bytes, &self.current_limits().agent_links).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Every stored link, and how many files could not be read.
    fn scan_agent_links(&self) -> io::Result<(Vec<AgentLinkRecord>, usize)> {
        let entries = match fs::read_dir(self.agent_links_root()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((Vec::new(), 0));
            }
            Err(error) => return Err(error),
        };
        let (mut links, mut unreadable) = (Vec::new(), 0);
        for entry in entries {
            let path = entry?.path();
            match fs::read(&path)
                .ok()
                .and_then(|bytes| parse_agent_link(&bytes, &self.current_limits().agent_links).ok())
            {
                Some(link)
                    if path.file_stem().and_then(|stem| stem.to_str())
                        == Some(link.link_id.as_str()) =>
                {
                    links.push(link);
                }
                _ => unreadable += 1,
            }
        }
        Ok((links, unreadable))
    }

    fn all_agent_links(&self) -> io::Result<Vec<AgentLinkRecord>> {
        self.scan_agent_links().map(|(links, _)| links)
    }

    fn write_agent_link(&self, link: &AgentLinkRecord) -> io::Result<()> {
        let bytes = agent_link_bytes(link, &self.current_limits().agent_links)?;
        self.write_atomic(&self.agent_link_path(&link.link_id), &bytes)
    }

    /// Binds `link` under the Registry lock the caller holds, after pruning.
    fn bind_agent_link_locked(
        &self,
        link: &AgentLinkRecord,
        per_person: Limit,
    ) -> io::Result<AgentLinkBind> {
        let limits = self.current_limits();
        let (links, unreadable) = self.scan_agent_links()?;
        if unreadable > 0 {
            // Whose a row is cannot be told, so nothing is bound beside it.
            return Err(invalid_data("an agent link record cannot be read"));
        }
        let mut stored: Vec<Stored> = links.into_iter().map(Stored::Link).collect();
        if stored.iter().any(|row| match row {
            Stored::Link(other) => other.link_id == link.link_id,
            Stored::Unreadable { .. } => false,
        }) {
            return Err(invalid_data("an agent link with that ID exists"));
        }
        for gone in past_keeping(
            &stored,
            link.created_at,
            limits.agent_links.revoked_keep,
            limits.agent_links.pending_ttl,
        ) {
            match fs::remove_file(self.agent_link_path(&gone)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            stored.retain(|row| !matches!(row, Stored::Link(other) if other.link_id == gone));
        }
        let decided = decide_bind(&stored, link, per_person, limits.agent_links.links)?;
        if decided == AgentLinkBind::Bound {
            self.write_agent_link(link)?;
        }
        Ok(decided)
    }

    fn read_agent_link_code(&self, digest: &str) -> io::Result<Option<StoredCode>> {
        match fs::read(self.agent_link_code_path(digest)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| invalid_data(format!("invalid agent link code: {error}"))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl AgentLinkStore for FileRegistry {
    fn bind_agent_link(
        &self,
        link: &AgentLinkRecord,
        per_person: Limit,
    ) -> io::Result<AgentLinkBind> {
        let limits = self.current_limits();
        link.validate(&limits.agent_links)?;
        agent_link_bytes(link, &limits.agent_links)?;
        let _lock = self.lock()?;
        self.bind_agent_link_locked(link, per_person)
    }

    fn put_agent_link_code(
        &self,
        digest: &str,
        person_id: &str,
        expires_at: f64,
        now: f64,
    ) -> io::Result<()> {
        validate_registry_key(digest)?;
        if person_id.trim().is_empty() || !expires_at.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an agent link code needs a person and a time",
            ));
        }
        let _lock = self.lock()?;
        if let Ok(entries) = fs::read_dir(self.agent_link_codes_root()) {
            for entry in entries {
                let path = entry?.path();
                let held: Option<StoredCode> = fs::read(&path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok());
                if held.is_none_or(|held| held.expires_at <= now || held.person_id == person_id) {
                    fs::remove_file(&path)?;
                }
            }
        }
        let bytes = serde_json::to_vec(&StoredCode {
            person_id: person_id.to_owned(),
            expires_at,
        })
        .map_err(io::Error::other)?;
        self.write_atomic(&self.agent_link_code_path(digest), &bytes)
    }

    fn agent_link_code_person(&self, digest: &str, now: f64) -> io::Result<Option<String>> {
        validate_registry_key(digest)?;
        Ok(self
            .read_agent_link_code(digest)?
            .filter(|held| held.expires_at > now)
            .map(|held| held.person_id))
    }

    fn remove_agent_link_code(&self, digest: &str) -> io::Result<()> {
        validate_registry_key(digest)?;
        let _lock = self.lock()?;
        match fs::remove_file(self.agent_link_code_path(digest)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn bind_agent_link_by_code(
        &self,
        digest: &str,
        link_id: &str,
        label: &str,
        peer_id: &str,
        now: f64,
        per_person: Limit,
    ) -> io::Result<CodeBind> {
        validate_registry_key(digest)?;
        let _lock = self.lock()?;
        let Some(held) = self.read_agent_link_code(digest)? else {
            return Ok(CodeBind::UnknownCode);
        };
        // Spent in every outcome from here on.
        fs::remove_file(self.agent_link_code_path(digest))?;
        if held.expires_at <= now {
            return Ok(CodeBind::ExpiredCode);
        }
        let link = AgentLinkRecord::new(link_id, held.person_id.clone(), label, peer_id, now);
        link.validate(&self.current_limits().agent_links)?;
        agent_link_bytes(&link, &self.current_limits().agent_links)?;
        Ok(match self.bind_agent_link_locked(&link, per_person)? {
            AgentLinkBind::Bound => CodeBind::Bound(link),
            AgentLinkBind::PersonFull => CodeBind::PersonFull(held.person_id),
            AgentLinkBind::PeerTaken => CodeBind::PeerTaken(held.person_id),
        })
    }

    fn agent_link(&self, link_id: &str) -> io::Result<Option<AgentLinkRecord>> {
        validate_registry_key(link_id)?;
        self.read_agent_link(link_id)
    }

    fn agent_links(&self, person: Option<&str>) -> io::Result<Vec<AgentLinkRecord>> {
        let mut links = self.all_agent_links()?;
        links.retain(|link| person.is_none_or(|person| link.person_id == person));
        sort_links(&mut links);
        Ok(links)
    }

    fn agent_link_for_peer(&self, peer_id: &str) -> io::Result<Option<AgentLinkRecord>> {
        Ok(for_peer(self.all_agent_links()?, peer_id))
    }

    fn revoke_agent_link(&self, link_id: &str, at: f64) -> io::Result<Option<AgentLinkRecord>> {
        validate_registry_key(link_id)?;
        let _lock = self.lock()?;
        let Some(mut link) = self.read_agent_link(link_id)? else {
            return Ok(None);
        };
        if !link.revoked() {
            link.revoked_at = Some(at);
            link.validate(&self.current_limits().agent_links)?;
            self.write_agent_link(&link)?;
        }
        Ok(Some(link))
    }

    fn confirm_agent_link(&self, link_id: &str, at: f64) -> io::Result<Option<AgentLinkRecord>> {
        validate_registry_key(link_id)?;
        let _lock = self.lock()?;
        let Some(mut link) = self.read_agent_link(link_id)? else {
            return Ok(None);
        };
        // A link that waited past `pending_ttl` no longer counts: it stays pending, and the next
        // bind removes it.
        let limits = self.current_limits();
        if !link.revoked() && link.pending() && !link.lapsed(at, limits.agent_links.pending_ttl) {
            link.confirmed_at = Some(at);
            link.validate(&limits.agent_links)?;
            self.write_agent_link(&link)?;
        }
        Ok(Some(link))
    }

    fn touch_agent_link(&self, link_id: &str, at: f64, within: f64) -> io::Result<bool> {
        validate_registry_key(link_id)?;
        let _lock = self.lock()?;
        let Some(mut link) = self.read_agent_link(link_id)? else {
            return Ok(false);
        };
        if !touches(&link, at, within) {
            return Ok(false);
        }
        link.last_seen = Some(at);
        self.write_agent_link(&link)?;
        Ok(true)
    }
}

/// Oldest first, ties by ID.
pub(super) fn sort_links(links: &mut [AgentLinkRecord]) {
    links.sort_by(|left, right| {
        left.created_at
            .total_cmp(&right.created_at)
            .then_with(|| left.link_id.cmp(&right.link_id))
    });
}

/// The stored form of a link, refused past the size limit.
pub(super) fn agent_link_bytes(
    link: &AgentLinkRecord,
    limits: &AgentLinkLimits,
) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(link).map_err(io::Error::other)?;
    if !limits.record_bytes.allows(bytes.len()) {
        return Err(invalid_data("the agent link exceeds the size limit"));
    }
    Ok(bytes)
}

/// A stored link, checked against the size limit and its bounds.
pub(super) fn parse_agent_link(
    bytes: &[u8],
    limits: &AgentLinkLimits,
) -> io::Result<AgentLinkRecord> {
    if !limits.record_bytes.allows(bytes.len()) {
        return Err(invalid_data("the agent link exceeds the size limit"));
    }
    let link: AgentLinkRecord = serde_json::from_slice(bytes)
        .map_err(|error| invalid_data(format!("invalid agent link: {error}")))?;
    link.validate(limits)
        .map_err(|error| invalid_data(error.to_string()))?;
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bounds::TimeLimit;
    use crate::directorates::registry::limits::RegistryLimits;
    use crate::directorates::registry::suite::{Store, backend_tests};

    backend_tests!(
        an_agent_link_binds_once_lists_by_person_and_revokes,
        agent_links_hold_their_bounds,
        an_agent_link_code_binds_once_in_one_write,
        an_agent_link_is_pending_until_confirmed,
        agent_link_counts_ignore_revoked_links_and_old_revoked_links_go,
        an_unconfirmed_link_lapses_and_stops_counting
    );

    fn link(id: &str, person: &str, peer: &str, at: f64) -> AgentLinkRecord {
        AgentLinkRecord::new(id, person, "laptop", format!("sha256:{peer}"), at)
    }

    #[test]
    fn an_unreadable_agent_link_file_refuses_a_bind_beside_it() {
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        std::fs::create_dir_all(directory.path().join("agent-links")).unwrap();
        std::fs::write(
            directory.path().join("agent-links").join("broken.json"),
            "not json",
        )
        .unwrap();
        assert!(
            registry
                .bind_agent_link(&link("l1", "bob", "bb", 1.0), Limit::at(4))
                .is_err(),
            "whose it is cannot be told, so nothing is bound beside it"
        );
        assert!(registry.agent_link("l1").unwrap().is_none());
    }

    fn an_agent_link_binds_once_lists_by_person_and_revokes(store: &dyn Store) {
        let registry = store.handle();
        let four = Limit::at(4);
        assert!(registry.agent_links(None).unwrap().is_empty());
        assert_eq!(
            registry
                .bind_agent_link(&link("l1", "alice", "aa", 10.0), four)
                .unwrap(),
            AgentLinkBind::Bound
        );
        // The same key is not bound twice while a link of it stands, by anyone.
        assert_eq!(
            registry
                .bind_agent_link(&link("l2", "alice", "aa", 11.0), four)
                .unwrap(),
            AgentLinkBind::PeerTaken
        );
        assert_eq!(
            registry
                .bind_agent_link(&link("l3", "bob", "aa", 11.0), four)
                .unwrap(),
            AgentLinkBind::PeerTaken
        );
        assert_eq!(
            registry
                .bind_agent_link(&link("l4", "bob", "bb", 12.0), four)
                .unwrap(),
            AgentLinkBind::Bound
        );
        assert_eq!(
            registry
                .bind_agent_link(&link("l5", "alice", "cc", 13.0), Limit::at(2))
                .unwrap(),
            AgentLinkBind::Bound
        );
        // Alice holds two; a bound of two refuses the third and stores nothing.
        assert_eq!(
            registry
                .bind_agent_link(&link("l6", "alice", "dd", 14.0), Limit::at(2))
                .unwrap(),
            AgentLinkBind::PersonFull
        );
        assert!(registry.agent_link("l6").unwrap().is_none());
        assert!(
            registry
                .bind_agent_link(&link("l1", "alice", "ee", 15.0), four)
                .is_err(),
            "an ID is not reused"
        );

        let all = registry.agent_links(None).unwrap();
        assert_eq!(
            all.iter()
                .map(|link| link.link_id.as_str())
                .collect::<Vec<_>>(),
            ["l1", "l4", "l5"],
            "oldest first"
        );
        assert_eq!(registry.agent_links(Some("alice")).unwrap().len(), 2);
        assert_eq!(
            registry
                .agent_link_for_peer("sha256:bb")
                .unwrap()
                .unwrap()
                .person_id,
            "bob"
        );
        assert!(registry.agent_link_for_peer("sha256:zz").unwrap().is_none());

        assert!(registry.touch_agent_link("l1", 100.0, 5.0).unwrap());
        assert!(!registry.touch_agent_link("l1", 103.0, 5.0).unwrap());
        assert!(registry.touch_agent_link("l1", 106.0, 5.0).unwrap());
        assert_eq!(
            registry.agent_link("l1").unwrap().unwrap().last_seen,
            Some(106.0)
        );
        assert!(!registry.touch_agent_link("nobody", 1.0, 0.0).unwrap());

        // Revoking keeps the record, with its first time, and frees the key and the place.
        let revoked = registry.revoke_agent_link("l1", 200.0).unwrap().unwrap();
        assert_eq!(revoked.revoked_at, Some(200.0));
        let again = registry.revoke_agent_link("l1", 300.0).unwrap().unwrap();
        assert_eq!(again.revoked_at, Some(200.0));
        assert!(registry.revoke_agent_link("nobody", 1.0).unwrap().is_none());
        assert!(
            registry
                .agent_link_for_peer("sha256:aa")
                .unwrap()
                .unwrap()
                .revoked()
        );
        assert_eq!(
            registry
                .bind_agent_link(&link("l7", "alice", "aa", 210.0), Limit::at(2))
                .unwrap(),
            AgentLinkBind::Bound
        );
        let standing = registry.agent_link_for_peer("sha256:aa").unwrap().unwrap();
        assert_eq!(standing.link_id, "l7");
        assert_eq!(registry.agent_links(Some("alice")).unwrap().len(), 3);
    }

    fn agent_links_hold_their_bounds(store: &dyn Store) {
        let registry = store.handle();
        let mut nameless = link("n1", "alice", "aa", 1.0);
        nameless.label = " ".to_owned();
        let mut no_peer = link("n2", "alice", "aa", 1.0);
        no_peer.peer_id.clear();
        for bad in [
            nameless,
            no_peer,
            link("n3", "alice", "aa", f64::NAN),
            link("../x", "alice", "aa", 1.0),
            link("n4", "", "aa", 1.0),
        ] {
            assert!(
                registry.bind_agent_link(&bad, Limit::at(4)).is_err(),
                "{bad:?}"
            );
        }
        assert!(registry.agent_links(None).unwrap().is_empty());
    }

    fn an_agent_link_code_binds_once_in_one_write(store: &dyn Store) {
        let registry = store.handle();
        let four = Limit::at(4);
        // A code is kept by its digest and is the person's alone: a second replaces the first.
        registry
            .put_agent_link_code("d1", "alice", 1_000.0, 10.0)
            .unwrap();
        assert_eq!(
            registry.agent_link_code_person("d1", 11.0).unwrap(),
            Some("alice".to_owned())
        );
        assert_eq!(
            registry.agent_link_code_person("d1", 1_000.0).unwrap(),
            None
        );
        registry
            .put_agent_link_code("d2", "alice", 1_000.0, 10.0)
            .unwrap();
        assert!(
            registry
                .agent_link_code_person("d1", 11.0)
                .unwrap()
                .is_none()
        );
        registry
            .put_agent_link_code("d3", "bob", 1_000.0, 10.0)
            .unwrap();

        // Another gateway on the same Registry spends it, once, and the link exists with it.
        let other = store.handle();
        let CodeBind::Bound(bound) = other
            .bind_agent_link_by_code("d2", "l1", "laptop", "sha256:aa", 20.0, four)
            .unwrap()
        else {
            panic!("a good code binds");
        };
        assert_eq!(bound.person_id, "alice");
        assert!(bound.pending());
        assert_eq!(registry.agent_link("l1").unwrap(), Some(bound));
        assert_eq!(
            registry
                .bind_agent_link_by_code("d2", "l2", "x", "sha256:bb", 21.0, four)
                .unwrap(),
            CodeBind::UnknownCode,
            "a spent code is unknown"
        );
        assert!(registry.agent_link("l2").unwrap().is_none());

        // A lapsed code is spent without a link; so is one that meets a full person or a taken key.
        registry
            .put_agent_link_code("d4", "carol", 30.0, 10.0)
            .unwrap();
        assert_eq!(
            registry
                .bind_agent_link_by_code("d4", "l3", "x", "sha256:cc", 31.0, four)
                .unwrap(),
            CodeBind::ExpiredCode
        );
        assert_eq!(
            registry
                .bind_agent_link_by_code("d4", "l3", "x", "sha256:cc", 31.0, four)
                .unwrap(),
            CodeBind::UnknownCode
        );
        assert_eq!(
            registry
                .bind_agent_link_by_code("d3", "l4", "x", "sha256:aa", 40.0, four)
                .unwrap(),
            CodeBind::PeerTaken("bob".to_owned())
        );
        registry
            .put_agent_link_code("d5", "alice", 1_000.0, 10.0)
            .unwrap();
        assert_eq!(
            registry
                .bind_agent_link_by_code("d5", "l5", "x", "sha256:dd", 41.0, Limit::at(1))
                .unwrap(),
            CodeBind::PersonFull("alice".to_owned())
        );
        assert_eq!(
            registry.agent_link_code_person("d5", 42.0).unwrap(),
            None,
            "spent even when nothing was bound"
        );
        assert_eq!(registry.agent_links(None).unwrap().len(), 1);
        // Spending without binding.
        registry
            .put_agent_link_code("d6", "alice", 1_000.0, 10.0)
            .unwrap();
        registry.remove_agent_link_code("d6").unwrap();
        assert_eq!(registry.agent_link_code_person("d6", 42.0).unwrap(), None);
    }

    fn an_agent_link_is_pending_until_confirmed(store: &dyn Store) {
        let registry = store.handle();
        registry
            .bind_agent_link(&link("l1", "alice", "aa", 10.0), Limit::at(4))
            .unwrap();
        assert!(registry.agent_link("l1").unwrap().unwrap().pending());
        assert!(
            !registry.agent_link("l1").unwrap().unwrap().may_use_tools(),
            "a pending link is given no tools"
        );
        let confirmed = registry.confirm_agent_link("l1", 20.0).unwrap().unwrap();
        assert_eq!(confirmed.confirmed_at, Some(20.0));
        assert!(!confirmed.pending());
        assert!(confirmed.may_use_tools());
        assert!(
            !registry
                .revoke_agent_link("l1", 25.0)
                .unwrap()
                .unwrap()
                .may_use_tools()
        );
        let again = registry.confirm_agent_link("l1", 30.0).unwrap().unwrap();
        assert_eq!(again.confirmed_at, Some(20.0), "the first time is kept");
        assert!(
            registry
                .confirm_agent_link("nobody", 1.0)
                .unwrap()
                .is_none()
        );
        registry
            .bind_agent_link(&link("l2", "alice", "bb", 11.0), Limit::at(4))
            .unwrap();
        registry.revoke_agent_link("l2", 12.0).unwrap();
        assert!(
            registry
                .confirm_agent_link("l2", 13.0)
                .unwrap()
                .unwrap()
                .pending(),
            "a revoked link is not confirmed"
        );
    }

    fn an_unconfirmed_link_lapses_and_stops_counting(store: &dyn Store) {
        let mut limits = RegistryLimits::default();
        limits.agent_links.pending_ttl = TimeLimit::secs(100);
        let registry = store.handle_with(limits);
        let one = Limit::at(1);
        for (id, person, peer, at) in [("l1", "alice", "aa", 10.0), ("l2", "bob", "bb", 11.0)] {
            registry
                .bind_agent_link(&link(id, person, peer, at), one)
                .unwrap();
        }
        registry.confirm_agent_link("l2", 12.0).unwrap();
        // Within its time a pending link counts against its person.
        assert_eq!(
            registry
                .bind_agent_link(&link("l3", "alice", "cc", 50.0), one)
                .unwrap(),
            AgentLinkBind::PersonFull
        );
        // A link past its time is not confirmed either.
        assert!(
            registry
                .confirm_agent_link("l1", 200.0)
                .unwrap()
                .unwrap()
                .pending()
        );
        // Past it, it does not, and the bind removes it; a confirmed link never lapses.
        assert_eq!(
            registry
                .bind_agent_link(&link("l3", "alice", "cc", 200.0), one)
                .unwrap(),
            AgentLinkBind::Bound
        );
        assert!(registry.agent_link("l1").unwrap().is_none());
        assert!(registry.agent_link("l2").unwrap().is_some());
    }

    fn agent_link_counts_ignore_revoked_links_and_old_revoked_links_go(store: &dyn Store) {
        let mut limits = RegistryLimits::default();
        limits.agent_links.links = Limit::at(2);
        limits.agent_links.revoked_keep = TimeLimit::secs(100);
        let registry = store.handle_with(limits);
        let ten = Limit::at(10);
        for (id, peer, at) in [("l1", "aa", 10.0), ("l2", "bb", 11.0)] {
            registry
                .bind_agent_link(&link(id, "alice", peer, at), ten)
                .unwrap();
        }
        assert!(
            registry
                .bind_agent_link(&link("l3", "alice", "cc", 12.0), ten)
                .is_err(),
            "two links stand and two is the most the Registry keeps"
        );
        // A revoked link no longer counts against the cap.
        registry.revoke_agent_link("l1", 20.0).unwrap();
        assert_eq!(
            registry
                .bind_agent_link(&link("l3", "alice", "cc", 30.0), ten)
                .unwrap(),
            AgentLinkBind::Bound
        );
        assert!(
            registry.agent_link("l1").unwrap().is_some(),
            "kept for 100 s"
        );
        // Past its retention it is removed by the next bind.
        registry.revoke_agent_link("l3", 40.0).unwrap();
        assert_eq!(
            registry
                .bind_agent_link(&link("l4", "alice", "dd", 125.0), ten)
                .unwrap(),
            AgentLinkBind::Bound
        );
        assert!(
            registry.agent_link("l1").unwrap().is_none(),
            "20 + 100 < 125"
        );
        assert!(
            registry.agent_link("l3").unwrap().is_some(),
            "40 + 100 > 125"
        );
    }
}
