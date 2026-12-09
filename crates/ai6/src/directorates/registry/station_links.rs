//! The link key each Station enrolled with a gateway, kept in the Registry so every gateway
//! sharing it serves the link for the same key.
//!
//! One document per Station, in the factor document store, so a change is made from what is held
//! under the same lock or transaction that serializes every other write, and a gateway that reads
//! one takes no lock. A re-enrolment replaces the document and raises its revision by one; a link
//! that proves a key raises its epoch by one; each gateway sees both on its next read, and a link
//! holds only while the document still names the key, the revision and the epoch it proved.
//!
//! A removal leaves a tombstone instead of deleting the document, so a reader that asks for what
//! changed ([`StationLinkStore::station_link_changes`]) sees it.

use std::io;

use serde::{Deserialize, Serialize};

use super::factors::{FactorChange, FactorStore};

/// The family the documents are kept under; each key is a Station's ID.
const FAMILY: &str = "station-links";

/// The key a Station links with, as the Registry keeps it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StationLinkRecord {
    /// The Station.
    pub station: String,
    /// The Noise key it enrolled, as a peer ID.
    pub peer: String,
    /// The serial of the certificate that proved the enrolment; `None` for the shared Station
    /// token, which names no one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<u64>,
    /// One for the first enrolment, raised by one each time the key or its credential changes.
    pub revision: u64,
    /// Raised by one each time a link proves this key: a link holds only while it is the newest.
    #[serde(default)]
    pub epoch: u64,
    /// When the enrolment last changed, as Unix seconds.
    pub enrolled_at: f64,
    /// When an operator removed the enrolment, as Unix seconds; `None` while it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_at: Option<f64>,
}

impl StationLinkRecord {
    /// Whether the enrolment stands: no operator removed it.
    #[must_use]
    pub fn standing(&self) -> bool {
        self.removed_at.is_none()
    }
}

/// What an enrolment came to.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct Enrolled {
    /// What the Registry holds now.
    pub record: StationLinkRecord,
    /// Whether the key or its credential changed, which is what an audit records.
    pub changed: bool,
}

/// What the enrolments changed after a point: see [`StationLinkStore::station_link_changes`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct StationLinkChanges {
    /// The records that moved, tombstones included.
    pub records: Vec<StationLinkRecord>,
    /// What to name as `after` the next time.
    pub cursor: u64,
    /// The records are every one there is, not only the ones that moved.
    pub complete: bool,
}

/// The enrolments of the Stations' link keys.
pub trait StationLinkStore: FactorStore {
    /// The key `station` enrolled; `None` when it enrolled none or an operator removed it.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a Station ID the Registry refuses, `InvalidData` for a document that is
    /// not one this Registry wrote; the store's own errors.
    fn station_link(&self, station: &str) -> io::Result<Option<StationLinkRecord>> {
        Ok(self
            .factor_get(FAMILY, station)?
            .map(|text| decode(&text))
            .transpose()?
            .filter(StationLinkRecord::standing))
    }

    /// Records `peer` as the key `station` links with, proved by certificate `serial` (`None`
    /// for the shared Station token), at `now` (Unix seconds). What is held already is read
    /// first, and the Registry is not written when it says the same: no change moves no
    /// revision. A change keeps the epoch, so only a later link raises it.
    ///
    /// # Errors
    ///
    /// `PermissionDenied` when a certified Station's enrolment would be replaced by the shared
    /// token, which names no Station; otherwise as [`station_link`](Self::station_link).
    fn enrol_station_link(
        &self,
        station: &str,
        peer: &str,
        serial: Option<u64>,
        now: f64,
    ) -> io::Result<Enrolled> {
        let held = self
            .factor_get(FAMILY, station)?
            .map(|text| decode(&text))
            .transpose()?;
        if let Some(held) = held.as_ref().filter(|held| held.standing()) {
            refuse_downgrade(held, serial)?;
            if held.peer == peer && held.serial == serial {
                return Ok(Enrolled {
                    record: held.clone(),
                    changed: false,
                });
            }
        }
        let mut result = None;
        self.factor_update(FAMILY, station, &mut |held| {
            let held = held.map(decode).transpose()?;
            if let Some(held) = held.as_ref().filter(|held| held.standing()) {
                refuse_downgrade(held, serial)?;
                if held.peer == peer && held.serial == serial {
                    result = Some(Enrolled {
                        record: held.clone(),
                        changed: false,
                    });
                    return Ok(FactorChange::Keep);
                }
            }
            let record = StationLinkRecord {
                station: station.to_owned(),
                peer: peer.to_owned(),
                serial,
                revision: held
                    .as_ref()
                    .map_or(1, |held| held.revision.saturating_add(1)),
                epoch: held.as_ref().map_or(0, |held| held.epoch),
                enrolled_at: now,
                removed_at: None,
            };
            let text = serde_json::to_string(&record).map_err(io::Error::other)?;
            result = Some(Enrolled {
                record,
                changed: true,
            });
            Ok(FactorChange::Put(text))
        })?;
        result.ok_or_else(|| io::Error::other("the Registry ran no enrolment"))
    }

