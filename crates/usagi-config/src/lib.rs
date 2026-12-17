//! Configuration files (`usagi.toml`), and merging them with command-line
//! flags: what `usagi` and its language server read, as `docs/CLI.md`
//! describes.

mod hooks;

use std::fs;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use usagi_core::{LintSelection, Precedences};

use usagi_runtime::game::find_ci;

pub use hooks::{Hook, HookCommand, HookTable, ResolvedHook};

/// The names a configuration file may have, in order of preference.
pub const FILE_NAMES: [&str; 2] = ["usagi.toml", ".usagi.toml"];

/// The contents of a configuration file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ConfigFile {
    pub include: Option<Vec<String>>,
    pub exclude: Option<Vec<String>>,
    pub strict: Option<bool>,
    /// How many files to parse, or UCC processes to run, at once.
    pub jobs: Option<std::num::NonZeroU16>,
    #[serde(default)]
    pub lint: LintConfig,
    #[serde(default)]
    pub format: FormatConfig,
    #[serde(default)]
    pub build: BuildConfig,
}

/// Settings for `usagi format`. A mod's configuration file overrides each
/// one it sets.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct FormatConfig {
    /// The longest a line may be. Default: 120.
    pub line_width: Option<std::num::NonZeroUsize>,
    /// `spaces` (the default) or `tabs`.
    pub indent_style: Option<IndentStyle>,
    /// How many spaces one level of indentation is. Default: 4.
    pub indent_width: Option<std::num::NonZeroU8>,
    /// The most non-empty arguments a call that doesn't fit on its line may
    /// have to go one per line; one with more is filled. Default: 4.
    pub max_one_per_line_arguments: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndentStyle {
    Spaces,
    Tabs,
}

/// The formatter's settings, from the `[format]` table.
pub fn format_options(
    config: &LoadedConfig,
) -> Result<usagi_core::format::FormatOptions, ConfigError> {
    format_options_with(config, game_precedences(&game_root(config)))
}

/// [`format_options`], with the game's precedences already worked out.
pub fn format_options_with(
    config: &LoadedConfig,
    precedences: Precedences,
) -> Result<usagi_core::format::FormatOptions, ConfigError> {
    use usagi_core::format::{FormatOptions, Indent};
    let format = &config.file.format;
    let defaults = FormatOptions::default();
    if format.indent_style == Some(IndentStyle::Tabs) && format.indent_width.is_some() {
        let path = config
            .path
            .as_deref()
            .map_or_else(|| "usagi.toml".to_string(), |p| p.display().to_string());
        return Err(ConfigError(format!(
            "{path}: format.indent-width doesn't apply to format.indent-style = \"tabs\""
        )));
    }
    Ok(FormatOptions {
        indent: match format.indent_style {
            Some(IndentStyle::Tabs) => Indent::Tabs,
            _ => format
                .indent_width
                .map_or(defaults.indent, |n| Indent::Spaces(n.get().into())),
        },
        line_width: format.line_width.map_or(defaults.line_width, |n| n.get()),
        max_one_per_line_arguments: format
            .max_one_per_line_arguments
            .unwrap_or(defaults.max_one_per_line_arguments),
        precedences,
    })
}

