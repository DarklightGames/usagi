//! Parsing and linting one file.

use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use pest::error::InputLocation;
use usagi_core::SymbolTable;
use usagi_core::source::LineIndex;
use usagi_core::{
    Applicability, Lint, ParseMode, ParseOptions, ParsingError, Precedences, ProgramError,
    ProgramErrorSeverity, check_file_name, parse_bytes_with_precedences,
};

/// What parsing a file produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// Parsed with nothing to recover from.
    Ok,
    /// Parsed, but permissive parsing recovered from problems.
    Recovered,
    /// Recovered problems, rejected by `--strict`.
    StrictError,
    /// A syntax error.
    SyntaxError,
    /// The parser panicked.
    Panic,
    /// The file couldn't be read.
    IoError,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Recovered => "recovered",
            Outcome::StrictError => "strict_error",
            Outcome::SyntaxError => "syntax_error",
            Outcome::Panic => "panic",
            Outcome::IoError => "io_error",
        }
    }

    /// Whether the outcome is a failure of the file as a whole.
    pub fn is_failure(self) -> bool {
        !matches!(self, Outcome::Ok | Outcome::Recovered)
    }
}

/// What a problem is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Lint(Lint),
    /// A problem that permissive parsing recovered from.
    Recovered,
    SyntaxError,
    Panic,
    IoError,
}

impl Kind {
    /// The code shown for the problem.
    pub fn code(self) -> &'static str {
        match self {
            Kind::Lint(lint) => lint.code(),
            Kind::Recovered => "parse",
            Kind::SyntaxError => "syntax",
            Kind::Panic => "panic",
            Kind::IoError => "io",
        }
    }

    /// The name shown for the problem.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Lint(lint) => lint.name(),
            Kind::Recovered => "recovered-problem",
            Kind::SyntaxError => "syntax-error",
            Kind::Panic => "internal-error",
            Kind::IoError => "io-error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Problem {
    pub kind: Kind,
    pub message: String,
    pub is_error: bool,
    /// Byte range in the source.
    pub start: usize,
    pub end: usize,
    /// 1-based line and column of `start` and `end`.
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    /// The title of the problem's fix, and whether it's safe to apply.
    pub fix: Option<(String, Applicability)>,
}

/// The result of checking one file.
pub struct FileReport {
    pub path: PathBuf,
    pub source: String,
    pub outcome: Outcome,
    pub problems: Vec<Problem>,
    /// The syntax tree, when asked for.
    pub ast: Option<String>,
    /// With fixing: the source before fixes, if any were applied.
    pub original: Option<String>,
    /// With fixing: the fixed file's bytes, in its original encoding.
    pub fixed_bytes: Option<Vec<u8>>,
    /// With fixing: the number of fixes applied.
    pub fixed: usize,
    /// The file's symbol table, when asked for (`CheckOptions::project`).
    pub symbols: Option<SymbolTable>,
    /// The fixes to apply of the problems the project lints found, which are
    /// applied once they've all run (see [`apply_project_fixes`]).
    pub project_fixes: Vec<usagi_core::Fix>,
}

pub struct CheckOptions<'a> {
    /// How the game groups expressions by their operators (see
    /// [`usagi_core::Precedences`]).
    pub precedences: &'a Precedences,
    pub strict: bool,
    pub lint: bool,
    pub ast: bool,
    /// Keep each file's symbol table, to index the classes of a project.
    pub project: bool,
    /// Apply the fixes up to this applicability: `Safe` for the safe ones,
    /// `Unsafe` for all (in memory; the caller writes or diffs the result).
    pub fix: Option<Applicability>,
    /// Whether a lint is reported for a file.
    pub is_enabled: &'a (dyn Fn(&Path, Lint) -> bool + Sync),
    /// How many files to check at once.
    pub jobs: usize,
}

