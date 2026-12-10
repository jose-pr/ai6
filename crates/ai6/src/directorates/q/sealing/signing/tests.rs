use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::directorates::q::sealing::{
    Marks, Recipient, RequestStatus, Scope, SealingKey, SecretRequest, Vault, ask, status,
};
use crate::directorates::registry::backend::RegistryBackend;
use crate::directorates::registry::sealed::{SealedExpect, StationSealingKey};
use crate::directorates::registry::store::FileRegistry;
use serde::Serialize;

const NOW: f64 = 1_790_000_000.0;
const PLANTED: &str = "planted-secret-0451";
const KEY_RECORD: &str = "scope-key/operation:alpha";

fn blank() -> SealedCopy {
    SealedCopy {
        key: String::new(),
        sealed: String::new(),
    }
}

/// A key record's copies without the signature a signer added.
fn unsigned_part(
    record: &crate::directorates::registry::sealed::SealedRecord,
) -> BTreeMap<String, SealedCopy> {
    record
        .copies
        .iter()
        .filter(|(label, _)| !label.starts_with("s:"))
        .map(|(label, copy)| (label.clone(), copy.clone()))
        .collect()
}

fn op() -> Scope {
    Scope::operation("alpha").unwrap()
}

fn purposes(all: &[Purpose]) -> BTreeSet<Purpose> {
    all.iter().copied().collect()
}

fn both() -> BTreeSet<Purpose> {
    purposes(&[Purpose::ScopeKeyRecords, Purpose::SecretRequests])
}

/// A root a person trusts and M's key under it.
struct Authority {
    root: SigningKey,
    m: Arc<SigningKey>,
}

impl Authority {
    fn new() -> Self {
        Self {
            root: SigningKey::generate(),
            m: Arc::new(SigningKey::generate()),
        }
    }

    fn trust(&self) -> Trust {
        Trust::builder(vec![self.root.public_key()])
            .revocation_refresh(0.0)
            .build()
    }

    fn certificate(&self, key: &SigningKey, serial: u64, window: (f64, f64)) -> Certificate {
        Certificate::issue(&self.root, "m", &key.public_key(), both(), serial, window)
    }

    /// M's signer at `term`, certified for a day around NOW.
    fn signer(&self, term: u64) -> Signer {
        let certificate = self.certificate(&self.m, 1, (NOW - 100.0, NOW + 86_400.0));
        Signer::builder(self.m.clone(), certificate)
            .term(move || Some(term))
            .build()
    }

    /// A Station that trusts this root, certified by it (Headquarters-eligible) in the Registry.
    fn station(
        &self,
        registry: &Arc<dyn RegistryBackend>,
        name: &str,
        signer: Option<Signer>,
    ) -> Vault {
        let vault = station(registry, name, self.trust(), signer);
        certify(registry, vault, &self.root, None, true)
    }
}

/// `vault` with a key to sign its answers with, and a certificate for its keys from `issuer` (with
/// `chain`, M's certificate, when the issuer is not a root) in the Registry.
fn certify(
    registry: &Arc<dyn RegistryBackend>,
    vault: Vault,
    issuer: &SigningKey,
    chain: Option<Certificate>,
    headquarters: bool,
) -> Vault {
    let answers = Arc::new(SigningKey::generate());
    let held = StationCertificate {
        certificate: Certificate::issue_station(
            issuer,
            vault.station(),
            &vault.key.public_key().to_text(),
            &answers.public_key(),
            headquarters,
            1,
            (NOW - 10_000.0, NOW + 86_400.0),
        ),
        issuer: chain,
    };
    crate::directorates::q::sealing::publish_station_certificate(
        registry.as_ref(),
        &held,
        vault.station(),
        NOW,
    )
    .unwrap();
    vault
        .into_builder()
        .identity(crate::directorates::q::sealing::StationIdentity::new(
            answers, None,
        ))
        .build()
}

fn registry(dir: &std::path::Path) -> Arc<dyn RegistryBackend> {
    Arc::new(FileRegistry::open(dir))
}

fn station(
    registry: &Arc<dyn RegistryBackend>,
    name: &str,
    trust: Trust,
    signer: Option<Signer>,
) -> Vault {
    let key = Arc::new(SealingKey::generate());
    registry
        .publish_sealing_key(&StationSealingKey::new(name, key.public_key().to_text()))
        .unwrap();
    let vault = Vault::builder(registry.clone(), name, key)
        .trust(trust)
        .marks(Arc::new(Marks::in_memory()))
        .clock(|| NOW)
        .build();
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

/// `a` and `b` in the scope, both able to sign as M at term 1, and `c` outside it that cannot.
fn fleet(
    dir: &std::path::Path,
    authority: &Authority,
) -> (Arc<dyn RegistryBackend>, Vault, Vault, Vault) {
    let registry = registry(dir);
    let a = authority.station(&registry, "a", Some(authority.signer(1)));
    let b = authority.station(&registry, "b", Some(authority.signer(1)));
    let c = authority.station(&registry, "c", None);
    a.put_scope_key(&op(), &named(&["a", "b"]), NOW).unwrap();
    a.write_value("forge", &op(), PLANTED, SealedExpect::Absent, NOW)
        .unwrap();
    (registry, a, b, c)
}

#[test]
fn a_record_m_signed_is_read_by_every_station_and_carries_its_term_and_revision() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, b, _c) = fleet(dir.path(), &authority);
    assert_eq!(b.read_value("forge").unwrap().value.as_str(), PLANTED);
    let record = registry.sealed_value(KEY_RECORD).unwrap().unwrap();
    assert_eq!(record.revision, 1);
    assert_eq!(record.copies[SIGNATURE].key, "1");
    assert!(record.copies.contains_key(CERTIFICATE));
    // A grant and a rotation are records too, and each is signed in the revision it gets.
    a.grant_station(&op(), &Recipient::named("b"), NOW).unwrap();
    a.rotate_scope_key(&op(), NOW).unwrap();
    assert_eq!(b.read_value("forge").unwrap().value.as_str(), PLANTED);
    let record = registry.sealed_value(KEY_RECORD).unwrap().unwrap();
    assert!(record.revision > 1);
}

#[test]
fn an_unsigned_record_is_refused_by_a_station_that_pins_a_root() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let writer = station(&registry, "w", Trust::unsigned(), None);
    let reader = station(&registry, "r", authority.trust(), None);
    writer
        .put_scope_key(&op(), &named(&["w", "r"]), NOW)
        .unwrap();
    assert!(matches!(
        reader.scope_key_info(&op()),
        Err(VaultError::Unsigned(_))
    ));
    let none = station(&registry, "n", Trust::default(), None);
    assert!(matches!(
        none.scope_key_info(&op()),
        Err(VaultError::Unsigned(_))
    ));
    assert!(none.trust().weakenings()[0].contains("pins no root"));
    assert!(Trust::unsigned().weakenings()[0].contains("accepted unsigned"));
    assert!(Trust::unsigned().weakenings()[1].contains("no certificate"));
    assert!(authority.trust().weakenings().is_empty());
}

/// A Station outside the scope forges a rotation, unsigned or signed by
/// a key of its own, and its records are refused.
#[test]
fn a_forged_rotation_is_refused_whether_unsigned_or_signed_by_a_key_no_root_certified() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, b, _c) = fleet(dir.path(), &authority);
    let held = registry.sealed_value(KEY_RECORD).unwrap().unwrap();
    // A record naming another key ID, with the real record's signature copied onto it.
    let mut forged = held.copies.clone();
    let real_id = forged
        .keys()
        .find(|label| label.starts_with("i:"))
        .unwrap()
        .clone();
    forged.remove(&real_id);
    forged.insert("i:00000000000000000000000000000000".to_owned(), blank());
    registry
        .store_sealed(KEY_RECORD, &forged, "c", SealedExpect::Revision(1), NOW)
        .unwrap();
    for victim in [&a, &b] {
        let refused = victim.read_value("forge").unwrap_err();
        assert!(
            matches!(&refused, VaultError::Untrusted(_, why) if why.contains("does not cover")),
            "{refused}"
        );
    }
    // The same record with no signature at all.
    forged.retain(|label, _| !label.starts_with("s:"));
    registry
        .store_sealed(KEY_RECORD, &forged, "c", SealedExpect::Revision(2), NOW)
        .unwrap();
    for victim in [&a, &b] {
        assert!(matches!(
            victim.read_value("forge"),
            Err(VaultError::Unsigned(_))
        ));
    }
    assert!(matches!(
        a.rotate_scope_key(&op(), NOW),
        Err(VaultError::Unsigned(_))
    ));
    // The same forgery signed by a root and a key the attacker made.
    let attacker = Authority::new();
    let certificate = attacker.certificate(&attacker.m, 1, (NOW - 100.0, NOW + 86_400.0));
    let signer = Signer::builder(attacker.m.clone(), certificate)
        .term(|| Some(1))
        .build();
    let mut signed = forged.clone();
    let signature = signer.sign_record(op().as_str(), 1, 4, &forged);
    signed.extend(signature);
    registry
        .store_sealed(KEY_RECORD, &signed, "c", SealedExpect::Revision(3), NOW)
        .unwrap();
    let refused = b.read_value("forge").unwrap_err();
    assert!(
        matches!(&refused, VaultError::Untrusted(_, why) if why.contains("not signed by a root")),
        "{refused}"
    );
}

/// A revoked Station puts the record from before its revoke back. The
/// signed revision is the old one, so it fails even on a Station that remembers nothing.
#[test]
fn a_rolled_back_record_is_refused_even_by_a_station_with_no_marks() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, _b, _c) = fleet(dir.path(), &authority);
    let before = registry.sealed_value(KEY_RECORD).unwrap().unwrap();
    a.revoke_station(&op(), "b", NOW).unwrap();
    registry
        .store_sealed(KEY_RECORD, &before.copies, "b", SealedExpect::Any, NOW)
        .unwrap();
    // `a` has its marks; a fresh vault of the same Station has none.
    let fresh = Vault::builder(registry.clone(), "a", a.key.clone())
        .trust(authority.trust())
        .clock(|| NOW)
        .build();
    for vault in [&a, &fresh] {
        let refused = vault
            .write_value("forge", &op(), "after", SealedExpect::Any, NOW)
            .unwrap_err();
        assert!(
            matches!(refused, VaultError::Rollback(_) | VaultError::Untrusted(..)),
            "{refused}"
        );
    }
    let refused = fresh.read_value("forge").unwrap_err();
    assert!(
        matches!(&refused, VaultError::Untrusted(_, why) if why.contains("revision")),
        "{refused}"
    );
}

