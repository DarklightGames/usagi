//! Recording what packages compiled by usagi hold in the game's cache
//! (`.ucl` files), as `ucc make` does for those it compiles
//! (`usagi_runtime::ucl`).

use std::fs;
use std::path::{Path, PathBuf};

use usagi_pkg::SearchPath;
use usagi_runtime::Defaults;
use usagi_runtime::localization::{decode, encode};
use usagi_runtime::ucl::{DEFAULT_FILE, UclFile, cache_records, is_default_package};

use super::find_ci;
use super::ini::{Ini, Op};
use super::localization::{load, search_paths};

/// Records the packages `names`, whose `.u` files are in `sys_dir`, in the
/// `.ucl` files of the folders in `ini`'s `CacheRecordPath`, or in `sys_dir`
/// if it has none. `line` gets what UCC would print, and a warning for what
/// can't be recorded, which doesn't fail the build: the packages are
/// compiled.
pub fn export(
    sys_dir: &Path,
    ini: &Path,
    mod_sys_dir: Option<&Path>,
    names: &[&str],
    line: &mut dyn FnMut(&str),
) {
    let mut paths = record_paths(sys_dir, ini);
    if paths.is_empty() {
        paths.push(SearchPath::from_pattern(sys_dir, "*.ucl"));
    }
    let (classes, read) = load(sys_dir, search_paths(sys_dir, ini, mod_sys_dir), names);
    let defaults = Defaults::new(&classes);
    for (name, package) in names.iter().zip(read) {
        let exported = package
            .and_then(|(_, package)| cache_records(&defaults, &package))
            .and_then(|records| {
                if records.is_empty() {
                    return Ok(records);
                }
                let file = if is_default_package(&defaults, name) {
                    DEFAULT_FILE.to_string()
                } else {
                    format!("{}{}", name, paths[0].extension)
                };
                update(&find(&paths, &file), records.iter().map(|r| &*r.text))?;
                Ok(records)
            });
        match exported {
            Ok(records) => {
                for record in records {
                    line(&format!(
                        "{} exported successfully: {}",
                        record.kind, record.name
                    ));
                }
            }
            Err(e) => line(&format!("{}: warning: no cache records: {}", name, e)),
        }
    }
}

/// `CacheRecordPath`'s folders, and the extension of the files in them.
fn record_paths(sys_dir: &Path, ini: &Path) -> Vec<SearchPath> {
    Ini::read(ini)
        .map(|ini| ini.values("Core.System", "CacheRecordPath", Op::Set))
        .unwrap_or_default()
        .iter()
        .filter(|pattern| pattern.contains("*."))
        .map(|pattern| SearchPath::from_pattern(sys_dir, pattern))
        .collect()
}

/// The file named `name` in the first folder that has it, or else to be made
/// in the first folder (`FCacheFileManager::AddCacheEntry`).
fn find(paths: &[SearchPath], name: &str) -> PathBuf {
    paths
        .iter()
        .find_map(|path| find_ci(&path.dir, name))
        .unwrap_or_else(|| paths[0].dir.join(name))
}

/// Adds `records` to the file at `path`, which needn't exist.
fn update<'a>(path: &Path, records: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let error = |e| format!("{}: {}", path.display(), e);
    let old = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(error(e)),
    };
    let mut file = UclFile::read(&decode(&old));
    for record in records {
        file.add(record);
    }
    let new = encode(&file.write());
    if new != old {
        fs::write(path, new).map_err(error)?;
    }
    Ok(())
}
