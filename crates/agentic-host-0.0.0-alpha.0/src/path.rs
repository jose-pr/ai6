// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Path text by the rules of the system it names, whatever system the host runs on.
//!
//! An environment's paths follow its own operating system ([`Syntax`], [`Rules::for_os`]): a Windows host serving a
//! Linux machine reads `/srv/a` as POSIX, and a Linux host serving Windows reads `C:\work` with drive letters, shares
//! and names compared without case. Everything here is lexical and never touches a disk.
//!
//! - [`Rules::locate`] finds which granted root a path lies under and what is left of it, with `.` and `..` folded;
//!   the other half of confinement, that no link on the way leads out, is the directory handle's.
//! - [`Rules::check_link_target`] says whether a symbolic link's text stays inside the root its directory lies in.
//! - [`Rules::place`] gives the names a path means as the system opens it, for judging it against protected places;
//!   a name the system would open as another one (a stream, a short 8.3 name) cannot be placed.
//! - [`Rules::split`] parts an absolute path into its parent and its last name.
//!
//! # What text cannot tell
//!
//! These rules read the path as written. What the system does with it after that is out of their sight, and a host
//! that must know relies on the directory handle (a `confined` source) or on the system itself:
//!
//! - **Links and junctions** on the way: `a/b` may lead anywhere if `a` is a symbolic link, a Windows junction or a
//!   mount point.
//! - **Other names for one place**: `\\localhost\C$\x` and `\\?\GLOBALROOT\...` reach `C:\x`; a drive made by
//!   `subst` or mapped to a share names a folder under another letter; a hard link is a second name of one file.
//! - **Unicode**: names are compared as their code points, folded with Rust's `to_lowercase` when the system folds
//!   case. macOS stores names decomposed (NFD) and treats them as equal to composed ones (NFC); this does not.
//!   Windows folds case with its own table, which differs from Unicode's at the edges (the Kelvin sign `K` folds to
//!   `k` here and may not there).

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// How the names of a system are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Syntax {
    /// `/` separates names and there is one root.
    Posix,
    /// A drive (`C:`) or a share (`\\server\share`) then names separated by `\` or `/`.
    Windows,
}

impl Syntax {
    /// The syntax of the operating system `os`, spelled as `std::env::consts::OS` spells it.
    #[must_use]
    pub fn of_os(os: &str) -> Self {
        if os.eq_ignore_ascii_case("windows") {
            Self::Windows
        } else {
            Self::Posix
        }
    }

    /// The syntax of the system this program runs on.
    #[must_use]
    pub fn host() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Posix
        }
    }

    /// The word for it, as [`crate::environment::paths`] names it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Posix => crate::environment::paths::POSIX,
            Self::Windows => crate::environment::paths::WINDOWS,
        }
    }

    /// The syntax a word names, when it is a known one.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            crate::environment::paths::POSIX => Some(Self::Posix),
            crate::environment::paths::WINDOWS => Some(Self::Windows),
            _ => None,
        }
    }
}

/// The path rules of one system: its syntax, and whether names that differ only in case are one name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Rules {
    /// How its paths are written.
    pub syntax: Syntax,
    /// Whether its usual file systems compare names without case (Windows and macOS do).
    pub fold_case: bool,
}

impl Rules {
    /// Paths written in `syntax`, whose names compare without case when `fold_case`.
    #[must_use]
    pub const fn new(syntax: Syntax, fold_case: bool) -> Self {
        Self { syntax, fold_case }
    }

    /// The rules of `os`, spelled as `std::env::consts::OS` spells it.
    #[must_use]
    pub fn for_os(os: &str) -> Self {
        let syntax = Syntax::of_os(os);
        Self {
            syntax,
            fold_case: syntax == Syntax::Windows || os.eq_ignore_ascii_case("macos"),
        }
    }

    /// The rules of the system this program runs on.
    #[must_use]
    pub fn host() -> Self {
        Self::for_os(std::env::consts::OS)
    }

    /// Plain POSIX rules: names compare as they are.
    #[must_use]
    pub const fn posix() -> Self {
        Self {
            syntax: Syntax::Posix,
            fold_case: false,
        }
    }
}