#[test]
fn an_expired_m_certificate_is_refused_and_so_is_one_not_yet_valid() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let clock = Arc::new(AtomicU64::new(NOW.to_bits()));
    let short = authority.certificate(&authority.m, 1, (NOW - 100.0, NOW + 10.0));
    let signer = Signer::builder(authority.m.clone(), short)
        .term(|| Some(1))
        .build();
    let a = authority.station(&registry, "a", Some(signer));
    let ticking = clock.clone();
    let reader = authority
        .station(&registry, "r", None)
        .into_builder()
        .clock(move || f64::from_bits(ticking.load(Ordering::SeqCst)))
        .build();
    a.put_scope_key(&op(), &named(&["a", "r"]), NOW).unwrap();
    assert!(reader.scope_key_info(&op()).unwrap().is_some());
    // Past the end, beyond the clock skew allowed.
    clock.store(
        (NOW + 10.0 + DEFAULT_CLOCK_SKEW + 1.0).to_bits(),
        Ordering::SeqCst,
    );
    let refused = reader.scope_key_info(&op()).unwrap_err();
    assert!(
        matches!(&refused, VaultError::Untrusted(_, why) if why.contains("expired")),
        "{refused}"
    );
    clock.store((NOW - 1_000.0).to_bits(), Ordering::SeqCst);
    let refused = reader.scope_key_info(&op()).unwrap_err();
    assert!(
        matches!(&refused, VaultError::Untrusted(_, why) if why.contains("not valid yet")),
        "{refused}"
    );
}

/// What the epoch enforces, and no more: once a scope's record was signed in a higher epoch, a
/// signer still in a lower one is refused for that scope, by its own Station before it writes and
/// by every other Station when its record is planted.
#[test]
fn a_signer_in_a_lower_epoch_is_refused_for_a_scope_signed_in_a_higher_one() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    // The same key and certificate, opened by whichever Station holds the lease.
    let old = authority.station(&registry, "old", Some(authority.signer(1)));
    let new = authority.station(&registry, "new", Some(authority.signer(2)));
    let reader = authority.station(&registry, "r", None);
    old.put_scope_key(&op(), &named(&["old", "new", "r"]), NOW)
        .unwrap();
    old.write_value("forge", &op(), PLANTED, SealedExpect::Absent, NOW)
        .unwrap();
    assert!(reader.read_value("forge").is_ok());
    // The election: the new Headquarters writes in term 2, and the verifiers accept it.
    new.rotate_scope_key(&op(), NOW).unwrap();
    assert!(reader.read_value("forge").is_ok());
    let held = registry.sealed_value(KEY_RECORD).unwrap().unwrap();
    assert_eq!(held.copies[SIGNATURE].key, "2");
    // The old one has not noticed. Its own marks stop it before it writes.
    let refused = old.revoke_station(&op(), "r", NOW).unwrap_err();
    assert!(matches!(refused, VaultError::Rollback(_)), "{refused}");
    // A record it signed in term 1 at the next revision is valid but below the mark.
    let mut planted = unsigned_part(&held);
    let next = held.revision + 1;
    let signature = authority
        .signer(1)
        .sign_record(op().as_str(), 1, next, &planted);
    planted.extend(signature);
    registry
        .store_sealed(
            KEY_RECORD,
            &planted,
            "old",
            SealedExpect::Revision(held.revision),
            NOW,
        )
        .unwrap();
    let refused = reader.read_value("forge").unwrap_err();
    assert!(matches!(refused, VaultError::Rollback(_)), "{refused}");
}

#[test]
fn a_replaced_m_key_is_refused_once_the_next_certificate_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, b, _c) = fleet(dir.path(), &authority);
    let reader_marks = Arc::new(Marks::in_memory());
    let reader = Vault::builder(registry.clone(), "b", b.key.clone())
        .trust(authority.trust())
        .marks(reader_marks)
        .clock(|| NOW)
        .build();
    assert!(reader.read_value("forge").is_ok());
    // The root certifies M's next key at serial 2; M signs every record again with it.
    let next = Arc::new(SigningKey::generate());
    let certificate = authority.certificate(&next, 2, (NOW - 100.0, NOW + 86_400.0));
    let resigner = station(
        &registry,
        "m2",
        authority.trust(),
        Some(Signer::builder(next, certificate).term(|| Some(1)).build()),
    );
    assert_eq!(resigner.resign_scope_keys(NOW).unwrap(), 1);
    assert!(reader.read_value("forge").is_ok());
    // The old key, leaked, signs a record at the next revision: its serial is below the one seen.
    let held = registry.sealed_value(KEY_RECORD).unwrap().unwrap();
    let mut forged = unsigned_part(&held);
    forged.insert("i:11111111111111111111111111111111".to_owned(), blank());
    let signature = authority
        .signer(1)
        .sign_record(op().as_str(), 1, held.revision + 1, &forged);
    forged.extend(signature);
    registry
        .store_sealed(
            KEY_RECORD,
            &forged,
            "c",
            SealedExpect::Revision(held.revision),
            NOW,
        )
        .unwrap();
    let refused = reader.read_value("forge").unwrap_err();
    assert!(matches!(refused, VaultError::Rollback(_)), "{refused}");
    drop(a);
}

fn grant(scope: &str, station: &str) -> SecretRequest {
    SecretRequest::Grant {
        scope: scope.to_owned(),
        station: station.to_owned(),
        pin: None,
    }
}

fn failure(registry: &Arc<dyn RegistryBackend>, authority: &Authority, id: &str) -> String {
    match status(registry.as_ref(), &authority.trust(), id, NOW).unwrap() {
        RequestStatus::Failed(why) => why,
        other => panic!("{other:?}"),
    }
}

fn requester(authority: &Authority) -> Signer {
    Signer::new(
        authority.m.clone(),
        authority.certificate(&authority.m, 1, (NOW - 100.0, NOW + 86_400.0)),
    )
}

#[test]
fn a_request_the_requester_signed_is_served_and_one_unsigned_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, _b, c) = fleet(dir.path(), &authority);
    let signer = requester(&authority);
    ask(
        registry.as_ref(),
        &authority.trust(),
        "good",
        &grant("operation:alpha", "c"),
        &named(&["a"]),
        Some((&signer, 600.0)),
        NOW,
    )
    .unwrap();
    ask(
        registry.as_ref(),
        &authority.trust(),
        "bare",
        &grant("operation:alpha", "c"),
        &named(&["a"]),
        None,
        NOW,
    )
    .unwrap();
    let mut answered = a.serve_requests(NOW).unwrap();
    answered.sort();
    assert_eq!(answered, ["bare", "good"]);
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "good", NOW).unwrap(),
        RequestStatus::Done(_)
    ));
    assert!(failure(&registry, &authority, "bare").contains("not signed"));
    // Only the signed one changed anything: c was granted once, by the signed request.
    assert!(c.read_value("forge").is_ok());
}

#[test]
fn a_request_signed_by_an_uncertified_key_or_expired_or_altered_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, _b, _c) = fleet(dir.path(), &authority);
    let outsider = Authority::new();
    ask(
        registry.as_ref(),
        &authority.trust(),
        "outsider",
        &grant("operation:alpha", "c"),
        &named(&["a"]),
        Some((&requester(&outsider), 600.0)),
        NOW,
    )
    .unwrap();
    ask(
        registry.as_ref(),
        &authority.trust(),
        "stale",
        &grant("operation:alpha", "c"),
        &named(&["a"]),
        Some((&requester(&authority), 10.0)),
        NOW - 1_000.0,
    )
    .unwrap();
    // A signed request whose content was swapped for another after it was signed.
    ask(
        registry.as_ref(),
        &authority.trust(),
        "swapped",
        &grant("operation:alpha", "b"),
        &named(&["a"]),
        Some((&requester(&authority), 600.0)),
        NOW,
    )
    .unwrap();
    let mut record = registry
        .sealed_value("secret-request/swapped")
        .unwrap()
        .unwrap();
    let swapped = serde_json::to_vec(&grant("operation:alpha", "c")).unwrap();
    record.copies.insert(
        "a".to_owned(),
        SealedCopy {
            key: a.key.public_key().to_text(),
            sealed: base64_text(&a.key.public_key().seal(&swapped).unwrap()),
        },
    );
    registry
        .store_sealed(
            "secret-request/swapped",
            &record.copies,
            "c",
            SealedExpect::Any,
            NOW,
        )
        .unwrap();
    a.serve_requests(NOW).unwrap();
    assert!(failure(&registry, &authority, "outsider").contains("not signed by a root"));
    assert!(failure(&registry, &authority, "stale").contains("expired"));
    assert!(failure(&registry, &authority, "swapped").contains("does not cover"));
    let held = a.scope_key_info(&op()).unwrap().unwrap();
    assert_eq!(
        held.stations,
        BTreeSet::from(["a".to_owned(), "b".to_owned()])
    );
}

#[test]
fn a_station_that_holds_no_signing_key_leaves_a_key_change_for_one_that_does() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, _b, c) = fleet(dir.path(), &authority);
    // c holds no wrap, but it is asked as well: it must neither answer nor claim.
    let signer = requester(&authority);
    ask(
        registry.as_ref(),
        &authority.trust(),
        "g",
        &grant("operation:alpha", "c"),
        &named(&["a", "c"]),
        Some((&signer, 600.0)),
        NOW,
    )
    .unwrap();
    assert!(c.serve_requests(NOW).unwrap().is_empty());
    assert_eq!(
        status(registry.as_ref(), &authority.trust(), "g", NOW).unwrap(),
        RequestStatus::Pending
    );
    assert_eq!(a.serve_requests(NOW).unwrap(), ["g"]);
    assert!(matches!(
        status(registry.as_ref(), &authority.trust(), "g", NOW).unwrap(),
        RequestStatus::Done(_)
    ));
}

#[test]
fn m_s_key_sealed_in_the_registry_opens_only_for_the_stations_it_is_sealed_to() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let registry = registry(dir.path());
    let a = authority.station(&registry, "a", None);
    let b = authority.station(&registry, "b", None);
    let outsider = authority.station(&registry, "x", None);
    let certificate = authority.certificate(&authority.m, 1, (NOW - 100.0, NOW + 86_400.0));
    a.seal_m_key(&authority.m, &certificate, &named(&["a", "b"]), NOW)
        .unwrap();
    assert!(outsider.open_m_signer().unwrap().is_none());
    let signer = b.open_m_signer().unwrap().unwrap();
    // Opened, M's key signs nothing until a Station takes it up, raising M's epoch.
    assert!(matches!(signer.term(), Err(VaultError::NoTerm)));
    let signer = b.take_up_m_key(signer, &EpochStore::Registry, NOW).unwrap();
    assert_eq!(signer.term().unwrap(), 1);
    let b = b.into_builder().signer(signer).build();
    b.put_scope_key(&op(), &named(&["b"]), NOW).unwrap();
    let held = registry.sealed_value(KEY_RECORD).unwrap().unwrap();
    assert_eq!(held.copies[SIGNATURE].key, "1");
    // The next Station to take it up signs in the next epoch.
    let again = a.open_m_signer().unwrap().unwrap();
    let again = a.take_up_m_key(again, &EpochStore::Registry, NOW).unwrap();
    assert_eq!(again.term().unwrap(), 2);
    // A key not taken up signs nothing.
    let idle = a
        .open_m_signer()
        .unwrap()
        .map(|signer| a.into_builder().signer(signer).build())
        .unwrap();
    assert!(matches!(
        idle.grant_station(&op(), &Recipient::named("a"), NOW),
        Err(VaultError::NotNamed | VaultError::NoTerm)
    ));
}

