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
