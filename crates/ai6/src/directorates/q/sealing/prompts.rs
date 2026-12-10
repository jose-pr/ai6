// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The records a Run's secret prompts travel in: who holds them, what an Agent asked while no one
//! did, the prompts waiting and their answers. Every one is a record of the Registry's `sealed`
//! family, so a gateway and a Station that share the Registry share them, and any gateway may serve
//! any request; nothing here is kept in a process.
//!
//! - `secret-prompt/<run>/claim`: the [`Claim`], which only ever grows a generation.
//! - `secret-prompt/<run>/wanted`: the [`Wanted`] a Station wrote when a request found no claimant.
//! - `secret-prompt/<run>/<request>`: a [`Prompt`] a Station posted to the claimant.
//! - `secret-prompt/<run>/<request>/answer`: the [`Answer`], written once.
//!
//! Each is JSON in a single plain copy: the messages hold a schema and ciphertext sealed to the
//! receiver, never a value, and the gateway that carries them cannot read what they seal. A claim and a
//! wait change by compare-and-swap on the record's revision, so two gateways racing for one Run have
//! one winner.

use std::collections::BTreeMap;
use std::io;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{DeviceChain, StationCertificate, base64_text, from_base64};
use crate::directorates::registry::backend::RegistryBackend;
use crate::directorates::registry::sealed::{SealedCopy, SealedExpect, SealedWriteError};
use crate::wire::secret_prompts::{AcpMessage, Capability, ClaimEnd, PromptKind};

/// What every record of a Run's prompts is named under.
pub const PREFIX: &str = "secret-prompt/";
const LABEL: &str = "record";
const CLAIM: &str = "claim";
const WANTED: &str = "wanted";
const ANSWER: &str = "answer";
/// How many times a write that lost a race to another is read and tried again.
const TRIES: usize = 8;
/// Milliseconds a writer that lost a race waits, per try so far, before it reads and writes again:
/// two gateways that collide do not collide again in step.
const RETRY_BACKOFF_MS: u64 = 5;

fn backoff(attempt: usize) {
    if attempt > 0 {
        std::thread::sleep(std::time::Duration::from_millis(
            RETRY_BACKOFF_MS * attempt as u64,
        ));
    }
}

/// Whether `id` may name a Run in a record: 1 to 64 letters, digits, `-` and `_`.
#[must_use]
pub fn valid_run(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Whether `id` may name a request: a name as a Run's, and none that a Run's other records use.
#[must_use]
pub fn valid_request(id: &str) -> bool {
    valid_run(id) && ![CLAIM, WANTED].contains(&id)
}

fn run_prefix(run: &str) -> String {
    format!("{PREFIX}{run}/")
}

fn name(run: &str, tail: &str) -> String {
    format!("{PREFIX}{run}/{tail}")
}

/// The person and device that hold a Run's prompts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Holder {
    /// The person's ID.
    pub person: String,
    /// The device's certificate chain, which every reader verifies again against its own root.
    pub chain: DeviceChain,
    /// What the person may answer.
    pub capability: Capability,
    /// When the claim was made, Unix seconds.
    pub since: f64,
    /// When the person last read the prompts, Unix seconds.
    pub seen: f64,
}

impl Holder {
    /// Whether `other` is the same person on the same device key.
    #[must_use]
    pub fn is_device_of(&self, other: &Self) -> bool {
        self.person == other.person
            && self.chain.certificate.device == other.chain.certificate.device
    }
}

/// `secret-prompt/<run>/claim`: who holds the Run's prompts, and the generation that says which
/// claim a prompt was made under. It never goes back: a release or a lapse keeps the generation
/// and raises it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    /// 0 is no claim yet; the first is 1.
    pub generation: u64,
    /// The holder; none after a release or a lapse.
    pub holder: Option<Holder>,
    /// The claim that last ended, so that its holder is told at their next read.
    pub ended: Option<Ended>,
}

/// A claim that ended, and how.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ended {
    /// The person who held it.
    pub person: String,
    /// Why it ended.
    pub reason: ClaimEnd,
    /// Who ended it, when someone did.
    pub by: Option<String>,
    /// When, Unix seconds.
    pub at: f64,
}

/// `secret-prompt/<run>/wanted`: an Agent asked and no one held the Run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    /// When, Unix seconds.
    pub at: f64,
    /// When it stops being asked, Unix seconds.
    pub until: f64,
    /// What the Agent asked.
    pub message: AcpMessage,
}

