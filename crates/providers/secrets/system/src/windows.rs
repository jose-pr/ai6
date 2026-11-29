// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Windows Credential Manager: a generic credential named `<service>/<key>`, its blob the value
//! as UTF-16, the form other tools read.

#![allow(unsafe_code)]

use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
};
use zeroize::Zeroizing;

use crate::{Store, StoreError};

/// The current user's Credential Manager.
#[derive(Debug)]
pub(crate) struct CredentialManager;

fn target(service: &str, key: &str) -> Vec<u16> {
    format!("{service}/{key}")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

impl Store for CredentialManager {
    fn get(&self, service: &str, key: &str) -> Result<Option<Zeroizing<String>>, StoreError> {
        let name = target(service, key);
        let mut found: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: `name` is NUL-terminated and outlives the call; `found` receives a buffer
        // that `CredFree` releases below.
        let read = unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) };
        if read == 0 {
            // SAFETY: reads the calling thread's last error, right after the failed call.
            let code = unsafe { GetLastError() };
            return if code == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(StoreError(format!(
                    "reading from Credential Manager failed (Windows error {code})"
                )))
            };
        }
        // SAFETY: a successful `CredReadW` made `found` point at a credential whose blob is
        // `CredentialBlobSize` bytes; both stay valid until `CredFree`.
        let value = unsafe {
            let credential = &*found;
            let size = credential.CredentialBlobSize as usize;
            let units: Zeroizing<Vec<u16>> = Zeroizing::new(if size == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(credential.CredentialBlob as *const u8, size)
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes(*pair))
                    .collect()
            });
            // The system's copy of the blob is ours to clear before it is freed.
            if size > 0 {
                ptr::write_bytes(credential.CredentialBlob, 0, size);
            }
            let text = String::from_utf16(&units).map(Zeroizing::new);
            CredFree(found as *const _);
            text
        };
        value.map(Some).map_err(|_| {
            StoreError("reading from Credential Manager: the entry is not UTF-16 text".to_owned())
        })
    }

    fn put(&self, service: &str, key: &str, value: &str) -> Result<(), StoreError> {
        let name = target(service, key);
        let units: Zeroizing<Vec<u16>> = Zeroizing::new(value.encode_utf16().collect());
        let blob: Zeroizing<Vec<u8>> =
            Zeroizing::new(units.iter().flat_map(|unit| unit.to_le_bytes()).collect());
        let size = u32::try_from(blob.len()).map_err(|_| {
            StoreError("keeping in Credential Manager: the value is too long".to_owned())
        })?;
        let credential = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_ptr() as *mut u16,
            CredentialBlobSize: size,
            CredentialBlob: blob.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..CREDENTIALW::default()
        };
        // SAFETY: every pointer in `credential` lives past the call, and `CredWriteW` copies
        // what they point at.
        let wrote = unsafe { CredWriteW(&credential, 0) };
        if wrote == 0 {
            // SAFETY: reads the calling thread's last error, right after the failed call.
            let code = unsafe { GetLastError() };
            return Err(StoreError(format!(
                "keeping in Credential Manager failed (Windows error {code}); an entry holds at \
                 most 1280 characters"
            )));
        }
        Ok(())
    }
}
