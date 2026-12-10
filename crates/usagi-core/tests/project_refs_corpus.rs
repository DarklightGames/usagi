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
        ("Actor", Namespace::Value, "PHYS_Falling"),
        ("Actor", Namespace::Value, "ROLE_Authority"),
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

/// Members of sampled classes renamed one after another, in memory: after
/// each, the changed files parse, and the same declaration has the same uses,
/// none uncertain, with no problems the project didn't have before. Run it
/// like `corpus`, with `rename_members` for the test.
#[test]
#[ignore]
fn rename_members() {
    use usagi_core::symbols::{ScopeKind, SymbolKind};
    use usagi_core::{Declaration, Project};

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
    let mut project = Project::build(built);
    let problems = project.problems().len();
    let mut classes: Vec<_> = project.classes().collect();
    classes.sort_by_key(|&c| project.origin(c).path.clone());
    let (mut renamed, mut skipped) = (0, HashMap::<String, usize>::new());
    for (n, class) in classes.into_iter().enumerate().step_by(37) {
        let table = project.table(class);
        let members: Vec<Declaration> = table
            .iter()
            .filter(|(_, s)| {
                matches!(
                    s.kind,
                    SymbolKind::Variable { .. }
                        | SymbolKind::Function { .. }
                        | SymbolKind::Const { .. }
                        | SymbolKind::State { .. }
                        | SymbolKind::Struct
                        | SymbolKind::Enum
                        | SymbolKind::EnumValue { .. }
                        | SymbolKind::StructMember { .. }
                ) && !matches!(table.scope(s.scope).kind, ScopeKind::Function(_))
            })
            .map(|(symbol, _)| Declaration { class, symbol })
            .collect();
        if members.is_empty() {
            continue;
        }
        let declaration = members[n % members.len()];
        let subject = Subject::Declaration(declaration);
        let label = format!(
            "{}.{}",
            project.name(class),
            project.symbol(declaration).name.as_str()
        );
        let uses = project_refs::uses(&project, subject);
        if !uses.uncertain.is_empty() {
            *skipped.entry("uncertain".into()).or_default() += 1;
            continue;
        }
        if let Err(why) = project_refs::check_rename(&project, subject, "Zq_Renamed", &uses) {
            let why = why.split('`').next().unwrap_or("").to_string();
            *skipped.entry(why).or_default() += 1;
            continue;
        }
        let mut by_file: HashMap<PathBuf, Vec<std::ops::Range<usize>>> = HashMap::new();
        for found in &uses.found {
            let path = project.origin(found.class).path.clone();
            by_file.entry(path).or_default().push(found.span.clone());
        }
        let mut changed = Vec::new();
        for (path, mut spans) in by_file {
            let mut text = texts[&path].clone();
            spans.sort_by_key(|s| std::cmp::Reverse(s.start));
            for span in spans {
                text.replace_range(span, "Zq_Renamed");
            }
            let result = parse_program(&text).unwrap_or_else(|e| panic!("{label}: {e:?}"));
            let target = (project.classes())
                .find(|&c| project.origin(c).path == path)
                .unwrap();
            if project.replace_table(target, result.symbols).is_err() {
                panic!(
                    "{label}: {} changed its place in the project",
                    path.display()
                );
            }
            changed.push((path, text));
        }
        texts.extend(changed);
        let after = project_refs::uses(&project, subject);
        assert_eq!(after.found.len(), uses.found.len(), "{label}");
        assert!(after.uncertain.is_empty(), "{label}");
        assert_eq!(project.problems().len(), problems, "{label}");
        renamed += 1;
        eprintln!("{label}: {} uses", uses.found.len());
    }
    eprintln!("{renamed} renamed; not: {skipped:#?}");
}