/// Adds the problems of the lints that look at other classes, which are
/// found once the project is indexed, to the report of their file, keeping
/// the fixes up to `fixes` to apply (see [`CheckOptions::fix`]).
pub fn add_project_errors(
    report: &mut FileReport,
    errors: &[ProgramError],
    is_enabled: &dyn Fn(&Path, Lint) -> bool,
    fixes: Option<Applicability>,
) {
    let index = LineIndex::new(&report.source);
    for error in errors {
        let Some(lint) = error.lint else { continue };
        if !is_enabled(&report.path, lint) {
            continue;
        }
        let mut problem = Problem::new(
            Kind::Lint(lint),
            error.message.clone(),
            &report.source,
            &index,
            error.span.start,
            error.span.end,
        );
        problem.is_error = error.severity == ProgramErrorSeverity::Error;
        if let Some(fix) = &error.fix {
            problem.fix = Some((fix.title.clone(), fix.applicability));
            if fixes.is_some_and(|fixes| fix.applicability <= fixes) {
                report.project_fixes.push(fix.clone());
            }
        }
        report.problems.push(problem);
    }
    report
        .problems
        .sort_by_key(|p| (p.start, p.end, p.kind.code()));
}

/// Applies the project lints' safe fixes to each report's source (after any
/// fixes made while checking it), as if they'd been made while checking:
/// `source`, `original`, `fixed_bytes` and `fixed` say what changed. Returns
/// how many were applied. The problems aren't updated: lint the files again
/// to see what's left.
pub fn apply_project_fixes(reports: &mut [FileReport]) -> usize {
    let mut total = 0;
    for report in reports {
        if report.project_fixes.is_empty() {
            continue;
        }
        let (text, count) = usagi_core::fix::apply(&report.source, &report.project_fixes);
        let bytes = match &report.fixed_bytes {
            Some(bytes) => bytes.clone(),
            None => std::fs::read(&report.path).unwrap_or_default(),
        };
        let encoding = usagi_core::decode_source(&bytes).encoding;
        // A fix whose text the file's encoding can't store isn't applied.
        let Some(encoded) = usagi_core::encode(&text, encoding) else {
            continue;
        };
        if count == 0 {
            continue;
        }
        let before = std::mem::replace(&mut report.source, text);
        report.original.get_or_insert(before);
        report.fixed_bytes = Some(encoded);
        report.fixed += count;
        total += count;
    }
    total
}

pub fn check_file(path: &Path, options: &CheckOptions) -> FileReport {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) => {
            return FileReport {
                path: path.to_path_buf(),
                source: String::new(),
                outcome: Outcome::IoError,
                problems: vec![Problem::at(Kind::IoError, e.to_string(), "", 0, 0)],
                ast: None,
                original: None,
                fixed_bytes: None,
                fixed: 0,
                symbols: None,
                project_fixes: Vec::new(),
            };
        }
    };
    let original = usagi_core::decode(&bytes);
    let mut fixed_bytes = None;
    let mut fixed = 0;
    let mut source = original.clone();
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        if let Some(fixes) = options.fix {
            let (bytes, count) = fix_bytes(path, &bytes, options, fixes);
            if count > 0 {
                source = usagi_core::decode(&bytes);
                fixed_bytes = Some(bytes);
                fixed = count;
            }
        }
        // Decoded again by `parse_bytes`, which is cheap next to parsing.
        check_source(
            path,
            fixed_bytes.as_deref().unwrap_or(&bytes),
            &source,
            options,
        )
    }));
    let (outcome, problems, ast, symbols) = match result {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "the parser panicked".to_string());
            let problem = Problem::at(Kind::Panic, message, &source, 0, 0);
            (Outcome::Panic, vec![problem], None, None)
        }
    };
    FileReport {
        path: path.to_path_buf(),
        original: fixed_bytes.is_some().then_some(original),
        source,
        outcome,
        problems,
        ast,
        fixed_bytes,
        fixed,
        symbols,
        project_fixes: Vec::new(),
    }
}

