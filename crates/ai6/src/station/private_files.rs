// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The private files a Station keeps, made owner-only again when something else opened them.
//!
//! A Station writes its identity (certificate and private key), the successor it rotates to, the
//! key of its link to the gateway, the token of its `/internal` API and its sealing keys with no
//! access but its owner's. A file made by an earlier release, copied back from a backup or moved
//! with its directory's access list can be open to more. The Station owns these files, so at
//! start it takes that access off,
//! once, and says which files it did it to.

use std::path::{Path, PathBuf};

use crate::directorates::q::sealing::{SEALING_KEY_FILE, SIGNING_KEY_FILE};
use crate::private_file;
use crate::station::identity::{IDENTITY_FILE, NEXT_IDENTITY_FILE, SWITCH_IDENTITY_FILE};
use crate::station::server::API_TOKEN_FILE;

/// The file, in the state directory, that holds the key of the Station's link to the gateway.
pub const LINK_IDENTITY_FILE: &str = "gateway-link-identity";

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

    /// The files left open to others, as a Station reports a weakening at check-in.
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

/// The private files of a Station whose identity is kept in `identity_dir` and whose state is in
/// `state_dir`.
#[must_use]
pub fn files(state_dir: &Path, identity_dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = [
        IDENTITY_FILE,
        NEXT_IDENTITY_FILE,
        SWITCH_IDENTITY_FILE,
        SEALING_KEY_FILE,
        SIGNING_KEY_FILE,
    ]
    .iter()
    .map(|name| identity_dir.join(name))
    .collect();
    files.push(state_dir.join(LINK_IDENTITY_FILE));
    files.push(state_dir.join(API_TOKEN_FILE));
    files
}

