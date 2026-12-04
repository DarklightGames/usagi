//! `usagi pkg new`: a new, empty package (`PackageEditor::create`).

use std::io::Write;

use usagi_pkg::{PackageEditor, Packages, package_name};
use usagi_runtime::game::{self, Game};

use crate::cli::PkgNewArgs;

/// `usagi pkg new`: makes the package, and says what it made.
///
/// # Errors
///
/// If the file is there already (without `--force`), no game's `Engine`
/// package can be found to take the file format from, or the file can't be
/// written.
pub fn new(args: &PkgNewArgs, out: &mut impl Write) -> Result<(), String> {
    let file = args.path.display();
    if args.path.exists() && !args.force {
        return Err(format!("{}: is there already (--force replaces it)", file));
    }
    let name = package_name(&args.path);
    if name.is_empty() {
        return Err(format!("{}: has no package name", file));
    }
    let paths = match &args.game {
        Some(dir) => Game::find(dir).map(|game| game.paths).ok_or_else(|| {
            format!(
                "{}: isn't in a game (it has no System/Default.ini)",
                dir.display()
            )
        })?,
        None => game::search_paths(&args.path),
    };
    let packages = Packages::new(paths);
    // What isn't given is the game's `Engine`'s.
    let engine = match (args.tag, args.version, args.licensee) {
        (Some(_), Some(_), Some(_)) => None,
        _ => Some(packages.get("Engine").ok_or_else(|| {
            format!(
                "{}: no game's Engine package to take the file format from; \
                 give --game, or --tag, --version and --licensee",
                file
            )
        })?),
    };
    let summary = engine.as_ref().map(|engine| &engine.summary);
    let tag = args
        .tag
        .or_else(|| summary.map(|s| s.tag))
        .expect("a tag, given or from the Engine package");
    let version = args
        .version
        .or_else(|| summary.map(|s| s.version()))
        .expect("a version, given or from the Engine package");
    let licensee = args
        .licensee
        .or_else(|| summary.map(|s| s.licensee_version()))
        .expect("a licensee version, given or from the Engine package");
    let editor = PackageEditor::create(&name, tag, version, licensee)
        .map_err(|e| format!("{}: {}", file, e))?;
    editor
        .save(&packages, &args.path)
        .map_err(|e| format!("{}: {}", file, e))?;
    writeln!(out, "Created {} (version {}/{})", file, version, licensee).map_err(|e| e.to_string())
}