/// Settings for `usagi build`. `mod`, `root` and `ini` are read from the
/// configuration found as usual. `version` and `version-class` are read from
/// the mod's own configuration file, `<root>/<Mod>/usagi.toml`, when building
/// a mod, and from the usual one otherwise. `wine`, `compiler`, `target`,
/// `progress`, `locked`, `fonts`, `minimum-usagi-version`, `pre-build`,
/// `post-build` and `post-build-on-failure` can be in either.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct BuildConfig {
    /// The mod to build: the folder in the game directory that has a
    /// `System/Default.ini`.
    #[serde(rename = "mod")]
    pub mod_name: Option<String>,
    /// The game directory, relative to the configuration file. Default: the
    /// configuration file's directory.
    pub root: Option<PathBuf>,
    /// The program that runs `UCC.exe` on systems other than Windows.
    /// Default: `wine`.
    pub wine: Option<String>,
    /// The mod's version, `MAJOR.MINOR.PATCH` or `MAJOR.MINOR.PATCH-PRERELEASE`.
    pub version: Option<String>,
    /// Generate an UnrealScript class with the version and the Git commit and
    /// branch at this path, relative to the game directory.
    pub version_class: Option<PathBuf>,
    /// Without a mod: the INI in `<root>/System` whose `EditPackages` are
    /// built, e.g. `RedOrchestra.ini`.
    pub ini: Option<String>,
    /// Globs of package names that are never deleted or rebuilt.
    #[serde(default)]
    pub locked: Vec<String>,
    /// TrueType font files, or folders of them, relative to the game
    /// directory, that `#exec NEW TrueTypeFontFactory` looks in before the
    /// system's fonts.
    #[serde(default)]
    pub fonts: Vec<PathBuf>,
    /// What compiles the packages. Default: UCC.
    pub compiler: Option<Compiler>,
    /// With usagi's compiler, the build of UCC whose code it writes.
    /// Default: 3369.
    pub target: Option<Target>,
    /// When to show live progress bars. Default: auto, on a terminal.
    pub progress: Option<ProgressChoice>,
    /// The oldest usagi that may build the project, `MAJOR.MINOR.PATCH`.
    pub minimum_usagi_version: Option<String>,
    /// Commands to run before a build, in order, and before anything is
    /// written or compiled.
    #[serde(default)]
    pub pre_build: Vec<Hook>,
    /// Commands to run after a build, in order.
    #[serde(default)]
    pub post_build: Vec<Hook>,
    /// Run `post-build` even if a package failed to compile. Default: false.
    pub post_build_on_failure: Option<bool>,
}

/// What `usagi build` compiles packages with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum Compiler {
    /// `UCC.exe make`, run with Wine where needed.
    #[default]
    Ucc,
    /// usagi's compiler (experimental): no Wine, but not every UnrealScript
    /// feature is supported yet.
    Usagi,
}

/// The build of UCC whose code usagi's compiler writes, where builds
/// differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum Target {
    /// UT2004's last build from Epic, and the engines made from it.
    #[default]
    #[serde(rename = "3369")]
    #[cfg_attr(feature = "clap", value(name = "3369"))]
    Ucc3369,
    /// OldUnreal's UT2004 patch.
    #[serde(rename = "3374")]
    #[cfg_attr(feature = "clap", value(name = "3374"))]
    Ucc3374,
}

impl Compiler {
    /// The name `build.compiler` gives it.
    pub fn name(self) -> &'static str {
        match self {
            Compiler::Ucc => "ucc",
            Compiler::Usagi => "usagi",
        }
    }
}

impl Target {
    /// The name `build.target` gives it.
    pub fn name(self) -> &'static str {
        match self {
            Target::Ucc3369 => "3369",
            Target::Ucc3374 => "3374",
        }
    }
}

/// When `usagi build` shows live progress bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum ProgressChoice {
    /// When standard output is a terminal.
    #[default]
    Auto,
    Always,
    Never,
}

/// Loads a mod's own configuration file, `usagi.toml` or `.usagi.toml` in
/// `mod_dir`, if it has one.
pub fn load_mod(mod_dir: &Path) -> Result<Option<LoadedConfig>, ConfigError> {
    let Some(path) = FILE_NAMES
        .iter()
        .map(|name| mod_dir.join(name))
        .find(|path| path.is_file())
    else {
        return Ok(None);
    };
    let config = load(Some(&path), false, mod_dir)?;
    let build = &config.file.build;
    for (key, set) in [
        ("mod", build.mod_name.is_some()),
        ("root", build.root.is_some()),
        ("ini", build.ini.is_some()),
    ] {
        if set {
            let flag = match key {
                "ini" => String::new(),
                _ => format!(", or pass --{}", key),
            };
            return Err(ConfigError(format!(
                "{}: build.{} can't be set in a mod's configuration; set it in the game directory's{}",
                path.display(),
                key,
                flag
            )));
        }
    }
    Ok(Some(config))
}

/// The default number of jobs: half the logical CPUs, so that the rest of
/// the machine stays responsive.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1))
}

/// The game directory: `build.root`, relative to the configuration file,
/// or the configuration file's directory.
pub fn game_root(config: &LoadedConfig) -> PathBuf {
    let root = match &config.file.build.root {
        Some(root) => config.dir.join(root),
        None => config.dir.clone(),
    };
    std::path::absolute(&root).unwrap_or(root)
}

