//! What the log asks of a disk: few operations, so that a test can stand in for one that fails or loses power.
//!
//! The real one goes through the replay seam for every effect made while a store runs (`sim_seam::fs_blocking`). What is done
//! once, while a store is opened, does not: a recording begins from the files as they are.

use crate::{owner_only, sim_seam};
use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::sync::Arc;

/// The files of one log's directory, by name.
pub(super) trait Disk: Send + Sync {
    fn list(&self) -> io::Result<Vec<String>>;
    /// A new empty file, in the place of one that has the name.
    fn create(&self, name: &str) -> io::Result<Arc<dyn DiskFile>>;
    fn open(&self, name: &str) -> io::Result<Arc<dyn DiskFile>>;
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    fn remove(&self, name: &str) -> io::Result<()>;
    /// Make every name given, changed and removed so far last through a power loss.
    fn sync_names(&self) -> io::Result<()>;
}

pub(super) trait DiskFile: Send + Sync {
    fn len(&self) -> io::Result<u64>;
    /// Fill `buf` from `at` on; an error if the file ends before that.
    fn read(&self, at: u64, buf: &mut [u8]) -> io::Result<()>;
    /// Write behind the last byte. On an error some of `bytes` may be there.
    fn append(&self, bytes: &[u8]) -> io::Result<()>;
    /// Make all that is written last through a power loss.
    fn sync(&self) -> io::Result<()>;
    fn cut(&self, len: u64) -> io::Result<()>;
}

/// A directory on the machine's disk. `stream` names it to the replay seam.
pub(super) struct RealDisk {
    pub dir: PathBuf,
    pub stream: String,
}

struct RealFile {
    file: File,
    stream: String,
}

impl RealDisk {
    fn file(&self, name: &str, options: &mut OpenOptions) -> io::Result<Arc<dyn DiskFile>> {
        // for its owner alone, whatever the umask and whoever made it
        let file = owner_only::open(options.read(true).append(true), &self.dir.join(name))?;
        Ok(Arc::new(RealFile { file, stream: format!("{}/{name}", self.stream) }))
    }
}

impl Disk for RealDisk {
    fn list(&self) -> io::Result<Vec<String>> {
        std::fs::read_dir(&self.dir)?.map(|e| Ok(e?.file_name().to_string_lossy().into_owned())).collect()
    }

    fn create(&self, name: &str) -> io::Result<Arc<dyn DiskFile>> {
        let mut made = None;
        sim_seam::fs_blocking(&self.stream, "create", name.as_bytes(), false, || {
            let file = self.dir.join(name);
            // `truncate` does not go with `append`
            owner_only::create(&file)?;
            made = Some(self.file(name, &mut OpenOptions::new())?);
            Ok(())
        })?;
        made.ok_or_else(|| io::Error::other("a file was made and is not there"))
    }

    fn open(&self, name: &str) -> io::Result<Arc<dyn DiskFile>> {
        self.file(name, &mut OpenOptions::new())
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        sim_seam::fs_blocking(&self.stream, "rename", format!("{from}->{to}").as_bytes(), false, || std::fs::rename(self.dir.join(from), self.dir.join(to)))
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        sim_seam::fs_blocking(&self.stream, "remove", name.as_bytes(), false, || std::fs::remove_file(self.dir.join(name)))
    }

    fn sync_names(&self) -> io::Result<()> {
        sim_seam::fs_blocking(&self.stream, "sync_dir", &[], true, || crate::sync_parent_dir(&self.dir.join("any")))
    }
}

impl DiskFile for RealFile {
    fn len(&self) -> io::Result<u64> {
        Ok(self.file.metadata()?.len())
    }

    #[cfg(unix)]
    fn read(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(&self.file, buf, at)
    }

    #[cfg(windows)]
    fn read(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            match std::os::windows::fs::FileExt::seek_read(&self.file, &mut buf[done..], at + done as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(())
    }

    fn append(&self, bytes: &[u8]) -> io::Result<()> {
        sim_seam::fs_blocking(&self.stream, "write_all", bytes, false, || (&self.file).write_all(bytes))
    }

    fn sync(&self) -> io::Result<()> {
        sim_seam::fs_blocking(&self.stream, "sync_data", &[], true, || self.file.sync_data())
    }

    fn cut(&self, len: u64) -> io::Result<()> {
        sim_seam::fs_blocking(&self.stream, "set_len", &len.to_le_bytes(), false, || self.file.set_len(len))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A log's file is its user's alone to read. Seen failing first: 0644.
    #[test]
    fn a_logs_file_is_its_users_alone_to_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = std::env::temp_dir().join(format!("ledger-modes-{}", std::process::id()));
        owner_only::create_dir_all(&dir).unwrap();
        let disk = RealDisk { dir: dir.clone(), stream: "test/modes".into() };
        drop(disk.create("a").unwrap());
        let made = mode(&dir.join("a"));
        std::fs::set_permissions(dir.join("a"), std::fs::Permissions::from_mode(0o644)).unwrap();
        drop(disk.open("a").unwrap());
        let opened = mode(&dir.join("a"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((made, opened), (0o600, 0o600));
    }
}
