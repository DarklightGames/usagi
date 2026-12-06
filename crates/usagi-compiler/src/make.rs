//! Compiling a package from its `Classes` folder, as `ucc make` does it:
//! the sources in UCC's order, the config UCC read, and the packages before
//! it in `EditPackages`. Used by `usagi-compile` and `usagi build`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use usagi_core::source::decode;
use usagi_runtime::Game;
use usagi_runtime::ini::Ini;

use crate::{Builder, Source};

/// The packages `ucc make` had loaded before it stopped loading config
/// (`GUglyHackFlags |= 64`, `Editor/Src/UMakeCommandlet.cpp:48`): only their
/// classes read their config properties from the `.ini` files.
const CONFIG_PACKAGES: [&str; 4] = ["core", "engine", "editor", "unrealed"];

/// What compiling the packages of one `EditPackages` list has in common.
pub struct Make<'a> {
    pub game: &'a Game,
    /// `EditPackages`, in order.
    pub edit_packages: &'a [String],
    /// The `.ini` UCC reads, and the user's.
    pub system_ini: &'a Ini,
    pub user_ini: Option<&'a Ini>,
    /// Leave out what can't be resolved, instead of failing.
    pub lenient: bool,
    /// Dumps of UCC's global tables (see `Builder::with_global_tables`).
    pub global_order: Vec<String>,
    pub global_names: Vec<String>,
    pub global_objects: Vec<String>,
    /// The packages read so far, kept for the next package to compile, as
    /// UCC keeps them loaded from one package to the next; with the folder
    /// the compiled packages are written to, which comes first on its
    /// paths.
    loaded: std::sync::Mutex<Option<(PathBuf, Arc<usagi_pkg::Packages>)>>,
}

impl<'a> Make<'a> {
    /// Compiling the packages of `edit_packages` for `game`, with the
    /// `.ini` files UCC reads.
    pub fn new(
        game: &'a Game,
        edit_packages: &'a [String],
        system_ini: &'a Ini,
        user_ini: Option<&'a Ini>,
    ) -> Self {
        Make {
            game,
            edit_packages,
            system_ini,
            user_ini,
            lenient: false,
            global_order: Vec::new(),
            global_names: Vec::new(),
            global_objects: Vec::new(),
            loaded: std::sync::Mutex::default(),
        }
    }

    /// The packages, read from the game's paths with `out` first, shared
    /// by every package compiled into `out`.
    fn packages(&self, out: &Path) -> Arc<usagi_pkg::Packages> {
        let mut loaded = self.loaded.lock().expect("the packages");
        if let Some((dir, packages)) = &*loaded
            && dir == out
        {
            return Arc::clone(packages);
        }
        let mut paths = self.game.paths.clone();
        paths.insert(
            0,
            usagi_pkg::SearchPath {
                dir: out.to_path_buf(),
                extension: ".u".into(),
            },
        );
        let packages = Arc::new(usagi_pkg::Packages::new(paths));
        *loaded = Some((out.to_path_buf(), Arc::clone(&packages)));
        packages
    }

    /// Compiles package `name`, whose sources are in `classes`, and writes
    /// `<out>/<name>.u`, which later packages find first. `warn` gets what
    /// the sources do that is ignored, and `progress` the lines UCC prints
    /// for each class (`Builder::with_progress`). Returns the file.
    ///
    /// # Errors
    ///
    /// A message with the source file, if one has an `#exec` other than
    /// `OBJ LOAD FILE=`, can't be parsed, or the package can't be built.
    pub fn package(
        &self,
        name: &str,
        classes: &Path,
        out: &Path,
        warn: &mut dyn FnMut(String),
        progress: &mut dyn FnMut(&str),
    ) -> Result<PathBuf, String> {
        let index = self
            .edit_packages
            .iter()
            .position(|p| p.eq_ignore_ascii_case(name))
            .unwrap_or(self.edit_packages.len());
        let mut files = Vec::new();
        source_files(classes, &mut files);
        let precedences = usagi_core::Precedences::stock();
        // Each file read and parsed on its own, all at once; what they say
        // is said in their order.
        use rayon::prelude::*;
        let parsed: Vec<(Vec<String>, Result<Source, String>)> = files
            .par_iter()
            .map(|file| {
                let mut warnings = Vec::new();
                let source = (|| {
                    let bytes =
                        std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
                    let text = decode(&bytes);
                    check_execs(file, &text, &mut |w| warnings.push(w))?;
                    let program = usagi_core::parse_program_with_precedences(
                        &text,
                        &Default::default(),
                        &precedences,
                    )
                    .map_err(|e| format!("{}: {e:?}", file.display()))?
                    .program;
                    Ok(Source { text, program })
                })();
                (warnings, source)
            })
            .collect();
        let mut sources = Vec::new();
        for (warnings, source) in parsed {
            for warning in warnings {
                warn(warning);
            }
            sources.push(source?);
        }
        let visible: Vec<String> = self.edit_packages[..index].to_vec();
        let config_packages: Vec<String> = visible
            .iter()
            .filter(|p| CONFIG_PACKAGES.contains(&p.to_lowercase().as_str()))
            .cloned()
            .collect();
        // Compiled packages go first on the search path, so later ones see them.
        let packages = self.packages(out);
        let mut builder = Builder::new(Arc::clone(&packages), name, visible)
            .map_err(|e| format!("{name}: {e}"))?
            .with_global_order(self.global_order.clone())
            .with_global_tables(self.global_names.clone(), self.global_objects.clone())
            .with_config(
                Some(self.system_ini.clone()),
                self.user_ini.cloned(),
                config_packages,
            )
            .with_progress(progress);
        if self.lenient {
            builder = builder.lenient();
        }
        let editor = builder
            .build(&sources)
            .map_err(|e| format!("{name}: {e}"))?;
        let bytes = editor
            .to_bytes(&packages)
            .map_err(|e| format!("{name}: {e}"))?;
        let file = out.join(format!("{name}.u"));
        std::fs::write(&file, &bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        // The later packages see it as it was written, as they would read
        // it from the file.
        let mut written =
            usagi_pkg::Package::from_bytes(&bytes).map_err(|e| format!("{name}: {e}"))?;
        written.name = name.to_string();
        packages.add(written);
        Ok(file)
    }
}

/// A folder's `.uc` files, and those of the folders in it, in the order UCC
/// imports them: `FindFiles` under Wine lists a folder's files sorted by
/// name with case folded to upper case.
fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            source_files(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("uc"))
        {
            out.push(path);
        }
    }
    out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
}

/// Warns about `#exec OBJ LOAD FILE=...`, which isn't needed here, and fails
/// on any other `#exec`.
fn check_execs(path: &Path, text: &str, warn: &mut dyn FnMut(String)) -> Result<(), String> {
    for (number, line) in text.lines().enumerate() {
        let line = line.trim_start();
        let Some(exec) = line.get(..5).filter(|s| s.eq_ignore_ascii_case("#exec")) else {
            continue;
        };
        let command = line[exec.len()..].trim().to_ascii_uppercase();
        let line = line.trim_end();
        if command.starts_with("OBJ LOAD FILE=") {
            warn(format!(
                "{}:{}: warning: ignoring `{line}`: packages are found without it",
                path.display(),
                number + 1
            ));
        } else {
            return Err(format!(
                "{}:{}: error: `{line}` isn't supported (only `#exec OBJ LOAD FILE=` is, and it's ignored)",
                path.display(),
                number + 1
            ));
        }
    }
    Ok(())
}
