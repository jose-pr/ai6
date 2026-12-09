// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files only the user who made them can open: private keys, tokens and logins.
//!
//! A file made the usual way takes the access of its directory, and on Windows that often names
//! a group besides the account the Station runs as. A file made here has no access but its
//! owner's from the moment it exists: mode `0600` given at creation on Unix, and on Windows an
//! access list of its own that is protected from inheritance and allows the current user alone.
//!
//! Write every secret through this module, and tighten a secret that an older release or another
//! program wrote with [`tighten`].

use std::io;
use std::path::{Path, PathBuf};

#[cfg(windows)]
mod windows;

/// Makes `path`, which must not exist, holding `bytes`, with no access but its owner's. Its
/// directory must exist.
///
/// # Errors
///
/// [`io::ErrorKind::AlreadyExists`] when `path` exists, which is left as it was; the system's
/// otherwise.
pub fn create_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    create_new_in_place(path, bytes)
}

#[cfg(unix)]
fn create_new_in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    // The mode is given to `open`, so the file is never readable by others, not even briefly.
    let mut staged = tempfile::Builder::new().make_in(dir, |name| {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(name)
    })?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(path)
        .map(|_| ())
        .map_err(|error| error.error)
}

/// A file of its own is made private and written, then linked under `path`, which fails when there
/// is a file there: a process that loses a race reads a whole file, never a part of one.
#[cfg(windows)]
fn create_new_in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staged = sibling(path);
    windows::create_new(&staged, bytes).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })?;
    let linked = std::fs::hard_link(&staged, path);
    let _ = std::fs::remove_file(&staged);
    linked
}

/// Where there are no owner-only files to make, the file is made as it is.
#[cfg(not(any(unix, windows)))]
fn create_new_in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// A key that lives in a file: what `read` finds there, else a key `generate` makes together
/// with its file text, written to `path` by [`create_new`]. Of two processes that make one at the
/// same moment, both end with the key written first.
///
/// # Errors
///
/// What `read` or `generate` fail with, or `io_failed` of the system's error when the file cannot
/// be written.
pub fn open_or_create<K, B, E>(
    path: &Path,
    read: impl Fn() -> Result<Option<K>, E>,
    generate: impl FnOnce() -> Result<(K, B), E>,
    io_failed: impl FnOnce(io::Error) -> E,
) -> Result<K, E>
where
    B: AsRef<[u8]>,
{
    if let Some(found) = read()? {
        return Ok(found);
    }
    let (key, text) = generate()?;
    match create_new(path, text.as_ref()) {
        Ok(()) => Ok(key),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => match read()? {
            Some(theirs) => Ok(theirs),
            None => Err(io_failed(error)),
        },
        Err(error) => Err(io_failed(error)),
    }
}

/// The link key at `path`, a new one of `method` written there when there is none, with no access
/// but this user's: the library's own write leaves a file on Windows with its directory's access
/// list. A key of another method is refused, never replaced.
///
/// # Errors
///
/// As [`cabuya::auth::Identity::open_or_create`].
#[cfg(feature = "link-key")]
pub fn open_link_key(
    path: &Path,
    method: cabuya::auth::Method,
) -> Result<cabuya::auth::Identity, cabuya::Error> {
    use cabuya::auth::Identity;

    open_or_create(
        path,
        || {
            Identity::read(path)?
                .map(|found| found.of_method(method))
                .transpose()
        },
        || {
            let key = Identity::generate(method)?;
            let text = match &key {
                Identity::WebCrypto(secret) => {
                    secret.to_pkcs8_pem().map_err(|error| error.to_string())
                }
                Identity::Noise(secret) => secret.to_pkcs8_pem().map_err(|error| error.to_string()),
                _ => Err("a key of a method this release cannot write".to_owned()),
            }
            .map_err(cabuya::Error::Identity)?;
            Ok((key, text))
        },
        |error| cabuya::Error::Identity(format!("the key file cannot be written: {error}")),
    )
}

/// A name beside `path` that no other call of this process uses, and that another process is
/// unlikely to.
fn sibling(path: &Path) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let count = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{nonce}.{count}.tmp", std::process::id()));
    path.with_file_name(name)
}

/// Writes `bytes` to `path` with no access but its owner's, replacing any file there: a file of
/// its own beside it is made private first and then renamed over `path`, so a reader sees the old
/// contents or the new, and neither is ever open to others.
///
/// # Errors
///
/// The system's; the file of its own is removed then.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staged = sibling(path);
    create_new(&staged, bytes)?;
    std::fs::rename(&staged, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })
}

/// Takes every access but the owner's off the file at `path`: on Unix the group and other bits of
/// its mode, on Windows its access list but the current user's. Only a file this user owns and
/// that is a regular file is changed.
///
/// # Errors
///
/// The system's; [`io::ErrorKind::InvalidInput`] when `path` is a link, which this does not
/// follow, or not a regular file; [`io::ErrorKind::PermissionDenied`] on Unix when another user
/// owns it, and the file is left as it is.
pub fn restrict(path: &Path) -> io::Result<()> {
    restrict_in_place(path)
}