/// How the game that `dir` is in groups expressions by their operators: the
/// precedences its compiled `Object` declares (`Core.Object`). UCC takes the
/// precedence of the last overload it finds, in the class and then each
/// superclass, so for an operator that `Object` declares (the farthest
/// superclass) it's `Object`'s whatever the class is. The stock table, as
/// UT2004's `Object` declares it, if `dir` isn't in a game or its `Object`
/// can't be read.
pub fn game_precedences(dir: &Path) -> Precedences {
    let Some(game) = usagi_runtime::game::Game::find(dir) else {
        return Precedences::stock();
    };
    let classes = usagi_runtime::CompiledClasses::new(std::sync::Arc::new(
        usagi_pkg::Packages::new(game.paths),
    ));
    classes
        .find_class("Core.Object")
        .and_then(|object| classes.operators(&object))
        .map_or_else(Precedences::stock, |table| Precedences::from_table(&table))
}

/// The configuration for a mod: `config` with the settings of the mod's own
/// file, `<game_root>/<mod_name>/usagi.toml`, if it has one, on top.
/// `include`, `exclude`, `strict`, `jobs`, `lint.select`, `build.wine`, `build.compiler`, `build.target`, `build.progress` and
/// `build.minimum-usagi-version` and `build.post-build-on-failure` in the mod's file replace `config`'s; `lint.extend-select`, `lint.ignore`,
/// `lint.per-path`, `build.pre-build` and `build.post-build` are added to them. Globs in both files are then relative
/// to the game directory.
pub fn merge_mod(
    config: LoadedConfig,
    game_root: &Path,
    mod_name: &str,
) -> Result<LoadedConfig, ConfigError> {
    let Some(mod_config) = load_mod(&game_root.join(mod_name))? else {
        return Ok(config);
    };
    let (root, modded) = (config.file, mod_config.file);
    let concat = |mut a: Vec<String>, b: Vec<String>| {
        a.extend(b);
        a
    };
    let mut per_path = root.lint.per_path;
    per_path.extend(modded.lint.per_path);
    let file = ConfigFile {
        include: modded.include.or(root.include),
        exclude: modded.exclude.or(root.exclude),
        strict: modded.strict.or(root.strict),
        jobs: modded.jobs.or(root.jobs),
        lint: LintConfig {
            select: modded.lint.select.or(root.lint.select),
            extend_select: concat(root.lint.extend_select, modded.lint.extend_select),
            ignore: concat(root.lint.ignore, modded.lint.ignore),
            per_path,
        },
        format: FormatConfig {
            line_width: modded.format.line_width.or(root.format.line_width),
            indent_style: modded.format.indent_style.or(root.format.indent_style),
            indent_width: modded.format.indent_width.or(root.format.indent_width),
            max_one_per_line_arguments: modded
                .format
                .max_one_per_line_arguments
                .or(root.format.max_one_per_line_arguments),
        },
        build: BuildConfig {
            mod_name: Some(mod_name.to_string()),
            root: root.build.root,
            wine: modded.build.wine.or(root.build.wine),
            version: modded.build.version,
            version_class: modded.build.version_class,
            ini: root.build.ini,
            locked: concat(root.build.locked, modded.build.locked),
            fonts: [root.build.fonts, modded.build.fonts].concat(),
            compiler: modded.build.compiler.or(root.build.compiler),
            target: modded.build.target.or(root.build.target),
            progress: modded.build.progress.or(root.build.progress),
            minimum_usagi_version: modded
                .build
                .minimum_usagi_version
                .or(root.build.minimum_usagi_version),
            pre_build: [root.build.pre_build, modded.build.pre_build].concat(),
            post_build: [root.build.post_build, modded.build.post_build].concat(),
            post_build_on_failure: modded
                .build
                .post_build_on_failure
                .or(root.build.post_build_on_failure),
        },
    };
    Ok(LoadedConfig {
        path: mod_config.path,
        dir: game_root.to_path_buf(),
        file,
    })
}

/// `config` merged with the configuration of the mod it names in
/// `build.mod`, if any. Used by every command but `build`, which may be
/// given another mod.
pub fn with_default_mod(config: LoadedConfig) -> Result<LoadedConfig, ConfigError> {
    let Some(mod_name) = config.file.build.mod_name.clone() else {
        return Ok(config);
    };
    let root = game_root(&config);
    merge_mod(config, &root, &mod_name)
}

