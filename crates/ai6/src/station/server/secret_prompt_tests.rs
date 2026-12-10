//! The Station's relay of a Run's secret prompts, against a Registry on disk and a stand-in device.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;

use super::{PromptRelay, RelayError};
use crate::directorates::q::sealing::prompts::{
    self, Answer, Holder, TakeError, Wanted, read_claim,
};
use crate::directorates::q::sealing::{
    Certificate, DeviceChain, PromptKey, Purpose, Signer, SigningKey, StationCertificate, Trust,
    prompt_answer_message,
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
    station_cert: StationCertificate,
    trust: Arc<Trust>,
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
    let trust = Arc::new(
        Trust::builder(vec![root.public_key()])
            .revocation_refresh(0.0)
            .build(),
    );
    let clock = Arc::new(Mutex::new(real_now()));
    let ticking = clock.clone();
    let relay = PromptRelay::builder(registry.clone(), trust.clone(), "worker", station.clone())
        .limits(limits)
        .clock(move || *ticking.lock().unwrap())
        .build();
    Rig {
        _directory: directory,
        registry,
        gateway: Signer::new(gateway_key, certificate),
        relay: Arc::new(relay),
        station_cert: station,
        trust,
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
            &|_| Ok(true),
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
        self.answer_at(device, request, 1, text)
    }

    /// As [`answer`](Self::answer), made under claim generation `generation`.
    fn answer_at(&self, device: &PromptKey, request: &str, generation: u64, text: &str) -> Answer {
        let answer = AcpMessage::from_text(text).unwrap();
        let signature = device
            .sign(&prompt_answer_message(
                RUN,
                request,
                generation,
                answer.as_str(),
            ))
            .unwrap();
        Answer {
            answer,
            generation,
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
        ("operator-007", rig.now()),
        &|_| false,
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
        prompts::count_prompts(rig.registry.as_ref(), RUN, 1, rig.now()).unwrap(),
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
        ("intruder", rig.now()),
        &|_| false,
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
            ("operator-007", rig.now()),
            &|_| false,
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
        &|_| Ok(false),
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
            &|_| Ok(true),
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
        &|_| Ok(true),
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

/// A second Run of the same Station, as one more claim for the same person's device.
fn open_second_run(rig: &Rig, id: &str) {
    rig.registry
        .open_run(
            NewRun::builder(id, "mission-2", "worker")
                .operation("G")
                .build(),
            Duration::from_secs(600),
        )
        .unwrap();
}

/// Writes `claim` over the Run's claim record, as a writer of the Registry could: no prompt is
/// dropped and nothing is audited.
fn overwrite_claim(rig: &Rig, claim: &prompts::Claim) {
    let held = read_claim(rig.registry.as_ref(), RUN).unwrap().unwrap();
    rig.registry
        .store_sealed(
            &format!("{}{RUN}/claim", prompts::PREFIX),
            &std::collections::BTreeMap::from([(
                "record".to_owned(),
                crate::directorates::registry::sealed::SealedCopy {
                    key: String::new(),
                    sealed: base64::engine::general_purpose::STANDARD
                        .encode(serde_json::to_vec(claim).unwrap()),
                },
            )]),
            "intruder",
            crate::directorates::registry::sealed::SealedExpect::Revision(held.revision),
            rig.now(),
        )
        .unwrap();
}

fn claim_run(rig: &Rig, run: &str, person: &str, chain: DeviceChain) {
    let holder = Holder {
        person: person.to_owned(),
        chain,
        capability: both(),
        since: rig.now(),
        seen: rig.now(),
    };
    prompts::take_claim(
        rig.registry.as_ref(),
        run,
        &holder,
        true,
        &|_| Ok(true),
        rig.now(),
    )
    .unwrap();
}

#[test]
fn a_claim_that_changes_between_the_answer_and_the_read_means_it_is_not_delivered() {
    // The Station reads only every two seconds, so the takeover below comes first.
    let mut slow = quick();
    slow.poll = crate::bounds::Seconds(Duration::from_secs(2));
    let rig = rig(slow);
    let (first, second) = (PromptKey::generate(), PromptKey::generate());
    rig.claim("operator-007", &first, both());
    let posted = rig.post_in_thread(PromptKind::Request, Duration::from_secs(20));
    let request = rig.waiting();
    prompts::store_answer(
        rig.registry.as_ref(),
        RUN,
        &request,
        &rig.answer_at(&first, &request, 1, r#"{"sealed":"for the first claim"}"#),
        ("operator-007", rig.now()),
        &|_| false,
    )
    .unwrap();
    // The claim changes hands before the Station reads the answer, and nothing else follows from
    // that (no prompt is dropped, the way a writer of the Registry would leave it).
    let other = Holder {
        person: "operator-008".to_owned(),
        chain: rig.chain("operator-008", &second, 600.0),
        capability: both(),
        since: rig.now(),
        seen: rig.now(),
    };
    overwrite_claim(
        &rig,
        &prompts::Claim {
            generation: 2,
            holder: Some(other),
            ended: None,
        },
    );
    assert!(matches!(
        posted.join().unwrap(),
        Err(RelayError::ClaimEnded)
    ));
}

#[test]
fn an_answer_made_under_an_earlier_claim_of_the_same_device_is_not_delivered() {
    let rig = rig(quick());
    let device = PromptKey::generate();
    rig.claim("operator-007", &device, both());
    let posted = rig.post_in_thread(PromptKind::Request, Duration::from_millis(600));
    let request = rig.waiting();
    // Signed for generation 7 and written, the way a stale answer would be, under this prompt.
    let stale = rig.answer_at(&device, &request, 7, r#"{"sealed":"stale"}"#);
    let refused = prompts::store_answer(
        rig.registry.as_ref(),
        RUN,
        &request,
        &stale,
        ("operator-007", rig.now()),
        &|_| false,
    );
    assert!(
        matches!(refused, Err(prompts::StoreError::Gone)),
        "{refused:?}"
    );
    assert!(posted.join().unwrap().unwrap().is_none());
}

#[test]
fn an_answer_is_not_stored_for_a_prompt_that_is_gone() {
    let rig = rig(quick());
    let device = PromptKey::generate();
    rig.claim("operator-007", &device, both());
    let gone = prompts::store_answer(
        rig.registry.as_ref(),
        RUN,
        "no-such-request",
        &rig.answer(&device, "no-such-request", "{}"),
        ("operator-007", rig.now()),
        &|_| false,
    );
    assert!(matches!(gone, Err(prompts::StoreError::Gone)));
    assert!(
        rig.registry
            .sealed_names_with_prefix(prompts::PREFIX)
            .unwrap()
            .iter()
            .all(|name| !name.ends_with("/answer")),
        "no orphan answer is left"
    );
}

#[test]
fn a_renewed_certificate_seen_on_another_run_does_not_end_this_claim() {
    let rig = rig(quick());
    open_second_run(&rig, "run-2");
    let device = PromptKey::generate();
    // R1 is claimed with the device's first certificate and seen by the Station.
    claim_run(
        &rig,
        RUN,
        "operator-007",
        rig.chain("operator-007", &device, 600.0),
    );
    assert!(rig.relay.claim(RUN).unwrap().is_some());
    // The device is certified again (a higher serial) and claims R2, which the Station sees.
    let renewed = rig
        .gateway
        .certify_device(
            "operator-007",
            device.public_key(),
            2,
            (rig.now() - 1.0, rig.now() + 600.0),
        )
        .unwrap();
    claim_run(&rig, "run-2", "operator-007", renewed);
    assert!(rig.relay.claim("run-2").unwrap().is_some());
    // R1's claim holds: it lapses on expiry or revocation of its own chain, not on a newer serial.
    let still = rig.relay.claim(RUN).unwrap();
    assert!(still.is_some(), "the renewed certificate ended R1's claim");
    assert_eq!(still.unwrap().generation, 1);
}

#[test]
fn a_claim_whose_record_names_another_device_at_the_same_generation_is_ended() {
    // A record of the Registry that keeps the generation and swaps the device is not the claim
    // the prompt was posted under.
    let rig = rig(quick());
    let (first, second) = (PromptKey::generate(), PromptKey::generate());
    rig.claim("operator-007", &first, both());
    let posted = rig.post_in_thread(PromptKind::Request, Duration::from_secs(20));
    rig.waiting();
    let held = read_claim(rig.registry.as_ref(), RUN).unwrap().unwrap();
    let mut swapped = held.value.clone();
    swapped.holder.as_mut().unwrap().chain = rig.chain("operator-007", &second, 600.0);
    overwrite_claim(&rig, &swapped);
    assert!(matches!(
        posted.join().unwrap(),
        Err(RelayError::ClaimEnded)
    ));
}

#[test]
fn prompts_that_ran_out_or_belong_to_an_earlier_claim_do_not_count_against_the_limit() {
    let mut limits = quick();
    limits.pending_per_run = crate::bounds::Limit::at(1);
    let rig = rig(limits);
    let device = PromptKey::generate();
    rig.claim("operator-007", &device, both());
    let certificate = rig.station_cert.clone();
    let put = |request: &str, generation: u64, until: f64| {
        prompts::store_prompt(
            rig.registry.as_ref(),
            RUN,
            request,
            &prompts::Prompt {
                kind: PromptKind::Request,
                station: "worker".to_owned(),
                certificate: certificate.clone(),
                message: AcpMessage::from_text("{}").unwrap(),
                generation,
                posted: rig.now(),
                until,
            },
            rig.now(),
        )
        .unwrap();
    };
    put("ran-out", 1, rig.now() - 1.0);
    put("earlier-claim", 0, rig.now() + 600.0);
    let none = rig
        .relay
        .post(
            RUN,
            PromptKind::Request,
            AcpMessage::from_text("{}").unwrap(),
            Duration::from_millis(50),
        )
        .unwrap();
    assert!(none.is_none());
}

#[test]
fn two_posts_racing_for_the_last_place_never_leave_two() {
    let mut limits = quick();
    limits.pending_per_run = crate::bounds::Limit::at(1);
    let rig = rig(limits.clone());
    rig.claim("operator-007", &PromptKey::generate(), both());
    // Both posts count the prompts that wait (none) before either posts one.
    let gate = Arc::new(std::sync::Barrier::new(2));
    let meeting = gate.clone();
    let relay = Arc::new(
        PromptRelay::builder(
            rig.registry.clone(),
            rig.trust.clone(),
            "worker",
            rig.station_cert.clone(),
        )
        .limits(limits)
        .before_store(move || {
            meeting.wait();
        })
        .build(),
    );
    let posts: Vec<_> = (0..2)
        .map(|_| {
            let relay = relay.clone();
            std::thread::spawn(move || {
                relay.post(
                    RUN,
                    PromptKind::Request,
                    AcpMessage::from_text("{}").unwrap(),
                    Duration::from_millis(800),
                )
            })
        })
        .collect();
    let results: Vec<_> = posts.into_iter().map(|post| post.join().unwrap()).collect();
    let refused = results
        .iter()
        .filter(|result| matches!(result, Err(RelayError::TooManyPending)))
        .count();
    let posted = results.len() - refused;
    assert!(refused >= 1 && posted <= 1, "the limit held: {results:?}");
}

#[test]
fn a_station_that_cannot_check_a_certificate_ends_no_claim() {
    let rig = rig(quick());
    rig.claim("operator-007", &PromptKey::generate(), both());
    // No root pinned: nothing can be checked, which is a configuration to fix.
    let blind = PromptRelay::builder(
        rig.registry.clone(),
        Arc::new(Trust::default()),
        "worker",
        rig.station_cert.clone(),
    )
    .limits(quick())
    .build();
    assert!(matches!(blind.claim(RUN), Err(RelayError::Registry(_))));
    let held = read_claim(rig.registry.as_ref(), RUN).unwrap().unwrap();
    assert_eq!(held.value.generation, 1);
    assert!(held.value.holder.is_some());
}

#[test]
fn a_lapsed_claim_is_audited_once_and_the_claimant_is_told_why() {
    let rig = rig(quick());
    rig.claim("operator-007", &PromptKey::generate(), both());
    *rig.clock.lock().unwrap() += 10_000.0;
    assert!(rig.relay.claim(RUN).unwrap().is_none());
    assert!(rig.relay.claim(RUN).unwrap().is_none());
    let rows: Vec<_> = rig
        .registry
        .list_audit(100)
        .unwrap()
        .into_iter()
        .filter(|row| row.action == "secret.lapse")
        .collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].target.starts_with(RUN) && rows[0].target.contains("operator-007"));
    let held = read_claim(rig.registry.as_ref(), RUN).unwrap().unwrap();
    let ended = held.value.ended.unwrap();
    assert_eq!(ended.person, "operator-007");
    assert_eq!(ended.reason, crate::wire::secret_prompts::ClaimEnd::Expired);
}
