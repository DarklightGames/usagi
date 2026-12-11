//! The game's packages, for completing objects' paths and hovering over
//! them: which packages there are, the groups and objects in each, and
//! which classes extend which.
//!
//! A game's packages are read once and kept, so that a key reads nothing
//! from disk. `Packages` never looks at the disk again on its own, and a
//! package that changes before its data is read can't be read, so the
//! library watches what it has read: the folders on the game's paths and
//! each package file it opened. When one changes (a build), it starts over
//! with a new `Packages`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use usagi_pkg::{ObjectRef, Package, Packages, Scope, native_class, package_name};
use usagi_runtime::game::Game;

use crate::completion::Context;

/// The most items offered at once. With more, the list is incomplete, and
/// the editor asks again as more is typed.
pub const LIMIT: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Package,
    Group,
    Object,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// As the package stores it.
    pub name: String,
    pub kind: ItemKind,
    /// The package's file name, or the object's class.
    pub detail: String,
    /// The groups an object is in below the path typed, as stored, joined
    /// with `.` (`Walls.Old`); empty for one directly in it.
    pub group: String,
    /// What to type for it after the path: its name, or with the groups
    /// it's in when another object of the class below the path has the same
    /// name.
    pub insert: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub items: Vec<Item>,
    /// Whether there were more than [`LIMIT`].
    pub incomplete: bool,
}

#[derive(Default)]
pub struct Library {
    /// By the game's `System` folder (and the mod's, for a mod).
    games: HashMap<(PathBuf, Option<PathBuf>), GameEntry>,
}

struct GameEntry {
    packages: Packages,
    /// Each package's file, by its name in lowercase.
    files: HashMap<String, PathBuf>,
    /// The folders on the game's paths and the package files read, with
    /// their modification times when they were first looked at.
    watched: HashMap<PathBuf, Option<SystemTime>>,
    /// The paths of each object's parent, in lowercase, by package name in
    /// lowercase: which exports are under which path.
    children: HashMap<String, Arc<HashMap<String, Vec<usize>>>>,
    /// The names of each class and its superclasses, in lowercase, by the
    /// class's path in lowercase.
    chains: HashMap<String, Arc<Vec<String>>>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl GameEntry {
    fn new(game: &Game) -> GameEntry {
        let packages = Packages::new(game.paths.clone());
        let files = (packages.available().into_iter())
            .map(|path| (package_name(&path).to_lowercase(), path))
            .collect();
        let watched = (game.paths.iter())
            .map(|p| (p.dir.clone(), modified(&p.dir)))
            .collect();
        GameEntry {
            packages,
            files,
            watched,
            children: HashMap::new(),
            chains: HashMap::new(),
        }
    }

    fn is_current(&self) -> bool {
        self.watched
            .iter()
            .all(|(path, time)| modified(path) == *time)
    }

    fn package(&mut self, name: &str) -> Option<Arc<Package>> {
        self.files.get(&name.to_lowercase())?;
        self.watch(name);
        self.packages.get(name)
    }

    /// Watches the file of the package `name` from now on.
    fn watch(&mut self, name: &str) {
        if let Some(file) = self.files.get(&name.to_lowercase()) {
            let time = modified(file);
            self.watched.entry(file.clone()).or_insert(time);
        }
    }

    /// The exports under each path in `package`.
    fn children(&mut self, package: &Package) -> Arc<HashMap<String, Vec<usize>>> {
        let key = package.name.to_lowercase();
        if let Some(children) = self.children.get(&key) {
            return children.clone();
        }
        let mut children: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, export) in package.exports().iter().enumerate() {
            let parent = package.path(export.outer).unwrap_or_default();
            children.entry(parent.to_lowercase()).or_default().push(i);
        }
        let children = Arc::new(children);
        self.children.insert(key, children.clone());
        children
    }