/// When building a mod, checks that the configuration found as usual doesn't
/// set what only the mod's configuration may.
pub fn check_root_build(config: &LoadedConfig, building_mod: bool) -> Result<(), ConfigError> {
    if !building_mod {
        return Ok(());
    }
    let build = &config.file.build;
    for (key, set) in [
        ("version", build.version.is_some()),
        ("version-class", build.version_class.is_some()),
    ] {
        if set {
            let path = config
                .path
                .as_deref()
                .map_or_else(|| "usagi.toml".to_string(), |p| p.display().to_string());
            return Err(ConfigError(format!(
                "{}: when building a mod, build.{} can only be set in the mod's own configuration, <root>/<Mod>/usagi.toml (run `usagi build` from the game directory)",
                path, key
            )));
        }
    }
    Ok(())
}

/// Checks that `current`, this usagi's version, is at least the
/// configuration's `build.minimum-usagi-version`, if it sets one. Only the
/// version's numbers are compared: a prerelease counts as its release.
pub fn check_usagi_version(config: &LoadedConfig, current: &str) -> Result<(), ConfigError> {
    let Some(minimum) = &config.file.build.minimum_usagi_version else {
        return Ok(());
    };
    let path = config
        .path
        .as_deref()
        .map_or_else(|| "usagi.toml".to_string(), |p| p.display().to_string());
    let Some(required) = version_numbers(minimum) else {
        return Err(ConfigError(format!(
            "{}: invalid build.minimum-usagi-version {:?}: expected MAJOR.MINOR.PATCH",
            path, minimum
        )));
    };
    let running = version_numbers(current).unwrap_or_default();
    if running < required {
        return Err(ConfigError(format!(
            "{}: this project needs usagi {} or later (build.minimum-usagi-version), but this is usagi {}; update it with `cargo install usagi-cli`",
            path, minimum, current
        )));
    }
    Ok(())
}

/// The numbers of a `MAJOR.MINOR.PATCH` version, ignoring any
/// `-PRERELEASE` or `+BUILD` after them.
fn version_numbers(version: &str) -> Option<[u64; 3]> {
    let numbers = version.split(['-', '+']).next().unwrap_or_default();
    let parts: Vec<u64> = numbers
        .split('.')
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LintConfig {
    pub select: Option<Vec<String>>,
    #[serde(default)]
    pub extend_select: Vec<String>,
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(default)]
    pub per_path: Vec<PerPathConfig>,
}

/// Lint settings for the files matching `paths`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PerPathConfig {
    pub paths: Vec<String>,
    #[serde(default)]
    pub extend_select: Vec<String>,
    #[serde(default)]
    pub ignore: Vec<String>,
}

/// A configuration problem. Reported with exit code 2.
#[derive(Debug)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A configuration file and the directory its globs are relative to.
pub struct LoadedConfig {
    pub path: Option<PathBuf>,
    pub dir: PathBuf,
    pub file: ConfigFile,
}

/// Finds the configuration file for `start`: the first `usagi.toml` or
/// `.usagi.toml` in `start` or one of its ancestors. A mod's own file is
/// skipped for the game directory's, if it has one, since the mod's is only
/// ever used together with it.
pub fn find(start: &Path) -> Option<PathBuf> {
    let path = start.ancestors().find_map(|dir| {
        FILE_NAMES
            .iter()
            .map(|name| dir.join(name))
            .find(|path| path.is_file())
    })?;
    let dir = path.parent()?;
    match dir.parent() {
        Some(game_dir) if is_mod_dir(dir, game_dir) => find(game_dir).or(Some(path)),
        _ => Some(path),
    }
}

/// Whether `dir` is a mod's folder: it has a `System/Default.ini`, and it's
/// in `game_dir`, a game directory (one with a `System/UCC.exe`).
fn is_mod_dir(dir: &Path, game_dir: &Path) -> bool {
    let in_system = |dir: &Path, name: &str| {
        find_ci(dir, "System").is_some_and(|system| find_ci(&system, name).is_some())
    };
    in_system(dir, "Default.ini") && in_system(game_dir, "UCC.exe")
}

