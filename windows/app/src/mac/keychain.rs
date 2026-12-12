//! The key that encrypts the stored session on macOS (the counterpart of Windows' DPAPI): 32 random bytes in the
//! user's login Keychain, made on first use.
//!
//! The item is written and read through Apple's `security` tool, so it belongs to that tool, not to this app: a new
//! build or an update of eufyX reads it without macOS asking again for access. The key goes to the tool on its
//! standard input, never on a command line. Where the Keychain can't be used, the key is a file only this user can
//! read, beside the files it protects.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const SERVICE: &str = "eufyX";
const ACCOUNT: &str = "session-key";

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

fn unhex(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// What the Keychain holds.
enum Stored {
    Key([u8; 32]),
    /// No item yet (`security`'s errSecItemNotFound, exit status 44).
    Missing,
    /// Couldn't be read now (the Keychain is locked, access was denied, the tool failed): the key may well be there.
    Unreadable,
}

fn read() -> Stored {
    let Ok(out) = Command::new("/usr/bin/security").args(["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"]).stderr(Stdio::null()).output() else {
        return Stored::Unreadable;
    };
    match out.status.code() {
        Some(0) => unhex(&String::from_utf8_lossy(&out.stdout)).map_or(Stored::Unreadable, Stored::Key),
        Some(44) => Stored::Missing,
        _ => Stored::Unreadable,
    }
}

/// Adds the item (never over an existing one: a key that can't be read now isn't replaced).
fn add(key: &[u8; 32]) -> bool {
    let Ok(mut child) = Command::new("/usr/bin/security").arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let line = format!("add-generic-password -s {SERVICE} -a {ACCOUNT} -l eufyX -w {}\n", hex(key));
    let wrote = child.stdin.take().is_some_and(|mut i| i.write_all(line.as_bytes()).is_ok());
    child.wait().is_ok_and(|s| s.success()) && wrote && matches!(read(), Stored::Key(k) if k == *key)
}

/// The key file used when the Keychain can't hold the key (owner-only). Once made it is used from then on.
fn key_file() -> std::path::PathBuf { crate::store::data_dir().join("session.key") }

fn make_file_key() -> Option<[u8; 32]> {
    use std::os::unix::fs::OpenOptionsExt;
    let key: [u8; 32] = rand::random();
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(key_file()).ok()?;
    f.write_all(hex(&key).as_bytes()).ok()?;
    Some(key)
}

/// The key. None while it can't be read (a locked Keychain at login): the files stay as they are, and the next call
/// tries again. A new key is made only when there is none at all.
pub fn key() -> Option<[u8; 32]> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if let Some(k) = KEY.get() {
        return Some(*k);
    }
    let found = (|| {
        if let Some(k) = std::fs::read_to_string(key_file()).ok().and_then(|s| unhex(&s)) {
            return Some(k);
        }
        let mut stored = read();
        for _ in 0..3 {
            if !matches!(stored, Stored::Unreadable) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
            stored = read();
        }
        match stored {
            Stored::Key(k) => Some(k),
            Stored::Unreadable => None,
            Stored::Missing => {
                let k: [u8; 32] = rand::random();
                if add(&k) { Some(k) } else { make_file_key() }
            }
        }
    })()?;
    Some(*KEY.get_or_init(|| found))
}
