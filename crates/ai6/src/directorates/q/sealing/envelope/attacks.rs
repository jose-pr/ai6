// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a Station that writes the Registry can try against signed secret records, each refused:
//! its own sealing key published under another Station's name, a request put back after it was
//! served, an answer of its own, a term it raised, a clock a moment off. And the Station
//! certificates that refuse them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::directorates::q::sealing::{
    Certificate, EpochStore, MARKS_FILE, Marks, Purpose, RequestStatus, SealingKey, SecretOutcome,
    SecretRequest, Signer, SigningKey, StationCertificate, StationIdentity, TRUST_FILE, Trust,
    TrustFile, ask, list_scopes, publish_station_certificate, station_certificate, status,
};
use crate::directorates::registry::sealed::StationSealingKey;
use crate::directorates::registry::store::FileRegistry;

const NOW: f64 = 1_790_000_000.0;
const PLANTED: &str = "planted-secret-0451";
const DAY: f64 = 86_400.0;

fn op() -> Scope {
    Scope::operation("alpha").unwrap()
}

/// A root a person trusts, M's key and the gateway's under it.
struct Authority {
    root: SigningKey,
    m: Arc<SigningKey>,
    gateway: Arc<SigningKey>,
}

impl Authority {
    fn new() -> Self {
        Self {
            root: SigningKey::generate(),
            m: Arc::new(SigningKey::generate()),
            gateway: Arc::new(SigningKey::generate()),
        }
    }

    fn trust(&self) -> Trust {
        Trust::strict(vec![self.root.public_key()])
    }

    fn cert(&self, subject: &str, key: &SigningKey, purposes: &[Purpose]) -> Certificate {
        Certificate::issue(
            &self.root,
            subject,
            &key.public_key(),
            purposes.iter().copied().collect::<BTreeSet<_>>(),
            1,
            (NOW - 100.0, NOW + DAY),
        )
    }

    fn m_cert(&self) -> Certificate {
        self.cert(
            "m",
            &self.m,
            &[
                Purpose::ScopeKeyRecords,
                Purpose::SecretRequests,
                Purpose::StationSealing,
            ],
        )
    }

    fn m_signer(&self) -> Signer {
        Signer::builder(self.m.clone(), self.m_cert())
            .term(|| Some(1))
            .build()
    }

    fn gateway_signer(&self) -> Signer {
        Signer::new(
            self.gateway.clone(),
            self.cert("gateway", &self.gateway, &[Purpose::SecretRequests]),
        )
    }
}

fn registry(dir: &std::path::Path) -> Arc<dyn RegistryBackend> {
    Arc::new(FileRegistry::open(dir))
}

/// A Station that publishes its sealing key and holds a key to sign its answers with, not yet
/// certified.
fn bare(registry: &Arc<dyn RegistryBackend>, name: &str, trust: Trust) -> (Vault, Arc<SigningKey>) {
    let key = Arc::new(SealingKey::generate());
    registry
        .publish_sealing_key(&StationSealingKey::new(name, key.public_key().to_text()))
        .unwrap();
    let answers = Arc::new(SigningKey::generate());
    let vault = Vault::builder(registry.clone(), name, key)
        .trust(trust)
        .marks(Arc::new(Marks::in_memory()))
        .identity(StationIdentity::new(answers.clone(), None))
        .clock(|| NOW)
        .build();
    (vault, answers)
}

/// The certificate `issuer` gives `vault`'s keys.
fn certificate_for(
    vault: &Vault,
    answers: &SigningKey,
    issuer: &SigningKey,
    chain: Option<Certificate>,
    headquarters: bool,
) -> StationCertificate {
    StationCertificate {
        certificate: Certificate::issue_station(
            issuer,
            vault.station(),
            &vault.key.public_key().to_text(),
            &answers.public_key(),
            headquarters,
            1,
            (NOW - 100.0, NOW + DAY),
        ),
        issuer: chain,
    }
}

/// A Station certified by the root, Headquarters-eligible when `headquarters`.
fn station(
    registry: &Arc<dyn RegistryBackend>,
    authority: &Authority,
    name: &str,
    signer: Option<Signer>,
    headquarters: bool,
) -> Vault {
    let (vault, answers) = bare(registry, name, authority.trust());
    let held = certificate_for(&vault, &answers, &authority.root, None, headquarters);
    publish_station_certificate(registry.as_ref(), &held, name, NOW).unwrap();
    match signer {
        Some(signer) => vault.into_builder().signer(signer).build(),
        None => vault,
    }
}

fn named(stations: &[&str]) -> Vec<Recipient> {
    stations
        .iter()
        .map(|name| Recipient::named(*name))
        .collect()
}

/// What any Registry writer can do: publish its own sealing key, unsigned, under another name.
fn impersonate(registry: &Arc<dyn RegistryBackend>, victim: &str, thief: &Vault) {
    registry
        .publish_sealing_key(&StationSealingKey::new(
            victim,
            thief.key.public_key().to_text(),
        ))
        .unwrap();
}