#[test]
fn trust_files_and_certificates_round_trip_and_a_changed_certificate_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let path = dir.path().join(TRUST_FILE);
    assert_eq!(TrustFile::open(&path).unwrap(), TrustFile::default());
    let file = TrustFile {
        roots: vec![authority.root.public_key().to_text()],
        revocation_refresh: Some(0.0),
        ..TrustFile::default()
    };
    file.save(&path).unwrap();
    assert_eq!(TrustFile::open(&path).unwrap(), file);
    assert_eq!(file.trust().unwrap(), authority.trust());
    let bad = TrustFile {
        roots: vec!["ed25519:nothex".to_owned()],
        ..TrustFile::default()
    };
    assert!(bad.trust().is_err());
    let certificate = authority.certificate(&authority.m, 1, (NOW - 1.0, NOW + 1.0));
    let round = Certificate::from_json(&certificate.to_json()).unwrap();
    assert_eq!(round, certificate);
    let mut widened = certificate.clone();
    widened.not_after += 1e9;
    assert!(
        authority
            .trust()
            .certified(&widened, Purpose::ScopeKeyRecords, NOW)
            .is_err()
    );
    let narrow = Certificate::issue(
        &authority.root,
        "gateway",
        &authority.m.public_key(),
        purposes(&[Purpose::SecretRequests]),
        1,
        (NOW - 1.0, NOW + 1.0),
    );
    assert!(
        authority
            .trust()
            .certified(&narrow, Purpose::ScopeKeyRecords, NOW)
            .unwrap_err()
            .contains("does not allow")
    );
    // Widening what a certificate allows breaks the root's signature.
    let mut upgraded = narrow.clone();
    upgraded.purposes.insert(Purpose::ScopeKeyRecords);
    assert!(
        authority
            .trust()
            .certified(&upgraded, Purpose::ScopeKeyRecords, NOW)
            .unwrap_err()
            .contains("not signed by a root")
    );
}

/// A certificate M signs with station-sealing makes a Station a Station and nothing more: one that
/// also claims to sign scope-key records is refused, though M's signature on it holds.
#[test]
fn m_cannot_certify_a_station_as_a_signer() {
    let authority = Authority::new();
    let m_certificate = Certificate::issue(
        &authority.root,
        "m",
        &authority.m.public_key(),
        purposes(&[Purpose::ScopeKeyRecords, Purpose::StationSealing]),
        1,
        (NOW - 100.0, NOW + 86_400.0),
    );
    let answers = SigningKey::generate();
    let sealing = SealingKey::generate().public_key().to_text();
    let mut leaf = Certificate::issue_station(
        &authority.m,
        "d",
        &sealing,
        &answers.public_key(),
        false,
        1,
        (NOW - 1.0, NOW + 86_400.0),
    );
    let held = StationCertificate {
        certificate: leaf.clone(),
        issuer: Some(m_certificate.clone()),
    };
    assert!(
        authority
            .trust()
            .certified_station("d", &held, false, NOW)
            .is_ok()
    );
    leaf.purposes.insert(Purpose::ScopeKeyRecords);
    leaf.signature = hex(&authority.m.sign(&leaf.message()));
    let claims = StationCertificate {
        certificate: leaf,
        issuer: Some(m_certificate),
    };
    let refused = authority
        .trust()
        .certified_station("d", &claims, false, NOW)
        .unwrap_err();
    assert!(refused.contains("more than M may certify"), "{refused}");
}

fn revoke(registry: &Arc<dyn RegistryBackend>, authority: &Authority, subject: &str, serial: u64) {
    crate::directorates::q::sealing::publish_revocation(
        registry.as_ref(),
        &Revocation::issue(&authority.root, subject, serial, NOW),
        "root",
        NOW,
    )
    .unwrap();
}

#[test]
fn a_revoked_m_certificate_is_refused_by_a_station_and_by_the_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, b, _c) = fleet(dir.path(), &authority);
    let gateway = authority.trust();
    assert!(b.read_value("forge").is_ok());
    let before =
        crate::directorates::q::sealing::list_scopes(registry.as_ref(), &gateway, NOW).unwrap();
    assert!(before[0].refused.is_none() && !before[0].stations.is_empty());
    // The root revokes M's serial 1; M's certificate would hold for a day more.
    revoke(&registry, &authority, "m", 1);
    let refused = b.read_value("forge").unwrap_err();
    assert!(
        matches!(&refused, VaultError::Untrusted(_, why) if why.contains("revoked")),
        "{refused}"
    );
    let after =
        crate::directorates::q::sealing::list_scopes(registry.as_ref(), &gateway, NOW).unwrap();
    assert!(after[0].stations.is_empty(), "{after:?}");
    assert!(after[0].refused.as_deref().unwrap().contains("revoked"));
    // A request M's revoked key signed is refused too, not served.
    ask(
        registry.as_ref(),
        &gateway,
        "late",
        &grant("operation:alpha", "c"),
        &named(&["a"]),
        Some((&requester(&authority), 600.0)),
        NOW,
    )
    .unwrap();
    let _ = a.serve_requests(NOW);
    assert!(failure(&registry, &authority, "late").contains("revoked"));
}

#[test]
fn a_revoked_station_certificate_is_no_longer_sealed_to_and_the_station_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, a, _b, c) = fleet(dir.path(), &authority);
    let gateway = authority.trust();
    let recipients = named(&["c"]);
    let request = grant("operation:alpha", "b");
    ask(
        registry.as_ref(),
        &gateway,
        "one",
        &request,
        &recipients,
        None,
        NOW,
    )
    .unwrap();
    assert!(c.weakenings(NOW).is_empty());
    revoke(&registry, &authority, "station:c", 1);
    let refused = ask(
        registry.as_ref(),
        &gateway,
        "two",
        &request,
        &recipients,
        None,
        NOW,
    )
    .unwrap_err();
    assert!(
        matches!(&refused, VaultError::Uncertified(_, why) if why.contains("revoked")),
        "{refused}"
    );
    // c reads its own certificate as revoked, and reports it.
    let said = c.weakenings(NOW).join("\n");
    assert!(said.contains("revoked"), "{said}");
    // The grant to a revoked Station is refused as well.
    let refused = a
        .grant_station(&op(), &Recipient::named("c"), NOW)
        .unwrap_err();
    assert!(matches!(refused, VaultError::Uncertified(..)), "{refused}");
}

#[test]
fn a_revocation_no_pinned_root_signed_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, _a, b, _c) = fleet(dir.path(), &authority);
    let stranger = SigningKey::generate();
    crate::directorates::q::sealing::publish_revocation(
        registry.as_ref(),
        &Revocation::issue(&stranger, "m", 1, NOW),
        "c",
        NOW,
    )
    .unwrap();
    // Altered after signing, and filed under another name than its own.
    let mut altered = Revocation::issue(&authority.root, "m", 2, NOW);
    altered.serial = 1;
    crate::directorates::q::sealing::publish_revocation(registry.as_ref(), &altered, "c", NOW)
        .unwrap();
    let genuine = Revocation::issue(&authority.root, "m", 1, NOW);
    let copies = BTreeMap::from([(
        "revocation".to_owned(),
        SealedCopy {
            key: String::new(),
            sealed: base64_text(genuine.to_json().as_bytes()),
        },
    )]);
    registry
        .store_sealed("secret-revoked/m/9", &copies, "c", SealedExpect::Any, NOW)
        .unwrap();
    assert!(b.read_value("forge").is_ok());
    assert!(!authority.trust().is_revoked("m", 1));
}

#[test]
fn what_a_station_read_of_revocations_outlives_the_record_and_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, _a, _b, _c) = fleet(dir.path(), &authority);
    let kept = dir.path().join(REVOKED_FILE);
    let trust = authority
        .trust()
        .into_builder()
        .revocations_kept(&kept)
        .unwrap()
        .build();
    revoke(&registry, &authority, "m", 1);
    assert_eq!(
        trust.refresh_revocations(registry.as_ref(), NOW).unwrap(),
        1
    );
    assert!(trust.is_revoked("m", 1));
    // A fresh process with an empty Registry still has it; an edited file keeps only what proves.
    let empty = tempfile::tempdir().unwrap();
    let nothing = self::registry(empty.path());
    let restarted = authority
        .trust()
        .into_builder()
        .revocations_kept(&kept)
        .unwrap()
        .build();
    restarted
        .refresh_revocations(nothing.as_ref(), NOW)
        .unwrap();
    assert!(restarted.is_revoked("m", 1));
    let text = std::fs::read_to_string(&kept)
        .unwrap()
        .replace("\"serial\": 1", "\"serial\": 7");
    std::fs::write(&kept, text).unwrap();
    let edited = authority
        .trust()
        .into_builder()
        .revocations_kept(&kept)
        .unwrap()
        .build();
    assert!(!edited.is_revoked("m", 7) && !edited.is_revoked("m", 1));
    // A file that is no revocations is refused, naming it.
    std::fs::write(&kept, "not json").unwrap();
    assert!(
        authority
            .trust()
            .into_builder()
            .revocations_kept(&kept)
            .is_err()
    );
}

#[test]
fn ignoring_revocations_is_the_weakening_an_operator_chooses_and_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, _a, b, _c) = fleet(dir.path(), &authority);
    revoke(&registry, &authority, "m", 1);
    assert!(b.read_value("forge").is_err());
    let weak = authority
        .trust()
        .into_builder()
        .revocations_ignored()
        .build();
    assert!(weak.weakenings().iter().any(|w| w.contains("revoked")));
    assert!(
        authority
            .trust()
            .weakenings()
            .iter()
            .all(|w| !w.contains("revoked"))
    );
    let lenient = Vault::builder(registry.clone(), "b", b.key.clone())
        .trust(weak)
        .marks(Arc::new(Marks::in_memory()))
        .clock(|| NOW)
        .build();
    assert!(lenient.read_value("forge").is_ok());
    // The trust file spells it, and refuses a refresh interval that cannot work.
    let file = TrustFile {
        ignore_revocations: true,
        revocation_refresh: Some(30.0),
        ..TrustFile::default()
    };
    let round: TrustFile = serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
    assert_eq!(round, file);
    assert!(round.trust().unwrap().ignores_revocations());
    for bad in [-1.0, f64::NAN] {
        let file = TrustFile {
            revocation_refresh: Some(bad),
            ..TrustFile::default()
        };
        assert!(file.trust().is_err());
    }
}

#[test]
fn certificates_nobody_revoked_are_unaffected() {
    // A Registry with no revocation records, as every deployed one is now.
    let dir = tempfile::tempdir().unwrap();
    let authority = Authority::new();
    let (registry, _a, b, _c) = fleet(dir.path(), &authority);
    assert!(b.read_value("forge").is_ok());
    let trust = authority.trust();
    assert_eq!(
        trust.refresh_revocations(registry.as_ref(), NOW).unwrap(),
        0
    );
    assert!(!trust.is_revoked("m", 1));
}