/// The most rounds of fixing: each round re-lints the fixed text, which
/// picks up fixes that overlapped one applied in the round before.
const MAX_FIX_ROUNDS: usize = 10;

/// Applies the safe fixes of the enabled lints until there are none left.
/// Returns the fixed bytes, in the file's own encoding, and the number of
/// fixes applied.
/// Applies the fixes up to `fixes` (see [`CheckOptions::fix`]).
fn fix_bytes(
    path: &Path,
    bytes: &[u8],
    options: &CheckOptions,
    fixes: Applicability,
) -> (Vec<u8>, usize) {
    let mode = if options.strict {
        ParseMode::Strict
    } else {
        ParseMode::Permissive
    };
    let mut bytes = bytes.to_vec();
    let mut total = 0;
    for _ in 0..MAX_FIX_ROUNDS {
        let Ok(mut parsed) =
            parse_bytes_with_precedences(&bytes, &ParseOptions { mode }, options.precedences)
        else {
            break;
        };
        // Otherwise a suppression of its lint would be removed as unused.
        if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
            check_file_name(&mut parsed.result, &parsed.source.text, stem);
        }
        let fixes = parsed.result.errors.iter().filter_map(|e| {
            let lint = e.lint?;
            let fix = e.fix.as_ref()?;
            (fix.applicability <= fixes && (options.is_enabled)(path, lint)).then_some(fix)
        });
        let (text, count) = usagi_core::fix::apply(&parsed.source.text, fixes);
        // A fix whose text the file's encoding can't store isn't applied.
        let Some(encoded) = usagi_core::encode(&text, parsed.source.encoding) else {
            break;
        };
        if count == 0 {
            break;
        }
        bytes = encoded;
        total += count;
    }
    (bytes, total)
}

fn check_source(
    path: &Path,
    bytes: &[u8],
    source: &str,
    options: &CheckOptions,
) -> (Outcome, Vec<Problem>, Option<String>, Option<SymbolTable>) {
    let mode = if options.strict {
        ParseMode::Strict
    } else {
        ParseMode::Permissive
    };
    let index = LineIndex::new(source);
    let problem = |kind: Kind, error: &ProgramError| {
        let mut problem = Problem::new(
            kind,
            error.message.clone(),
            source,
            &index,
            error.span.start,
            error.span.end,
        );
        problem.is_error = error.severity == ProgramErrorSeverity::Error;
        problem.fix = error
            .fix
            .as_ref()
            .map(|f| (f.title.clone(), f.applicability));
        problem
    };
    match parse_bytes_with_precedences(bytes, &ParseOptions { mode }, options.precedences) {
        Ok(parsed) => {
            let mut result = parsed.result;
            let mut problems = Vec::new();
            let mut outcome = Outcome::Ok;
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                check_file_name(&mut result, &parsed.source.text, stem);
            }
            for error in &result.errors {
                match error.lint {
                    None => {
                        outcome = Outcome::Recovered;
                        problems.push(problem(Kind::Recovered, error));
                    }
                    Some(lint) if options.lint && (options.is_enabled)(path, lint) => {
                        problems.push(problem(Kind::Lint(lint), error));
                    }
                    Some(_) => {}
                }
            }
            let ast = options.ast.then(|| format!("{:#?}", result.program));
            (
                outcome,
                problems,
                ast,
                options.project.then_some(result.symbols),
            )
        }
        Err(ParsingError::Strict(errors)) => {
            let problems = errors
                .iter()
                .map(|e| {
                    let mut p = problem(Kind::Recovered, e);
                    p.is_error = true;
                    p
                })
                .collect();
            (Outcome::StrictError, problems, None, None)
        }
        Err(ParsingError::PestError(e)) => {
            let (start, end) = match e.location {
                InputLocation::Pos(p) => (p, p),
                InputLocation::Span(span) => span,
            };
            let message = e.variant.message().to_string();
            let problem = Problem::new(Kind::SyntaxError, message, source, &index, start, end);
            (Outcome::SyntaxError, vec![problem], None, None)
        }
        Err(other) => {
            let problem = Problem::at(Kind::SyntaxError, format!("{:?}", other), source, 0, 0);
            (Outcome::SyntaxError, vec![problem], None, None)
        }
    }
}

