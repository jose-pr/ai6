// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The gateway's link keys, kept in files only this user can open.

use std::path::Path;

use cabuya::auth::{Identity, Method};

/// The link key at `path`, a new one of `method` written there when there is none, with no access
/// but this user's: the library's own write leaves a file on Windows with its directory's access
/// list. The directory is made when it is missing. A key of another method is refused, never
/// replaced.
///
/// # Errors
///
/// As [`Identity::open_or_create`].
pub(crate) fn open_link_key(path: &Path, method: Method) -> Result<Identity, cabuya::Error> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            cabuya::Error::Identity(format!("the key file's directory cannot be made: {error}"))
        })?;
    }
    ai6::private_file::open_or_create(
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

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_new_link_key_is_private_and_the_same_key_opens_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys").join("browser-link-identity");
        let made = open_link_key(&path, Method::Noise).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            open_link_key(&path, Method::Noise).unwrap().peer_id(),
            made.peer_id()
        );
    }

    #[test]
    fn a_key_of_another_method_is_refused_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("link-identity");
        let made = open_link_key(&path, Method::Noise).unwrap();
        assert!(open_link_key(&path, Method::WebCrypto).is_err());
        assert_eq!(
            open_link_key(&path, Method::Noise).unwrap().peer_id(),
            made.peer_id()
        );
    }
}
