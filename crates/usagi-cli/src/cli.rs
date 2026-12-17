//! Command-line arguments.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "usagi",
    version,
    about = "Parse and lint Unreal Engine 2 UnrealScript, and build mods"
)]
pub struct Cli {
    /// Use this configuration file instead of searching for one.
    #[arg(long, global = true, value_name = "FILE", conflicts_with = "no_config")]
    pub config: Option<PathBuf>,

    /// Don't read any configuration file.
    #[arg(long, global = true)]
    pub no_config: bool,

    /// When to use colour.
    #[arg(long, global = true, value_enum, default_value_t = ColorChoice::Auto)]
    pub color: ColorChoice,

    /// How many files to parse, objects to export, or UCC processes to run,
    /// at once. Default: half the logical CPUs.
    #[arg(long, short, global = true, value_name = "N", value_parser = clap::value_parser!(u16).range(1..))]
    pub jobs: Option<u16>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Parse files and report syntax errors and recovered problems.
    Parse(ParseArgs),
    /// Parse files and report lint problems.
    Lint(LintArgs),
    /// Format files in place, in the house style.
    Format(FormatArgs),
    /// Compile a mod's out-of-date packages with UCC.
    Build(BuildArgs),
    /// Inspect package files (`.u`, `.utx`, `.ut2`, ...).
    Pkg(PkgArgs),
    /// Draw the project's class hierarchy, or how its packages depend on each
    /// other.
    Graph(GraphArgs),
    /// Run the language server, for an editor, on standard input and output.
    Lsp(LspArgs),
}

#[derive(Debug, Args)]
pub struct LspArgs {
    /// Talk over standard input and output: the only transport, and the
    /// default. Accepted because language clients pass it.
    #[arg(long)]
    pub stdio: bool,
}

#[derive(Debug, Args)]
pub struct GraphArgs {
    /// Files and folders to read, with every `.uc` file under them (the
    /// configuration's `include` and `exclude` don't apply). Default: the
    /// current directory.
    pub paths: Vec<PathBuf>,

    /// Draw this class and its ancestors and descendants (see `--ancestors`,
    /// `--descendants` and `--depth`), in place of every class. Written
    /// `Class` or `Package.Class`, in any case. Can be repeated or
    /// comma-separated.
    #[arg(long, value_name = "CLASS", value_delimiter = ',')]
    pub class: Vec<String>,

    /// With `--class`: only the classes they extend.
    #[arg(long, requires = "class")]
    pub ancestors: bool,

    /// With `--class`: only the classes that extend them.
    #[arg(long, requires = "class")]
    pub descendants: bool,

    /// With `--class`: how many levels up and down to go.
    #[arg(long, requires = "class", value_name = "N")]
    pub depth: Option<usize>,

    /// Draw packages and which depends on which (a class of one extends a
    /// class of the other), in place of classes.
    #[arg(long)]
    pub packages: bool,

    /// How to draw the graph.
    #[arg(long, value_enum, default_value_t = GraphFormat::Tree)]
    pub format: GraphFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum GraphFormat {
    /// An indented tree, a class under the one it extends.
    Tree,
    /// Graphviz DOT, for `dot -Tsvg`.
    Dot,
    /// A Mermaid flowchart, which GitHub draws in Markdown.
    Mermaid,
    /// Nodes and edges, as JSON.
    Json,
}

#[derive(Debug, Args)]
pub struct PkgArgs {
    #[command(subcommand)]
    pub command: PkgCommand,
}

#[derive(Debug, Subcommand)]
pub enum PkgCommand {
    /// Print a package's summary (its version, flags, GUID, generations and
    /// where its tables are) and the packages it depends on; with
    /// `--imports`/`--exports`, its imports and exports.
    List(PkgListArgs),
    /// Show or change packages' flags (`AllowDownload`, `ServerSideOnly`,
    /// ...).
    Flags(PkgFlagsArgs),
    /// Print objects' properties (`Format`, `USize`, ...) as T3D; with
    /// `--property`, as a table with a column for each property.
    Obj(PkgObjArgs),
    /// Print classes' default properties, worked out through their
    /// superclasses: by default what each class changes, as its
    /// `defaultproperties` would say it.
    Defaults(PkgDefaultsArgs),
    /// Export packages' localization (`.int` files), as UCC's DumpInt does:
    /// their localized classes' defaults, and their objects' localized
    /// values.
    Dumpint(PkgDumpintArgs),
    /// Export objects to files: each object's native data (the bytes after
    /// its properties) to a `.bin` file, and its properties as T3D to a
    /// `.t3d` file.
    Export(PkgExportArgs),
    /// Compare two versions of a package: its summary, dependencies,
    /// imports, and the objects added, removed or changed (their flags,
    /// sizes, properties and native data).
    Diff(PkgDiffArgs),
    /// Add a texture to a package, from a TGA or DDS file, with its mipmaps
    /// and the properties the engine's own importer sets.
    ImportTexture(PkgImportTextureArgs),
    /// Make a new, empty package, in the file format of the game it's in.
    New(PkgNewArgs),
}

/// A number, in decimal or as `0x` and hexadecimal.
fn parse_u32(text: &str) -> Result<u32, String> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => text.parse(),
    }
    .map_err(|e| e.to_string())
}

