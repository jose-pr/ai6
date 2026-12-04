//! Bona fides: where a brief came from, and proof that the code a Station loads is genuine.
//!
//! A [`Provenance`] records who asked for a Mission. AI6 sets it at the point of entry from
//! what it authenticated there (the gateway's person, the Source provider and item, the
//! Sleeper, the proposing Agent and Run) and the Registry keeps it apart from the brief
//! record, so a `provenance` field written into a brief file or row is never read. A brief
//! the Registry holds no provenance for was dropped into the queue by hand; the Station that
//! takes it records it as [`Origin::RegistryDrop`]. Anything that can write the Registry's own
//! records can still forge them: the queue is the integration point this distinguishes.

use std::io;

use guatiao::schema::KindBuilder;
use guatiao::{Alloc, FromValue, MapError, Schema, ToValue, Value, ValueError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::store::{Brief, MissionProposal, hex_digest};

/// Who a brief came from.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(guatiao::ToValue, guatiao::FromValue, guatiao::Schema)]
#[map(rename_all = "snake_case")]
pub enum Origin {
    /// A person, through the Universal Exports gateway.
    Operator,
    /// An item at a configured [`Source`](super::sources::Source).
    Source,
    /// An authorized Sleeper's standing order.
    Sleeper,
    /// An Agent's Mission proposal that was approved.
    Proposal,
    /// A brief found in the queue with no provenance: written there by hand or by an
    /// integration that did not go through AI6.
    RegistryDrop,
    /// A Chief of Staff review Headquarters queued for a brief or proposal.
    Review,
}

impl Origin {
    /// The name used in records and on the board: `operator`, `source`, `sleeper`,
    /// `proposal`, `registry_drop`, `review`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Source => "source",
            Self::Sleeper => "sleeper",
            Self::Proposal => "proposal",
            Self::RegistryDrop => "registry_drop",
            Self::Review => "review",
        }
    }
}

impl core::fmt::Display for Origin {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Where a brief came from, recorded by AI6 where the brief entered.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(guatiao::ToValue, guatiao::FromValue, guatiao::Schema)]
#[map(deny_unknown_fields)]
pub struct Provenance {
    /// What kind of entry point accepted the brief.
    pub origin: Origin,
    /// Who asked, as AI6 authenticated it: the person's ID, the Source provider, the
    /// Sleeper's name, the proposing Agent. `None` for a registry drop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<String>,
    /// What identifies the request at its principal: the Source item, the Sleeper
    /// definition's fingerprint, the proposing Run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The Source item's link, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_url: Option<String>,
    /// When the brief was accepted, as Unix seconds.
    pub received_at: i64,
    /// The Station, or `universal-exports` for the gateway, that accepted it.
    pub received_by: String,
    /// `sha256:HEX` of the whole brief record as stored ([`record_digest`]): any change to
    /// it after it was accepted, its Operation, assignment, data or text, drops the
    /// provenance.
    pub digest: String,
}

impl Provenance {
    /// Provenance for `brief` accepted from `origin` by `received_by` at `received_at`
    /// (Unix seconds). The digest is the brief's [`record_digest`]; the Registry takes it
    /// again from the record it stores.
    pub fn new(
        origin: Origin,
        brief: &Brief,
        received_by: impl Into<String>,
        received_at: i64,
    ) -> Self {
        Self {
            origin,
            principal: None,
            reference: None,
            item_url: None,
            received_at,
            received_by: received_by.into(),
            digest: record_digest(brief),
        }
    }

    /// Records who asked.
    #[must_use]
    pub fn with_principal(mut self, principal: impl Into<String>) -> Self {
        self.principal = Some(principal.into());
        self
    }

    /// Records what identifies the request at its principal.
    #[must_use]
    pub fn with_reference(mut self, reference: impl Into<String>) -> Self {
        self.reference = Some(reference.into());
        self
    }

    /// Records the Source item's link.
    #[must_use]
    pub fn with_item_url(mut self, url: Option<String>) -> Self {
        self.item_url = url;
        self
    }

    /// The provenance a Station gives a brief the Registry holds none for.
    pub fn registry_drop(brief: &Brief, station: impl Into<String>, at: i64) -> Self {
        Self::new(Origin::RegistryDrop, brief, station, at)
    }

    /// Whether this provenance was recorded for `brief` as it is now: its record still
    /// hashes to [`Provenance::digest`].
    pub fn matches(&self, brief: &Brief) -> bool {
        self.digest == record_digest(brief)
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        let bounded = |text: &str| text.len() <= 2_048 && !text.chars().any(char::is_control);
        if self.received_by.is_empty()
            || !bounded(&self.received_by)
            || [&self.principal, &self.reference, &self.item_url]
                .into_iter()
                .flatten()
                .any(|text| !bounded(text))
            || !is_digest(&self.digest)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "brief provenance is invalid",
            ));
        }
        Ok(())
    }
}

/// `sha256:HEX` of the brief record without its provenance or the Mission ID and handle the
/// Registry gives it, as canonical JSON: every other field, object keys sorted at every depth,
/// no whitespace. A rename, or a new key for a stored brief, leaves its provenance and
/// clearances valid.
pub fn record_digest(brief: &Brief) -> String {
    let record = Brief {
        provenance: None,
        mission_id: None,
        handle: None,
        ..brief.clone()
    };
    let canonical = super::canonical::to_string(&record).unwrap_or_default();
    format!("sha256:{}", hex_digest(&Sha256::digest(canonical)))
}

