//! A package built from source, compared object by object with the one UCC
//! wrote. Ignored unless `USAGI_ORACLE_MOD` and `USAGI_ORACLE_SOURCE` are
//! set as for `oracle.rs`; `USAGI_BUILD_PACKAGE` is the package (default
//! `DH_Artillery`) and `USAGI_BUILD_VISIBLE` the packages it may name, in
//! order.
mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use usagi_compiler::{Builder, Source};
use usagi_core::source::decode;
use usagi_pkg::{ObjectRef, Package};
use usagi_runtime::game::Game;

/// The lines of the file a variable names, or none.
fn read_lines(var: &str) -> Vec<String> {
    std::env::var(var)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| t.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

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
    // The order UCC imports them in: `FindFiles` under Wine lists a
    // folder's files sorted by name with case folded to upper case (so
    // `DHA` comes before `DH_`, and `DH_ModifyDa` before `DH_ModifyDS`).
    out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
}

/// Every object of a package by lowercase path: its class, what it
/// extends, its flags and its data, all in text with references as paths.
/// The text without the code in it (`script: Script { ... }`), which isn't
/// built yet.
fn without_code(text: &str) -> String {
    let marker = "script: script {";
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        out.push_str(&rest[..at]);
        out.push_str("script: <code>");
        let mut depth = 0;
        let mut end = at + marker.len() - 1;
        for (i, c) in rest[at..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = at + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The text with `line: N, text_pos: N` made the same, for classes whose
/// source isn't what was compiled.
fn without_positions(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("line: ") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        match tail.find("script: ") {
            Some(end) if end < 60 => {
                out.push_str("line: -, text_pos: -, ");
                rest = &tail[end..];
            }
            _ => {
                out.push_str("line: ");
                rest = &tail[6..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn objects(package: &Package) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for i in 0..package.exports().len() {
        let Some(path) = package.full_path(ObjectRef::Export(i)) else {
            continue;
        };
        let e = &package.exports()[i];
        let class = package
            .full_path(e.class)
            .unwrap_or_else(|| "Core.Class".into());
        let text = format!(
            "{} | super {} | flags {:#x}\n    {}",
            class,
            package.full_path(e.super_struct).unwrap_or_default(),
            e.flags.0,
            support::describe::describe(package, i)
        );
        // Names have the spelling their first use gave them (table order
        // isn't built yet), so case is left out.
        let lower = text.to_lowercase();
        let lower = if std::env::var("USAGI_BUILD_CODE").is_ok() {
            lower
        } else {
            without_code(&lower)
        };
        map.insert(path.to_lowercase(), lower);
    }
    map
}

#[test]
#[ignore = "needs a compiled mod, see the module's documentation"]
fn built_package_is_the_same_as_uccs() {
    let (Ok(mod_dir), Ok(source)) = (
        std::env::var("USAGI_ORACLE_MOD"),
        std::env::var("USAGI_ORACLE_SOURCE"),
    ) else {
        panic!("set USAGI_ORACLE_MOD and USAGI_ORACLE_SOURCE");
    };
    let name = std::env::var("USAGI_BUILD_PACKAGE").unwrap_or("DH_Artillery".into());
    // The packages before it in the mod's `EditPackages`.
    let ini = std::fs::read_dir(Path::new(&mod_dir).join("System"))
        .expect("the mod's system folder")
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ini"))
                && !p.to_string_lossy().to_lowercase().contains("user")
                && !p.to_string_lossy().to_lowercase().contains("default")
        })
        .expect("the mod's ini");
    let ini = decode(&std::fs::read(ini).expect("ini"));
    let mut visible: Vec<String> = Vec::new();
    for line in ini.lines() {
        if let Some(package) = line.trim().strip_prefix("EditPackages=") {
            if package.eq_ignore_ascii_case(&name) {
                break;
            }
            visible.push(package.to_string());
        }
    }
    let game = Game::find(Path::new(&mod_dir)).expect("a game");
    let packages = Arc::new(game.packages());
    let compiled = packages.get(&name).expect("the compiled package");
    let theirs = objects(&compiled);
    let mut files = Vec::new();
    source_files(&Path::new(&source).join(&name).join("Classes"), &mut files);
    let precedences = usagi_core::Precedences::stock();
    let sources: Vec<Source> = files
        .iter()
        .map(|file| {
            let text = decode(&std::fs::read(file).expect("source"));
            let program = usagi_core::parse_program_with_precedences(
                &text,
                &Default::default(),
                &precedences,
            )
            .expect("it parses")
            .program;
            Source {
                path: file.clone(),
                text,
                program,
            }
        })
        .collect();
    let started = std::time::Instant::now();
    // UCC's global class order, from a dump of its object array (one
    // `package.class` per line), until it can be derived.
    let global: Vec<String> = std::env::var("USAGI_BUILD_GLOBAL_ORDER")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| t.lines().map(str::to_string).collect())
        .unwrap_or_default();
    // `ucc make` stops loading config before it loads `EditPackages`
    // (`GUglyHackFlags |= 64`, `UMakeCommandlet.cpp`): only the packages the
    // editor engine loads first take their classes' config from the `.ini`s.
    let loaded: Vec<String> = visible
        .iter()
        .filter(|p| ["core", "engine", "editor", "unrealed"].contains(&p.to_lowercase().as_str()))
        .cloned()
        .collect();
    let system_dir = Path::new(&mod_dir).join("System");
    let read_ini = |file: &str| usagi_runtime::ini::Ini::read(&system_dir.join(file)).ok();
    let mod_name = Path::new(&mod_dir)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let (system_ini, user_ini) = (
        read_ini(&format!("{mod_name}.ini")),
        read_ini(&format!("{mod_name}User.ini")),
    );
    let editor = Builder::new(Arc::clone(&packages), &name, visible)
        .expect("a builder")
        .with_global_order(global)
        .with_global_tables(
            read_lines("USAGI_BUILD_GLOBAL_NAMES"),
            read_lines("USAGI_BUILD_GLOBAL_OBJECTS"),
        )
        .with_config(system_ini, user_ini, loaded)
        .with_folder(Path::new(&source).join(&name))
        .lenient()
        .build(&sources)
        .unwrap_or_else(|e| panic!("building failed: {e}"));
    eprintln!("built in {:?}", started.elapsed());
    let bytes = editor.to_bytes(&packages).expect("the package writes");
    if let Ok(path) = std::env::var("USAGI_BUILD_SAVE") {
        std::fs::write(path, &bytes).unwrap();
    }
    let mut ours = Package::from_bytes(&bytes).expect("it reads");
    ours.name = name.clone();
    if let Ok(class) = std::env::var("USAGI_BUILD_CHAIN") {
        println!(
            "OURS   {}",
            support::describe::chain(&ours, &class).join(" ")
        );
        println!(
            "THEIRS {}",
            support::describe::chain(&compiled, &class).join(" ")
        );
    }
    report_order(&ours, &compiled);
    let ours = objects(&ours);
    // Only what the source makes: no defaults yet, so objects UCC makes
    // beyond declarations (and the code in them) are left out.
    // Classes compiled from the source as it is now.
    let current: std::collections::BTreeSet<String> = ours
        .iter()
        .filter(|(path, text)| {
            path.ends_with(".scripttext") && theirs.get(*path).is_some_and(|t| t == *text)
        })
        .map(|(path, _)| path.trim_end_matches(".scripttext").to_string())
        .collect();
    let class_of = |path: &str| -> String {
        let mut parts: Vec<&str> = path.split('.').collect();
        parts.truncate(2);
        parts.join(".")
    };
    if let Ok(path) = std::env::var("USAGI_BUILD_SHOW") {
        println!("OURS {:?}\nTHEIRS {:?}", ours.get(&path), theirs.get(&path));
    }
    let mut same = 0;
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut shown = 0;
    for (path, text) in &ours {
        let normal = |s: &String| {
            if current.contains(&class_of(path)) {
                s.clone()
            } else {
                without_positions(s)
            }
        };
        let (text, theirs_text) = (normal(text), theirs.get(path).map(&normal));
        let text = &text;
        match theirs_text.as_ref() {
            Some(t) if t == text => same += 1,
            Some(t) => {
                let kind = text.split(" | ").next().unwrap().to_string();
                *kinds.entry(format!("different {kind}")).or_default() += 1;
                if shown < 40 {
                    shown += 1;
                    let at = text
                        .bytes()
                        .zip(t.bytes())
                        .position(|(a, b)| a != b)
                        .unwrap_or(0)
                        .saturating_sub(60);
                    let cut = |s: &str| {
                        s.replace('\n', " ")
                            .chars()
                            .skip(at)
                            .take(260)
                            .collect::<String>()
                    };
                    println!("{path}\n  ours:   {}\n  theirs: {}", cut(text), cut(t));
                }
            }
            None => {
                let kind = text.split(" | ").next().unwrap().to_string();
                *kinds.entry(format!("only ours {kind}")).or_default() += 1;
                if shown < 40 {
                    shown += 1;
                    println!("only ours: {path}");
                }
            }
        }
    }
    for (path, text) in &theirs {
        if !ours.contains_key(path) {
            let kind = text.split(" | ").next().unwrap().to_string();
            *kinds.entry(format!("only theirs {kind}")).or_default() += 1;
        }
    }
    println!(
        "{same} the same of {} ours / {} theirs",
        ours.len(),
        theirs.len()
    );
    for (kind, n) in kinds {
        println!("  {n:5} {kind}");
    }
}

/// How much of the tables' order is UCC's: names, imports and exports, each
/// compared by path among the entries both packages have.
fn report_order(ours: &Package, theirs: &Package) {
    let export_paths = |p: &Package| -> Vec<String> {
        (0..p.exports().len())
            .filter_map(|i| p.full_path(ObjectRef::Export(i)))
            .map(|s| s.to_lowercase())
            .collect()
    };
    let import_paths = |p: &Package| -> Vec<String> {
        (0..p.imports().len())
            .filter_map(|i| p.full_path(ObjectRef::Import(i)))
            .map(|s| s.to_lowercase())
            .collect()
    };
    let name_list =
        |p: &Package| -> Vec<String> { p.names().iter().map(|n| n.name.to_lowercase()).collect() };
    if std::env::var("USAGI_BUILD_TRACE").is_ok_and(|v| v == "counts") {
        for path in export_paths(theirs) {
            println!("THEIRS export {path}");
        }
        for name in name_list(theirs) {
            println!("THEIRS name {name}");
        }
    }
    for (what, a, b) in [
        ("names", name_list(ours), name_list(theirs)),
        ("imports", import_paths(ours), import_paths(theirs)),
        ("exports", export_paths(ours), export_paths(theirs)),
    ] {
        let in_both = |list: &Vec<String>, other: &Vec<String>| -> Vec<String> {
            let set: std::collections::HashSet<&String> = other.iter().collect();
            list.iter().filter(|x| set.contains(x)).cloned().collect()
        };
        let (a, b) = (in_both(&a, &b), in_both(&b, &a));
        let at_place = a.iter().zip(&b).filter(|(x, y)| x == y).count();
        let first = a.iter().zip(&b).position(|(x, y)| x != y);
        println!(
            "order {what}: {at_place} of {} in the same place; first difference at {:?}",
            a.len(),
            first
        );
        if let Some(i) = first {
            for k in i..(i + 6).min(a.len()) {
                println!("   {k}: ours {} / theirs {}", a[k], b[k]);
            }
        }
    }
}
