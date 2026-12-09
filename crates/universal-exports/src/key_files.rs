//! The private key files the gateway keeps, made owner-only again when something else opened them.
//!
//! The gateway writes each of these with no access but its owner's. A file made by an earlier
//! release, copied back from a backup or moved with its directory's access list can be open to
//! more, so at start the gateway takes that access off, once, and says which files it did it to,
//! as a Station does for its own (`ai6::station::private_files`). A file that cannot be restricted
//! is a weakening the gateway reports while it keeps running.

use std::path::PathBuf;

use ai6::private_file::{self, Kept};

use crate::moneypenny::pages::KEY_FILE as PAGES_KEY_FILE;

/// Where the gateway keeps its private key files.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeyFiles {
    /// The key the gateway proves itself with to relays of people's own agents.
    pub agent_link: PathBuf,
    /// Liaison's link key.
    pub liaison: PathBuf,
    /// The key of the gateway's links with browsers and Stations.
    pub browser_link: PathBuf,
    /// The pages directory, whose `.key` signs page cookies and view tokens.
    pub pages_dir: PathBuf,
}

impl KeyFiles {
    /// The files kept at these places.
    #[must_use]
    pub fn new(
        agent_link: impl Into<PathBuf>,
        liaison: impl Into<PathBuf>,
        browser_link: impl Into<PathBuf>,
        pages_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            agent_link: agent_link.into(),
            liaison: liaison.into(),
            browser_link: browser_link.into(),
            pages_dir: pages_dir.into(),
        }
    }

    /// Every file, whether it exists yet or not.
    #[must_use]
    pub fn paths(&self) -> Vec<PathBuf> {
        vec![
            self.agent_link.clone(),
            self.liaison.clone(),
            self.browser_link.clone(),
            self.pages_dir.join(PAGES_KEY_FILE),
        ]
    }

    /// Takes every access but the owner's off each file that has more and answers which. A file
    /// that is not there is not an error; one that cannot be restricted is named in
    /// [`Kept::refused`], and the gateway goes on.
    #[must_use]
    pub fn keep_private(&self) -> Kept {
        private_file::keep_private(self.paths())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn open_up(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn files(root: &Path) -> KeyFiles {
        KeyFiles::new(
            root.join("agent-link-identity"),
            root.join("identity"),
            root.join("browser-link-identity"),
            root.join("pages"),
        )
    }

    #[test]
    fn key_files_open_to_others_are_made_private_once_and_named() {
        let root = tempfile::tempdir().unwrap();
        let files = files(root.path());
        std::fs::create_dir_all(&files.pages_dir).unwrap();
        let all = files.paths();
        for path in &all {
            std::fs::write(path, b"key").unwrap();
            open_up(path, 0o644);
        }
        let kept = files.keep_private();
        assert_eq!(kept.tightened, all);
        assert!(kept.refused.is_empty(), "{kept:?}");
        for path in &all {
            assert_eq!(mode(path), 0o600, "{}", path.display());
            assert_eq!(std::fs::read(path).unwrap(), b"key");
        }
        let report = kept.report().unwrap();
        for path in &all {
            assert!(report.contains(&path.display().to_string()), "{report}");
        }
        assert!(report.starts_with("made these private files readable by their owner alone: "));
        assert_eq!(
            files.keep_private(),
            Kept::default(),
            "nothing is said when nothing changed"
        );
    }

    #[test]
    fn files_that_are_missing_are_left_alone() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(files(root.path()).keep_private(), Kept::default());
    }

    #[test]
    fn a_key_that_cannot_be_made_private_is_a_weakening_and_the_rest_still_are() {
        let root = tempfile::tempdir().unwrap();
        let files = files(root.path());
        std::fs::create_dir_all(&files.pages_dir).unwrap();
        let elsewhere = root.path().join("elsewhere");
        std::fs::write(&elsewhere, b"key").unwrap();
        open_up(&elsewhere, 0o644);
        // A link in the key's place is neither followed nor trusted.
        std::os::unix::fs::symlink(&elsewhere, &files.agent_link).unwrap();
        let pages_key = files.pages_dir.join(PAGES_KEY_FILE);
        std::fs::write(&pages_key, b"key").unwrap();
        open_up(&pages_key, 0o644);

        let kept = files.keep_private();
        assert_eq!(kept.tightened, std::slice::from_ref(&pages_key));
        assert_eq!(mode(&pages_key), 0o600);
        assert_eq!(
            mode(&elsewhere),
            0o644,
            "what the link names is not touched"
        );
        let weakenings = kept.weakenings();
        assert_eq!(weakenings.len(), 1, "{weakenings:?}");
        assert!(
            weakenings[0].contains("agent-link-identity"),
            "{weakenings:?}"
        );
        assert!(
            weakenings[0].contains("open to other users"),
            "{weakenings:?}"
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn a_key_file_with_its_directorys_access_is_made_owner_only_once() {
        let root = tempfile::tempdir().unwrap();
        let files = KeyFiles::new(
            root.path().join("agent-link-identity"),
            root.path().join("identity"),
            root.path().join("browser-link-identity"),
            root.path().join("pages"),
        );
        std::fs::create_dir_all(&files.pages_dir).unwrap();
        // A file made the usual way takes its directory's access list.
        std::fs::write(&files.browser_link, b"key").unwrap();
        assert!(!private_file::is_owner_only(&files.browser_link).unwrap());

        let kept = files.keep_private();
        assert_eq!(kept.tightened, std::slice::from_ref(&files.browser_link));
        assert!(kept.refused.is_empty(), "{kept:?}");
        assert!(private_file::is_owner_only(&files.browser_link).unwrap());
        assert_eq!(std::fs::read(&files.browser_link).unwrap(), b"key");
        assert_eq!(files.keep_private(), Kept::default());
    }
}