fn put(name: &str, scope: &str, value: &str) -> SecretRequest {
    SecretRequest::Put {
        name: name.to_owned(),
        scope: Some(scope.to_owned()),
        value: value.to_owned(),
        expect: None,
        operation: None,
        stations: Vec::new(),
        pins: BTreeMap::new(),
    }
}

fn grant(station: &str) -> SecretRequest {
    SecretRequest::Grant {
        scope: "operation:alpha".to_owned(),
        station: station.to_owned(),
        pin: None,
    }
}

/// The gateway's request is sealed to the key b's certificate names, so x, which published its own
/// key under b's name, cannot open b's copy and read the value.
#[test]
fn the_gateway_seals_a_value_only_to_a_holder_s_certified_key() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let b = station(&registry, &authority, "b", None, false);
    let x = station(&registry, &authority, "x", None, false);
    a.put_scope_key(&op(), &named(&["a", "b"]), NOW).unwrap();
    impersonate(&registry, "b", &x);
    let holders: Vec<Recipient> = list_scopes(registry.as_ref(), &authority.trust(), NOW)
        .unwrap()
        .into_iter()
        .find(|held| held.scope == op())
        .unwrap()
        .stations
        .into_iter()
        .map(Recipient::named)
        .collect();
    let gateway = authority.gateway_signer();
    ask(
        registry.as_ref(),
        &authority.trust(),
        "r1",
        &put("token", "operation:alpha", PLANTED),
        &holders,
        Some((&gateway, 300.0)),
        NOW,
    )
    .unwrap();
    let request = registry.sealed_value("secret-request/r1").unwrap().unwrap();
    let sealed = from_base64(&request.copies["b"].sealed).unwrap();
    assert!(x.key.open(&sealed).is_none(), "x opened b's copy");
    assert!(b.key.open(&sealed).is_some());
    // x puts its own certificate up as b's: it names x, so b is refused, never sealed to x.
    let (x_vault, x_answers) = bare(&registry, "x", authority.trust());
    let mut swapped = certificate_for(&x_vault, &x_answers, &authority.root, None, false);
    swapped.certificate.subject = "station:b".to_owned();
    publish_station_certificate(registry.as_ref(), &swapped, "x", NOW).unwrap();
    let refused = ask(
        registry.as_ref(),
        &authority.trust(),
        "r1b",
        &put("token", "operation:alpha", PLANTED),
        &named(&["b"]),
        Some((&gateway, 300.0)),
        NOW,
    )
    .unwrap_err();
    assert!(matches!(refused, VaultError::Uncertified(..)), "{refused}");
}

/// A login is sealed only to the key a Station's certificate names: not to a key another writer
/// published under its name, and not to a Station no certificate vouches for, unless the operator
/// takes that weakening. What a certified Station was sealed to is read back by it.
#[test]
fn a_login_is_sealed_only_to_a_certified_key() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let b = station(&registry, &authority, "b", None, false);
    let c = station(&registry, &authority, "c", None, false);
    let x = station(&registry, &authority, "x", None, false);
    let (u, _) = bare(&registry, "u", authority.trust());
    let name = "login/pool/acct";

    // x publishes its key under b's name: the login still goes to the key b's certificate names.
    impersonate(&registry, "b", &x);
    a.seal_to(
        name,
        PLANTED,
        &named(&["a", "b"]),
        SealedExpect::Absent,
        NOW,
    )
    .unwrap();
    assert_eq!(b.open(name).unwrap().value.as_str(), PLANTED);
    assert_eq!(a.open(name).unwrap().value.as_str(), PLANTED);
    assert!(matches!(x.open(name), Err(VaultError::NotNamed)));

    // A Station with no certificate is refused, whether the login is sealed to it or added to it.
    let refused = a
        .seal_to(
            "login/pool/new",
            PLANTED,
            &named(&["a", "u"]),
            SealedExpect::Absent,
            NOW,
        )
        .unwrap_err();
    assert!(matches!(refused, VaultError::Uncertified(..)), "{refused}");
    assert!(registry.sealed_value("login/pool/new").unwrap().is_none());
    let refused = a
        .add_station(name, &Recipient::named("u"), NOW)
        .unwrap_err();
    assert!(matches!(refused, VaultError::Uncertified(..)), "{refused}");
    assert!(u.open(name).is_err());

    // A certified one is added and reads it back; a pin its published key does not meet is refused.
    let pinned = Recipient::named("c").pinned("sha256:00");
    assert!(matches!(
        a.add_station(name, &pinned, NOW),
        Err(VaultError::Unverified(_))
    ));
    a.add_station(name, &Recipient::named("c"), NOW).unwrap();
    assert_eq!(c.open(name).unwrap().value.as_str(), PLANTED);

    // The weakening takes the published key, and says so.
    let (weak, _) = bare(
        &registry,
        "w",
        authority
            .trust()
            .into_builder()
            .uncertified_stations()
            .build(),
    );
    weak.seal_to(
        "login/pool/weak",
        PLANTED,
        &named(&["u"]),
        SealedExpect::Absent,
        NOW,
    )
    .unwrap();
    assert_eq!(u.open("login/pool/weak").unwrap().value.as_str(), PLANTED);

    // An existing sealed login stays readable and replaceable without re-sealing, even under strict
    // trust when a holder's published key has since changed or has no certificate.
    let opened = u.open("login/pool/weak").unwrap();
    u.replace("login/pool/weak", "renewed-token", opened.revision, NOW)
        .unwrap();
    assert_eq!(
        u.open("login/pool/weak").unwrap().value.as_str(),
        "renewed-token"
    );
    let opened_b = b.open(name).unwrap();
    b.replace(name, "renewed-b", opened_b.revision, NOW)
        .unwrap();
    assert_eq!(b.open(name).unwrap().value.as_str(), "renewed-b");
    assert_eq!(a.open(name).unwrap().value.as_str(), "renewed-b");
    assert!(matches!(x.open(name), Err(VaultError::NotNamed)));
}