/// `secret-prompt/<run>/<request>`: what a Station asks the claimant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prompt {
    /// What it asks.
    pub kind: PromptKind,
    /// The Station that asks.
    pub station: String,
    /// The Station's certificate, which the device checks the per-request key against its root with.
    pub certificate: StationCertificate,
    /// The message.
    pub message: AcpMessage,
    /// The generation of the claim it was posted under: an answer is taken only under the same one.
    pub generation: u64,
    /// When, Unix seconds.
    pub posted: f64,
    /// When it stops being asked, Unix seconds.
    pub until: f64,
}

impl Prompt {
    /// Whether the Station the Run runs on posted this: it names that Station and carries a
    /// certificate for it. A prompt from another Station is not shown or answered.
    #[must_use]
    pub fn is_from(&self, station: &str) -> bool {
        self.station == station
            && self.certificate.certificate.subject == super::station_subject(station)
    }
}

/// `secret-prompt/<run>/<request>/answer`: the claimant device's answer and its signature of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// The answer, a coqui-acp message.
    pub answer: AcpMessage,
    /// The generation of the claim it was made under, which its signature binds.
    pub generation: u64,
    /// The device's signature over `prompt_answer_message`, unpadded base64url.
    pub signature: String,
    /// When, Unix seconds.
    pub answered: f64,
}

/// A record and the revision it was read at.
#[derive(Debug, Clone, PartialEq)]
pub struct Held<T> {
    /// The record.
    pub value: T,
    /// Its revision: a change names it.
    pub revision: u64,
}

/// Why a record was not written.
#[non_exhaustive]
#[derive(Debug)]
pub enum StoreError {
    /// Another writer changed the record first.
    Conflict,
    /// The prompt an answer is for is no longer there, or is of another claim.
    Gone,
    /// The Registry failed.
    Registry(io::Error),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict => f.write_str("another writer changed the record first"),
            Self::Gone => f.write_str("the prompt is gone"),
            Self::Registry(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Registry(error)
    }
}

impl From<SealedWriteError> for StoreError {
    fn from(error: SealedWriteError) -> Self {
        match error {
            SealedWriteError::Conflict { .. } => Self::Conflict,
            SealedWriteError::Io(error) => Self::Registry(error),
        }
    }
}

fn unreadable() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a prompt record cannot be read")
}

fn load<T: DeserializeOwned>(
    registry: &dyn RegistryBackend,
    name: &str,
) -> io::Result<Option<Held<T>>> {
    let Some(record) = registry.sealed_value(name)? else {
        return Ok(None);
    };
    let value = record
        .copies
        .get(LABEL)
        .and_then(|copy| from_base64(&copy.sealed))
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(unreadable)?;
    Ok(Some(Held {
        value,
        revision: record.revision,
    }))
}

fn save<T: Serialize>(
    registry: &dyn RegistryBackend,
    name: &str,
    value: &T,
    writer: &str,
    expect: SealedExpect,
    now: f64,
) -> Result<u64, StoreError> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    let copies = BTreeMap::from([(
        LABEL.to_owned(),
        SealedCopy {
            key: String::new(),
            sealed: base64_text(&bytes),
        },
    )]);
    Ok(registry.store_sealed(name, &copies, writer, expect, now)?)
}

/// [`load`] that removes a record nobody can read, and answers as if there were none: one
/// corrupt prompt or answer blocks nothing.
fn load_or_remove<T: DeserializeOwned>(
    registry: &dyn RegistryBackend,
    name: &str,
) -> io::Result<Option<Held<T>>> {
    match load(registry, name) {
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            registry.remove_sealed(name)?;
            Ok(None)
        }
        other => other,
    }
}

/// The claim of `run`.
///
/// # Errors
///
/// The Registry's, and `InvalidData` for a claim record that cannot be read: the claim is not
/// guessed.
pub fn read_claim(registry: &dyn RegistryBackend, run: &str) -> io::Result<Option<Held<Claim>>> {
    load(registry, &name(run, CLAIM))
}

/// What a claim of `run` came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    /// The claim as written.
    pub claim: Claim,
    /// The holder it replaced, when another device held the Run and was still live.
    pub took_over_from: Option<Holder>,
}

/// Why a claim was not made.
#[non_exhaustive]
#[derive(Debug)]
pub enum TakeError {
    /// Another person or device holds the Run and the caller may not take it over.
    Held {
        /// Who holds it.
        person: String,
    },
    /// Others kept changing the claim; try again.
    Busy,
    /// The Registry failed.
    Registry(io::Error),
}