impl Problem {
    fn new(
        kind: Kind,
        message: String,
        source: &str,
        index: &LineIndex,
        start: usize,
        end: usize,
    ) -> Self {
        let (line, column) = index.line_column(source, start);
        let (end_line, end_column) = index.line_column(source, end.max(start));
        Problem {
            kind,
            message,
            is_error: true,
            start,
            end: end.max(start),
            line,
            column,
            end_line,
            end_column,
            fix: None,
        }
    }

    fn at(kind: Kind, message: String, source: &str, start: usize, end: usize) -> Self {
        Problem::new(kind, message, source, &LineIndex::new(source), start, end)
    }
}

/// The parser recurses deeply on some inputs.
pub const STACK_SIZE: usize = 256 * 1024 * 1024;

/// Checks `files` in parallel. Reports come back in the order of `files`,
/// with each file's problems sorted by position.
pub fn check_all(files: &[PathBuf], options: &CheckOptions) -> Result<Vec<FileReport>, String> {
    check_all_with(files, options, &|| {})
}

/// `check_all`, calling `on_checked` (from any thread) as each file is done.
pub fn check_all_with(
    files: &[PathBuf],
    options: &CheckOptions,
    on_checked: &(dyn Fn() + Sync),
) -> Result<Vec<FileReport>, String> {
    use rayon::prelude::*;
    panic::set_hook(Box::new(|_| {})); // panics are reported as problems
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(options.jobs.max(1))
        .start_handler(|_| lower_priority())
        .stack_size(STACK_SIZE)
        .build()
        .map_err(|e| e.to_string())?;
    let mut reports: Vec<FileReport> = pool.install(|| {
        files
            .par_iter()
            .map(|path| {
                let report = check_file(path, options);
                on_checked();
                report
            })
            .collect()
    });
    for report in &mut reports {
        report
            .problems
            .sort_by_key(|p| (p.start, p.end, p.kind.code()));
    }
    Ok(reports)
}

/// Reads the classes of `files`, which aren't being checked: each one's
/// symbol table, leaving out a file that can't be read or parsed.
pub fn index_all(
    files: &[PathBuf],
    jobs: usize,
    precedences: &Precedences,
) -> Result<Vec<(PathBuf, SymbolTable)>, String> {
    use rayon::prelude::*;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(jobs.max(1))
        .start_handler(|_| lower_priority())
        .stack_size(STACK_SIZE)
        .build()
        .map_err(|e| e.to_string())?;
    let options = ParseOptions {
        mode: ParseMode::Permissive,
    };
    Ok(pool.install(|| {
        files
            .par_iter()
            .filter_map(|path| {
                let bytes = std::fs::read(path).ok()?;
                let parsed = panic::catch_unwind(AssertUnwindSafe(|| {
                    parse_bytes_with_precedences(&bytes, &options, precedences)
                }));
                let symbols = parsed.ok()?.ok()?.result.symbols;
                Some((path.clone(), symbols))
            })
            .collect()
    }))
}

/// Lowers the calling thread's scheduling priority (and that of the threads
/// and processes it starts), so that a big check doesn't make the rest of the
/// machine unresponsive.
#[cfg(unix)]
pub fn lower_priority() {
    // SAFETY: setpriority has no memory-safety preconditions. On Linux, `0`
    // means the calling thread; elsewhere, the process. A failure (e.g. a
    // priority already lower) is harmless, so it's ignored.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS as _, 0, 10);
    }
}

/// Does nothing: Windows has no equivalent that's inherited the same way.
#[cfg(not(unix))]
pub fn lower_priority() {}