/// Takes every access but the owner's off each private file of the Station that has more, and
/// answers which. A file that is not there is not an error; one that cannot be restricted is kept
/// out of [`Kept::tightened`] and named in [`Kept::refused`], and the Station goes on.
#[must_use]
pub fn keep_private(state_dir: &Path, identity_dir: &Path) -> Kept {
    let mut kept = Kept::default();
    for path in files(state_dir, identity_dir) {
        match private_file::tighten(&path) {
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
    use crate::directorates::q::sealing::SealingKey;
    use crate::station::identity::open_identity;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn open_up(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn files_open_to_others_are_made_private_once_and_named() {
        let dir = tempfile::tempdir().unwrap();
        open_identity(dir.path()).unwrap();
        SealingKey::open_or_create(&dir.path().join(SEALING_KEY_FILE)).unwrap();
        let link = dir.path().join(LINK_IDENTITY_FILE);
        std::fs::write(&link, b"key").unwrap();
        let identity = dir.path().join(IDENTITY_FILE);
        let sealing = dir.path().join(SEALING_KEY_FILE);
        open_up(&identity, 0o644);
        open_up(&sealing, 0o640);
        open_up(&link, 0o664);

        let kept = keep_private(dir.path(), dir.path());
        assert_eq!(
            kept.tightened,
            [identity.clone(), sealing.clone(), link.clone()]
        );
        assert!(kept.refused.is_empty());
        for path in [&identity, &sealing, &link] {
            assert_eq!(mode(path), 0o600, "{}", path.display());
        }
        let report = kept.report().unwrap();
        for name in [IDENTITY_FILE, SEALING_KEY_FILE, LINK_IDENTITY_FILE] {
            assert!(report.contains(name), "{report}");
        }

        let again = keep_private(dir.path(), dir.path());
        assert_eq!(
            again,
            Kept::default(),
            "nothing is said when nothing changed"
        );
        assert_eq!(again.report(), None);
    }

    #[test]
    fn an_api_token_open_to_others_is_tightened_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let token = dir.path().join(API_TOKEN_FILE);
        std::fs::write(&token, b"secret").unwrap();
        open_up(&token, 0o644);
        let kept = keep_private(dir.path(), dir.path());
        assert_eq!(kept.tightened, std::slice::from_ref(&token));
        assert_eq!(mode(&token), 0o600);
        assert_eq!(std::fs::read(&token).unwrap(), b"secret");
    }

    #[test]
    fn files_that_are_already_private_or_missing_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        open_identity(dir.path()).unwrap();
        let before = std::fs::metadata(dir.path().join(IDENTITY_FILE))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(keep_private(dir.path(), dir.path()), Kept::default());
        let after = std::fs::metadata(dir.path().join(IDENTITY_FILE))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after);
        assert_eq!(
            keep_private(&dir.path().join("absent"), &dir.path().join("absent")),
            Kept::default()
        );
    }

    #[test]
    fn a_file_that_cannot_be_made_private_is_a_weakening_and_the_rest_still_are() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::write(&elsewhere, b"key").unwrap();
        open_up(&elsewhere, 0o644);
        // A link in the identity's place is neither followed nor trusted.
        std::os::unix::fs::symlink(&elsewhere, dir.path().join(IDENTITY_FILE)).unwrap();
        let link = dir.path().join(LINK_IDENTITY_FILE);
        std::fs::write(&link, b"key").unwrap();
        open_up(&link, 0o644);

        let kept = keep_private(dir.path(), dir.path());
        assert_eq!(kept.tightened, std::slice::from_ref(&link));
        assert_eq!(mode(&link), 0o600);
        assert_eq!(
            mode(&elsewhere),
            0o644,
            "what the link points at is not touched"
        );
        let weakenings = kept.weakenings();
        assert_eq!(weakenings.len(), 1, "{weakenings:?}");
        assert!(weakenings[0].contains(IDENTITY_FILE), "{weakenings:?}");
        assert!(
            weakenings[0].contains("open to other users"),
            "{weakenings:?}"
        );
    }

    #[test]
    fn the_identity_directory_and_the_state_directory_may_differ() {
        let dir = tempfile::tempdir().unwrap();
        let (state, identity) = (dir.path().join("state"), dir.path().join("identity"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&identity).unwrap();
        open_identity(&identity).unwrap();
        let link = state.join(LINK_IDENTITY_FILE);
        std::fs::write(&link, b"key").unwrap();
        open_up(&link, 0o644);
        open_up(&identity.join(IDENTITY_FILE), 0o644);
        let kept = keep_private(&state, &identity);
        assert_eq!(kept.tightened.len(), 2, "{kept:?}");
        assert_eq!(mode(&link), 0o600);
        assert_eq!(mode(&identity.join(IDENTITY_FILE)), 0o600);
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::station::identity::open_identity;

    #[test]
    fn the_identity_is_made_private_and_a_file_open_to_others_is_tightened_once() {
        let dir = tempfile::tempdir().unwrap();
        open_identity(dir.path()).unwrap();
        let identity = dir.path().join(IDENTITY_FILE);
        assert!(private_file::is_owner_only(&identity).unwrap());

        let link = dir.path().join(LINK_IDENTITY_FILE);
        std::fs::write(&link, b"key").unwrap();
        assert!(!private_file::is_owner_only(&link).unwrap());
        let kept = keep_private(dir.path(), dir.path());
        assert_eq!(kept.tightened, std::slice::from_ref(&link));
        assert!(kept.refused.is_empty(), "{kept:?}");
        assert!(private_file::is_owner_only(&link).unwrap());
        assert_eq!(keep_private(dir.path(), dir.path()), Kept::default());
    }

    #[test]
    fn the_api_token_is_made_private_and_one_open_to_others_is_tightened() {
        let dir = tempfile::tempdir().unwrap();
        let token = dir.path().join(API_TOKEN_FILE);
        crate::station::runner::ensure_token_at(&token).unwrap();
        assert!(private_file::is_owner_only(&token).unwrap());
        crate::station::runner::rotate_token_at(&token).unwrap();
        assert!(private_file::is_owner_only(&token).unwrap());

        std::fs::remove_file(&token).unwrap();
        std::fs::write(&token, b"secret").unwrap();
        assert!(!private_file::is_owner_only(&token).unwrap());
        let kept = keep_private(dir.path(), dir.path());
        assert_eq!(kept.tightened, std::slice::from_ref(&token));
        assert!(private_file::is_owner_only(&token).unwrap());
    }
}
