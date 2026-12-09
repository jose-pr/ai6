// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files only their owner can open, on Windows.
//!
//! A file made on Windows inherits the access list of its directory, which usually names more
//! than the account the Station runs as. Here the file gets an access list of its own, protected
//! from inheritance, that grants full control to the current user alone: at creation, so the key
//! is never written to a file that others can read, and on a file that already exists.
//!
//! This is the one module of the crate that calls the Win32 API; every call is explained where it
//! is made.

#![allow(unsafe_code)]

use std::fs::File;
use std::io::{self, Write as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_SUCCESS, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION,
    GetAce, GetAclInformation, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetTokenInformation, PROTECTED_DACL_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetFileInformationByHandle, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// `path` as the NUL-terminated UTF-16 the Win32 API takes.
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// A block `LocalAlloc` made for the API, freed on drop.
struct Local(*mut core::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the pointer came from an API documented to return memory to be freed with
        // `LocalFree`, and it is freed only here, once.
        unsafe { LocalFree(self.0) };
    }
}

/// The current user's SID, written as `S-1-5-...`.
fn current_user() -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    // SAFETY: `token` is a valid out pointer; the process handle is a pseudo handle that needs no
    // closing.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `OpenProcessToken` succeeded, so the handle is ours alone to close; `OwnedHandle`
    // closes it on every return.
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    let handle = std::os::windows::io::AsRawHandle::as_raw_handle(&token) as HANDLE;

    let mut size = 0u32;
    // SAFETY: a null buffer of length 0 asks only for the size needed, written to `size`.
    unsafe { GetTokenInformation(handle, TokenUser, null_mut(), 0, &mut size) };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    // A `u64` buffer is aligned for the `TOKEN_USER` the API writes into it.
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    // SAFETY: the buffer is at least `size` bytes, as the first call asked for.
    if unsafe {
        GetTokenInformation(
            handle,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so the buffer starts with a `TOKEN_USER` whose SID pointer
    // points inside the same buffer, which outlives its use below.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    // SAFETY: the SID is valid for as long as `buffer` lives, which is past this call.
    unsafe { sid_text(sid) }
}

/// `sid` written as `S-1-5-...`.
///
/// # Safety
///
/// `sid` must point at a valid SID.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: the caller promises a valid SID, and `text` is a valid out pointer; the result is
    // freed by `Local`.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let text = Local(text.cast());
    // SAFETY: the API returned a NUL-terminated UTF-16 string, valid until `text` is dropped.
    let units = unsafe {
        let start = text.0.cast::<u16>();
        let mut length = 0;
        while *start.add(length) != 0 {
            length += 1;
        }
        std::slice::from_raw_parts(start, length)
    };
    String::from_utf16(units).map_err(io::Error::other)
}

/// A security descriptor that gives the current user full control and nobody else anything, and
/// does not inherit from the directory.
struct OwnerOnly(Local);

impl OwnerOnly {
    fn new() -> io::Result<Self> {
        let sddl: Vec<u16> = format!("D:P(A;;FA;;;{})", current_user()?)
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = null_mut();
        // SAFETY: `sddl` is NUL-terminated and `descriptor` a valid out pointer; the descriptor is
        // freed by `Local`.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(Local(descriptor)))
    }
}

/// Makes `path`, which must not exist, with `bytes` in it and no access but the current user's.
///
/// # Errors
///
/// [`io::ErrorKind::AlreadyExists`] when `path` exists; the system's otherwise.
pub(super) fn create_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let owner = OwnerOnly::new()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: owner.0.0,
        bInheritHandle: 0,
    };
    let name = wide(path);
    // SAFETY: `name` is NUL-terminated; `attributes` points at a live descriptor; no template file.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is a file handle `CreateFileW` just returned and nothing else owns.
    let mut file = File::from(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) });
    file.write_all(bytes)?;
    file.sync_all()
}

