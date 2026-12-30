//! `usagi build`: compile out-of-date packages with UCC.
//!
//! The packages are the `EditPackages` of the INI that UCC reads, in order,
//! and their sources are in `<root>/<Package>/Classes`. UCC writes compiled
//! packages to `<root>/System`.
//!
//! - With a mod (`<root>/<Mod>`), the INI is the mod's `System/<Mod>.ini`
//!   (made from the game's and the mod's `Default.ini`, by UCC or by usagi's
//!   compiler, whichever builds first), the game's own packages (compiled already in `<root>/System`) are skipped, and the
//!   compiled packages are moved to `<root>/<Mod>/System`.
//! - Without one, the INI is one of the game's (`build.ini`), and the
//!   compiled packages stay in `<root>/System`.
//!
//! Which packages are up to date is tracked in a `.usagi-build.toml` (in the
//! mod folder, or the game directory) with a CRC of each package's sources.
//! A package is rebuilt when its sources change, and so is every package after
//! it in `EditPackages` (which may depend on it), unless
//! `--ignore-dependencies` is given. Locked packages (`build.locked`) are
//! never deleted or rebuilt; a build that would have to is an error.
//!
//! One build at a time runs in a game directory: a build waits for the build
//! lock (see `lock`) before it changes anything.

mod diagnostic;
pub mod hooks;
pub use usagi_runtime::ini;
mod localization;
mod lock;
mod manifest;
mod progress;
mod ucc;
mod ucl;
mod version;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use walkdir::WalkDir;

use crate::check::{self, CheckOptions};
use crate::cli::{OutputFormat, ProgressChoice};
use crate::output;
use ini::{Ini, Op};
use manifest::Manifest;
use progress::Reporter;
use usagi_runtime::localization::{ConfigFile, decode, encode};

/// The file that records which packages are up to date, in the mod folder
/// or the game directory.
pub const MANIFEST_FILE_NAME: &str = ".usagi-build.toml";

/// The folder, next to the manifest, where usagi's compiler keeps the
/// packages it compiles, to use one again when nothing it was made from has
/// changed (`usagi_compiler::Make::with_cache`).
pub const CACHE_DIR_NAME: &str = ".usagi-cache";

const EDITOR_SECTION: &str = "Editor.EditorEngine";

pub struct Options {
    pub root: PathBuf,
    /// The mod to build, or `None` to build without one.
    pub mod_name: Option<String>,
    /// Without a mod: the INI in `<root>/System` that UCC reads.
    pub ini: Option<String>,
    /// Globs of the packages never to delete or rebuild.
    pub locked: Vec<String>,
    pub clean: bool,
    /// Build even if another build holds the build lock.
    pub break_lock: bool,
    pub dumpint: bool,
    /// Export localization with UCC's DumpInt, one UCC per package, rather
    /// than in-process.
    pub ucc_dumpint: bool,
    pub compiler: crate::cli::Compiler,
    /// With usagi's compiler, the build of UCC whose code it writes.
    pub target: crate::cli::Target,
    pub debug: bool,
    pub ignore_dependencies: bool,
    /// With usagi's compiler, use packages compiled before again (see
    /// `CACHE_DIR_NAME`).
    pub cache: bool,
    pub check: bool,
    pub strict: bool,
    /// How many files to parse, or UCC processes to run, at once.
    pub jobs: usize,
    pub verbose: bool,
    pub color: bool,
    /// Whether to show live progress bars.
    pub progress: ProgressChoice,
    pub wine: String,
    pub version: Option<String>,
    pub version_class: Option<PathBuf>,
    /// Font files and folders, relative to the root, looked in before the
    /// system's (`build.fonts`).
    pub fonts: Vec<PathBuf>,
    /// The commands to run around the build (`build.pre-build` and
    /// `build.post-build`), or none with `--no-hooks`.
    pub hooks: hooks::Hooks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    UpToDate,
    /// Its sources changed.
    Changed,
    /// A package before it is being rebuilt.
    Dependency,
}

impl Status {
    fn describe(self) -> &'static str {
        match self {
            Status::UpToDate => "up to date",
            Status::Changed => "changed",
            Status::Dependency => "rebuilding because a dependency changed",
        }
    }
}

struct Package {
    name: String,
    status: Status,
    crc: u32,
    files: Vec<PathBuf>,
    locked: bool,
}

/// What a build compiles, and where: a mod, or the game itself.
struct Target {
    /// Shown when the build starts.
    label: String,
    /// The game's System folder, where UCC writes.
    sys_dir: PathBuf,
    /// Where compiled packages and localization go, if not `sys_dir`.
    out_dir: Option<PathBuf>,
    /// UCC's arguments that choose the mod or the INI.
    ucc_args: Vec<String>,
    /// The INI UCC reads: the mod's `<Mod>.ini`, or the game's.
    ini_path: PathBuf,
    /// `EditPackages`, in order.
    packages: Vec<String>,
    /// Skip packages compiled in `sys_dir`: with a mod, they're the game's.
    skip_compiled: bool,
    /// The mod's own packages, which locks don't apply to.
    unlockable: Vec<String>,
    manifest_path: PathBuf,
    manifest: Manifest,
    /// The CRC of the mod's `Default.ini`, to record.
    default_ini_crc: Option<u32>,
    clean: bool,
    dumpint: bool,
}

