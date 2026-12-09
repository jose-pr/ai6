//! A Station's side of a Run's secret prompts: who holds them, and the carrying of a prompt to
//! that person and of their answer back.
//!
//! The relay reads and writes the Registry records `ai6::directorates::q::sealing::prompts` names
//! and nothing else; it keeps no state of a claim, so a Station that restarts, and a gateway that
//! answers, find the same claim. It never reads a message it carries: it holds a schema and the
//! ciphertext of a value sealed to a key only the receiver holds. What it does check is what a
//! pipe could forge: the device certificate of the claimant at every read, and the claimant's
//! signature on every answer.

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;

use crate::directorates::q::sealing::prompts::{
    self, Answer, Prompt, StoreError, Wanted, valid_request, valid_run,
};
use crate::directorates::q::sealing::{
    DeviceIdentity, Marks, StationCertificate, Trust, prompt_answer_message, verify_device,
};
use crate::directorates::registry::backend::RegistryBackend;
use crate::station::limits::SecretPromptLimits;
use crate::wire::secret_prompts::{AcpMessage, Capability, PromptKind};

/// Why a prompt was not carried.
#[non_exhaustive]
#[derive(Debug)]
pub enum RelayError {
    /// The Run's ID is no name a record can have.
    InvalidRun,
    /// No one holds the Run's prompts, or the device that did is no longer trusted.
    Unclaimed,
    /// Someone holds the Run's prompts: what was asked of no one has an answerer now.
    Claimed,
    /// The claimant does not hold the action that answers a prompt of this kind.
    NotAllowed(PromptKind),
    /// The message is longer than `[secret_prompts] message_bytes`.
    TooLarge,
    /// The Run already has `[secret_prompts] pending_per_run` prompts waiting.
    TooManyPending,
    /// The claim the prompt was posted under ended while it waited: released, taken over, or the
    /// device's certificate ran out.
    ClaimEnded,
    /// The Run ended, or has no record.
    RunEnded,
    /// The Registry failed.
    Registry(io::Error),
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRun => f.write_str("the Run's ID is no name a prompt record can have"),
            Self::Unclaimed => f.write_str("no one holds this Run's secret prompts"),
            Self::Claimed => f.write_str("someone holds this Run's secret prompts"),
            Self::NotAllowed(kind) => write!(
                f,
                "the claimant does not hold {}, which answers this prompt",
                kind.action()
            ),
            Self::TooLarge => {
                f.write_str("the message is longer than station.secret_prompts.message_bytes")
            }
            Self::TooManyPending => f.write_str(
                "the Run already has station.secret_prompts.pending_per_run prompts waiting",
            ),
            Self::ClaimEnded => f.write_str("the claim the prompt was posted under ended"),
            Self::RunEnded => f.write_str("the Run ended"),
            Self::Registry(error) => write!(f, "the Registry failed: {error}"),
        }
    }
}

impl std::error::Error for RelayError {}

impl From<io::Error> for RelayError {
    fn from(error: io::Error) -> Self {
        Self::Registry(error)
    }
}

/// The claim on a Run's prompts, once its device's certificate chain was checked.
#[derive(Debug, Clone)]
pub struct ActiveClaim {
    /// The claim's generation: a session is opened on it.
    pub generation: u64,
    /// The claimant's person ID.
    pub person: String,
    /// The claimant's device, as its certificate vouches for it.
    pub device: DeviceIdentity,
    /// What the claimant may answer, as the gateway last found.
    pub capability: Capability,
    /// When the claim was made, Unix seconds.
    pub since: f64,
    /// When the claimant last read the prompts, Unix seconds.
    pub seen: f64,
}

/// A Station's relay of a Run's secret prompts.
pub struct PromptRelay {
    registry: Arc<dyn RegistryBackend>,
    trust: Arc<Trust>,
    marks: Arc<Marks>,
    station: String,
    certificate: StationCertificate,
    limits: SecretPromptLimits,
    clock: Arc<dyn Fn() -> f64 + Send + Sync>,
}

/// Builds a [`PromptRelay`].
pub struct PromptRelayBuilder {
    relay: PromptRelay,
}

impl PromptRelayBuilder {
    /// The `[secret_prompts]` table of the `station` record; the defaults without it.
    #[must_use]
    pub fn limits(mut self, limits: SecretPromptLimits) -> Self {
        self.relay.limits = limits;
        self
    }

