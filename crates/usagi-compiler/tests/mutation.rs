//! A differential test of the type-checking lints, with the compiler as the
//! oracle. Ignored unless `USAGI_ORACLE_MOD` and `USAGI_ORACLE_SOURCE` are set
//! as for `oracle.rs`.
//!
//! The functions of a package's source are compiled as they are (the ones
//! that don't compile are left out), then once for each of many small
//! mutations of them: an expression replaced by a literal of another type.
//! The compiler says whether UCC would reject the mutant, and the lints say
//! whether `usagi lint` would. Where they disagree:
//!
//! - the compiler rejects it and C025 is silent: a blind spot of the lint;
//! - the compiler accepts it and C025 reports it: a false positive.
//!
//! `USAGI_MUTATE_PACKAGES` lists the packages to mutate (default
//! `DH_Artillery`), `USAGI_MUTATE_STRIDE` takes every nth site (default 1),
//! `USAGI_MUTATE_EXAMPLES` how many examples to show of each kind of
//! disagreement (default 3), and `USAGI_MUTATE_VERBOSE` lists the functions
//! left out, and why.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;
use usagi_compiler::{Env, Linker, compile_function};
use usagi_core::ast::{FunctionDeclaration, ProgramStatement, StateStatement};
use usagi_core::lexer::{Token, TokenKind, lex};
use usagi_core::source::decode;
use usagi_core::{ClassId, Lint, Origin, Precedences, Project, project_lint};
use usagi_pkg::archive::NameRef;
use usagi_pkg::{ObjectRef, Package};
use usagi_runtime::game::Game;

/// Finds objects in a package UCC wrote, by path.
struct OracleLinker {
    package: Arc<Package>,
    objects: HashMap<String, ObjectRef>,
    missing: Vec<String>,
    depends: Vec<String>,
}

impl OracleLinker {
    fn new(package: Arc<Package>) -> OracleLinker {
        let mut objects = HashMap::new();
        for i in 0..package.imports().len() {
            let object = ObjectRef::Import(i);
            if let Some(path) = package.full_path(object) {
                objects.insert(path.to_lowercase(), object);
            }
        }
        for i in 0..package.exports().len() {
            let object = ObjectRef::Export(i);
            if let Some(path) = package.full_path(object) {
                objects.insert(path.to_lowercase(), object);
            }
        }
        OracleLinker {
            package,
            objects,
            missing: Vec::new(),
            depends: Vec::new(),
        }
    }
}

impl OracleLinker {
    fn find_in_group(&self, path: &str) -> Option<ObjectRef> {
        let lower = path.to_lowercase();
        // A bare name is found in any package.
        let Some((package, name)) = lower.split_once('.') else {
            let suffix = format!(".{lower}");
            return self
                .objects
                .iter()
                .find(|(full, _)| full.ends_with(&suffix))
                .map(|(_, object)| *object);
        };
        let (prefix, suffix) = (format!("{package}."), format!(".{name}"));
        self.objects
            .iter()
            .find(|(full, _)| full.starts_with(&prefix) && full.ends_with(&suffix))
            .map(|(_, object)| *object)
    }
}

impl Linker for OracleLinker {
    fn depend(&mut self, class: &str) {
        self.depends.push(class.to_string());
    }

    fn object(&mut self, path: &str) -> ObjectRef {
        match self.objects.get(&path.to_lowercase()) {
            Some(object) => *object,
            // `Package.Name` for an object in a group of the package: UCC
            // finds it wherever it is in there.
            None if self.find_in_group(path).is_some() => self.find_in_group(path).unwrap(),
            None => {
                self.missing.push(path.to_string());
                ObjectRef::Null
            }
        }
    }

    fn name(&mut self, name: &str) -> NameRef {
        match self
            .package
            .names()
            .iter()
            .position(|n| n.name.eq_ignore_ascii_case(name))
        {
            Some(i) => NameRef(i as i32),
            None => {
                self.missing.push(format!("name {name}"));
                NameRef(-1)
            }
        }
    }
}

/// Literals of each type, to put where something else is.
const LITERALS: &[&str] = &["\"\"", "1", "1.5", "true", "'Zz'", "None", "vect(1,2,3)"];

fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            source_files(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("uc"))
        {
            out.push(path);
        }
    }
}

/// A place in a function's code where an expression is: its byte range.
type Site = std::ops::Range<usize>;

fn text_of<'a>(text: &'a str, token: &Token) -> &'a str {
    &text[token.span.clone()]
}

