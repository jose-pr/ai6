//! The Station's relay of a Run's secret prompts, against a Registry on disk and a stand-in device.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;

use super::{PromptRelay, RelayError};
use crate::directorates::q::sealing::prompts::{
    self, Answer, Holder, TakeError, Wanted, read_claim,
};
use crate::directorates::q::sealing::{
    Certificate, DeviceChain, Marks, PromptKey, Purpose, Signer, SigningKey, StationCertificate,
    Trust, prompt_answer_message,
};
use crate::directorates::registry::backend::*;
use crate::directorates::registry::runs::{NewRun, RunStatus, RunUpdate};
use crate::station::limits::SecretPromptLimits;
use crate::wire::secret_prompts::{AcpMessage, Capability, PromptKind};

const RUN: &str = "run-1";

struct Rig {
    _directory: tempfile::TempDir,
    registry: Arc<dyn RegistryBackend>,
    gateway: Signer,
    relay: Arc<PromptRelay>,
    fence: u64,
    clock: Arc<Mutex<f64>>,
}

fn real_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

fn url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn rig(limits: SecretPromptLimits) -> Rig {
    let directory = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(crate::FileRegistry::open(directory.path()));
    let opened = registry
        .open_run(
            NewRun::builder(RUN, "mission-1", "worker")
                .operation("G")
                .build(),
            Duration::from_secs(600),
        )
        .unwrap();
    let root = SigningKey::generate();
    let gateway_key = Arc::new(SigningKey::generate());
    let certificate = Certificate::issue(
        &root,
        "gateway",
        &gateway_key.public_key(),
        [Purpose::SecretFrontends].into_iter().collect(),
        1,
        (real_now() - 100.0, real_now() + 86_400.0),
    );
    let station_key = SigningKey::generate();
    let station = StationCertificate {
        certificate: Certificate::issue(
            &root,
            "station:worker",
            &station_key.public_key(),
            [Purpose::SecretPrompts].into_iter().collect(),
            1,
            (real_now() - 100.0, real_now() + 86_400.0),
        ),
        issuer: None,
    };
    let trust = Trust::builder(vec![root.public_key()])
        .revocation_refresh(0.0)
        .build();
    let clock = Arc::new(Mutex::new(real_now()));
    let ticking = clock.clone();
    let relay = PromptRelay::builder(
        registry.clone(),
        Arc::new(trust),
        Arc::new(Marks::in_memory()),
        "worker",
        station,
    )
    .limits(limits)
    .clock(move || *ticking.lock().unwrap())
    .build();
    Rig {
        _directory: directory,
        registry,
        gateway: Signer::new(gateway_key, certificate),
        relay: Arc::new(relay),
        fence: opened.fence,
        clock,
    }
}

fn quick() -> SecretPromptLimits {
    SecretPromptLimits {
        poll: crate::bounds::Seconds(Duration::from_millis(10)),
        ..SecretPromptLimits::default()
    }
}

impl Rig {
    fn now(&self) -> f64 {
        *self.clock.lock().unwrap()
    }

    fn chain(&self, person: &str, device: &PromptKey, lifetime: f64) -> DeviceChain {
        let now = self.now();
        self.gateway
            .certify_device(person, device.public_key(), 1, (now - 1.0, now + lifetime))
            .unwrap()
    }

    /// `person`'s device claims the Run, the way the gateway writes it.
    fn claim(&self, person: &str, device: &PromptKey, capability: Capability) -> Holder {
        let holder = Holder {
            person: person.to_owned(),
            chain: self.chain(person, device, 600.0),
            capability,
            since: self.now(),
            seen: self.now(),
        };
        prompts::take_claim(
            self.registry.as_ref(),
            RUN,
            &holder,
            true,
            &|_| true,
            self.now(),
        )
        .unwrap();
        holder
    }

    fn end_run(&self) {
        self.registry
            .update_run(
                RUN,
                "worker",
                self.fence,
                RunUpdate::default().status(RunStatus::Ended),
            )
            .unwrap();
    }

