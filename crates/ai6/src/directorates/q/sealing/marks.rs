// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a Station has accepted of the Registry's secret records: the newest `(epoch, revision)`
//! of each scope key record and each value, the key ID of the key record, and the secret requests
//! it acted on.
//!
//! Every Station writes the Registry, so a Station that was revoked or never was in a scope can put
//! an older record back, or a request it saw answered. A Station that remembers the newest record
//! it accepted refuses the older one, and one that remembers the requests it acted on, until their
//! window ends, does not act on one twice. The epoch is M's, from a signed record; while records
//! are unsigned it is always 0, and ordering is by revision alone.
//!
//! The marks are the Station's own, in its state directory beside its sealing key. Without the file
//! (a new Station, a wiped state directory) a Station accepts what it first reads; restoring the
//! Registry from a backup makes every Station refuse until its marks are removed. The daemon and an
//! `ai6 secret-trust` command on the same host share the file: each write takes a lock on
//! `sealing.marks.lock`, merges what the file holds and replaces it whole.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::VaultError;
use super::ownership::{check_dir_owner, match_open_file_owner, parent_dir, sealing_file_error};
use super::signing::replace_file;

/// The file beside a Station's identity that holds its marks.
pub const MARKS_FILE: &str = "sealing.marks";
/// Where a served request's mark is kept.
const SERVED_PREFIX: &str = "served/";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark {
    term: u64,
    revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_id: Option<String>,
    /// Key IDs this record has had before the current one. The Registry hands a record's revision
    /// out itself, so an old record put back gets a newer revision; its key ID gives it away.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    retired: BTreeSet<String>,
    /// For a served request: the moment, Unix seconds, after which its signature no longer holds
    /// and the mark is dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<f64>,
}

impl Mark {
    /// `other` folded into this one: the newer place wins, and the loser's key ID is retired.
    fn merge(&mut self, other: &Self) {
        let ours = (self.term, self.revision);
        let theirs = (other.term, other.revision);
        let mut retired: BTreeSet<String> = self.retired.union(&other.retired).cloned().collect();
        let (winner, loser) = if theirs > ours {
            (other.clone(), self.key_id.clone())
        } else {
            (self.clone(), other.key_id.clone())
        };
        if let Some(lost) = loser
            && winner.key_id.as_ref() != Some(&lost)
        {
            retired.insert(lost);
        }
        let until = match (self.until, other.until) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        *self = Self {
            retired,
            until,
            ..winner
        };
    }
}

/// The newest record of each name a Station has accepted.
#[derive(Debug, Default)]
pub struct Marks {
    path: Option<PathBuf>,
    held: Mutex<BTreeMap<String, Mark>>,
}

fn read_marks(path: &Path) -> io::Result<BTreeMap<String, Mark>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} holds no sealing marks", path.display()),
            )
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error),
    }
}

impl Marks {
    /// Marks kept in memory only: they last as long as the [`Vault`](super::Vault) holding them.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The marks in `path`, kept there from now on; none yet when the file does not exist.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or holds no marks; the message names the path.
    pub fn open(path: &Path) -> io::Result<Self> {
        let loaded = read_marks(path).map_err(|error| {
            if error.kind() == io::ErrorKind::InvalidData {
                error
            } else {
                sealing_file_error(path, "read", error)
            }
        })?;
        Ok(Self {
            path: Some(path.to_path_buf()),
            held: Mutex::new(loaded),
        })
    }

    /// Whether `accept` would take the record, changing nothing: a signer checks before it writes.
    ///
    /// # Errors
    ///
    /// [`VaultError::Rollback`].
    pub(super) fn check(
        &self,
        label: &str,
        term: u64,
        revision: u64,
        key_id: Option<&str>,
    ) -> Result<(), VaultError> {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(mark) = held.get(label) else {
            return Ok(());
        };
        let known = (mark.term, mark.revision);
        let older = (term, revision) < known;
        let retired = key_id.is_some_and(|id| mark.retired.contains(id));
        let other = (term, revision) == known && mark.key_id.as_deref() != key_id;
        if older || retired || other {
            return Err(VaultError::Rollback(label.to_owned()));
        }
        Ok(())
    }

    /// The highest epoch of any record this Station accepted.
    pub(super) fn max_term(&self) -> u64 {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.values().map(|mark| mark.term).max().unwrap_or(0)
    }