/// A holder added to a record M did not sign is not listed: what the gateway plans from and Outer
/// Office shows holds only what M signed.
#[test]
fn a_holder_added_to_an_unverifiable_record_is_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let x = station(&registry, &authority, "x", None, false);
    a.put_scope_key(&op(), &named(&["a"]), NOW).unwrap();
    let listed = list_scopes(registry.as_ref(), &authority.trust(), NOW).unwrap();
    assert_eq!(listed[0].stations, BTreeSet::from(["a".to_owned()]));
    assert!(listed[0].refused.is_none());
    let mut record = registry.sealed_value(&key_name(&op())).unwrap().unwrap();
    let copy = wrap(&x.key.public_key().to_text(), &ScopeKey::generate(), &op()).unwrap();
    record.copies.insert("w:x".to_owned(), copy);
    registry
        .store_sealed(
            &key_name(&op()),
            &record.copies,
            "x",
            SealedExpect::Revision(record.revision),
            NOW,
        )
        .unwrap();
    let listed = list_scopes(registry.as_ref(), &authority.trust(), NOW).unwrap();
    assert!(listed[0].stations.is_empty());
    assert!(
        listed[0]
            .refused
            .as_deref()
            .is_some_and(|why| why.contains("does not cover"))
    );
}

/// x, about to be revoked, publishes its key under b's name. The revoke wraps the new key for b
/// to the key b's certificate names, and x opens nothing of it.
#[test]
fn a_rotation_wraps_a_holder_to_its_certified_key_not_to_a_key_published_under_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let b = station(&registry, &authority, "b", None, false);
    let x = station(&registry, &authority, "x", None, false);
    a.put_scope_key(&op(), &named(&["a", "b", "x"]), NOW)
        .unwrap();
    impersonate(&registry, "b", &x);
    a.revoke_station(&op(), "x", NOW).unwrap();
    a.write_value("forge", &op(), PLANTED, SealedExpect::Absent, NOW)
        .unwrap();
    assert!(matches!(x.read_value("forge"), Err(VaultError::NotNamed)));
    let record = registry.sealed_value(&key_name(&op())).unwrap().unwrap();
    assert!(x.open_wrap(&op(), &record.copies["w:b"]).is_err());
    assert_eq!(b.read_value("forge").unwrap().value.as_str(), PLANTED);
}

/// A Station no certificate vouches for is refused a grant, with words that say what to do; a pin
/// stays an extra check on top of the certificate.
#[test]
fn a_grant_to_an_uncertified_station_is_refused_and_a_pin_still_checks() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let _c = station(&registry, &authority, "c", None, false);
    let (_u, _) = bare(&registry, "u", authority.trust());
    a.put_scope_key(&op(), &named(&["a"]), NOW).unwrap();
    let refused = a
        .grant_station(&op(), &Recipient::named("u"), NOW)
        .unwrap_err();
    assert!(matches!(refused, VaultError::Uncertified(..)), "{refused}");
    let words = refused.to_string();
    assert!(words.contains("certify-station"), "{words}");
    // c is certified; a pin c's published key is not signed by is refused all the same.
    let pinned = Recipient::named("c").pinned("sha256:00");
    assert!(matches!(
        a.grant_station(&op(), &pinned, NOW),
        Err(VaultError::Unverified(_))
    ));
    a.grant_station(&op(), &Recipient::named("c"), NOW).unwrap();
    // The weakening that takes published keys says so.
    let weak = authority
        .trust()
        .into_builder()
        .uncertified_stations()
        .build();
    assert!(
        weak.weakenings()
            .iter()
            .any(|why| why.contains("no certificate"))
    );
}