fn is_digest(text: &str) -> bool {
    text.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// The current time as Unix seconds, `0` before the epoch.
pub(super) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// The provenance of `brief`, an approved proposal's: the proposing Agent and its Run.
pub(super) fn proposal_provenance(
    proposal: &MissionProposal,
    brief: &Brief,
    received_by: &str,
) -> Provenance {
    Provenance::new(Origin::Proposal, brief, received_by, now_secs())
        .with_principal(proposal.proposer_agent_id.clone())
        .with_reference(proposal.proposer_run_id.to_string())
}

/// Splits what the Registry stores: the brief record without provenance, and the provenance
/// kept beside it, its digest taken from that record.
pub(super) fn seal(brief: &Brief) -> io::Result<(Brief, Option<Provenance>)> {
    let mut record = brief.clone();
    let mut provenance = record.provenance.take();
    if let Some(provenance) = &mut provenance {
        provenance.digest = record_digest(&record);
        provenance.validate()?;
    }
    Ok((record, provenance))
}

/// Joins a stored brief with the provenance kept beside it, dropping any provenance the
/// record itself carried and any kept one that does not match the record.
pub(super) fn unseal(brief: &mut Brief, kept: Option<Provenance>) {
    brief.provenance =
        kept.filter(|provenance| provenance.validate().is_ok() && provenance.matches(brief));
}

/// How a Station treats the provider libraries it finds on its plugin path.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
)]
#[serde(rename_all = "lowercase")]
#[map(rename_all = "lowercase")]
pub enum PluginProfile {
    /// Only a library a pin or publisher accepts loads, and from a copy the Station verified.
    #[schema(label = "Strict: only a library a pin or publisher accepts")]
    Strict,
    /// Every library loads; each one no pin accepts is reported as a weakening.
    #[schema(label = "Report: load all, and report each one no pin accepts")]
    Report,
    /// Libraries load unchecked.
    #[schema(label = "Off: load unchecked")]
    Off,
}

impl PluginProfile {
    /// `strict`, `report` or `off`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Report => "report",
            Self::Off => "off",
        }
    }

    /// The profile a Station uses when none is named: `strict` with a pin set, `report`
    /// without one, so a Station that never pinned anything loads what it did before.
    pub const fn default_for(pins: bool) -> Self {
        if pins { Self::Strict } else { Self::Report }
    }
}

impl core::str::FromStr for PluginProfile {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "strict" => Ok(Self::Strict),
            "report" => Ok(Self::Report),
            "off" => Ok(Self::Off),
            other => Err(format!(
                "plugin profile {other:?} is not strict, report or off"
            )),
        }
    }
}

/// How [`KeepVerified::All`] is written.
const KEEP_EVERY: &str = "none";

/// Which verified copies of provider libraries a host keeps besides the ones it just loaded:
/// `keep_verified` of `[station.plugins]` and `[unex.plugins]`. Default the newest 8 files, by
/// when each was written.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepVerified {
    /// The newest this many; `0` removes every copy the scan did not load. Written as a number.
    Newest(u64),
    /// Every copy, so nothing is removed. Written `none`: no limit.
    All,
}

impl Default for KeepVerified {
    fn default() -> Self {
        Self::Newest(8)
    }
}

impl core::fmt::Display for KeepVerified {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Newest(count) => write!(formatter, "{count}"),
            Self::All => formatter.write_str(KEEP_EVERY),
        }
    }
}

impl core::str::FromStr for KeepVerified {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == KEEP_EVERY {
            return Ok(Self::All);
        }
        text.parse()
            .map(Self::Newest)
            .map_err(|_| format!("keep_verified {text:?} is not a count or \"none\""))
    }
}

impl ToValue for KeepVerified {
    fn to_value_in(&self, alloc: Alloc) -> Result<Value, ValueError> {
        match self {
            Self::Newest(count) => count.to_value_in(alloc),
            Self::All => KEEP_EVERY.to_owned().to_value_in(alloc),
        }
    }
}

impl FromValue for KeepVerified {
    fn from_value(value: &Value) -> Result<Self, MapError> {
        if <&str>::try_from(value).is_ok_and(|text| text == KEEP_EVERY) {
            return Ok(Self::All);
        }
        u64::from_value(value)
            .map(Self::Newest)
            .map_err(|_| MapError::bad_value("a count, 0 or more, or \"none\" for no limit"))
    }
}

impl Schema for KeepVerified {
    fn kind(alloc: Alloc) -> KindBuilder {
        KindBuilder::union_in(
            alloc,
            vec![
                KindBuilder::int_bounds_in(alloc, Some(0), None),
                KindBuilder::enumeration_in(alloc, &[(KEEP_EVERY, "No limit")]),
            ],
        )
    }
}

/// Checks a publisher's Ed25519 signature: `(key, message, signature)`, true when it verifies.
pub type SignatureCheck<'a> = dyn Fn(&PublisherKey, &[u8], &[u8]) -> bool + 'a;

/// An Ed25519 publisher key, written `ed25519:` and 64 hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublisherKey([u8; 32]);

impl PublisherKey {
    /// The key from its 32 bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The 32 key bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl core::str::FromStr for PublisherKey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || "a publisher is \"ed25519:\" and 64 hexadecimal digits".to_owned();
        let hex = text.trim().strip_prefix("ed25519:").ok_or_else(invalid)?;
        if hex.len() != 64 {
            return Err(invalid());
        }
        let mut key = [0u8; 32];
        for (slot, pair) in key.iter_mut().zip(hex.as_bytes().chunks(2)) {
            let pair = core::str::from_utf8(pair).map_err(|_| invalid())?;
            *slot = u8::from_str_radix(pair, 16).map_err(|_| invalid())?;
        }
        Ok(Self(key))
    }
}