/// Makes `holder` the claimant of `run`. A claimant already there on the same device is renewed
/// with the generation unchanged. Another that `live` says is still live is replaced only when
/// `may_take_over`, and a claim that is not live, or none, is replaced freely. When `live` cannot
/// tell, nothing is changed. Every change of
/// claimant raises the generation, drops the prompts of the older ones and clears `wanted`.
///
/// # Errors
///
/// [`TakeError`].
pub fn take_claim(
    registry: &dyn RegistryBackend,
    run: &str,
    holder: &Holder,
    may_take_over: bool,
    live: &dyn Fn(&Holder) -> io::Result<bool>,
    now: f64,
) -> Result<Taken, TakeError> {
    for attempt in 0..TRIES {
        backoff(attempt);
        let held = read_claim(registry, run).map_err(TakeError::Registry)?;
        let (generation, previous) = match &held {
            Some(held) => (held.value.generation, held.value.holder.clone()),
            None => (0, None),
        };
        let renewed = previous
            .as_ref()
            .is_some_and(|had| had.is_device_of(holder));
        // Whether the holder still stands can fail to be known: then the claim is left alone.
        let live_other = match previous.as_ref().filter(|_| !renewed) {
            Some(had) if live(had).map_err(TakeError::Registry)? => Some(had.clone()),
            _ => None,
        };
        if let Some(had) = &live_other
            && !may_take_over
        {
            return Err(TakeError::Held {
                person: had.person.clone(),
            });
        }
        // The one a new claim displaces is told at their next read, until they claim again.
        let ended = match (&previous, renewed) {
            (Some(had), false) => Some(Ended {
                person: had.person.clone(),
                reason: if live_other.is_some() {
                    ClaimEnd::TakenOver
                } else {
                    ClaimEnd::Expired
                },
                by: Some(holder.person.clone()),
                at: now,
            }),
            _ => held.as_ref().and_then(|held| held.value.ended.clone()),
        }
        .filter(|ended| ended.person != holder.person);
        let next = if renewed {
            Claim {
                generation,
                holder: Some(Holder {
                    since: previous.as_ref().map_or(holder.since, |had| had.since),
                    ..holder.clone()
                }),
                ended,
            }
        } else {
            Claim {
                generation: generation + 1,
                holder: Some(holder.clone()),
                ended,
            }
        };
        let expect = held.as_ref().map_or(SealedExpect::Absent, |held| {
            SealedExpect::Revision(held.revision)
        });
        match save(
            registry,
            &name(run, CLAIM),
            &next,
            &holder.person,
            expect,
            now,
        ) {
            Ok(_) => {
                if !renewed {
                    drop_stale(registry, run, next.generation).map_err(TakeError::Registry)?;
                }
                clear_wanted(registry, run).map_err(TakeError::Registry)?;
                return Ok(Taken {
                    claim: next,
                    took_over_from: live_other,
                });
            }
            Err(StoreError::Conflict | StoreError::Gone) => {}
            Err(StoreError::Registry(error)) => return Err(TakeError::Registry(error)),
        }
    }
    Err(TakeError::Busy)
}

/// Why a claim was not ended.
#[non_exhaustive]
#[derive(Debug)]
pub enum EndError {
    /// No one holds the Run.
    NotHeld,
    /// The one asking may not end the claim.
    Refused,
    /// Others kept changing the claim; try again.
    Busy,
    /// The Registry failed.
    Registry(io::Error),
}

/// Ends the claim of `run` when `allowed` says the one asking may, raising the generation and
/// dropping the prompts of the claim that ended. `ended` says why and by whom, for the claimant's
/// next read. Returns the holder that went.
///
/// # Errors
///
/// [`EndError`].
pub fn end_claim(
    registry: &dyn RegistryBackend,
    run: &str,
    allowed: &dyn Fn(&Holder) -> bool,
    ended: (ClaimEnd, Option<&str>),
    now: f64,
) -> Result<Holder, EndError> {
    for attempt in 0..TRIES {
        backoff(attempt);
        let Some(held) = read_claim(registry, run).map_err(EndError::Registry)? else {
            return Err(EndError::NotHeld);
        };
        let Some(holder) = held.value.holder.clone() else {
            return Err(EndError::NotHeld);
        };
        if !allowed(&holder) {
            return Err(EndError::Refused);
        }
        match vacate(registry, run, &held, &holder.person, ended, now) {
            Ok(()) => return Ok(holder),
            Err(StoreError::Conflict | StoreError::Gone) => {}
            Err(StoreError::Registry(error)) => return Err(EndError::Registry(error)),
        }
    }
    Err(EndError::Busy)
}

