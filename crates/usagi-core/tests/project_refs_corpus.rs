//! The index of uses on a body of real UnrealScript. Ignored: run it with
//! `USAGI_REFS_CORPUS=<folder> cargo test --release -p usagi-core --test project_refs_corpus -- --ignored --nocapture`.
//!
//! Every use found must be the subject's name, written at its span. The
//! words of that name that aren't a use are listed, to read: for a class,
//! they should be variables and the like named as it is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use usagi_core::lexer::{TokenKind, lex};
use usagi_core::project_refs::{self, Subject};
use usagi_core::symbols::Namespace;
use usagi_core::{Origin, Project, parse_program};

fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, found);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("uc"))
        {
            found.push(path);
        }
    }
}

#[test]
#[ignore]
fn corpus() {
    let root = std::env::var("USAGI_REFS_CORPUS").expect("USAGI_REFS_CORPUS is set");
    let mut paths = Vec::new();
    files(Path::new(&root), &mut paths);
    paths.sort();
    let mut texts = HashMap::new();
    let mut built = Vec::new();
    for path in &paths {
        let text = usagi_core::decode(&std::fs::read(path).unwrap());
        let Ok(result) = parse_program(&text) else {
            continue;
        };
        // The package is the folder above `Classes`.
        let package = path
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string());
        let origin = Origin {
            root: 0,
            package,
            path: path.clone(),
        };
        texts.insert(path.clone(), text);
        built.push((origin, result.symbols));
    }
    let project = Project::build(built);
    eprintln!("{} classes", project.len());

    let mut subjects: Vec<(String, Subject)> = Vec::new();
    let classes = [
        "Actor",
        "Pawn",
        "Controller",
        "PlayerController",
        "ROPawn",
        "DHPawn",
        "Weapon",
        "Inventory",
        "GameInfo",
        "Vehicle",
        "Material",
        "Pickup",
        "HUD",
        "Info",
        "GUIPage",
    ];
    for name in classes {
        if let Some(class) = project.class(name) {
            subjects.push((format!("class {name}"), Subject::Class(class)));
        }
    }
    let members = [
        ("Actor", Namespace::Function, "PostBeginPlay"),
        ("Actor", Namespace::Function, "Tick"),
        ("Actor", Namespace::Function, "Destroyed"),
        ("Actor", Namespace::Function, "Trigger"),
        ("Actor", Namespace::Value, "Location"),
        ("Actor", Namespace::Value, "Owner"),
        ("Pawn", Namespace::Value, "Health"),
        ("Pawn", Namespace::Function, "TakeDamage"),
        ("Actor", Namespace::Value, "Level"),
        ("Actor", Namespace::Function, "SetTimer"),
    ];
    for (class, namespace, name) in members {
        let Some(class_id) = project.class(class) else {
            continue;
        };
        if let Some(declaration) = project.lookup(class_id, namespace, name).found() {
            subjects.push((format!("{class}.{name}"), Subject::Declaration(declaration)));
        }
    }

    for (label, subject) in subjects {
        let started = std::time::Instant::now();
        let uses = project_refs::uses(&project, subject);
        let name = project_refs::subject_name(&project, subject);
        let mut bad = Vec::new();
        let mut seen: HashMap<(PathBuf, usize), ()> = HashMap::new();
        for found in uses.found.iter().chain(&uses.uncertain) {
            let path = project.origin(found.class).path.clone();
            let text = &texts[&path];
            let at = text.get(found.span.clone()).unwrap_or("<bad span>");
            if !at.eq_ignore_ascii_case(name.as_str()) {
                bad.push(format!("{}:{}: {at:?}", path.display(), found.span.start));
            }
            seen.insert((path, found.span.start), ());
        }
        // The words of the name that aren't uses, in code.
        let mut left = Vec::new();
        for class in project.classes() {
            let path = project.origin(class).path.clone();
            let text = &texts[&path];
            for token in lex(text) {
                if token.kind == TokenKind::Identifier
                    && text[token.span.clone()].eq_ignore_ascii_case(name.as_str())
                    && !seen.contains_key(&(path.clone(), token.span.start))
                {
                    let line = text[..token.span.start].matches('\n').count() + 1;
                    let shown = text.lines().nth(line - 1).unwrap_or("").trim();
                    left.push(format!("{}:{line}: {shown}", path.display()));
                }
            }
        }
        eprintln!(
            "{label}: {} found, {} uncertain, {} other words, {} wrong spans, {:?}",
            uses.found.len(),
            uses.uncertain.len(),
            left.len(),
            bad.len(),
            started.elapsed()
        );
        for line in bad.iter().take(5) {
            eprintln!("  WRONG {line}");
        }
        for line in uses.uncertain.iter().take(6) {
            let path = &project.origin(line.class).path;
            let text = &texts[path];
            let n = text[..line.span.start].matches('\n').count();
            let shown = text.lines().nth(n).unwrap_or("").trim();
            eprintln!("  uncertain {}:{}: {shown}", path.display(), n + 1);
        }
        for line in left.iter().step_by((left.len() / 12).max(1)).take(12) {
            eprintln!("  other {line}");
        }
        assert!(bad.is_empty(), "{label}");
    }
}