/// M certifies Stations when the root certified M for station-sealing, and for nothing more.
#[test]
fn m_certifies_stations_only_when_the_root_allows_it_and_only_as_stations() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    a.put_scope_key(&op(), &named(&["a"]), NOW).unwrap();
    let (d, d_answers) = bare(&registry, "d", authority.trust());
    let by_m = certificate_for(
        &d,
        &d_answers,
        &authority.m,
        Some(authority.m_cert()),
        false,
    );
    publish_station_certificate(registry.as_ref(), &by_m, "d", NOW).unwrap();
    a.grant_station(&op(), &Recipient::named("d"), NOW).unwrap();
    // An M certificate without station-sealing vouches for no Station.
    let narrow = authority.cert("m", &authority.m, &[Purpose::ScopeKeyRecords]);
    let by_narrow = certificate_for(&d, &d_answers, &authority.m, Some(narrow), false);
    let trust = authority.trust();
    let refused = trust
        .certified_station("d", &by_narrow, false, NOW)
        .unwrap_err();
    assert!(refused.contains("station-sealing"), "{refused}");
    // Not Headquarters-eligible, expired, or for keys the Station does not hold.
    assert!(
        trust
            .certified_station("d", &by_m, true, NOW)
            .unwrap_err()
            .contains("Headquarters")
    );
    assert!(
        trust
            .certified_station("d", &by_m, false, NOW + 2.0 * DAY)
            .unwrap_err()
            .contains("expired")
    );
    assert!(
        trust
            .certified_station("e", &by_m, false, NOW)
            .unwrap_err()
            .contains("station:d")
    );
}

/// `seal-key` seals M's key only to the key a Headquarters-eligible certificate names: x, which
/// published its key under eligible Station e's name, opens nothing, and a Station whose
/// certificate does not make it eligible is refused.
#[test]
fn m_s_key_is_sealed_only_to_certified_headquarters_eligible_keys() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", None, true);
    let e = station(&registry, &authority, "e", None, true);
    let x = station(&registry, &authority, "x", None, false);
    impersonate(&registry, "e", &x);
    a.seal_m_key(&authority.m, &authority.m_cert(), &named(&["a", "e"]), NOW)
        .unwrap();
    let thief = Vault::builder(registry.clone(), "e", x.key.clone())
        .trust(authority.trust())
        .clock(|| NOW)
        .build();
    assert!(thief.open_m_signer().is_err(), "x opened M's key as e");
    assert!(e.open_m_signer().unwrap().is_some());
    let refused = a
        .seal_m_key(&authority.m, &authority.m_cert(), &named(&["a", "x"]), NOW)
        .unwrap_err();
    assert!(
        matches!(&refused, VaultError::Uncertified(_, why) if why.contains("Headquarters")),
        "{refused}"
    );
}

/// x was granted by a signed request, then revoked; it puts the request back and deletes the
/// answer. The Station that served it remembers it; another Station it was asked of refuses it,
/// since the scope's key moved on since it was asked.
#[test]
fn a_served_request_put_back_is_not_served_again_by_any_station() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let b = station(&registry, &authority, "b", Some(authority.m_signer()), true);
    let x = station(&registry, &authority, "x", None, false);
    a.put_scope_key(&op(), &named(&["a", "b"]), NOW).unwrap();
    let gateway = authority.gateway_signer();
    ask(
        registry.as_ref(),
        &authority.trust(),
        "g1",
        &grant("x"),
        &named(&["a", "b"]),
        Some((&gateway, 300.0)),
        NOW,
    )
    .unwrap();
    let saved = registry.sealed_value("secret-request/g1").unwrap().unwrap();
    assert_eq!(a.serve_requests(NOW).unwrap(), ["g1"]);
    a.revoke_station(&op(), "x", NOW + 10.0).unwrap();
    a.write_value("forge", &op(), PLANTED, SealedExpect::Absent, NOW + 20.0)
        .unwrap();
    registry.remove_sealed("secret-result/g1").unwrap();
    registry
        .store_sealed(
            "secret-request/g1",
            &saved.copies,
            "x",
            SealedExpect::Absent,
            NOW + 30.0,
        )
        .unwrap();
    assert!(a.serve_requests(NOW + 30.0).unwrap().is_empty());
    assert_eq!(b.serve_requests(NOW + 30.0).unwrap(), ["g1"]);
    match status(registry.as_ref(), &authority.trust(), "g1", NOW + 30.0).unwrap() {
        RequestStatus::Failed(why) => assert!(why.contains("ask again"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(x.read_value("forge"), Err(VaultError::NotNamed)));
}

/// The served marks outlast the Vault: a Station started again on the same marks file still
/// refuses the request, and a second process writing the file keeps what the first wrote.
#[test]
fn served_requests_are_kept_in_the_marks_file_and_two_writers_merge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(MARKS_FILE);
    let daemon = Marks::open(&path).unwrap();
    let command = Marks::open(&path).unwrap();
    assert!(daemon.serve("g1", NOW + 300.0, NOW).unwrap());
    command.accept("scope-key/global", 3, 9, Some("k")).unwrap();
    daemon.accept("value/forge", 0, 4, None).unwrap();
    let again = Marks::open(&path).unwrap();
    assert!(again.served("g1"));
    assert!(!again.serve("g1", NOW + 300.0, NOW).unwrap());
    assert_eq!(again.max_term(), 3);
    assert!(matches!(
        again.accept("value/forge", 0, 3, None),
        Err(VaultError::Rollback(_))
    ));
    // Once its window has ended the mark goes, with the next request served.
    assert!(again.serve("g2", NOW + 1_000.0, NOW + 400.0).unwrap());
    assert!(!Marks::open(&path).unwrap().served("g1"));
    // The trust file and the marks file have temporary files of their own.
    TrustFile::default()
        .save(&dir.path().join(TRUST_FILE))
        .unwrap();
    assert!(Marks::open(&path).unwrap().served("g2"));
}

