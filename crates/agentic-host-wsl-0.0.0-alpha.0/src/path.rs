// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A path in a distribution and the name Windows gives it, `\\wsl.localhost\DISTRIBUTION\...`. Text only: nothing
//! here touches a disk or `wsl.exe`.

/// The Windows name of the POSIX path `posix` in `distribution`, or `None` for a path that is not absolute, holds a
/// NUL, a backslash (a legal name character in the distribution that the Windows name could not carry) or a `..`.
#[must_use]
pub fn unc(distribution: &str, posix: &str) -> Option<String> {
    if distribution.is_empty()
        || distribution.contains(['\\', '/', '\0'])
        || !posix.starts_with('/')
        || posix.contains(['\\', '\0'])
        || posix.split('/').any(|name| name == "..")
    {
        return None;
    }
    let mut name = format!("\\\\wsl.localhost\\{distribution}");
    for part in posix
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        name.push('\\');
        name.push_str(part);
    }
    Some(name)
}

/// The distribution and POSIX path a `\\wsl.localhost\` (or the older `\\wsl$\`) name stands for; `None` for any
/// other name.
#[must_use]
pub fn posix_of(unc: &str) -> Option<(String, String)> {
    let rest = ["\\\\wsl.localhost\\", "\\\\wsl$\\"]
        .iter()
        .find_map(|prefix| {
            unc.get(..prefix.len())
                .filter(|head| head.eq_ignore_ascii_case(prefix))
                .map(|_| &unc[prefix.len()..])
        })?;
    let mut parts = rest.split('\\');
    let distribution = parts.next().filter(|name| !name.is_empty())?;
    let mut posix = String::new();
    for part in parts.filter(|part| !part.is_empty()) {
        if part == ".." || part.contains(['/', '\0']) {
            return None;
        }
        posix.push('/');
        posix.push_str(part);
    }
    if posix.is_empty() {
        posix.push('/');
    }
    Some((distribution.to_owned(), posix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_posix_path_has_a_windows_name_and_back() {
        let name = unc("FedoraLinux-44", "/home/me/a b/c.txt").unwrap();
        assert_eq!(
            name,
            "\\\\wsl.localhost\\FedoraLinux-44\\home\\me\\a b\\c.txt"
        );
        assert_eq!(
            posix_of(&name),
            Some(("FedoraLinux-44".to_owned(), "/home/me/a b/c.txt".to_owned()))
        );
        assert_eq!(unc("D", "/").unwrap(), "\\\\wsl.localhost\\D");
        assert_eq!(
            posix_of("\\\\wsl.localhost\\D"),
            Some(("D".to_owned(), "/".to_owned()))
        );
        assert_eq!(
            posix_of("\\\\WSL$\\D\\tmp"),
            Some(("D".to_owned(), "/tmp".to_owned()))
        );
    }

    #[test]
    fn a_path_that_cannot_be_named_is_refused() {
        for bad in ["relative/x", "/a/../b", "/back\\slash", "/nul\0"] {
            assert_eq!(unc("D", bad), None, "{bad:?}");
        }
        assert_eq!(unc("", "/x"), None);
        assert_eq!(unc("a/b", "/x"), None);
        for bad in [
            "C:\\x",
            "\\\\server\\share",
            "\\\\wsl.localhost\\",
            "\\\\wsl.localhost\\D\\..\\x",
        ] {
            assert_eq!(posix_of(bad), None, "{bad:?}");
        }
    }
}