#[derive(Debug, Args)]
pub struct PkgNewArgs {
    /// The new package's file, such as `Textures/MyPkg.utx`. The package is
    /// named after its file (the part before the first `.`). A `.uz2`
    /// extension writes it compressed.
    #[arg(value_name = "PATH")]
    pub path: PathBuf,

    /// The game whose packages this is for: its folder, with a
    /// `System/Default.ini`. Default: the game `PATH` is in.
    ///
    /// By default the package's file tag, version and licensee version are
    /// those of the game's `Engine` package, found by the game's `Paths`, so
    /// that the game reads the new package like its own. `--tag`,
    /// `--version` and `--licensee` replace them (with all three, no game
    /// is needed).
    #[arg(long, value_name = "DIR")]
    pub game: Option<PathBuf>,

    /// The file tag, in decimal or as `0x` and hexadecimal: `0x9E2A83C1` for
    /// most games', `0x9E2A83C2` for Red Orchestra's and Killing Floor's.
    /// Default: the game's `Engine` package's.
    #[arg(long, value_name = "TAG", value_parser = parse_u32)]
    pub tag: Option<u32>,

    /// The engine version, 68 or later (128 for Unreal Tournament 2004 and
    /// Red Orchestra). Default: the game's `Engine` package's.
    #[arg(long, value_name = "N")]
    pub version: Option<u16>,

    /// The licensee version (29 for Unreal Tournament 2004 and Red
    /// Orchestra). Default: the game's `Engine` package's.
    #[arg(long, value_name = "N")]
    pub licensee: Option<u16>,

    /// Replace the file if it's there.
    #[arg(long)]
    pub force: bool,
}

/// How a texture's alpha is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TransparencyArg {
    /// From the image's alpha: opaque, a cutout (only fully transparent or
    /// fully opaque pixels) or smooth.
    Auto,
    /// Opaque: neither `bAlphaTexture` nor `bMasked`.
    None,
    /// Smooth transparency: `bAlphaTexture`.
    Alpha,
    /// A cutout: `bMasked`.
    Masked,
}

#[derive(Debug, Args)]
pub struct PkgImportTextureArgs {
    /// The package file to add the texture to. A `.uz2` file is decompressed
    /// first, and written compressed again.
    #[arg(value_name = "PATH")]
    pub path: PathBuf,

    /// The texture's name in the package: `Walls.Brick` (a group and a name;
    /// groups are made if they aren't there), `MyPkg.Walls.Brick` or
    /// `Texture'MyPkg.Walls.Brick'`.
    #[arg(value_name = "OBJECT")]
    pub object: String,

    /// The image: a `.tga` or `.dds` file. A DDS's DXT blocks and mipmaps
    /// are used as they are.
    #[arg(value_name = "IMAGE")]
    pub image: PathBuf,

    /// How its alpha is used.
    #[arg(long, value_enum, default_value = "auto")]
    pub transparency: TransparencyArg,

