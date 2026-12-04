//! Writes real packages back and compares them with the files.
//!
//! Ignored by default, since the repository has no game files. Point
//! `USAGI_PKG_CORPUS` at a folder of packages and run:
//!
//! ```sh
//! USAGI_PKG_CORPUS=~/game cargo test --release -p usagi-pkg --test corpus -- --ignored --nocapture
//! ```
//!
//! With `USAGI_PKG_CORPUS_SAMPLE=1`, only the largest package of each
//! extension is checked. Nothing is written to disk: each package is read,
//! written to memory and compared there.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use std::sync::Arc;
use usagi_pkg::{Error, ObjectRef, Package, Packages, Resaved, SearchPath};

const EXTENSIONS: &[&str] = &["u", "utx", "ukx", "uax", "usx", "rom", "ut2"];

fn packages(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {}", dir.display(), e))
        .map(|e| e.unwrap())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let meta = entry.metadata().unwrap();
        if meta.is_dir() {
            packages(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        {
            out.push((path, meta.len()));
        }
    }
}

/// What's at `offset` in the original file.
fn region(package: &Package, offset: usize) -> &'static str {
    let s = &package.summary;
    let mut starts = vec![
        (0, "summary"),
        (s.name_offset as usize, "names"),
        (s.import_offset as usize, "imports"),
        (s.export_offset as usize, "exports"),
    ];
    if let Some(first) = package
        .exports()
        .iter()
        .filter_map(|e| e.serial_offset)
        .min()
    {
        starts.push((first as usize, "export data"));
    }
    starts.sort();
    starts
        .iter()
        .rev()
        .find(|(start, _)| *start <= offset)
        .map_or("summary", |(_, name)| name)
}

/// The packages to check: all of them in `USAGI_PKG_CORPUS`, or with
/// `USAGI_PKG_CORPUS_SAMPLE=1`, the largest of each extension.
fn corpus() -> (String, Vec<(PathBuf, u64)>) {
    let root = std::env::var("USAGI_PKG_CORPUS").expect("USAGI_PKG_CORPUS is the folder to check");
    let mut found = Vec::new();
    packages(Path::new(&root), &mut found);
    if std::env::var("USAGI_PKG_CORPUS_SAMPLE").is_ok_and(|v| v == "1") {
        let mut largest: BTreeMap<String, (PathBuf, u64)> = BTreeMap::new();
        for (path, size) in found {
            let extension = path.extension().unwrap().to_string_lossy().to_lowercase();
            let slot = largest.entry(extension).or_insert((path.clone(), 0));
            if size > slot.1 {
                *slot = (path, size);
            }
        }
        found = largest.into_values().collect();
    }
    assert!(!found.is_empty(), "no packages in {}", root);
    (root, found)
}

#[test]
#[ignore = "needs a game's packages: set USAGI_PKG_CORPUS"]
fn packages_are_written_as_they_were_read() {
    let (root, found) = corpus();
    let (mut same, mut unwritable, mut different, mut unreadable) = (0, 0, 0, 0);
    for (path, size) in &found {
        let shown = path.strip_prefix(&root).unwrap_or(path).display();
        let original = std::fs::read(path).unwrap();
        let package = match Package::from_bytes(&original) {
            Ok(package) => package,
            Err(e) => {
                println!("UNREADABLE {} ({} bytes): {}", shown, size, e);
                unreadable += 1;
                continue;
            }
        };
        match package.to_bytes() {
            Ok(written) if written == original => {
                println!("same       {} ({} bytes)", shown, size);
                same += 1;
            }
            Ok(written) => {
                let at = written
                    .iter()
                    .zip(&original)
                    .position(|(a, b)| a != b)
                    .unwrap_or(written.len().min(original.len()));
                let reread = Package::from_bytes(&written).unwrap();
                let tables_equal = reread.names() == package.names()
                    && reread.imports() == package.imports()
                    && reread.exports().len() == package.exports().len();
                println!(
                    "DIFFERENT  {} ({} bytes): written {} bytes; first difference at {} in the {}; names/imports equal on re-read: {}",
                    shown,
                    size,
                    written.len(),
                    at,
                    region(&package, at),
                    tables_equal
                );
                different += 1;
            }
            Err(Error::Unwritable(message)) => {
                println!("unwritable {} ({} bytes): {}", shown, size, message);
                unwritable += 1;
            }
            Err(e) => panic!("{}: {}", shown, e),
        }
    }
    println!(
        "{} packages: {} the same, {} different, {} unwritable, {} unreadable",
        found.len(),
        same,
        different,
        unwritable,
        unreadable
    );
    assert_eq!(different + unwritable + unreadable, 0);
}