impl core::fmt::Display for PublisherKey {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "ed25519:{}", hex_digest(&self.0))
    }
}

impl core::fmt::Debug for PublisherKey {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "PublisherKey({self})")
    }
}

impl Serialize for PublisherKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PublisherKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// What an entry needs before its library loads.
#[non_exhaustive]
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema,
)]
#[serde(rename_all = "lowercase")]
#[map(rename_all = "lowercase")]
pub enum Require {
    /// The pin or the publisher's signature: either suffices.
    #[default]
    Either,
    /// The pin and the publisher's signature.
    Both,
}

/// One library a Station accepts: by its digest, by its publisher's signature, or both.
///
/// A publisher signs [`publisher_message`] for the library's file name and SHA-256 with
/// Ed25519 and ships the 64-byte signature beside it as `FILE.sig`.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct LibraryPin {
    /// The library's file name as it sits on the plugin path (`ai6_claude.dll`).
    pub file: String,
    /// The digest its bytes must have (`sha256:HEX`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[map(as_text)]
    pub pin: Option<coqui_peer::PeerId>,
    /// The key whose signature it must carry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[map(as_text)]
    pub publisher: Option<PublisherKey>,
    /// Whether the pin and the publisher are each enough, or both are needed.
    #[serde(default)]
    #[map(default)]
    pub require: Require,
    /// For a library written in a script: the provider kinds its code may see and call through its host (the
    /// `kind` of each provider it may look up or bind). None by default, so a script reaches no other provider; the
    /// owner widens it here, never the library's own manifest. Ignored for a native library.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[map(default)]
    pub reach: Vec<String>,
}

impl LibraryPin {
    /// Accepts the library `file` whose bytes have the digest `pin`.
    pub fn digest(file: impl Into<String>, pin: coqui_peer::PeerId) -> Self {
        Self {
            file: file.into(),
            pin: Some(pin),
            publisher: None,
            require: Require::Either,
            reach: Vec::new(),
        }
    }

    /// Accepts the library `file` that `publisher` signed.
    pub fn publisher(file: impl Into<String>, publisher: PublisherKey) -> Self {
        Self {
            file: file.into(),
            pin: None,
            publisher: Some(publisher),
            require: Require::Either,
            reach: Vec::new(),
        }
    }

    /// Adds a digest the library may match.
    #[must_use]
    pub fn with_pin(mut self, pin: coqui_peer::PeerId) -> Self {
        self.pin = Some(pin);
        self
    }

    /// Adds a publisher whose signature the library may carry.
    #[must_use]
    pub fn with_publisher(mut self, publisher: PublisherKey) -> Self {
        self.publisher = Some(publisher);
        self
    }

    /// Lets a script library see and call the providers of `kinds` through its host.
    #[must_use]
    pub fn with_reach<I, S>(mut self, kinds: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.reach = kinds.into_iter().map(Into::into).collect();
        self
    }

    /// Needs both the pin and the signature.
    #[must_use]
    pub fn requiring_both(mut self) -> Self {
        self.require = Require::Both;
        self
    }

    fn validate(&self) -> Result<(), String> {
        if self.file.is_empty()
            || self.file.contains(['/', '\\'])
            || self.file.chars().any(char::is_control)
        {
            return Err(format!(
                "library file {:?} must be a file name, not a path",
                self.file
            ));
        }
        match (&self.pin, &self.publisher, self.require) {
            (None, None, _) => Err(format!("library {} names no pin or publisher", self.file)),
            (Some(_), Some(_), _) | (_, _, Require::Either) => Ok(()),
            _ => Err(format!(
                "library {} requires both a pin and a publisher",
                self.file
            )),
        }
    }

    /// Whether `bytes`, with the detached `signature` shipped beside them, satisfy this
    /// entry; `Err` says why not. `verify` checks an Ed25519 signature over a message.
    fn accepts(
        &self,
        bytes: &[u8],
        digest: &[u8; 32],
        signature: Option<&[u8]>,
        verify: &SignatureCheck<'_>,
    ) -> Result<String, String> {
        let pinned = self.pin.map(|pin| {
            let found = match pin.digest() {
                coqui_peer::Digest::Sha256 => coqui_peer::PeerId::from_bytes(*digest),
                other => other.of(bytes),
            };
            if found == pin {
                Ok(format!("pin {pin}"))
            } else {
                Err(format!("expected {pin}, found {found}"))
            }
        });
        let signed = self.publisher.map(|publisher| match signature {
            None => Err(format!(
                "publisher {publisher}: no signature file {}.sig",
                self.file
            )),
            Some(signature)
                if verify(
                    &publisher,
                    &publisher_message(&self.file, digest),
                    signature,
                ) =>
            {
                Ok(format!("publisher {publisher}"))
            }
            Some(_) => Err(format!(
                "publisher {publisher}: the signature does not verify"
            )),
        });
        let outcomes: Vec<Result<String, String>> =
            [pinned, signed].into_iter().flatten().collect();
        let accepted: Vec<&String> = outcomes.iter().filter_map(|o| o.as_ref().ok()).collect();
        let refused: Vec<&String> = outcomes.iter().filter_map(|o| o.as_ref().err()).collect();
        let enough = match self.require {
            Require::Either => !accepted.is_empty(),
            Require::Both => refused.is_empty(),
        };
        if enough {
            Ok(accepted
                .into_iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" and "))
        } else {
            Err(refused
                .into_iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("; "))
        }
    }
}

