//! Where throwaway files go: the unique suffix that names one, a clean room's folder and the random name
//! a file in it is put down under, and the startup repair that makes sure the directory they go *in* is
//! still there.

use std::path::{Path, PathBuf};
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

/// What the name of a clean room's folder starts with — beside, never inside, a script step's
/// `amenbo-script-<hex>` (`AMB-D-1016`). [`clear_room`] removes nothing whose name does not.
pub const ROOM_PREFIX: &str = "amenbo-room-";

/// **Where a clean-room step's room is to be made** (`AMB-D-1226`): a folder named [`ROOM_PREFIX`] and
/// 16 hex digits drawn from the operating system's randomness, under the OS's temporary folder. Only
/// the path is chosen here; the folder is made by [`make_room`] once the step is written down.
///
/// **The room is outside every git repository.** An agent that finds a `.git` above its working folder
/// reads up to the repository's root, and what it finds there is not what it was handed. So a
/// temporary folder inside a working tree — a `TMPDIR` pointed into one — is passed over for `/tmp`,
/// and where every place is inside one the step is refused.
pub fn room_path() -> crate::error::Result<PathBuf> {
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).expect("failed to draw OS randomness");
    let name: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let base = room_bases()
        .into_iter()
        .find(|base| base.is_dir() && !in_git(base))
        .ok_or_else(|| {
            crate::error::Error::invalid("every temporary folder is inside a git repository: no room for a clean room")
        })?;
    Ok(base.join(format!("{ROOM_PREFIX}{name}")))
}

/// The places a room may be made in, in the order they are tried: the OS's temporary folder, then on
/// Unix `/tmp`, which a `TMPDIR` set by hand does not move.
fn room_bases() -> Vec<PathBuf> {
    let mut bases = vec![std::env::temp_dir()];
    if cfg!(unix) {
        bases.push(PathBuf::from("/tmp"));
    }
    bases
}

/// Whether `dir`, or any folder above it, holds a `.git` — a repository's own folder, or the file a
/// worktree leaves in its place. The path is resolved first, so a link into a working tree counts.
fn in_git(dir: &Path) -> bool {
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    dir.ancestors().any(|up| up.join(".git").exists())
}

/// **Make the room at `path`**, as [`room_path`] chose it. On Unix only its owner may enter it. A
/// folder already there is refused, so two steps never share one.
pub fn make_room(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
    builder.create(path)
}

/// What the file of MCP servers a room's agent is handed is named by, after the room's own name.
const ROOM_MCP_SUFFIX: &str = ".mcp.json";

/// **Where the file of MCP servers handed to the agent in the room at `room` goes** (`AMB-D-1225`):
/// beside the room and not in it, named by the room's name and [`ROOM_MCP_SUFFIX`], so the agent
/// working in the room does not come across it, and it goes with the room ([`clear_room`]).
pub fn room_mcp_config(room: &Path) -> PathBuf {
    let mut name = room.file_name().map(std::ffi::OsStr::to_os_string).unwrap_or_default();
    name.push(ROOM_MCP_SUFFIX);
    room.with_file_name(name)
}

/// **Remove a room and everything in it**, whether or not it was ever made, and the file of MCP
/// servers beside it ([`room_mcp_config`]). A path whose last part does not start with
/// [`ROOM_PREFIX`] is left alone: the path is read off the store, and nothing else a row could name is
/// this one's to remove.
pub fn clear_room(path: &Path) {
    let ours = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(ROOM_PREFIX));
    if ours {
        let _ = std::fs::remove_dir_all(path);
        let _ = std::fs::remove_file(room_mcp_config(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A room is named by the prefix and 16 hex digits, in the temporary folder, and outside git.
    #[test]
    fn a_room_is_named_at_random_outside_git() {
        let path = room_path().expect("a room");
        let name = path.file_name().and_then(|n| n.to_str()).expect("a name");
        let hex = name.strip_prefix(ROOM_PREFIX).expect("the prefix");
        assert_eq!(hex.len(), 16, "{name}");
        assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
        assert!(!name.starts_with("amenbo-script-"));
        assert!(!in_git(path.parent().expect("a parent")), "{}", path.display());
        assert_ne!(room_path().expect("another"), path, "each room is its own");
    }

    /// A folder with a `.git` above it is inside git, and one without is not.
    #[test]
    fn a_folder_under_a_dot_git_is_inside_git() {
        let top = std::env::temp_dir().join(format!("amenbo-tmpdir-git-{}", suffix()));
        let deep = top.join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        assert!(!in_git(&deep), "no .git yet");
        std::fs::write(top.join(".git"), "gitdir: elsewhere").unwrap();
        assert!(in_git(&deep), "a worktree's .git file counts");
        std::fs::remove_dir_all(&top).ok();
    }

    /// A room is made, refused a second time, and removed with what was put in it.
    #[test]
    fn a_room_is_made_once_and_cleared_whole() {
        let path = room_path().expect("a room");
        make_room(&path).expect("made");
        assert!(make_room(&path).is_err(), "two steps never share one");
        std::fs::write(path.join("k7f2q9.md"), "in the room").unwrap();
        clear_room(&path);
        assert!(!path.exists(), "the room went with its files");
        clear_room(&path);
    }

    /// The file of MCP servers stands beside the room, not in it, and goes when the room does.
    #[test]
    fn the_mcp_file_stands_beside_the_room_and_goes_with_it() {
        let path = room_path().expect("a room");
        let config = room_mcp_config(&path);
        assert_eq!(config.parent(), path.parent(), "beside the room");
        assert!(!config.starts_with(&path), "not in it");
        make_room(&path).expect("made");
        std::fs::write(&config, "{}").unwrap();
        clear_room(&path);
        assert!(!path.exists() && !config.exists(), "both went");
        clear_room(&path);
    }

    /// A path that is not a room is never removed, whatever a row says.
    #[test]
    fn only_a_room_is_cleared() {
        let other = std::env::temp_dir().join(format!("amenbo-tmpdir-other-{}", suffix()));
        std::fs::create_dir(&other).unwrap();
        clear_room(&other);
        assert!(other.is_dir(), "not a room");
        std::fs::remove_dir_all(&other).ok();
    }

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