/// Package-name globs.
struct Locks(GlobSet);

impl Locks {
    fn new(patterns: &[String]) -> Result<Self, String> {
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            let glob = GlobBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .map_err(|e| format!("invalid build.locked glob {:?}: {}", pattern, e))?;
            builder.add(glob);
        }
        builder
            .build()
            .map(Locks)
            .map_err(|e| format!("invalid build.locked globs: {}", e))
    }

    fn is_locked(&self, package: &str) -> bool {
        self.0.is_match(package)
    }
}

pub(crate) use usagi_runtime::game::find_ci;

/// Moves a file, copying it if it can't be renamed (e.g. across devices).
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to)?;
    fs::remove_file(from)
}

fn remove_file(path: &Path) -> Result<(), String> {
    fs::remove_file(path).map_err(|e| {
        format!(
            "could not remove {}: {} (is the game, a server or the editor running?)",
            path.display(),
            e
        )
    })
}

fn require_dir(path: PathBuf, what: &str) -> Result<PathBuf, String> {
    if path.is_dir() {
        Ok(path)
    } else {
        Err(format!("{} not found: {}", what, path.display()))
    }
}

/// The CRC of a package's sources: every `.uc` file under `classes`, in
/// order of their (lower-case) paths, with the paths, so that renaming or
/// removing a file is a change too. Also returns the files.
fn package_crc(classes: Option<&Path>) -> Result<(u32, Vec<PathBuf>), String> {
    let Some(classes) = classes else {
        return Ok((0, Vec::new()));
    };
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for entry in WalkDir::new(classes) {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let is_uc = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("uc"));
        if entry.file_type().is_file() && is_uc {
            let relative = path
                .strip_prefix(classes)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/")
                .to_lowercase();
            files.push((relative, path.to_path_buf()));
        }
    }
    files.sort();
    let mut hasher = crc32fast::Hasher::new();
    for (relative, path) in &files {
        hasher.update(relative.as_bytes());
        hasher.update(&[0]);
        hasher.update(&fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?);
    }
    Ok((
        hasher.finalize(),
        files.into_iter().map(|(_, p)| p).collect(),
    ))
}

/// Prints `text` centred in a line of dashes.
fn print_header(text: &str, color: Option<&str>) {
    const WIDTH: usize = 70;
    let len = text.chars().count();
    let left = (WIDTH / 2).saturating_sub(len / 2);
    let right = WIDTH.saturating_sub(left + len);
    let text = match color {
        Some(code) => format!("\x1b[{}m{}\x1b[0m", code, text),
        None => text.to_string(),
    };
    println!("{}{}{}", "-".repeat(left), text, "-".repeat(right));
}

/// Builds the mod, or the game's packages without one. Returns whether every
/// package compiled; setup problems, including a locked package that would
/// have to be rebuilt, are errors.
pub fn run(options: &Options) -> Result<bool, String> {
    let root = require_dir(options.root.clone(), "game directory")?;
    let sys_dir = require_dir(root.join("System"), "System directory")?;
    let locks = Locks::new(&options.locked)?;
    let _lock = lock::acquire(
        &root,
        options.mod_name.as_deref(),
        options.break_lock,
        &mut |message| eprintln!("{}", message),
    )?;

    // Hooks run with the lock held, so that no other build starts between
    // the hooks and the compile.
    let hooks = &options.hooks;
    if !hooks.run(hooks::Stage::Pre, &[])? {
        return Ok(false);
    }
    let summary = build(options, &root, sys_dir, &locks)?;
    let ok = summary.failed.is_empty();
    if ok || hooks.post_on_failure {
        let list = |names: &[String]| names.join(",");
        let extra = [
            (
                "USAGI_STATUS".to_string(),
                if ok { "success" } else { "failure" }.to_string(),
            ),
            ("USAGI_COMPILED".to_string(), list(&summary.compiled)),
            ("USAGI_FAILED".to_string(), list(&summary.failed)),
        ];
        if !hooks.run(hooks::Stage::Post, &extra)? {
            return Ok(false);
        }
    }
    Ok(ok)
}

/// What a build did, for the post-build hooks.
#[derive(Default)]
struct Summary {
    /// The packages UCC or usagi's compiler compiled.
    compiled: Vec<String>,
    /// The packages that were to be compiled, and weren't.
    failed: Vec<String>,
}

