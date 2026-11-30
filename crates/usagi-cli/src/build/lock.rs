//! The build lock: one build at a time in a game directory.
//!
//! Builds of different mods share the game directory (UCC writes every
//! package it compiles to `<root>/System`), so the lock is the game
//! directory's: an OS lock (`flock`, or `LockFileEx` on Windows) on
//! `<root>/.usagi-build.lock`. The system releases it when the process ends,
//! however it ends, so a lock file left behind holds nothing, and the next
//! build takes it. The file is never deleted: if it were, one build could lock
//! the old file and another a new one, and both would run.
//!
//! While a build holds the lock, the file says which build it is (`pid=`,
//! `started=` in seconds since the Unix epoch, and `mod=` for a mod), for the
//! builds waiting for it. On Windows, the lock keeps them from reading it.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LOCK_FILE_NAME: &str = ".usagi-build.lock";

/// The build lock, held until it's dropped.
pub struct BuildLock {
    /// `None` when the build went ahead without it (`--break-lock`).
    file: Option<File>,
}

impl Drop for BuildLock {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            // So that the file left behind names no build. The lock is released
            // when the file is closed, whether or not this succeeds.
            let _ = file.set_len(0);
        }
    }
}

/// Takes the build lock of the game directory `root`, waiting for the build
/// that holds it (and telling `notify` so) unless `break_lock`, which goes
/// ahead without it.
pub fn acquire(
    root: &Path,
    mod_name: Option<&str>,
    break_lock: bool,
    notify: &mut dyn FnMut(&str),
) -> Result<BuildLock, String> {
    let path = root.join(LOCK_FILE_NAME);
    let error = |e: io::Error| format!("{}: {}", path.display(), e);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(error)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            let holder = holder(&mut file);
            if break_lock {
                notify(&format!(
                    "warning: building without the build lock, held by another build{}; \
                     the two builds may overwrite each other's files",
                    holder
                ));
                return Ok(BuildLock { file: None });
            }
            notify(&format!(
                "waiting for another build in {} to finish{}...",
                root.display(),
                holder
            ));
            file.lock().map_err(error)?;
        }
        Err(TryLockError::Error(e)) if break_lock => {
            notify(&format!(
                "warning: building without the build lock: {}",
                error(e)
            ));
            return Ok(BuildLock { file: None });
        }
        Err(TryLockError::Error(e)) => {
            return Err(format!(
                "{} (--break-lock builds without the lock)",
                error(e)
            ));
        }
    }
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut record = format!("pid={}\nstarted={}\n", std::process::id(), started);
    if let Some(mod_name) = mod_name {
        record.push_str(&format!("mod={}\n", mod_name));
    }
    file.set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| file.write_all(record.as_bytes()))
        .map_err(error)?;
    Ok(BuildLock { file: Some(file) })
}

/// What the lock file says about the build holding it, as ` (pid 1234, mod
/// MyMod, started 5m ago)`, or nothing if it can't be read.
fn holder(file: &mut File) -> String {
    let mut text = String::new();
    if file
        .rewind()
        .and_then(|()| file.read_to_string(&mut text))
        .is_err()
    {
        return String::new();
    }
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
    };
    let mut parts = Vec::new();
    if let Some(pid) = value("pid") {
        parts.push(format!("pid {}", pid));
    }
    if let Some(mod_name) = value("mod") {
        parts.push(format!("mod {}", mod_name));
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Some(started) = value("started").and_then(|s| s.parse::<u64>().ok()) {
        parts.push(format!(
            "started {} ago",
            elapsed(now.saturating_sub(started))
        ));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

fn elapsed(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{}s", seconds),
        60..3600 => format!("{}m", seconds / 60),
        _ => format!("{}h{}m", seconds / 3600, seconds % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_times() {
        assert_eq!(elapsed(5), "5s");
        assert_eq!(elapsed(125), "2m");
        assert_eq!(elapsed(3600 * 2 + 60 * 3 + 4), "2h3m");
    }

    #[test]
    fn a_lock_file_left_behind_holds_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(LOCK_FILE_NAME);
        std::fs::write(&path, "pid=1\nstarted=0\n").unwrap();
        let mut notes = Vec::new();
        let lock = acquire(dir.path(), Some("Mod"), false, &mut |m| {
            notes.push(m.to_string())
        })
        .unwrap();
        assert!(notes.is_empty(), "{:?}", notes);
        let record = std::fs::read_to_string(&path);
        // On Windows, the lock keeps others from reading the file.
        if cfg!(unix) {
            let record = record.unwrap();
            assert!(
                record.starts_with(&format!("pid={}\n", std::process::id())),
                "{}",
                record
            );
            assert!(record.ends_with("mod=Mod\n"), "{}", record);
        }
        drop(lock);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn a_held_lock_can_be_broken() {
        let dir = tempfile::TempDir::new().unwrap();
        let held = acquire(dir.path(), None, false, &mut |_| {}).unwrap();
        let mut notes = Vec::new();
        let broken = acquire(dir.path(), None, true, &mut |m| notes.push(m.to_string())).unwrap();
        assert!(broken.file.is_none());
        assert_eq!(notes.len(), 1);
        assert!(notes[0].starts_with("warning: building without the build lock"));
        if cfg!(unix) {
            let pid = format!("(pid {}, started ", std::process::id());
            assert!(notes[0].contains(&pid), "{}", notes[0]);
        }
        drop(broken);
        drop(held);
    }
}
