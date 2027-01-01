//! **What a node writes for itself is its own user's alone to read**: its files are `0600`, and its own directory and those in it `0700`,
//! whatever the umask, where the platform has modes. For every file that holds state, a key or a record: the KV's log and snapshot, the
//! journals, the ledgers, and the lock files, since whoever can open one of those can hold it and keep the node from starting.
//!
//! The one place that does it, for this crate, the node and the companions. Private keys go through [`tls`](crate::tls), which has
//! more to check.
//!
//! **No mode is changed through a name.** A file is opened, without following a link, and judged and changed by that open handle, so what
//! another user puts in its place meanwhile is not what is changed. Two are left as they are: a link, and a file with a second name, for
//! which that other name may be somebody's who is meant to read it. The one exception is the directory [`close_all`] is given, which may be a
//! link to a data volume and is resolved on purpose.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Open `path` with `options`: made, it is its owner's alone; there already and open to others, as an earlier release left it, it is
/// closed to them. A link is followed, since the caller writes to what it names.
pub fn open(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        let mut left = Left::default();
        close(&file, path, &mut left);
        left.say();
    }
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

/// Put `contents` at `path` **with the mode of the file `like`**, which it was made from, so never more open than that is; `0600` where the
/// mode cannot be read. Written beside it and renamed over it: nobody sees it open in between, and a mode without writing hinders no
/// second time. Not synced.
pub fn write_like(path: &Path, contents: &[u8], like: &Path) -> io::Result<()> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".tmp");
    let beside = Path::new(&beside);
    let _ = std::fs::remove_file(beside);
    let written = (|| {
        let mut file = open(OpenOptions::new().write(true).create_new(true), beside)?;
        io::Write::write_all(&mut file, contents)?;
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(like) {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(meta.permissions().mode() & 0o777))?;
        }
        #[cfg(not(unix))]
        let _ = like;
        std::fs::rename(beside, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(beside);
    }
    written
}

/// Create `dir` and what is missing above it. **In a directory that is closed to others, what is made is closed too** (`0700`); elsewhere it is left
/// to the umask, for the operator may keep files there that others read.
pub fn create_dir_all(dir: &Path) -> io::Result<()> {
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        let there = dir.ancestors().find_map(|d| std::fs::metadata(if d.as_os_str().is_empty() { Path::new(".") } else { d }).ok());
        if there.is_some_and(|m| m.permissions().mode() & 0o077 == 0) {
            make.mode(0o700);
        }
    }
    make.create(dir)
}

/// Create `dir`, the node's own, `0700`; what is missing above it as [`create_dir_all`] does.
pub fn create_own_dir(dir: &Path) -> io::Result<()> {
    if let Some(above) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        create_dir_all(above)?;
    }
    let mut make = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    match make.create(dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
        made => made,
    }
}

/// Close to others the files in `dir` whose name `ours` knows; neither `dir` nor what is below it.
pub fn close_files(dir: &Path, ours: impl Fn(&str) -> bool) {
    #[cfg(unix)]
    {
        let mut left = Left::default();
        if let Ok(opened) = open_dir(dir) {
            walk(&opened, dir, &|name| name.to_str().is_ok_and(&ours), false, &mut left);
        }
        left.say();
    }
    #[cfg(not(unix))]
    let _ = (dir, ours);
}

