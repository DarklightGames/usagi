//! `usagi pkg dumpint`: export packages' localization (`.int` files), as
//! UCC's DumpInt does (`usagi_runtime::dump_int`).

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;
use usagi_pkg::{Package, Packages, SearchPath};
use usagi_runtime::localization::{self, ConfigFile};
use usagi_runtime::{CompiledClasses, Defaults};

use crate::build::find_ci;
use crate::cli::PkgDumpintArgs;

/// What exporting one package came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The file was written, with this many values.
    Written(PathBuf, usize),
    /// What was exported is the same as the file the package had, which is
    /// left as it is.
    Unchanged(PathBuf, usize),
    /// Nothing was exported, so no file was written.
    Nothing,
}

/// Exports a package's localization to `dir` (empty for the current
/// folder), as DumpInt does: to
/// `<Package>.int`, keeping some of the file already there (in any case),
/// and leaving it as it is if what's exported is the same.
///
/// # Errors
///
/// Why it can't be worked out, or the file can't be read or written.
pub fn dump(
    defaults: &Defaults<&CompiledClasses>,
    package: &Arc<Package>,
    instances: bool,
    dir: &Path,
) -> Result<Outcome, String> {
    let name = format!("{}.int", package.name);
    // An empty `dir` is the current folder, and its files are named alone.
    let here = dir.as_os_str().is_empty();
    let existing_path = find_ci(if here { Path::new(".") } else { dir }, &name).map(|path| {
        match path.strip_prefix(".") {
            Ok(alone) if here => alone.to_path_buf(),
            _ => path,
        }
    });
    let existing = match &existing_path {
        Some(path) => {
            let bytes = fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
            Some(ConfigFile::read(&localization::decode(&bytes)))
        }
        None => None,
    };
    let dump = usagi_runtime::dump_int(defaults, package, existing.as_ref(), instances)?;
    let path = existing_path.unwrap_or_else(|| dir.join(&name));
    match dump.file {
        Some(file) => {
            let bytes = localization::encode(&file.write());
            fs::write(&path, bytes).map_err(|e| format!("{}: {}", path.display(), e))?;
            Ok(Outcome::Written(path, dump.properties))
        }
        None if dump.properties > 0 => Ok(Outcome::Unchanged(path, dump.properties)),
        None => Ok(Outcome::Nothing),
    }
}

/// Whether DumpInt exports a package's objects other than its classes: it
/// does unless the file is a `.u` (`Right(2) != ".u"`, in any case).
pub fn exports_instances(path: &Path) -> bool {
    !path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("u"))
}

/// `usagi pkg dumpint`: exports each package's localization, on `threads`
/// threads. Returns whether every package's could be exported; problems
/// are written to `err`.
pub fn dumpint(
    args: &PkgDumpintArgs,
    threads: usize,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<bool, String> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .build()
        .map_err(|e| e.to_string())?;
    // One set of packages per game, so each package is read once.
    let mut games: HashMap<Vec<SearchPath>, Arc<Packages>> = HashMap::new();
    let mut inputs = Vec::new();
    for path in &args.paths {
        let package = Package::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
        let packages = Arc::clone(
            games
                .entry(super::game::search_paths(path))
                .or_insert_with_key(|paths| Arc::new(Packages::new(paths.clone()))),
        );
        let package = packages.add(package);
        inputs.push((path, package, packages));
    }
    if let Some(dir) = &args.output {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    }
    let classes: HashMap<usize, CompiledClasses> = games
        .values()
        .map(|packages| {
            let classes = CompiledClasses::new(Arc::clone(packages));
            (Arc::as_ptr(packages) as usize, classes)
        })
        .collect();
    let defaults: HashMap<usize, Defaults<&CompiledClasses>> = classes
        .iter()
        .map(|(&key, classes)| (key, Defaults::new(classes)))
        .collect();
    let outcomes: Vec<Result<Outcome, String>> = pool.install(|| {
        inputs
            .par_iter()
            .map(|(path, package, packages)| {
                let dir = match &args.output {
                    Some(dir) => dir.clone(),
                    None => path.parent().map(Path::to_path_buf).unwrap_or_default(),
                };
                let defaults = &defaults[&(Arc::as_ptr(packages) as usize)];
                dump(defaults, package, exports_instances(path), &dir)
                    .map_err(|e| format!("{}: {}", path.display(), e))
            })
            .collect()
    });
    let mut ok = true;
    for ((_, package, _), outcome) in inputs.iter().zip(outcomes) {
        let line = match outcome {
            Ok(Outcome::Written(path, n)) => {
                format!("{}: exported {} properties", path.display(), n)
            }
            Ok(Outcome::Unchanged(path, n)) => {
                format!("{}: unchanged ({} properties)", path.display(), n)
            }
            Ok(Outcome::Nothing) => format!("{}: nothing to export", package.name),
            Err(e) => {
                writeln!(err, "usagi: {}", e).map_err(|e| e.to_string())?;
                ok = false;
                continue;
            }
        };
        writeln!(out, "{}", line).map_err(|e| e.to_string())?;
    }
    Ok(ok)
}
