//! **What a node writes for itself is its own user's alone to read**: files `0600`, and the directories it makes `0700`, whatever the
//! umask, where the platform has modes. For every file that holds state, a key or a record: the KV's log and snapshot, the journals,
//! the ledgers, and the lock files, since whoever can open one of those can hold it and keep the node from starting.
//!
//! The one place that does it, for this crate, the node and the companions. Private keys go through [`tls`](crate::tls), which has
//! more to check.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Open `path` with `options`: made, it is its owner's alone; there already and open to others, as an earlier release left it, it is
/// closed to them.
pub fn open(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    close(path, file.metadata(), |mode| file.set_permissions(mode));
    Ok(file)
}

/// Make the file at `path`, or empty the one that is there.
pub fn create(path: &Path) -> io::Result<File> {
    open(OpenOptions::new().write(true).create(true).truncate(true), path)
}

/// Write `contents` as the whole file at `path`; not synced.
pub fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    io::Write::write_all(&mut create(path)?, contents)
}

/// Create `dir` and what is missing above it, each `0700`. One that is there is its maker's, and is left as it is.
pub fn create_dir_all(dir: &Path) -> io::Result<()> {
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(dir)
}

/// Close the file at `path`, which the node made, to others.
pub fn close_file(path: &Path) {
    #[cfg(unix)]
    close(path, std::fs::symlink_metadata(path), |mode| std::fs::set_permissions(path, mode));
    #[cfg(not(unix))]
    let _ = path;
}

/// Close `dir`, which the node made, and all that is in it: what an earlier release left open to others. A link is neither followed nor
/// changed.
pub fn close_all(dir: &Path) {
    #[cfg(unix)]
    {
        close(dir, std::fs::symlink_metadata(dir), |mode| std::fs::set_permissions(dir, mode));
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => close_all(&path),
                Ok(t) if t.is_file() => close_file(&path),
                _ => {}
            }
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Take from `path` what others may do with it. One whose mode cannot be changed is logged and used: to refuse it would keep a node from
/// starting on a file system without modes.
#[cfg(unix)]
fn close(path: &Path, meta: io::Result<std::fs::Metadata>, set: impl FnOnce(std::fs::Permissions) -> io::Result<()>) {
    use std::os::unix::fs::PermissionsExt as _;
    let Ok(mode) = meta.map(|m| m.permissions().mode() & 0o7777) else { return };
    if mode & 0o077 != 0
        && let Err(e) = set(std::fs::Permissions::from_mode(mode & 0o700))
    {
        tracing::warn!(path = %path.display(), mode = format!("{mode:o}"), error = %e, "other users of this machine may read what this node keeps here, and its mode could not be changed");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A file and a directory made here are the owner's; what was there is closed, but for a directory above and what a link names.
    #[test]
    fn what_is_made_is_the_owners_and_what_was_left_open_is_closed() {
        let top = std::env::temp_dir().join(format!("owner-only-{}", std::process::id()));
        let (dir, outside) = (top.join("made/deep"), top.join("outside"));
        std::fs::create_dir_all(&top).unwrap();
        std::fs::set_permissions(&top, std::fs::Permissions::from_mode(0o755)).unwrap();
        create_dir_all(&dir).unwrap();
        write(&dir.join("new"), b"1").unwrap();
        for open in [&dir.join("old"), &outside] {
            std::fs::write(open, b"2").unwrap();
            std::fs::set_permissions(open, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        let made = (mode(&top.join("made")), mode(&dir), mode(&dir.join("new")));
        open(OpenOptions::new().append(true), &dir.join("old")).unwrap();
        let opened = mode(&dir.join("old"));
        for (path, left) in [(&dir, 0o755), (&dir.join("old"), 0o666)] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(left)).unwrap();
        }
        close_all(&top.join("made"));
        let closed = (mode(&dir), mode(&dir.join("old")), mode(&outside), mode(&top));
        let _ = std::fs::remove_dir_all(&top);
        assert_eq!(made, (0o700, 0o700, 0o600));
        assert_eq!(opened, 0o600);
        assert_eq!(closed, (0o700, 0o600, 0o644, 0o755));
    }
}