/// What a pin set says about one library.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinCheck {
    /// An entry accepts it; the text names what held (`pin sha256:..`, `publisher ed25519:..`).
    Accepted(String),
    /// No entry names its file.
    Unpinned,
    /// Entries name it and none accepts it; the text says why, with expected and found
    /// digests or the publisher that did not sign it.
    Refused(String),
}

/// The provider libraries a Station accepts; the profile it loads them under is the host's
/// own ([`PluginProfile`]).
///
/// Built in code with [`PinSet::with_library`], or read from `plugin` records or a
/// `plugins` file in any format (shown in TOML):
///
/// ```toml
/// [[library]]
/// file = "ai6_claude.dll"
/// pin = "sha256:..."
/// [[library]]
/// file = "ai6_codex.dll"
/// publisher = "ed25519:..."   # FILE.sig beside it signs the library's SHA-256
/// ```
///
/// Removing an entry or its publisher is how a library or a key stops being accepted; there
/// is no key server and no revocation list.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, FromValue, Schema)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct PinSet {
    /// The accepted libraries.
    #[serde(default, rename = "library")]
    #[map(default, rename = "library")]
    pub libraries: Vec<LibraryPin>,
}

impl PinSet {
    /// An empty pin set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Accepts one more library.
    #[must_use]
    pub fn with_library(mut self, library: LibraryPin) -> Self {
        self.libraries.push(library);
        self
    }

    /// Reads a pin set document: `cfg`, `toml`, `json`, `yaml` or `yml` by the extension of
    /// `path` (a `.cfg` file's first line may name another), the text being what the file holds.
    ///
    /// # Errors
    ///
    /// Returns the format's error naming the key or position, or names the first entry with no
    /// pin or publisher, a path in place of a file name, or `require = "both"` without both.
    pub fn read(path: &std::path::Path, text: &str) -> Result<Self, String> {
        let pins: Self =
            crate::bootstrap::format::read(path, text).map_err(|error| error.to_string())?;
        pins.validate()?;
        Ok(pins)
    }

    /// Reads the pin set at `path`, in the format its extension names ([`PinSet::read`]);
    /// `None` when there is no file.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read or is not a valid pin set.
    pub fn load(path: &std::path::Path) -> io::Result<Option<Self>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        Self::read(path, &text)
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// The pin set file of `dir`: `plugins.cfg`, `plugins.toml`, `plugins.json`,
    /// `plugins.yaml` or `plugins.yml`, whichever is there; `None` when none is.
    ///
    /// # Errors
    ///
    /// Returns an error naming the files when more than one is there.
    pub fn file_in(dir: &std::path::Path) -> io::Result<Option<std::path::PathBuf>> {
        let found: Vec<_> = crate::bootstrap::format::EXTENSIONS
            .iter()
            .map(|extension| dir.join(format!("plugins.{extension}")))
            .filter(|path| path.is_file())
            .collect();
        match found.len() {
            0 | 1 => Ok(found.into_iter().next()),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{}: are the same pin set; keep one of them",
                    found
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(" and ")
                ),
            )),
        }
    }

    /// Checks every entry.
    ///
    /// # Errors
    ///
    /// Names the first invalid entry.
    pub fn validate(&self) -> Result<(), String> {
        self.libraries.iter().try_for_each(LibraryPin::validate)
    }

    /// Every way this set is weaker than a SHA-256 pin on each library: SHA-1 pins, one line
    /// for each publisher whose signature alone is enough, and one for each script library
    /// allowed to reach other providers. Such an entry admits any file that
    /// key signed for its name, an older vulnerable build included, for as long as the entry
    /// stands, and also with a pin beside it unless it says `require = "both"`.
    pub fn weakenings(&self) -> Vec<String> {
        let mut weakened: Vec<String> = self
            .libraries
            .iter()
            .filter_map(|library| {
                let pin = library.pin?;
                (pin.digest() == coqui_peer::Digest::Sha1)
                    .then(|| format!("library {} is pinned by SHA-1 ({pin})", library.file))
            })
            .collect();
        let mut alone = std::collections::BTreeMap::new();
        for library in &self.libraries {
            if let (Some(publisher), Require::Either) = (library.publisher, library.require) {
                *alone.entry(publisher.to_string()).or_insert(0_usize) += 1;
            }
        }
        weakened.extend(self.libraries.iter().filter_map(|library| {
            let mut reach: Vec<&str> = library.reach.iter().map(String::as_str).collect();
            reach.sort_unstable();
            reach.dedup();
            (!reach.is_empty()).then(|| {
                let secrets = if reach.contains(&"ai6_secret") {
                    ", secrets among them"
                } else {
                    ""
                };
                format!(
                    "library {} may reach the providers of {} through its host{secrets}",
                    library.file,
                    reach.join(", ")
                )
            })
        }));
        weakened.extend(alone.into_iter().map(|(publisher, count)| {
            let libraries = if count == 1 { "library" } else { "libraries" };
            format!(
                "publisher {publisher} alone admits {count} {libraries}: anything it signed loads, older builds included"
            )
        }));
        weakened
    }

    /// The publisher key among those this set names whose signature `signature` is for the
    /// library `file` with SHA-256 `sha256`; `None` when it carries none that verifies. A
    /// signature does not say who made it, so only keys already named here can be recognised.
    #[cfg_attr(not(feature = "daemon"), allow(dead_code))]
    pub(crate) fn publisher_of(
        &self,
        file: &str,
        sha256: &[u8; 32],
        signature: &[u8],
        verify: &SignatureCheck<'_>,
    ) -> Option<PublisherKey> {
        let message = publisher_message(file, sha256);
        self.libraries
            .iter()
            .filter_map(|entry| entry.publisher)
            .find(|key| verify(key, &message, signature))
    }

    /// What the pin set says about the library `file` with these `bytes` and the detached
    /// `signature` found beside it. `verify(key, message, signature)` checks an Ed25519
    /// signature; the message a publisher signs is [`publisher_message`].
    pub fn check(
        &self,
        file: &str,
        bytes: &[u8],
        signature: Option<&[u8]>,
        verify: &SignatureCheck<'_>,
    ) -> PinCheck {
        if self.libraries.iter().all(|entry| entry.file != file) {
            return PinCheck::Unpinned;
        }
        self.check_digested(
            file,
            bytes,
            &Sha256::digest(bytes).into(),
            signature,
            verify,
        )
    }

    /// [`PinSet::check`] for bytes whose SHA-256 the caller already holds as `sha256`: a
    /// provider library is hundreds of megabytes in a debug build, too much to hash twice.
    #[cfg_attr(not(feature = "daemon"), allow(dead_code))]
    pub(crate) fn check_digested(
        &self,
        file: &str,
        bytes: &[u8],
        sha256: &[u8; 32],
        signature: Option<&[u8]>,
        verify: &SignatureCheck<'_>,
    ) -> PinCheck {
        let mut reasons = Vec::new();
        for entry in self.libraries.iter().filter(|entry| entry.file == file) {
            match entry.accepts(bytes, sha256, signature, verify) {
                Ok(held) => return PinCheck::Accepted(held),
                Err(reason) => reasons.push(reason),
            }
        }
        if reasons.is_empty() {
            PinCheck::Unpinned
        } else {
            PinCheck::Refused(reasons.join("; "))
        }
    }

    /// The kinds the owner approved a script library to reach: those of the entry that accepts it, sorted and
    /// without repeats; none when no entry does.
    #[cfg_attr(not(feature = "daemon"), allow(dead_code))]
    pub(crate) fn reach_digested(
        &self,
        file: &str,
        sha256: &[u8; 32],
        signature: Option<&[u8]>,
        verify: &SignatureCheck<'_>,
    ) -> Vec<String> {
        let mut reach: Vec<String> = self
            .libraries
            .iter()
            .filter(|entry| entry.file == file)
            .find(|entry| entry.accepts(&[], sha256, signature, verify).is_ok())
            .map(|entry| entry.reach.clone())
            .unwrap_or_default();
        reach.sort();
        reach.dedup();
        reach
    }
}