    /// Its `LODSet`: one of the values of the game's `ELODSet` (read from
    /// its `Engine` package), by name with or without its prefix
    /// (`Interface`, `LODSET_Interface`) or by number. Default: the class's.
    #[arg(long, value_name = "SET")]
    pub lod_set: Option<String>,

    /// Don't make mipmaps for an uncompressed image that has only one.
    #[arg(long)]
    pub no_mipmaps: bool,

    /// Write the package here instead of over `PATH`.
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct PkgDiffArgs {
    /// `[REV [REV]] PATH`: a package file, compared in git revisions: HEAD
    /// and the working tree, `REV` and the working tree, or the two
    /// revisions. Or `OLD NEW`: two files, or `REV:PATH` for a file in a git
    /// revision (e.g. `HEAD~3:System/MyMod.u`). A `.uz2` file is
    /// decompressed first.
    #[arg(value_name = "REV|PATH")]
    pub args: Vec<String>,

    /// After `--`: the package file, every argument before it being a
    /// revision.
    #[arg(last = true, value_name = "PATH")]
    pub path: Option<String>,

    /// Only these objects, as UnrealScript refers to them:
    /// `Texture'MyPkg.Walls.Brick'`, or without the class,
    /// `MyPkg.Walls.Brick`, with `*`, `**` and `?`. Leaves out the summary,
    /// dependencies and imports.
    #[arg(long = "object", value_name = "OBJECT", value_delimiter = ',')]
    pub objects: Vec<String>,

    /// Only objects of these classes, by name (`Texture`) or with their
    /// package (`Engine.Texture`). Subclasses don't match. Leaves out the
    /// summary, dependencies and imports.
    #[arg(long, value_name = "CLASS", value_delimiter = ',')]
    pub class: Vec<String>,

    /// Also show what changes every time a package is saved: the GUID, the
    /// generations, where the tables are, and each object's index and where
    /// its data is.
    #[arg(long)]
    pub all: bool,

    /// Also compare where classes' and their functions' and states' source
    /// is: their lines and positions in the text, debug information's and
    /// `assert`s' lines, and the checksums of the source of the classes a
    /// class depends on. They change whenever the source above them does.
    #[arg(long)]
    pub positions: bool,

    /// Compare names, object paths and labels in the case they're spelled
    /// in. By default they match in any case, as the engine matches them;
    /// strings keep their case either way.
    #[arg(long)]
    pub match_case: bool,

    /// Exit with code 1 if the packages differ.
    #[arg(long)]
    pub exit_code: bool,

    /// Never download a package that isn't stored locally (for git, an
    /// object in Git LFS that isn't in the local cache): fail instead. This
    /// is the default.
    #[arg(long, overrides_with = "online")]
    pub offline: bool,

    /// Let git download what a revision's packages need, such as objects in
    /// Git LFS, through its filters.
    #[arg(long, overrides_with = "offline")]
    pub online: bool,

    /// Show sizes in units (`2.6 MB`). Text format only.
    #[arg(long)]
    pub humanize: bool,

    /// How to print the differences.
    #[arg(long, value_enum, default_value_t = PkgDiffFormat::Text)]
    pub format: PkgDiffFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgDiffFormat {
    /// Readable text, by section.
    Text,
    /// One line per difference, for `grep`.
    Concise,
    /// A JSON object.
    Json,
}

#[derive(Debug, Args)]
pub struct PkgExportArgs {
    /// The package files. A `.uz2` file is decompressed first.
    #[arg(required = true)]
    pub paths: Vec<PathBuf>,

    /// The objects, as UnrealScript refers to them: `Texture'MyPkg.Walls.Brick'`,
    /// or without the class, `MyPkg.Walls.Brick`. In the path, `*` matches
    /// any characters within a name, `**` any characters, and `?` one
    /// character. Default: every object in the packages.
    #[arg(long = "object", value_name = "OBJECT", value_delimiter = ',')]
    pub objects: Vec<String>,

    /// Only objects of these classes, by name (`Texture`) or with their
    /// package (`Engine.Texture`). Subclasses don't match.
    #[arg(long, value_name = "CLASS", value_delimiter = ',')]
    pub class: Vec<String>,

    /// The directory to write the files to. It's made if it doesn't exist;
    /// files already in it are overwritten.
    #[arg(short, long, value_name = "DIR")]
    pub output: PathBuf,

    /// Where in the directory each object's files go.
    #[arg(long, value_enum, default_value_t = PkgExportLayout::Folder)]
    pub layout: PkgExportLayout,

    /// What to write objects' native data as.
    #[arg(long, value_enum, default_value_t = PkgExportNative::Auto)]
    pub native: PkgExportNative,

    /// Also write the native data as it is (`.bin`) for objects written in
    /// a file format.
    #[arg(long)]
    pub raw: bool,

    /// Write every mipmap of a texture written as TGA or PNG, the smaller
    /// ones as `.mip1.tga`, `.mip2.tga`, ... (DDS always has every one).
    #[arg(long)]
    pub mips: bool,

    /// Also write each object's properties, in this format (default: T3D).
    #[arg(
        long,
        value_enum,
        value_name = "FORMAT",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "t3d"
    )]
    pub properties: Option<PkgPropertiesFormat>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgExportNative {
    /// A file format where there's one: sounds as WAV, DXT textures as DDS
    /// and other textures as TGA (16-bit greyscale ones, which TGA can't
    /// hold, as PNG). Other objects, as `.bin`.
    Auto,
    /// As `auto`, but textures as TGA.
    Tga,
    /// As `auto`, but textures as PNG.
    Png,
    /// As `auto`, but only DXT textures, as DDS; other textures as `.bin`.
    Dds,
    /// Every object's native data as it is, as `.bin`.
    Bin,
    /// No native data.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgPropertiesFormat {
    /// T3D, as UnrealEd exports objects (`.t3d`).
    T3d,
    /// JSON, as `pkg obj --format json` prints an object (`.json`).
    Json,
    /// TOML, laid out as the JSON (`.toml`).
    Toml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgExportLayout {
    /// In folders for the package, the class and the groups:
    /// `MyPkg/Texture/Walls/Brick.bin`.
    Folder,
    /// Every file in the directory, named as UnrealScript refers to the
    /// object: `Texture'MyPkg.Walls.Brick'.bin`.
    Flat,
}

#[derive(Debug, Args)]
pub struct PkgObjArgs {
    /// The package file. A `.uz2` file is decompressed first.
    pub path: PathBuf,

    /// The objects, as UnrealScript refers to them: `Texture'MyPkg.Walls.Brick'`,
    /// or without the class, `MyPkg.Walls.Brick`. In the path, `*` matches
    /// any characters within a name, `**` any characters, and `?` one
    /// character. Default: every object in the package.
    #[arg(value_name = "OBJECT")]
    pub objects: Vec<String>,

    /// Only objects of these classes, by name (`Texture`) or with their
    /// package (`Engine.Texture`). Subclasses don't match.
    #[arg(long, value_name = "CLASS", value_delimiter = ',')]
    pub class: Vec<String>,

    /// Only these properties. The text format shows them as a table, with a
    /// row for each object and a column for each property.
    #[arg(long, value_name = "NAME", value_delimiter = ',')]
    pub property: Vec<String>,

    /// Show where each property is in the object's data, its type and size,
    /// and its value's bytes. Text format only.
    #[arg(long)]
    pub raw: bool,

    /// Show the bytecode of classes, states and functions, disassembled,
    /// instead of properties: a class's own, then its states' and
    /// functions'. Text or JSON format.
    #[arg(long)]
    pub code: bool,

    /// With `--code`, also show where the source is: each object's line and
    /// position in its class's text, debug information's lines and
    /// positions, and `assert`s' lines.
    #[arg(long, requires = "code")]
    pub positions: bool,

    /// How to print the properties.
    #[arg(long, value_enum, default_value_t = PkgObjFormat::Text)]
    pub format: PkgObjFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgObjFormat {
    /// T3D, as UnrealEd exports objects, coloured on a terminal; with
    /// `--property`, a table.
    Text,
    /// T3D alone: without colour, and not a table with `--property`.
    T3d,
    /// One property per line, after its object: `Texture'MyPkg.Brick' Format=5`.
    Concise,
    /// A JSON array of objects.
    Json,
    /// TOML, laid out as the JSON: the objects are `objects`.
    Toml,
}

#[derive(Debug, Args)]
pub struct PkgDumpintArgs {
    /// The package files. A `.uz2` file is decompressed first.
    #[arg(required = true, value_name = "PATH")]
    pub paths: Vec<PathBuf>,

    /// Where to write each `<Package>.int`, keeping some of the file already
    /// there as DumpInt does. Default: the folder each package is in.
    #[arg(short, long, value_name = "DIR")]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct PkgDefaultsArgs {
    /// The package file. A `.uz2` file is decompressed first.
    pub path: PathBuf,

    /// The classes, as UnrealScript refers to them: `Class'MyPkg.MyActor'`,
    /// or without the class, `MyPkg.MyActor`. `*` matches any characters
    /// within a name, and `?` one character. Default: every class in the
    /// package.
    #[arg(value_name = "CLASS")]
    pub classes: Vec<String>,

    /// Every value each class has, inherited ones included, not only those
    /// that differ from its superclass's. Values that are zero (`0`, `None`,
    /// `""`, `False`) are left out either way.
    #[arg(long)]
    pub all: bool,

    /// How to print the defaults.
    #[arg(long, value_enum, default_value_t = PkgDefaultsFormat::Text)]
    pub format: PkgDefaultsFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgDefaultsFormat {
    /// A `defaultproperties` block for each class, after a comment with
    /// the class and its superclass, coloured on a terminal.
    Text,
    /// A JSON array of classes.
    Json,
}

#[derive(Debug, Args)]
pub struct PkgFlagsArgs {
    /// The package files. A `.uz2` file is decompressed, changed and
    /// compressed again.
    #[arg(required = true)]
    pub paths: Vec<PathBuf>,

    /// Flags to set, by name (in any case), e.g. `ServerSideOnly`.
    #[arg(long, value_name = "FLAG", value_delimiter = ',')]
    pub set: Vec<String>,

    /// Flags to clear, by name.
    #[arg(long, value_name = "FLAG", value_delimiter = ',')]
    pub clear: Vec<String>,

    /// Show what would change without changing any file.
    #[arg(long)]
    pub dry_run: bool,

    /// Change packages with the `Official` flag too. Changing their flags
    /// changes their MD5, so they no longer match the stock files.
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct PkgListArgs {
    /// The package file. A `.uz2` file is decompressed first.
    pub path: PathBuf,

    /// List the packages this one depends on: the top-level packages of its
    /// imports. `--dependencies=objects` also lists the objects referenced in
    /// each, by group. This is the default when no table is asked for.
    #[arg(
        long,
        value_enum,
        value_name = "LEVEL",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "packages"
    )]
    pub dependencies: Option<PkgDependencies>,

    /// List this package's groups (subpackages), with the objects in each.
    #[arg(long)]
    pub groups: bool,

    /// List the imports: the objects in other packages that this one refers
    /// to.
    #[arg(long)]
    pub imports: bool,

    /// List the exports: the objects in this package.
    #[arg(long)]
    pub exports: bool,

    /// List the dependencies, the groups, the imports and the exports.
    #[arg(long)]
    pub all: bool,

    /// Don't print the summary.
    #[arg(long)]
    pub no_summary: bool,

    /// How to sort the tables. `size` puts the largest first; the others
    /// sort in ascending order. Ties keep table order.
    #[arg(long, value_enum, default_value_t = PkgSort::Index)]
    pub sort: PkgSort,

    /// Reverse the sort order.
    #[arg(long)]
    pub reverse: bool,

    /// Show sizes in units (`1.3 MB`) and counts with thousands separators
    /// (`15,530`), in the text format.
    #[arg(long)]
    pub humanize: bool,

    /// How to print the package.
    #[arg(long, value_enum, default_value_t = PkgFormat::Text)]
    pub format: PkgFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgDependencies {
    /// The packages only.
    Packages,
    /// The packages, and the objects referenced in each.
    Objects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgSort {
    /// Table order.
    Index,
    /// Full path (or package name), ignoring case.
    Path,
    /// Class name, ignoring case. Dependencies keep table order.
    Class,
    /// Size of the export's data, or the number of objects imported from a
    /// dependency; largest first. Imports keep table order.
    Size,
    /// File offset of the export's data; exports with no data last. Imports
    /// and dependencies keep table order.
    Offset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PkgFormat {
    /// Readable text: the summary and tables.
    Text,
    /// Names only, one per line: the dependencies' names (and with
    /// `--dependencies=objects`, their objects' paths), and the groups',
    /// imports' and exports' paths, without the summary.
    Concise,
    /// A JSON object.
    Json,
}

#[derive(Debug, Args)]
pub struct BuildArgs {
    /// The mod to build (overrides `build.mod`).
    #[arg(long = "mod", value_name = "NAME")]
    pub mod_name: Option<String>,

    /// Build without a mod, even if `build.mod` is set.
    #[arg(long, conflicts_with = "mod_name")]
    pub no_mod: bool,

    /// The game directory (overrides `build.root`).
    #[arg(long, value_name = "DIR")]
    pub root: Option<PathBuf>,

    /// Rebuild every package and regenerate localization.
    #[arg(long)]
    pub clean: bool,

    /// Build even if another build in the game directory holds the build
    /// lock, rather than waiting for it to finish.
    #[arg(long)]
    pub break_lock: bool,

    /// Export localization (`.int`) files for the packages that changed.
    #[arg(long)]
    pub dumpint: bool,

    /// Export localization with UCC's DumpInt commandlet, one UCC for each
    /// package, rather than in-process (as `usagi pkg dumpint` does).
    #[arg(long)]
    pub ucc_dumpint: bool,

    /// What compiles the packages: UCC (under Wine), or usagi's own
    /// compiler, which is experimental (overrides `build.compiler`).
    /// Default: ucc.
    #[arg(long, value_enum)]
    pub compiler: Option<Compiler>,

    /// With usagi's compiler, the build of UCC whose code it writes: 3369,
    /// or 3374, OldUnreal's patch (overrides `build.target`). Default: 3369.
    #[arg(long, value_enum)]
    pub target: Option<Target>,

    /// Compile debug packages, for UDebugger.
    #[arg(long)]
    pub debug: bool,

    /// Don't rebuild the packages after one that changed.
    #[arg(long)]
    pub ignore_dependencies: bool,

    /// Don't run the commands of `build.pre-build` and `build.post-build`.
    #[arg(long)]
    pub no_hooks: bool,

    /// With `--compiler=usagi`, compile every package, rather than using a
    /// package compiled before again when nothing it was made from has
    /// changed.
    #[arg(long)]
    pub no_cache: bool,

    /// Parse the packages' sources before compiling them, and don't compile
    /// if a file doesn't parse.
    #[arg(long)]
    pub check: bool,

    /// Strict rules (overrides `strict`): with `--check`, fail files that
    /// permissive parsing would recover; with usagi's compiler, fail on an
    /// object reference that several objects match (S025).
    #[arg(long, overrides_with = "no_strict")]
    pub strict: bool,

    /// Don't apply strict rules (overrides `strict`).
    #[arg(long)]
    pub no_strict: bool,

    /// Print all of UCC's output.
    #[arg(long, short)]
    pub verbose: bool,

    /// When to show live progress bars (overrides `build.progress`).
    /// Default: auto, on a terminal.
    #[arg(long, value_enum, value_name = "WHEN")]
    pub progress: Option<ProgressChoice>,
}

#[derive(Debug, Args)]
pub struct FileArgs {
    /// Files or directories to check. Directories are searched for `.uc`
    /// files. Defaults to the current directory.
    pub paths: Vec<PathBuf>,

    /// Only check files matching these globs (replaces the configured list).
    #[arg(long, value_name = "GLOB", value_delimiter = ',')]
    pub include: Vec<String>,

    /// Skip files matching these globs (replaces the configured list).
    #[arg(long, value_name = "GLOB", value_delimiter = ',')]
    pub exclude: Vec<String>,

    /// Treat problems that permissive parsing recovers from as errors.
    #[arg(long, overrides_with = "no_strict")]
    pub strict: bool,

    /// Recover from malformed input the way UE2 does (the default).
    #[arg(long, hide = true)]
    pub no_strict: bool,
}

impl FileArgs {
    /// The `--strict`/`--no-strict` choice, if one was given.
    pub fn strict(&self) -> Option<bool> {
        match (self.strict, self.no_strict) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        }
    }
}

#[derive(Debug, Args)]
pub struct ParseArgs {
    #[command(flatten)]
    pub files: FileArgs,

    /// Print the syntax tree of each file.
    #[arg(long)]
    pub ast: bool,

    /// Print how many files had each outcome.
    #[arg(long)]
    pub statistics: bool,

    /// How to print problems.
    #[arg(long, value_enum, default_value_t = OutputFormat::Full)]
    pub format: OutputFormat,
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct LintArgs {
    #[command(subcommand)]
    pub command: Option<LintCommand>,

    #[command(flatten)]
    pub files: FileArgs,

    /// Lints to report (replaces the configured list). Each is `ALL`, a code
    /// or code prefix, a lint name or a category name.
    #[arg(long, value_name = "LINT", value_delimiter = ',')]
    pub select: Vec<String>,

    /// Lints to report in addition to the selected ones.
    #[arg(long, value_name = "LINT", value_delimiter = ',')]
    pub extend_select: Vec<String>,

    /// Lints not to report (added to the configured list).
    #[arg(long, value_name = "LINT", value_delimiter = ',')]
    pub ignore: Vec<String>,

    /// How to print problems.
    #[arg(long, value_enum, default_value_t = OutputFormat::Full)]
    pub format: OutputFormat,

    /// Print how many problems each lint found, and about the project's
    /// classes.
    #[arg(long)]
    pub statistics: bool,

    /// Don't index the project's classes, which lints that look at other
    /// classes and `--statistics` use.
    #[arg(long)]
    pub no_project: bool,

    /// Apply safe fixes to the files.
    #[arg(long)]
    pub fix: bool,

    /// Print the changes that safe fixes would make, as a diff, without
    /// changing any file.
    #[arg(long, conflicts_with = "fix")]
    pub diff: bool,

    /// With `--fix` or `--diff`, apply unsafe fixes too: those that may
    /// change what the code does, such as removing a function that nothing
    /// in the project uses.
    #[arg(long)]
    pub unsafe_fixes: bool,

    /// Suppress the reported problems by adding `// usagi: ignore[...]`
    /// comments above the lines they start on, naming lints by `name`
    /// (the default) or `code`.
    #[arg(
        long,
        value_enum,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "name",
        value_name = "STYLE",
        conflicts_with_all = ["fix", "diff"]
    )]
    pub add_ignore: Option<IgnoreStyle>,
}

#[derive(Debug, Subcommand)]
pub enum LintCommand {
    /// Explain a lint, or list every lint.
    Rule(RuleArgs),
}

#[derive(Debug, Args)]
pub struct RuleArgs {
    /// A lint code or name, e.g. `S003` or `self-assignment`.
    #[arg(required_unless_present = "all")]
    pub lint: Option<String>,

    /// List every lint.
    #[arg(long, conflicts_with = "lint")]
    pub all: bool,
}

#[derive(Debug, Args)]
pub struct FormatArgs {
    /// Files or directories to format. Directories are searched for `.uc`
    /// files. Defaults to the current directory. `-` formats standard input
    /// to standard output.
    pub paths: Vec<PathBuf>,

    /// Write nothing; list the files that would change.
    #[arg(long)]
    pub check: bool,

    /// Only format files matching these globs (replaces the configured list).
    #[arg(long, value_name = "GLOB", value_delimiter = ',')]
    pub include: Vec<String>,

    /// Skip files matching these globs (replaces the configured list).
    #[arg(long, value_name = "GLOB", value_delimiter = ',')]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IgnoreStyle {
    /// `ignore[class-name-ends-in-digit]`
    Name,
    /// `ignore[N007]`
    Code,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// Each problem with its source line.
    Full,
    /// One line per problem: `path:line:column: CODE message`.
    Concise,
    /// A JSON array of problems.
    Json,
    /// Tab-separated: code, name, path, line, message.
    Tsv,
    /// Nothing; only statistics and the exit code.
    Quiet,
}

pub use usagi_config::{Compiler, Target};

pub use usagi_config::ProgressChoice;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}
