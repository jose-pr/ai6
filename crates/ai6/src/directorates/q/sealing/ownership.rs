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

/// Stages a complete file in its destination directory with the requested Unix mode.
#[cfg(unix)]
pub(super) fn stage_file(
    path: &Path,
    bytes: &[u8],
    mode: u32,
) -> io::Result<tempfile::NamedTempFile> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let dir = parent_dir(path);
    let owner = check_dir_owner(dir)?;
    // Use the descriptor for every write and owner change before publishing the name.
    let mut temporary = tempfile::Builder::new().make_in(dir, |name| {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(mode)
            .open(name)
    })?;
    temporary.write_all(bytes)?;
    match_open_file_owner(temporary.as_file(), owner)?;
    temporary.as_file().sync_all()?;
    Ok(temporary)
}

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

    pub(super) fn match_open_file_owner(file: &std::fs::File, owner: (u32, u32)) -> io::Result<()> {
        if rustix::process::geteuid().is_root() {
            let meta = file.metadata()?;
            if (meta.uid(), meta.gid()) != owner {
                std::os::unix::fs::fchown(file, Some(owner.0), Some(owner.1))?;
            }
        }
        Ok(())
    }

    #[cfg(any(feature = "station-tls", test))]
    pub(super) fn match_dir_owner(path: &Path) -> io::Result<()> {
        let parent = super::parent_dir(path);
        let (dir_uid, dir_gid) = check_dir_owner(parent)?;
        if rustix::process::geteuid().as_raw() == 0 {
            let file_meta = std::fs::symlink_metadata(path)?;
            if file_meta.uid() != dir_uid || file_meta.gid() != dir_gid {
                std::os::unix::fs::lchown(path, Some(dir_uid), Some(dir_gid))?;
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

    pub(super) fn match_open_file_owner(
        _file: &std::fs::File,
        _owner: (u32, u32),
    ) -> io::Result<()> {
        Ok(())
    }
}

/// Returns the directory's owner to a process that either owns it or runs as root.
pub(super) fn check_dir_owner(dir: &Path) -> io::Result<(u32, u32)> {
    imp::check_dir_owner(dir)
}

/// Matches the directory's owner on an open file when running as root on Unix.
pub(super) fn match_open_file_owner(file: &std::fs::File, owner: (u32, u32)) -> io::Result<()> {
    imp::match_open_file_owner(file, owner)
}

/// Matches ownership by pathname without following a symlink.
#[cfg(all(unix, any(feature = "station-tls", test)))]
pub(crate) fn match_dir_owner(path: &Path) -> io::Result<()> {
    imp::match_dir_owner(path)
}

#[cfg(all(not(unix), feature = "station-tls"))]
pub(crate) fn match_dir_owner(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::io;
    use std::os::unix::fs::{MetadataExt as _, lchown, symlink};

    use super::super::signing::{EpochStore, Revocation, SigningKey, Trust, TrustFile};
    use super::super::{
        CERTIFICATE_FILE, EPOCH_FILE, MARKS_FILE, Marks, REVOKED_FILE, SEALING_KEY_FILE,
        SIGNING_KEY_FILE, SealingKey, TRUST_FILE, create_private_file, write_sealing_file,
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
    fn a_stale_temporary_directory_does_not_block_a_sealing_write() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join("sealing.cert.tmp");
        std::fs::create_dir(&stale).unwrap();

        let certificate = dir.path().join(CERTIFICATE_FILE);
        write_sealing_file(&certificate, b"{}").unwrap();
        assert_eq!(std::fs::read(&certificate).unwrap(), b"{}");
        assert!(stale.is_dir());
    }

    #[test]
    fn a_planted_temporary_symlink_never_redirects_a_root_write_or_chown() {
        if !rustix::process::geteuid().is_root() {
            eprintln!("skipped: requires root to verify sealing-file ownership");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let owner = non_root_owner();
        lchown(dir.path(), Some(owner.0), Some(owner.1)).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("sentinel");
        fs::write(&sentinel, b"untouched").unwrap();
        let before = fs::metadata(&sentinel).unwrap();
        let stale = dir.path().join("sealing.cert.tmp");
        symlink(&sentinel, &stale).unwrap();

        let certificate = dir.path().join(CERTIFICATE_FILE);
        write_sealing_file(&certificate, b"{}").unwrap();

        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        let after = fs::metadata(&sentinel).unwrap();
        assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
        assert_eq!(fs::read_link(&stale).unwrap(), sentinel);
        let meta = fs::symlink_metadata(&certificate).unwrap();
        assert!(meta.is_file());
        assert_eq!((meta.uid(), meta.gid()), owner);
        assert_eq!(fs::read(&certificate).unwrap(), b"{}");
    }

    #[test]
    fn a_sealing_write_replaces_a_final_symlink_without_following_it() {
        let dir = tempfile::tempdir().unwrap();
        let sentinel = dir.path().join("sentinel");
        fs::write(&sentinel, b"untouched").unwrap();
        let certificate = dir.path().join(CERTIFICATE_FILE);
        symlink(&sentinel, &certificate).unwrap();

        write_sealing_file(&certificate, b"{}").unwrap();

        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        assert!(fs::symlink_metadata(&certificate).unwrap().is_file());
        assert_eq!(fs::read(&certificate).unwrap(), b"{}");
    }

    #[test]
    fn matching_path_ownership_updates_a_dangling_symlink() {
        if !rustix::process::geteuid().is_root() {
            eprintln!("skipped: requires root to verify symlink ownership");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let owner = non_root_owner();
        lchown(dir.path(), Some(owner.0), Some(owner.1)).unwrap();
        let missing = dir.path().join("missing");
        let link = dir.path().join("link");
        symlink(&missing, &link).unwrap();

        super::match_dir_owner(&link).unwrap();

        let meta = fs::symlink_metadata(&link).unwrap();
        assert!(meta.file_type().is_symlink());
        assert_eq!((meta.uid(), meta.gid()), owner);
        assert_eq!(fs::read_link(&link).unwrap(), missing);
        assert!(!missing.exists());
    }

    #[test]
    fn private_keys_refuse_final_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let sealing_target = dir.path().join("other-sealing-key");
        let signing_target = dir.path().join("other-signing-key");
        SealingKey::open_or_create(&sealing_target).unwrap();
        SigningKey::open_or_create(&signing_target).unwrap();
        let sealing = dir.path().join(SEALING_KEY_FILE);
        let signing = dir.path().join(SIGNING_KEY_FILE);
        symlink(&sealing_target, &sealing).unwrap();
        symlink(&signing_target, &signing).unwrap();

        assert!(SealingKey::open_existing(&sealing).is_err());
        assert!(SealingKey::open_or_create(&sealing).is_err());
        assert!(SigningKey::open_or_create(&signing).is_err());
        assert_eq!(
            create_private_file(&signing, b"unused").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_link(&sealing).unwrap(), sealing_target);
        assert_eq!(fs::read_link(&signing).unwrap(), signing_target);
    }

    #[test]
    fn marks_refuse_a_symlink_at_the_lock_path() {
        let dir = tempfile::tempdir().unwrap();
        let sentinel = dir.path().join("sentinel");
        fs::write(&sentinel, b"untouched").unwrap();
        let lock = dir.path().join("sealing.marks.lock");
        symlink(&sentinel, &lock).unwrap();
        let path = dir.path().join(MARKS_FILE);
        let marks = Marks::open(&path).unwrap();

        let error = marks
            .accept("scope-key/global", 0, 1, Some("aa"))
            .unwrap_err();

        assert!(error.to_string().contains(&lock.display().to_string()));
        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        assert!(!path.exists());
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
        lchown(dir.path(), Some(uid), Some(gid)).unwrap();

        SealingKey::open_or_create(&dir.path().join(SEALING_KEY_FILE)).unwrap();
        SigningKey::open_or_create(&dir.path().join(SIGNING_KEY_FILE)).unwrap();
        TrustFile::default()
            .save(&dir.path().join(TRUST_FILE))
            .unwrap();
        write_sealing_file(&dir.path().join(CERTIFICATE_FILE), b"{}").unwrap();

        let marks = Marks::open(&dir.path().join(MARKS_FILE)).unwrap();
        marks.accept("scope-key/global", 0, 1, Some("aa")).unwrap();

        let root = SigningKey::generate();
        let trust = Trust::builder(vec![root.public_key()])
            .revocations_kept(&dir.path().join(REVOKED_FILE))
            .unwrap()
            .build();
        trust
            .revoke(&Revocation::issue(&root, "station:a", 1, 100.0))
            .unwrap();

        let registry = std::sync::Arc::new(
            crate::directorates::registry::store::FileRegistry::open(dir.path().join("reg")),
        );
        let vault = super::super::Vault::builder(
            registry,
            "a",
            std::sync::Arc::new(SealingKey::generate()),
        )
        .marks(std::sync::Arc::new(marks))
        .build();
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