    /// Accepts the record `label` at `(term, revision)` with `key_id`, or refuses it as older than
    /// one already accepted, or as another key at the same place.
    ///
    /// # Errors
    ///
    /// [`VaultError::Rollback`], or [`VaultError::SealingFile`] when the marks cannot be kept.
    pub(super) fn accept(
        &self,
        label: &str,
        term: u64,
        revision: u64,
        key_id: Option<&str>,
    ) -> Result<(), VaultError> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        // What another process on this host accepted counts as accepted here.
        self.merge_file(&mut held)?;
        let mut retired = BTreeSet::new();
        if let Some(mark) = held.get(label) {
            let known = (mark.term, mark.revision);
            if (term, revision) < known || key_id.is_some_and(|id| mark.retired.contains(id)) {
                return Err(VaultError::Rollback(label.to_owned()));
            }
            if (term, revision) == known {
                if mark.key_id.as_deref() != key_id {
                    return Err(VaultError::Rollback(label.to_owned()));
                }
                return Ok(());
            }
            retired.clone_from(&mark.retired);
            if let Some(before) = &mark.key_id
                && key_id != Some(before.as_str())
            {
                retired.insert(before.clone());
            }
        }
        let mark = Mark {
            term,
            revision,
            key_id: key_id.map(str::to_owned),
            retired,
            until: None,
        };
        self.keep(&mut held, label, mark, None)
    }

    /// Records that this Station acts on request `id`, whose signature holds until `until`; false
    /// when it already did, and nothing is recorded. Marks of requests whose window ended by `now`
    /// are dropped.
    ///
    /// # Errors
    ///
    /// [`VaultError::SealingFile`] when the marks cannot be kept: the request must not be acted on.
    pub(super) fn serve(&self, id: &str, until: f64, now: f64) -> Result<bool, VaultError> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let label = format!("{SERVED_PREFIX}{id}");
        self.merge_file(&mut held)?;
        if held.contains_key(&label) {
            return Ok(false);
        }
        let mark = Mark {
            term: 0,
            revision: 0,
            key_id: None,
            retired: BTreeSet::new(),
            until: Some(until),
        };
        self.keep(&mut held, &label, mark, Some(now))?;
        Ok(true)
    }

    /// Whether this Station already acted on request `id`.
    pub(super) fn served(&self, id: &str) -> bool {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        // What another process on this host served counts too; an unreadable file is the next
        // write's error.
        let _ = self.merge_file(&mut held);
        held.contains_key(&format!("{SERVED_PREFIX}{id}"))
    }

    /// Folds what the file holds into `held`.
    fn merge_file(&self, held: &mut BTreeMap<String, Mark>) -> Result<(), VaultError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let marks = read_marks(path).map_err(|error| VaultError::SealingFile {
            path: path.clone(),
            error,
        })?;
        for (label, theirs) in marks {
            match held.get_mut(&label) {
                Some(ours) => ours.merge(&theirs),
                None => {
                    held.insert(label, theirs);
                }
            }
        }
        Ok(())
    }

    /// Puts `mark` at `label` and keeps every mark: under the file's lock, what another process
    /// wrote meanwhile is merged in first, and, given `now`, served requests whose window ended
    /// are dropped.
    fn keep(
        &self,
        held: &mut BTreeMap<String, Mark>,
        label: &str,
        mark: Mark,
        now: Option<f64>,
    ) -> Result<(), VaultError> {
        let prune = |held: &mut BTreeMap<String, Mark>| {
            if let Some(now) = now {
                held.retain(|_, mark| mark.until.is_none_or(|until| until > now));
            }
        };
        let Some(path) = &self.path else {
            held.insert(label.to_owned(), mark);
            prune(held);
            return Ok(());
        };
        let file_err = |at: &Path, error: io::Error| VaultError::SealingFile {
            path: at.to_path_buf(),
            error,
        };
        let owner = check_dir_owner(parent_dir(path)).map_err(|error| file_err(path, error))?;
        let mut lock_name = path.as_os_str().to_owned();
        lock_name.push(".lock");
        let lock_path = PathBuf::from(lock_name);
        let mut options = std::fs::OpenOptions::new();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let lock = options
            .open(&lock_path)
            .map_err(|error| file_err(&lock_path, error))?;
        #[cfg(unix)]
        if !lock
            .metadata()
            .map_err(|error| file_err(&lock_path, error))?
            .is_file()
        {
            return Err(file_err(
                &lock_path,
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "sealing lock is not a regular file",
                ),
            ));
        }
        match_open_file_owner(&lock, owner).map_err(|error| file_err(&lock_path, error))?;
        lock.lock().map_err(|error| file_err(&lock_path, error))?;
        self.merge_file(held)?;
        match held.get_mut(label) {
            Some(held_mark) => held_mark.merge(&mark),
            None => {
                held.insert(label.to_owned(), mark);
            }
        }
        prune(held);
        let bytes = serde_json::to_vec(&*held).map_err(io::Error::other)?;
        replace_file(path, &bytes).map_err(|error| file_err(path, error))?;
        drop(lock);
        Ok(())
    }
}
