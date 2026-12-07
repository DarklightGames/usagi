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
use usagi_pkg::{
    Error, ObjectRef, Package, PackageEditor, Packages, Resaved, SearchPath, write_properties,
};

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

/// A property list without where each was: for comparing what was read.
fn plain(properties: &[usagi_pkg::Property]) -> String {
    properties
        .iter()
        .map(|p| {
            format!(
                "{}:{:?}:{:?}:{}={}",
                p.name.to_lowercase(),
                p.kind,
                p.struct_name,
                p.array_index,
                plain_value(&p.value)
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn plain_value(value: &usagi_pkg::Value) -> String {
    use usagi_pkg::Value;
    match value {
        Value::Struct(inner) => format!("{{{}}}", plain(inner)),
        Value::StructArray(elements) => format!(
            "[{}]",
            elements
                .iter()
                .map(|e| plain(e))
                .collect::<Vec<_>>()
                .join("|")
        ),
        Value::List(items) => format!(
            "[{}]",
            items.iter().map(plain_value).collect::<Vec<_>>().join(",")
        ),
        other => format!("{:?}", other),
    }
}

/// Why properties that read the same were written as other bytes.
fn describe_difference(
    package: &Package,
    read: &[usagi_pkg::Property],
    written: &[u8],
    original: &[u8],
) -> String {
    let at = written
        .iter()
        .zip(original)
        .position(|(a, b)| a != b)
        .unwrap_or(written.len().min(original.len()));
    let duplicate_none = package
        .names()
        .iter()
        .filter(|n| n.name.eq_ignore_ascii_case("None"))
        .count()
        > 1;
    format!(
        "{} bytes became {}; first difference at {} (of {} properties; a name table with {} \"None\")",
        original.len(),
        written.len(),
        at,
        read.len(),
        if duplicate_none {
            "more than one"
        } else {
            "one"
        }
    )
}
/// How an export's tagged properties came out when written again.
#[test]
#[ignore = "needs a game's packages: set USAGI_PKG_CORPUS"]
fn tagged_properties_are_written_as_they_were_read() {
    let (root, found) = corpus();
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
    let mut outcomes: BTreeMap<(String, String), Outcome> = BTreeMap::new();
    let mut total = 0;
    for (path, _) in &found {
        let started = std::time::Instant::now();
        let shown = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        let is_class_package = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("u"));
        let package = if is_class_package {
            packages.get(&usagi_pkg::package_name(path)).unwrap()
        } else {
            Arc::new(Package::read(path).unwrap())
        };
        for (i, export) in package.exports().iter().enumerate() {
            if export.serial_offset.is_none() {
                continue;
            }
            total += 1;
            let class = match export.class {
                ObjectRef::Null => "Class".to_string(),
                class => package.full_path(class).unwrap_or_default(),
            };
            let mut properties = packages.properties(&package, i).unwrap();
            let read: Result<Vec<_>, _> = properties.by_ref().collect();
            let original = &package.export_data(i)[properties.start()..properties.offset()];
            let (outcome, note) = match read {
                Err(e) => ("READ ERROR".to_string(), e.to_string()),
                Ok(read) => match write_properties(&read, &mut &*package) {
                    Ok(written) if written == original => ("same".to_string(), String::new()),
                    // Not the same bytes: the same properties, though, if
                    // they read back as they were.
                    Ok(written)
                        if packages
                            .properties_in(&package, i, &written, 0)
                            .collect::<Result<Vec<_>, _>>()
                            .map(|again| plain(&again) == plain(&read))
                            .unwrap_or(false) =>
                    {
                        (
                            "same properties, other bytes".to_string(),
                            describe_difference(&package, &read, &written, original),
                        )
                    }
                    Ok(written) => {
                        if std::env::var("USAGI_PKG_DEBUG").is_ok() {
                            let again = packages
                                .properties_in(&package, i, &written, 0)
                                .collect::<Result<Vec<_>, _>>();
                            eprintln!(
                                "{:02x?}\n{:02x?}\n{:#?}\n{:#?}",
                                original,
                                written,
                                plain(&read),
                                again.map(|a| plain(&a))
                            );
                        }
                        let at = written
                            .iter()
                            .zip(original)
                            .position(|(a, b)| a != b)
                            .unwrap_or(written.len().min(original.len()));
                        let property = read
                            .iter()
                            .rev()
                            .find(|p| p.offset - properties.start() <= at)
                            .map(|p| format!("{} ({:?}, {:?})", p.name, p.kind, p.reading))
                            .unwrap_or_default();
                        (
                            "DIFFERENT".to_string(),
                            format!(
                                "{} bytes became {}; first difference at {}, in {}",
                                original.len(),
                                written.len(),
                                at,
                                property
                            ),
                        )
                    }
                    Err(e) => ("WRITE ERROR".to_string(), e.to_string()),
                },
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
        if started.elapsed().as_secs() >= 5 {
            eprintln!("{} took {:?}", shown, started.elapsed());
        }
    }
    let mut by_outcome: BTreeMap<String, usize> = BTreeMap::new();
    for ((class, outcome), o) in &outcomes {
        *by_outcome.entry(outcome.clone()).or_default() += o.count;
        if outcome != "same" {
            println!(
                "{:>8}  {:<40} {}\n            e.g. {}",
                o.count, class, outcome, o.example
            );
        }
    }
    println!("{} exports with data: {:?}", total, by_outcome);
    // Where a name table has a name twice (`None` is, in 4,672 exports: the
    // engine's own tables list it again), an export may use the second; the
    // first is written, which reads back as the same properties.
    let others: Vec<_> = by_outcome
        .keys()
        .filter(|o| *o != "same" && *o != "same properties, other bytes")
        .collect();
    assert!(others.is_empty(), "{:?}", by_outcome);
}

/// Adding a name to every package, and writing it: the package reads back as
/// it was with the name added, and writing that again changes nothing.
#[test]
#[ignore = "needs a game's packages: set USAGI_PKG_CORPUS"]
fn packages_are_edited_and_written() {
    let (root, found) = corpus();
    let folders = std::env::var("USAGI_PKG_CLASSES").unwrap_or_else(|_| format!("{}/System", root));
    let packages = Packages::new(
        folders
            .split(':')
            .map(|folder| SearchPath::from_pattern(Path::new(folder), "*.u"))
            .collect(),
    );
    let (mut good, mut bad) = (0, 0);
    for (path, _) in &found {
        let shown = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        let is_class_package = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("u"));
        let package = if is_class_package {
            packages.get(&usagi_pkg::package_name(path)).unwrap()
        } else {
            Arc::new(Package::read(path).unwrap())
        };
        let mut editor = PackageEditor::new(package.clone());
        editor.keep_guid();
        let name = editor.name("UsagiCorpusTestName");
        let result = editor.to_bytes(&packages).and_then(|bytes| {
            // `Packages` keeps what it works out by package name.
            let mut written = Package::from_bytes(&bytes)?;
            written.name = package.name.clone();
            let same_objects = written.names()[..name] == *package.names()
                && written.imports() == package.imports()
                && written.exports().len() == package.exports().len()
                && (0..written.exports().len()).all(|i| {
                    let (a, b) = (&written.exports()[i], &package.exports()[i]);
                    (a.class, a.super_struct, a.outer, a.object_name, a.flags)
                        == (b.class, b.super_struct, b.outer, b.object_name, b.flags)
                });
            let mut again = PackageEditor::new(Arc::new(written));
            again.keep_guid();
            let again = again.to_bytes(&packages)?;
            Ok((same_objects, again == bytes))
        });
        match result {
            Ok((true, true)) => good += 1,
            Ok((objects, stable)) => {
                println!(
                    "DIFFERENT {}: objects as they were: {}; written again as it was: {}",
                    shown, objects, stable
                );
                bad += 1;
            }
            Err(e) => {
                println!("ERROR {}: {}", shown, e);
                bad += 1;
            }
        }
    }
    println!("{} packages: {} good, {} bad", found.len(), good, bad);
    assert_eq!(bad, 0);
}

/// Every texture in the corpus is one the engine's requirements for textures
/// (`Texture::problems`) accept.
#[test]
#[ignore = "needs a game's packages: set USAGI_PKG_CORPUS"]
fn textures_meet_the_engines_requirements() {
    use usagi_pkg::{Texture, TextureFormat, TextureSpec, Value};
    let (root, found) = corpus();
    let folders = std::env::var("USAGI_PKG_CLASSES").unwrap_or_else(|_| format!("{}/System", root));
    let packages = Packages::new(
        folders
            .split(':')
            .map(|folder| SearchPath::from_pattern(Path::new(folder), "*.u"))
            .collect(),
    );
    let (mut checked, mut bad) = (0, 0);
    for (path, _) in &found {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("u"))
        {
            continue;
        }
        let shown = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        let package = Arc::new(Package::read(path).unwrap());
        for (i, export) in package.exports().iter().enumerate() {
            if package.full_path(export.class).as_deref() != Some("Engine.Texture") {
                continue;
            }
            let mut spec = TextureSpec {
                format: TextureFormat::P8,
                u_size: 0,
                v_size: 0,
                u_bits: 0,
                v_bits: 0,
                u_clamp: 0,
                v_clamp: 0,
                has_palette: false,
            };
            let mut properties = packages.properties(&package, i).unwrap();
            for property in properties.by_ref() {
                let property = property.unwrap();
                match (property.name.as_str(), property.value) {
                    ("Format", Value::Byte(b)) => spec.format = TextureFormat::from_byte(b),
                    ("USize", Value::Int(v)) => spec.u_size = v,
                    ("VSize", Value::Int(v)) => spec.v_size = v,
                    ("UBits", Value::Byte(v)) => spec.u_bits = v,
                    ("VBits", Value::Byte(v)) => spec.v_bits = v,
                    ("UClamp", Value::Int(v)) => spec.u_clamp = v,
                    ("VClamp", Value::Int(v)) => spec.v_clamp = v,
                    ("Palette", Value::Object(o)) => spec.has_palette = o != ObjectRef::Null,
                    _ => {}
                }
            }
            let texture: Texture = package.read_native(i, properties.offset()).unwrap().0;
            checked += 1;
            let problems = texture.problems(&spec);
            if !problems.is_empty() {
                bad += 1;
                if bad <= 20 {
                    println!(
                        "{} {}: {}",
                        shown,
                        package.reference(ObjectRef::Export(i)),
                        problems.join("; ")
                    );
                }
            }
        }
    }
    println!("{} textures: {} with problems", checked, bad);
    assert_eq!(bad, 0);
}
