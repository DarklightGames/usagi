//! Compiles a mod's packages with usagi's compiler instead of UCC, for
//! trying it out: `usagi-compile <game or mod dir> --out <dir>`.
//!
//! `usagi build --compiler=usagi` compiles the same way, in the game's
//! folders; this writes only to `--out`, never to them. Packages are compiled in the mod's `EditPackages` order,
//! those with a `Classes` folder in the game's folder; the ones before a
//! package, and any compiled here before it, are what it can see.

use std::path::PathBuf;
use std::process::ExitCode;

use usagi_compiler::Make;
use usagi_runtime::game::{Game, find_ci};
use usagi_runtime::ini::Ini;

const USAGE: &str = "usage: usagi-compile <game or mod dir> --out <dir> [--package NAME]... \
[--lenient] [--cache DIR] [--global-order FILE] [--global-names FILE] [--global-objects FILE]";

#[derive(Default)]
struct Options {
    dir: Option<PathBuf>,
    out: Option<PathBuf>,
    packages: Vec<String>,
    lenient: bool,
    cache: Option<PathBuf>,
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
            "--cache" => options.cache = Some(value("--cache")?.into()),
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

    let global_order = lines(&options.global_order)?;
    let global_names = lines(&options.global_names)?;
    let global_objects = lines(&options.global_objects)?;
    let mut make = Make::new(&game, &edit_packages, &system_ini, user_ini.as_ref());
    if let Some(cache) = &options.cache {
        make = make.with_cache(cache.clone());
    }
    make.lenient = options.lenient;
    make.global_order = global_order;
    make.global_names = global_names;
    make.global_objects = global_objects;
    let built = |name: &str| {
        usagi_pkg::Packages::new(game.paths.clone())
            .get(name)
            .is_some()
    };
    let mut wanted = Vec::new();
    for name in &edit_packages {
        let classes = find_ci(&game.root, name).and_then(|p| find_ci(&p, "Classes"));
        let compile = if options.packages.is_empty() {
            // As UCC does, leave alone a package that's already compiled.
            if classes.is_some() && built(name) {
                eprintln!(
                    "skipping {name}: already compiled (name it with --package to compile it)"
                );
            }
            classes.is_some() && !built(name)
        } else {
            options
                .packages
                .iter()
                .any(|p| p.eq_ignore_ascii_case(name))
        };
        if let Some(classes) = classes.filter(|_| compile) {
            wanted.push((name, classes));
        }
    }
    make.parse_ahead(wanted.iter().map(|(_, classes)| classes.clone()).collect());
    for (name, classes) in wanted {
        eprintln!("compiling {name}");
        let file = make.package(name, &classes, &out, &mut |w| eprintln!("{w}"), &mut |_| {})?;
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
