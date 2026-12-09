//! Who the current Windows user is, and so the name of the pipe that belongs to them.
//!
//! The name carries the user's SID: two people logged in on the same PC (fast user switching)
//! each have their own app and their own pipe, and neither can take the other's name. The name
//! is NOT what protects the pipe: the app creates it with an access list that admits only this
//! user, and as the first instance of that name.

use std::io;

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The SID of the user this process runs as, in its string form (`S-1-5-21-...`).
pub fn current_user_sid() -> io::Result<String> {
    // SAFETY: plain Win32 calls with buffers sized by the API itself; every handle and every
    // allocation obtained here is released before returning.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = sid_of_token(token);
        CloseHandle(token);
        result
    }
}

/// # Safety
/// `token` must be an open token handle with `TOKEN_QUERY` access.
unsafe fn sid_of_token(token: HANDLE) -> io::Result<String> {
    let mut needed = 0u32;
    // The first call only tells how large the answer is (it fails by design).
    GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    // 8-byte units: TOKEN_USER holds pointers, the buffer must be aligned for it.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    if GetTokenInformation(
        token,
        TokenUser,
        buffer.as_mut_ptr().cast(),
        needed,
        &mut needed,
    ) == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = &*(buffer.as_ptr().cast::<TOKEN_USER>());
    let mut wide: *mut u16 = std::ptr::null_mut();
    if ConvertSidToStringSidW(user.User.Sid, &mut wide) == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut len = 0usize;
    while *wide.add(len) != 0 {
        len += 1;
    }
    let sid = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
    LocalFree(wide.cast());
    Ok(sid)
}

/// The name of the pipe of the current user: `\\.\pipe\tomi-share-cli-<SID>`.
pub fn pipe_name() -> io::Result<String> {
    Ok(format!(r"\\.\pipe\tomi-share-cli-{}", current_user_sid()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sid_is_a_sid_and_the_name_is_stable() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
        assert!(sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        assert_eq!(pipe_name().unwrap(), pipe_name().unwrap());
        assert!(pipe_name().unwrap().ends_with(&sid));
    }
}