/// Everything `run` does between the hooks.
fn build(
    options: &Options,
    root: &Path,
    sys_dir: PathBuf,
    locks: &Locks,
) -> Result<Summary, String> {
    let root = root.to_path_buf();
    if let Some(class_path) = &options.version_class {
        let version = options
            .version
            .as_deref()
            .ok_or("build.version-class is set, but build.version isn't")?;
        let builder = version::Builder::new(options.compiler, &sys_dir);
        version::write_class(&root, &root.join(class_path), version, &builder)?;
    }

    let mut target = match &options.mod_name {
        Some(mod_name) => mod_target(&root, sys_dir, mod_name, options)?,
        None => game_target(&root, sys_dir, options)?,
    };

    let mut reporter = progress::reporter(options.progress, options.verbose, options.color);
    let reporter = reporter.as_mut();
    reporter.finding();
    let packages = find_out_of_date(&root, &target, locks, options)?;
    check_locks(&packages, &target)?;
    let to_compile: Vec<&Package> = packages
        .iter()
        .filter(|p| p.status != Status::UpToDate)
        .collect();
    let up_to_date = packages.len() - to_compile.len();
    // Up-to-date packages keep (or, if locked, get) their CRC.
    for package in packages.iter().filter(|p| p.status == Status::UpToDate) {
        target
            .manifest
            .packages
            .insert(package.name.clone(), package.crc);
    }

    if to_compile.is_empty() {
        target.manifest.default_ini_crc = target.default_ini_crc;
        record_compiler(&mut target.manifest, options);
        target.manifest.write(&target.manifest_path)?;
        reporter.finish(0, 0, up_to_date, None);
        return Ok(Summary::default());
    }

    reporter.plan(&target.label, &to_compile, up_to_date);
    if options.check && !check_sources(&to_compile, options, reporter)? {
        return Ok(Summary {
            compiled: Vec::new(),
            failed: names_of(&to_compile),
        });
    }
    reporter.compile_started();

    // With `--dumpint`, a package that changed has its localization exported
    // once it's compiled. Any `.int` already written for one is removed
    // first, since one left by an interrupted build would look like success.
    let changed: Vec<&str> = to_compile
        .iter()
        .filter(|p| p.status == Status::Changed)
        .map(|p| p.name.as_str())
        .collect();
    let dumpint = target.dumpint && !changed.is_empty();
    if dumpint {
        for package in &changed {
            if let Some(path) = find_ci(&target.sys_dir, &format!("{}.int", package)) {
                remove_file(&path)?;
            }
        }
    }
    let use_ucc = options.compiler == crate::cli::Compiler::Ucc;
    let ucc = if use_ucc || options.ucc_dumpint {
        Some(ucc::Ucc::find(&target.sys_dir, &options.wine)?)
    } else {
        None
    };
    // With UCC's DumpInt, each as soon as it's compiled, while UCC compiles
    // the rest: leaving one of the `jobs` for UCC until it's done.
    let mut exports = None;
    if dumpint && options.ucc_dumpint {
        let ticker = reporter.dumpint_started(changed.len());
        let exporter = ucc
            .as_ref()
            .expect("UCC is found for its DumpInt")
            .exporter(
                &target.ucc_args,
                options.jobs,
                options.jobs.saturating_sub(1),
                ticker.clone(),
            );
        exports = Some((exporter, ticker));
    }

    // Remove the packages being rebuilt, so UCC compiles them.
    let sys_dir = target.sys_dir.clone();
    for package in &to_compile {
        let file_name = format!("{}.u", package.name);
        for dir in std::iter::once(&sys_dir).chain(&target.out_dir) {
            if let Some(path) = find_ci(dir, &file_name) {
                remove_file(&path)?;
            }
        }
    }

    let mut make_args = vec!["Editor.MakeCommandlet".to_string()];
    make_args.extend(target.ucc_args.iter().cloned());
    if options.debug {
        make_args.push("-debug".to_string());
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut rewriter = diagnostic::Rewriter::new(packages.iter().flat_map(|p| &p.files), cwd);
    // UCC saves each package before its heading for the next one.
    let mut compiling: Option<String> = None;
    let mut export_compiled = |package: Option<String>| {
        let (Some((exporter, _)), Some(package)) = (&mut exports, package) else {
            return;
        };
        let changed = changed.iter().find(|c| c.eq_ignore_ascii_case(&package));
        if let Some(&name) = changed
            && find_ci(&sys_dir, &format!("{}.u", name)).is_some()
        {
            exporter.push(name);
        }
    };
    let status = if use_ucc {
        let ucc = ucc.as_ref().expect("UCC is found to compile");
        Some(ucc.run_streaming(&make_args, &mut |line| {
            if let Some(package) = progress::heading(line) {
                export_compiled(compiling.replace(package.to_string()));
            }
            if !diagnostic::is_ignored(line) {
                reporter.ucc_line(&rewriter.rewrite(line))
            }
        })?)
    } else {
        usagi_make(&target, &to_compile, options, &root, &mut |line| {
            if let Some(package) = progress::heading(line) {
                export_compiled(compiling.replace(package.to_string()));
            }
            reporter.ucc_line(line)
        })?;
        // As UCC does once it's done, even if a package failed.
        let names: Vec<&str> = to_compile
            .iter()
            .map(|p| p.name.as_str())
            .filter(|name| find_ci(&sys_dir, &format!("{}.u", name)).is_some())
            .collect();
        ucl::export(
            &sys_dir,
            &target.ini_path,
            target.out_dir.as_deref(),
            &names,
            &mut |line| reporter.ucc_line(line),
        );
        None
    };
    export_compiled(compiling.take());

    // Exports write their own logs (`-LOG=`), not UCC.log, but in case one
    // does: editors read errors from it.
    let log_path = find_ci(&sys_dir, "UCC.log");
    let log = log_path.as_ref().and_then(|p| fs::read(p).ok());

    let compiled: Vec<&Package> = to_compile
        .iter()
        .copied()
        .filter(|p| find_ci(&sys_dir, &format!("{}.u", p.name)).is_some())
        .collect();
    reporter.compile_finished(&compiled);

    if let Some((mut exporter, ticker)) = exports {
        // Any whose heading wasn't seen.
        let mut exported = 0;
        for package in compiled.iter().filter(|p| p.status == Status::Changed) {
            exporter.push(&package.name);
            exported += 1;
        }
        ticker.set_length(exported);
        exporter.set_limit(options.jobs);
        let results = exporter.finish();
        if !results.is_empty() {
            reporter.dumpint_finished(&results);
        }
        if let (Some(path), Some(log)) = (&log_path, &log) {
            fs::write(path, log).map_err(|e| format!("{}: {}", path.display(), e))?;
        }
    } else if dumpint {
        // In-process, once UCC is done: the packages a package extends are
        // compiled by then.
        let names: Vec<&str> = compiled
            .iter()
            .filter(|p| p.status == Status::Changed)
            .map(|p| p.name.as_str())
            .collect();
        if !names.is_empty() {
            let ticker = reporter.dumpint_started(names.len());
            let paths =
                localization::search_paths(&sys_dir, &target.ini_path, target.out_dir.as_deref());
            let results = localization::export(&sys_dir, paths, &names, options.jobs, &ticker);
            reporter.dumpint_finished(&results);
        }
    }

    // Only once every export is done, as one may still be reading a package.
    let extensions: &[&str] = if target.dumpint {
        &["u", "int"]
    } else {
        &["u"]
    };
    for package in &compiled {
        for extension in extensions {
            let file_name = format!("{}.{}", package.name, extension);
            if let Some(path) = find_ci(&sys_dir, &file_name) {
                move_to(&path, target.out_dir.as_deref())?;
            }
        }
    }

    // A package that didn't compile has no CRC, so it's rebuilt next time,
    // whether its own sources changed or one of its dependencies'.
    for package in &to_compile {
        target.manifest.packages.remove(&package.name);
    }
    for package in &compiled {
        target
            .manifest
            .packages
            .insert(package.name.clone(), package.crc);
    }
    target.manifest.default_ini_crc = target.default_ini_crc;
    record_compiler(&mut target.manifest, options);
    target.manifest.write(&target.manifest_path)?;

    let failed = to_compile.len() - compiled.len();
    let ucc_failed = status.filter(|status| failed > 0 && !status.success());
    reporter.finish(compiled.len(), failed, up_to_date, ucc_failed);
    Ok(Summary {
        compiled: names_of(&compiled),
        failed: names_of(
            &to_compile
                .iter()
                .copied()
                .filter(|p| !compiled.iter().any(|c| c.name == p.name))
                .collect::<Vec<_>>(),
        ),
    })
}

fn names_of(packages: &[&Package]) -> Vec<String> {
    packages.iter().map(|p| p.name.clone()).collect()
}

/// Compiles `packages` with usagi's compiler, in `EditPackages` order, as
/// UCC would: each is written to the game's `System` folder, and a package
/// that fails to compile is reported and leaves no file. `line` gets what
/// UCC would print, so the progress output follows it.
fn usagi_make(
    target: &Target,
    packages: &[&Package],
    options: &Options,
    root: &Path,
    line: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let dir = match &options.mod_name {
        Some(mod_name) => root.join(mod_name),
        None => root.to_path_buf(),
    };
    let game = usagi_runtime::Game::find(&dir)
        .ok_or_else(|| format!("{}: not a game or mod", dir.display()))?;
    let system_ini =
        Ini::read(&target.ini_path).map_err(|e| format!("{}: {}", target.ini_path.display(), e))?;
    let user_ini = target
        .ini_path
        .file_stem()
        .map(|stem| format!("{}User.ini", stem.to_string_lossy()))
        .and_then(|file| Ini::read(&target.ini_path.with_file_name(file)).ok());
    let mut make =
        usagi_compiler::Make::new(&game, &target.packages, &system_ini, user_ini.as_ref());
    // Strict: an object reference that several objects match is an error.
    make.strict = options.strict;
    make.target = match options.target {
        crate::cli::Target::Ucc3369 => usagi_compiler::Target::Ucc3369,
        crate::cli::Target::Ucc3374 => usagi_compiler::Target::Ucc3374,
    };
    make = make.with_fonts(options.fonts.iter().map(|f| root.join(f)).collect());
    if options.cache {
        let dir = target.manifest_path.with_file_name(CACHE_DIR_NAME);
        // A clean build compiles everything again.
        if options.clean && dir.is_dir() {
            fs::remove_dir_all(&dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
        }
        // It's only of use on this machine.
        if fs::create_dir_all(&dir).is_ok() {
            let _ = fs::write(dir.join(".gitignore"), "*\n");
        }
        make = make.with_cache(dir);
    }
    // The paths in its messages are shown as UCC's are: relative to the
    // current directory if they're in it.
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let shown = |path: PathBuf| match std::path::absolute(&path) {
        Ok(absolute) => match absolute.strip_prefix(&cwd) {
            Ok(relative) if !relative.as_os_str().is_empty() => relative.to_path_buf(),
            _ => path,
        },
        Err(_) => path,
    };
    let classes_of = |package: &Package| {
        find_ci(root, &package.name)
            .and_then(|dir| find_ci(&dir, "Classes"))
            .map(shown)
    };
    // Each package's sources are parsed while the ones before it compile.
    make.parse_ahead(packages.iter().filter_map(|p| classes_of(p)).collect());
    let kind = if options.debug { "Debug" } else { "Release" };
    for package in packages {
        line(&format!(
            "--------------------{} - {}--------------------",
            package.name, kind
        ));
        let Some(classes) = classes_of(package) else {
            let folder = shown(root.join(&package.name));
            line(&format!("{}: error: no Classes folder", folder.display()));
            break;
        };
        // Warnings and each class's progress, as UCC prints them.
        let output = std::cell::RefCell::new(&mut *line);
        let result = make.package(
            &package.name,
            &classes,
            &target.sys_dir,
            &mut |warning| (output.borrow_mut())(&warning),
            &mut |progress| (output.borrow_mut())(progress),
        );
        // Already `path:line: error: message`.
        if let Err(message) = result {
            line(&message);
            // Later packages need this one.
            break;
        }
    }
    Ok(())
}

/// Moves a file UCC wrote into `out_dir`, if there is one.
fn move_to(path: &Path, out_dir: Option<&Path>) -> Result<(), String> {
    let Some(out_dir) = out_dir else {
        return Ok(());
    };
    let target = out_dir.join(path.file_name().expect("a file name"));
    move_file(path, &target).map_err(|e| format!("{}: {}", path.display(), e))
}

/// Forgets every package's record if the compiler or its target isn't
/// the one the manifest says compiled them, so that all are rebuilt. A
/// locked package is still taken as it is, as when it has no record.
fn rebuild_for_compiler(manifest: &mut Manifest, options: &Options) {
    let changed = if manifest.packages.is_empty() {
        // Nothing to rebuild: the first build, or one after a clean.
        None
    } else if manifest.compiler != options.compiler {
        Some((
            "compiler",
            manifest.compiler.name(),
            options.compiler.name(),
        ))
    } else if manifest.target != options.target {
        Some(("target", manifest.target.name(), options.target.name()))
    } else {
        None
    };
    if let Some((what, was, is)) = changed {
        println!("The {what} changed from {was} to {is}: rebuilding everything");
        manifest.packages.clear();
    }
}

/// Records in the manifest what compiled its packages.
fn record_compiler(manifest: &mut Manifest, options: &Options) {
    manifest.compiler = options.compiler;
    manifest.target = options.target;
}

/// Prepares a mod's build: cleans up, updates the mod's INI if needed, and
/// reads its packages.
fn mod_target(
    root: &Path,
    sys_dir: PathBuf,
    mod_name: &str,
    options: &Options,
) -> Result<Target, String> {
    let mod_dir = require_dir(root.join(mod_name), "mod directory")?;
    let mod_sys_dir = require_dir(mod_dir.join("System"), "mod System directory")?;

    let default_ini_path = mod_sys_dir.join("Default.ini");
    let default_ini_bytes = fs::read(&default_ini_path)
        .map_err(|e| format!("{}: {}", default_ini_path.display(), e))?;
    let default_ini_crc = crc32fast::hash(&default_ini_bytes);
    let mod_default = Ini::from_bytes(&default_ini_bytes);
    let mod_packages = mod_default.values(EDITOR_SECTION, "EditPackages", Op::Add);
    let config_path = mod_sys_dir.join(format!("{}.ini", mod_name));
    let manifest_path = mod_dir.join(MANIFEST_FILE_NAME);

    // UCC must load the mod's packages from the mod's System folder, so
    // remove any left in the game's (by a build that was interrupted). This
    // happens even if they're locked: they're the mod's, not the game's.
    for package in &mod_packages {
        if let Some(path) = find_ci(&sys_dir, &format!("{}.u", package)) {
            println!(
                "Removing {} left in {}",
                path.file_name().unwrap_or_default().to_string_lossy(),
                sys_dir.display()
            );
            remove_file(&path)?;
        }
    }

    let mut manifest = if options.clean {
        Manifest::default()
    } else {
        Manifest::load(&manifest_path)
    };
    let mut clean = options.clean;
    let mut dumpint = options.dumpint || options.clean;
    if manifest.default_ini_crc != Some(default_ini_crc) {
        if !clean {
            println!("Default.ini changed: rebuilding everything and exporting localization");
        }
        clean = true;
        dumpint = true;
    }
    if clean {
        manifest.packages.clear();
        update_mod_config(&sys_dir, &mod_default, &config_path, options.compiler)?;
    } else {
        rebuild_for_compiler(&mut manifest, options);
    }
    if options.compiler == crate::cli::Compiler::Usagi {
        // UCC makes its own.
        make_mod_configs(&sys_dir, &mod_sys_dir, mod_name)?;
    }

    let config = config_path
        .is_file()
        .then(|| Ini::read(&config_path))
        .transpose()
        .map_err(|e| format!("{}: {}", config_path.display(), e))?;
    let packages = match &config {
        Some(config) => config.values(EDITOR_SECTION, "EditPackages", Op::Set),
        None => mod_packages.clone(),
    };
    Ok(Target {
        label: format!("mod: {}", mod_name),
        sys_dir,
        out_dir: Some(mod_sys_dir),
        ucc_args: vec![format!("-mod={}", mod_name)],
        ini_path: config_path,
        packages,
        skip_compiled: true,
        unlockable: mod_packages.clone(),
        manifest_path,
        manifest,
        default_ini_crc: Some(default_ini_crc),
        clean,
        dumpint,
    })
}

/// Prepares a build without a mod, of the `EditPackages` of one of the
/// game's INIs.
fn game_target(root: &Path, sys_dir: PathBuf, options: &Options) -> Result<Target, String> {
    let ini_path = match &options.ini {
        Some(name) => find_ci(&sys_dir, name)
            .ok_or_else(|| format!("build.ini {:?} not found in {}", name, sys_dir.display()))?,
        None => find_game_ini(&sys_dir)?,
    };
    let ini = Ini::read(&ini_path).map_err(|e| format!("{}: {}", ini_path.display(), e))?;
    let ini_name = ini_path
        .file_name()
        .expect("a file name")
        .to_string_lossy()
        .into_owned();
    let manifest_path = root.join(MANIFEST_FILE_NAME);
    let mut manifest = if options.clean {
        Manifest::default()
    } else {
        Manifest::load(&manifest_path)
    };
    if !options.clean {
        rebuild_for_compiler(&mut manifest, options);
    }
    Ok(Target {
        label: ini_name.clone(),
        sys_dir,
        out_dir: None,
        ucc_args: vec![format!("-ini={}", ini_name)],
        ini_path: ini_path.clone(),
        packages: ini.values(EDITOR_SECTION, "EditPackages", Op::Set),
        skip_compiled: false,
        unlockable: Vec::new(),
        manifest_path,
        manifest,
        default_ini_crc: None,
        clean: options.clean,
        dumpint: options.dumpint || options.clean,
    })
}

/// The INI files that a build without a mod could use: those in `sys_dir`
/// with `EditPackages`, except the templates and the user settings.
fn find_game_ini(sys_dir: &Path) -> Result<PathBuf, String> {
    const NOT_GAME_INIS: [&str; 3] = ["default.ini", "defuser.ini", "user.ini"];
    let mut candidates: Vec<PathBuf> = fs::read_dir(sys_dir)
        .map_err(|e| format!("{}: {}", sys_dir.display(), e))?
        .flatten()
        .map(|e| e.path())
        .filter(|path| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            name.ends_with(".ini")
                && !NOT_GAME_INIS.contains(&name.as_str())
                && Ini::read(path).is_ok_and(|ini| {
                    !ini.values(EDITOR_SECTION, "EditPackages", Op::Set)
                        .is_empty()
                })
        })
        .collect();
    candidates.sort();
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        0 => Err(format!(
            "no INI in {} has EditPackages; set build.ini, or build a mod with --mod",
            sys_dir.display()
        )),
        _ => {
            let names: Vec<String> = candidates
                .iter()
                .map(|p| {
                    p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            Err(format!(
                "more than one INI in {} has EditPackages ({}); choose one with build.ini",
                sys_dir.display(),
                names.join(", ")
            ))
        }
    }
}

/// Makes the mod's `<Mod>.ini` and `<Mod>User.ini`, whichever are missing, as
/// UCC does when it starts (`appInit`, `Core/Src/UnMisc.cpp`): the game's
/// `<Game>.ini` and `User.ini`, or the `Default.ini` and `DefUser.ini` those
/// are made from, changed by the mod's `Default.ini` and `DefUser.ini`.
fn make_mod_configs(sys_dir: &Path, mod_sys_dir: &Path, mod_name: &str) -> Result<(), String> {
    let read = |path: &Path| {
        fs::read(path)
            .map(|bytes| decode(&bytes))
            .map_err(|e| format!("{}: {}", path.display(), e))
    };
    let make = |name: String, base: Option<PathBuf>, change: &str| {
        let path = mod_sys_dir.join(&name);
        let Some(base) = base.filter(|_| !path.is_file()) else {
            return Ok(());
        };
        println!(
            "Making {} from the game's {}",
            name,
            base.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut config = ConfigFile::read(&read(&base)?);
        if let Some(change) = find_ci(mod_sys_dir, change) {
            config.combine(&read(&change)?);
        }
        fs::write(&path, encode(&config.write())).map_err(|e| format!("{}: {}", path.display(), e))
    };
    // The game's own INI is named in the engine (`UT2004.ini`), and is the
    // `Product` of its `Default.ini`.
    let default = find_ci(sys_dir, "Default.ini");
    let game = default
        .as_ref()
        .and_then(|path| Ini::read(path).ok())
        .and_then(|ini| ini.values("Engine.Engine", "Product", Op::Set).pop())
        .and_then(|product| find_ci(sys_dir, &format!("{}.ini", product)));
    let config = format!("{}.ini", mod_name);
    if default.is_none() && !mod_sys_dir.join(&config).is_file() {
        return Err(format!(
            "{} can't be made: there's no Default.ini in {}",
            config,
            sys_dir.display()
        ));
    }
    make(config, game.or(default), "Default.ini")?;
    let user = find_ci(sys_dir, "User.ini").or_else(|| find_ci(sys_dir, "DefUser.ini"));
    make(format!("{}User.ini", mod_name), user, "DefUser.ini")
}

/// Updates the arrays (`EditPackages`, `ServerPackages`, `Paths`, ...) that
/// the mod's `Default.ini` changes in the mod's generated configuration,
/// keeping every other setting. Without the game's `Default.ini` to start
/// from, the configuration is removed instead, and UCC makes a new one; with
/// usagi's compiler, which couldn't, it's left as it is.
fn update_mod_config(
    sys_dir: &Path,
    mod_default: &Ini,
    config_path: &Path,
    compiler: crate::cli::Compiler,
) -> Result<(), String> {
    if !config_path.is_file() {
        return Ok(());
    }
    let error = |path: &Path, e: io::Error| format!("{}: {}", path.display(), e);
    let Some(base_path) = find_ci(sys_dir, "Default.ini") else {
        if compiler == crate::cli::Compiler::Usagi {
            println!(
                "Not updating {} (the game's Default.ini is missing)",
                config_path.display()
            );
            return Ok(());
        }
        println!(
            "Removing {} (the game's Default.ini is missing, so it can't be updated)",
            config_path.display()
        );
        return remove_file(config_path);
    };
    let base = Ini::read(&base_path).map_err(|e| error(&base_path, e))?;
    let mut config = Ini::read(config_path).map_err(|e| error(config_path, e))?;
    let updated = ini::sync_arrays(&base, mod_default, &mut config);
    config
        .write(config_path)
        .map_err(|e| error(config_path, e))?;
    if !updated.is_empty() {
        let keys: Vec<String> = updated
            .iter()
            .map(|(s, k)| format!("[{}] {}", s, k))
            .collect();
        println!(
            "Updated {} in {}",
            keys.join(", "),
            config_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        );
    }
    Ok(())
}

/// The packages and whether each is up to date, in build order. With a mod,
/// the game's own packages, which are compiled already in `<root>/System`,
/// are left out.
fn find_out_of_date(
    root: &Path,
    target: &Target,
    locks: &Locks,
    options: &Options,
) -> Result<Vec<Package>, String> {
    let file_names = |dir: &Path| -> Result<Vec<String>, String> {
        Ok(fs::read_dir(dir)
            .map_err(|e| format!("{}: {}", dir.display(), e))?
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().to_lowercase())
            .collect())
    };
    let in_sys = file_names(&target.sys_dir)?;
    let in_out = match &target.out_dir {
        Some(dir) => file_names(dir)?,
        None => in_sys.clone(),
    };
    let mut result: Vec<Package> = Vec::new();
    for name in &target.packages {
        let file_name = format!("{}.u", name).to_lowercase();
        if (target.skip_compiled && in_sys.contains(&file_name))
            || result.iter().any(|p| p.name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let locked = locks.is_locked(name)
            && !target
                .unlockable
                .iter()
                .any(|p| p.eq_ignore_ascii_case(name));
        let classes = find_ci(root, name).and_then(|dir| find_ci(&dir, "Classes"));
        if classes.is_none() {
            // Without sources it can't be rebuilt, so it's never deleted.
            if !in_out.contains(&file_name) {
                return Err(format!(
                    "{} has no sources ({}) and isn't compiled",
                    name,
                    root.join(name).join("Classes").display()
                ));
            }
            result.push(Package {
                name: name.clone(),
                status: Status::UpToDate,
                crc: 0,
                files: Vec::new(),
                locked,
            });
            continue;
        }
        let (crc, files) = package_crc(classes.as_deref())?;
        let rebuilding = result.iter().any(|p| p.status != Status::UpToDate);
        let recorded = target.manifest.packages.get(name);
        // A locked package with no record is taken as it is, and its CRC
        // recorded, so that later changes to its sources can be noticed. A
        // package that isn't compiled is rebuilt whatever its record says.
        let changed = if !in_out.contains(&file_name) {
            true
        } else if locked && recorded.is_none() && !target.clean {
            false
        } else {
            recorded != Some(&crc)
        };
        let status = if changed {
            Status::Changed
        } else if rebuilding && !options.ignore_dependencies {
            Status::Dependency
        } else {
            Status::UpToDate
        };
        result.push(Package {
            name: name.clone(),
            status,
            crc,
            files,
            locked,
        });
    }
    Ok(result)
}

/// Fails if a locked package would be deleted or rebuilt, or is missing
/// (UCC would compile it).
fn check_locks(packages: &[Package], target: &Target) -> Result<(), String> {
    let compiled_dir = target.out_dir.as_ref().unwrap_or(&target.sys_dir);
    let mut problems = Vec::new();
    for package in packages.iter().filter(|p| p.locked) {
        if find_ci(compiled_dir, &format!("{}.u", package.name)).is_none() {
            problems.push(format!(
                "{} isn't compiled, so UCC would compile it",
                package.name
            ));
            continue;
        }
        match package.status {
            Status::UpToDate => {}
            _ if target.clean => problems.push(format!(
                "{} would be rebuilt by a clean build",
                package.name
            )),
            Status::Changed => problems.push(format!(
                "{}'s sources changed since it was last built",
                package.name
            )),
            Status::Dependency => problems.push(format!(
                "{} comes after a package that's being rebuilt and may depend on it (pass --ignore-dependencies to leave it as it is)",
                package.name
            )),
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(format!(
        "locked packages (build.locked) would have to be rebuilt:\n    {}\nUnlock them to rebuild them.",
        problems.join("\n    ")
    ))
}

/// Parses the sources of the packages to compile, and prints the files that
/// don't parse. Returns whether every file parsed.
fn check_sources(
    packages: &[&Package],
    options: &Options,
    reporter: &mut dyn Reporter,
) -> Result<bool, String> {
    let files: Vec<PathBuf> = packages.iter().flat_map(|p| p.files.clone()).collect();
    let never = |_: &Path, _| false;
    let precedences = crate::config::game_precedences(&options.root);
    let check_options = CheckOptions {
        precedences: &precedences,
        strict: options.strict,
        lint: false,
        ast: false,
        project: false,
        fix: None,
        is_enabled: &never,
        jobs: options.jobs,
    };
    let ticker = reporter.check_started(files.len());
    let reports: Vec<_> = check::check_all_with(&files, &check_options, &|| ticker.tick())?
        .into_iter()
        .filter(|r| r.outcome.is_failure())
        .collect();
    reporter.check_finished(reports.len(), files.len());
    if reports.is_empty() {
        return Ok(true);
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    output::problems(
        &mut io::stdout().lock(),
        &reports,
        OutputFormat::Full,
        &cwd,
        options.color,
    )
    .map_err(|e| e.to_string())?;
    println!(
        "Not compiling: {} {} didn't parse (leave out --check to compile anyway)",
        reports.len(),
        if reports.len() == 1 { "file" } else { "files" }
    );
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_covers_names_and_contents() {
        let dir = tempfile::TempDir::new().unwrap();
        let classes = dir.path();
        fs::write(classes.join("A.uc"), "class A;").unwrap();
        let (first, files) = package_crc(Some(classes)).unwrap();
        assert_eq!(files.len(), 1);
        fs::rename(classes.join("A.uc"), classes.join("B.uc")).unwrap();
        let (renamed, _) = package_crc(Some(classes)).unwrap();
        assert_ne!(first, renamed);
        fs::write(classes.join("notes.txt"), "ignored").unwrap();
        assert_eq!(package_crc(Some(classes)).unwrap().0, renamed);
        assert_eq!(package_crc(None).unwrap(), (0, Vec::new()));
    }
}