/// How an export's data came out when written through its type.
#[derive(Default)]
struct Outcome {
    count: usize,
    example: String,
}

#[test]
#[ignore = "needs a game's packages: set USAGI_PKG_CORPUS"]
fn exports_are_written_through_their_types() {
    let (root, found) = corpus();
    // The classes' packages, to read tagged properties by their
    // declarations: the folders in `USAGI_PKG_CLASSES`, separated by `:`,
    // with `.u` files, or the corpus's `System` folder.
    let folders = std::env::var("USAGI_PKG_CLASSES").unwrap_or_else(|_| format!("{}/System", root));
    let packages = Packages::new(
        folders
            .split(':')
            .map(|folder| SearchPath {
                dir: PathBuf::from(folder),
                extension: ".u".to_string(),
            })
            .collect(),
    );
    // (class, outcome) -> how many, and one example.
    let mut outcomes: BTreeMap<(String, String), Outcome> = BTreeMap::new();
    let mut total = 0;
    for (path, _) in &found {
        let shown = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        // Classes are shared by the packages that use them; the rest are
        // dropped once checked.
        let is_class_package = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("u"));
        let package = if is_class_package {
            packages.get(&usagi_pkg::package_name(path)).unwrap()
        } else {
            Arc::new(Package::read(path).unwrap())
        };
        for (i, export) in package.exports().iter().enumerate() {
            let Some(offset) = export.serial_offset else {
                continue;
            };
            total += 1;
            let class = match export.class {
                ObjectRef::Null => "Class".to_string(),
                class => package.full_path(class).unwrap_or_default(),
            };
            let original = package.export_data(i);
            let (outcome, note) = match packages.resave(&package, i, offset as usize) {
                Ok((kind, bytes)) if bytes == original => (
                    match kind {
                        Resaved::Empty => "same (empty)".to_string(),
                        Resaved::Tagged => "same (tagged properties only)".to_string(),
                        Resaved::Class => "same (class)".to_string(),
                        Resaved::Native(name) => format!("same ({})", name),
                    },
                    String::new(),
                ),
                Ok((_, bytes)) => {
                    let at = bytes
                        .iter()
                        .zip(original)
                        .position(|(a, b)| a != b)
                        .unwrap_or(bytes.len().min(original.len()));
                    (
                        "DIFFERENT".to_string(),
                        format!(
                            "{} bytes became {}; first difference at {}",
                            original.len(),
                            bytes.len(),
                            at
                        ),
                    )
                }
                Err(Error::Unwritable(message)) => ("gap: data no type reads".to_string(), message),
                Err(e) => ("READ ERROR".to_string(), e.to_string()),
            };
            let entry = outcomes.entry((class, outcome)).or_default();
            entry.count += 1;
            if entry.example.is_empty() {
                entry.example = format!(
                    "{} {}: {}",
                    shown,
                    package.reference(ObjectRef::Export(i)),
                    note
                );
            }
        }
    }
    let mut by_outcome: BTreeMap<String, usize> = BTreeMap::new();
    for ((class, outcome), o) in &outcomes {
        *by_outcome
            .entry(outcome.split(" (").next().unwrap().to_string())
            .or_default() += o.count;
        if outcome.starts_with("same") {
            println!("{:>8}  {:<40} {}", o.count, class, outcome);
        } else {
            println!(
                "{:>8}  {:<40} {}\n            e.g. {}",
                o.count, class, outcome, o.example
            );
        }
    }
    println!("{} exports with data: {:?}", total, by_outcome);
    // No gaps: every export is written back as it was.
    assert_eq!(
        by_outcome.keys().map(String::as_str).collect::<Vec<_>>(),
        ["same"],
        "{:?}",
        by_outcome
    );
}
