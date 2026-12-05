//! Compiles a mod's packages with usagi's compiler instead of UCC, for
//! trying it out: `usagi-compile <game or mod dir> --out <dir>`.
//!
//! Not part of `usagi build` yet. It writes only to `--out`, never to the
//! game's folders. Packages are compiled in the mod's `EditPackages` order,
//! those with a `Classes` folder in the game's folder; the ones before a
//! package, and any compiled here before it, are what it can see.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use usagi_compiler::{Builder, Source};
use usagi_core::source::decode;
use usagi_runtime::game::{Game, find_ci};
use usagi_runtime::ini::Ini;

const USAGE: &str = "usage: usagi-compile <game or mod dir> --out <dir> [--package NAME]... \
[--lenient] [--global-order FILE] [--global-names FILE] [--global-objects FILE]";

#[derive(Default)]
struct Options {
    dir: Option<PathBuf>,
    out: Option<PathBuf>,
    packages: Vec<String>,
    lenient: bool,
    global_order: Option<PathBuf>,
    global_names: Option<PathBuf>,
    global_objects: Option<PathBuf>,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("{name} needs a value\n{USAGE}"))
        };
        match arg.as_str() {
            "--out" => options.out = Some(value("--out")?.into()),
            "--package" => options.packages.push(value("--package")?),
            "--lenient" => options.lenient = true,
            "--global-order" => options.global_order = Some(value("--global-order")?.into()),
            "--global-names" => options.global_names = Some(value("--global-names")?.into()),
            "--global-objects" => options.global_objects = Some(value("--global-objects")?.into()),
            "-h" | "--help" => return Err(USAGE.to_string()),
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}\n{USAGE}")),
            _ if options.dir.is_none() => options.dir = Some(arg.into()),
            _ => return Err(format!("unexpected argument {arg}\n{USAGE}")),
        }
    }
    Ok(options)
}

/// A folder's `.uc` files, and those of the folders in it, in the order UCC
/// imports them: `FindFiles` under Wine lists a folder's files sorted by
/// name with case folded to upper case.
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
    out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
}

/// Warns about `#exec OBJ LOAD FILE=...`, which isn't needed here, and fails
/// on any other `#exec`.
fn check_execs(path: &Path, text: &str) -> Result<(), String> {
    for (number, line) in text.lines().enumerate() {
        let line = line.trim_start();
        let Some(rest) = line.get(..5).filter(|s| s.eq_ignore_ascii_case("#exec")) else {
            continue;
        };
        let command = line[rest.len()..].trim().to_ascii_uppercase();
        if command.starts_with("OBJ LOAD FILE=") {
            eprintln!(
                "{}:{}: warning: ignoring `{}`: packages are found without it",
                path.display(),
                number + 1,
                line.trim_end()
            );
        } else {
            return Err(format!(
                "{}:{}: error: `{}` isn't supported (only `#exec OBJ LOAD FILE=` is, and it's ignored)",
                path.display(),
                number + 1,
                line.trim_end()
            ));
        }
    }
    Ok(())
}

fn lines(path: &Option<PathBuf>) -> Result<Vec<String>, String> {
    match path {
        Some(path) => std::fs::read_to_string(path)
            .map(|t| t.lines().map(str::to_string).collect())
            .map_err(|e| format!("{}: {e}", path.display())),
        None => Ok(Vec::new()),
    }
}

fn run() -> Result<(), String> {
    let options = parse_args()?;
    let dir = options.dir.clone().ok_or(USAGE)?;
    let out = options.out.clone().ok_or(USAGE)?;
    let game = Game::find(&dir).ok_or_else(|| format!("{}: not a game or mod", dir.display()))?;
    let mod_root = game
        .mod_root
        .clone()
        .ok_or("a mod's folder is needed: the game's own packages aren't compiled yet")?;
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    if std::fs::canonicalize(&out).ok() == std::fs::canonicalize(&game.system).ok() {
        return Err("--out can't be the game's System folder".into());
    }

    // The mod's `.ini`, which lists `EditPackages` and gives config values.
    let mod_name = game.name();
    let mod_system = find_ci(&mod_root, "System")
        .ok_or_else(|| format!("{}: no System folder", mod_root.display()))?;
    let ini_in = |file: &str| find_ci(&mod_system, file).and_then(|path| Ini::read(&path).ok());
    let system_ini = ini_in(&format!("{mod_name}.ini"))
        .ok_or_else(|| format!("{mod_name}.ini isn't in the mod's System folder"))?;
    let user_ini = ini_in(&format!("{mod_name}User.ini"));
    let edit_packages = system_ini.values(
        "Editor.EditorEngine",
        "EditPackages",
        usagi_runtime::ini::Op::Set,
    );

    // What the loader saw before `ucc make` stopped loading config
    // (`GUglyHackFlags |= 64`, `UMakeCommandlet.cpp:48`).
    let loaded = ["core", "engine", "editor", "unrealed"];
    let precedences = usagi_core::Precedences::stock();
    let global_order = lines(&options.global_order)?;
    let global_names = lines(&options.global_names)?;
    let global_objects = lines(&options.global_objects)?;

    // Compiled packages go first on the search path, so later ones see them.
    let mut paths = game.paths.clone();
    paths.insert(
        0,
        usagi_pkg::SearchPath {
            dir: out.clone(),
            extension: ".u".into(),
        },
    );

    for (index, name) in edit_packages.iter().enumerate() {
        let classes = find_ci(&game.root, name).and_then(|p| find_ci(&p, "Classes"));
        let wanted = if options.packages.is_empty() {
            // As UCC does, leave alone a package that's already compiled.
            let built = usagi_pkg::Packages::new(game.paths.clone())
                .get(name)
                .is_some();
            if classes.is_some() && built {
                eprintln!(
                    "skipping {name}: already compiled (name it with --package to compile it)"
                );
            }
            classes.is_some() && !built
        } else {
            options
                .packages
                .iter()
                .any(|p| p.eq_ignore_ascii_case(name))
        };
        let Some(classes) = classes.filter(|_| wanted) else {
            continue;
        };
        let mut files = Vec::new();
        source_files(&classes, &mut files);
        let mut sources = Vec::new();
        for file in &files {
            let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
            let text = decode(&bytes);
            check_execs(file, &text)?;
            let program = usagi_core::parse_program_with_precedences(
                &text,
                &Default::default(),
                &precedences,
            )
            .map_err(|e| format!("{}: {e:?}", file.display()))?
            .program;
            sources.push(Source { text, program });
        }
        let visible: Vec<String> = edit_packages[..index].to_vec();
        let config_packages: Vec<String> = visible
            .iter()
            .filter(|p| loaded.contains(&p.to_lowercase().as_str()))
            .cloned()
            .collect();
        let packages = Arc::new(usagi_pkg::Packages::new(paths.clone()));
        let mut builder = Builder::new(Arc::clone(&packages), name, visible)
            .map_err(|e| format!("{name}: {e}"))?
            .with_global_order(global_order.clone())
            .with_global_tables(global_names.clone(), global_objects.clone())
            .with_config(Some(system_ini.clone()), user_ini.clone(), config_packages);
        if options.lenient {
            builder = builder.lenient();
        }
        eprintln!("compiling {name} ({} classes)", sources.len());
        let editor = builder
            .build(&sources)
            .map_err(|e| format!("{name}: {e}"))?;
        let bytes = editor
            .to_bytes(&packages)
            .map_err(|e| format!("{name}: {e}"))?;
        let file = out.join(format!("{name}.u"));
        std::fs::write(&file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        eprintln!("wrote {}", file.display());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
