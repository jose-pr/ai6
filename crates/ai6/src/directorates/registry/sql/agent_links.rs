//! Links to people's own agents in SQL: one row per link, holding its record as JSON beside the
//! person and the relay's key id, and one row per code waiting to be used, holding the digest.

use std::io;

use super::SqlRegistry;
use super::db::{Row, Tx};
use crate::bounds::Limit;
use crate::directorates::registry::agent_links::{
    AgentLinkBind, AgentLinkRecord, AgentLinkStore, CodeBind, Stored, agent_link_bytes,
    decide_bind, for_peer, parse_agent_link, past_keeping, sort_links, touches,
};
use crate::directorates::registry::store::{invalid_data, validate_registry_key};

impl SqlRegistry {
    fn parse_agent_link_rows(&self, rows: Vec<Row>) -> io::Result<Vec<AgentLinkRecord>> {
        let mut links = Vec::with_capacity(rows.len());
        for row in rows {
            if let Ok(link) =
                parse_agent_link(row.text(0)?.as_bytes(), &self.current_limits().agent_links)
            {
                links.push(link);
            }
        }
        sort_links(&mut links);
        Ok(links)
    }

    /// Every stored row: a row that cannot be read is still known by its person and key columns.
    fn stored_agent_links(&self, tx: &mut Tx<'_>) -> io::Result<Vec<Stored>> {
        let rows = tx.query("SELECT record, person, peer FROM ai6_agent_links", &[])?;
        let mut stored = Vec::with_capacity(rows.len());
        for row in rows {
            let parsed =
                parse_agent_link(row.text(0)?.as_bytes(), &self.current_limits().agent_links);
            stored.push(match parsed {
                Ok(link) => Stored::Link(link),
                Err(_) => Stored::Unreadable {
                    person: row.text(1)?,
                    peer: row.text(2)?,
                },
            });
        }
        Ok(stored)
    }

    /// Binds `link` inside the transaction `tx`, after removing revoked links past their keeping.
    fn bind_in(
        &self,
        tx: &mut Tx<'_>,
        revision: i64,
        link: &AgentLinkRecord,
        per_person: Limit,
    ) -> io::Result<AgentLinkBind> {
        let limits = self.current_limits();
        let text = String::from_utf8(agent_link_bytes(link, &limits.agent_links)?)
            .map_err(io::Error::other)?;
        let mut stored = self.stored_agent_links(tx)?;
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
            tx.execute(
                "DELETE FROM ai6_agent_links WHERE link_id = $1",
                &[gone.as_str().into()],
            )?;
            stored.retain(|row| !matches!(row, Stored::Link(other) if other.link_id == gone));
        }
        let decided = decide_bind(&stored, link, per_person, limits.agent_links.links)?;
        if decided == AgentLinkBind::Bound {
            tx.execute(
                "INSERT INTO ai6_agent_links (link_id, person, peer, record, revision) \
                 VALUES ($1, $2, $3, $4, $5)",
                &[
                    link.link_id.as_str().into(),
                    link.person_id.as_str().into(),
                    link.peer_id.as_str().into(),
                    text.into(),
                    revision.into(),
                ],
            )?;
        }
        Ok(decided)
    }

    fn update_agent_link(
        &self,
        tx: &mut Tx<'_>,
        revision: i64,
        link: &AgentLinkRecord,
    ) -> io::Result<()> {
        let limits = self.current_limits();
        link.validate(&limits.agent_links)?;
        let text = String::from_utf8(agent_link_bytes(link, &limits.agent_links)?)
            .map_err(io::Error::other)?;
        tx.execute(
            "UPDATE ai6_agent_links SET record = $1, revision = $2 WHERE link_id = $3",
            &[text.into(), revision.into(), link.link_id.as_str().into()],
        )?;
        Ok(())
    }

    fn one_agent_link(
        &self,
        tx: &mut Tx<'_>,
        link_id: &str,
    ) -> io::Result<Option<AgentLinkRecord>> {
        tx.query_opt(
            "SELECT record FROM ai6_agent_links WHERE link_id = $1",
            &[link_id.into()],
        )?
        .map(|row| parse_agent_link(row.text(0)?.as_bytes(), &self.current_limits().agent_links))
        .transpose()
    }
}

impl AgentLinkStore for SqlRegistry {
    fn bind_agent_link(
        &self,
        link: &AgentLinkRecord,
        per_person: Limit,
    ) -> io::Result<AgentLinkBind> {
        link.validate(&self.current_limits().agent_links)?;
        self.write(|tx, revision| self.bind_in(tx, revision, link, per_person))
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
        self.write(|tx, revision| {
            tx.execute(
                "DELETE FROM ai6_agent_link_codes WHERE expires <= $1 OR person = $2",
                &[now.into(), person_id.into()],
            )?;
            tx.execute(
                "INSERT INTO ai6_agent_link_codes (digest, person, expires, revision) \
                 VALUES ($1, $2, $3, $4)",
                &[
                    digest.into(),
                    person_id.into(),
                    expires_at.into(),
                    revision.into(),
                ],
            )?;
            Ok(())
        })
    }

