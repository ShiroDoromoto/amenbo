//! Where throwaway files go: the unique suffix that names one, the random name a file in a clean room is
//! put down under, and the startup repair that makes sure the directory they go *in* is still there.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Disown an inherited `TMPDIR` whose directory is gone, so this process and everything it starts fall
/// back to the OS default instead of a path that no longer exists.
///
/// **`TMPDIR` is inherited, and what it names need not outlive whoever exported it.** The macOS `.pkg`
/// installer runs its postinstall inside a sandbox (`/private/tmp/PKInstallSandbox.<x>/tmp`), and removes
/// that sandbox as soon as the install finishes. The postinstall's last act is to relaunch the freshly
/// installed app with `open`, and `open` hands it the environment it was called with — verified, and as
/// `open(1)` says: "opened applications inherit environment variables just as if you had launched the
/// application directly through its full path." So the app that greets a user right after an install is
/// pointed at a directory that was deleted seconds earlier, and so is every plugin it starts: the viewer's
/// "put the app on this device" came back `stat /private/tmp/PKInstallSandbox.<x>/tmp: no such file or
/// directory`, and from the user's side the button simply did nothing (`AMB-T-3461`).
///
/// Stripping the variable at the installer's end would close *that* path. This closes the class: whatever
/// hands us a dead `TMPDIR` — an installer, a scheduler, a shell that exported one and cleaned it up — the
/// first thing this process does is stop believing it.
///
/// **Call it at the very top of `main`, before any thread exists.** Removing a variable mutates the
/// process-wide environment, which is only sound while this is the only thread reading it.
///
/// Nothing happens where there is nothing wrong: an unset `TMPDIR`, or one whose directory is there, is
/// left exactly as it was. A path that exists but is not a directory counts as gone — `std::env::temp_dir`
/// would hand it out just the same, and every use of it would fail.
pub fn forget_if_gone() {
    let Some(dir) = crate::env::tmpdir() else { return };
    if std::path::Path::new(&dir).is_dir() {
        return;
    }
    std::env::remove_var(crate::env::TMPDIR_VAR);
}

/// A collision-free suffix for the name of a working directory under `std::env::temp_dir()`.
///
/// The only neighbours it can have are another process running at the same time, and another thread — or
/// another call — inside this one, so the triple of process id, monotonic counter and current time is
/// enough: the time alone collides between two calls in the same millisecond, and the counter alone
/// collides across processes.
///
/// This is **not an identifier** — a record's id is an INTEGER primary key. All this makes is a file name
/// nobody else will take.
pub(crate) fn suffix() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}-{:x}-{:x}", std::process::id(), nanos, seq)
}

/// How many characters of a random name come before its extension.
const RANDOM_NAME_LEN: usize = 6;

/// The characters a random name is spelled with: what every file system takes, in one case.
const RANDOM_NAME_CHARS: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// **A random name for a file put down in a clean room** (`AMB-D-1225`): six characters drawn from the
/// operating system's randomness, then `ext` as it is — `k7f2q9.md`. `ext` is the extension with its
/// dot, or empty for none.
///
/// The name says nothing of what the file is or where it came from: only the extension is kept, so the
/// agent still knows how to read it. It is not unique on its own — a room keeps the names it has given
/// and draws again on a clash.
pub fn random_name(ext: &str) -> String {
    let mut name = String::with_capacity(RANDOM_NAME_LEN + ext.len());
    while name.len() < RANDOM_NAME_LEN {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).expect("failed to draw OS randomness");
        // A byte past the last whole run of 36 is drawn again, so every character is as likely.
        for byte in raw.into_iter().filter(|b| usize::from(*b) < 252) {
            if name.len() == RANDOM_NAME_LEN {
                break;
            }
            name.push(char::from(RANDOM_NAME_CHARS[usize::from(byte) % RANDOM_NAME_CHARS.len()]));
        }
    }
    name.push_str(ext);
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A random name is six lower-case letters or digits, then the extension as it was handed.
    #[test]
    fn a_random_name_keeps_only_the_extension() {
        for ext in [".md", ".json", ""] {
            let name = random_name(ext);
            let (stem, rest) = name.split_at(RANDOM_NAME_LEN);
            assert_eq!(rest, ext);
            assert!(stem.bytes().all(|b| RANDOM_NAME_CHARS.contains(&b)), "{name}");
        }
        let drawn: std::collections::HashSet<String> = (0..64).map(|_| random_name(".md")).collect();
        assert!(drawn.len() > 60, "drawn at random: {drawn:?}");
    }

    /// Back-to-back calls in one process always differ, even inside the same millisecond.
    #[test]
    fn consecutive_suffixes_are_distinct() {
        let s: std::collections::HashSet<String> = (0..64).map(|_| suffix()).collect();
        assert_eq!(s.len(), 64);
    }
}
