// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Ownership and error formatting for files in a Station's sealing directory.
//!
//! When an operator runs `ai6 secret-trust` as `root` against a Station's sealing directory owned
//! by the Station user, any file created or replaced there (`sealing.marks`, `sealing.marks.lock`,
//! `sealing.key`, `sealing.sign`, `sealing.trust`, `sealing.cert`, `sealing.revoked`,
//! `sealing.epoch`) must belong to the directory's owner so the unprivileged Station can open and
//! replace it later.

use std::io;
use std::path::Path;

/// The parent directory of `path`, defaulting to `"."` for a bare filename.
pub(super) fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Wraps an I/O failure on a sealing directory file so the message names the file and how to fix
/// ownership/permissions.
pub(super) fn sealing_file_error(path: &Path, verb: &str, error: io::Error) -> io::Error {
    if error.to_string().contains("Station's sealing directory") {
        return error;
    }
    io::Error::new(
        error.kind(),
        format!(
            "cannot {verb} {}: {error}; ensure files in the Station's sealing directory belong to \
             and are writable by the Station user (for example `chown` to the Station user)",
            path.display()
        ),
    )
}

#[cfg(unix)]
mod imp {
    use std::io;
    use std::os::unix::fs::MetadataExt as _;
    use std::path::Path;

    fn owner_label(uid: u32) -> String {
        if let Ok(passwd) = std::fs::read_to_string("/etc/passwd") {
            let target = uid.to_string();
            for line in passwd.lines() {
                let mut fields = line.split(':');
                if let (Some(name), Some(_), Some(id)) =
                    (fields.next(), fields.next(), fields.next())
                    && id == target
                {
                    return format!("user '{name}' (uid {uid})");
                }
            }
        }
        format!("uid {uid}")
    }

    pub(super) fn check_dir_owner(dir: &Path) -> io::Result<(u32, u32)> {
        let meta = std::fs::metadata(dir)?;
        let (dir_uid, dir_gid) = (meta.uid(), meta.gid());
        let euid = rustix::process::geteuid().as_raw();
        if euid != 0 && euid != dir_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "refusing to write in sealing directory {} as uid {euid}: directory is owned \
                     by {} (run as that user or as root)",
                    dir.display(),
                    owner_label(dir_uid)
                ),
            ));
        }
        Ok((dir_uid, dir_gid))
    }

    pub(super) fn match_dir_owner(path: &Path) -> io::Result<()> {
        let parent = super::parent_dir(path);
        let (dir_uid, dir_gid) = check_dir_owner(parent)?;
        if rustix::process::geteuid().as_raw() == 0 {
            let file_meta = std::fs::symlink_metadata(path)?;
            if file_meta.uid() != dir_uid || file_meta.gid() != dir_gid {
                std::os::unix::fs::chown(path, Some(dir_uid), Some(dir_gid))?;
            }
        }
        Ok(())
    }
}

#[cfg(not(unix))]
mod imp {
    use std::io;
    use std::path::Path;

    pub(super) fn check_dir_owner(_dir: &Path) -> io::Result<(u32, u32)> {
        Ok((0, 0))
    }

    pub(super) fn match_dir_owner(_path: &Path) -> io::Result<()> {
        Ok(())
    }
}

/// Checks that the current process may create files owned like `dir`: either it owns `dir` or it
/// runs as root (which will `chown` created files to `dir`'s owner).
pub(super) fn check_dir_owner(dir: &Path) -> io::Result<()> {
    imp::check_dir_owner(dir).map(|_| ())
}

/// Ensures `path` belongs to its parent directory's `(uid, gid)` when running as root on Unix.
pub fn match_dir_owner(path: &Path) -> io::Result<()> {
    imp::match_dir_owner(path)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::MetadataExt as _;

    use super::super::signing::{EpochStore, Revocation, SigningKey, Trust, TrustFile};
    use super::super::{
        CERTIFICATE_FILE, EPOCH_FILE, MARKS_FILE, Marks, REVOKED_FILE, SEALING_KEY_FILE,
        SIGNING_KEY_FILE, SealingKey, TRUST_FILE, write_sealing_file,
    };

    fn non_root_owner() -> (u32, u32) {
        if let Ok(passwd) = std::fs::read_to_string("/etc/passwd") {
            for line in passwd.lines() {
                let mut fields = line.split(':');
                if let (Some(name), Some(_), Some(uid_str), Some(gid_str)) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                    && name == "nobody"
                    && let (Ok(uid), Ok(gid)) = (uid_str.parse::<u32>(), gid_str.parse::<u32>())
                    && uid != 0
                {
                    return (uid, gid);
                }
            }
        }
        (65534, 65534)
    }

    #[test]
    fn files_created_as_root_in_another_users_directory_match_the_directory_owner() {
        if !rustix::process::geteuid().is_root() {
            eprintln!(
                "skipped: requires root (euid == 0) to chown a test directory to another user"
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (uid, gid) = non_root_owner();
        std::os::unix::fs::chown(dir.path(), Some(uid), Some(gid)).unwrap();

        SealingKey::open_or_create(&dir.path().join(SEALING_KEY_FILE)).unwrap();
        SigningKey::open_or_create(&dir.path().join(SIGNING_KEY_FILE)).unwrap();
        TrustFile::default()
            .save(&dir.path().join(TRUST_FILE))
            .unwrap();
        write_sealing_file(&dir.path().join(CERTIFICATE_FILE), b"{}").unwrap();

        let marks = Marks::open(&dir.path().join(MARKS_FILE)).unwrap();
        marks.accept("scope-key/global", 0, 1, Some("aa")).unwrap();

        let root = SigningKey::generate();
        let trust = Trust::strict(vec![root.public_key()])
            .with_revocations_kept(&dir.path().join(REVOKED_FILE))
            .unwrap();
        trust
            .revoke(&Revocation::issue(&root, "station:a", 1, 100.0))
            .unwrap();

        let registry = std::sync::Arc::new(
            crate::directorates::registry::store::FileRegistry::open(dir.path().join("reg")),
        );
        let vault =
            super::super::Vault::new(registry, "a", std::sync::Arc::new(SealingKey::generate()))
                .with_marks(std::sync::Arc::new(marks));
        let signer = super::super::Signer::new(
            std::sync::Arc::new(SigningKey::generate()),
            super::super::Certificate::issue(
                &root,
                "m",
                &SigningKey::generate().public_key(),
                std::collections::BTreeSet::from([super::super::Purpose::ScopeKeyRecords]),
                1,
                (0.0, 1000.0),
            ),
        );
        vault
            .take_up_m_key(signer, &EpochStore::File(dir.path().join(EPOCH_FILE)), 10.0)
            .unwrap();

        for name in [
            SEALING_KEY_FILE,
            SIGNING_KEY_FILE,
            TRUST_FILE,
            CERTIFICATE_FILE,
            MARKS_FILE,
            "sealing.marks.lock",
            REVOKED_FILE,
            EPOCH_FILE,
        ] {
            let path = dir.path().join(name);
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(
                (meta.uid(), meta.gid()),
                (uid, gid),
                "{} was left owned by {}:{} instead of {uid}:{gid}",
                path.display(),
                meta.uid(),
                meta.gid()
            );
        }
    }
}