/// x writes "done" for its own pending revoke, unsigned and then signed with its own certified
/// key. Neither is reported done, the request stays for a Station that does it, and once one has,
/// its signed answer is.
#[test]
fn a_forged_answer_is_not_reported_done_and_the_request_is_still_served() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let (x, x_answers) = bare(&registry, "x", authority.trust());
    let x_cert = certificate_for(&x, &x_answers, &authority.root, None, false);
    publish_station_certificate(registry.as_ref(), &x_cert, "x", NOW).unwrap();
    a.put_scope_key(&op(), &named(&["a", "x"]), NOW).unwrap();
    let gateway = authority.gateway_signer();
    let revoke = SecretRequest::Revoke {
        scope: "operation:alpha".to_owned(),
        station: "x".to_owned(),
    };
    ask(
        registry.as_ref(),
        &authority.trust(),
        "rv",
        &revoke,
        &named(&["a"]),
        Some((&gateway, 300.0)),
        NOW,
    )
    .unwrap();
    let outcome = SecretOutcome {
        verb: "revoke".to_owned(),
        name: None,
        scope: Some("operation:alpha".to_owned()),
        revision: None,
        key_id: Some("0".repeat(32)),
        station: Some("x".to_owned()),
        stations: vec!["a".to_owned()],
        notes: Vec::new(),
    };
    let body = serde_json::to_vec(&outcome).unwrap();
    let mut copies = BTreeMap::from([(
        "ok".to_owned(),
        SealedCopy {
            key: String::new(),
            sealed: base64_text(&body),
        },
    )]);
    registry
        .store_sealed("secret-result/rv", &copies, "x", SealedExpect::Absent, NOW)
        .unwrap();
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "rv", NOW).unwrap(),
        RequestStatus::Unverified(why) if why.contains("signed")
    ));
    copies.extend(crate::directorates::q::sealing::signing::sign_answer(
        &x_answers, &x_cert, "rv", "ok", &body,
    ));
    registry
        .store_sealed("secret-result/rv", &copies, "x", SealedExpect::Any, NOW)
        .unwrap();
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "rv", NOW).unwrap(),
        RequestStatus::Unverified(why) if why.contains("does not show x revoked")
    ));
    // The answer a holds no trust in does not stop it.
    assert_eq!(a.serve_requests(NOW).unwrap(), ["rv"]);
    match status(registry.as_ref(), &authority.trust(), "rv", NOW).unwrap() {
        RequestStatus::Done(done) => assert_eq!(done.stations, ["a"]),
        other => panic!("{other:?}"),
    }
    a.write_value("forge", &op(), PLANTED, SealedExpect::Absent, NOW)
        .unwrap();
    assert!(matches!(x.read_value("forge"), Err(VaultError::NotNamed)));
    // An answer altered after it was signed is refused too.
    let mut held = registry.sealed_value("secret-result/rv").unwrap().unwrap();
    held.copies.get_mut("ok").unwrap().sealed = base64_text(&body);
    registry
        .store_sealed(
            "secret-result/rv",
            &held.copies,
            "x",
            SealedExpect::Any,
            NOW,
        )
        .unwrap();
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "rv", NOW).unwrap(),
        RequestStatus::Unverified(_)
    ));
}

/// A Registry writer raises the Headquarters lease's term and then resets it. M signs in its own
/// epoch, never the lease's, so the scope is not frozen and x is still revoked.
#[test]
fn a_raised_and_reset_lease_term_does_not_freeze_a_scope() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", None, true);
    let _b = station(&registry, &authority, "b", None, false);
    let _x = station(&registry, &authority, "x", None, false);
    a.seal_m_key(&authority.m, &authority.m_cert(), &named(&["a"]), NOW)
        .unwrap();
    let signer = a.open_m_signer().unwrap().unwrap();
    let signer = a.take_up_m_key(signer, &EpochStore::Registry, NOW).unwrap();
    let a = a.into_builder().signer(signer).build();
    assert!(registry.elect("a", Duration::from_secs(600)).unwrap());
    a.put_scope_key(&op(), &named(&["a", "x"]), NOW).unwrap();
    let lease = dir.path().join("headquarters").join("lease.json");
    std::fs::write(
        &lease,
        serde_json::to_vec(&serde_json::json!({
            "station": "a", "expires": unix_now() + 600.0, "term": 1_000_000_u64
        }))
        .unwrap(),
    )
    .unwrap();
    a.grant_station(&op(), &Recipient::named("b"), NOW).unwrap();
    let record = registry.sealed_value(&key_name(&op())).unwrap().unwrap();
    assert_eq!(record.copies["s:sig"].key, "1", "M signs in its own epoch");
    std::fs::remove_file(&lease).unwrap();
    assert!(registry.elect("a", Duration::from_secs(600)).unwrap());
    a.revoke_station(&op(), "x", NOW).unwrap();
}