fn is_punct(text: &str, token: &Token, c: &str) -> bool {
    token.kind == TokenKind::Punctuation && text_of(text, token) == c
}

/// The index after the group that opens at `open` (a `(` or `[`).
fn group_end(text: &str, tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        if token.kind != TokenKind::Punctuation {
            continue;
        }
        match text_of(text, token) {
            "(" | "[" => depth += 1,
            ")" | "]" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The index after the postfix chain that starts at `start`: names, members,
/// calls and indices, as `A.B(c)[d].E`.
fn chain_end(text: &str, tokens: &[Token], start: usize) -> Option<usize> {
    let mut i = if is_punct(text, &tokens[start], "(") {
        group_end(text, tokens, start)?
    } else {
        start + 1
    };
    loop {
        match tokens.get(i) {
            Some(t) if is_punct(text, t, ".") => match tokens.get(i + 1) {
                Some(n) if matches!(n.kind, TokenKind::Identifier | TokenKind::Keyword) => i += 2,
                _ => return Some(i),
            },
            Some(t) if is_punct(text, t, "(") || is_punct(text, t, "[") => {
                i = group_end(text, tokens, i)?
            }
            Some(t) if t.kind == TokenKind::ObjectPath => i += 1,
            _ => return Some(i),
        }
    }
}

/// Whether an `=` at `i` assigns, as opposed to being part of `==`, `<=`,
/// `>=` or `!=`.
fn is_assignment(text: &str, tokens: &[Token], i: usize) -> bool {
    if !is_punct(text, &tokens[i], "=") {
        return false;
    }
    let next_equals = tokens
        .get(i + 1)
        .is_some_and(|t| is_punct(text, t, "=") && t.span.start == tokens[i].span.end);
    let after_comparison = i > 0
        && tokens[i - 1].span.end == tokens[i].span.start
        && matches!(text_of(text, &tokens[i - 1]), "=" | "<" | ">" | "!");
    !next_equals && !after_comparison
}

/// The expressions in `range` of `text` (a function's body) worth replacing:
/// each postfix chain in an operand position, and each whole expression
/// between delimiters (an argument, an operand of `return`, the right side
/// of an assignment, a condition).
fn sites(text: &str, range: Site) -> Vec<Site> {
    let all = lex(&text[range.clone()]);
    let tokens: Vec<Token> = all
        .into_iter()
        .filter(|t| {
            !matches!(
                t.kind,
                TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
            )
        })
        .map(|t| Token {
            kind: t.kind,
            span: t.span.start + range.start..t.span.end + range.start,
        })
        .collect();
    let mut out: Vec<Site> = Vec::new();
    let mut in_local = false;
    for (i, token) in tokens.iter().enumerate() {
        let word = text_of(text, token).to_lowercase();
        if token.kind == TokenKind::Keyword && (word == "local" || word == "const") {
            in_local = true;
        }
        if is_punct(text, token, ";") {
            in_local = false;
        }
        if in_local || i == 0 {
            continue;
        }
        let prev = &tokens[i - 1];
        let prev_word = text_of(text, prev).to_lowercase();
        // Whole expressions begin after these.
        let after_delimiter = (prev.kind == TokenKind::Punctuation
            && matches!(prev_word.as_str(), "(" | "," | "["))
            || is_assignment(text, &tokens, i - 1)
            || (prev.kind == TokenKind::Keyword && matches!(prev_word.as_str(), "return" | "case"));
        if after_delimiter {
            // To the delimiter that closes it.
            let mut depth = 0usize;
            let mut end = None;
            for (j, t) in tokens.iter().enumerate().skip(i) {
                if t.kind != TokenKind::Punctuation {
                    continue;
                }
                match text_of(text, t) {
                    "(" | "[" => depth += 1,
                    ")" | "]" if depth > 0 => depth -= 1,
                    ")" | "]" | "," | ";" | ":" if depth == 0 => {
                        end = Some(j);
                        break;
                    }
                    _ => {}
                }
            }
            if let Some(end) = end
                && end > i
            {
                out.push(token.span.start..tokens[end - 1].span.end);
            }
        }
        // The chain, in an operand position.
        let starts = match token.kind {
            TokenKind::Identifier | TokenKind::Number | TokenKind::String | TokenKind::Name => true,
            TokenKind::Keyword => matches!(
                word.as_str(),
                "none"
                    | "true"
                    | "false"
                    | "self"
                    | "super"
                    | "default"
                    | "static"
                    | "vect"
                    | "rot"
            ),
            TokenKind::Punctuation => word == "(",
            _ => false,
        };
        let operand_position = (prev.kind == TokenKind::Punctuation
            && !matches!(
                prev_word.as_str(),
                ")" | "]" | "}" | ";" | "{" | "." | ":" | "'"
            ))
            || (prev.kind == TokenKind::Keyword && matches!(prev_word.as_str(), "return" | "case"));
        if !starts || !operand_position {
            continue;
        }
        let Some(end) = chain_end(text, &tokens, i) else {
            continue;
        };
        // Not the target of an assignment or increment.
        if let Some(next) = tokens.get(end)
            && next.kind == TokenKind::Punctuation
        {
            let n = text_of(text, next);
            let adjacent_assign = matches!(n, "+" | "-" | "*" | "/" | "$" | "@" | "|" | "&" | "^")
                && tokens
                    .get(end + 1)
                    .is_some_and(|t| is_punct(text, t, "=") || is_punct(text, t, n));
            if is_assignment(text, &tokens, end) || adjacent_assign {
                continue;
            }
        }
        if matches!(prev_word.as_str(), "+" | "-")
            && i >= 2
            && text_of(text, &tokens[i - 2]) == prev_word
        {
            continue;
        }
        out.push(token.span.start..tokens[end - 1].span.end);
    }
    out.sort_by_key(|s| (s.start, s.end));
    out.dedup();
    out
}

/// What the compiler said, without the names and numbers in it.
fn shape(message: &str) -> String {
    let message = message.split(" [line ").next().unwrap_or(message);
    let mut out = String::new();
    let mut quoted = false;
    for c in message.chars() {
        match c {
            '\'' => {
                quoted = !quoted;
                if quoted {
                    out.push_str("'_'");
                }
            }
            _ if quoted => {}
            c if c.is_ascii_digit() => {}
            c => out.push(c),
        }
    }
    out
}

/// A function in the source: where its code is, and the state it's in.
struct Job {
    state: Option<String>,
    name: String,
    body: Site,
}

fn jobs(program: &usagi_core::ast::Program) -> Vec<Job> {
    let mut out = Vec::new();
    let mut add = |state: Option<String>, f: &usagi_core::ast::AstNode<FunctionDeclaration>| {
        if let Some(body) = &f.data.body {
            out.push(Job {
                state,
                name: f.data.name.string.clone(),
                body: body.span.start..body.span.end,
            });
        }
    };
    for statement in &program.statements {
        match &statement.data {
            ProgramStatement::FunctionDeclaration(f) => add(None, f),
            ProgramStatement::StateDeclaration(state) => {
                for inner in &state.statements {
                    if let StateStatement::FunctionDeclaration(f) = inner {
                        add(Some(state.name.string.clone()), f);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[derive(Default)]
struct Tally {
    mutants: usize,
    unparsed: usize,
    both_reject: usize,
    both_accept: usize,
    unsupported: usize,
    skipped_functions: usize,
    /// The compiler rejects it and the lint is silent, by the compiler's
    /// message: how many, and examples.
    blind: BTreeMap<String, (usize, Vec<String>)>,
    /// The compiler accepts it and the lint reports it.
    false_positives: Vec<String>,
    /// What the lint said where the compiler rejected it.
    agreed: BTreeMap<String, usize>,
}

/// Compiles the function of `job` in `text`: the compiler's message, or
/// `None` if it compiles.
fn compile_job(
    env: &Env,
    packages: &usagi_pkg::Packages,
    package: &Arc<Package>,
    class: &usagi_pkg::Scope,
    path: &str,
    text: &str,
    program: &usagi_core::ast::Program,
    job: &Job,
) -> Option<Result<(), String>> {
    let declaration = program.statements.iter().find_map(|s| match &s.data {
        ProgramStatement::FunctionDeclaration(f)
            if job.state.is_none()
                && f.data.name.string == job.name
                && f.data
                    .body
                    .as_ref()
                    .is_some_and(|b| b.span.start == job.body.start) =>
        {
            Some(&f.data)
        }
        ProgramStatement::StateDeclaration(state)
            if job.state.as_deref() == Some(state.name.string.as_str()) =>
        {
            state.statements.iter().find_map(|inner| match inner {
                StateStatement::FunctionDeclaration(f)
                    if f.data.name.string == job.name
                        && f.data
                            .body
                            .as_ref()
                            .is_some_and(|b| b.span.start == job.body.start) =>
                {
                    Some(&f.data)
                }
                _ => None,
            })
        }
        _ => None,
    })?;
    let name = &job.name;
    let found: Option<Arc<usagi_pkg::FunctionDecl>> = match &job.state {
        None => packages
            .own_functions(class)?
            .into_iter()
            .find(|f| f.name.eq_ignore_ascii_case(name)),
        Some(state) => packages
            .find_state_functions(class, state, name)
            .unwrap_or_default()
            .into_iter()
            .find(|f| {
                env.path(&f.scope).to_lowercase()
                    == format!("{path}.{state}.{}", f.name).to_lowercase()
            }),
    };
    let function = found?;
    let mut linker = OracleLinker::new(Arc::clone(package));
    let result = match &job.state {
        None => compile_function(env, &mut linker, class, &function, declaration, text),
        Some(state) => usagi_compiler::compile_state_function(
            env,
            &mut linker,
            class,
            state,
            &function,
            declaration,
            text,
        ),
    };
    Some(result.map(|_| ()).map_err(|e| e.to_string()))
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].bytes().filter(|b| *b == b'\n').count() + 1
}

#[test]
#[ignore = "needs a compiled mod, see the module's documentation"]
fn lints_agree_with_the_compiler_on_mutated_code() {
    let (Ok(mod_dir), Ok(source)) = (
        std::env::var("USAGI_ORACLE_MOD"),
        std::env::var("USAGI_ORACLE_SOURCE"),
    ) else {
        panic!("set USAGI_ORACLE_MOD and USAGI_ORACLE_SOURCE");
    };
    let names: Vec<String> = std::env::var("USAGI_MUTATE_PACKAGES")
        .unwrap_or("DH_Artillery".into())
        .split(',')
        .map(str::to_string)
        .collect();
    let stride: usize = std::env::var("USAGI_MUTATE_STRIDE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1);
    let examples: usize = std::env::var("USAGI_MUTATE_EXAMPLES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    let precedences = Precedences::stock();
    let options = Default::default();

    // The project the lints run in: all the source.
    let started = std::time::Instant::now();
    let mut all = Vec::new();
    for entry in std::fs::read_dir(&source).expect("source").flatten() {
        let classes = entry.path().join("Classes");
        if classes.is_dir() {
            let package = entry.file_name().to_string_lossy().to_string();
            let mut files = Vec::new();
            source_files(&classes, &mut files);
            all.extend(files.into_iter().map(|f| (package.clone(), f)));
        }
    }
    let files: Vec<(Origin, usagi_core::symbols::SymbolTable)> = all
        .par_iter()
        .filter_map(|(package, path)| {
            let text = decode(&std::fs::read(path).ok()?);
            let parsed =
                usagi_core::parse_program_with_precedences(&text, &options, &precedences).ok()?;
            Some((
                Origin {
                    root: 0,
                    package: Some(package.clone()),
                    path: path.clone(),
                },
                parsed.symbols,
            ))
        })
        .collect();
    let mut project = Project::build(files);
    eprintln!(
        "{} classes indexed in {:?}",
        project.len(),
        started.elapsed()
    );
    let class_of: HashMap<PathBuf, ClassId> = project
        .classes()
        .map(|c| (project.origin(c).path.clone(), c))
        .collect();

    let game = Game::find(Path::new(&mod_dir)).expect("a game");
    let packages = Arc::new(game.packages());
    let env = Env::new(Arc::clone(&packages));
    let only_c025 = |lint: Lint| lint == Lint::TypeMismatch;
    let mut tally = Tally::default();

    for name in &names {
        let package = packages.get(name).expect("the compiled package");
        let mut files = Vec::new();
        source_files(&Path::new(&source).join(name).join("Classes"), &mut files);
        for file in files {
            let text = decode(&std::fs::read(&file).expect("source"));
            let Ok(parsed) =
                usagi_core::parse_program_with_precedences(&text, &options, &precedences)
            else {
                continue;
            };
            let Some(class_name) = parsed
                .program
                .statements
                .iter()
                .find_map(|s| match &s.data {
                    ProgramStatement::ClassDeclaration(c) => Some(c.name.string.clone()),
                    _ => None,
                })
            else {
                continue;
            };
            let path = format!("{name}.{class_name}");
            let Some(class) = packages.class_scope(&path) else {
                continue;
            };
            let Some(id) = class_of.get(&file).copied() else {
                continue;
            };
            let shown = file
                .strip_prefix(&source)
                .unwrap_or(&file)
                .display()
                .to_string();
            for job in jobs(&parsed.program) {
                // It has to compile as it is.
                let base = compile_job(
                    &env,
                    &packages,
                    &package,
                    &class,
                    &path,
                    &text,
                    &parsed.program,
                    &job,
                );
                if !matches!(base, Some(Ok(()))) {
                    if std::env::var("USAGI_MUTATE_VERBOSE").is_ok() {
                        eprintln!("left out {path}.{}: {:?}", job.name, base);
                    }
                    tally.skipped_functions += 1;
                    continue;
                }
                for (n, site) in sites(&text, job.body.clone()).into_iter().enumerate() {
                    if n % stride != 0 {
                        continue;
                    }
                    for literal in LITERALS {
                        if &text[site.clone()] == *literal {
                            continue;
                        }
                        let mutant =
                            format!("{}{}{}", &text[..site.start], literal, &text[site.end..]);
                        tally.mutants += 1;
                        let Ok(mutated) = usagi_core::parse_program_with_precedences(
                            &mutant,
                            &options,
                            &precedences,
                        ) else {
                            tally.unparsed += 1;
                            continue;
                        };
                        let Some(job) = jobs(&mutated.program)
                            .into_iter()
                            .find(|j| j.state == job.state && j.name == job.name)
                        else {
                            tally.unparsed += 1;
                            continue;
                        };
                        let oracle = compile_job(
                            &env,
                            &packages,
                            &package,
                            &class,
                            &path,
                            &mutant,
                            &mutated.program,
                            &job,
                        );
                        let Some(oracle) = oracle else {
                            tally.unparsed += 1;
                            continue;
                        };
                        let hits = if project.replace_table(id, mutated.symbols).is_ok() {
                            project_lint::lint_selected(
                                &project_lint::Context::new(&project, &usagi_runtime::NoLibrary),
                                id,
                                &mutant,
                                &only_c025,
                            )
                            .into_iter()
                            .filter(|e| e.lint == Some(Lint::TypeMismatch))
                            .map(|e| e.message)
                            .collect::<Vec<_>>()
                        } else {
                            tally.unparsed += 1;
                            continue;
                        };
                        let at = format!(
                            "{shown}:{}: `{}` -> `{}`",
                            line_of(&text, site.start),
                            text[site.clone()].replace('\n', " "),
                            literal
                        );
                        match (oracle, hits.is_empty()) {
                            (Err(e), _) if e.starts_with("not yet compiled") => {
                                tally.unsupported += 1
                            }
                            (Err(_), false) => {
                                tally.both_reject += 1;
                                *tally.agreed.entry(shape(&hits[0])).or_default() += 1;
                            }
                            (Err(e), true) => {
                                let entry = tally.blind.entry(shape(&e)).or_default();
                                entry.0 += 1;
                                if entry.1.len() < examples {
                                    entry.1.push(format!("{at}\n        {e}"));
                                }
                            }
                            (Ok(()), false) => tally
                                .false_positives
                                .push(format!("{at}\n        {}", hits[0])),
                            (Ok(()), true) => tally.both_accept += 1,
                        }
                    }
                }
            }
            // The class's table as it was, for the next file's lints.
            if let Ok(base) =
                usagi_core::parse_program_with_precedences(&text, &options, &precedences)
            {
                let _ = project.replace_table(id, base.symbols);
            }
        }
    }

    println!("mutants: {}", tally.mutants);
    println!("  both reject:      {}", tally.both_reject);
    println!("  both accept:      {}", tally.both_accept);
    println!("  unsupported:      {}", tally.unsupported);
    println!("  not parsed:       {}", tally.unparsed);
    println!(
        "  functions left out (they don't compile as they are): {}",
        tally.skipped_functions
    );
    println!(
        "\nFALSE POSITIVES (the compiler accepts, C025 reports): {}",
        tally.false_positives.len()
    );
    for f in tally.false_positives.iter().take(50) {
        println!("  {f}");
    }
    let blind_total: usize = tally.blind.values().map(|(n, _)| n).sum();
    println!("\nBLIND SPOTS (the compiler rejects, C025 is silent): {blind_total}");
    let mut blind: Vec<_> = tally.blind.iter().collect();
    blind.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    for (message, (n, found)) in blind {
        println!("\n  {n:6}  {message}");
        for example in found {
            println!("      {example}");
        }
    }
    println!("\nAGREED, by what C025 said:");
    for (message, n) in &tally.agreed {
        println!("  {n:6}  {message}");
    }
    assert!(tally.false_positives.is_empty(), "C025 reports valid code");
}