/// Why a path cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathError {
    /// The path is empty.
    Empty,
    /// The path holds a NUL.
    Nul,
    /// The path leads out of the roots it may use, or a `..` climbs above its own start.
    Outside,
    /// A form the rules do not accept: a device or a stream, a drive-relative path, a verbatim device path, a name
    /// ending in a dot or a space, a short 8.3 name. The text says which, never quoting the path.
    Form(&'static str),
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the path is empty"),
            Self::Nul => f.write_str("the path holds a NUL"),
            Self::Outside => f.write_str("the path leaves the directories it may use"),
            Self::Form(why) => f.write_str(why),
        }
    }
}

impl core::error::Error for PathError {}

/// A path found to lie under a root.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Located {
    /// The index of the root among those given.
    pub root: usize,
    /// The names that follow the root, plain names only; empty for the root itself.
    pub names: Vec<String>,
}

impl Located {
    /// The names joined with `/`, as a `relative` name of a directory handle takes them; `.` for the root itself.
    #[must_use]
    pub fn relative(&self) -> String {
        if self.names.is_empty() {
            String::from(".")
        } else {
            self.names.join("/")
        }
    }
}

/// The names a path means, from [`Rules::place`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Place {
    /// Its names, in their case as written: on Windows the drive first (`C:`), or a share's server and share as two
    /// names. A caller comparing them on a system that folds case folds them itself.
    pub names: Vec<String>,
    /// Whether it is absolute.
    pub absolute: bool,
}

struct Parsed {
    /// The drive or share, folded; Windows only.
    prefix: Option<String>,
    rooted: bool,
    names: Vec<String>,
}

impl Parsed {
    fn is_absolute(&self) -> bool {
        self.prefix.is_some() || self.rooted
    }
}

fn is_separator(syntax: Syntax, c: char) -> bool {
    c == '/' || (syntax == Syntax::Windows && c == '\\')
}