/// Ends generation `generation` of `run`'s claim, if that is still the one standing: the answer
/// to a device that is no longer trusted. A claim that already moved on is left alone. Returns the
/// holder this call ended, none when it did not (so that only one caller audits it).
///
/// # Errors
///
/// The Registry's.
pub fn lapse_claim(
    registry: &dyn RegistryBackend,
    run: &str,
    generation: u64,
    now: f64,
) -> io::Result<Option<Holder>> {
    for attempt in 0..TRIES {
        backoff(attempt);
        let Some(held) = read_claim(registry, run)? else {
            return Ok(None);
        };
        if held.value.generation != generation {
            return Ok(None);
        }
        let Some(holder) = held.value.holder.clone() else {
            return Ok(None);
        };
        match vacate(
            registry,
            run,
            &held,
            "station",
            (ClaimEnd::Expired, None),
            now,
        ) {
            Ok(()) => return Ok(Some(holder)),
            Err(StoreError::Conflict | StoreError::Gone) => {}
            Err(StoreError::Registry(error)) => return Err(error),
        }
    }
    Err(io::Error::other("the claim kept changing"))
}

fn vacate(
    registry: &dyn RegistryBackend,
    run: &str,
    held: &Held<Claim>,
    writer: &str,
    (reason, by): (ClaimEnd, Option<&str>),
    now: f64,
) -> Result<(), StoreError> {
    let next = Claim {
        generation: held.value.generation + 1,
        holder: None,
        ended: held.value.holder.as_ref().map(|had| Ended {
            person: had.person.clone(),
            reason,
            by: by.map(str::to_owned),
            at: now,
        }),
    };
    save(
        registry,
        &name(run, CLAIM),
        &next,
        writer,
        SealedExpect::Revision(held.revision),
        now,
    )?;
    drop_stale(registry, run, next.generation)?;
    Ok(())
}

/// Records that the claimant read the prompts at `now` and holds `capability` on the Run now; a
/// claimant who holds nothing any more is removed, as a release. A read is written only when what
/// the claimant may do changed or the last one is `every` seconds old, so that a claimant who
/// reads often does not make a write each time. Does nothing when `device_of` is no longer the
/// holder. A race with another writer is not retried: the next read does it.
///
/// # Errors
///
/// The Registry's.
pub fn refresh_holder(
    registry: &dyn RegistryBackend,
    run: &str,
    device_of: &Holder,
    capability: Capability,
    (now, every): (f64, f64),
) -> io::Result<()> {
    let Some(held) = read_claim(registry, run)? else {
        return Ok(());
    };
    let Some(holder) = held
        .value
        .holder
        .clone()
        .filter(|had| had.is_device_of(device_of))
    else {
        return Ok(());
    };
    let written = if capability.is_empty() {
        vacate(
            registry,
            run,
            &held,
            &holder.person,
            (ClaimEnd::RightsLost, None),
            now,
        )
    } else {
        if holder.capability == capability && now >= holder.seen && now - holder.seen < every {
            return Ok(());
        }
        let next = Claim {
            generation: held.value.generation,
            holder: Some(Holder {
                capability,
                seen: now,
                ..holder
            }),
            ended: held.value.ended.clone(),
        };
        save(
            registry,
            &name(run, CLAIM),
            &next,
            &next
                .holder
                .as_ref()
                .map_or_else(String::new, |had| had.person.clone()),
            SealedExpect::Revision(held.revision),
            now,
        )
        .map(|_| ())
    };
    match written {
        Ok(()) | Err(StoreError::Conflict | StoreError::Gone) => Ok(()),
        Err(StoreError::Registry(error)) => Err(error),
    }
}

/// Writes what an Agent asked of `run` while no one held it.
///
/// # Errors
///
/// The Registry's.
pub fn store_wanted(
    registry: &dyn RegistryBackend,
    run: &str,
    wanted: &Wanted,
    writer: &str,
    now: f64,
) -> io::Result<()> {
    match save(
        registry,
        &name(run, WANTED),
        wanted,
        writer,
        SealedExpect::Any,
        now,
    ) {
        Ok(_) => Ok(()),
        Err(StoreError::Registry(error)) => Err(error),
        Err(StoreError::Conflict | StoreError::Gone) => Err(io::Error::other("the record changed")),
    }
}