#[test]
fn an_epoch_statement_and_a_purpose_read_as_they_were_written() {
    let signer = Authority::new().signer(1);
    let text = signer.epoch_statement(7);
    let (head, tail) = text.split_once(r#""signature":""#).unwrap();
    assert_eq!(head, r#"{"epoch":7,"#);
    let hex = tail.strip_suffix(r#""}"#).unwrap();
    assert_eq!(hex.len(), 128);
    assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(signer.read_epoch(&text), Some(7));
    for purpose in [
        Purpose::ScopeKeyRecords,
        Purpose::SecretRequests,
        Purpose::StationSealing,
        Purpose::SecretAnswers,
        Purpose::Headquarters,
        Purpose::SecretPrompts,
        Purpose::SecretFrontends,
    ] {
        assert_eq!(Purpose::parse(purpose.as_str()), Some(purpose));
    }
    for text in [
        "",
        "unknown",
        r#""headquarters""#,
        "Headquarters",
        "headquarters ",
    ] {
        assert_eq!(Purpose::parse(text), None, "{text}");
    }
}

// Secret prompts: a Station's P-256 prompt key, certified in the same chain as its sealing key.

const DAY: f64 = 86_400.0;

/// An Ed25519 key made from `seed`, so a certificate it signs is the same bytes each run. Its
/// PKCS#8 text is not the key's (nothing here writes it).
fn seeded(seed: u8) -> SigningKey {
    let seed = [seed; 32];
    let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    SigningKey {
        pair,
        pkcs8: Zeroizing::new(seed.to_vec()),
    }
}

/// M's certificate from `authority`'s root, for `purposes`.
fn m_certificate(authority: &Authority, purposes: &[Purpose]) -> Certificate {
    Certificate::issue(
        &authority.root,
        "m",
        &authority.m.public_key(),
        self::purposes(purposes),
        1,
        (NOW - 100.0, NOW + DAY),
    )
}

/// Station `d`'s certificate naming a fresh prompt key, signed by `issuer`.
fn prompt_certificate(
    issuer: &SigningKey,
    chain: Option<Certificate>,
    serial: u64,
    window: (f64, f64),
) -> (StationCertificate, PromptKey) {
    let prompt = PromptKey::generate();
    let sealing = SealingKey::generate().public_key().to_text();
    let held = StationCertificate {
        certificate: Certificate::issue_prompt_station(
            issuer,
            "d",
            &sealing,
            &SigningKey::generate().public_key(),
            prompt.public_key(),
            false,
            serial,
            window,
        ),
        issuer: chain,
    };
    (held, prompt)
}

fn current_window() -> (f64, f64) {
    (NOW - 100.0, NOW + DAY)
}

#[test]
fn a_station_certificate_with_a_prompt_key_verifies_from_the_root_and_through_m() {
    let authority = Authority::new();
    let trust = authority.trust();
    let (by_root, prompt) = prompt_certificate(&authority.root, None, 1, current_window());
    let identity = verify_prompt_station(&trust, &Marks::in_memory(), &by_root, NOW).unwrap();
    assert_eq!(identity.station, "d");
    assert_eq!(identity.serial, 1);
    assert_eq!(&identity.key, prompt.public_key());
    assert_eq!(identity.id, prompt.public_key().identity());
    assert!(identity.id.starts_with("sha256:") && identity.id.len() == "sha256:".len() + 64);
    assert!(
        by_root
            .certificate
            .purposes
            .contains(&Purpose::SecretPrompts)
    );

    let chain = m_certificate(&authority, &[Purpose::StationSealing]);
    let (by_m, prompt) = prompt_certificate(&authority.m, Some(chain), 1, current_window());
    let identity = verify_prompt_station(&trust, &Marks::in_memory(), &by_m, NOW).unwrap();
    assert_eq!(&identity.key, prompt.public_key());

    // The same certificate still serves sealing and answers, which ignore the prompt key.
    let sealed = trust.certified_station("d", &by_m, false, NOW).unwrap();
    assert_eq!(sealed.prompt.as_ref(), Some(prompt.public_key()));
    assert_eq!(
        sealed.sealing,
        by_m.certificate.sealing.clone().unwrap(),
        "its sealing key is the one it names"
    );
}

/// A Station certificate the release before prompt keys wrote (printed by that release's code from
/// the Ed25519 seeds 1 and 4, which sign the same bytes each run): it still verifies, and issuing
/// it again gives the same text.
const BEFORE_PROMPT_KEYS_ROOT: &str =
    "ed25519:8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c";
const BEFORE_PROMPT_KEYS: &str = r#"{"certificate":{"subject":"station:d","key":"ed25519:ca93ac1705187071d67b83c7ff0efe8108e8ec4530575d7726879333dbdabe7c","purposes":["secret-answers"],"sealing":"ERERERERERERERERERERERERERERERERERERERERERE=","serial":3,"not_before":1789999900.0,"not_after":1790086400.0,"issuer":"ed25519:8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","signature":"be393a9ca7e87c1054a6971c8b8df952c09a07d4439d709a6788e3e26487c932495e46e25c66de74dbce558eec5dae9889f029bba9271fb3e53e82239126de0a"}}"#;

#[test]
fn a_certificate_without_a_prompt_key_verifies_unchanged() {
    let root = seeded(1);
    assert_eq!(root.public_key().to_text(), BEFORE_PROMPT_KEYS_ROOT);
    let held = StationCertificate::from_json(BEFORE_PROMPT_KEYS).unwrap();
    assert_eq!(held.certificate.prompt, None);
    assert!(!held.certificate.to_json().contains("prompt"));
    assert_eq!(
        held.to_json(),
        BEFORE_PROMPT_KEYS,
        "it is written as it was"
    );
    let trust = Trust::builder(vec![root.public_key()]).build();
    let sealed = trust.certified_station("d", &held, false, NOW).unwrap();
    assert_eq!(sealed.prompt, None);
    assert_eq!(
        verify_prompt_station(&trust, &Marks::in_memory(), &held, NOW).unwrap_err(),
        "its certificate names no prompt key"
    );
    // Signing it again with the same key gives the same signature.
    let again = Certificate::issue_station(
        &root,
        "d",
        &held.certificate.sealing.clone().unwrap(),
        &PublicKey::parse(&held.certificate.key).unwrap(),
        false,
        held.certificate.serial,
        (held.certificate.not_before, held.certificate.not_after),
    );
    assert_eq!(again, held.certificate);
}

#[test]
fn a_prompt_certificate_is_refused_once_expired_and_before_it_holds() {
    let authority = Authority::new();
    let trust = Trust::builder(vec![authority.root.public_key()])
        .clock_skew(10.0)
        .build();
    let marks = Marks::in_memory();
    let (held, _) = prompt_certificate(&authority.root, None, 5, (NOW - 100.0, NOW + 100.0));
    assert!(verify_prompt_station(&trust, &marks, &held, NOW).is_ok());
    let expired = verify_prompt_station(&trust, &marks, &held, NOW + 111.0).unwrap_err();
    assert!(expired.contains("expired"), "{expired}");
    let early = verify_prompt_station(&trust, &marks, &held, NOW - 111.0).unwrap_err();
    assert!(early.contains("not valid yet"), "{early}");
}

#[test]
fn a_prompt_certificate_below_the_serial_floor_is_refused() {
    let authority = Authority::new();
    let trust = authority.trust();
    let marks = Marks::in_memory();
    let (held, _) = prompt_certificate(&authority.root, None, 5, current_window());
    assert!(verify_prompt_station(&trust, &marks, &held, NOW).is_ok());
    // The Station was certified again under a higher serial, which this host accepted.
    let (newer, _) = prompt_certificate(&authority.root, None, 6, current_window());
    assert!(verify_prompt_station(&trust, &marks, &newer, NOW).is_ok());
    let below = verify_prompt_station(&trust, &marks, &held, NOW).unwrap_err();
    assert!(
        below.contains("older than one this host accepted"),
        "{below}"
    );
}

#[test]
fn a_revoked_prompt_certificate_is_refused() {
    let authority = Authority::new();
    let revoked = authority.trust();
    let (held, _) = prompt_certificate(&authority.root, None, 9, current_window());
    assert!(verify_prompt_station(&revoked, &Marks::in_memory(), &held, NOW).is_ok());
    // A root's revocation of the serial retires it before it expires.
    assert!(
        revoked
            .revoke(&Revocation::issue(&authority.root, "station:d", 9, NOW))
            .unwrap()
    );
    let refused = verify_prompt_station(&revoked, &Marks::in_memory(), &held, NOW).unwrap_err();
    assert!(refused.contains("revoked"), "{refused}");
}

#[test]
fn a_refused_prompt_certificate_does_not_raise_the_floor() {
    let authority = Authority::new();
    let trust = authority.trust();
    let marks = Marks::in_memory();
    let (mut forged, _) = prompt_certificate(&authority.root, None, 50, current_window());
    forged.certificate.signature = "00".repeat(64);
    assert!(verify_prompt_station(&trust, &marks, &forged, NOW).is_err());
    let (held, _) = prompt_certificate(&authority.root, None, 2, current_window());
    assert!(verify_prompt_station(&trust, &marks, &held, NOW).is_ok());
}

#[test]
fn a_prompt_key_and_its_purpose_come_together() {
    let authority = Authority::new();
    let trust = authority.trust();
    let marks = Marks::in_memory();
    let (held, _) = prompt_certificate(&authority.root, None, 1, current_window());

    // A prompt key without the purpose.
    let mut without_purpose = held.clone();
    without_purpose
        .certificate
        .purposes
        .remove(&Purpose::SecretPrompts);
    without_purpose.certificate.signature =
        hex(&authority.root.sign(&without_purpose.certificate.message()));
    let refused = verify_prompt_station(&trust, &marks, &without_purpose, NOW).unwrap_err();
    assert!(refused.contains("without secret-prompts"), "{refused}");
    // The same certificate is refused for sealing too: it is no certificate this release writes.
    assert!(
        trust
            .certified_station("d", &without_purpose, false, NOW)
            .is_err()
    );

    // The purpose without a prompt key.
    let mut without_key = held.clone();
    without_key.certificate.prompt = None;
    without_key.certificate.signature =
        hex(&authority.root.sign(&without_key.certificate.message()));
    let refused = verify_prompt_station(&trust, &marks, &without_key, NOW).unwrap_err();
    assert!(refused.contains("names no prompt key"), "{refused}");

    // A prompt key that is no P-256 key.
    let mut garbage = held.clone();
    garbage.certificate.prompt = Some("AAAA".to_owned());
    garbage.certificate.signature = hex(&authority.root.sign(&garbage.certificate.message()));
    let refused = verify_prompt_station(&trust, &marks, &garbage, NOW).unwrap_err();
    assert!(refused.contains("no P-256 key"), "{refused}");
}

#[test]
fn a_prompt_key_is_certified_only_by_an_issuer_that_may_certify_stations() {
    let authority = Authority::new();
    let trust = authority.trust();
    let marks = Marks::in_memory();
    let (held, _) = prompt_certificate(&authority.root, None, 1, current_window());

    // M's key certified for something else may not certify a Station, so not its prompt key.
    let narrow = m_certificate(&authority, &[Purpose::ScopeKeyRecords]);
    let (by_narrow_m, _) = prompt_certificate(&authority.m, Some(narrow), 1, current_window());
    let refused = verify_prompt_station(&trust, &marks, &by_narrow_m, NOW).unwrap_err();
    assert!(
        refused.contains("does not allow station-sealing"),
        "{refused}"
    );

    // A key no root certified.
    let (by_stranger, _) = prompt_certificate(&SigningKey::generate(), None, 1, current_window());
    let refused = verify_prompt_station(&trust, &marks, &by_stranger, NOW).unwrap_err();
    assert!(refused.contains("not signed by a root"), "{refused}");

    // A Trust that takes uncertified Stations or records unsigned still believes no prompt key
    // that no root vouched for.
    for lax in [Trust::unsigned(), Trust::default()] {
        let refused = verify_prompt_station(&lax, &marks, &held, NOW).unwrap_err();
        assert!(refused.contains("not signed by a root"), "{refused}");
    }

    // M may not certify a Station as a frontends signer.
    let chain = m_certificate(&authority, &[Purpose::StationSealing]);
    let (mut by_m, _) = prompt_certificate(&authority.m, Some(chain), 1, current_window());
    by_m.certificate.purposes.insert(Purpose::SecretFrontends);
    by_m.certificate.signature = hex(&authority.m.sign(&by_m.certificate.message()));
    let refused = verify_prompt_station(&trust, &marks, &by_m, NOW).unwrap_err();
    assert!(refused.contains("more than M may certify"), "{refused}");
}

#[test]
fn a_station_certificate_carrying_a_prompt_key_names_it_in_its_signed_bytes() {
    let authority = Authority::new();
    let (held, _) = prompt_certificate(&authority.root, None, 1, current_window());
    let mut other = held.clone();
    other.certificate.prompt = Some(PromptKey::generate().public_key().to_base64url());
    assert_ne!(held.certificate.message(), other.certificate.message());
    let refused =
        verify_prompt_station(&authority.trust(), &Marks::in_memory(), &other, NOW).unwrap_err();
    assert!(refused.contains("does not hold"), "{refused}");
    let json = held.to_json();
    assert_eq!(StationCertificate::from_json(&json), Some(held));
}

#[test]
fn the_prompt_key_is_a_p256_key_that_signs_for_its_spki_and_is_kept_owner_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(PROMPT_KEY_FILE);
    let key = PromptKey::open_or_create(&path).unwrap();
    assert!(crate::private_file::is_owner_only(&path).unwrap());
    assert_eq!(PROMPT_KEY_FILE, "sealing.prompt");

    let spki = key.public_key().spki();
    assert_eq!(spki.len(), 91);
    assert_eq!(&spki[..3], &[0x30, 0x59, 0x30]);
    assert_eq!(spki[26], 0x04, "an uncompressed point");
    let signature = key.sign(b"a request").unwrap();
    assert!(key.public_key().verify(b"a request", &signature));
    assert!(!key.public_key().verify(b"another", &signature));
    assert!(!key.public_key().verify(b"a request", &signature[..63]));

    // The same file is the same key; the text forms round-trip.
    let again = PromptKey::open_or_create(&path).unwrap();
    assert_eq!(again.public_key(), key.public_key());
    let text = key.public_key().to_text();
    assert!(text.starts_with("p256:") && !text.contains('='));
    assert_eq!(
        PromptPublicKey::parse(&text).as_ref(),
        Some(key.public_key())
    );
    assert_eq!(PromptPublicKey::parse(&text[5..]), None);
    assert_eq!(PromptPublicKey::from_spki(&spki[..90]), None);
    let rendered = format!("{key:?}");
    assert!(!rendered.contains(&*key.to_text()), "{rendered}");

    // A file that holds no key is refused, naming the path; a linked file is not followed.
    let junk = dir.path().join("junk");
    std::fs::write(&junk, "not a key").unwrap();
    let error = PromptKey::open_or_create(&junk).unwrap_err();
    assert!(error.to_string().contains("junk"), "{error}");
    assert!(!error.to_string().contains("not a key"), "{error}");
}

#[cfg(unix)]
#[test]
fn a_prompt_key_made_open_to_others_is_made_private_when_it_is_read_again() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(PROMPT_KEY_FILE);
    PromptKey::open_or_create(&path).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(
        PromptKey::open_existing(&link).is_err(),
        "a link is not followed"
    );
}

// Device keys: the gateway certifies the P-256 key of the device a person answers prompts on.

/// The gateway's signer: its key under a certificate `authority`'s root signed for `purposes`.
fn gateway(authority: &Authority, purposes: &[Purpose], serial: u64) -> Signer {
    let key = Arc::new(SigningKey::generate());
    let certificate = Certificate::issue(
        &authority.root,
        "gateway",
        &key.public_key(),
        self::purposes(purposes),
        serial,
        (NOW - 100.0, NOW + DAY),
    );
    Signer::new(key, certificate)
}

fn frontends() -> [Purpose; 2] {
    [Purpose::SecretRequests, Purpose::SecretFrontends]
}

/// `alice`'s fresh device, certified by `signer` under `serial` for eight hours around NOW.
fn device_chain(signer: &Signer, serial: u64) -> (DeviceChain, PromptKey) {
    let device = PromptKey::generate();
    let chain = signer
        .certify_device(
            "alice",
            device.public_key(),
            serial,
            (NOW - 100.0, NOW + 28_700.0),
        )
        .unwrap();
    (chain, device)
}

/// Seals `chain` again after `change` altered its certificate, as a gateway with the key would.
fn resign_device(
    signer: &Signer,
    chain: &mut DeviceChain,
    change: impl FnOnce(&mut DeviceCertificate),
) {
    change(&mut chain.certificate);
    chain.certificate.signature = hex(&signer.key.sign(&chain.certificate.message()));
}

#[test]
fn a_device_certificate_the_gateway_signed_verifies_from_the_root() {
    let authority = Authority::new();
    let signer = gateway(&authority, &frontends(), 1);
    let (chain, device) = device_chain(&signer, 7);
    let identity = verify_device(&authority.trust(), &Marks::in_memory(), &chain, NOW).unwrap();
    assert_eq!(identity.person, "alice");
    assert_eq!(identity.serial, 7);
    assert_eq!(&identity.key, device.public_key());
    assert_eq!(identity.id, device.public_key().identity());
    assert_eq!(identity.not_after, NOW + 28_700.0);
    assert_eq!(
        DeviceChain::from_json(&chain.to_json()),
        Some(chain.clone())
    );
    assert_eq!(device_subject("alice"), "person:alice");

    // The certificate says what it is for: the device's key, the person, the times and the signer.
    assert_eq!(chain.certificate.device, device.public_key().to_base64url());
    assert_eq!(chain.certificate.issuer, signer.certificate().key);
    assert_eq!(chain.issuer, *signer.certificate());
}

#[test]
fn a_device_certificate_is_refused_once_expired_and_before_it_holds() {
    let authority = Authority::new();
    let signer = gateway(&authority, &frontends(), 1);
    let (chain, _) = device_chain(&signer, 1);
    let trust = authority.trust();
    let expired =
        verify_device(&trust, &Marks::in_memory(), &chain, NOW + 28_700.0 + 121.0).unwrap_err();
    assert!(expired.contains("expired"), "{expired}");
    let early =
        verify_device(&trust, &Marks::in_memory(), &chain, NOW - 100.0 - 121.0).unwrap_err();
    assert!(early.contains("not valid yet"), "{early}");
    // The skew is the Trust's: with none, the last second still holds and the next does not.
    let exact = Trust::builder(vec![authority.root.public_key()])
        .clock_skew(0.0)
        .build();
    assert!(verify_device(&exact, &Marks::in_memory(), &chain, NOW + 28_699.0).is_ok());
    assert!(verify_device(&exact, &Marks::in_memory(), &chain, NOW + 28_700.0).is_err());
}

#[test]
fn a_device_certificate_below_the_serial_floor_is_refused_but_another_device_is_not() {
    let authority = Authority::new();
    let signer = gateway(&authority, &frontends(), 1);
    let trust = authority.trust();
    let marks = Marks::in_memory();
    let device = PromptKey::generate();
    let window = (NOW - 100.0, NOW + 28_800.0);
    let older = signer
        .certify_device("alice", device.public_key(), 5, window)
        .unwrap();
    let newer = signer
        .certify_device("alice", device.public_key(), 6, window)
        .unwrap();
    assert!(verify_device(&trust, &marks, &older, NOW).is_ok());
    assert!(verify_device(&trust, &marks, &newer, NOW).is_ok());
    let below = verify_device(&trust, &marks, &older, NOW).unwrap_err();
    assert!(
        below.contains("older than one this host accepted"),
        "{below}"
    );
    // The same serial again is the same certificate, which still holds.
    assert!(verify_device(&trust, &marks, &newer, NOW).is_ok());
    // Her phone's certificates have a floor of their own, whatever her laptop's serial is.
    let (phone, _) = device_chain(&signer, 2);
    assert!(verify_device(&trust, &marks, &phone, NOW).is_ok());
}

#[test]
fn a_revoked_device_certificate_is_refused() {
    let authority = Authority::new();
    let signer = gateway(&authority, &frontends(), 3);
    let (chain, _) = device_chain(&signer, 11);

    let trust = authority.trust();
    assert!(verify_device(&trust, &Marks::in_memory(), &chain, NOW).is_ok());
    // Revoking another serial, or another person's, changes nothing.
    for (subject, serial) in [("person:alice", 12), ("person:bob", 11), ("gateway", 4)] {
        trust
            .revoke(&Revocation::issue(&authority.root, subject, serial, NOW))
            .unwrap();
    }
    assert!(verify_device(&trust, &Marks::in_memory(), &chain, NOW).is_ok());

    trust
        .revoke(&Revocation::issue(&authority.root, "person:alice", 11, NOW))
        .unwrap();
    let revoked = verify_device(&trust, &Marks::in_memory(), &chain, NOW).unwrap_err();
    assert!(
        revoked.contains("device certificate is revoked"),
        "{revoked}"
    );

    // A key that is not a root's cannot revoke it for the others.
    let other = authority.trust();
    assert!(
        !other
            .revoke(&Revocation::issue(
                &SigningKey::generate(),
                "person:alice",
                11,
                NOW
            ))
            .unwrap()
    );
    assert!(verify_device(&other, &Marks::in_memory(), &chain, NOW).is_ok());
}

#[test]
fn a_device_certificate_whose_issuer_is_revoked_is_refused() {
    let authority = Authority::new();
    let signer = gateway(&authority, &frontends(), 3);
    let (chain, _) = device_chain(&signer, 1);
    let trust = authority.trust();
    trust
        .revoke(&Revocation::issue(&authority.root, "gateway", 3, NOW))
        .unwrap();
    let refused = verify_device(&trust, &Marks::in_memory(), &chain, NOW).unwrap_err();
    assert!(
        refused.contains("issuer is refused") && refused.contains("revoked"),
        "{refused}"
    );
    // The gateway's next certificate, signed over the same device, holds.
    let next = gateway(&authority, &frontends(), 4);
    let (again, _) = device_chain(&next, 1);
    assert!(verify_device(&trust, &Marks::in_memory(), &again, NOW).is_ok());
}

#[test]
fn a_device_certificate_from_a_key_without_secret_frontends_is_refused() {
    let authority = Authority::new();
    let trust = authority.trust();
    // The signer itself will not sign one.
    let plain = gateway(&authority, &[Purpose::SecretRequests], 1);
    let device = PromptKey::generate();
    let refused = plain
        .certify_device("alice", device.public_key(), 1, (NOW, NOW + 60.0))
        .unwrap_err();
    assert!(refused.contains("--purpose secret-frontends"), "{refused}");

    // One signed anyway by that key is refused by whoever checks it.
    let forged = DeviceChain {
        issuer: plain.certificate().clone(),
        certificate: {
            let mut held = DeviceCertificate {
                person: "alice".to_owned(),
                device: device.public_key().to_base64url(),
                serial: 1,
                not_before: NOW - 1.0,
                not_after: NOW + 60.0,
                issuer: plain.certificate().key.clone(),
                issuer_serial: plain.certificate().serial,
                signature: String::new(),
            };
            held.signature = hex(&plain.key.sign(&held.message()));
            held
        },
    };
    let refused = verify_device(&trust, &Marks::in_memory(), &forged, NOW).unwrap_err();
    assert!(
        refused.contains("does not allow secret-frontends"),
        "{refused}"
    );
}

#[test]
fn an_altered_or_foreign_device_certificate_is_refused() {
    let authority = Authority::new();
    let signer = gateway(&authority, &frontends(), 1);
    let trust = authority.trust();
    let (chain, _) = device_chain(&signer, 1);

    for alter in [
        (|held: &mut DeviceCertificate| held.person = "mallory".to_owned()) as fn(&mut _),
        |held| held.serial += 1,
        |held| held.not_after += 60.0,
        |held| held.device = PromptKey::generate().public_key().to_base64url(),
    ] {
        let mut altered = chain.clone();
        alter(&mut altered.certificate);
        let refused = verify_device(&trust, &Marks::in_memory(), &altered, NOW).unwrap_err();
        assert!(refused.contains("signature does not hold"), "{refused}");
    }

    // A gateway key's certificate that is another key's.
    let other = gateway(&authority, &frontends(), 2);
    let mut crossed = chain.clone();
    crossed.issuer = other.certificate().clone();
    let refused = verify_device(&trust, &Marks::in_memory(), &crossed, NOW).unwrap_err();
    assert!(
        refused.contains("not signed by the issuer it carries"),
        "{refused}"
    );

    // A certificate no pinned root signed.
    let stranger = Authority::new();
    let foreign = gateway(&stranger, &frontends(), 1);
    let (chain, _) = device_chain(&foreign, 1);
    let refused = verify_device(&trust, &Marks::in_memory(), &chain, NOW).unwrap_err();
    assert!(refused.contains("not signed by a root"), "{refused}");

    // A device key that is no P-256 key, and a certificate for nobody, even when the gateway signed.
    let mut garbled = device_chain(&signer, 1).0;
    resign_device(&signer, &mut garbled, |held| {
        held.device = "AAAA".to_owned()
    });
    let refused = verify_device(&trust, &Marks::in_memory(), &garbled, NOW).unwrap_err();
    assert!(refused.contains("no P-256 key"), "{refused}");
    let mut nobody = device_chain(&signer, 1).0;
    resign_device(&signer, &mut nobody, |held| held.person.clear());
    assert!(verify_device(&trust, &Marks::in_memory(), &nobody, NOW).is_err());
    let mut backwards = device_chain(&signer, 1).0;
    resign_device(&signer, &mut backwards, |held| {
        held.not_after = held.not_before - 1.0
    });
    let refused = verify_device(&trust, &Marks::in_memory(), &backwards, NOW).unwrap_err();
    assert!(refused.contains("no time"), "{refused}");
}

#[test]
fn the_proof_message_binds_the_nonce_and_the_person_and_its_signature_is_the_devices() {
    let device = PromptKey::generate();
    let gateway = SigningKey::generate().public_key().to_text();
    let message = device_proof_message("0a0b", "alice", &gateway, device.public_key());
    let mut expected = b"ai6-device-proof-v1".to_vec();
    for part in [
        b"0a0b".as_slice(),
        b"alice",
        gateway.as_bytes(),
        device.public_key().spki(),
    ] {
        expected.extend_from_slice(&(part.len() as u32).to_be_bytes());
        expected.extend_from_slice(part);
    }
    assert_eq!(
        message, expected,
        "the bytes a device in another language must sign"
    );
    let proof = device.sign(&message).unwrap();
    assert!(device.public_key().verify(&message, &proof));
    // Another nonce, another person, another gateway, or another device is another message.
    let other_gateway = SigningKey::generate().public_key().to_text();
    for other in [
        device_proof_message("0a0c", "alice", &gateway, device.public_key()),
        device_proof_message("0a0b", "bob", &gateway, device.public_key()),
        device_proof_message("0a0b", "alice", &other_gateway, device.public_key()),
        device_proof_message(
            "0a0b",
            "alice",
            &gateway,
            PromptKey::generate().public_key(),
        ),
    ] {
        assert!(!device.public_key().verify(&other, &proof));
    }
    assert!(!PromptKey::generate().public_key().verify(&message, &proof));
}

// The vectors file: the chain's certificates, signed from fixed keys, and what each must verify as.
// Another implementation (Outer Office, in Dart) reads the same bytes, so its check agrees.

/// A Station's prompt key, fixed so its certificate is the same bytes each run: a P-256 scalar and
/// its public point. A throwaway key: it protects nothing.
const VECTOR_STATION_PROMPT: (&str, &str) = (
    "b69065f5115c04bbf61cff35fb10edaf2ef3a4b8a32674713ec813e82add4f9a",
    "04f813a76a8bff41ffee0895a8126c4595d4b6f6aa466f96ab8ece5f236528e20c2e64a0b4e3dec53b1860265477fa7a7040e51474bc0d1c64c9e4f79504a476bb",
);
/// A person's device key, fixed likewise.
const VECTOR_DEVICE: (&str, &str) = (
    "619389a10d8dc17e3a69c47ae54f1c5ded7c7942376233645e81165a8d381629",
    "04a6c99de522d2a517b4c499ebd855365088329a62aa8139e5a88e93bc4dab376163595f8adeda93a35dd996516376c476bf990a4b3d45962b41dbee5f2f8d0976",
);

/// The prompt key with this scalar and public point, in the PKCS#8 form ring reads.
fn p256_key((scalar, point): (&str, &str)) -> PromptKey {
    let mut der =
        unhex("308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420").unwrap();
    der.extend(unhex(scalar).unwrap());
    der.extend(unhex("a144034200").unwrap());
    der.extend(unhex(point).unwrap());
    PromptKey::from_pkcs8(&der).expect("ring reads the fixed key")
}
const VECTORS_FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/secret_prompt_chain.json"
);