/// M's epoch rises each time a Station takes its key up, from what is kept and what this Station
/// accepted, so a lowered epoch file cannot make it sign below a record it read.
#[test]
fn m_s_epoch_rises_at_each_take_up_and_never_below_what_was_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", None, true);
    let epoch = dir.path().join("epoch");
    let signer = Signer::new(authority.m.clone(), authority.m_cert());
    let first = a
        .take_up_m_key(signer.clone(), &EpochStore::File(epoch.clone()), NOW)
        .unwrap();
    assert_eq!(first.term().unwrap(), 1);
    let second = a
        .take_up_m_key(signer.clone(), &EpochStore::File(epoch.clone()), NOW)
        .unwrap();
    assert_eq!(second.term().unwrap(), 2);
    let a = a.into_builder().signer(second).build();
    a.put_scope_key(&op(), &named(&["a"]), NOW).unwrap();
    // An epoch file put back at 0, or one not signed by M, starts from what a accepted.
    std::fs::write(&epoch, signer.epoch_statement(0)).unwrap();
    let third = a
        .take_up_m_key(signer.clone(), &EpochStore::File(epoch.clone()), NOW)
        .unwrap();
    assert_eq!(third.term().unwrap(), 3);
    let forger = Signer::new(Arc::new(SigningKey::generate()), authority.m_cert());
    std::fs::write(&epoch, forger.epoch_statement(1_000_000)).unwrap();
    let fourth = a
        .take_up_m_key(signer, &EpochStore::File(epoch), NOW)
        .unwrap();
    assert_eq!(fourth.term().unwrap(), 3);
}

/// A gateway a moment ahead of the Station is served; one far ahead is left for later, not failed;
/// one that asks to stay valid longer than the Station allows is refused.
#[test]
fn a_request_a_moment_ahead_is_served_one_far_ahead_waits_and_a_long_one_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    a.put_scope_key(&op(), &named(&["a"]), NOW).unwrap();
    let gateway = authority.gateway_signer();
    let send = |id: &str, name: &str, lifetime: f64, at: f64| {
        ask(
            registry.as_ref(),
            &authority.trust(),
            id,
            &put(name, "operation:alpha", PLANTED),
            &named(&["a"]),
            Some((&gateway, lifetime)),
            at,
        )
        .unwrap();
    };
    send("skew", "one", 300.0, NOW + 1.0);
    send("later", "two", 300.0, NOW + 3_600.0);
    send("long", "three", 3_600.0, NOW);
    let mut answered = a.serve_requests(NOW).unwrap();
    answered.sort();
    assert_eq!(answered, ["long", "skew"]);
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "skew", NOW).unwrap(),
        RequestStatus::Done(_)
    ));
    assert_eq!(
        status(registry.as_ref(), &authority.trust(), "later", NOW).unwrap(),
        RequestStatus::Pending
    );
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "long", NOW).unwrap(),
        RequestStatus::Failed(why) if why.contains("allows at most")
    ));
    // A Station that allows longer takes it.
    let lenient = authority
        .trust()
        .into_builder()
        .request_lifetime_max(7_200.0)
        .build();
    assert!(lenient.request_lifetime_max() > 3_600.0);
    // A certificate dated a moment ahead holds as well.
    let ahead = Certificate::issue(
        &authority.root,
        "m",
        &authority.m.public_key(),
        BTreeSet::from([Purpose::ScopeKeyRecords]),
        1,
        (NOW + 30.0, NOW + DAY),
    );
    assert!(
        authority
            .trust()
            .certified(&ahead, Purpose::ScopeKeyRecords, NOW)
            .is_ok()
    );
    assert!(
        authority
            .trust()
            .into_builder()
            .clock_skew(0.0)
            .build()
            .certified(&ahead, Purpose::ScopeKeyRecords, NOW)
            .is_err()
    );
}