/// Takes every access but the current user's off `path`, which exists, and stops it inheriting
/// its directory's. The file is opened as a link itself, not the file a link names: a link, a
/// junction or a directory is refused, and the access list is set on the handle that was checked.
///
/// # Errors
///
/// The system's, naming nothing but the code; [`io::ErrorKind::InvalidInput`] for a link or a
/// directory.
pub(super) fn restrict(path: &Path) -> io::Result<()> {
    let owner = OwnerOnly::new()?;
    let (mut present, mut defaulted) = (0, 0);
    let mut dacl: *mut ACL = null_mut();
    // SAFETY: the descriptor is live; the out pointers are valid, and the ACL returned points into
    // the descriptor, which outlives its use below.
    if unsafe { GetSecurityDescriptorDacl(owner.0.0, &mut present, &mut dacl, &mut defaulted) } == 0
        || present == 0
    {
        return Err(io::Error::last_os_error());
    }
    let name = wide(path);
    // SAFETY: `name` is NUL-terminated; no security attributes and no template file. A link is
    // opened as itself (`FILE_FLAG_OPEN_REPARSE_POINT`), and `BACKUP_SEMANTICS` lets a directory
    // open, to be refused below.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is one `CreateFileW` just returned and nothing else owns; `OwnedHandle`
    // closes it on every return.
    let file = unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) };
    let raw = file.as_raw_handle() as HANDLE;
    // SAFETY: a zeroed `BY_HANDLE_FILE_INFORMATION` is a valid value for the API to fill in.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `raw` is the open handle and `info` a valid out pointer.
    if unsafe { GetFileInformationByHandle(raw, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a link, which is not followed, or a directory",
        ));
    }
    // SAFETY: `raw` is the open handle with `WRITE_DAC` access and `dacl` a valid ACL; the owner,
    // group and SACL arguments are null because only the DACL is set.
    let status = unsafe {
        SetSecurityInfo(
            raw,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            dacl,
            null(),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

/// The access type of an allow entry, `ACCESS_ALLOWED_ACE_TYPE`.
const ACCESS_ALLOWED: u8 = 0;

/// Whether `path`'s access list is the one [`restrict`] and [`create_new`] make: protected from
/// inheritance, with one entry that allows the current user and nobody else.
///
/// # Errors
///
/// The system's, naming nothing but the code.
pub(super) fn is_owner_only(path: &Path) -> io::Result<bool> {
    use std::os::windows::fs::MetadataExt as _;

    // A link is not a private file, whatever its target's list says.
    if std::fs::symlink_metadata(path)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(false);
    }
    let me = current_user()?;
    let name = wide(path);
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: `name` is NUL-terminated; the owner, group and SACL out pointers are null because
    // only the DACL is asked for; the descriptor `descriptor` receives is freed by `Local`, and the
    // ACL returned points into it.
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let descriptor = Local(descriptor);
    if dacl.is_null() {
        // No access list at all lets everyone in.
        return Ok(false);
    }
    let (mut control, mut revision) = (0u16, 0u32);
    // SAFETY: the descriptor is live and the out pointers are valid.
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if control & SE_DACL_PROTECTED == 0 {
        return Ok(false);
    }
    let mut size = ACL_SIZE_INFORMATION {
        AceCount: 0,
        AclBytesInUse: 0,
        AclBytesFree: 0,
    };
    // SAFETY: `dacl` is a valid ACL, and the buffer is the size the class asks for.
    if unsafe {
        GetAclInformation(
            dacl,
            (&raw mut size).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if size.AceCount != 1 {
        return Ok(false);
    }
    let mut entry = null_mut();
    // SAFETY: `dacl` is a valid ACL with one entry, and `entry` a valid out pointer.
    if unsafe { GetAce(dacl, 0, &mut entry) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the entry points inside the ACL, which `descriptor` keeps alive; its header is read
    // first, and the SID after it only of an allow entry, which has the layout of
    // `ACCESS_ALLOWED_ACE`.
    unsafe {
        let ace = entry.cast::<ACCESS_ALLOWED_ACE>();
        if (*ace).Header.AceType != ACCESS_ALLOWED {
            return Ok(false);
        }
        let sid = (&raw mut (*ace).SidStart).cast();
        Ok(sid_text(sid)? == me)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use crate::directorates::q::sealing::{SealingKey, SigningKey, create_private_file};

    /// The access list of `path` as `icacls` prints it: one entry per line, with the file's name
    /// and the closing summary taken off.
    fn entries(path: &Path) -> Vec<String> {
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let output = Command::new(Path::new(&system).join("System32").join("icacls.exe"))
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success(), "icacls failed");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let name = path.to_string_lossy().into_owned();
        text.lines()
            .map(|line| line.trim().trim_start_matches(&name).trim().to_owned())
            .filter(|line| line.contains(":("))
            .collect()
    }

    fn me() -> String {
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let output = Command::new(Path::new(&system).join("System32").join("whoami.exe"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .to_lowercase()
    }

    /// Only the current user, with full control, and nothing inherited.
    fn assert_owner_only(path: &Path) {
        let held = entries(path);
        assert_eq!(held.len(), 1, "access list of {}: {held:?}", path.display());
        let entry = held[0].to_lowercase();
        assert!(entry.starts_with(&format!("{}:", me())), "{entry}");
        assert!(entry.contains("(f)"), "{entry}");
        assert!(!entry.contains("(i)"), "{entry} is inherited");
        assert!(super::is_owner_only(path).unwrap(), "{}", path.display());
    }

    #[test]
    fn a_file_made_without_care_has_more_than_its_owner_in_its_access_list() {
        // The control: the check below can fail.
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain");
        std::fs::write(&plain, b"x").unwrap();
        let held = entries(&plain);
        assert!(
            held.len() > 1 || held.iter().any(|entry| entry.contains("(I)")),
            "{held:?}"
        );
        assert!(!super::is_owner_only(&plain).unwrap());
        super::restrict(&plain).unwrap();
        assert_owner_only(&plain);
    }

    #[test]
    fn a_signing_key_is_made_for_its_owner_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sealing.sign");
        let key = SigningKey::open_or_create(&path).unwrap();
        assert_owner_only(&path);
        // The key it holds is the one it made.
        assert_eq!(
            SigningKey::open_or_create(&path).unwrap().public_key(),
            key.public_key()
        );
    }

    #[test]
    fn a_sealing_key_is_made_for_its_owner_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sealing.key");
        SealingKey::open_or_create(&path).unwrap();
        assert_owner_only(&path);
    }

    #[test]
    fn a_created_and_a_replaced_file_are_for_their_owner_alone() {
        use crate::private_file::{create_new, replace, tighten};
        let dir = tempfile::tempdir().unwrap();
        let made = dir.path().join("made");
        create_new(&made, b"first").unwrap();
        assert_owner_only(&made);
        let replaced = dir.path().join("replaced");
        std::fs::write(&replaced, b"old").unwrap();
        assert!(tighten(&replaced).unwrap());
        assert!(!tighten(&replaced).unwrap());
        replace(&replaced, b"new").unwrap();
        assert_owner_only(&replaced);
        assert_eq!(std::fs::read(&replaced).unwrap(), b"new");
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 2, "no file of its own is left beside them");
    }

    #[test]
    fn a_private_file_is_never_made_over_another() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        create_private_file(&path, b"first").unwrap();
        let error = create_private_file(&path, b"second").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
    }

    #[test]
    fn a_key_file_made_before_is_restricted_when_it_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sealing.sign");
        let key = SigningKey::generate();
        std::fs::write(&path, key.to_text().as_bytes()).unwrap();
        assert!(entries(&path).len() > 1);
        let opened = SigningKey::open_or_create(&path).unwrap();
        assert_eq!(opened.public_key(), key.public_key());
        assert_owner_only(&path);
    }
    /// A link in a key's place is neither followed nor made private, and what it names keeps its
    /// access list. Making a link needs a privilege some accounts lack: the test is then moot.
    #[test]
    fn a_link_is_neither_followed_nor_called_private() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, b"x").unwrap();
        let link = dir.path().join("link");
        if std::os::windows::fs::symlink_file(&target, &link).is_err() {
            return;
        }
        assert!(!super::is_owner_only(&link).unwrap());
        assert_eq!(
            super::restrict(&link).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert!(
            !super::is_owner_only(&target).unwrap(),
            "what the link names is not touched"
        );
        let kept = crate::private_file::keep_private([link.clone()]);
        assert!(kept.tightened.is_empty());
        assert_eq!(kept.refused.len(), 1, "{kept:?}");
        assert!(
            !super::is_owner_only(&target).unwrap(),
            "the target still has its directory's access list"
        );
    }

    #[test]
    fn a_directory_is_not_a_key_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            super::restrict(dir.path()).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
}
