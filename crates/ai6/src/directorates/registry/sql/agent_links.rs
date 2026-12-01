//! Links to people's own agents in SQL: one row per link, holding its record as JSON beside the
//! person and the relay's key id.

use std::io;

use super::SqlRegistry;
use crate::bounds::Limit;
use crate::directorates::registry::agent_links::{
    AgentLinkBind, AgentLinkRecord, AgentLinkStore, agent_link_bytes, decide_bind, for_peer,
    parse_agent_link, sort_links, touches,
};
use crate::directorates::registry::store::{invalid_data, validate_registry_key};

impl SqlRegistry {
    fn parse_agent_link_rows(&self, rows: Vec<super::db::Row>) -> io::Result<Vec<AgentLinkRecord>> {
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
}

impl AgentLinkStore for SqlRegistry {
    fn bind_agent_link(
        &self,
        link: &AgentLinkRecord,
        per_person: Limit,
    ) -> io::Result<AgentLinkBind> {
        let limits = self.current_limits();
        link.validate(&limits.agent_links)?;
        let text = String::from_utf8(agent_link_bytes(link, &limits.agent_links)?)
            .map_err(io::Error::other)?;
        self.write(|tx, revision| {
            let rows = tx.query("SELECT record FROM ai6_agent_links", &[])?;
            let stored = self.parse_agent_link_rows(rows)?;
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
            Ok(AgentLinkBind::Bound)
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
            let Some(row) = tx.query_opt(
                "SELECT record FROM ai6_agent_links WHERE link_id = $1",
                &[link_id.into()],
            )?
            else {
                return Ok(None);
            };
            let limits = self.current_limits();
            let mut link = parse_agent_link(row.text(0)?.as_bytes(), &limits.agent_links)?;
            if !link.revoked() {
                link.revoked_at = Some(at);
                link.validate(&limits.agent_links)?;
                let text = String::from_utf8(agent_link_bytes(&link, &limits.agent_links)?)
                    .map_err(io::Error::other)?;
                tx.execute(
                    "UPDATE ai6_agent_links SET record = $1, revision = $2 WHERE link_id = $3",
                    &[text.into(), revision.into(), link_id.into()],
                )?;
            }
            Ok(Some(link))
        })
    }

    fn touch_agent_link(&self, link_id: &str, at: f64, within: f64) -> io::Result<bool> {
        validate_registry_key(link_id)?;
        self.write(|tx, revision| {
            let Some(row) = tx.query_opt(
                "SELECT record FROM ai6_agent_links WHERE link_id = $1",
                &[link_id.into()],
            )?
            else {
                return Ok(false);
            };
            let limits = self.current_limits();
            let mut link = parse_agent_link(row.text(0)?.as_bytes(), &limits.agent_links)?;
            if !touches(&link, at, within) {
                return Ok(false);
            }
            link.last_seen = Some(at);
            let text = String::from_utf8(agent_link_bytes(&link, &limits.agent_links)?)
                .map_err(io::Error::other)?;
            tx.execute(
                "UPDATE ai6_agent_links SET record = $1, revision = $2 WHERE link_id = $3",
                &[text.into(), revision.into(), link_id.into()],
            )?;
            Ok(true)
        })
    }
}