    /// The request the Station posted, once it has.
    fn waiting(&self) -> String {
        for _ in 0..500 {
            let waiting = prompts::list_prompts(self.registry.as_ref(), RUN, self.now()).unwrap();
            if let Some((request, _)) = waiting.into_iter().next() {
                return request;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no prompt was posted");
    }

    /// What `device` answers `request` with.
    fn answer(&self, device: &PromptKey, request: &str, text: &str) -> Answer {
        let answer = AcpMessage::from_text(text).unwrap();
        let signature = device
            .sign(&prompt_answer_message(RUN, request, answer.as_str()))
            .unwrap();
        Answer {
            answer,
            signature: url(&signature),
            answered: self.now(),
        }
    }

    fn post_in_thread(
        &self,
        kind: PromptKind,
        wait: Duration,
    ) -> std::thread::JoinHandle<Result<Option<AcpMessage>, RelayError>> {
        let relay = self.relay.clone();
        std::thread::spawn(move || {
            relay.post(
                RUN,
                kind,
                AcpMessage::from_text(r#"{"schema":{"type":"object"}}"#).unwrap(),
                wait,
            )
        })
    }
}

fn both() -> Capability {
    Capability {
        request: true,
        show: true,
    }
}

#[test]
fn post_returns_the_answer_the_claimants_device_signed_and_leaves_nothing() {
    let rig = rig(quick());
    let device = PromptKey::generate();
    rig.claim("operator-007", &device, both());
    let posted = rig.post_in_thread(PromptKind::Request, Duration::from_secs(20));
    let request = rig.waiting();
    let prompt = prompts::read_prompt(rig.registry.as_ref(), RUN, &request)
        .unwrap()
        .unwrap();
    assert_eq!(prompt.kind, PromptKind::Request);
    assert_eq!(prompt.station, "worker");
    assert_eq!(prompt.generation, 1);
    let text = r#"{"sealed":"stand-in ciphertext"}"#;
    prompts::store_answer(
        rig.registry.as_ref(),
        RUN,
        &request,
        &rig.answer(&device, &request, text),
        "operator-007",
        rig.now(),
    )
    .unwrap();
    let answered = posted.join().unwrap().unwrap().unwrap();
    assert_eq!(answered.as_str(), text);
    assert!(
        prompts::list_prompts(rig.registry.as_ref(), RUN, rig.now())
            .unwrap()
            .is_empty()
    );
    assert!(
        prompts::read_answer(rig.registry.as_ref(), RUN, &request)
            .unwrap()
            .is_none()
    );
}

#[test]
fn post_returns_none_at_its_wait_and_removes_the_prompt() {
    let rig = rig(quick());
    rig.claim("operator-007", &PromptKey::generate(), both());
    let began = std::time::Instant::now();
    let none = rig
        .relay
        .post(
            RUN,
            PromptKind::Request,
            AcpMessage::from_text("{}").unwrap(),
            Duration::from_millis(150),
        )
        .unwrap();
    assert!(none.is_none());
    assert!(began.elapsed() >= Duration::from_millis(150));
    assert_eq!(
        prompts::count_prompts(rig.registry.as_ref(), RUN).unwrap(),
        0
    );
}

#[test]
fn post_stops_when_the_run_ends_and_everything_of_it_goes() {
    let rig = rig(quick());
    rig.claim("operator-007", &PromptKey::generate(), both());
    let posted = rig.post_in_thread(PromptKind::Request, Duration::from_secs(30));
    rig.waiting();
    rig.end_run();
    assert!(matches!(posted.join().unwrap(), Err(RelayError::RunEnded)));
    assert!(read_claim(rig.registry.as_ref(), RUN).unwrap().is_none());
    assert!(
        rig.registry
            .sealed_names_with_prefix(prompts::PREFIX)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_answer_the_claimants_device_did_not_sign_is_no_answer() {
    let rig = rig(quick());
    let device = PromptKey::generate();
    rig.claim("operator-007", &device, both());
    let posted = rig.post_in_thread(PromptKind::Request, Duration::from_secs(20));
    let request = rig.waiting();
    // A writer of the Registry signs with a key of its own.
    let forged = rig.answer(&PromptKey::generate(), &request, r#"{"sealed":"forged"}"#);
    prompts::store_answer(
        rig.registry.as_ref(),
        RUN,
        &request,
        &forged,
        "intruder",
        rig.now(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!posted.is_finished(), "the forged answer was taken");
    // The device still can.
    let genuine = rig.answer(&device, &request, r#"{"sealed":"genuine"}"#);
    for _ in 0..100 {
        if prompts::store_answer(
            rig.registry.as_ref(),
            RUN,
            &request,
            &genuine,
            "operator-007",
            rig.now(),
        )
        .is_ok()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let answered = posted.join().unwrap().unwrap().unwrap();
    assert_eq!(answered.as_str(), r#"{"sealed":"genuine"}"#);
}

#[test]
fn an_expired_device_ends_the_claim_at_the_next_read() {
    let rig = rig(quick());
    rig.claim("operator-007", &PromptKey::generate(), both());
    assert_eq!(rig.relay.claim(RUN).unwrap().unwrap().generation, 1);
    // Well past the certificate and the clock skew.
    *rig.clock.lock().unwrap() += 10_000.0;
    assert!(rig.relay.claim(RUN).unwrap().is_none());
    let held = read_claim(rig.registry.as_ref(), RUN).unwrap().unwrap();
    assert_eq!(held.value.generation, 2, "the generation only grows");
    assert!(held.value.holder.is_none());
    assert!(matches!(
        rig.relay.post(
            RUN,
            PromptKind::Request,
            AcpMessage::from_text("{}").unwrap(),
            Duration::from_millis(50)
        ),
        Err(RelayError::Unclaimed)
    ));
}

#[test]
fn a_claim_whose_certificate_names_another_person_is_not_trusted() {
    let rig = rig(quick());
    let device = PromptKey::generate();
    let mut holder = rig.claim("operator-007", &device, both());
    // The record says another person than the certificate does.
    holder.person = "ortiz-007".to_owned();
    prompts::take_claim(
        rig.registry.as_ref(),
        RUN,
        &Holder {
            chain: holder.chain.clone(),
            ..holder
        },
        true,
        &|_| false,
        rig.now(),
    )
    .unwrap();
    assert!(rig.relay.claim(RUN).unwrap().is_none());
}

#[test]
fn wanted_lists_the_run_until_a_claim_and_a_claimed_run_refuses_it() {
    let rig = rig(quick());
    let message = AcpMessage::from_text(r#"{"asked":"a key"}"#).unwrap();
    rig.relay.wanted(RUN, message.clone()).unwrap();
    let listed = prompts::wanted_runs(rig.registry.as_ref(), rig.now()).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, RUN);
    assert_eq!(listed[0].1.message, message);
    rig.claim("operator-007", &PromptKey::generate(), both());
    assert!(
        prompts::wanted_runs(rig.registry.as_ref(), rig.now())
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        rig.relay.wanted(RUN, message),
        Err(RelayError::Claimed)
    ));
}

#[test]
fn what_was_wanted_lapses_after_the_longest_wait() {
    let rig = rig(quick());
    rig.relay
        .wanted(RUN, AcpMessage::from_text("{}").unwrap())
        .unwrap();
    *rig.clock.lock().unwrap() += 181.0;
    assert!(
        prompts::wanted_runs(rig.registry.as_ref(), rig.now())
            .unwrap()
            .is_empty()
    );
    assert!(
        rig.registry
            .sealed_names_with_prefix(prompts::PREFIX)
            .unwrap()
            .is_empty(),
        "and the record goes"
    );
}

#[test]
fn a_claimant_may_be_asked_only_what_they_may_answer() {
    let rig = rig(quick());
    rig.claim(
        "ortiz-007",
        &PromptKey::generate(),
        Capability {
            request: false,
            show: true,
        },
    );
    let message = AcpMessage::from_text("{}").unwrap();
    assert!(matches!(
        rig.relay
            .post(RUN, PromptKind::Request, message, Duration::from_millis(50)),
        Err(RelayError::NotAllowed(PromptKind::Request))
    ));
}

#[test]
fn the_limits_bound_a_message_and_the_prompts_waiting() {
    let limits = SecretPromptLimits {
        message_bytes: crate::bounds::Limit::at(40),
        pending_per_run: crate::bounds::Limit::at(1),
        ..quick()
    };
    let rig = rig(limits);
    rig.claim("operator-007", &PromptKey::generate(), both());
    let big = AcpMessage::from_text(format!(r#"{{"a":"{}"}}"#, "x".repeat(64))).unwrap();
    assert!(matches!(
        rig.relay.post(
            RUN,
            PromptKind::Request,
            big.clone(),
            Duration::from_millis(50)
        ),
        Err(RelayError::TooLarge)
    ));
    assert!(matches!(
        rig.relay.wanted(RUN, big),
        Err(RelayError::TooLarge)
    ));
    let first = rig.post_in_thread(PromptKind::Request, Duration::from_secs(20));
    rig.waiting();
    assert!(matches!(
        rig.relay.post(
            RUN,
            PromptKind::Request,
            AcpMessage::from_text("{}").unwrap(),
            Duration::from_millis(50)
        ),
        Err(RelayError::TooManyPending)
    ));
    rig.end_run();
    let _ = first.join().unwrap();
}

#[test]
fn a_takeover_raises_the_generation_and_drops_the_old_claims_prompts() {
    let rig = rig(quick());
    let (first, second) = (PromptKey::generate(), PromptKey::generate());
    rig.claim("operator-007", &first, both());
    let posted = rig.post_in_thread(PromptKind::Request, Duration::from_secs(20));
    let request = rig.waiting();
    // Without the right to take over, the claim stays.
    let other = Holder {
        person: "operator-008".to_owned(),
        chain: rig.chain("operator-008", &second, 600.0),
        capability: both(),
        since: rig.now(),
        seen: rig.now(),
    };
    assert!(matches!(
        prompts::take_claim(
            rig.registry.as_ref(),
            RUN,
            &other,
            false,
            &|_| true,
            rig.now()
        ),
        Err(TakeError::Held { person }) if person == "operator-007"
    ));
    assert_eq!(
        rig.relay.claim(RUN).unwrap().unwrap().person,
        "operator-007"
    );
    let taken = prompts::take_claim(
        rig.registry.as_ref(),
        RUN,
        &other,
        true,
        &|_| true,
        rig.now(),
    )
    .unwrap();
    assert_eq!(taken.claim.generation, 2);
    assert_eq!(taken.took_over_from.unwrap().person, "operator-007");
    assert!(
        prompts::read_prompt(rig.registry.as_ref(), RUN, &request)
            .unwrap()
            .is_none(),
        "the old claim's prompt went"
    );
    assert!(matches!(
        posted.join().unwrap(),
        Err(RelayError::ClaimEnded)
    ));
    assert_eq!(
        rig.relay.claim(RUN).unwrap().unwrap().person,
        "operator-008"
    );
}

#[test]
fn a_renewed_claim_on_the_same_device_keeps_its_generation() {
    let rig = rig(quick());
    let device = PromptKey::generate();
    rig.claim("operator-007", &device, both());
    rig.claim("operator-007", &device, both());
    assert_eq!(rig.relay.claim(RUN).unwrap().unwrap().generation, 1);
}

#[test]
fn wanted_records_are_typed() {
    let wanted = Wanted {
        at: 1.0,
        until: 2.0,
        message: AcpMessage::from_text("{}").unwrap(),
    };
    let text = serde_json::to_string(&wanted).unwrap();
    assert!(serde_json::from_str::<Wanted>(&text.replace("\"at\"", "\"when\"")).is_err());
}