/// A Station picks its certificate up from its sealing directory and puts it in the Registry for
/// the others; one for keys it does not hold is not taken, and what is missing is a weakening.
#[test]
fn a_station_picks_its_certificate_up_and_reports_when_it_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let local = dir.path().join("sealing.cert");
    let key = Arc::new(SealingKey::generate());
    let answers = Arc::new(SigningKey::generate());
    let vault = Vault::builder(registry.clone(), "d", key)
        .trust(authority.trust())
        .identity(StationIdentity::new(answers.clone(), Some(local.clone())))
        .clock(|| NOW)
        .build();
    let missing = vault.weakenings(NOW);
    assert!(
        missing.iter().any(|why| why.contains("not certified")),
        "{missing:?}"
    );
    // A certificate for another sealing key is not this Station's.
    let (other, _) = bare(&registry, "d2", authority.trust());
    let mut wrong = certificate_for(&other, &answers, &authority.root, None, false);
    wrong.certificate = Certificate::issue_station(
        &authority.root,
        "d",
        &other.key.public_key().to_text(),
        &answers.public_key(),
        false,
        1,
        (NOW - 1.0, NOW + DAY),
    );
    std::fs::write(&local, wrong.to_json()).unwrap();
    assert!(vault.publish_own_certificate(NOW).is_err());
    let right = certificate_for(&vault, &answers, &authority.root, None, false);
    std::fs::write(&local, right.to_json()).unwrap();
    assert_eq!(vault.publish_own_certificate(NOW).unwrap(), right);
    assert_eq!(
        station_certificate(registry.as_ref(), "d").unwrap(),
        Some(right)
    );
    assert!(vault.weakenings(NOW).is_empty());
}

#[test]
fn rotation_keeps_peer_trust_until_signed_retirement() {
    use crate::directorates::q::sealing::{Revocation, StationCredential, publish_revocation};

    let dir = tempfile::tempdir().unwrap();
    let registry = registry(dir.path());
    let authority = Authority::new();
    let (a, answers) = bare(&registry, "a", authority.trust());
    let (b, _) = bare(
        &registry,
        "b",
        authority
            .trust()
            .into_builder()
            .revocation_refresh(0.0)
            .build(),
    );
    let sealing = a.key.public_key();
    let at = |serial, from, until| StationCertificate {
        certificate: Certificate::issue_station(
            &authority.root,
            "a",
            &sealing.to_text(),
            &answers.public_key(),
            false,
            serial,
            (from, until),
        ),
        issuer: None,
    };
    let old = at(1, NOW - DAY, NOW + 14.0 * DAY);
    let replacement = at(2, NOW - 1.0, NOW + 30.0 * DAY);
    let pending = at(3, NOW + 1.0, NOW + 30.0 * DAY);
    assert!(a.candidate_station_credential(pending, NOW).is_err());

    publish_station_certificate(registry.as_ref(), &old, "a", NOW).unwrap();
    let first = a.candidate_station_credential(old, NOW).unwrap();
    let next = a
        .candidate_station_credential(replacement.clone(), NOW)
        .unwrap();
    publish_station_certificate(registry.as_ref(), &replacement, "a", NOW).unwrap();
    assert_eq!(a.own_certificate(NOW).unwrap(), replacement);
    assert_eq!(
        b.certified_key(&Recipient::named("a"), false, NOW).unwrap(),
        sealing
    );

    let check = |credential: &StationCredential, now| {
        let target = "/v1/station/credential";
        let proof = credential.header_value("GET", target, now).unwrap();
        b.trust().verify_station_proof(&proof, "GET", target, now)
    };
    assert_eq!(check(&first, NOW).unwrap().serial, 1);
    assert_eq!(check(&next, NOW).unwrap().serial, 2);
    let retire = NOW + 7.0 * DAY;
    let revocation = Revocation::issue(&authority.root, "station:a", 1, retire);
    publish_revocation(registry.as_ref(), &revocation, "operator", retire).unwrap();
    assert_eq!(
        b.trust()
            .refresh_revocations(registry.as_ref(), retire)
            .unwrap(),
        1
    );
    assert!(check(&first, retire).is_err());
    assert_eq!(check(&next, retire).unwrap().serial, 2);
}