/// What an Agent asked of `run` while no one held it, unless it has lapsed (and then it is gone).
///
/// # Errors
///
/// The Registry's.
pub fn read_wanted(
    registry: &dyn RegistryBackend,
    run: &str,
    now: f64,
) -> io::Result<Option<Wanted>> {
    let Some(held) = load_or_remove::<Wanted>(registry, &name(run, WANTED))? else {
        return Ok(None);
    };
    if now >= held.value.until {
        registry.remove_sealed(&name(run, WANTED))?;
        return Ok(None);
    }
    Ok(Some(held.value))
}

/// Removes what an Agent asked of `run`.
///
/// # Errors
///
/// The Registry's.
pub fn clear_wanted(registry: &dyn RegistryBackend, run: &str) -> io::Result<()> {
    registry.remove_sealed(&name(run, WANTED)).map(|_| ())
}

/// The Runs an Agent waits on a person for, with what it asked: those with a `wanted` that has not
/// lapsed and no holder (a lapsed or a held one is removed or skipped).
///
/// # Errors
///
/// The Registry's.
pub fn wanted_runs(registry: &dyn RegistryBackend, now: f64) -> io::Result<Vec<(String, Wanted)>> {
    let mut found = Vec::new();
    for stored in registry.sealed_names_with_prefix(PREFIX)? {
        let Some(run) = stored
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.strip_suffix("/wanted"))
            .filter(|run| valid_run(run))
        else {
            continue;
        };
        let Some(wanted) = read_wanted(registry, run, now)? else {
            continue;
        };
        let held = read_claim(registry, run)
            .map(|claim| claim.is_some_and(|claim| claim.value.holder.is_some()))
            .unwrap_or(true);
        if !held {
            found.push((run.to_owned(), wanted));
        }
    }
    found.sort_by(|a, b| a.1.at.total_cmp(&b.1.at).then_with(|| a.0.cmp(&b.0)));
    Ok(found)
}

/// Posts `prompt` to `run` as request `request`.
///
/// # Errors
///
/// [`StoreError::Conflict`] when the request ID is taken; the Registry's.
pub fn store_prompt(
    registry: &dyn RegistryBackend,
    run: &str,
    request: &str,
    prompt: &Prompt,
    now: f64,
) -> Result<(), StoreError> {
    save(
        registry,
        &name(run, request),
        prompt,
        &prompt.station,
        SealedExpect::Absent,
        now,
    )
    .map(|_| ())
}

/// The prompt `request` of `run`, whatever its age.
///
/// # Errors
///
/// The Registry's, and `InvalidData` for one that cannot be read.
pub fn read_prompt(
    registry: &dyn RegistryBackend,
    run: &str,
    request: &str,
) -> io::Result<Option<Prompt>> {
    Ok(load::<Prompt>(registry, &name(run, request))?.map(|held| held.value))
}

/// The prompts waiting on `run`, oldest first. One whose time has gone, with its answer, or that
/// cannot be read, is removed and left out.
///
/// # Errors
///
/// The Registry's.
pub fn list_prompts(
    registry: &dyn RegistryBackend,
    run: &str,
    now: f64,
) -> io::Result<Vec<(String, Prompt)>> {
    let prefix = run_prefix(run);
    let mut found = Vec::new();
    for stored in registry.sealed_names_with_prefix(&prefix)? {
        let request = &stored[prefix.len()..];
        if !valid_request(request) {
            continue;
        }
        let Some(held) = load_or_remove::<Prompt>(registry, &stored)? else {
            continue;
        };
        if now >= held.value.until {
            remove_prompt(registry, run, request)?;
            continue;
        }
        found.push((request.to_owned(), held.value));
    }
    found.sort_by(|a, b| {
        a.1.posted
            .total_cmp(&b.1.posted)
            .then_with(|| a.0.cmp(&b.0))
    });
    Ok(found)
}

/// Removes request `request` of `run` and its answer.
///
/// # Errors
///
/// The Registry's.
pub fn remove_prompt(registry: &dyn RegistryBackend, run: &str, request: &str) -> io::Result<()> {
    registry.remove_sealed(&name(run, &format!("{request}/{ANSWER}")))?;
    registry.remove_sealed(&name(run, request))?;
    Ok(())
}