    /// A link has proved `peer` at `revision`: raises the epoch and answers the record, which the
    /// link holds to. `None` when the Registry holds another key or revision (or none), so the
    /// link is not served.
    ///
    /// # Errors
    ///
    /// As [`station_link`](Self::station_link).
    fn claim_station_link(
        &self,
        station: &str,
        peer: &str,
        revision: u64,
    ) -> io::Result<Option<StationLinkRecord>> {
        let mut result = None;
        self.factor_update(FAMILY, station, &mut |held| {
            result = None;
            let Some(mut record) = held
                .map(decode)
                .transpose()?
                .filter(|held| held.standing() && held.peer == peer && held.revision == revision)
            else {
                return Ok(FactorChange::Keep);
            };
            record.epoch = record.epoch.saturating_add(1);
            let text = serde_json::to_string(&record).map_err(io::Error::other)?;
            result = Some(record);
            Ok(FactorChange::Put(text))
        })?;
        Ok(result)
    }

    /// Removes the enrolment of `station`, which ends its links wherever they are held; true when
    /// there was one. The Station enrols again by its next request.
    ///
    /// # Errors
    ///
    /// As [`station_link`](Self::station_link).
    fn remove_station_link(&self, station: &str, now: f64) -> io::Result<bool> {
        let mut removed = false;
        self.factor_update(FAMILY, station, &mut |held| {
            removed = false;
            let Some(mut record) = held
                .map(decode)
                .transpose()?
                .filter(StationLinkRecord::standing)
            else {
                return Ok(FactorChange::Keep);
            };
            record.removed_at = Some(now);
            removed = true;
            Ok(FactorChange::Put(
                serde_json::to_string(&record).map_err(io::Error::other)?,
            ))
        })?;
        Ok(removed)
    }

    /// The records that moved after `after` (the `cursor` of an earlier answer; 0 for the first),
    /// removals included as records with `removed_at`.
    ///
    /// # Errors
    ///
    /// As [`station_link`](Self::station_link).
    fn station_link_changes(&self, after: u64) -> io::Result<StationLinkChanges> {
        let changes = self.factor_changes(FAMILY, after)?;
        let mut records = Vec::with_capacity(changes.documents.len());
        for (_, text) in changes.documents {
            // A document that is not one this Registry wrote is no enrolment.
            if let Ok(record) = decode(&text) {
                records.push(record);
            }
        }
        Ok(StationLinkChanges {
            records,
            cursor: changes.cursor,
            complete: changes.complete,
        })
    }
}

impl<T: FactorStore + ?Sized> StationLinkStore for T {}

