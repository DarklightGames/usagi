//! Files and folders watched by their modification times, to know when what
//! was read from them is out of date.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use usagi_pkg::SearchPath;

use crate::classes::modified;

/// The modification times of files and folders when they were first watched.
/// One that changes its time at all, or goes away, is out of date: its size
/// says nothing, as an edited package is often as long as it was.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Times(HashMap<PathBuf, Option<SystemTime>>);

impl Times {
    /// Watches the folders of `paths`: their times change when a file is
    /// added, renamed or deleted.
    pub fn of_folders(paths: &[SearchPath]) -> Times {
        let mut times = Times::default();
        for path in paths {
            times.watch(&path.dir);
        }
        times
    }

    /// Watches `path` from now on, unless it is already. Call this before
    /// reading it, so that a change in between is noticed.
    pub fn watch(&mut self, path: &Path) {
        if !self.0.contains_key(path) {
            self.0.insert(path.to_path_buf(), modified(path));
        }
    }

    /// Whether nothing watched has changed.
    pub fn is_current(&self) -> bool {
        self.0.iter().all(|(path, time)| modified(path) == *time)
    }
}
