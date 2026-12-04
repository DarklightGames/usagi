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

use usagi_pkg::{Error, Package};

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