/// The shared token names no Station, so it may not take over what a certificate enrolled.
fn refuse_downgrade(held: &StationLinkRecord, serial: Option<u64>) -> io::Result<()> {
    if held.serial.is_some() && serial.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the Station enrolled its link key with its certificate; the shared token may not replace it",
        ));
    }
    Ok(())
}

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
        a_document_that_is_not_an_enrolment_is_refused,
        the_shared_token_may_not_replace_what_a_certificate_enrolled,
        a_claim_raises_the_epoch_and_only_for_the_key_and_revision_it_names,
        a_removal_is_a_tombstone_that_the_changes_show_and_a_new_enrolment_replaces,
        the_changes_hold_what_moved_since_the_cursor
    );

    fn an_enrolment_is_read_by_another_handle_and_a_new_key_replaces_it(store: &dyn Store) {
        let (a, b) = (store.handle(), store.handle());
        assert_eq!(a.station_link("worker").unwrap(), None);
        let first = a
            .enrol_station_link("worker", "sha256:aa", Some(7), 10.0)
            .unwrap();
        assert!(first.changed);
        let first = first.record;
        assert_eq!((first.revision, first.enrolled_at), (1, 10.0));
        assert_eq!(first.serial, Some(7));
        assert_eq!(b.station_link("worker").unwrap(), Some(first.clone()));
        let again = b
            .enrol_station_link("worker", "sha256:aa", Some(7), 20.0)
            .unwrap();
        assert!(!again.changed, "the same key is no change");
        assert_eq!(again.record, first, "and keeps its revision and time");
        let second = b
            .enrol_station_link("worker", "sha256:bb", Some(7), 30.0)
            .unwrap();
        assert!(second.changed);
        let second = second.record;
        assert_eq!((second.revision, second.peer.as_str()), (2, "sha256:bb"));
        assert_eq!(a.station_link("worker").unwrap(), Some(second));
        assert_eq!(a.station_link("hq").unwrap(), None, "per Station");
        let renewed = a
            .enrol_station_link("worker", "sha256:bb", Some(8), 40.0)
            .unwrap();
        assert!(renewed.changed, "the same key under another certificate");
        assert_eq!(renewed.record.revision, 3);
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
        assert!(
            registry.station_link_changes(0).unwrap().records.is_empty(),
            "a document nobody wrote is skipped by a reader of changes"
        );
    }

    fn the_shared_token_may_not_replace_what_a_certificate_enrolled(store: &dyn Store) {
        let registry = store.handle();
        registry
            .enrol_station_link("worker", "sha256:aa", Some(7), 10.0)
            .unwrap();
        for peer in ["sha256:aa", "sha256:bb"] {
            let refused = registry
                .enrol_station_link("worker", peer, None, 20.0)
                .unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        }
        let held = registry.station_link("worker").unwrap().unwrap();
        assert_eq!(
            (held.peer.as_str(), held.serial, held.revision),
            ("sha256:aa", Some(7), 1)
        );
        // A shared enrolment is replaced by a certified one, and by another shared one.
        registry
            .enrol_station_link("hq", "sha256:cc", None, 10.0)
            .unwrap();
        registry
            .enrol_station_link("hq", "sha256:dd", None, 11.0)
            .unwrap();
        let taken = registry
            .enrol_station_link("hq", "sha256:ee", Some(9), 12.0)
            .unwrap();
        assert_eq!(taken.record.serial, Some(9));
    }

    fn a_claim_raises_the_epoch_and_only_for_the_key_and_revision_it_names(store: &dyn Store) {
        let registry = store.handle();
        let first = registry
            .enrol_station_link("worker", "sha256:aa", None, 10.0)
            .unwrap()
            .record;
        assert_eq!(first.epoch, 0);
        let one = registry
            .claim_station_link("worker", "sha256:aa", first.revision)
            .unwrap()
            .unwrap();
        let two = registry
            .claim_station_link("worker", "sha256:aa", first.revision)
            .unwrap()
            .unwrap();
        assert_eq!(
            (one.epoch, two.epoch),
            (1, 2),
            "a newer link, a newer epoch"
        );
        assert_eq!(registry.station_link("worker").unwrap().unwrap().epoch, 2);
        assert!(
            registry
                .claim_station_link("worker", "sha256:bb", first.revision)
                .unwrap()
                .is_none(),
            "another key"
        );
        assert!(
            registry
                .claim_station_link("worker", "sha256:aa", first.revision + 1)
                .unwrap()
                .is_none(),
            "another revision"
        );
        assert!(
            registry
                .claim_station_link("nobody", "sha256:aa", 1)
                .unwrap()
                .is_none()
        );
        let replaced = registry
            .enrol_station_link("worker", "sha256:bb", None, 20.0)
            .unwrap()
            .record;
        assert_eq!((replaced.revision, replaced.epoch), (2, 2));
    }

    fn a_removal_is_a_tombstone_that_the_changes_show_and_a_new_enrolment_replaces(
        store: &dyn Store,
    ) {
        let registry = store.handle();
        assert!(!registry.remove_station_link("worker", 5.0).unwrap());
        registry
            .enrol_station_link("worker", "sha256:aa", Some(7), 10.0)
            .unwrap();
        assert!(registry.remove_station_link("worker", 20.0).unwrap());
        assert!(!registry.remove_station_link("worker", 21.0).unwrap());
        assert_eq!(registry.station_link("worker").unwrap(), None);
        let changes = registry.station_link_changes(0).unwrap();
        assert_eq!(changes.records.len(), 1);
        assert_eq!(changes.records[0].removed_at, Some(20.0));
        assert!(
            registry
                .claim_station_link("worker", "sha256:aa", 1)
                .unwrap()
                .is_none(),
            "a removed enrolment is not claimed"
        );
        let again = registry
            .enrol_station_link("worker", "sha256:aa", Some(7), 30.0)
            .unwrap();
        assert!(again.changed, "enrolling after a removal is a change");
        assert_eq!(again.record.revision, 2, "the revision goes on");
        assert!(again.record.standing());
    }

    fn the_changes_hold_what_moved_since_the_cursor(store: &dyn Store) {
        let registry = store.handle();
        registry
            .enrol_station_link("a", "sha256:aa", None, 10.0)
            .unwrap();
        let first = registry.station_link_changes(0).unwrap();
        assert_eq!(first.records.len(), 1);
        registry
            .enrol_station_link("b", "sha256:bb", None, 11.0)
            .unwrap();
        let next = registry.station_link_changes(first.cursor).unwrap();
        let stations: Vec<&str> = next.records.iter().map(|r| r.station.as_str()).collect();
        if next.complete {
            // The file Registry cannot tell what moved and answers every one.
            assert_eq!(stations, ["a", "b"]);
        } else {
            assert_eq!(stations, ["b"], "only what moved");
            assert!(next.cursor > first.cursor);
        }
        let quiet = registry.station_link_changes(next.cursor).unwrap();
        if !quiet.complete {
            assert!(quiet.records.is_empty());
        }
    }
}