/// Windows names the system resolves to a device or a data stream instead of a file.
fn check_windows_name(name: &str) -> Result<(), PathError> {
    if name.contains(':') {
        return Err(PathError::Form("a name may not hold a colon"));
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err(PathError::Form("a name may not end in a space or a dot"));
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    // The reserved names Microsoft lists: CON, PRN, AUX, NUL, COM and LPT with a digit 0-9 or a superscript 1-3,
    // and the console's own CONIN$ and CONOUT$, with any extension.
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|digit| {
            let mut chars = digit.chars();
            matches!(
                (chars.next(), chars.next()),
                (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
            )
        });
    if device {
        return Err(PathError::Form("a name may not be a device name"));
    }
    Ok(())
}

/// Whether `name` is in the form of a short (8.3) name, `NAME~1.EXT`.
fn short_name(name: &str) -> bool {
    name.char_indices()
        .any(|(at, c)| c == '~' && name[at + 1..].starts_with(|next: char| next.is_ascii_digit()))
}

impl Rules {
    fn fold(&self, name: &str) -> String {
        if self.fold_case {
            name.to_lowercase()
        } else {
            name.to_string()
        }
    }

    /// The prefix of a Windows path and what follows it.
    fn windows_prefix<'a>(&self, text: &'a str) -> Result<(Option<String>, &'a str), PathError> {
        let sep = |c: char| is_separator(Syntax::Windows, c);
        let mut rest = text;
        let mut verbatim = false;
        for lead in [r"\\?\", "//?/"] {
            if let Some(after) = rest.strip_prefix(lead) {
                rest = after;
                verbatim = true;
                break;
            }
        }
        if !verbatim && (text.starts_with(r"\\.\") || text.starts_with("//./")) {
            return Err(PathError::Form("a device path is not accepted"));
        }
        if verbatim
            && let Some(share) = rest
                .strip_prefix("UNC")
                .filter(|after| after.starts_with(sep))
        {
            return self.share(&share[1..]);
        }
        if !verbatim && rest.starts_with(sep) && rest[1..].starts_with(sep) {
            return self.share(&rest[2..]);
        }
        if let [drive, b':', ..] = rest.as_bytes()
            && drive.is_ascii_alphabetic()
        {
            let key = alloc::format!("{}:", char::from(*drive).to_ascii_lowercase());
            return Ok((Some(key), &rest[2..]));
        }
        if verbatim {
            return Err(PathError::Form("this form of path is not accepted"));
        }
        Ok((None, rest))
    }

    fn share<'a>(&self, rest: &'a str) -> Result<(Option<String>, &'a str), PathError> {
        let sep = |c: char| is_separator(Syntax::Windows, c);
        let mut parts = rest.splitn(3, sep);
        let server = parts.next().unwrap_or_default();
        let share = parts.next().unwrap_or_default();
        if server.is_empty() || share.is_empty() {
            return Err(PathError::Form("a share path names no server or no share"));
        }
        let after = &rest[server.len() + 1 + share.len()..];
        Ok((
            Some(alloc::format!(
                "\\\\{}\\{}",
                self.fold(server),
                self.fold(share)
            )),
            after,
        ))
    }

    fn parse(&self, text: &str, names_checked: bool) -> Result<Parsed, PathError> {
        let (prefix, rest) = match self.syntax {
            Syntax::Posix => (None, text),
            Syntax::Windows => self.windows_prefix(text)?,
        };
        let mut parsed = Parsed {
            prefix,
            rooted: rest.starts_with(|c| is_separator(self.syntax, c)),
            names: Vec::new(),
        };
        // A share's root is its share: every name after it is below the root.
        if parsed
            .prefix
            .as_deref()
            .is_some_and(|key| key.starts_with("\\\\"))
        {
            parsed.rooted = true;
        }
        for part in rest.split(|c| is_separator(self.syntax, c)) {
            match part {
                "" | "." => {}
                ".." => {
                    if parsed.names.pop().is_none() {
                        return Err(PathError::Outside);
                    }
                }
                name => {
                    if names_checked && self.syntax == Syntax::Windows {
                        check_windows_name(name)?;
                    }
                    parsed.names.push(name.to_string());
                }
            }
        }
        Ok(parsed)
    }

    /// Finds the root `text` lies under and what is left of it.
    ///
    /// An absolute path must lie under a root; the longest matching root wins. A relative path is taken from the
    /// first root; with no roots every path is outside. `..` is folded lexically and refused when it would climb above
    /// the path's own start; a link on the way is not seen (the module's "What text cannot tell"). With
    /// [`fold_case`](Self::fold_case), roots and names compare without case.
    ///
    /// # Errors
    ///
    /// [`PathError::Empty`], [`PathError::Nul`], [`PathError::Form`] (a Windows device, stream, drive-relative or
    /// verbatim device form), [`PathError::Outside`] for a path that leaves every root.
    pub fn locate<R: AsRef<str>>(&self, roots: &[R], text: &str) -> Result<Located, PathError> {
        if text.is_empty() {
            return Err(PathError::Empty);
        }
        if text.contains('\0') {
            return Err(PathError::Nul);
        }
        let parsed = self.parse(text, true)?;
        if roots.is_empty() {
            return Err(PathError::Outside);
        }
        if !parsed.is_absolute() {
            return Ok(Located {
                root: 0,
                names: parsed.names,
            });
        }
        if parsed.prefix.is_some() && !parsed.rooted {
            return Err(PathError::Form("a drive-relative path is not accepted"));
        }
        let mut best: Option<(usize, usize)> = None;
        for (index, root) in roots.iter().enumerate() {
            let Ok(root) = self.parse(root.as_ref(), false) else {
                continue;
            };
            let under = root.is_absolute()
                && root.prefix == parsed.prefix
                && root.rooted == parsed.rooted
                && root.names.len() <= parsed.names.len()
                && root
                    .names
                    .iter()
                    .zip(&parsed.names)
                    .all(|(a, b)| self.fold(a) == self.fold(b));
            if under && best.is_none_or(|(_, longest)| root.names.len() > longest) {
                best = Some((index, root.names.len()));
            }
        }
        let (root, skip) = best.ok_or(PathError::Outside)?;
        Ok(Located {
            root,
            names: parsed.names[skip..].to_vec(),
        })
    }

    /// Checks that a symbolic link's text stays inside the root the link's directory lies in, read lexically: not
    /// absolute, `..` only as a leading run of at most `depth` (how many names lie between the root and the directory
    /// that holds the link), and never `..` after a name, because the system resolves `l/..` after following `l`,
    /// which may itself be a link. Links the target passes through are invisible to this check, so on a source that
    /// is not `confined` a host refuses what this refuses and still relies on the system for the rest.
    ///
    /// # Errors
    ///
    /// [`PathError::Empty`], [`PathError::Nul`], [`PathError::Outside`], and on Windows [`PathError::Form`] for a
    /// name the system opens as a device or a stream.
    pub fn check_link_target(&self, target: &str, depth: usize) -> Result<(), PathError> {
        if target.is_empty() {
            return Err(PathError::Empty);
        }
        if target.contains('\0') {
            return Err(PathError::Nul);
        }
        if target.starts_with(|c| is_separator(self.syntax, c)) {
            return Err(PathError::Outside);
        }
        if self.syntax == Syntax::Windows
            && let [drive, b':', ..] = target.as_bytes()
            && drive.is_ascii_alphabetic()
        {
            return Err(PathError::Outside);
        }
        let mut climbs = 0_usize;
        let mut named = false;
        for part in target.split(|c| is_separator(self.syntax, c)) {
            match part {
                "" | "." => {}
                ".." if named => return Err(PathError::Outside),
                ".." => {
                    climbs += 1;
                    if climbs > depth {
                        return Err(PathError::Outside);
                    }
                }
                name => {
                    if self.syntax == Syntax::Windows {
                        check_windows_name(name)?;
                    }
                    named = true;
                }
            }
        }
        Ok(())
    }

    /// The parent and the last name of the absolute path `path`, in this syntax: `/a/b` is `/a` and `b`, `/a` is `/`
    /// and `a`, `C:\a` is `C:\` and `a`, `\\server\share\a` is `\\server\share\` and `a`. `None` for a relative
    /// path, a root, a last name of `.` or `..`, or a form this syntax refuses. The text is kept as written.
    #[must_use]
    pub fn split(&self, path: &str) -> Option<(String, String)> {
        let sep = |c: char| is_separator(self.syntax, c);
        if path.contains('\0') {
            return None;
        }
        // How much of the text is the root: `/`, `C:\`, or `\\server\share\`.
        let root_len = match self.syntax {
            Syntax::Posix => usize::from(path.starts_with('/')),
            Syntax::Windows => {
                let (prefix, rest) = Self::new(Syntax::Windows, false)
                    .windows_prefix(path)
                    .ok()?;
                let prefix_len = path.len() - rest.len();
                let share = prefix.as_deref().is_some_and(|key| key.starts_with(r"\\"));
                if rest.starts_with(sep) {
                    prefix_len + 1
                } else if share && rest.is_empty() {
                    prefix_len
                } else {
                    0
                }
            }
        };
        if root_len == 0 {
            return None;
        }
        let trimmed = path.trim_end_matches(sep);
        let at = trimmed.rfind(sep)?;
        // The last separator must be the root's own or after it: otherwise the path is the root.
        if at + 1 < root_len {
            return None;
        }
        let name = &trimmed[at + 1..];
        if name.is_empty() || name == "." || name == ".." {
            return None;
        }
        let parent = trimmed[..at].trim_end_matches(sep);
        let parent = if parent.len() < root_len {
            &path[..root_len]
        } else {
            parent
        };
        Some((parent.to_string(), name.to_string()))
    }

    /// The names `path` means as the system opens it, and whether it is absolute: for judging it against places a
    /// person protects. Windows drops trailing dots and spaces from a name, so `package.json.` is `package.json`.
    /// Names keep their case as written; a caller on a system that folds case folds them before it compares.
    ///
    /// # Errors
    ///
    /// [`PathError::Empty`] for an empty path, [`PathError::Outside`] for a `..` part (a judged path is never folded: the folder it climbs from may be a
    /// link), and on Windows [`PathError::Form`] for a stream or device (a `:` past the drive), a name that is only
    /// dots and spaces, a short 8.3 name, or a path relative to a drive's own folder.
    pub fn place(&self, path: &str) -> Result<Place, PathError> {
        if path.is_empty() {
            return Err(PathError::Empty);
        }
        if path.contains('\0') {
            return Err(PathError::Nul);
        }
        if self.syntax == Syntax::Posix {
            let mut names = Vec::new();
            for part in path.split('/') {
                match part {
                    "" | "." => {}
                    ".." => return Err(PathError::Outside),
                    name => names.push(name.to_string()),
                }
            }
            return Ok(Place {
                names,
                absolute: path.starts_with('/'),
            });
        }
        // The prefix as written, not folded: a caller folds what it compares.
        let (prefix, rest) = Self::new(Syntax::Windows, false).windows_prefix(path)?;
        let mut names = Vec::new();
        let absolute;
        match prefix {
            Some(key) if key.starts_with("\\\\") => {
                absolute = true;
                names.extend(
                    key.trim_start_matches('\\')
                        .split('\\')
                        .map(ToString::to_string),
                );
            }
            Some(drive) => {
                if !rest.starts_with(|c| is_separator(Syntax::Windows, c)) {
                    return Err(PathError::Form(
                        "a path relative to a drive's own folder cannot be placed",
                    ));
                }
                absolute = true;
                names.push(drive.to_ascii_uppercase());
            }
            None => absolute = rest.starts_with(|c| is_separator(Syntax::Windows, c)),
        }
        for part in rest.split(|c| is_separator(Syntax::Windows, c)) {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                return Err(PathError::Outside);
            }
            if part.contains(':') {
                return Err(PathError::Form(
                    "a stream or a device cannot be placed: Windows opens another name than the one written",
                ));
            }
            let name = part.trim_end_matches(['.', ' ']);
            if name.is_empty() {
                return Err(PathError::Form(
                    "a name of only dots and spaces cannot be placed",
                ));
            }
            if short_name(name) {
                return Err(PathError::Form(
                    "a short 8.3 name cannot be placed: it cannot be told from the long name it stands for",
                ));
            }
            names.push(name.to_string());
        }
        Ok(Place { names, absolute })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSIX: Rules = Rules::posix();
    const WINDOWS: Rules = Rules {
        syntax: Syntax::Windows,
        fold_case: true,
    };

    fn names(located: &Located) -> String {
        located.relative()
    }

    #[test]
    fn a_posix_path_lies_under_its_longest_root() {
        let roots = ["/srv", "/srv/work"];
        let found = POSIX.locate(&roots, "/srv/work/a/./b/../c").unwrap();
        assert_eq!(found.root, 1);
        assert_eq!(names(&found), "a/c");
        assert_eq!(names(&POSIX.locate(&roots, "/srv").unwrap()), ".");
        assert_eq!(POSIX.locate(&roots, "/etc/passwd"), Err(PathError::Outside));
        assert_eq!(POSIX.locate(&roots, "/srv/../etc"), Err(PathError::Outside));
        assert_eq!(POSIX.locate(&roots, "a/../../b"), Err(PathError::Outside));
        assert_eq!(POSIX.locate(&roots, "rel/x").unwrap().root, 0);
        assert_eq!(POSIX.locate(&roots, ""), Err(PathError::Empty));
        assert_eq!(POSIX.locate(&roots, "/srv/a\0"), Err(PathError::Nul));
        // POSIX names compare as they are, and a backslash is part of a name.
        assert_eq!(POSIX.locate(&roots, "/SRV/x"), Err(PathError::Outside));
        assert_eq!(names(&POSIX.locate(&roots, "/srv/a\\b").unwrap()), "a\\b");
    }

    #[test]
    fn a_windows_path_is_read_on_any_host() {
        let roots = [r"C:\Work", r"\\Server\Share\Team"];
        let found = WINDOWS.locate(&roots, "c:/work/Src\\lib.rs").unwrap();
        assert_eq!((found.root, names(&found)), (0, "Src/lib.rs".into()));
        let shared = WINDOWS.locate(&roots, r"\\server\SHARE\team\a").unwrap();
        assert_eq!((shared.root, names(&shared)), (1, "a".into()));
        let verbatim = WINDOWS.locate(&roots, r"\\?\C:\Work\x").unwrap();
        assert_eq!(names(&verbatim), "x");
        let unc = WINDOWS
            .locate(&roots, r"\\?\UNC\server\share\team\y")
            .unwrap();
        assert_eq!((unc.root, names(&unc)), (1, "y".into()));
        assert_eq!(WINDOWS.locate(&roots, r"D:\Work"), Err(PathError::Outside));
        assert!(matches!(
            WINDOWS.locate(&roots, "C:Work"),
            Err(PathError::Form(_))
        ));
        assert!(matches!(
            WINDOWS.locate(&roots, r"\\.\PhysicalDrive0"),
            Err(PathError::Form(_))
        ));
        for bad in [
            r"C:\Work\a:stream",
            r"C:\Work\CON",
            r"C:\Work\com1.txt",
            r"C:\Work\x.",
            r"C:\Work\x ",
        ] {
            assert!(
                matches!(WINDOWS.locate(&roots, bad), Err(PathError::Form(_))),
                "{bad}"
            );
        }
        assert!(WINDOWS.locate(&roots, r"C:\Work\COM10").is_ok());
    }

    #[test]
    fn a_link_target_stays_below_its_directory() {
        assert!(POSIX.check_link_target("a/b", 0).is_ok());
        assert!(POSIX.check_link_target("../x", 1).is_ok());
        assert_eq!(POSIX.check_link_target("../x", 0), Err(PathError::Outside));
        assert_eq!(POSIX.check_link_target("/etc", 3), Err(PathError::Outside));
        assert_eq!(
            POSIX.check_link_target("a/../../x", 0),
            Err(PathError::Outside)
        );
        assert_eq!(
            WINDOWS.check_link_target(r"C:\x", 3),
            Err(PathError::Outside)
        );
        assert_eq!(WINDOWS.check_link_target(r"\x", 3), Err(PathError::Outside));
        assert!(WINDOWS.check_link_target(r"..\x", 1).is_ok());
        assert!(matches!(
            WINDOWS.check_link_target(r"x\a:b", 1),
            Err(PathError::Form(_))
        ));
        assert_eq!(POSIX.check_link_target("", 1), Err(PathError::Empty));
    }

    #[test]
    fn a_place_is_what_the_system_opens() {
        let posix = POSIX.place("/home/me/./.ssh/").unwrap();
        assert_eq!(
            (posix.names, posix.absolute),
            (vec!["home".into(), "me".into(), ".ssh".into()], true)
        );
        assert_eq!(POSIX.place("a/../b"), Err(PathError::Outside));
        let drive = WINDOWS.place(r"c:\Users\Me\package.json.").unwrap();
        assert_eq!(drive.names, vec!["C:", "Users", "Me", "package.json"]);
        let share = WINDOWS.place(r"\\host\share\dir").unwrap();
        assert_eq!(
            (share.names, share.absolute),
            (vec!["host".into(), "share".into(), "dir".into()], true)
        );
        for bad in [
            r"C:\x\a:b",
            r"C:\PROGRA~1\x",
            r"C:\x\..\y",
            r"C:\x\ . ",
            "C:rel",
        ] {
            assert!(WINDOWS.place(bad).is_err(), "{bad}");
        }
        assert!(!WINDOWS.place(r"rel\x").unwrap().absolute);
    }

    #[test]
    fn a_climb_after_a_name_is_refused_since_the_name_may_be_a_link() {
        // `l/..` is resolved after following `l`: with `l -> .` at the root, `m -> l/../x` would leave it.
        assert_eq!(
            POSIX.check_link_target("l/../x", 0),
            Err(PathError::Outside)
        );
        assert_eq!(
            POSIX.check_link_target("l/../x", 5),
            Err(PathError::Outside)
        );
        assert_eq!(POSIX.check_link_target("./a/./b", 0), Ok(()));
        // A leading run of `..` is allowed up to the depth of the link's directory.
        assert_eq!(POSIX.check_link_target("../x", 1), Ok(()));
        assert_eq!(POSIX.check_link_target("./../x", 1), Ok(()));
        assert_eq!(
            POSIX.check_link_target("../../x", 1),
            Err(PathError::Outside)
        );
        assert_eq!(POSIX.check_link_target("../../x", 2), Ok(()));
        assert_eq!(
            WINDOWS.check_link_target(r"l\..\x", 3),
            Err(PathError::Outside)
        );
        assert_eq!(WINDOWS.check_link_target(r"..\x", 1), Ok(()));
    }

    #[test]
    fn every_reserved_windows_name_is_refused() {
        let roots = [r"C:\Work"];
        for name in [
            "CON",
            "conin$",
            "CONOUT$.txt",
            "COM0",
            "LPT0",
            "COM\u{b9}",
            "lpt\u{b2}.log",
            "COM\u{b3}",
            "AUX.c",
            "nul",
        ] {
            let path = alloc::format!(r"C:\Work\{name}");
            assert!(
                matches!(WINDOWS.locate(&roots, &path), Err(PathError::Form(_))),
                "{name}"
            );
        }
        for name in ["COM10", "CONSOLE", "LPT", "COM\u{b4}", "conin"] {
            let path = alloc::format!(r"C:\Work\{name}");
            assert!(WINDOWS.locate(&roots, &path).is_ok(), "{name}");
        }
    }

    #[test]
    fn no_root_means_nothing_is_located() {
        let none: [&str; 0] = [];
        assert_eq!(POSIX.locate(&none, "a"), Err(PathError::Outside));
        assert_eq!(POSIX.locate(&none, "/a"), Err(PathError::Outside));
    }

    #[test]
    fn a_place_keeps_its_case_and_an_empty_path_is_none() {
        assert_eq!(WINDOWS.place(""), Err(PathError::Empty));
        assert_eq!(POSIX.place(""), Err(PathError::Empty));
        let share = WINDOWS.place(r"\\Host\Share\Dir").unwrap();
        assert_eq!(share.names, vec!["Host", "Share", "Dir"]);
        assert_eq!(
            WINDOWS.place(r"c:\Users").unwrap().names,
            vec!["C:", "Users"]
        );
    }

    #[test]
    fn a_path_splits_into_its_parent_and_its_name() {
        let split = |rules: Rules, path: &str| rules.split(path);
        assert_eq!(split(POSIX, "/a/b"), Some(("/a".into(), "b".into())));
        assert_eq!(split(POSIX, "/a/b/"), Some(("/a".into(), "b".into())));
        assert_eq!(split(POSIX, "/a"), Some(("/".into(), "a".into())));
        for none in ["/", "a/b", "", "/a/..", "/a/."] {
            assert_eq!(split(POSIX, none), None, "{none:?}");
        }
        assert_eq!(
            split(WINDOWS, r"C:\a\b"),
            Some((r"C:\a".into(), "b".into()))
        );
        assert_eq!(split(WINDOWS, r"C:\a"), Some((r"C:\".into(), "a".into())));
        assert_eq!(split(WINDOWS, "C:/a"), Some(("C:/".into(), "a".into())));
        assert_eq!(
            split(WINDOWS, r"\\srv\sh\a"),
            Some((r"\\srv\sh\".into(), "a".into()))
        );
        assert_eq!(
            split(WINDOWS, r"\\?\C:\a"),
            Some((r"\\?\C:\".into(), "a".into()))
        );
        for none in [r"C:\", "C:a", r"\\srv\sh", r"\\srv\sh\", r"rel\x"] {
            assert_eq!(split(WINDOWS, none), None, "{none:?}");
        }
    }

    #[test]
    fn rules_follow_the_system() {
        assert_eq!(Rules::for_os("windows"), WINDOWS);
        assert_eq!(Rules::for_os("linux"), POSIX);
        assert!(Rules::for_os("macos").fold_case);
        assert_eq!(
            Syntax::from_word(Syntax::Windows.word()),
            Some(Syntax::Windows)
        );
        assert_eq!(Syntax::from_word("vms"), None);
    }
}