/// Loads the configuration: `explicit` if given, else the file found from
/// `cwd`, unless `disabled`.
pub fn load(
    explicit: Option<&Path>,
    disabled: bool,
    cwd: &Path,
) -> Result<LoadedConfig, ConfigError> {
    let path = match (disabled, explicit) {
        (true, _) => None,
        (false, Some(path)) => Some(cwd.join(path)),
        (false, None) => find(cwd),
    };
    let Some(path) = path else {
        return Ok(LoadedConfig {
            path: None,
            dir: cwd.to_path_buf(),
            file: ConfigFile::default(),
        });
    };
    let text =
        fs::read_to_string(&path).map_err(|e| ConfigError(format!("{}: {}", path.display(), e)))?;
    let file: ConfigFile =
        toml::from_str(&text).map_err(|e| ConfigError(format!("{}: {}", path.display(), e)))?;
    for (key, hooks) in [
        ("pre-build", &file.build.pre_build),
        ("post-build", &file.build.post_build),
    ] {
        for (index, hook) in hooks.iter().enumerate() {
            hook.validate().map_err(|e| {
                ConfigError(format!(
                    "{}: build.{}[{}]: {}",
                    path.display(),
                    key,
                    index,
                    e
                ))
            })?;
        }
    }
    let dir = path
        .parent()
        .map_or_else(|| cwd.to_path_buf(), Path::to_path_buf);
    Ok(LoadedConfig {
        path: Some(path),
        dir,
        file,
    })
}

/// Globs and the directory they are relative to.
#[derive(Debug, Clone)]
pub struct Globs {
    base: PathBuf,
    set: GlobSet,
    len: usize,
}