/// The request's content, window and Stations stay bound, and purposes stay apart.
#[test]
fn purposes_are_not_interchangeable_and_a_request_s_content_is_bound() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let _b = station(&registry, &authority, "b", None, false);
    a.put_scope_key(&op(), &named(&["a", "b"]), NOW).unwrap();
    // The gateway's key, certified for requests only, cannot sign a scope-key record.
    let held = registry.sealed_value(&key_name(&op())).unwrap().unwrap();
    let mut copies: BTreeMap<String, SealedCopy> = held
        .copies
        .iter()
        .filter(|(label, _)| !label.starts_with("s:"))
        .map(|(label, copy)| (label.clone(), copy.clone()))
        .collect();
    copies.extend(authority.gateway_signer().sign_record(
        op().as_str(),
        5,
        held.revision + 1,
        &copies,
    ));
    registry
        .store_sealed(
            &key_name(&op()),
            &copies,
            "x",
            SealedExpect::Revision(held.revision),
            NOW,
        )
        .unwrap();
    let reader = station(&registry, &authority, "r", None, false);
    assert!(matches!(
        reader.scope_key_info(&op()),
        Err(VaultError::Untrusted(_, why)) if why.contains("scope-key-records")
    ));
    // A request whose copy for a was swapped, and b's copy dropped, is refused.
    let fresh = tempfile::tempdir().unwrap();
    let registry = self::registry(fresh.path());
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let _b = station(&registry, &authority, "b", None, false);
    a.put_scope_key(&op(), &named(&["a", "b"]), NOW).unwrap();
    ask(
        registry.as_ref(),
        &authority.trust(),
        "q",
        &put("token", "operation:alpha", "honest"),
        &named(&["a", "b"]),
        Some((&authority.gateway_signer(), 300.0)),
        NOW,
    )
    .unwrap();
    let mut record = registry.sealed_value("secret-request/q").unwrap().unwrap();
    record.copies.remove("b");
    let plain = serde_json::to_vec(&put("token", "operation:alpha", PLANTED)).unwrap();
    let public = a.key.public_key();
    record.copies.insert(
        "a".to_owned(),
        SealedCopy {
            key: public.to_text(),
            sealed: base64_text(&public.seal(&plain).unwrap()),
        },
    );
    registry.remove_sealed("secret-request/q").unwrap();
    registry
        .store_sealed(
            "secret-request/q",
            &record.copies,
            "x",
            SealedExpect::Absent,
            NOW,
        )
        .unwrap();
    a.serve_requests(NOW).unwrap();
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "q", NOW).unwrap(),
        RequestStatus::Failed(why) if why.contains("does not cover")
    ));
    assert!(matches!(a.read_value("token"), Err(VaultError::NotFound)));
}

/// The trust file keeps the new settings, and refuses what cannot work.
#[test]
fn the_trust_file_keeps_its_settings_and_refuses_what_cannot_work() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(TRUST_FILE);
    let file = TrustFile {
        roots: vec![SigningKey::generate().public_key().to_text()],
        uncertified_stations: true,
        clock_skew: Some(30.0),
        request_lifetime_max: Some(120.0),
        ..TrustFile::default()
    };
    file.save(&path).unwrap();
    assert_eq!(TrustFile::open(&path).unwrap(), file);
    let trust = file.trust().unwrap();
    assert!(trust.accepts_uncertified_stations());
    assert_eq!(trust.clock_skew(), 30.0);
    assert_eq!(trust.request_lifetime_max(), 120.0);
    for bad in [
        TrustFile {
            clock_skew: Some(-1.0),
            ..TrustFile::default()
        },
        TrustFile {
            request_lifetime_max: Some(0.0),
            ..TrustFile::default()
        },
    ] {
        assert!(bad.trust().is_err());
    }
}

use crate::directorates::registry::suite::{Store, backend_tests};

backend_tests!(a_certified_signed_request_round_holds_on_every_backend,);

/// On every backend: a request is sealed to certified keys only, answered with a signed answer, and
/// not served again once put back.
fn a_certified_signed_request_round_holds_on_every_backend(store: &dyn Store) {
    let authority = Authority::new();
    let registry: Arc<dyn RegistryBackend> = store.handle();
    let a = station(&registry, &authority, "a", Some(authority.m_signer()), true);
    let b = station(&registry, &authority, "b", None, false);
    let x = station(&registry, &authority, "x", None, false);
    a.put_scope_key(&op(), &named(&["a", "b"]), NOW).unwrap();
    impersonate(&registry, "b", &x);
    let gateway = authority.gateway_signer();
    ask(
        registry.as_ref(),
        &authority.trust(),
        "round",
        &put("token", "operation:alpha", PLANTED),
        &named(&["a", "b"]),
        Some((&gateway, 300.0)),
        NOW,
    )
    .unwrap();
    let saved = registry
        .sealed_value("secret-request/round")
        .unwrap()
        .unwrap();
    let sealed = from_base64(&saved.copies["b"].sealed).unwrap();
    assert!(x.key.open(&sealed).is_none());
    assert_eq!(a.serve_requests(NOW).unwrap(), ["round"]);
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "round", NOW).unwrap(),
        RequestStatus::Done(_)
    ));
    assert_eq!(b.read_value("token").unwrap().value.as_str(), PLANTED);
    registry.remove_sealed("secret-result/round").unwrap();
    registry
        .store_sealed(
            "secret-request/round",
            &saved.copies,
            "x",
            SealedExpect::Absent,
            NOW,
        )
        .unwrap();
    assert!(a.serve_requests(NOW).unwrap().is_empty());
    assert_eq!(b.serve_requests(NOW).unwrap(), ["round"]);
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "round", NOW).unwrap(),
        RequestStatus::Failed(why) if why.contains("ask again")
    ));
    assert_eq!(
        station_certificate(registry.as_ref(), "b")
            .unwrap()
            .unwrap()
            .station(),
        Some("b")
    );
}