    fn agent_link_code_person(&self, digest: &str, now: f64) -> io::Result<Option<String>> {
        validate_registry_key(digest)?;
        let row = self.read(|tx| {
            tx.query_opt(
                "SELECT person FROM ai6_agent_link_codes WHERE digest = $1 AND expires > $2",
                &[digest.into(), now.into()],
            )
        })?;
        row.map(|row| row.text(0)).transpose()
    }

    fn remove_agent_link_code(&self, digest: &str) -> io::Result<()> {
        validate_registry_key(digest)?;
        self.write(|tx, _| {
            tx.execute(
                "DELETE FROM ai6_agent_link_codes WHERE digest = $1",
                &[digest.into()],
            )?;
            Ok(())
        })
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
        // A code nobody holds is refused on a read: a wrong guess writes nothing and moves no
        // clock, so a flood of them is not a flood of write transactions.
        let held = self.read(|tx| {
            tx.query_opt(
                "SELECT digest FROM ai6_agent_link_codes WHERE digest = $1",
                &[digest.into()],
            )
        })?;
        if held.is_none() {
            return Ok(CodeBind::UnknownCode);
        }
        self.write(|tx, revision| {
            let Some(row) = tx.query_opt(
                "SELECT person, expires FROM ai6_agent_link_codes WHERE digest = $1",
                &[digest.into()],
            )?
            else {
                return Ok(CodeBind::UnknownCode);
            };
            let (person, expires) = (row.text(0)?, row.real(1)?);
            // Spent in every outcome, in the same transaction as the link.
            tx.execute(
                "DELETE FROM ai6_agent_link_codes WHERE digest = $1",
                &[digest.into()],
            )?;
            if expires <= now {
                return Ok(CodeBind::ExpiredCode);
            }
            let link = AgentLinkRecord::new(link_id, person.clone(), label, peer_id, now);
            link.validate(&self.current_limits().agent_links)?;
            Ok(match self.bind_in(tx, revision, &link, per_person)? {
                AgentLinkBind::Bound => CodeBind::Bound(link),
                AgentLinkBind::PersonFull => CodeBind::PersonFull(person),
                AgentLinkBind::PeerTaken => CodeBind::PeerTaken(person),
            })
        })
    }

    fn agent_link(&self, link_id: &str) -> io::Result<Option<AgentLinkRecord>> {
        validate_registry_key(link_id)?;
        let row = self.read(|tx| {
            tx.query_opt(
                "SELECT record FROM ai6_agent_links WHERE link_id = $1",
                &[link_id.into()],
            )
        })?;
        row.map(|row| parse_agent_link(row.text(0)?.as_bytes(), &self.current_limits().agent_links))
            .transpose()
    }

    fn agent_links(&self, person: Option<&str>) -> io::Result<Vec<AgentLinkRecord>> {
        let rows = self.read(|tx| match person {
            Some(person) => tx.query(
                "SELECT record FROM ai6_agent_links WHERE person = $1",
                &[person.into()],
            ),
            None => tx.query("SELECT record FROM ai6_agent_links", &[]),
        })?;
        self.parse_agent_link_rows(rows)
    }

    fn agent_link_for_peer(&self, peer_id: &str) -> io::Result<Option<AgentLinkRecord>> {
        let rows = self.read(|tx| {
            tx.query(
                "SELECT record FROM ai6_agent_links WHERE peer = $1",
                &[peer_id.into()],
            )
        })?;
        Ok(for_peer(self.parse_agent_link_rows(rows)?, peer_id))
    }

    fn revoke_agent_link(&self, link_id: &str, at: f64) -> io::Result<Option<AgentLinkRecord>> {
        validate_registry_key(link_id)?;
        self.write(|tx, revision| {
            let Some(mut link) = self.one_agent_link(tx, link_id)? else {
                return Ok(None);
            };
            if !link.revoked() {
                link.revoked_at = Some(at);
                self.update_agent_link(tx, revision, &link)?;
            }
            Ok(Some(link))
        })
    }

    fn confirm_agent_link(&self, link_id: &str, at: f64) -> io::Result<Option<AgentLinkRecord>> {
        validate_registry_key(link_id)?;
        self.write(|tx, revision| {
            let Some(mut link) = self.one_agent_link(tx, link_id)? else {
                return Ok(None);
            };
            // A link that waited past `pending_ttl` no longer counts: it stays pending, and the
            // next bind removes it.
            let lapse = self.current_limits().agent_links.pending_ttl;
            if !link.revoked() && link.pending() && !link.lapsed(at, lapse) {
                link.confirmed_at = Some(at);
                self.update_agent_link(tx, revision, &link)?;
            }
            Ok(Some(link))
        })
    }

    fn touch_agent_link(&self, link_id: &str, at: f64, within: f64) -> io::Result<bool> {
        validate_registry_key(link_id)?;
        self.write(|tx, revision| {
            let Some(mut link) = self.one_agent_link(tx, link_id)? else {
                return Ok(false);
            };
            if !touches(&link, at, within) {
                return Ok(false);
            }
            link.last_seen = Some(at);
            self.update_agent_link(tx, revision, &link)?;
            Ok(true)
        })
    }
}
