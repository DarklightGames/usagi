//! Finding a game's folders and where it looks for packages: the `Paths`
//! of its `System/Default.ini`, changed by a mod's, as UCC changes them.

use std::fs;
use std::path::{Path, PathBuf};

use usagi_pkg::{Packages, SearchPath};

use crate::ini::{self, Ini, Op};

/// A game, or a mod of one: its folders, and where it looks for packages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    /// The game's folder: the one with `System/Default.ini`.
    pub root: PathBuf,
    /// The mod's folder, inside the game's, if it's a mod.
    pub mod_root: Option<PathBuf>,
    /// The game's `System` folder, which `Paths` are relative to.
    pub system: PathBuf,
    /// Its `Paths`, in order.
    pub paths: Vec<SearchPath>,
}

impl Game {
    /// The game or mod that `dir` is, or is in: the nearest folder, `dir`
    /// or one of its parents, with a `System/Default.ini`. For a mod (such a
    /// folder inside a game's), the mod's `Default.ini` changes the game's
    /// `Paths` with `+Paths` and `-Paths`, as UCC does when it makes the
    /// mod's configuration. `None` if there's no such folder, or its
    /// `Default.ini` can't be read.
    pub fn find(dir: &Path) -> Option<Game> {
        let dir = std::path::absolute(dir).ok()?;
        let (root, own_system, own_ini) = dir.ancestors().find_map(default_ini)?;
        let own = Ini::read(&own_ini).ok()?;
        let (game_root, mod_root, system, paths) = match root.parent().and_then(default_ini) {
            Some((game_root, system, game_ini)) => {
                let game = Ini::read(&game_ini).ok()?;
                let entries: Vec<_> = own
                    .entries("Core.System")
                    .into_iter()
                    .filter(|e| e.key.eq_ignore_ascii_case("Paths"))
                    .collect();
                let base = game.values("Core.System", "Paths", Op::Set);
                (game_root, Some(root), system, ini::apply(&base, &entries))
            }
            None => (
                root,
                None,
                own_system,
                own.values("Core.System", "Paths", Op::Set),
            ),
        };
        let paths = paths
            .iter()
            .map(|pattern| SearchPath::from_pattern(&system, pattern))
            .collect();
        Some(Game {
            root: game_root,
            mod_root,
            system,
            paths,
        })
    }

    /// The game's name: its folder's, or its mod's.
    pub fn name(&self) -> String {
        let folder = self.mod_root.as_deref().unwrap_or(&self.root);
        folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The game's packages, found by its `Paths`.
    pub fn packages(&self) -> Packages {
        Packages::new(self.paths.clone())
    }
}

/// Where the game that `file` is in looks for packages (see
/// [`Game::find`]). Empty if `file` isn't in a game's folder.
pub fn search_paths(file: &Path) -> Vec<SearchPath> {
    std::path::absolute(file)
        .ok()
        .and_then(|file| Game::find(file.parent()?))
        .map(|game| game.paths)
        .unwrap_or_default()
}

/// `dir`, its `System` folder and its `System/Default.ini`, if it has one.
fn default_ini(dir: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let system = find_ci(dir, "System")?;
    let ini = find_ci(&system, "Default.ini")?;
    ini.is_file().then(|| (dir.to_path_buf(), system, ini))
}

/// The entry of `dir` named `name` in any case, as Windows would find it:
/// the one in exactly that case if there's one, or else the first. `None`
/// if there's none.
pub fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    let Ok(entries) = fs::read_dir(dir) else {
        return exact.exists().then_some(exact);
    };
    let mut found = None;
    for entry in entries.flatten() {
        let entry_name = entry.file_name();
        match entry_name.to_str() {
            Some(n) if n == name => return Some(exact),
            Some(n) if found.is_none() && n.eq_ignore_ascii_case(name) => {
                found = Some(entry.path())
            }
            _ => {}
        }
    }
    found.or_else(|| exact.exists().then_some(exact))
}