/// Removes the prompts of `run` posted under a generation below `generation`.
fn drop_stale(registry: &dyn RegistryBackend, run: &str, generation: u64) -> io::Result<()> {
    let prefix = run_prefix(run);
    for stored in registry.sealed_names_with_prefix(&prefix)? {
        let request = &stored[prefix.len()..];
        if !valid_request(request) {
            continue;
        }
        let stale = match load::<Prompt>(registry, &stored) {
            Ok(Some(held)) => held.value.generation < generation,
            Ok(None) => false,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => true,
            Err(error) => return Err(error),
        };
        if stale {
            remove_prompt(registry, run, request)?;
        }
    }
    Ok(())
}

/// Writes the answer to request `request` of `run`, once, while its prompt is there and of the
/// answer's generation. An answer already there stands when `stands` says so; one that does not
/// (a signature that does not hold) is replaced by compare and swap, so that a record put in
/// the answer's place cannot keep the real one out.
///
/// # Errors
///
/// [`StoreError::Gone`] when the prompt is gone or of another generation, and also when it went
/// while the answer was written (the answer is removed again); [`StoreError::Conflict`] when a
/// standing answer is already there; the Registry's.
pub fn store_answer(
    registry: &dyn RegistryBackend,
    run: &str,
    request: &str,
    answer: &Answer,
    (writer, now): (&str, f64),
    stands: &dyn Fn(&Answer) -> bool,
) -> Result<(), StoreError> {
    let still_asked = || -> Result<bool, StoreError> {
        Ok(
            match load_or_remove::<Prompt>(registry, &name(run, request))? {
                Some(held) => held.value.generation == answer.generation,
                None => false,
            },
        )
    };
    if !still_asked()? {
        return Err(StoreError::Gone);
    }
    let at = name(run, &format!("{request}/{ANSWER}"));
    for attempt in 0..TRIES {
        backoff(attempt);
        let expect = match load_or_remove::<Answer>(registry, &at)? {
            None => SealedExpect::Absent,
            Some(held) if stands(&held.value) => return Err(StoreError::Conflict),
            Some(held) => SealedExpect::Revision(held.revision),
        };
        match save(registry, &at, answer, writer, expect, now) {
            Ok(_) => {
                if !still_asked()? {
                    registry.remove_sealed(&at)?;
                    return Err(StoreError::Gone);
                }
                return Ok(());
            }
            Err(StoreError::Conflict) => {}
            Err(error) => return Err(error),
        }
    }
    Err(StoreError::Conflict)
}

/// The answer to request `request` of `run`, if there is one; one that cannot be read is removed.
///
/// # Errors
///
/// The Registry's.
pub fn read_answer(
    registry: &dyn RegistryBackend,
    run: &str,
    request: &str,
) -> io::Result<Option<Answer>> {
    Ok(
        load_or_remove::<Answer>(registry, &name(run, &format!("{request}/{ANSWER}")))?
            .map(|held| held.value),
    )
}

/// Removes the answer to request `request` of `run`.
///
/// # Errors
///
/// The Registry's.
pub fn remove_answer(registry: &dyn RegistryBackend, run: &str, request: &str) -> io::Result<()> {
    registry
        .remove_sealed(&name(run, &format!("{request}/{ANSWER}")))
        .map(|_| ())
}

/// How many prompts of `generation` still wait on `run` at `now`: one whose time has gone, or that
/// was posted under another claim, does not count (and the first is removed).
///
/// # Errors
///
/// The Registry's.
pub fn count_prompts(
    registry: &dyn RegistryBackend,
    run: &str,
    generation: u64,
    now: f64,
) -> io::Result<usize> {
    Ok(list_prompts(registry, run, now)?
        .iter()
        .filter(|(_, prompt)| prompt.generation == generation)
        .count())
}

/// Removes every record of `run`: its claim, what was wanted, the prompts and their answers. The
/// Run has ended. Returns how many were removed.
///
/// # Errors
///
/// The Registry's.
pub fn clear_run(registry: &dyn RegistryBackend, run: &str) -> io::Result<usize> {
    let mut removed = 0;
    for stored in registry.sealed_names_with_prefix(&run_prefix(run))? {
        if registry.remove_sealed(&stored)? {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_would_run_into_each_other_are_refused() {
        assert!(valid_run("run-1_a"));
        assert!(!valid_run("run/1"));
        assert!(!valid_run(""));
        assert!(!valid_run(&"a".repeat(65)));
        assert!(valid_request("req-1"));
        assert!(!valid_request("claim"));
        assert!(!valid_request("wanted"));
        assert!(!valid_request("a/answer"));
    }
}
