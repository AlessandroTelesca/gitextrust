//! Writing files so that nothing half written is ever found under their name.
//!
//! The approach of the settings save of `gitext-app` (`config.rs`).

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The file `path` stands for: where its chain of symlinks ends, which need not exist yet.
pub(crate) fn link_target(path: &Path) -> PathBuf {
    let mut path = path.to_owned();
    // As many as the kernel follows; a loop then fails when it is opened.
    for _ in 0..40 {
        let Ok(next) = fs::read_link(&path) else {
            break;
        };
        path = path.parent().unwrap_or(Path::new("")).join(next);
    }
    path
}

/// A new file beside `target` that becomes it with [`publish`](Self::publish), and is removed
/// if that never happens. A symlink stays one (its end is replaced) and the permissions of the
/// file that is replaced stay.
#[derive(Debug)]
pub(crate) struct Staged {
    target: PathBuf,
    temp: PathBuf,
    old: Option<fs::Permissions>,
}

impl Staged {
    /// Fails where a plain write would: `path` is a directory or read-only. A device or pipe is
    /// refused as well.
    pub(crate) fn new(path: &Path) -> io::Result<Staged> {
        static TEMP: AtomicUsize = AtomicUsize::new(0);
        let target = link_target(path);
        // A rename would replace a read-only file too: ask as a plain write would.
        let old = match fs::metadata(&target) {
            Ok(meta) if !meta.is_file() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} is not a file", target.display()),
                ));
            }
            Ok(meta) => {
                fs::OpenOptions::new().write(true).open(&target)?;
                Some(meta.permissions())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let mut name = OsString::from(".");
        name.push(target.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        name.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let temp = target.with_file_name(name);
        let _ = fs::remove_file(&temp);
        Ok(Staged { target, temp, old })
    }

    /// Where to write.
    pub(crate) fn path(&self) -> &Path {
        &self.temp
    }

    /// Puts the written file in place.
    pub(crate) fn publish(self) -> io::Result<()> {
        if let Some(old) = &self.old {
            fs::set_permissions(&self.temp, old.clone())?;
        }
        fs::rename(&self.temp, &self.target)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Gone already after `publish`.
        let _ = fs::remove_file(&self.temp);
    }
}

/// Gives `path` the contents `bytes` so that a write that fails leaves what was there.
/// Where no file can be made beside it, or it cannot be renamed over (a mount point of its
/// own), it is written in place.
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staged = Staged::new(path)?;
    let in_place = staged.target.clone();
    let existed = staged.old.is_some();
    let mut file = match fs::File::create_new(staged.path()) {
        Ok(file) => file,
        Err(e)
            if existed
                && matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                ) =>
        {
            return fs::write(in_place, bytes);
        }
        Err(e) => return Err(e),
    };
    file.write_all(bytes)?;
    drop(file);
    match staged.publish() {
        Err(e) if e.kind() == io::ErrorKind::ResourceBusy => fs::write(in_place, bytes),
        done => done,
    }
}