/// Close to others `dir`, the node's own, and all that is in it: what an earlier release left open. `dir` may be a link to a data volume: what it
/// names is closed. Nothing below it is reached through a link.
///
/// **The caller must know that everything in `dir` is its own.** A directory that was there already and was named by a setting may be
/// somebody else's, given by mistake, and then this locks its users out of their files: ask [`anothers`] first, or know it by a file only
/// the caller writes.
pub fn close_all(dir: &Path) {
    #[cfg(unix)]
    {
        let mut left = Left::default();
        match open_dir(dir) {
            Ok(opened) => {
                close(&opened, dir, &mut left);
                walk(&opened, dir, &|_| true, true, &mut left);
            }
            Err(e) => left.note(dir, &e),
        }
        left.say();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// What is in `dir` if `dir` is somebody else's: it holds something, and nothing under a name in `ours`. `None` for one that is not there, is
/// empty or holds one of `ours`. What a file system or a volume puts there itself (`lost+found`, a name that begins with a dot) counts for
/// neither.
pub fn anothers(dir: &Path, ours: &[&str]) -> io::Result<Option<std::ffi::OsString>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut other = None;
    for entry in entries {
        let name = entry?.file_name();
        if ours.iter().any(|o| name == *o) {
            return Ok(None);
        }
        if name != "lost+found" && !name.as_encoded_bytes().starts_with(b".") {
            other = Some(name);
        }
    }
    Ok(other)
}

/// The directory `dir`, a link to one resolved.
#[cfg(unix)]
fn open_dir(dir: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags};
    Ok(File::from(rustix::fs::open(dir, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?))
}

/// Close what `dir` holds under the names `ours` knows, each opened from `dir`'s handle and never through a link.
#[cfg(unix)]
fn walk(dir: &File, at: &Path, ours: &dyn Fn(&std::ffi::CStr) -> bool, deep: bool, left: &mut Left) {
    use rustix::fs::{Dir, FileType, Mode, OFlags};
    let entries = match Dir::read_from(dir) {
        Ok(entries) => entries,
        Err(e) => return left.note(at, &e.into()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        // A socket, a pipe or a device holds nothing of the node's; some file systems do not say, and then the open file does.
        if [c".", c".."].contains(&name) || !ours(name) || !matches!(entry.file_type(), FileType::RegularFile | FileType::Directory | FileType::Unknown) {
            continue;
        }
        let path = at.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(name.to_bytes()));
        #[cfg(test)]
        tests::before_open(&path);
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
        let file = match rustix::fs::openat(dir, name, flags, Mode::empty()) {
            Ok(file) => File::from(file),
            // Gone meanwhile, or a link.
            Err(rustix::io::Errno::NOENT | rustix::io::Errno::LOOP) => continue,
            Err(e) => {
                left.note(&path, &e.into());
                continue;
            }
        };
        let is_dir = file.metadata().is_ok_and(|m| m.is_dir());
        if !is_dir || deep {
            close(&file, &path, left);
        }
        if is_dir && deep {
            walk(&file, &path, ours, deep, left);
        }
    }
}

/// Take from the open `file` what others may do with it.
#[cfg(unix)]
fn close(file: &File, path: &Path, left: &mut Left) {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let Ok(meta) = file.metadata() else { return };
    let mode = meta.permissions().mode() & 0o7777;
    if mode & 0o077 == 0 || !(meta.is_dir() || meta.is_file()) {
        return;
    }
    if meta.is_file() && meta.nlink() > 1 {
        return left.note(path, &io::Error::other("it has a second name"));
    }
    if let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(mode & !0o077)) {
        left.note(path, &e);
    }
}

/// What could not be closed: how many, and the first. Logged and used all the same: to refuse would keep a node from starting on a file system
/// without modes.
#[cfg(unix)]
#[derive(Default)]
struct Left {
    count: usize,
    first: Option<(std::path::PathBuf, String)>,
}

#[cfg(unix)]
impl Left {
    fn note(&mut self, path: &Path, why: &io::Error) {
        self.count += 1;
        self.first.get_or_insert_with(|| (path.to_path_buf(), why.to_string()));
    }