#[derive(Serialize)]
#[serde(untagged)]
enum VectorChain {
    Station(StationCertificate),
    Device(DeviceChain),
}

#[derive(Serialize)]
#[serde(tag = "result", rename_all = "lowercase")]
enum VectorExpect {
    /// The chain holds: the key it certifies (unpadded base64url SPKI), coqui-acp's identity of it
    /// and the serial of the leaf certificate.
    Accepted {
        key: String,
        identity: String,
        serial: u64,
    },
    /// The chain is refused, with the words this implementation says; another may word it
    /// otherwise.
    Refused { error: String },
}

#[derive(Serialize)]
struct VectorCase {
    name: &'static str,
    kind: &'static str,
    /// The time the chain is checked at, Unix seconds.
    now: f64,
    chain: VectorChain,
    /// The root-signed revocations the checker has read.
    revocations: Vec<Revocation>,
    /// The bytes each certificate of the chain signs over, hexadecimal, leaf first.
    messages: Vec<String>,
    expect: VectorExpect,
}

#[derive(Serialize)]
struct VectorProof {
    nonce: &'static str,
    person: &'static str,
    /// The `ed25519:` key text of the gateway that certifies the device.
    gateway: String,
    /// The device's SubjectPublicKeyInfo, unpadded base64url.
    device: String,
    message: String,
}

