// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Operator activation of a replacement for this Station's sealing certificate.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Arc;

use ai6::directorates::q::sealing::{
    CERTIFICATE_FILE, PREVIOUS_CERTIFICATE_FILE, Revocation, SEALING_KEY_FILE, SIGNING_KEY_FILE,
    SealingKey, SigningKey, StationCertificate, StationCredential, StationIdentity, TRUST_FILE,
    TrustFile, Vault, clear_previous_station_certificate, create_private_file, publish_revocation,
    publish_station_rotation, station_certificate, station_certificate_revision, station_subject,
    write_sealing_file,
};
use ai6::directorates::registry::backend::RegistryBackend;

use crate::{BootstrapArg, load_bootstrap, open_station, publisher_config, station_of};

pub(crate) fn activate(
    bootstrap: &BootstrapArg,
    path: &Path,
    force: bool,
    now: f64,
) -> Result<String, String> {
    let located = load_bootstrap(bootstrap)?;
    let opened = open_station(&located)?;
    let station = station_of(&located, &opened);
    let gateway = publisher_config(&located)?
        .ok_or("configure [unex] url and station_token for this Station first")?;
    activate_with(
        &opened.registry,
        &opened.identity_dir,
        &station,
        path,
        force,
        now,
        |credential, id, serial| gateway.verify_station_credential(credential, id, serial),
    )
}

/// Opens the activation lock for reading only. On Unix a link in its place is refused, since the
/// sealing directory may be one an unprivileged user can write while this runs as root.
fn open_lock(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

pub(crate) fn activate_with(
    registry: &Arc<dyn RegistryBackend>,
    identity_dir: &Path,
    station: &str,
    path: &Path,
    force: bool,
    now: f64,
    verify: impl FnOnce(&StationCredential, &str, u64) -> Result<(), String>,
) -> Result<String, String> {
    let local = identity_dir.join(CERTIFICATE_FILE);
    let prev_local = identity_dir.join(PREVIOUS_CERTIFICATE_FILE);
    let candidate = StationCertificate::from_json(
        &fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?,
    )
    .ok_or("the replacement file holds no Station certificate")?;

    // Serialize issuance hand-offs performed by this command on the same Station host.
    let lock_path = identity_dir.join("sealing.cert.lock");
    if let Err(error) = create_private_file(&lock_path, &[])
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error.to_string());
    }
    let lock =
        open_lock(&lock_path).map_err(|error| format!("{}: {error}", lock_path.display()))?;
    fs2::FileExt::lock_exclusive(&lock).map_err(|error| error.to_string())?;

    let key = SealingKey::open_existing(&identity_dir.join(SEALING_KEY_FILE))
        .map_err(|error| error.to_string())?;
    let answers = SigningKey::open_existing(&identity_dir.join(SIGNING_KEY_FILE))
        .map_err(|error| error.to_string())?;
    let trust = TrustFile::open(&identity_dir.join(TRUST_FILE))
        .and_then(|file| file.trust())
        .map_err(|error| error.to_string())?;
    let vault = Vault::builder(registry.clone(), station, Arc::new(key))
        .trust(trust)
        .identity(StationIdentity::new(Arc::new(answers), Some(local.clone())))
        .build();
    let credential = vault.candidate_station_credential(candidate.clone(), now)?;
    let (_, reg_prev, expect) = station_certificate_revision(registry.as_ref(), station)
        .map_err(|error| error.to_string())?;
    let current = vault.renewable_certificate(now)?;
    let subject = station_subject(station);
    let not_revoked =
        |cert: &StationCertificate| !vault.trust().is_revoked(&subject, cert.certificate.serial);
    let kept_prev = match current {
        Some(active) => {
            let old = &active.certificate;
            let new = &candidate.certificate;
            if candidate != active {
                if new.serial <= old.serial {
                    return Err(format!(
                        "the replacement serial must be higher than {}",
                        old.serial
                    ));
                }
                if new.purposes != old.purposes {
                    return Err(
                        "the replacement must preserve the current certificate's purposes"
                            .to_owned(),
                    );
                }
                if !force && new.not_after < old.not_after {
                    return Err(format!(
                        "the replacement expires earlier ({}) than the current certificate ({}): \
                         pass --force to activate it anyway",
                        new.not_after, old.not_after
                    ));
                }
            }
            if new.serial == old.serial {
                reg_prev.filter(not_revoked)
            } else {
                Some(active).filter(not_revoked)
            }
        }
        None => reg_prev.filter(not_revoked),
    };
    let serial = candidate.certificate.serial;
    verify(&credential, station, serial)?;

    audit_intent(
        registry.as_ref(),
        Some(&subject),
        "station.certificate.activate.intent",
        &format!("serial {serial}"),
        now,
    )?;

    // A failed CAS leaves both the Registry and local files untouched so concurrent rotations never
    // overwrite each other silently.
    publish_station_rotation(
        registry.as_ref(),
        &candidate,
        kept_prev.as_ref(),
        expect,
        station,
        now,
    )
    .map_err(|error| error.to_string())?;
    if let Some(prev) = &kept_prev {
        write_sealing_file(&prev_local, prev.to_json().as_bytes())
            .map_err(|error| error.to_string())?;
    } else if let Err(error) = fs::remove_file(&prev_local)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(format!("{}: {error}", prev_local.display()));
    }
    write_sealing_file(&local, candidate.to_json().as_bytes())
        .map_err(|error| error.to_string())?;
    audit_outcome(
        registry.as_ref(),
        Some(&subject),
        "station.certificate.activated",
        &format!("serial {serial}"),
        now,
    )?;
    Ok(format!(
        "Universal Exports verified {station} serial {serial}. Activated without a restart.\n"
    ))
}

