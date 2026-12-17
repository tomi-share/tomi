//! Where the command-line socket of the current user is on Unix (the counterpart of the named
//! pipe of `windows.rs`).
//!
//! No app listens on it yet: this is the contract for one that does. The same rules apply as on
//! Windows: one request and one response per connection, and the channel is write-only.
//!
//! What protects the channel is the file system, not the name: the app creates the parent
//! directory for its user only, and the socket with [`SOCKET_MODE`]. There is **no fallback to a
//! shared directory** such as `/tmp`, where another user could create the socket first and be
//! sent the text of a secret.

use std::io;
use std::path::PathBuf;

/// Permissions of the socket file: its owner only.
pub const SOCKET_MODE: u32 = 0o600;

/// Longest path a Unix socket address holds on every system served (104 bytes on macOS, with the
/// final NUL).
const MAX_SOCKET_PATH_BYTES: usize = 103;

/// `$XDG_RUNTIME_DIR/tomi/cli.sock`, or `~/Library/Caches/eu.shaffe.tomi/cli.sock` on macOS.
pub fn socket_path() -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    let path = base_dir("HOME")?.join("Library/Caches/eu.shaffe.tomi/cli.sock");
    #[cfg(not(target_os = "macos"))]
    let path = base_dir("XDG_RUNTIME_DIR")?.join("tomi/cli.sock");
    if path.as_os_str().len() > MAX_SOCKET_PATH_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path of the command-line socket is too long",
        ));
    }
    Ok(path)
}

/// An absolute directory from the environment (XDG: a relative value is ignored).
fn base_dir(variable: &str) -> io::Result<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{variable} is not set to an absolute directory"),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_is_under_the_users_own_directory() {
        assert_eq!(SOCKET_MODE, 0o600);
        if let Ok(path) = socket_path() {
            assert!(path.is_absolute() && path.ends_with("cli.sock"), "{path:?}");
            assert!(!path.starts_with("/tmp"));
        }
    }
}