#[derive(Serialize)]
struct Vectors {
    format: &'static str,
    /// What `now` is unless a case says otherwise.
    now: f64,
    clock_skew: f64,
    /// The roots the checker pins.
    roots: Vec<String>,
    /// What a device signs when it asks for a certificate.
    device_proof: VectorProof,
    cases: Vec<VectorCase>,
}

fn vector_station_cert(
    issuer: &SigningKey,
    chain: Option<Certificate>,
    prompt: &PromptKey,
    answers: &SigningKey,
    serial: u64,
) -> StationCertificate {
    StationCertificate {
        certificate: Certificate::issue_prompt_station(
            issuer,
            "alpha",
            &base64_text(&[0x11; 32]),
            &answers.public_key(),
            prompt.public_key(),
            false,
            serial,
            (NOW - 3_600.0, NOW + 86_400.0),
        ),
        issuer: chain,
    }
}

fn certificate_messages(held: &StationCertificate) -> Vec<String> {
    let mut messages = vec![hex(&held.certificate.message())];
    messages.extend(held.issuer.iter().map(|issuer| hex(&issuer.message())));
    messages
}

fn device_messages(chain: &DeviceChain) -> Vec<String> {
    vec![
        hex(&chain.certificate.message()),
        hex(&chain.issuer.message()),
    ]
}