    /// The clock, in Unix seconds; the system's without it.
    #[must_use]
    pub fn clock(mut self, clock: impl Fn() -> f64 + Send + Sync + 'static) -> Self {
        self.relay.clock = Arc::new(clock);
        self
    }

    /// The relay.
    #[must_use]
    pub fn build(self) -> PromptRelay {
        self.relay
    }
}

fn system_time() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

impl PromptRelay {
    /// A relay for `station`, whose prompts carry `certificate`, verifying device certificates
    /// against `trust` and keeping what it accepted in `marks`.
    #[must_use]
    pub fn builder(
        registry: Arc<dyn RegistryBackend>,
        trust: Arc<Trust>,
        marks: Arc<Marks>,
        station: impl Into<String>,
        certificate: StationCertificate,
    ) -> PromptRelayBuilder {
        PromptRelayBuilder {
            relay: Self {
                registry,
                trust,
                marks,
                station: station.into(),
                certificate,
                limits: SecretPromptLimits::default(),
                clock: Arc::new(system_time),
            },
        }
    }

    fn now(&self) -> f64 {
        (self.clock)()
    }

    fn run_name<'a>(&self, run_id: &'a str) -> Result<&'a str, RelayError> {
        if valid_run(run_id) {
            Ok(run_id)
        } else {
            Err(RelayError::InvalidRun)
        }
    }

    /// Who holds `run_id`'s prompts, when their device's certificate chain still holds: checked
    /// against the root this Station pins at every call, with the revocations of the Registry. A
    /// claim whose device no longer holds, or names another person than its certificate does, is
    /// ended here, and answered as none.
    ///
    /// # Errors
    ///
    /// [`RelayError::InvalidRun`], [`RelayError::Registry`].
    pub fn claim(&self, run_id: &str) -> Result<Option<ActiveClaim>, RelayError> {
        let run = self.run_name(run_id)?;
        let now = self.now();
        let Some(held) = prompts::read_claim(self.registry.as_ref(), run)? else {
            return Ok(None);
        };
        let generation = held.value.generation;
        let Some(holder) = held.value.holder else {
            return Ok(None);
        };
        self.trust
            .refresh_revocations(self.registry.as_ref(), now)
            .map_err(|error| io::Error::other(error.to_string()))?;
        match verify_device(&self.trust, &self.marks, &holder.chain, now) {
            Ok(device) if device.person == holder.person => Ok(Some(ActiveClaim {
                generation,
                person: holder.person,
                device,
                capability: holder.capability,
                since: holder.since,
                seen: holder.seen,
            })),
            _ => {
                prompts::lapse_claim(self.registry.as_ref(), run, generation, now)?;
                Ok(None)
            }
        }
    }

    /// Whether the claimant read the prompts within `[secret_prompts] presence` seconds.
    #[must_use]
    pub fn attended(&self, claim: &ActiveClaim) -> bool {
        self.now() - claim.seen <= self.limits.presence.0.as_secs_f64()
    }

    /// Records that an Agent asked for a secret and no one held the Run, so the gateway lists the
    /// Run for a person to claim. It lapses after `[secret_prompts] longest_wait`.
    ///
    /// # Errors
    ///
    /// [`RelayError::Claimed`] when someone holds the Run now; [`RelayError::TooLarge`];
    /// [`RelayError::InvalidRun`], [`RelayError::Registry`].
    pub fn wanted(&self, run_id: &str, message: AcpMessage) -> Result<(), RelayError> {
        let run = self.run_name(run_id)?;
        if !self.limits.message_bytes.allows(message.len()) {
            return Err(RelayError::TooLarge);
        }
        if self.claim(run)?.is_some() {
            return Err(RelayError::Claimed);
        }
        let now = self.now();
        let wanted = Wanted {
            at: now,
            until: now + self.limits.longest_wait.0.as_secs_f64(),
            message,
        };
        prompts::store_wanted(self.registry.as_ref(), run, &wanted, &self.station, now)?;
        Ok(())
    }

    /// Posts `message` of `kind` to the Run's claimant and waits for the device's answer, reading
    /// the Registry every `[secret_prompts] poll` seconds: at most `wait`, and never past
    /// `[secret_prompts] longest_wait`. Returns the answer, a message the claimant's device
    /// signed, or `None` when the wait ran out, and then the prompt is gone. This blocks its
    /// thread; a caller on an async runtime runs it in `spawn_blocking`.
    ///
    /// # Errors
    ///
    /// [`RelayError::Unclaimed`] with no claimant; [`RelayError::NotAllowed`] when the claimant
    /// does not hold the action that answers `kind`; [`RelayError::ClaimEnded`] when the claim
    /// changed while it waited; [`RelayError::RunEnded`] when the Run ended; [`RelayError::TooLarge`],
    /// [`RelayError::TooManyPending`], [`RelayError::InvalidRun`] and [`RelayError::Registry`].
    pub fn post(
        &self,
        run_id: &str,
        kind: PromptKind,
        message: AcpMessage,
        wait: Duration,
    ) -> Result<Option<AcpMessage>, RelayError> {
        let run = self.run_name(run_id)?;
        if !self.limits.message_bytes.allows(message.len()) {
            return Err(RelayError::TooLarge);
        }
        self.require_live(run)?;
        let claim = self.claim(run)?.ok_or(RelayError::Unclaimed)?;
        if !claim.capability.allows(kind) {
            return Err(RelayError::NotAllowed(kind));
        }
        let now = self.now();
        let waits = wait.min(self.limits.longest_wait.0);
        if !self
            .limits
            .pending_per_run
            .allows(prompts::count_prompts(self.registry.as_ref(), run)? + 1)
        {
            return Err(RelayError::TooManyPending);
        }
        let request = uuid::Uuid::new_v4().to_string();
        debug_assert!(valid_request(&request));
        let prompt = Prompt {
            kind,
            station: self.station.clone(),
            certificate: self.certificate.clone(),
            message,
            generation: claim.generation,
            posted: now,
            until: now + waits.as_secs_f64(),
        };
        match prompts::store_prompt(self.registry.as_ref(), run, &request, &prompt, now) {
            Ok(()) => {}
            Err(StoreError::Conflict) => {
                return Err(RelayError::Registry(io::Error::other(
                    "a prompt of that ID is already posted",
                )));
            }
            Err(StoreError::Registry(error)) => return Err(RelayError::Registry(error)),
        }
        let outcome = self.wait_for(run, &request, &claim, waits);
        // Whatever came of it, the prompt and any answer to it are not left behind.
        let cleaned = prompts::remove_prompt(self.registry.as_ref(), run, &request);
        let answer = outcome?;
        cleaned?;
        Ok(answer)
    }

    fn wait_for(
        &self,
        run: &str,
        request: &str,
        claim: &ActiveClaim,
        wait: Duration,
    ) -> Result<Option<AcpMessage>, RelayError> {
        let started = Instant::now();
        let poll = self.limits.poll.0;
        loop {
            if let Some(answer) = prompts::read_answer(self.registry.as_ref(), run, request)? {
                if self.signed_by(claim, run, request, &answer) {
                    return Ok(Some(answer.answer));
                }
                // An answer the claimant's device did not sign is no answer: a record only a
                // writer of the Registry could have made. The device may still answer.
                prompts::remove_answer(self.registry.as_ref(), run, request)?;
            }
            self.require_live(run)?;
            match self.claim(run)? {
                Some(now_claim) if now_claim.generation == claim.generation => {}
                _ => return Err(RelayError::ClaimEnded),
            }
            let left = wait.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(poll.min(left));
        }
    }

    fn signed_by(&self, claim: &ActiveClaim, run: &str, request: &str, answer: &Answer) -> bool {
        let Ok(signature) =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&answer.signature)
        else {
            return false;
        };
        claim.device.key.verify(
            &prompt_answer_message(run, request, answer.answer.as_str()),
            &signature,
        )
    }

    /// Errors with [`RelayError::RunEnded`] when the Run is closed or has no record, and then
    /// removes everything kept of its prompts.
    fn require_live(&self, run: &str) -> Result<(), RelayError> {
        let live = self
            .registry
            .run(run)?
            .is_some_and(|record| !record.status.is_closed());
        if live {
            return Ok(());
        }
        self.end_run(run)?;
        Err(RelayError::RunEnded)
    }

    /// Removes everything kept of `run_id`'s prompts: its claim, what was wanted, the prompts and
    /// their answers. Call it when the Run ends, however it ends.
    ///
    /// # Errors
    ///
    /// [`RelayError::InvalidRun`], [`RelayError::Registry`].
    pub fn end_run(&self, run_id: &str) -> Result<(), RelayError> {
        let run = self.run_name(run_id)?;
        prompts::clear_run(self.registry.as_ref(), run)?;
        Ok(())
    }
}