pub(crate) fn check_revoke_target(
    registry: &dyn RegistryBackend,
    identity_dir: &Path,
    writer: &str,
    subject: &str,
    serial: u64,
    force: bool,
) -> Result<(), String> {
    if !force && let Some(station) = subject.strip_prefix("station:") {
        let reg_serial = station_certificate(registry, station)
            .map_err(|error| error.to_string())?
            .map(|cert| cert.certificate.serial);
        let local_serial = if writer == station {
            fs::read_to_string(identity_dir.join(CERTIFICATE_FILE))
                .ok()
                .and_then(|text| StationCertificate::from_json(&text))
                .map(|cert| cert.certificate.serial)
        } else {
            None
        };
        if reg_serial.max(local_serial) == Some(serial) {
            return Err(format!(
                "serial {serial} is the certificate {station} currently uses: rotate first or \
                 pass --force to revoke it anyway"
            ));
        }
    }
    Ok(())
}

pub(crate) fn publish_revocation_audited(
    registry: &dyn RegistryBackend,
    identity_dir: &Path,
    writer: &str,
    revocation: &Revocation,
    now: f64,
) -> Result<(), String> {
    let station = revocation.subject.strip_prefix("station:");
    let (intent_action, outcome_action) = if station.is_some() {
        (
            "station.certificate.revoke.intent",
            "station.certificate.revoked",
        )
    } else {
        ("certificate.revoke.intent", "certificate.revoked")
    };
    let target = format!("serial {}", revocation.serial);
    audit_intent(
        registry,
        Some(&revocation.subject),
        intent_action,
        &target,
        now,
    )?;
    publish_revocation(registry, revocation, writer, now).map_err(|error| error.to_string())?;
    if let Some(station) = station {
        clear_previous_station_certificate(registry, station, revocation.serial, writer, now)
            .map_err(|error| error.to_string())?;
        if writer == station {
            let prev_local = identity_dir.join(PREVIOUS_CERTIFICATE_FILE);
            if let Ok(text) = fs::read_to_string(&prev_local)
                && StationCertificate::from_json(&text)
                    .is_some_and(|cert| cert.certificate.serial == revocation.serial)
                && let Err(error) = fs::remove_file(&prev_local)
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(format!("{}: {error}", prev_local.display()));
            }
        }
    }
    audit_outcome(
        registry,
        Some(&revocation.subject),
        outcome_action,
        &target,
        now,
    )?;
    Ok(())
}

fn actor_name() -> String {
    let name = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
        .unwrap_or_else(|| "local".to_owned());
    format!("operator:{name}").chars().take(256).collect()
}

fn write_audit(
    registry: &dyn RegistryBackend,
    resource: Option<&str>,
    action: &str,
    target: &str,
    now: f64,
) -> Result<(), io::Error> {
    registry.record_audit(&ai6::AuditRecord {
        id: format!("station-cert-{}", uuid::Uuid::new_v4().simple()),
        actor: actor_name(),
        action: action.to_owned(),
        operation: String::new(),
        resource: resource.map(str::to_owned),
        target: target.to_owned(),
        at: now,
    })
}

