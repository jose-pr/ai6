// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Operator activation of a replacement for this Station's sealing certificate.

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Arc;

use ai6::directorates::q::sealing::{
    CERTIFICATE_FILE, SEALING_KEY_FILE, SIGNING_KEY_FILE, SealingKey, SigningKey,
    StationCertificate, StationIdentity, TRUST_FILE, TrustFile, Vault, create_private_file,
    publish_station_certificate, write_sealing_file,
};
use ai6::directorates::registry::backend::RegistryBackend;

use crate::{BootstrapArg, load_bootstrap, open_station, publisher_config, station_of};

pub(crate) fn activate(bootstrap: &BootstrapArg, path: &Path, now: f64) -> Result<String, String> {
    let located = load_bootstrap(bootstrap)?;
    let opened = open_station(&located)?;
    let station = station_of(&located, &opened);
    let gateway = publisher_config(&located)?
        .ok_or("configure [unex] url and station_token for this Station first")?;
    let dir = &opened.identity_dir;
    let local = dir.join(CERTIFICATE_FILE);
    let candidate = StationCertificate::from_json(
        &fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?,
    )
    .ok_or("the replacement file holds no Station certificate")?;

    // Serialize issuance hand-offs performed by this command on the same Station host.
    let lock_path = dir.join("sealing.cert.lock");
    if let Err(error) = create_private_file(&lock_path, &[])
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(error.to_string());
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(|error| error.to_string())?;
    fs2::FileExt::lock_exclusive(&lock).map_err(|error| error.to_string())?;

    let key = SealingKey::open_existing(&dir.join(SEALING_KEY_FILE))
        .map_err(|error| error.to_string())?;
    let answers = SigningKey::open_existing(&dir.join(SIGNING_KEY_FILE))
        .map_err(|error| error.to_string())?;
    let trust = TrustFile::open(&dir.join(TRUST_FILE))
        .and_then(|file| file.trust())
        .map_err(|error| error.to_string())?;
    let vault = Vault::new(opened.registry.clone(), &station, Arc::new(key))
        .with_trust(trust)
        .with_identity(StationIdentity::new(Arc::new(answers), Some(local.clone())));
    let credential = vault.candidate_station_credential(candidate.clone(), now)?;
    let active = vault.own_certificate(now)?;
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
                "the replacement must preserve the current certificate's purposes".to_owned(),
            );
        }
    }
    let serial = new.serial;
    gateway.verify_station_credential(&credential, &station, serial)?;

    // A failed probe leaves both copies untouched. Publish first so a retry after a local
    // write failure can finish installing the exact same, already verified certificate.
    publish_station_certificate(opened.registry.as_ref(), &candidate, &station, now)
        .map_err(|error| error.to_string())?;
    write_sealing_file(&local, candidate.to_json().as_bytes())
        .map_err(|error| error.to_string())?;
    audit(
        opened.registry.as_ref(),
        &station,
        "station.certificate.activated",
        &format!("serial {serial}"),
        now,
    )?;
    Ok(format!(
        "Universal Exports verified {station} serial {serial}. Activated without a restart.\n"
    ))
}

pub(crate) fn audit(
    registry: &dyn RegistryBackend,
    station: &str,
    action: &str,
    target: &str,
    now: f64,
) -> Result<(), String> {
    let name = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
        .unwrap_or_else(|| "local".to_owned());
    registry
        .record_audit(&ai6::AuditRecord {
            id: format!("station-cert-{}", uuid::Uuid::new_v4().simple()),
            actor: format!("operator:{name}").chars().take(256).collect(),
            action: action.to_owned(),
            operation: String::new(),
            resource: Some(format!("station:{station}")),
            target: target.to_owned(),
            at: now,
        })
        .map_err(|error| {
            format!("the certificate change was stored but its audit was not written: {error}")
        })
}
