//! The link key each Station enrolled with a gateway, kept in the Registry so every gateway
//! sharing it serves the link for the same key.
//!
//! One document per Station, in the factor document store, so an enrolment is made from what is
//! held under the same lock or transaction that serializes every other write, and a gateway that
//! reads one takes no lock and moves no revision. A re-enrolment replaces the document and raises
//! its revision by one; each gateway sees it on its next read.

use std::io;

use serde::{Deserialize, Serialize};

use super::factors::{FactorChange, FactorStore};

/// The family the documents are kept under; each key is a Station's ID.
const FAMILY: &str = "station-links";

/// The key a Station links with, as the Registry keeps it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationLinkRecord {
    /// The Station.
    pub station: String,
    /// The Noise key it enrolled, as a peer ID.
    pub peer: String,
    /// One for the first enrolment, raised by one each time the key changes.
    pub revision: u64,
    /// When the key last changed, as Unix seconds.
    pub enrolled_at: f64,
}

/// The enrolments of the Stations' link keys.
pub trait StationLinkStore: FactorStore {
    /// The key `station` enrolled; `None` when it enrolled none.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a Station ID the Registry refuses, `InvalidData` for a document that is
    /// not one this Registry wrote; the store's own errors.
    fn station_link(&self, station: &str) -> io::Result<Option<StationLinkRecord>> {
        self.factor_get(FAMILY, station)?
            .map(|text| decode(&text))
            .transpose()
    }

    /// Records `peer` as the key `station` links with, at `now` (Unix seconds), and answers what
    /// the Registry holds and whether that is a change. The key already held stays as it is,
    /// revision and time included.
    ///
    /// # Errors
    ///
    /// As [`station_link`](Self::station_link).
    fn enrol_station_link(
        &self,
        station: &str,
        peer: &str,
        now: f64,
    ) -> io::Result<(StationLinkRecord, bool)> {
        let mut result = None;
        self.factor_update(FAMILY, station, &mut |held| {
            let held = held.map(decode).transpose()?;
            if let Some(held) = held.as_ref().filter(|held| held.peer == peer) {
                result = Some((held.clone(), false));
                return Ok(FactorChange::Keep);
            }
            let record = StationLinkRecord {
                station: station.to_owned(),
                peer: peer.to_owned(),
                revision: held.map_or(1, |held| held.revision.saturating_add(1)),
                enrolled_at: now,
            };
            let text = serde_json::to_string(&record).map_err(io::Error::other)?;
            result = Some((record, true));
            Ok(FactorChange::Put(text))
        })?;
        result.ok_or_else(|| io::Error::other("the Registry ran no enrolment"))
    }
}

impl<T: FactorStore + ?Sized> StationLinkStore for T {}

fn decode(text: &str) -> io::Result<StationLinkRecord> {
    serde_json::from_str(text).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "a Station link document is unreadable",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::suite::{Store, backend_tests};

    backend_tests!(
        an_enrolment_is_read_by_another_handle_and_a_new_key_replaces_it,
        a_document_that_is_not_an_enrolment_is_refused
    );

    fn an_enrolment_is_read_by_another_handle_and_a_new_key_replaces_it(store: &dyn Store) {
        let (a, b) = (store.handle(), store.handle());
        assert_eq!(a.station_link("worker").unwrap(), None);
        let (first, changed) = a.enrol_station_link("worker", "sha256:aa", 10.0).unwrap();
        assert!(changed);
        assert_eq!((first.revision, first.enrolled_at), (1, 10.0));
        assert_eq!(b.station_link("worker").unwrap(), Some(first.clone()));
        let (again, changed) = b.enrol_station_link("worker", "sha256:aa", 20.0).unwrap();
        assert!(!changed, "the same key is no change");
        assert_eq!(again, first, "and keeps its revision and time");
        let (second, changed) = b.enrol_station_link("worker", "sha256:bb", 30.0).unwrap();
        assert!(changed);
        assert_eq!((second.revision, second.peer.as_str()), (2, "sha256:bb"));
        assert_eq!(a.station_link("worker").unwrap(), Some(second));
        assert_eq!(a.station_link("hq").unwrap(), None, "per Station");
    }

    fn a_document_that_is_not_an_enrolment_is_refused(store: &dyn Store) {
        let registry = store.handle();
        registry
            .factor_update(FAMILY, "worker", &mut |_| {
                Ok(FactorChange::Put("not json".to_owned()))
            })
            .unwrap();
        assert_eq!(
            registry.station_link("worker").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            registry.station_link("").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
