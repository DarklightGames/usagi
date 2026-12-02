//! The game the TUI shows: its packages, its classes and their defaults, all
//! through the runtime.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use usagi_runtime::usagi_pkg::{ObjectRef, Package, Packages, Scope};
use usagi_runtime::{ClassIndex, CompiledClasses, Defaults, Game};

/// A game, read as it's needed.
pub struct Data {
    pub game: Game,
    pub classes: Arc<CompiledClasses>,
    pub defaults: Defaults<Arc<CompiledClasses>>,
    /// Every package file on the game's paths, in order.
    pub files: Vec<PathBuf>,
    /// Built the first time it's asked for.
    index: OnceLock<ClassIndex>,
}

impl Data {
    pub fn new(game: Game) -> Data {
        let packages = Arc::new(game.packages());
        let files = packages.available();
        let classes = Arc::new(CompiledClasses::new(packages));
        Data {
            game,
            defaults: Defaults::new(Arc::clone(&classes)),
            classes,
            files,
            index: OnceLock::new(),
        }
    }

    pub fn packages(&self) -> &Packages {
        self.classes.packages()
    }

    /// Every class in the game's script packages.
    pub fn index(&self) -> &ClassIndex {
        self.index
            .get_or_init(|| ClassIndex::of_scripts(self.packages()))
    }

    /// The object at `path` (`Package.Group.Name`, in any case).
    pub fn find(&self, path: &str) -> Option<Scope> {
        let package_name = path.split('.').next()?;
        let package = self.packages().get(package_name)?;
        let export = find_export(&package, path)?;
        Some(Scope { package, export })
    }
}

/// The export of `package` at `path` (`Package.Group.Name`, in any case).
pub fn find_export(package: &Package, path: &str) -> Option<usize> {
    (0..package.exports().len()).find(|&e| {
        package
            .full_path(ObjectRef::Export(e))
            .is_some_and(|p| p.eq_ignore_ascii_case(path))
    })
}

/// The path of an export's class (`Engine.Texture`); `Core.Class` for a
/// class.
pub fn class_path(package: &Package, export: usize) -> String {
    match package.exports()[export].class {
        ObjectRef::Null => "Core.Class".to_string(),
        class => package.full_path(class).unwrap_or_default(),
    }
}