#[cfg(unix)]
fn restrict_in_place(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};

    // Opened without following a link and without waiting on a pipe, then everything is decided
    // and done on the open file, so a path swapped meanwhile is not the file that changes.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|error| {
            if error.raw_os_error() == Some(libc::ELOOP) {
                io::Error::new(io::ErrorKind::InvalidInput, "a link, which is not followed")
            } else {
                error
            }
        })?;
    let found = file.metadata()?;
    if !found.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if found.uid() != rustix::process::geteuid().as_raw() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "another user owns it",
        ));
    }
    file.set_permissions(std::fs::Permissions::from_mode(found.mode() & 0o7700))
}

#[cfg(windows)]
fn restrict_in_place(path: &Path) -> io::Result<()> {
    windows::restrict(path)
}

#[cfg(not(any(unix, windows)))]
fn restrict_in_place(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Whether the file at `path` is open to its owner alone.
///
/// # Errors
///
/// The system's: [`io::ErrorKind::NotFound`] when there is no file.
pub fn is_owner_only(path: &Path) -> io::Result<bool> {
    is_owner_only_in_place(path)
}

#[cfg(unix)]
fn is_owner_only_in_place(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt as _;
    let found = std::fs::symlink_metadata(path)?;
    Ok(!found.file_type().is_symlink() && found.permissions().mode() & 0o077 == 0)
}

#[cfg(windows)]
fn is_owner_only_in_place(path: &Path) -> io::Result<bool> {
    windows::is_owner_only(path)
}

#[cfg(not(any(unix, windows)))]
fn is_owner_only_in_place(path: &Path) -> io::Result<bool> {
    std::fs::symlink_metadata(path).map(|_| true)
}

/// Restricts the file at `path` unless it is owner-only already. `true` when it took access off;
/// `false` when there was nothing to take or no file.
///
/// # Errors
///
/// As [`restrict`] and [`is_owner_only`], except that a missing file is not one.
pub fn tighten(path: &Path) -> io::Result<bool> {
    match is_owner_only(path) {
        Ok(true) => Ok(false),
        Ok(false) => restrict(path).map(|()| true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// What [`keep_private`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Kept {
    /// The files that were open to others and no longer are.
    pub tightened: Vec<PathBuf>,
    /// The files that are open to others and could not be made private, with why.
    pub refused: Vec<(PathBuf, String)>,
}

impl Kept {
    /// One line saying which files were tightened; `None` when there were none.
    #[must_use]
    pub fn report(&self) -> Option<String> {
        if self.tightened.is_empty() {
            return None;
        }
        let names: Vec<String> = self
            .tightened
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        Some(format!(
            "made these private files readable by their owner alone: {}",
            names.join(", ")
        ))
    }

    /// The files left open to others, as a program reports a weakening.
    #[must_use]
    pub fn weakenings(&self) -> Vec<String> {
        self.refused
            .iter()
            .map(|(path, why)| {
                format!(
                    "{} is open to other users and could not be made private: {why}",
                    path.display()
                )
            })
            .collect()
    }
}

/// Takes every access but the owner's off each of `files` that has more, and answers which. A file
/// that is not there is not an error; one that cannot be restricted is kept out of
/// [`Kept::tightened`] and named in [`Kept::refused`], and the caller goes on.
#[must_use]
pub fn keep_private(files: impl IntoIterator<Item = PathBuf>) -> Kept {
    let mut kept = Kept::default();
    for path in files {
        match tighten(&path) {
            Ok(true) => kept.tightened.push(path),
            Ok(false) => {}
            Err(error) => kept.refused.push((path, error.to_string())),
        }
    }
    kept
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_file_is_made_owner_only_whatever_the_umask_and_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        let path = dir.path().join("key");
        create_new(&path, b"secret").unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        assert!(is_owner_only(&path).unwrap());
    }

    #[test]
    fn a_file_is_never_made_over_another() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        create_new(&path, b"first").unwrap();
        let error = create_new(&path, b"second").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_replaced_file_is_owner_only_and_leaves_nothing_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("login");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        replace(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_open_to_others_is_tightened_once_and_a_missing_one_is_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("identity.pem");
        std::fs::write(&path, b"key").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_owner_only(&path).unwrap());
        assert!(tighten(&path).unwrap());
        assert_eq!(mode(&path), 0o600);
        assert!(!tighten(&path).unwrap());
        assert!(!tighten(&dir.path().join("absent")).unwrap());
    }

    #[test]
    fn only_the_group_and_other_bits_come_off_and_what_is_not_a_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script");
        std::fs::write(&path, b"x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        restrict(&path).unwrap();
        assert_eq!(mode(&path), 0o700, "the owner's bits stay as they were");
        assert_eq!(
            restrict(dir.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "a directory is not a key file"
        );
    }

    #[test]
    fn a_file_another_user_owns_is_left_as_it_is_and_reported() {
        if !rustix::process::geteuid().is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theirs");
        std::fs::write(&path, b"x").unwrap();
        std::os::unix::fs::chown(&path, Some(65_534), None).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            restrict(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(mode(&path), 0o644, "left as it was");
        let kept = keep_private([path.clone()]);
        assert!(kept.tightened.is_empty());
        assert_eq!(kept.refused.len(), 1);
        assert!(kept.weakenings()[0].contains("open to other users"));
    }

    #[test]
    fn a_link_is_neither_followed_nor_called_private() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, b"x").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(!is_owner_only(&link).unwrap());
        assert_eq!(
            restrict(&link).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(mode(&target), 0o644);
    }
}