// The cases are listed one after another, some of them altered before they are added.
#[allow(clippy::vec_init_then_push)]
fn build_vectors() -> Vectors {
    let (root, m, gateway_key, answers) = (seeded(1), seeded(2), seeded(3), seeded(4));
    let prompt = p256_key(VECTOR_STATION_PROMPT);
    let device = p256_key(VECTOR_DEVICE);
    let skew = DEFAULT_CLOCK_SKEW;
    let m_for = |purposes: &[Purpose]| {
        Certificate::issue(
            &root,
            "m",
            &m.public_key(),
            self::purposes(purposes),
            1,
            (NOW - 3_600.0, NOW + 86_400.0),
        )
    };
    let gateway_for = |purposes: &[Purpose], serial: u64| {
        let certificate = Certificate::issue(
            &root,
            "gateway",
            &gateway_key.public_key(),
            self::purposes(purposes),
            serial,
            (NOW - 3_600.0, NOW + 86_400.0),
        );
        Signer::new(Arc::new(seeded(3)), certificate)
    };
    let gateway = gateway_for(&frontends(), 2);
    let window = (NOW - 100.0, NOW + 28_700.0);
    let device_for = |signer: &Signer| {
        signer
            .certify_device("alice", device.public_key(), 41, window)
            .unwrap()
    };
    let resign_station = |held: &mut StationCertificate, issuer: &SigningKey| {
        held.certificate.signature = hex(&issuer.sign(&held.certificate.message()));
    };
    let revoke = |subject: &str, serial: u64| Revocation::issue(&root, subject, serial, NOW - 60.0);

    let mut station_cases: Vec<(&'static str, StationCertificate, f64, Vec<Revocation>)> =
        Vec::new();
    station_cases.push((
        "station certified by the root",
        vector_station_cert(&root, None, &prompt, &answers, 3),
        NOW,
        vec![],
    ));
    station_cases.push((
        "station certified by M",
        vector_station_cert(
            &m,
            Some(m_for(&[Purpose::ScopeKeyRecords, Purpose::StationSealing])),
            &prompt,
            &answers,
            3,
        ),
        NOW,
        vec![],
    ));
    station_cases.push((
        "station certificate expired",
        vector_station_cert(&root, None, &prompt, &answers, 3),
        NOW + 86_400.0 + skew + 1.0,
        vec![],
    ));
    station_cases.push((
        "station certificate revoked",
        vector_station_cert(&root, None, &prompt, &answers, 3),
        NOW,
        vec![revoke("station:alpha", 3)],
    ));
    let mut without_purpose = vector_station_cert(&root, None, &prompt, &answers, 3);
    without_purpose
        .certificate
        .purposes
        .remove(&Purpose::SecretPrompts);
    resign_station(&mut without_purpose, &root);
    station_cases.push((
        "station prompt key without the secret-prompts purpose",
        without_purpose,
        NOW,
        vec![],
    ));
    station_cases.push((
        "station certificate without a prompt key",
        StationCertificate {
            certificate: Certificate::issue_station(
                &root,
                "alpha",
                &base64_text(&[0x11; 32]),
                &answers.public_key(),
                false,
                3,
                (NOW - 3_600.0, NOW + 86_400.0),
            ),
            issuer: None,
        },
        NOW,
        vec![],
    ));
    station_cases.push((
        "station certified by M without station-sealing",
        vector_station_cert(
            &m,
            Some(m_for(&[Purpose::ScopeKeyRecords])),
            &prompt,
            &answers,
            3,
        ),
        NOW,
        vec![],
    ));
    let mut swapped = vector_station_cert(&root, None, &prompt, &answers, 3);
    swapped.certificate.prompt = Some(device.public_key().to_base64url());
    station_cases.push((
        "station prompt key swapped after signing",
        swapped,
        NOW,
        vec![],
    ));

    let trust_for = |revocations: &[Revocation], now: f64| {
        let _ = now;
        let trust = Trust::builder(vec![root.public_key()]).build();
        for revocation in revocations {
            assert!(trust.revoke(revocation).unwrap());
        }
        trust
    };
    let mut cases = Vec::new();
    for (name, held, now, revocations) in station_cases {
        let trust = trust_for(&revocations, now);
        let expect = match verify_prompt_station(&trust, &Marks::in_memory(), &held, now) {
            Ok(identity) => VectorExpect::Accepted {
                key: identity.key.to_base64url(),
                identity: identity.id,
                serial: identity.serial,
            },
            Err(error) => VectorExpect::Refused { error },
        };
        cases.push(VectorCase {
            name,
            kind: "station",
            now,
            messages: certificate_messages(&held),
            chain: VectorChain::Station(held),
            revocations,
            expect,
        });
    }

    let mut device_cases: Vec<(&'static str, DeviceChain, f64, Vec<Revocation>)> = Vec::new();
    device_cases.push((
        "device certified by the gateway",
        device_for(&gateway),
        NOW,
        vec![],
    ));
    device_cases.push((
        "device certificate expired",
        device_for(&gateway),
        NOW + 28_700.0 + skew + 1.0,
        vec![],
    ));
    device_cases.push((
        "device certificate revoked",
        device_for(&gateway),
        NOW,
        vec![revoke("person:alice", 41)],
    ));
    device_cases.push((
        "device certificate of a revoked gateway key",
        device_for(&gateway),
        NOW,
        vec![revoke("gateway", 2)],
    ));
    let plain = gateway_for(&[Purpose::SecretRequests], 2);
    let mut forged = DeviceChain {
        issuer: plain.certificate().clone(),
        certificate: DeviceCertificate {
            person: "alice".to_owned(),
            device: device.public_key().to_base64url(),
            serial: 41,
            not_before: window.0,
            not_after: window.1,
            issuer: plain.certificate().key.clone(),
            issuer_serial: plain.certificate().serial,
            signature: String::new(),
        },
    };
    forged.certificate.signature = hex(&gateway_key_sign(&plain, &forged.certificate));
    device_cases.push((
        "device certificate from a key without secret-frontends",
        forged,
        NOW,
        vec![],
    ));
    let mut altered = device_for(&gateway);
    altered.certificate.person = "mallory".to_owned();
    device_cases.push((
        "device certificate altered after signing",
        altered,
        NOW,
        vec![],
    ));
    for (name, chain, now, revocations) in device_cases {
        let trust = trust_for(&revocations, now);
        let expect = match verify_device(&trust, &Marks::in_memory(), &chain, now) {
            Ok(identity) => VectorExpect::Accepted {
                key: identity.key.to_base64url(),
                identity: identity.id,
                serial: identity.serial,
            },
            Err(error) => VectorExpect::Refused { error },
        };
        cases.push(VectorCase {
            name,
            kind: "device",
            now,
            messages: device_messages(&chain),
            chain: VectorChain::Device(chain),
            revocations,
            expect,
        });
    }
    Vectors {
        format: "ai6-secret-prompt-chain-v1",
        now: NOW,
        clock_skew: skew,
        roots: vec![root.public_key().to_text()],
        device_proof: VectorProof {
            nonce: "00112233445566778899aabbccddeeff",
            person: "alice",
            gateway: gateway_key.public_key().to_text(),
            device: device.public_key().to_base64url(),
            message: hex(&device_proof_message(
                "00112233445566778899aabbccddeeff",
                "alice",
                &gateway_key.public_key().to_text(),
                device.public_key(),
            )),
        },
        cases,
    }
}

/// What a signer's key signs a device certificate with, for a vector no honest signer would make.
fn gateway_key_sign(signer: &Signer, held: &DeviceCertificate) -> Vec<u8> {
    signer.key.sign(&held.message())
}

#[test]
fn the_vectors_file_holds_what_the_chain_checks_say() {
    let vectors = build_vectors();
    let accepted: Vec<&str> = vectors
        .cases
        .iter()
        .filter(|case| matches!(case.expect, VectorExpect::Accepted { .. }))
        .map(|case| case.name)
        .collect();
    assert_eq!(
        accepted,
        [
            "station certified by the root",
            "station certified by M",
            "device certified by the gateway"
        ],
        "every other case is refused"
    );
    for case in &vectors.cases {
        if let VectorExpect::Refused { error } = &case.expect {
            assert!(!error.is_empty(), "{}", case.name);
        }
    }
    let mut text = serde_json::to_string_pretty(&vectors).unwrap();
    text.push('\n');
    if std::env::var("AI6_WRITE_VECTORS").is_ok_and(|value| value == "1") {
        std::fs::write(VECTORS_FILE, &text).unwrap();
        return;
    }
    let held = std::fs::read_to_string(VECTORS_FILE).unwrap_or_default();
    assert!(
        held == text,
        "{VECTORS_FILE} is not what the chain checks make now; run this test with AI6_WRITE_VECTORS=1 to write it, and review the change"
    );
}

// An issuer certificate a root-signed Station certificate carries is nobody's statement: it is
// refused, and no host remembers a serial from it.

#[test]
fn a_root_signed_station_certificate_with_a_forged_issuer_is_refused_and_raises_no_floor() {
    for subject in ["m", "gateway"] {
        let authority = Authority::new();
        let trust = authority.trust();
        // A certificate for `subject` at the highest serial, signed by a key nobody pinned.
        let forged = Certificate::issue(
            &SigningKey::generate(),
            subject,
            &SigningKey::generate().public_key(),
            purposes(&[Purpose::StationSealing]),
            1 << 63,
            (NOW - 100.0, NOW + DAY),
        );
        let (held, _) = prompt_certificate(&authority.root, Some(forged), 1, current_window());
        let floor = format!("certificate/{subject}");

        let refused = trust.certified_station("d", &held, false, NOW).unwrap_err();
        assert!(
            refused.contains("carries an issuer"),
            "{subject}: {refused}"
        );

        let marks = Marks::in_memory();
        let refused = verify_prompt_station(&trust, &marks, &held, NOW).unwrap_err();
        assert!(
            refused.contains("carries an issuer"),
            "{subject}: {refused}"
        );
        marks
            .accept(&floor, 0, 1, Some("ed25519:later"))
            .unwrap_or_else(|_| panic!("{subject}'s floor moved"));

        // The Vault's path: a certificate in the Registry is not sealed to, and its floor holds.
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let vault = station(&registry, "reader", trust.clone(), None);
        crate::directorates::q::sealing::publish_station_certificate(
            registry.as_ref(),
            &held,
            "d",
            NOW,
        )
        .unwrap();
        assert!(
            vault
                .certified_key(&Recipient::named("d"), false, NOW)
                .is_err()
        );
        vault
            .marks
            .accept(&floor, 0, 1, Some("ed25519:later"))
            .unwrap_or_else(|_| panic!("{subject}'s floor moved in the Vault"));
    }
}

#[test]
fn the_issuer_a_check_verified_is_the_one_a_host_remembers() {
    let authority = Authority::new();
    let trust = authority.trust();
    let chain = m_certificate(&authority, &[Purpose::StationSealing]);
    let (by_m, _) = prompt_certificate(&authority.m, Some(chain.clone()), 1, current_window());
    let certified = trust.certified_station("d", &by_m, false, NOW).unwrap();
    assert_eq!(certified.issuer, Some(chain));
    let (by_root, _) = prompt_certificate(&authority.root, None, 1, current_window());
    assert_eq!(
        trust
            .certified_station("d", &by_root, false, NOW)
            .unwrap()
            .issuer,
        None
    );
}

// What a host takes of a device certificate besides its signature: it never outlives the gateway
// certificate it was signed under, it is no longer than the host allows, and a device key a root
// revoked has no certificate that holds.

/// A gateway key with a certificate of `serial` valid between `window`, as a signer and the key.
fn gateway_window(
    authority: &Authority,
    key: &Arc<SigningKey>,
    serial: u64,
    window: (f64, f64),
) -> Signer {
    let certificate = Certificate::issue(
        &authority.root,
        "gateway",
        &key.public_key(),
        purposes(&frontends()),
        serial,
        window,
    );
    Signer::new(Arc::new(key.duplicate()), certificate)
}

/// A device certificate the gateway key `signer` signs with no regard for the window of its own
/// certificate: what a compromised gateway could write.
fn device_chain_unchecked(
    signer: &Signer,
    serial: u64,
    issuer_serial: u64,
    window: (f64, f64),
) -> (DeviceChain, PromptKey) {
    let device = PromptKey::generate();
    let mut held = DeviceCertificate {
        person: "alice".to_owned(),
        device: device.public_key().to_base64url(),
        serial,
        not_before: window.0,
        not_after: window.1,
        issuer: signer.certificate().key.clone(),
        issuer_serial,
        signature: String::new(),
    };
    held.signature = hex(&signer.key.sign(&held.message()));
    (
        DeviceChain {
            certificate: held,
            issuer: signer.certificate().clone(),
        },
        device,
    )
}

#[test]
fn a_device_certificate_that_outlives_its_gateway_certificate_is_refused() {
    let authority = Authority::new();
    let key = Arc::new(SigningKey::generate());
    let signer = gateway_window(&authority, &key, 1, (NOW - 100.0, NOW + 3_600.0));
    let trust = authority.trust();
    let inside = device_chain_unchecked(&signer, 1, 1, (NOW - 50.0, NOW + 3_600.0)).0;
    assert!(verify_device(&trust, &Marks::in_memory(), &inside, NOW).is_ok());
    for window in [(NOW - 50.0, NOW + 3_601.0), (NOW - 101.0, NOW + 60.0)] {
        let (chain, _) = device_chain_unchecked(&signer, 2, 1, window);
        let refused = verify_device(&trust, &Marks::in_memory(), &chain, NOW).unwrap_err();
        assert!(
            refused.contains("outlives the gateway certificate"),
            "{refused}"
        );
    }
}

#[test]
fn a_device_certificate_longer_than_the_maximum_is_refused_and_the_maximum_is_a_setting() {
    let authority = Authority::new();
    let key = Arc::new(SigningKey::generate());
    let signer = gateway_window(&authority, &key, 1, (NOW - 100.0, NOW + 10.0 * DAY));
    let trust = authority.trust();
    assert_eq!(trust.device_lifetime_max(), 28_800.0);
    assert!(
        trust
            .weakenings()
            .iter()
            .all(|line| !line.contains("device"))
    );
    let from = NOW - 100.0;
    // The default and the clock skew on top hold; a second more does not.
    let (fits, _) = device_chain_unchecked(&signer, 1, 1, (from, from + 28_800.0 + 120.0));
    assert!(verify_device(&trust, &Marks::in_memory(), &fits, NOW).is_ok());
    let (long, _) = device_chain_unchecked(&signer, 2, 1, (from, from + 28_800.0 + 121.0));
    let refused = verify_device(&trust, &Marks::in_memory(), &long, NOW).unwrap_err();
    assert!(refused.contains("longer than this host takes"), "{refused}");

    // A host that takes more says so.
    let lax = Trust::builder(vec![authority.root.public_key()])
        .device_lifetime_max(86_400.0)
        .build();
    assert!(verify_device(&lax, &Marks::in_memory(), &long, NOW).is_ok());
    assert!(
        lax.weakenings()
            .iter()
            .any(|line| line.contains("device certificates") && line.contains("86400")),
        "{:?}",
        lax.weakenings()
    );
    let strict = Trust::builder(vec![authority.root.public_key()])
        .device_lifetime_max(600.0)
        .build();
    assert!(verify_device(&strict, &Marks::in_memory(), &fits, NOW).is_err());
    assert!(
        strict
            .weakenings()
            .iter()
            .all(|line| !line.contains("device"))
    );
}

#[test]
fn the_device_lifetime_maximum_is_read_from_the_trust_file_and_zero_is_refused() {
    let read = |value: Option<f64>| {
        TrustFile {
            roots: vec![SigningKey::generate().public_key().to_text()],
            device_lifetime_max: value,
            ..TrustFile::default()
        }
        .trust()
    };
    assert_eq!(read(None).unwrap().device_lifetime_max(), 28_800.0);
    assert_eq!(read(Some(900.0)).unwrap().device_lifetime_max(), 900.0);
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let refused = read(Some(bad)).unwrap_err();
        assert!(
            refused.to_string().contains("device_lifetime_max"),
            "{bad}: {refused}"
        );
    }
    let json = serde_json::to_string(&TrustFile {
        device_lifetime_max: Some(900.0),
        ..TrustFile::default()
    })
    .unwrap();
    assert!(json.contains("\"device_lifetime_max\":900"), "{json}");
    assert!(
        !serde_json::to_string(&TrustFile::default())
            .unwrap()
            .contains("device_lifetime_max")
    );
}

#[test]
fn a_renewed_gateway_certificate_extends_nothing_signed_under_an_older_one() {
    let authority = Authority::new();
    let key = Arc::new(SigningKey::generate());
    let old = gateway_window(&authority, &key, 1, (NOW - 100.0, NOW + 1_000.0));
    let renewed = gateway_window(&authority, &key, 2, (NOW - 100.0, NOW + DAY));
    let trust = authority.trust();

    // Signed under the old certificate and past its end: the old certificate refuses it...
    let (past, _) = device_chain_unchecked(&old, 1, 1, (NOW - 50.0, NOW + 5_000.0));
    let refused = verify_device(&trust, &Marks::in_memory(), &past, NOW).unwrap_err();
    assert!(
        refused.contains("outlives the gateway certificate"),
        "{refused}"
    );
    // ...and the renewed one, which the same key also holds, does not lend it its longer life.
    let lent = DeviceChain {
        issuer: renewed.certificate().clone(),
        ..past
    };
    let refused = verify_device(&trust, &Marks::in_memory(), &lent, NOW).unwrap_err();
    assert!(
        refused.contains("another certificate of the gateway"),
        "{refused}"
    );

    // A certificate the old one signed within its life still holds with the old one.
    let (inside, _) = device_chain_unchecked(&old, 2, 1, (NOW - 50.0, NOW + 900.0));
    assert!(verify_device(&trust, &Marks::in_memory(), &inside, NOW).is_ok());
}

#[test]
fn a_device_certificate_renewed_for_the_same_key_does_not_extend_the_older_one() {
    let authority = Authority::new();
    let signer = gateway(&authority, &frontends(), 1);
    let trust = authority.trust();
    let device = PromptKey::generate();
    let older = signer
        .certify_device("alice", device.public_key(), 1, (NOW - 100.0, NOW + 500.0))
        .unwrap();
    let newer = signer
        .certify_device("alice", device.public_key(), 2, (NOW, NOW + 20_000.0))
        .unwrap();
    let later = NOW + 1_000.0;
    assert!(verify_device(&trust, &Marks::in_memory(), &newer, later).is_ok());
    let refused = verify_device(&trust, &Marks::in_memory(), &older, later).unwrap_err();
    assert!(refused.contains("expired"), "{refused}");
}

#[test]
fn a_revoked_device_key_has_no_certificate_that_holds_whatever_the_serial() {
    let authority = Authority::new();
    let signer = gateway(&authority, &frontends(), 1);
    let trust = authority.trust();
    let device = PromptKey::generate();
    let window = (NOW - 100.0, NOW + 28_800.0);
    let before = signer
        .certify_device("alice", device.public_key(), 5, window)
        .unwrap();
    assert!(verify_device(&trust, &Marks::in_memory(), &before, NOW).is_ok());

    let subject = device_key_subject(&device.public_key().identity());
    assert_eq!(
        subject,
        format!("device:{}", device.public_key().identity())
    );
    // A stranger's revocation of it counts for nothing; the root's counts for every serial.
    assert!(
        !trust
            .revoke(&Revocation::issue(
                &SigningKey::generate(),
                &subject,
                0,
                NOW
            ))
            .unwrap()
    );
    assert!(verify_device(&trust, &Marks::in_memory(), &before, NOW).is_ok());
    assert!(
        trust
            .revoke(&Revocation::issue(&authority.root, &subject, 0, NOW))
            .unwrap()
    );
    let refused = verify_device(&trust, &Marks::in_memory(), &before, NOW).unwrap_err();
    assert!(refused.contains("device key is revoked"), "{refused}");
    // A certificate issued after the revocation, under a serial nobody revoked.
    let after = signer
        .certify_device("alice", device.public_key(), 6_000, window)
        .unwrap();
    let refused = verify_device(&trust, &Marks::in_memory(), &after, NOW).unwrap_err();
    assert!(refused.contains("device key is revoked"), "{refused}");
    // Another device of hers is untouched.
    let (other, _) = device_chain(&signer, 7);
    assert!(verify_device(&trust, &Marks::in_memory(), &other, NOW).is_ok());
}

#[test]
fn the_floor_remembers_the_prompt_key_so_one_serial_names_one_prompt_key() {
    let authority = Authority::new();
    let trust = authority.trust();
    let marks = Marks::in_memory();
    let answers = SigningKey::generate();
    let sealing = SealingKey::generate().public_key().to_text();
    let issue = |prompt: &PromptKey, serial: u64| StationCertificate {
        certificate: Certificate::issue_prompt_station(
            &authority.root,
            "d",
            &sealing,
            &answers.public_key(),
            prompt.public_key(),
            false,
            serial,
            current_window(),
        ),
        issuer: None,
    };
    let (first, second) = (PromptKey::generate(), PromptKey::generate());
    assert!(verify_prompt_station(&trust, &marks, &issue(&first, 3), NOW).is_ok());
    // The same certificate again holds; the same serial naming another prompt key does not.
    assert!(verify_prompt_station(&trust, &marks, &issue(&first, 3), NOW).is_ok());
    let refused = verify_prompt_station(&trust, &marks, &issue(&second, 3), NOW).unwrap_err();
    assert!(
        refused.contains("older than one this host accepted"),
        "{refused}"
    );
    // A higher serial may name the next prompt key.
    assert!(verify_prompt_station(&trust, &marks, &issue(&second, 4), NOW).is_ok());

    // What is remembered of a certificate with no prompt key is its key alone, as it always was.
    let plain = Certificate::issue_station(
        &authority.root,
        "e",
        &sealing,
        &answers.public_key(),
        false,
        1,
        current_window(),
    );
    assert_eq!(plain.floor_id(), plain.key);
}

#[test]
fn a_prompt_answer_is_signed_over_length_prefixed_fields() {
    let message = prompt_answer_message("run-1", "req-1", 3, r#"{"a":1}"#);
    assert!(message.starts_with(b"ai6-prompt-answer-v1"));
    // The Run and the request run together nowhere: moving a byte across them changes the message.
    assert_ne!(
        prompt_answer_message("run-1r", "eq-1", 3, r#"{"a":1}"#),
        message
    );
    assert_ne!(
        prompt_answer_message("run-", "1req-1", 3, r#"{"a":1}"#),
        message
    );
    // The claim's generation is in it: an answer made under one claim is none under the next.
    assert_ne!(
        prompt_answer_message("run-1", "req-1", 4, r#"{"a":1}"#),
        message
    );
    // Each field has its 4-byte length in front, and the answer is only its digest.
    let mut expected = b"ai6-prompt-answer-v1".to_vec();
    expected.extend_from_slice(&5u32.to_be_bytes());
    expected.extend_from_slice(b"run-1");
    expected.extend_from_slice(&5u32.to_be_bytes());
    expected.extend_from_slice(b"req-1");
    expected.extend_from_slice(&8u32.to_be_bytes());
    expected.extend_from_slice(&3u64.to_be_bytes());
    expected.extend_from_slice(&32u32.to_be_bytes());
    assert_eq!(message.len(), expected.len() + 32);
    assert!(message.starts_with(&expected));
    assert!(!String::from_utf8_lossy(&message).contains(r#"{"a":1}"#));
    // The answer's own text is what is hashed: a different spelling is a different message.
    assert_ne!(
        prompt_answer_message("run-1", "req-1", 3, r#"{ "a":1 }"#),
        message
    );
}
