//! Exporting compiled packages' localization (`.int` files) without UCC, as
//! its DumpInt would (`usagi_runtime::dump_int`, as `usagi pkg dumpint` does).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;
use usagi_pkg::{Package, Packages, SearchPath};
use usagi_runtime::{CompiledClasses, Defaults};

use super::find_ci;
use super::ini::{Ini, Op};
use super::progress::Ticker;
use super::ucc::DumpResult;
use crate::pkg::dumpint::{self, Outcome};

/// Where packages are found, as UCC finds them: the `Paths` of the INI it
/// reads (`ini`), relative to the `System` folder. If it has none (or can't
/// be read), those of the game's `Default.ini`, changed by the mod's if
/// `mod_sys_dir` is a mod's `System` folder.
pub fn search_paths(sys_dir: &Path, ini: &Path, mod_sys_dir: Option<&Path>) -> Vec<SearchPath> {
    let paths = Ini::read(ini)
        .map(|ini| ini.values("Core.System", "Paths", Op::Set))
        .unwrap_or_default();
    if paths.is_empty() {
        let dir = mod_sys_dir.unwrap_or(sys_dir);
        return crate::pkg::game::search_paths(&dir.join("Package.u"));
    }
    paths
        .iter()
        .map(|pattern| SearchPath::from_pattern(sys_dir, pattern))
        .collect()
}

/// A package's path and contents, or why it can't be read.
type Read = Result<(PathBuf, Arc<Package>), String>;

/// Reads the packages `names` from their `.u` files in `sys_dir`, with the
/// packages they depend on found by `paths`.
pub fn load(
    sys_dir: &Path,
    paths: Vec<SearchPath>,
    names: &[&str],
) -> (CompiledClasses, Vec<Read>) {
    let packages = Arc::new(Packages::new(paths));
    // Every package is added before any is used, as a later one may extend
    // an earlier one's classes.
    let read = names
        .iter()
        .map(|name| {
            let path = find_ci(sys_dir, &format!("{}.u", name))
                .ok_or_else(|| format!("{}.u isn't in {}", name, sys_dir.display()))?;
            let package = Package::read(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
            Ok((path, packages.add(package)))
        })
        .collect();
    (CompiledClasses::new(packages), read)
}

/// Exports each package's localization, from its `.u` in `sys_dir` to its
/// `.int` there, `jobs` at once, ticking `ticker` for each. The packages
/// they depend on are found by `paths`.
pub fn export(
    sys_dir: &Path,
    paths: Vec<SearchPath>,
    names: &[&str],
    jobs: usize,
    ticker: &Ticker,
) -> Vec<DumpResult> {
    let (classes, read) = load(sys_dir, paths, names);
    let defaults = Defaults::new(&classes);
    let export = |(name, read): (&&str, &Read)| {
        let outcome = read
            .as_ref()
            .map_err(String::clone)
            .and_then(|(path, package)| {
                dumpint::dump(
                    &defaults,
                    package,
                    dumpint::exports_instances(path),
                    sys_dir,
                )
            });
        ticker.tick();
        let (ok, line) = match outcome {
            Ok(Outcome::Written(_, n)) => (true, format!("{}: exported {} properties", name, n)),
            Ok(Outcome::Unchanged(_, n)) => {
                (true, format!("{}: unchanged ({} properties)", name, n))
            }
            Ok(Outcome::Nothing) => (true, format!("{}: nothing to export", name)),
            Err(e) => (false, format!("{}: {}", name, e)),
        };
        DumpResult {
            package: name.to_string(),
            ok,
            lines: vec![line],
        }
    };
    match rayon::ThreadPoolBuilder::new()
        .num_threads(jobs.max(1))
        .build()
    {
        Ok(pool) => pool.install(|| names.par_iter().zip(&read).map(export).collect()),
        Err(_) => names.iter().zip(&read).map(export).collect(),
    }
}