    fn say(self) {
        if let Some((path, why)) = self.first {
            tracing::warn!(count = self.count, first = %path.display(), why, "other users of this machine may read what this node keeps here, and its mode was not changed");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::fs::{symlink, PermissionsExt as _};
    use std::path::PathBuf;

    type Hook = Box<dyn Fn(&Path)>;
    thread_local! { static BEFORE_OPEN: RefCell<Option<Hook>> = const { RefCell::new(None) }; }

    /// Between the walk's reading of a name and its opening it.
    pub(super) fn before_open(path: &Path) {
        BEFORE_OPEN.with(|h| if let Some(h) = h.borrow().as_ref() { h(path) });
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    fn set(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn left_open(path: &Path) {
        std::fs::write(path, b"2").unwrap();
        set(path, 0o644);
    }

    fn top(name: &str) -> PathBuf {
        let top = std::env::temp_dir().join(format!("owner-only-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(&top).unwrap();
        set(&top, 0o755);
        top
    }

    /// A file and the node's directory are the owner's, and what is made in that; a directory above is left to the umask, and what was there as it was.
    #[test]
    fn what_is_made_is_the_owners_and_what_was_left_open_is_closed() {
        let top = top("made");
        let own = top.join("above/node");
        create_own_dir(&own).unwrap();
        create_dir_all(&own.join("kv/deep")).unwrap();
        write(&own.join("new"), b"1").unwrap();
        left_open(&own.join("old"));
        let made = ["", "kv", "kv/deep", "new"].map(|p| mode(&own.join(p)));
        open(OpenOptions::new().append(true), &own.join("old")).unwrap();
        let opened = mode(&own.join("old"));
        for (path, left) in [("", 0o2750), ("kv", 0o755), ("kv/deep", 0o777), ("old", 0o666)] {
            set(&own.join(path), left);
        }
        close_all(&own);
        let closed = ["", "kv", "kv/deep", "old"].map(|p| mode(&own.join(p)));
        let above = (mode(&top), mode(&top.join("above")) & 0o055);
        let _ = std::fs::remove_dir_all(&top);
        assert_eq!(made, [0o700, 0o700, 0o700, 0o600]);
        assert_eq!(opened, 0o600);
        assert_eq!(closed, [0o2700, 0o700, 0o700, 0o600]);
        assert_eq!(above, (0o755, 0o055), "the operator's, and the umask's");
    }

    /// **Nothing outside is changed through a link**: one that is there, to a file or a directory; one put in a file's or a directory's place between its
    /// name being read and its being opened; and a file with a second name. The node's directory itself may be a link, and what it names
    /// is closed. Seen failing first, by the reviewer: each target was changed, a file made executable.
    #[test]
    fn no_mode_is_changed_through_a_link() {
        let top = top("links");
        let (volume, own, outside) = (top.join("volume"), top.join("node"), top.join("outside"));
        for d in [&volume, &outside, &outside.join("dir")] {
            std::fs::create_dir_all(d).unwrap();
            set(d, 0o2750);
        }
        symlink(&volume, &own).unwrap();
        for f in ["file", "twice", "dir/in", "swapped", "alone"] {
            left_open(&outside.join(f));
        }
        symlink(outside.join("file"), own.join("link")).unwrap();
        symlink(outside.join("dir"), own.join("dirlink")).unwrap();
        std::fs::hard_link(outside.join("twice"), own.join("twice")).unwrap();
        for f in ["swapped", "alone"] {
            left_open(&own.join(f));
        }
        std::fs::create_dir(own.join("swapped-dir")).unwrap();
        set(&own.join("swapped-dir"), 0o755);
        let swapped = std::rc::Rc::new(std::cell::Cell::new(0));
        BEFORE_OPEN.with(|h| {
            let (outside, swapped) = (outside.clone(), swapped.clone());
            *h.borrow_mut() = Some(Box::new(move |path| {
                let to = match path.file_name().unwrap().to_str().unwrap() {
                    "swapped" => { std::fs::remove_file(path).unwrap(); "swapped" }
                    "swapped-dir" => { std::fs::remove_dir(path).unwrap(); "dir" }
                    _ => return,
                };
                symlink(outside.join(to), path).unwrap();
                swapped.set(swapped.get() + 1);
            }));
        });
        close_all(&own);
        BEFORE_OPEN.with(|h| *h.borrow_mut() = None);
        let untouched = ["file", "twice", "dir/in", "swapped"].map(|f| mode(&outside.join(f)));
        let (dir, named, alone) = (mode(&outside.join("dir")), mode(&volume), mode(&volume.join("alone")));
        let _ = std::fs::remove_dir_all(&top);
        assert_eq!(swapped.get(), 2);
        assert_eq!((untouched, dir), ([0o644; 4], 0o2750));
        assert_eq!((named, alone), (0o2700, 0o600), "what the node's own directory names, and what is in it");
    }

    /// Files known by name are closed, and nothing else in a directory that is somebody else's.
    #[test]
    fn only_the_files_named_are_closed() {
        let top = top("named");
        for f in ["ours", "theirs"] {
            left_open(&top.join(f));
        }
        close_files(&top, |name| name == "ours");
        let seen = (mode(&top.join("ours")), mode(&top.join("theirs")), mode(&top));
        let _ = std::fs::remove_dir_all(&top);
        assert_eq!(seen, (0o600, 0o644, 0o755));
    }
}