impl Globs {
    pub fn new(base: &Path, patterns: &[String], what: &str) -> Result<Self, ConfigError> {
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            let normalized = pattern.replace('\\', "/");
            let normalized = normalized.trim_start_matches("./").trim_end_matches('/');
            let glob = GlobBuilder::new(normalized)
                .case_insensitive(true)
                .literal_separator(true)
                .build()
                .map_err(|e| ConfigError(format!("invalid {} glob {:?}: {}", what, pattern, e)))?;
            builder.add(glob);
        }
        let set = builder
            .build()
            .map_err(|e| ConfigError(format!("invalid {} globs: {}", what, e)))?;
        Ok(Globs {
            base: base.to_path_buf(),
            set,
            len: patterns.len(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether a glob matches `path` or one of the folders it's in. `path`
    /// must be absolute; it's matched relative to the globs' directory.
    pub fn matches(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.base) else {
            return false;
        };
        relative
            .ancestors()
            .filter(|p| !p.as_os_str().is_empty())
            .any(|p| self.set.is_match(p))
    }
}

/// Settings for one run, after merging the configuration with flags.
pub struct Settings {
    pub include: Globs,
    pub exclude: Globs,
    pub strict: bool,
    pub selection: LintSelection,
    pub per_path: Vec<(Globs, LintSelection)>,
    /// How many files to check at once.
    pub jobs: usize,
    /// How the game groups expressions by their operators: from the
    /// compiled `Object` of the game that the configuration's directory is
    /// in, or the stock table if it's in none.
    pub precedences: Precedences,
    /// The folder of the game the configuration is for, or of the mod it
    /// builds by default (`build.mod`): where the game's compiled packages
    /// are found from (`usagi_runtime::Game::find`).
    pub game_dir: PathBuf,
}

/// Flags that override the configuration.
#[derive(Default)]
pub struct Overrides {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub strict: Option<bool>,
    pub jobs: Option<u16>,
    pub select: Vec<String>,
    pub extend_select: Vec<String>,
    pub ignore: Vec<String>,
}

impl Settings {
    /// Merges `config` with `overrides`. Flag globs are relative to `cwd`.
    pub fn new(
        config: &LoadedConfig,
        overrides: Overrides,
        cwd: &Path,
    ) -> Result<Self, ConfigError> {
        let in_config = |key: &str| match &config.path {
            Some(path) => format!("{} in {}", key, path.display()),
            None => key.to_string(),
        };
        let file = &config.file;

        let globs = |flag: Vec<String>, configured: &Option<Vec<String>>, what: &str| {
            if flag.is_empty() {
                Globs::new(
                    &config.dir,
                    configured.as_deref().unwrap_or_default(),
                    &in_config(what),
                )
            } else {
                Globs::new(cwd, &flag, &format!("--{}", what))
            }
        };
        let include = globs(overrides.include, &file.include, "include")?;
        let exclude = globs(overrides.exclude, &file.exclude, "exclude")?;

        let select_key = if overrides.select.is_empty() {
            in_config("lint.select")
        } else {
            "--select".to_string()
        };
        let mut select = if overrides.select.is_empty() {
            file.lint
                .select
                .clone()
                .unwrap_or_else(|| vec!["ALL".to_string()])
        } else {
            overrides.select
        };
        select.extend(file.lint.extend_select.iter().cloned());
        select.extend(overrides.extend_select);
        let mut ignore = file.lint.ignore.clone();
        ignore.extend(overrides.ignore);
        check_selectors(&select, &select_key)?;
        check_selectors(&ignore, &in_config("lint.ignore"))?;
        let selection = LintSelection::new(select, ignore);

        let mut per_path = Vec::new();
        for (i, entry) in file.lint.per_path.iter().enumerate() {
            let key = in_config(&format!("lint.per-path[{}]", i));
            check_selectors(&entry.extend_select, &key)?;
            check_selectors(&entry.ignore, &key)?;
            let globs = Globs::new(&config.dir, &entry.paths, &key)?;
            per_path.push((globs, entry));
        }
        // Each file's selection is the global one plus every matching
        // per-path entry, in order, so later entries win.
        let per_path = per_path
            .into_iter()
            .map(|(globs, entry)| {
                let selection =
                    LintSelection::new(entry.extend_select.clone(), entry.ignore.clone());
                (globs, selection)
            })
            .collect();

        Ok(Settings {
            include,
            exclude,
            strict: overrides.strict.or(file.strict).unwrap_or(false),
            jobs: overrides
                .jobs
                .or(file.jobs.map(|n| n.get()))
                .map_or_else(default_jobs, usize::from),
            selection,
            per_path,
            precedences: game_precedences(&game_root(config)),
            game_dir: match &config.file.build.mod_name {
                Some(name) => game_root(config).join(name),
                None => game_root(config),
            },
        })
    }

    /// Whether a lint that needs the project (see
    /// [`usagi_core::Lint::needs_project`]) is selected anywhere, so that the
    /// project has to be indexed.
    pub fn project_lints_enabled(&self) -> bool {
        usagi_core::Lint::ALL
            .iter()
            .filter(|lint| lint.needs_project())
            .any(|&lint| {
                self.selection.is_enabled(lint)
                    || self.per_path.iter().any(|(_, entry)| {
                        LintSelection::new(entry.select.iter().map(String::as_str), [])
                            .is_enabled(lint)
                    })
            })
    }

    /// Whether `lint` is reported for the file at `path`.
    pub fn is_enabled(&self, path: &Path, lint: usagi_core::Lint) -> bool {
        let mut enabled = self.selection.is_enabled(lint);
        for (globs, entry) in &self.per_path {
            if globs.matches(path) {
                let selected = |list: &[String]| {
                    LintSelection::new(list.iter().map(String::as_str), std::iter::empty())
                        .is_enabled(lint)
                };
                if selected(&entry.select) {
                    enabled = true;
                }
                if selected(&entry.ignore) {
                    enabled = false;
                }
            }
        }
        enabled
    }
}

fn check_selectors(selectors: &[String], key: &str) -> Result<(), ConfigError> {
    match selectors
        .iter()
        .find(|s| !LintSelection::is_valid_selector(s))
    {
        Some(bad) => Err(ConfigError(format!("{}: unknown lint {:?}", key, bad))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_text(text: &str) -> Result<LoadedConfig, ConfigError> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("usagi-config-hooks-{}-{}", std::process::id(), id));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usagi.toml");
        fs::write(&path, text).unwrap();
        let result = load(Some(&path), false, &dir);
        fs::remove_dir_all(&dir).unwrap();
        result
    }

    #[test]
    fn hooks_load() {
        let config = load_text(
            "[build]\npre-build = [\"a\"]\npost-build = [[\"b\", \"c\"]]\npost-build-on-failure = true\n",
        )
        .unwrap();
        assert_eq!(config.file.build.pre_build.len(), 1);
        assert_eq!(config.file.build.post_build.len(), 1);
        assert_eq!(config.file.build.post_build_on_failure, Some(true));
    }

    #[test]
    fn invalid_hook_names_its_place() {
        let error = load_text("[build]\npre-build = [\"a\"]\npost-build = [\"b\", \"\"]\n")
            .err()
            .unwrap();
        assert!(
            error.0.contains("build.post-build[1]: a command is empty"),
            "{}",
            error.0
        );
        let error = load_text("[build]\npre-build = [{}]\n").err().unwrap();
        assert!(error.0.contains("build.pre-build[0]"), "{}", error.0);
    }
}