/// Tags the message a publisher signs, so a signature over it means nothing else.
pub const PUBLISHER_MESSAGE_TAG: &[u8] = b"ai6-provider-library-v1\0";

/// What a publisher signs for the library `file` whose SHA-256 is `digest`:
/// [`PUBLISHER_MESSAGE_TAG`], the file name, a NUL, then the 32 digest bytes. The name binds
/// the signature to the slot it was made for, so a library signed as one provider cannot be
/// renamed into another's; a file name holds no NUL, so the framing is unambiguous.
pub fn publisher_message(file: &str, digest: &[u8; 32]) -> Vec<u8> {
    let mut message =
        Vec::with_capacity(PUBLISHER_MESSAGE_TAG.len() + file.len() + 1 + digest.len());
    message.extend_from_slice(PUBLISHER_MESSAGE_TAG);
    message.extend_from_slice(file.as_bytes());
    message.push(0);
    message.extend_from_slice(digest);
    message
}

/// The `sha256:HEX` pin of a library's bytes, as [`LibraryPin::digest`] takes it.
pub fn library_pin(bytes: &[u8]) -> coqui_peer::PeerId {
    coqui_peer::PeerId::of(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::suite::{Store, backend_tests, brief};

    fn read_toml(text: &str) -> Result<PinSet, String> {
        PinSet::read(std::path::Path::new("plugins.toml"), text)
    }

    #[test]
    fn a_pin_set_reads_the_same_from_every_format() {
        let key = format!("ed25519:{}", "ab".repeat(32));
        let pin = format!("sha256:{}", "0".repeat(64));
        let toml = format!(
            "[[library]]\nfile = \"a.so\"\npin = \"{pin}\"\n\
             [[library]]\nfile = \"b.so\"\npublisher = \"{key}\"\n"
        );
        let json = format!(
            r#"{{"library":[{{"file":"a.so","pin":"{pin}"}},{{"file":"b.so","publisher":"{key}"}}]}}"#
        );
        let yaml = format!(
            "library:\n  - file: a.so\n    pin: {pin}\n  - file: b.so\n    publisher: {key}\n"
        );
        let directory = tempfile::tempdir().unwrap();
        let read = |name: &str, text: &str| {
            let path = directory.path().join(name);
            std::fs::write(&path, text).unwrap();
            PinSet::load(&path).unwrap().unwrap()
        };
        let expected = read("plugins.toml", &toml);
        assert_eq!(expected.libraries.len(), 2);
        assert_eq!(read("plugins.json", &json), expected);
        assert_eq!(read("plugins.yaml", &yaml), expected);
        assert_eq!(read("plugins.yml", &yaml), expected);
        assert_eq!(read("plugins.cfg", &format!("#!json\n{json}")), expected);
        assert_eq!(read("plugins.cfg", &toml), expected);
        std::fs::write(
            directory.path().join("bad.json"),
            r#"{"library":[{"file":"a.so"}]}"#,
        )
        .unwrap();
        assert!(PinSet::load(&directory.path().join("bad.json")).is_err());
    }

    #[test]
    fn the_default_pin_file_may_be_in_any_format_but_only_one() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(PinSet::file_in(directory.path()).unwrap(), None);
        std::fs::write(directory.path().join("plugins.yaml"), "library: []\n").unwrap();
        assert_eq!(
            PinSet::file_in(directory.path()).unwrap(),
            Some(directory.path().join("plugins.yaml"))
        );
        std::fs::write(directory.path().join("plugins.json"), "{}").unwrap();
        let refused = PinSet::file_in(directory.path()).unwrap_err().to_string();
        assert!(
            refused.contains("plugins.json") && refused.contains("plugins.yaml"),
            "{refused}"
        );
    }

    backend_tests!(
        provenance_is_kept_apart_from_the_brief_through_the_queue,
        a_dropped_brief_never_carries_the_provenance_it_claims,
        a_brief_edited_after_it_was_sealed_is_a_registry_drop,
        a_finished_brief_dropped_again_does_not_reuse_its_provenance,
    );

    fn operator(brief: &Brief) -> Provenance {
        Provenance::new(Origin::Operator, brief, "universal-exports", 1_792_922_400)
            .with_principal("person-m")
    }

    fn provenance_is_kept_apart_from_the_brief_through_the_queue(store: &dyn Store) {
        let registry = store.handle();
        let mut asked = brief("asked");
        asked.provenance = Some(operator(&asked));
        registry.submit_brief(&asked).unwrap();
        registry.submit_brief(&brief("unattributed")).unwrap();

        let queued = registry.list_new().unwrap();
        let find = |id: &str| queued.iter().find(|brief| brief.id == id).unwrap();
        assert_eq!(find("asked").provenance, asked.provenance);
        assert_eq!(find("unattributed").provenance, None);

        let claimed = registry.claim_new(Some(&asked.key())).unwrap().unwrap();
        assert_eq!(claimed.provenance, asked.provenance);
        assert_eq!(
            registry
                .read_claimed(&asked.key())
                .unwrap()
                .unwrap()
                .provenance,
            asked.provenance,
            "a claimed brief keeps it for the Station that runs it"
        );
    }

    fn a_dropped_brief_never_carries_the_provenance_it_claims(store: &dyn Store) {
        let registry = store.handle();
        let mut forged = brief("forged");
        forged.provenance = Some(operator(&forged));
        registry.drop_brief(&forged.key(), &serde_json::to_string(&forged).unwrap());

        let queued = registry.list_new().unwrap();
        assert_eq!(queued.len(), 1, "a drop is a valid way in");
        assert_eq!(
            queued[0].provenance, None,
            "its own provenance field is not read"
        );
        let claimed = registry.claim_new(None).unwrap().unwrap();
        assert_eq!(claimed.provenance, None);
    }

    fn a_brief_edited_after_it_was_sealed_is_a_registry_drop(store: &dyn Store) {
        let registry = store.handle();
        let mut asked = brief("asked");
        asked.operation = Some("G".to_owned());
        asked.provenance = Some(operator(&asked));
        registry.submit_brief(&asked).unwrap();
        assert!(registry.list_new().unwrap()[0].provenance.is_some());

        // The same text, aimed at another Operation and carrying exposure data of its own.
        let mut edited = Brief {
            provenance: None,
            ..asked.clone()
        };
        edited.operation = Some("H".to_owned());
        edited.data.exposure = Some(Vec::new());
        registry.drop_brief(&asked.key(), &serde_json::to_string(&edited).unwrap());
        let queued = registry.list_new().unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].operation.as_deref(), Some("H"));
        assert_eq!(queued[0].provenance, None, "the edit drops the origin");
    }

    fn a_finished_brief_dropped_again_does_not_reuse_its_provenance(store: &dyn Store) {
        let registry = store.handle();
        let mut asked = brief("replayed");
        asked.provenance = Some(operator(&asked));
        registry.submit_brief(&asked).unwrap();
        let claimed = registry.claim_new(None).unwrap().unwrap();
        assert!(claimed.provenance.is_some());
        registry
            .finish(
                &claimed,
                &crate::MissionOutcome::bare(true),
                true,
                None,
                None,
            )
            .unwrap();

        let record = Brief {
            provenance: None,
            ..asked.clone()
        };
        registry.drop_brief(&asked.key(), &serde_json::to_string(&record).unwrap());
        let queued = registry.list_new().unwrap();
        assert_eq!(queued.len(), 1, "the same record, queued again by hand");
        assert_eq!(
            queued[0].provenance, None,
            "a finished brief's origin is spent"
        );
    }

    #[test]
    fn the_record_digest_covers_every_field_and_ignores_key_order() {
        let base = brief("d");
        let digest = record_digest(&base);
        assert!(is_digest(&digest));
        for edit in [
            |brief: &mut Brief| brief.operation = Some("H".to_owned()),
            |brief: &mut Brief| brief.agent = Some("008".to_owned()),
            |brief: &mut Brief| brief.role = Some("r".to_owned()),
            |brief: &mut Brief| brief.stations = vec!["s".to_owned()],
            |brief: &mut Brief| brief.url = Some("https://example.invalid".to_owned()),
            |brief: &mut Brief| {
                brief.data.exposure = Some(Vec::new());
            },
            |brief: &mut Brief| brief.title.push('!'),
        ] {
            let mut edited = base.clone();
            edit(&mut edited);
            assert_ne!(record_digest(&edited), digest);
        }
        let mut with_data = base.clone();
        with_data.data.extras.insert(
            "x".to_owned(),
            serde_json::from_str::<crate::Opaque>(r#"{"b": 1, "a": 2}"#).unwrap(),
        );
        let reordered: Brief = serde_json::from_str(
            &serde_json::to_string(&with_data)
                .unwrap()
                .replace(r#"{"b":1,"a":2}"#, r#"{"a":2,"b":1}"#),
        )
        .unwrap();
        assert_eq!(record_digest(&reordered), record_digest(&with_data));
    }

    #[test]
    fn record_digests_are_the_recorded_ones() {
        let mut text = String::new();
        let mut note = |name: &str, brief: &Brief| {
            text.push_str(&format!("{name} {}\n", record_digest(brief)));
        };
        let base = brief("d");
        note("base", &base);
        let mut rich = base.clone();
        rich.title = "t\u{e9}\"\\n<&>\u{1f600}".to_owned();
        rich.stations = vec!["s2".to_owned(), "s1".to_owned()];
        rich.operation = Some("G".to_owned());
        rich.url = Some("https://example.invalid/a?b=c&d".to_owned());
        rich.data.exposure = Some(Vec::new());
        for (key, json) in [
            (
                "nested",
                r#"{"b": {"z": 1, "a": [3, {"y": null, "x": 2.5}]}, "a": 2}"#,
            ),
            (
                "numbers",
                r#"{"i": -7, "f": 1.0e21, "s": 0.1, "big": 18446744073709551615}"#,
            ),
            ("scalars", r#"[true, false, null, "x"]"#),
            ("text", r#""café \u0001  ""#),
        ] {
            rich.data.extras.insert(
                key.to_owned(),
                serde_json::from_str::<crate::Opaque>(json).unwrap(),
            );
        }
        note("rich", &rich);
        let mut sealed = rich.clone();
        sealed.mission_id = Some("m".to_owned());
        sealed.handle = Some("h".to_owned());
        sealed.provenance = Some(operator(&sealed));
        note("sealed", &sealed);
        crate::golden::check("bona_fides_digests.txt", &text);
    }

    #[test]
    fn a_record_s_own_provenance_is_never_read_and_a_kept_one_must_match_the_text() {
        let mut forged = brief("forged");
        forged.provenance = Some(
            Provenance::new(Origin::Operator, &forged, "universal-exports", 1).with_principal("m"),
        );
        let kept = forged.provenance.clone();
        let mut dropped = forged.clone();
        unseal(&mut dropped, None);
        assert_eq!(
            dropped.provenance, None,
            "the record's own field is not trusted"
        );

        let mut genuine = forged.clone();
        unseal(&mut genuine, kept.clone());
        assert_eq!(genuine.provenance, kept);

        let mut edited = forged;
        edited.body.push_str(" and something else");
        unseal(&mut edited, kept);
        assert_eq!(edited.provenance, None, "edited text loses its provenance");
    }

    #[test]
    fn a_library_pin_is_the_sha256_text_of_its_bytes() {
        let bytes = b"provider library";
        assert_eq!(
            library_pin(bytes).to_string(),
            format!("sha256:{}", hex_digest(&Sha256::digest(bytes)))
        );
    }

    #[test]
    fn a_script_library_allowed_to_reach_other_providers_is_a_weakening() {
        let pins = read_toml(&format!(
            "[[library]]
file = \"plain.guatiao\"
pin = \"sha256:{}\"
             [[library]]
file = \"reads.guatiao\"
pin = \"sha256:{}\"
reach = [\"ai6_source\"]
             [[library]]
file = \"keeps.guatiao\"
pin = \"sha256:{}\"
reach = [\"ai6_secret\", \"ai6_source\"]
",
            "0".repeat(64),
            "1".repeat(64),
            "2".repeat(64),
        ))
        .unwrap();
        let lines = pins.weakenings();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines.iter().any(|line| line.contains("reads.guatiao")
                && line.contains("ai6_source")
                && !line.contains("secrets")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("keeps.guatiao")
                && line.contains("ai6_secret")
                && line.contains("secrets among them")),
            "{lines:?}"
        );
        assert!(
            lines.iter().all(|line| !line.contains("plain.guatiao")),
            "a library with no reach weakens nothing"
        );
    }

    #[test]
    fn a_pin_set_reads_from_toml_and_refuses_entries_that_accept_nothing() {
        let key = format!("ed25519:{}", "ab".repeat(32));
        let pins = read_toml(&format!(
            "[[library]]\nfile = \"a.so\"\npin = \"sha256:{}\"\n\
             [[library]]\nfile = \"b.so\"\npublisher = \"{key}\"\n\
             [[library]]\nfile = \"c.so\"\npin = \"sha1:{}\"\npublisher = \"{key}\"\nrequire = \"both\"\n",
            "0".repeat(64),
            "1".repeat(40),
        ))
        .unwrap();
        assert_eq!(pins.libraries.len(), 3);
        assert_eq!(pins.libraries[1].publisher.unwrap().to_string(), key);
        assert_eq!(pins.libraries[2].require, Require::Both);
        assert_eq!(
            pins.weakenings()
                .iter()
                .filter(|line| line.contains("SHA-1"))
                .count(),
            1,
            "a SHA-1 pin is reported"
        );

        for refused in [
            "[[library]]\nfile = \"a.so\"\n",
            "[[library]]\nfile = \"dir/a.so\"\npin = \"sha256:00\"\n",
            &format!("[[library]]\nfile = \"a.so\"\npublisher = \"{key}\"\nrequire = \"both\"\n"),
            "[[library]]\nfile = \"a.so\"\npublisher = \"ed25519:short\"\n",
            "[[library]]\nfile = \"a.so\"\npin = \"md5:00\"\n",
            "profile = \"lenient\"\n",
        ] {
            assert!(read_toml(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_publisher_whose_signature_alone_is_enough_is_a_weakening_and_both_is_not() {
        let pin = library_pin(b"bytes");
        let key = PublisherKey::from_bytes([1; 32]);
        let other = PublisherKey::from_bytes([2; 32]);

        let alone = PinSet::new()
            .with_library(LibraryPin::publisher("a.so", key))
            .with_library(LibraryPin::publisher("b.so", key))
            .with_library(LibraryPin::publisher("c.so", other));
        assert_eq!(
            alone.weakenings(),
            [
                format!(
                    "publisher {key} alone admits 2 libraries: anything it signed loads, older builds included"
                ),
                format!(
                    "publisher {other} alone admits 1 library: anything it signed loads, older builds included"
                ),
            ]
        );

        // Beside a pin, the signature alone still loads a file the pin would refuse.
        let either =
            PinSet::new().with_library(LibraryPin::digest("a.so", pin).with_publisher(key));
        assert_eq!(either.weakenings().len(), 1, "{:?}", either.weakenings());

        let both = PinSet::new().with_library(
            LibraryPin::digest("a.so", pin)
                .with_publisher(key)
                .requiring_both(),
        );
        assert_eq!(both.weakenings(), Vec::<String>::new());
        let digest = PinSet::new().with_library(LibraryPin::digest("a.so", pin));
        assert_eq!(digest.weakenings(), Vec::<String>::new());
    }

    #[test]
    fn keep_verified_reads_a_count_or_none_and_round_trips_through_its_text() {
        #[derive(guatiao::FromValue)]
        struct Table {
            keep_verified: KeepVerified,
        }
        let read = |text: &str| {
            crate::directorates::m::records::from_toml::<Table>(text)
                .map(|table| table.keep_verified)
        };
        assert_eq!(KeepVerified::default(), KeepVerified::Newest(8));
        assert_eq!(read("keep_verified = 3").unwrap(), KeepVerified::Newest(3));
        assert_eq!(read("keep_verified = 0").unwrap(), KeepVerified::Newest(0));
        assert_eq!(read("keep_verified = \"none\"").unwrap(), KeepVerified::All);
        for refused in [
            "keep_verified = -1",
            "keep_verified = \"all\"",
            "keep_verified = 1.5",
        ] {
            assert!(read(refused).is_err(), "{refused}");
        }
        for keep in [
            KeepVerified::Newest(0),
            KeepVerified::Newest(8),
            KeepVerified::All,
        ] {
            assert_eq!(keep.to_string().parse::<KeepVerified>(), Ok(keep));
        }
    }

    #[test]
    fn a_pin_set_accepts_by_pin_or_publisher_and_says_why_it_refuses() {
        let bytes = b"library bytes";
        let other = b"other bytes";
        let key = PublisherKey::from_bytes([7; 32]);
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        // A fake verifier: "good" signs the framed message for b.so or c.so, nothing else.
        let signed = |_: &PublisherKey, message: &[u8], signature: &[u8]| {
            signature == b"good"
                && (message == publisher_message("b.so", &digest)
                    || message == publisher_message("c.so", &digest))
        };
        let pins = PinSet::new()
            .with_library(LibraryPin::digest("a.so", library_pin(bytes)))
            .with_library(LibraryPin::publisher("b.so", key))
            .with_library(
                LibraryPin::digest("c.so", library_pin(bytes))
                    .with_publisher(key)
                    .requiring_both(),
            );
        assert!(matches!(
            pins.check("a.so", bytes, None, &signed),
            PinCheck::Accepted(_)
        ));
        assert_eq!(pins.check("z.so", bytes, None, &signed), PinCheck::Unpinned);
        let PinCheck::Refused(why) = pins.check("a.so", other, None, &signed) else {
            panic!("a changed library is refused");
        };
        assert!(why.contains(&format!(
            "expected {}, found {}",
            library_pin(bytes),
            library_pin(other)
        )));
        assert_eq!(
            pins.check("b.so", bytes, Some(b"good"), &signed),
            PinCheck::Accepted(format!("publisher {key}"))
        );
        assert!(matches!(
            pins.check("b.so", bytes, None, &signed),
            PinCheck::Refused(why) if why.contains("no signature file b.so.sig")
        ));
        assert!(matches!(
            pins.check("c.so", bytes, Some(b"bad"), &signed),
            PinCheck::Refused(why) if why.contains(&format!("publisher {key}"))
        ));
        assert!(matches!(
            pins.check("c.so", bytes, Some(b"good"), &signed),
            PinCheck::Accepted(held) if held.contains(" and ")
        ));
    }

    #[test]
    fn origins_have_stable_names() {
        assert_eq!(
            serde_json::to_value(Origin::RegistryDrop).unwrap(),
            "registry_drop"
        );
        assert_eq!(Origin::Operator.to_string(), "operator");
    }
}
