//! Links to a person's own agent: which relay key is whose.
//!
//! A person proves a relay is theirs with a one-time code, once; the relay's public key id is
//! then the credential, and the record here says whose key it is. Nothing reversible is kept:
//! no code, no secret and no key material, only the key's public id. A revoked link stays as a
//! record, so the person can see what was closed. Files: `agent-links/ID.json`.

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
    /// When the relay last connected, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<f64>,
    /// When the person revoked the link, as Unix seconds; `None` while it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<f64>,
}

impl AgentLinkRecord {
    /// A link `link_id` binding `peer_id` to `person_id`, labelled `label`, made at `created_at`.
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
            last_seen: None,
            revoked_at: None,
        }
    }

    /// Whether the person has revoked the link.
    pub fn revoked(&self) -> bool {
        self.revoked_at.is_some()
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

/// Decides a bind against the links already stored: the person's standing links and any link
/// of the same peer. Both backends call it inside their own lock or transaction.
pub(super) fn decide_bind(
    stored: &[AgentLinkRecord],
    link: &AgentLinkRecord,
    per_person: Limit,
) -> AgentLinkBind {
    if stored
        .iter()
        .any(|other| !other.revoked() && other.peer_id == link.peer_id)
    {
        return AgentLinkBind::PeerTaken;
    }
    let standing = stored
        .iter()
        .filter(|other| !other.revoked() && other.person_id == link.person_id)
        .count();
    if !per_person.allows(standing + 1) {
        return AgentLinkBind::PersonFull;
    }
    AgentLinkBind::Bound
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

/// Links to people's own agents.
pub trait AgentLinkStore {
    /// Stores `link` as a new link, unless `link.person_id` already holds `per_person` links that
    /// stand or a link that stands already binds `link.peer_id`. The check and the write are one
    /// step, so two relays binding together cannot pass the bound between them.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a record out of bounds ([`AgentLinkRecord::validate`]); `InvalidData`
    /// past `[registry.limits.agent_links] links`; I/O errors otherwise.
    fn bind_agent_link(
        &self,
        link: &AgentLinkRecord,
        per_person: Limit,
    ) -> io::Result<AgentLinkBind>;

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

    fn read_agent_link(&self, link_id: &str) -> io::Result<Option<AgentLinkRecord>> {
        match fs::read(self.agent_link_path(link_id)) {
            Ok(bytes) => parse_agent_link(&bytes, &self.current_limits().agent_links).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn all_agent_links(&self) -> io::Result<Vec<AgentLinkRecord>> {
        let entries = match fs::read_dir(self.agent_links_root()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut links = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if let Ok(bytes) = fs::read(&path)
                && let Ok(link) = parse_agent_link(&bytes, &self.current_limits().agent_links)
                && path.file_stem().and_then(|stem| stem.to_str()) == Some(link.link_id.as_str())
            {
                links.push(link);
            }
        }
        Ok(links)
    }

    fn write_agent_link(&self, link: &AgentLinkRecord) -> io::Result<()> {
        let bytes = agent_link_bytes(link, &self.current_limits().agent_links)?;
        self.write_atomic(&self.agent_link_path(&link.link_id), &bytes)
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
        let stored = self.all_agent_links()?;
        if stored.iter().any(|other| other.link_id == link.link_id) {
            return Err(invalid_data("an agent link with that ID exists"));
        }
        match decide_bind(&stored, link, per_person) {
            AgentLinkBind::Bound => {}
            refused => return Ok(refused),
        }
        if !limits.agent_links.links.allows(stored.len() + 1) {
            return Err(invalid_data("too many agent links"));
        }
        self.write_agent_link(link)?;
        Ok(AgentLinkBind::Bound)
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
    use crate::directorates::registry::suite::{Store, backend_tests};

    backend_tests!(
        an_agent_link_binds_once_lists_by_person_and_revokes,
        agent_links_hold_their_bounds
    );

    fn link(id: &str, person: &str, peer: &str, at: f64) -> AgentLinkRecord {
        AgentLinkRecord::new(id, person, "laptop", format!("sha256:{peer}"), at)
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
}