    /// The names of the class at `path` and its superclasses, nearest
    /// first, in lowercase. It ends early where a class can't be read.
    fn chain(&mut self, path: &str) -> Arc<Vec<String>> {
        let key = path.to_lowercase();
        if let Some(chain) = self.chains.get(&key) {
            return chain.clone();
        }
        let mut names = Vec::new();
        let mut current = Some(path.to_string());
        while let Some(path) = current.take() {
            let name = path.rsplit('.').next().unwrap_or(&path).to_lowercase();
            if names.contains(&name) {
                break;
            }
            names.push(name);
            current = match self.packages.class_scope(&path) {
                Some(scope) => {
                    self.watch(&scope.package.name);
                    match self.packages.superclass(&scope) {
                        Some(Some(parent)) => {
                            parent.package.full_path(ObjectRef::Export(parent.export))
                        }
                        _ => None,
                    }
                }
                None => native_class(&path).and_then(|c| c.superclass.map(str::to_string)),
            };
        }
        let chain = Arc::new(names);
        self.chains.insert(key, chain.clone());
        chain
    }
}

/// A search path as the game's `.ini` writes it, relative to the game's
/// folder: `Textures/*.utx`.
fn search_path(root: &Path, dir: &Path, extension: &str) -> String {
    // `System/../Textures`, without the `..`.
    let mut normal = PathBuf::new();
    for component in dir.components() {
        match component {
            std::path::Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    let Ok(relative) = normal.strip_prefix(root) else {
        return format!(
            "{}/*{extension}",
            normal.display().to_string().replace('\\', "/")
        );
    };
    let mut parts: Vec<String> = (relative.components())
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.push(format!("*{extension}"));
    parts.join("/")
}

/// The game the folder `dir` is in. Outside a mod's folder, that's the mod
/// the configuration builds by default (`[build] mod`), as `usagi build`
/// takes it, if it has one: a mod's source packages are in the game's folder.
pub(crate) fn find_game(dir: &Path) -> Option<Game> {
    let game = Game::find(dir)?;
    if game.mod_root.is_some() {
        return Some(game);
    }
    let modded = usagi_config::find(dir)
        .and_then(|path| usagi_config::load(Some(&path), false, dir).ok())
        .and_then(|config| {
            let name = config.file.build.mod_name.clone()?;
            Game::find(&usagi_config::game_root(&config).join(name))
        });
    Some(modded.unwrap_or(game))
}

impl Library {
    /// The game the folder `dir` is in, and its packages, read again if
    /// they changed. An error says why there's none.
    fn game(&mut self, dir: &Path) -> Result<(Game, &mut GameEntry), String> {
        let game = find_game(dir).ok_or_else(|| {
            format!(
                "{} isn't in a game (no System/Default.ini above it)",
                dir.display()
            )
        })?;
        let key = (game.system.clone(), game.mod_root.clone());
        if self
            .games
            .get(&key)
            .is_some_and(|entry| !entry.is_current())
        {
            self.games.remove(&key);
        }
        let entry = self
            .games
            .entry(key)
            .or_insert_with(|| GameEntry::new(&game));
        Ok((game, entry))
    }

    /// The objects a reference of class `class` to `path` can stand for,
    /// as UCC finds them (`Packages::objects_named`), in the game the
    /// folder `dir` is in, with the game's packages; `None` if there's no
    /// game, or no such package.
    pub fn objects(
        &mut self,
        dir: &Path,
        class: &str,
        path: &str,
    ) -> Option<(Vec<Scope>, &Packages)> {
        let (_, entry) = self.game(dir).ok()?;
        let package_name = path.split('.').next().unwrap_or_default();
        let package = entry.package(package_name)?;
        let index = entry.packages.export_index(package_name)?;
        let found = entry.packages.objects_named(class, path)?;
        let scopes = (found.iter())
            .filter_map(|full| index.by_path.get(&full.to_lowercase()))
            .map(|&export| Scope {
                package: Arc::clone(&package),
                export,
            })
            .collect();
        Some((scopes, &entry.packages))
    }

    /// What can be typed at `context`, in the game the folder `dir` is in.
    /// An error says why there's nothing to offer.
    pub fn complete(&mut self, dir: &Path, context: &Context) -> Result<Found, String> {
        let (game, entry) = self.game(dir)?;
        let class = context.class.to_lowercase();
        let partial = context.partial.to_lowercase();
        let mut items = Vec::new();
        let mut more = false;
        let mut offer = |item: Item| {
            if !item.name.to_lowercase().starts_with(&partial) {
                return;
            }
            if items.len() < LIMIT {
                items.push(item);
            } else {
                more = true;
            }
        };
        let Some(package_name) = context.path.first() else {
            // A class is only in a script package.
            let mut packages: Vec<_> = entry.files.values().collect();
            packages.sort();
            for file in packages {
                let script = file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("u"));
                if class == "class" && !script {
                    continue;
                }
                let name = usagi_pkg::package_name(file);
                offer(Item {
                    insert: name.clone(),
                    name,
                    group: String::new(),
                    kind: ItemKind::Package,
                    detail: file
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                });
            }
            return Ok(Found {
                items,
                incomplete: more,
            });
        };
        let package = entry.package(package_name).ok_or_else(|| {
            let dirs: Vec<String> = (game.paths.iter())
                .map(|p| search_path(&game.root, &p.dir, &p.extension))
                .collect();
            format!(
                "no package named {package_name} on the game's paths ({})",
                dirs.join(", ")
            )
        })?;
        // Below the path, at any depth: its own groups, and every object of
        // the class. UCC finds an object literal in any package
        // (`StaticFindObject(Type, ANY_PACKAGE, ...)`,
        // `Editor/Src/UnScrCom.cpp`), where `Pkg.Name` is also any object
        // named `Name` in a group of `Pkg` (`StaticFindObjectFast`,
        // `Core/Src/UnObj.cpp`), so its groups needn't be typed.
        let parent = context.path[1..].join(".").to_lowercase();
        let below = |key: &str| {
            parent.is_empty()
                || key == parent
                || key
                    .strip_prefix(&parent)
                    .is_some_and(|r| r.starts_with('.'))
        };
        let children = entry.children(&package);
        let mut keys: Vec<&String> = children.keys().filter(|k| below(k)).collect();
        keys.sort();
        let mut groups = Vec::new();
        let mut objects = Vec::new();
        for key in keys {
            for &i in &children[key] {
                let export = &package.exports()[i];
                let name = package
                    .object_name(ObjectRef::Export(i))
                    .unwrap_or_default()
                    .to_string();
                let class_name = package.class_name(export).to_string();
                if class_name.eq_ignore_ascii_case("Package") {
                    if *key == parent {
                        groups.push(Item {
                            insert: name.clone(),
                            name,
                            kind: ItemKind::Group,
                            detail: class_name,
                            group: String::new(),
                        });
                    }
                    continue;
                }
                // `class'...'` is any class; any other, that class and
                // those that extend it.
                let matches = match package.full_path(export.class) {
                    None => class == "class",
                    Some(path) => entry.chain(&path).contains(&class),
                };
                if !matches {
                    continue;
                }
                // The groups it's in below the path, as stored.
                let outer = package.path(export.outer).unwrap_or_default();
                let skip = if parent.is_empty() {
                    0
                } else {
                    (parent.len() + 1).min(outer.len())
                };
                objects.push(Item {
                    insert: name.clone(),
                    name,
                    kind: ItemKind::Object,
                    detail: class_name,
                    group: outer[skip..].to_string(),
                });
            }
        }
        // A name that two objects below the path have needs its groups.
        let mut counts: HashMap<String, usize> = HashMap::new();
        for object in &objects {
            *counts.entry(object.name.to_lowercase()).or_default() += 1;
        }
        for object in &mut objects {
            if counts[&object.name.to_lowercase()] > 1 && !object.group.is_empty() {
                object.insert = format!("{}.{}", object.group, object.name);
            }
        }
        groups.sort_by_key(|g| g.name.to_lowercase());
        objects.sort_by_key(|o| (o.name.to_lowercase(), o.group.to_lowercase()));
        for item in groups.into_iter().chain(objects) {
            offer(item);
        }
        Ok(Found {
            items,
            incomplete: more,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