fn audit_intent(
    registry: &dyn RegistryBackend,
    resource: Option<&str>,
    action: &str,
    target: &str,
    now: f64,
) -> Result<(), String> {
    write_audit(registry, resource, action, target, now).map_err(|error| {
        format!("could not record the certificate change intent in the audit log; no certificate was changed: {error}")
    })
}

fn audit_outcome(
    registry: &dyn RegistryBackend,
    resource: Option<&str>,
    action: &str,
    target: &str,
    now: f64,
) -> Result<(), String> {
    write_audit(registry, resource, action, target, now).map_err(|error| {
        format!("the certificate change was stored but its audit was not written: {error}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai6::directorates::q::sealing::{
        Certificate, Trust, previous_station_certificate, publish_station_certificate,
    };
    use ai6::directorates::registry::store::FileRegistry;

    fn setup_station(
        dir: &Path,
        _station: &str,
    ) -> (
        Arc<dyn RegistryBackend>,
        std::path::PathBuf,
        SigningKey,
        SealingKey,
        SigningKey,
    ) {
        let identity_dir = dir.join("state");
        fs::create_dir_all(&identity_dir).unwrap();
        let reg_dir = dir.join("registry");
        let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(&reg_dir));
        let root = SigningKey::generate();
        let key = SealingKey::open_or_create(&identity_dir.join(SEALING_KEY_FILE)).unwrap();
        let answers = SigningKey::open_or_create(&identity_dir.join(SIGNING_KEY_FILE)).unwrap();
        TrustFile {
            roots: vec![root.public_key().to_text()],
            ..Default::default()
        }
        .save(&identity_dir.join(TRUST_FILE))
        .unwrap();
        (registry, identity_dir, root, key, answers)
    }

    fn issue(
        root: &SigningKey,
        station: &str,
        key: &SealingKey,
        answers: &SigningKey,
        serial: u64,
        window: (f64, f64),
    ) -> StationCertificate {
        StationCertificate {
            certificate: Certificate::issue_station(
                root,
                station,
                &key.public_key().to_text(),
                &answers.public_key(),
                false,
                serial,
                window,
            ),
            issuer: None,
        }
    }

    fn vault_for(registry: &Arc<dyn RegistryBackend>, identity_dir: &Path, station: &str) -> Vault {
        let key = SealingKey::open_existing(&identity_dir.join(SEALING_KEY_FILE)).unwrap();
        let answers = SigningKey::open_existing(&identity_dir.join(SIGNING_KEY_FILE)).unwrap();
        let trust = TrustFile::open(&identity_dir.join(TRUST_FILE))
            .and_then(|file| file.trust())
            .unwrap();
        Vault::builder(registry.clone(), station, Arc::new(key))
            .trust(trust.into_builder().revocation_refresh(0.0).build())
            .identity(StationIdentity::new(
                Arc::new(answers),
                Some(identity_dir.join(CERTIFICATE_FILE)),
            ))
            .build()
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_activation_lock_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, state, root, key, answers) = setup_station(dir.path(), "lnk");
        let now = 1_700_000_000.0;
        let first = issue(&root, "lnk", &key, &answers, 1, (now - 60.0, now + 3600.0));
        let second = issue(&root, "lnk", &key, &answers, 2, (now - 10.0, now + 7200.0));
        write_sealing_file(&state.join(CERTIFICATE_FILE), first.to_json().as_bytes()).unwrap();
        publish_station_certificate(registry.as_ref(), &first, "lnk", now).unwrap();
        let target = dir.path().join("elsewhere");
        fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, state.join("sealing.cert.lock")).unwrap();

        let candidate_path = dir.path().join("second.cert");
        write_sealing_file(&candidate_path, second.to_json().as_bytes()).unwrap();
        let err = activate_with(
            &registry,
            &state,
            "lnk",
            &candidate_path,
            false,
            now,
            |_, _, _| Ok(()),
        )
        .unwrap_err();
        assert!(err.contains("sealing.cert.lock"), "{err}");
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert_eq!(
            fs::read_to_string(state.join(CERTIFICATE_FILE)).unwrap(),
            first.to_json()
        );
    }

    #[test]
    fn rotation_refuses_earlier_not_after_unless_force_and_keeps_previous_until_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, state, root, key, answers) = setup_station(dir.path(), "alpha");
        let now = 1_700_000_000.0;
        let first = issue(
            &root,
            "alpha",
            &key,
            &answers,
            1,
            (now - 60.0, now + 3600.0),
        );
        let shorter = issue(
            &root,
            "alpha",
            &key,
            &answers,
            2,
            (now - 10.0, now + 1800.0),
        );
        write_sealing_file(&state.join(CERTIFICATE_FILE), first.to_json().as_bytes()).unwrap();
        publish_station_certificate(registry.as_ref(), &first, "alpha", now).unwrap();

        let candidate_path = dir.path().join("candidate.cert");
        write_sealing_file(&candidate_path, shorter.to_json().as_bytes()).unwrap();

        let err = activate_with(
            &registry,
            &state,
            "alpha",
            &candidate_path,
            false,
            now,
            |_, _, _| Ok(()),
        )
        .unwrap_err();
        assert!(err.contains("--force"), "{err}");
        assert_eq!(
            station_certificate(registry.as_ref(), "alpha").unwrap(),
            Some(first.clone())
        );

        activate_with(
            &registry,
            &state,
            "alpha",
            &candidate_path,
            true,
            now,
            |_, _, _| Ok(()),
        )
        .unwrap();
        assert_eq!(
            station_certificate(registry.as_ref(), "alpha").unwrap(),
            Some(shorter.clone())
        );
        assert_eq!(
            previous_station_certificate(registry.as_ref(), "alpha").unwrap(),
            Some(first.clone())
        );
        assert_eq!(
            fs::read_to_string(state.join(PREVIOUS_CERTIFICATE_FILE)).unwrap(),
            first.to_json()
        );

        // Current certificate is used while healthy; fallback kicks in only if current is unusable.
        let vault = vault_for(&registry, &state, "alpha");
        assert_eq!(vault.own_certificate(now).unwrap(), shorter);

        // Revoking serial 2 makes current unusable, so own_certificate falls back to serial 1.
        let rev2 = Revocation::issue(&root, "station:alpha", 2, now);
        publish_revocation_audited(registry.as_ref(), &state, "alpha", &rev2, now).unwrap();
        assert_eq!(vault.own_certificate(now).unwrap(), first);

        // Revoking the old serial 1 removes both Registry and local previous certificates.
        let rev1 = Revocation::issue(&root, "station:alpha", 1, now);
        publish_revocation_audited(registry.as_ref(), &state, "alpha", &rev1, now).unwrap();
        assert_eq!(
            previous_station_certificate(registry.as_ref(), "alpha").unwrap(),
            None
        );
        assert!(!state.join(PREVIOUS_CERTIFICATE_FILE).exists());
        assert!(vault.own_certificate(now).is_err());
    }

    #[test]
    fn rotation_allows_renewing_an_already_expired_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, state, root, key, answers) = setup_station(dir.path(), "expired");
        let now = 1_700_000_000.0;
        let old = issue(
            &root,
            "expired",
            &key,
            &answers,
            1,
            (now - 7200.0, now - 600.0),
        );
        let fresh = issue(
            &root,
            "expired",
            &key,
            &answers,
            2,
            (now - 10.0, now + 3600.0),
        );
        write_sealing_file(&state.join(CERTIFICATE_FILE), old.to_json().as_bytes()).unwrap();
        publish_station_certificate(registry.as_ref(), &old, "expired", now - 7200.0).unwrap();

        let vault = vault_for(&registry, &state, "expired");
        assert!(vault.own_certificate(now).is_err());

        let candidate_path = dir.path().join("fresh.cert");
        write_sealing_file(&candidate_path, fresh.to_json().as_bytes()).unwrap();
        activate_with(
            &registry,
            &state,
            "expired",
            &candidate_path,
            false,
            now,
            |_, _, _| Ok(()),
        )
        .unwrap();
        assert_eq!(vault.own_certificate(now).unwrap(), fresh);
    }

    #[test]
    fn rotation_uses_compare_and_swap_on_the_revision_read() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, state, root, key, answers) = setup_station(dir.path(), "cas");
        let now = 1_700_000_000.0;
        let first = issue(&root, "cas", &key, &answers, 1, (now - 60.0, now + 3600.0));
        let second = issue(&root, "cas", &key, &answers, 2, (now - 10.0, now + 7200.0));
        let concurrent = issue(&root, "cas", &key, &answers, 3, (now - 10.0, now + 9000.0));
        write_sealing_file(&state.join(CERTIFICATE_FILE), first.to_json().as_bytes()).unwrap();
        publish_station_certificate(registry.as_ref(), &first, "cas", now).unwrap();

        let candidate_path = dir.path().join("second.cert");
        write_sealing_file(&candidate_path, second.to_json().as_bytes()).unwrap();
        let err = activate_with(
            &registry,
            &state,
            "cas",
            &candidate_path,
            false,
            now,
            |_, _, _| {
                publish_station_certificate(registry.as_ref(), &concurrent, "cas", now)
                    .map_err(|e| e.to_string())
            },
        )
        .unwrap_err();
        assert!(
            err.contains("revision") || err.contains("conflict"),
            "{err}"
        );
        assert_eq!(
            station_certificate(registry.as_ref(), "cas").unwrap(),
            Some(concurrent)
        );
        assert_eq!(
            fs::read_to_string(state.join(CERTIFICATE_FILE)).unwrap(),
            first.to_json()
        );
    }

    #[test]
    fn failed_intent_audit_stops_both_rotation_and_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, state, root, key, answers) = setup_station(dir.path(), "auditfail");
        let now = 1_700_000_000.0;
        let first = issue(
            &root,
            "auditfail",
            &key,
            &answers,
            1,
            (now - 60.0, now + 3600.0),
        );
        let second = issue(
            &root,
            "auditfail",
            &key,
            &answers,
            2,
            (now - 10.0, now + 7200.0),
        );
        write_sealing_file(&state.join(CERTIFICATE_FILE), first.to_json().as_bytes()).unwrap();
        publish_station_certificate(registry.as_ref(), &first, "auditfail", now).unwrap();

        // Block creating registry/audit directory so record_audit fails.
        fs::write(dir.path().join("registry").join("audit"), b"blocked").unwrap();

        let candidate_path = dir.path().join("second.cert");
        write_sealing_file(&candidate_path, second.to_json().as_bytes()).unwrap();
        let err = activate_with(
            &registry,
            &state,
            "auditfail",
            &candidate_path,
            false,
            now,
            |_, _, _| Ok(()),
        )
        .unwrap_err();
        assert!(err.contains("intent"), "{err}");
        assert_eq!(
            station_certificate(registry.as_ref(), "auditfail").unwrap(),
            Some(first.clone())
        );
        assert_eq!(
            fs::read_to_string(state.join(CERTIFICATE_FILE)).unwrap(),
            first.to_json()
        );

        let rev = Revocation::issue(&root, "station:auditfail", 1, now);
        let rev_err = publish_revocation_audited(registry.as_ref(), &state, "auditfail", &rev, now)
            .unwrap_err();
        assert!(rev_err.contains("intent"), "{rev_err}");
        let trust = Trust::builder(vec![root.public_key()])
            .revocation_refresh(0.0)
            .build();
        assert_eq!(
            trust.refresh_revocations(registry.as_ref(), now).unwrap(),
            0
        );
        assert!(!trust.is_revoked("station:auditfail", 1));
    }

    #[test]
    fn revoke_refuses_current_serial_unless_force() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, state, root, key, answers) = setup_station(dir.path(), "revguard");
        let now = 1_700_000_000.0;
        let first = issue(
            &root,
            "revguard",
            &key,
            &answers,
            1,
            (now - 60.0, now + 3600.0),
        );
        let second = issue(
            &root,
            "revguard",
            &key,
            &answers,
            2,
            (now - 10.0, now + 7200.0),
        );
        write_sealing_file(&state.join(CERTIFICATE_FILE), second.to_json().as_bytes()).unwrap();
        publish_station_certificate(registry.as_ref(), &first, "revguard", now).unwrap();
        publish_station_certificate(registry.as_ref(), &second, "revguard", now).unwrap();

        let err = check_revoke_target(
            registry.as_ref(),
            &state,
            "revguard",
            "station:revguard",
            2,
            false,
        )
        .unwrap_err();
        assert!(
            err.contains("serial 2") && err.contains("revguard"),
            "{err}"
        );
        check_revoke_target(
            registry.as_ref(),
            &state,
            "revguard",
            "station:revguard",
            2,
            true,
        )
        .unwrap();
        check_revoke_target(
            registry.as_ref(),
            &state,
            "revguard",
            "station:revguard",
            1,
            false,
        )
        .unwrap();
        let records = registry.list_audit(10).unwrap();
        assert!(records.is_empty());
    }
}
