//! The games' compiled packages, as the project lints read them (C022's
//! class names, S025's and C026's objects), read again when they change.
//!
//! `Packages` never looks at the disk again on its own, so every package
//! file on the game's paths, and their folders, are watched by their
//! modification times. They're checked before each run of the lints, and
//! every so often ([`POLL`]), so that open documents are linted again when a
//! package is saved without one of them being edited.

use std::collections::{HashMap, HashSet};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Duration;

use usagi_pkg::Packages;

use crate::times::Times;

/// How often the packages are checked for changes. A change is acted on
/// once two checks in a row find the same, so within two or three of these.
pub const POLL: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 1500 });

/// A game's packages, and the names of the classes they declare, in
/// lowercase.
type Read = (Packages, HashSet<String>);

struct Entry {
    /// `None` if the game can't be found, or its packages can't be read.
    read: Option<Read>,
    times: Times,
    /// Whether these replaced packages that had changed, so that documents
    /// linted against the old ones have to be linted again.
    replaced: bool,
    /// The times the last check found, if they weren't `times`: the change
    /// is over once the next check finds the same.
    pending: Option<Times>,
}

/// By the game's folder (`Settings::game_dir`).
#[derive(Default)]
pub struct Compiled(HashMap<PathBuf, Entry>);

/// The packages of the game at `dir` and their times, before any is read.
fn find(dir: &Path) -> Option<(Packages, Times)> {
    let game = usagi_runtime::Game::find(dir)?;
    let mut times = Times::of_folders(&game.paths);
    let packages = Packages::new(game.paths);
    for file in packages.available() {
        times.watch(&file);
    }
    Some((packages, times))
}

impl Entry {
    fn new(dir: &Path, replaced: bool) -> Entry {
        let (read, times) = match find(dir) {
            Some((packages, times)) => {
                // A malformed package may panic.
                let names =
                    panic::catch_unwind(AssertUnwindSafe(|| usagi_runtime::class_names(&packages)));
                (names.ok().map(|names| (packages, names)), times)
            }
            None => (None, Times::default()),
        };
        Entry {
            read,
            times,
            replaced,
            pending: None,
        }
    }
}

impl Compiled {
    /// The packages of the game at `dir`, read again if they changed.
    pub fn get(&mut self, dir: &Path) -> Option<&Read> {
        if self.0.get(dir).is_none_or(|e| !e.times.is_current()) {
            self.reload(dir);
        }
        self.0.get(dir)?.read.as_ref()
    }

    /// Reads the packages of the game at `dir` again.
    pub fn reload(&mut self, dir: &Path) {
        // Reading the same files again isn't a change: a package that always
        // panics would otherwise have the documents linted without end.
        let replaced = (self.0.get(dir)).is_some_and(|e| e.replaced || !e.times.is_current());
        self.0.insert(dir.to_path_buf(), Entry::new(dir, replaced));
    }

    /// Whether any game's packages changed since documents were linted
    /// against them, and have stopped changing (one may be found while it's
    /// being written). Those are forgotten, to be read again when a document
    /// is next linted.
    pub fn poll(&mut self) -> bool {
        let before = self.0.len();
        self.0.retain(|dir, entry| {
            if !entry.replaced && entry.times.is_current() {
                entry.pending = None;
                return true;
            }
            let now = find(dir).map(|(_, times)| times).unwrap_or_default();
            let settled = entry.pending.as_ref() == Some(&now);
            entry.pending = Some(now);
            !settled
        });
        self.0.len() != before
    }
}

#[cfg(test)]
mod tests;
