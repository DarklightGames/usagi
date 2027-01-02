# The `usagi` command-line tool

`usagi` parses and lints Unreal Engine 2 UnrealScript, builds mods with
UCC, and inspects package files. It is built from the `usagi-cli` crate.

```sh
cargo install usagi-cli                  # or download a binary from the Releases page
usagi lint                               # lint every .uc file under the current directory
usagi format                             # format every .uc file under the current directory
usagi build                              # compile the mod's out-of-date packages
usagi pkg list System/Engine.u --all     # show a package's summary, imports and exports
usagi pkg obj Textures/UI.utx "Texture'UI.HUD.*'" --property Format,LODSet
```

## Commands

| Command | Does |
|---|---|
| [`lint`](#usagi-lint-paths) | Parse files and report lint problems; apply fixes. |
| [`parse`](#usagi-parse-paths) | Parse files and report syntax errors. |
| [`lint rule`](#usagi-lint-rule-codename--usagi-lint-rule---all) | Explain a lint, or list every lint. |
| [`graph`](#usagi-graph-paths) | Draw the class hierarchy, or how packages depend on each other. |
| [`build`](#usagi-build) | Compile a mod's out-of-date packages with UCC. |
| [`pkg list`](#usagi-pkg-list-path) | Show a package file's summary, dependencies, imports and exports. |
| [`pkg flags`](#usagi-pkg-flags-paths) | Show or change package files' flags. |
| [`pkg obj`](#usagi-pkg-obj-path-objects) | Show objects' properties, as T3D or as a table. |
| [`pkg defaults`](#usagi-pkg-defaults-path-classes) | Show classes' default properties, worked out through their superclasses. |
| [`pkg dumpint`](#usagi-pkg-dumpint-paths) | Export packages' localization (`.int` files), as UCC's DumpInt does. |
| [`pkg export`](#usagi-pkg-export-paths---output-dir) | Write objects' native data and properties to files. |
| [`pkg new`](#usagi-pkg-new-path) | Make a new, empty package. |
| [`pkg import-texture`](#usagi-pkg-import-texture-path-object-image) | Add a texture to a package from a TGA or DDS file. |
| [`pkg diff`](#usagi-pkg-diff-rev-rev----path) | Compare two versions of a package, in git revisions or files. |
| [`format`](#usagi-format-paths) | Format files in place, or check that they're formatted. |
| [`lsp`](#usagi-lsp) | Run the language server, for an editor. |

Every command that takes paths accepts files and directories. Directories are
searched for `.uc` files (in any letter case). With no paths, the current
directory is used. A file named directly is always checked, even if
`include`/`exclude` would skip it.

### `usagi lint [PATHS]...`

Parses each file permissively and reports lint problems (see
[STATIC_ANALYSIS.md](STATIC_ANALYSIS.md)). Problems that permissive parsing
recovered from are also shown, under the code `parse`.

| Flag | Meaning |
|---|---|
| `--select LINT,...` | Report these lints, replacing the configured list. |
| `--extend-select LINT,...` | Report these lints as well. |
| `--ignore LINT,...` | Don't report these lints, in addition to the configured ones. |
| `--format FORMAT` | How to print problems (see below). |
| `--statistics` | Print the number of problems and files for each lint, then a summary of the project's classes (see below). |
| `--no-project` | Don't index the project's classes, which turns off the lints that need it (see below). |
| `--fix` | Apply safe fixes to the files, then report the problems that are left. |
| `--diff` | Print the changes `--fix` would make, as a unified diff, without changing any file. On a terminal (see `--color`), removed lines are red, added lines green, hunk headers cyan and file headers bold. |
| `--unsafe-fixes` | With `--fix` or `--diff`, apply unsafe fixes too: those that may change what the code does, such as R020's removing a function nothing in the project uses. |
| `--add-ignore[=STYLE]` | Suppress the reported lint problems by writing `// usagi: ignore[...]` comments (see below), then exit with 0. `STYLE` is `name` (the default) or `code`; it must be attached with `=`. Can't be combined with `--fix` or `--diff`. |
| `--strict` | Treat recovered problems as errors, as `parse --strict` does. |
| `--include GLOB,...` / `--exclude GLOB,...` | Choose files (see below), replacing the configured lists. |

#### The project's classes

`lint --statistics` indexes the classes of every `.uc` file under the paths,
including those that `include` and `exclude` leave out of the check (they're
parsed to know their classes, and nothing is reported for them; one that
doesn't parse is left out): which class
extends which, and what each declares, so that a name can be looked up through
the hierarchy and across classes (see
[PROJECT_ANALYSIS.md](PROJECT_ANALYSIS.md)). The summary it prints follows the
per-lint counts:

```
project: 7551 classes
  classes that extend a class that isn't in the project: 0
  class DHConsole is in two packages: a bare name means DH_Engine/Classes/DHConsole.uc, not DH_Interface/Classes/DHConsole.uc
```

* The number of classes, and the classes that extend one that isn't among the
  files (listed by the name written in `extends`, with how many do). If a
  parent is missing, what isn't found in the class is unknown, not missing.
* `class X is in two packages`: classes of one name in different packages.
  A bare name means the one named, in the first source root and then the first
  by path; `Package.Class` tells them apart.
* `class X is declared twice in one package`: the one in the first source
  root (the first path given that contains it, or else the first by path) is
  used, and the other isn't indexed.
* `classes extend each other in a circle`: the classes, which are then
  treated as having no parent.

A file's package is the folder that holds its `Classes` folder
(`<Package>/Classes/<Class>.uc`); a file elsewhere has none, and stands in for
a class of any package.

The index is also built when a lint that looks at other classes is selected
(`C017 undeclared-default-property`, `C018 actor-reference-in-object`,
`C019 unassigned-object-local`, `C020 unassigned-bool-condition`,
`S018 non-exhaustive-switch`, `S019 could-be-static`,
`S020 unassigned-out-argument`, `S023 default-as-out-argument`,
`S024 implicit-narrowing`, `R019 redundant-default-property`,
`R020 unused-function`, `R021 unused-variable`,
`R022 variable-set-but-never-read`, `R023 unused-const`, `P002 could-be-const`, and
`C022 undeclared-name`, `C023 missing-argument`, `C024 too-many-arguments`,
`C025 type-mismatch`, `C026 unresolved-object-reference` and
`S025 ambiguous-object-reference`, which are selected by default, so the index
is built by default). Those lints but C022 to C026 and S025 are **opt-in**, as is
`S022 unchecked-spawn`, which needs no project: only a
selector that names one, by its code or its name, selects it, so `ALL`, `C` and
`correctness` don't. Select one with `--select C017` or `--extend-select C017`,
or `extend-select = ["C017"]` in `usagi.toml` (also in a `lint.per-path` entry).
They report a name only when every parent of the class is in the project, so
a class that extends one that isn't is never reported for what it may inherit.

The project is the `.uc` files under the paths given, so linting one folder
doesn't find the classes its files extend in another: give both
(`usagi lint --select C017 Mod Core`), or the folder that holds them.

`--no-project` skips the index (and its summary) and the lints that need it;
it takes memory for the symbol tables of every file, and time to build.

C022 checks calls only when it can read the game's compiled packages: a
call may be a cast to a class only they declare (`Viewport(Player)`). The
game is the one the configuration is for (`build.root`), with the mod it
builds by default (`build.mod`); only the packages' tables are read.

A lint selector is `ALL`, a code (`S003`), a code prefix (`S`, `S00`), a
lint name (`self-assignment`) or a category name (`suspicious`), all
case-insensitive.

A comment in the code can also suppress lints on one line
(`// usagi: ignore[S003]`) or in its file (`// usagi: ignore-file[naming]`);
see [STATIC_ANALYSIS.md](STATIC_ANALYSIS.md#suppression-comments). A
suppressed problem isn't reported or fixed, whatever the selection.

#### Fixes

Problems that `--fix` can fix are marked `[*]` in the concise format, and
have a "fixable with --fix" note in the full format. Only *safe* fixes, which
never change what the code does, are applied, unless `--unsafe-fixes` is given
too: then unsafe fixes are applied as well (the full format notes them as
"fixable with --fix --unsafe-fixes", and the concise format doesn't mark them);
see
[STATIC_ANALYSIS.md](STATIC_ANALYSIS.md#fixes) for which lints have them. Only
selected lints are fixed, so `usagi lint --fix --select R008` fixes nothing
else.

`--fix` re-lints each fixed file and fixes again, up to 10 times, so that
fixes that overlapped one another are all applied. Files are written back in
the encoding they were read in, with their line endings unchanged. A fix whose
text that encoding can't store (e.g. a character above U+00FF in a Latin-1
file) is not applied.

Fixes from lints that look at other classes (R019, R020, R023) are applied once, after
those lints have run on every class, on top of the file's own fixes. When
any is applied, `--fix` lints the files again to report what's left where it
now is.

Use `--diff` as a dry run: it prints what would change and writes nothing.

#### Adding suppressions

`--add-ignore` suppresses everything the selection reports, so pick the
lints with `--select`/`--ignore`: `usagi lint --select N007 --add-ignore`
suppresses every `class-name-ends-in-digit` problem. For each line a problem
starts on, it adds a `// usagi: ignore[class-name-ends-in-digit]` comment
(`--add-ignore=code` writes `ignore[N007]` instead) on its own line above,
with the line's indentation; if the line above is already such a comment, the
lints are added to it, unless it already lists them under either spelling.
Files keep their encoding and line endings. Problems
that aren't lints (recovered problems) and the suppression lints
(`unused-suppression`, `invalid-suppression`) are skipped. It prints the
number of lines and files changed to standard error. Run it only on files you
can edit: shipped engine code is better excluded.

### `usagi lint rule <CODE|NAME>` / `usagi lint rule --all`

Explains a lint, or lists every lint. It doesn't take `lint`'s flags or
paths. A path named `rule` has to be written another way, such as `./rule`.

### `usagi parse [PATHS]...`

Parses each file and reports syntax errors and recovered problems.

| Flag | Meaning |
|---|---|
| `--strict` | Fail files that permissive parsing would recover (see [PERMISSIVE_PARSING.md](PERMISSIVE_PARSING.md)). |
| `--ast` | Print each file's syntax tree. |
| `--statistics` | Print how many files had each outcome: `ok`, `recovered`, `strict_error`, `syntax_error`, `panic` or `io_error`. |
| `--format`, `--include`, `--exclude` | As for `lint`. |

**Operators.** `parse`, `lint` and `build`'s check group an expression by the
precedences of the operators the game's compiled `Object` declares
(`Core.Object`), as UCC does: it takes the precedence of the last overload
it finds, in the class and then each superclass, so for an operator that
`Object` declares it's `Object`'s whatever the class is (checked on every
class in UT2004: none differs). The game is the one the configuration's
directory (`build.root`, or the directory of the configuration file, or the
current directory without one) is in, found as for `pkg`; outside a game, or if
its `Object` can't be read, it's the stock table, which is UT2004's. `format` lays
expressions out by the same table, so that its chains of operators are the
parser's.

### `usagi graph [PATHS]...`

Draws the project's classes, each joined to the class it extends, or its
packages. The project is every `.uc` file under the paths (the current
directory with none), whatever `include` and `exclude` say: the graph needs the
classes the others extend (see
[The project's classes](#the-projects-classes)). A class's package is the
folder that holds its `Classes` folder. Classes of one name in different
packages are different classes: write `Package.Class` to say which.

With no `--class`, it draws every class, which is thousands in a game; give
one to see a part of it.

| Flag | Meaning |
|---|---|
| `--class CLASS,...` | Draw these classes and their ancestors and descendants, in place of every class. `CLASS` is `Name` or `Package.Class`, in any case. Can be repeated. A class that isn't in the project is an error. |
| `--ancestors` | With `--class`: only the classes they extend. |
| `--descendants` | With `--class`: only the classes that extend them. With neither flag, both. |
| `--depth N` | With `--class`: go at most `N` levels up and down. |
| `--packages` | Draw packages in place of classes: an edge from one to another for the classes of the first that extend classes of the second, with how many (the packages of the chosen classes, if there are any). Classes with no package aren't drawn. |
| `--format FORMAT` | How to draw it (see below). |

| Format | Is |
|---|---|
| `tree` (default) | Each class under the one it extends, as `Name [Package]`. A class that extends one that isn't in the project is under it, as `Name (not in the project)`; classes that extend each other in a circle are marked. With `--packages`, a line for each package: `Package -> Dependency (classes), ...`. |
| `dot` | [Graphviz](https://graphviz.org/): `usagi graph --class Pawn --format dot \| dot -Tsvg -o pawn.svg`. A box for each class, in a cluster for each package, and an arrow from a class to the one it extends; missing parents are dashed, and classes in a circle are red. |
| `mermaid` | A Mermaid `flowchart`, which GitHub draws in Markdown, in the same way. |
| `json` | `{"nodes": [...], "edges": [...]}`: each node has an `id`, a `kind` (`class`, `missing` or `package`), `name`, `package`, `path` (relative to the current directory when it's inside it) and `cycle`; each edge goes `from` the extending class (or the package that depends) `to` the other, `count` times (1 for classes). |

A graph of every class is large for `dot`: choose a class, or use `tree` and
`grep`.

### `usagi format [PATHS]...`

Formats each file in place, in the house style that
[FORMATTING.md](FORMATTING.md) describes. Files are written back in the
encoding they were read in, with their line endings (a file with any CRLF
gets CRLF throughout). A file that's already formatted isn't written.

| Flag | Meaning |
|---|---|
| `--check` | Write nothing. Print `Would reformat: <path>` for each file that would change. |
| `--include`, `--exclude` | As for `lint`. |

`-` as the only path formats standard input and prints the result, for
editors that format on save.

A file that can't be formatted is reported on standard error as
`path:line:column: message`, and left as it is. That's a file that doesn't
parse, or one with a comment where the formatter can't place it (see
[FORMATTING.md](FORMATTING.md#comments)). Finally, a summary goes to standard
error: `2 files reformatted, 40 left unchanged`, or with `--check`, `2 files
would be reformatted, 40 already formatted`, followed by `, 1 couldn't be
formatted` if any couldn't.

### `usagi build`

Compiles out-of-date packages with UCC (`Editor.MakeCommandlet`). On
systems other than Windows, UCC is run with Wine.

The game directory (`root`) contains `System/UCC.exe`. The packages to build
are the `EditPackages` of the INI file that UCC reads, in order, and each
package's sources are in `<root>/<Package>/Classes`. A build is one of two
kinds:

- **A mod** (`--mod NAME` or `build.mod`): the mod is the folder
  `<root>/<Mod>`. The INI is the mod's `System/<Mod>.ini`, which is made
  from the game's and the mod's `System/Default.ini` if it doesn't exist
  yet: by UCC, or with `--compiler=usagi`, by usagi in the same way (step
  5). Packages compiled
  already in `<root>/System` are the game's, and are skipped. The compiled
  packages and localization files are moved to `<root>/<Mod>/System`.
- **The game itself** (no mod, or `--no-mod`): the INI is `build.ini` in
  `<root>/System`, e.g. `RedOrchestra.ini`, and it's passed to UCC with
  `-ini=`. Without `build.ini`, it's the only INI in `System` with
  `EditPackages` (apart from `Default.ini`, `DefUser.ini` and `User.ini`);
  if there are several, it's an error. Compiled packages stay in
  `<root>/System`.

A build does the following:

1. Takes the build lock (see [The build lock](#the-build-lock)), waiting
   for any other build in the game directory to finish.
2. Runs the `build.pre-build` hooks (see [Hooks](#hooks)), before anything
   is written or compiled.
3. Writes the version class, if `build.version-class` is set. It isn't
   rewritten if it's unchanged.
4. With a mod, removes the mod's packages from `<root>/System`, even if
   they match `build.locked`. UCC loads them from the mod's `System` folder,
   so a copy left in `<root>/System` by an interrupted build would be loaded
   first.
5. With a mod, if `Default.ini` changed since the last build (or there was
   no build yet), or `--clean` is given, rebuilds every package and exports
   localization. In `<root>/<Mod>/System/<Mod>.ini`, the arrays that
   `Default.ini` changes with `+Key=`/`-Key=` (`EditPackages`,
   `ServerPackages`, `Paths`, ...) are recomputed from the game's
   `System/Default.ini`. Every other setting in the file is kept. If the game
   has no `System/Default.ini`, `<Mod>.ini` is removed, and UCC makes a new
   one (with `--compiler=usagi`, it's left as it is).

   With `--compiler=usagi`, if `<Mod>.ini` or `<Mod>User.ini` is missing,
   makes it as UCC does when it starts: from the game's own INI
   (`System/<Product>.ini`, by the `Product` of `Default.ini`, e.g.
   `RedOrchestra.ini`) or else its `Default.ini`, changed by the mod's
   `Default.ini`; and from the game's `User.ini` or else its `DefUser.ini`,
   changed by the mod's `DefUser.ini`. Without the game's `Default.ini`,
   a missing `<Mod>.ini` is an error.

   Without a mod, `--clean` rebuilds every package and exports
   localization.

   Otherwise, if the compiler (`--compiler`) or its target (`--target`)
   isn't the one that made the packages last, rebuilds every package, except
   a locked one, which is taken as it is. It says which changed: `The
   target changed from 3369 to 3374: rebuilding everything`. A record from
   before usagi kept them is taken to be UCC's, for 3369.
6. Finds the out-of-date packages, in `EditPackages` order. A package is out
   of date when its sources changed since it was last built (a `.uc` file was
   added, removed, renamed or edited), it hasn't been built by usagi yet, or
   its compiled package is missing.
   Every package after an out-of-date package is rebuilt too, since it may
   depend on it, unless `--ignore-dependencies` is given. A package without
   sources is never rebuilt; if it isn't compiled either, that's an error.
7. Checks the locked packages (see below).
8. With `--check`, parses the sources of the packages it will compile, and
   stops if a file doesn't parse. `strict` applies. Without it, the
   compiler reports what doesn't parse.
9. Removes the out-of-date packages and runs UCC. UCC's progress messages
   are hidden unless `--verbose` is given; on a terminal, they drive the
   progress bars (see [Output](#output)).

   Once the packages are compiled, their mutators, game types, weapons,
   vehicles, crosshairs and announcers are recorded in `.ucl` files, which
   the game lists them from. UCC does it itself (`ucc make`), and with
   `--compiler=usagi`, usagi does the same: a package's records are in
   `<Package>.ucl`, in the first folder of the INI's `CacheRecordPath` (the
   mod's `System`, if the mod's `Default.ini` puts it first) or whichever of
   its folders has the file already. A class's record replaces the one it had, and
   the others in the file are kept, even those of classes that are gone. A
   package that starts the path of a class the engine lists as the game's
   own (`DefaultContent` of `Engine.CacheManager`), such as `XGame`, is
   recorded in `CacheRecords.ucl` instead. A package with nothing to record
   gets no file, and one that can't be recorded is a warning. Packages that
   are up to date aren't recorded again; `--clean` records them all.
10. With `--dumpint`, exports the localization (`.int` files) of the
    packages whose sources changed and compiled, once UCC is done, as
    [`pkg dumpint`](#usagi-pkg-dumpint-paths) does: in-process, `--jobs` at
    once, without running UCC. An `.int` left in `System/` for one of them
    (by an interrupted build) is removed before UCC starts. The packages they
    extend are found by the `Paths` of the INI UCC reads (the mod's
    `<Mod>.ini`, or the game's), or if it has none, of the game's
    `Default.ini` and the mod's. A package with no localizable strings gets
    no `.int` file, which isn't an error; one whose localization can't be
    worked out is a failed export, shown after the compile. With
    `--verbose`, each package's outcome is shown (`MyPkg: exported 42
    properties`). With a mod, the `.int` files are moved to
    `<root>/<Mod>/System`.

    With `--ucc-dumpint`, UCC's DumpInt commandlet exports them instead,
    one UCC for each package, each as soon as UCC has compiled it (when UCC
    logs the heading of the next package, or exits), while UCC compiles the
    rest. One fewer export than `--jobs` runs at once while UCC is running,
    leaving it a job, and up to `--jobs` once it's done; with `--jobs 1`,
    they wait for UCC. Each export writes its own log
    (`-LOG=usagi-dumpint-<Package>.log` in `System/`, removed afterwards), so
    that `System/UCC.log` stays the build's. Their output is shown only for
    the ones that fail, or with `--verbose`, after the compile. An export
    succeeds when UCC reports no errors, except those for the words of its
    own command line: DumpInt treats each as a package to export, so it
    always reports `No packages found matching Editor.DumpIntCommandlet!`,
    and the same for `-ini=...` (without a mod) and `-LOG=...`; it skips only
    `-mod=`. Those errors are ignored and not shown. `System/UCC.log` is
    restored to the log of the build in any case, for editors that read
    errors from it.

    The two write the same files, except that within a build, UCC's DumpInt
    sometimes writes every string of a package in doubled quotes
    (`Title=""Options""`, which the game reads as `"Options"`, quotes
    included); see [DEFAULTS.md](DEFAULTS.md#in-a-build).
11. With a mod, moves the compiled packages to `<root>/<Mod>/System`, once
    every export is done.
12. Records each compiled package's sources in `.usagi-build.toml`, in the
    mod folder or the game directory, with the compiler and its target. A
    package that failed to compile isn't recorded, so it's rebuilt next
    time.
13. Runs the `build.post-build` hooks, still holding the lock.

#### Hooks

`build.pre-build` and `build.post-build` are lists of commands to run before
and after a build: to generate sources, or to package the result. An entry is
one of:

```toml
[build]
pre-build = [
  "python tools/gen_ids.py",                  # a string: run by the platform's shell
  ["python", "tools/gen_more.py", "--all"],   # an array: run directly, with no shell
  { run = "./deploy.sh", windows = "deploy.cmd", cwd = "tools", env = { MODE = "release" } },
]
post-build = ["echo built"]
post-build-on-failure = false   # run post-build even if a package failed to compile
```

- A string is run with `sh -c` on Unix and `cmd /D /S /C` on Windows, so its
  syntax is the shell's. An array is a program and its arguments, with no
  shell and no quoting: prefer it for anything that has to behave the same
  everywhere.
- A table runs `run` (a string or an array), or on a system with its own key
  (`windows`, `linux` or `macos`) that command instead. `unix` covers both
  `linux` and `macos`; a system's own key wins over it. A table with no
  command for the system running is skipped. `cwd` is relative to the
  directory hooks run in by default (see below), and `env` adds environment
  variables.
- A hook runs in the configuration file's directory (with a mod, the game
  directory), and in no case under Wine. Its standard input is closed; its
  output is shown as it comes. `--verbose` shows each command before it runs.
- Hooks run in order, stopping at the first that fails. `pre-build` runs
  whenever a build starts, even if nothing is out of date. `post-build` runs
  after the build's output, with the build lock still held, only if every
  package compiled or was up to date, unless `post-build-on-failure` is set.
  A hook that exits with a failure status fails the build (exit code 1); one
  that can't be started is a setup problem (exit code 2). With a mod, both
  files' hooks run, the game directory's first. `--no-hooks` skips all of them.
- Hooks get these environment variables: `USAGI_STAGE` (`pre-build` or
  `post-build`), `USAGI_ROOT`, `USAGI_SYSTEM_DIR`, `USAGI_MOD` and
  `USAGI_MOD_DIR` (empty without a mod), `USAGI_COMPILER`, `USAGI_TARGET` and
  `USAGI_VERSION` (empty if not set). `post-build` also gets `USAGI_STATUS`
  (`success` or `failure`) and `USAGI_COMPILED` and `USAGI_FAILED`, the names of
  the packages compiled and not compiled, separated by commas.

A configuration file's hooks are code that `usagi build` runs. Only
`usagi build` does so: the language server and every other command read the
same files and never run them.

#### Ambiguous object references

With `--compiler=usagi`, before compiling a package, a build checks each
object its sources refer to by path (`SoundGroup'Vehicle_Weapons.75mm_L_fire01'`,
in code or in `defaultproperties`), as lint S025 (`ambiguous-object-reference`)
does: when more than one object in the packages loaded matches it (the
object in several groups, as UCC finds an object by its name anywhere inside
the path's package), UCC takes whichever it loaded last, and which that is can
change from one build to another. Each is a warning,
`<file>:<line>: warning: ... matches 2 objects (...)`, or, with strict rules
(`--strict`, or `strict = true`), an error that stops the build. References to
the package being compiled aren't checked.

In the same way, a number whose exponent UCC doesn't read (lint S026,
`misread-exponent`: `1.401298E-45f` is `1.401298 - 45`) is compiled as UCC
compiles it, with a warning, or with strict rules, an error.

UCC's builds aren't checked; run
`usagi lint`, which reports S025 and S026 by default, for them.

#### Reusing compiled packages

With `--compiler=usagi`, a build keeps each package it compiles in
`.usagi-cache`, next to `.usagi-build.toml` (in the mod folder or the game
directory), with a `.gitignore` that leaves the folder out of Git. A package
that's out of date is used again, rather than compiled, when nothing it was
made from has changed: its sources, the `.ini` files, the compiler and its target, and what
it could see of the packages it was compiled against. What it can see of an
earlier package of the build is its declarations and defaults, not the code
of its functions and states: so after changing only a function's body, the
packages after it are used again, with the checksums of their dependencies
worked out again, and each is byte-for-byte what compiling it would make
(see [COMPILER.md](COMPILER.md#reusing-packages)). The last 8 versions of
each package are kept, so undoing a change uses the packages from before it
again. `--clean` empties the folder, and `--no-cache` neither reads nor
writes it.

#### The build lock

Only one build at a time runs in a game directory, whichever mod each is
for: they share `<root>/System`, where UCC compiles every package. A build
takes an OS lock (`flock`, or `LockFileEx` on Windows) on
`<root>/.usagi-build.lock` before it changes anything, and holds it until it
exits. If another build holds it, the build prints which one to standard
error and waits for it to finish:

```text
waiting for another build in /games/RO to finish (pid 1234, mod MyMod, started 2m ago)...
```

(On Windows, the lock keeps the waiting build from reading which build
holds it, so it says only `waiting for another build in ... to finish...`.)

The system releases the lock when the build's process ends, however it ends
(even if it's killed or crashes), so a lock file left behind holds nothing,
and the next build takes it. The file is never removed; while the lock is
held, it says which build holds it (`pid=`, `started=` in seconds since the
Unix epoch, and `mod=`), and it's emptied when the build finishes.

A build that holds the lock is still running, and may be stuck (UCC waiting
on a dialog under Wine, say): ending that process releases the lock. With
`--break-lock`, a build doesn't wait: if the lock is held, it prints a
warning and builds without it, and the two builds may overwrite each other's
files. It also builds without the lock if the file system can't lock files,
which is otherwise an error.

#### Locked packages

`build.locked` lists packages that are never deleted or rebuilt, as globs
that match package names in any letter case (`*` matches any characters,
`?` one), e.g. the game's own:

```toml
[build]
locked = ["Core", "Engine", "RO*", "X*"]
```

The first build takes a locked package as it is and records its sources.
After that, the build stops before changing anything (exit code 2) if a
locked package:

- has sources that changed since they were recorded;
- comes after a package that's being rebuilt, and so may depend on it
  (`--ignore-dependencies` leaves it as it is);
- isn't compiled, so UCC would compile it;
- would be rebuilt by `--clean` (so `--clean` can't be used without a mod
  while anything is locked).

In a mod build, locks don't apply to the mod's own packages (the
`+EditPackages` of its `Default.ini`), which are built in its `System` folder,
so `locked = ["*"]` protects everything in `<root>/System` without stopping
the mod from building. A mod's own package left in `<root>/System` is always
removed (step 4), even if it matches `locked`. Nothing is locked by default.

#### Fonts

With `--compiler usagi`, `#exec NEW TrueTypeFontFactory` draws its font
from a TrueType or OpenType file (`.ttf`, `.otf`, `.ttc`, `.otc`). It
looks in `build.fonts` first, files or folders (searched through) relative
to the game directory, then in the system's font folders (on Windows
`%WINDIR%\Fonts` and the user's; on macOS `/Library/Fonts`,
`/System/Library/Fonts` and `~/Library/Fonts`; elsewhere
`/usr/share/fonts`, `/usr/local/share/fonts`, `$XDG_DATA_HOME/fonts` and
`~/.fonts`). Naming the files a mod draws with keeps its build the same on
every machine, whatever fonts each has installed:

```toml
[build]
fonts = ["Fonts"]   # <root>/Fonts, e.g. Bahnschrift.ttf
```

A font that isn't found in any of them fails the build, naming the font
and the folders looked in. The fonts are drawn by usagi, the same on every
system, so their pages aren't bit for bit what UCC draws with Windows'
GDI (see `docs/COMPILER.md`).

| Flag | Meaning |
|---|---|
| `--mod NAME` | The mod to build. Overrides `build.mod`. |
| `--no-mod` | Build the game itself, even if `build.mod` is set. |
| `--root DIR` | The game directory. Overrides `build.root`. |
| `--clean` | Rebuild every package and export localization. |
| `--break-lock` | Build even if another build holds the build lock, rather than waiting for it. |
| `--dumpint` | Export localization for the packages that changed. |
| `--compiler <ucc\|usagi>` | What compiles the packages: `ucc` (UCC under Wine) or `usagi`, usagi's own compiler (default: `build.compiler`, or `ucc`). `usagi` is experimental: no Wine, but not every UnrealScript feature works yet. `#exec AUDIO IMPORT` makes its sound, `#exec TEXTURE IMPORT` its texture (from a PCX, BMP or TGA file, with a palette for an 8-bit one), and `#exec OBJ LOAD FILE=... PACKAGE=<the package>` puts the file's objects in the package; a package with an `#exec` that imports anything else (see [COMPILER.md](COMPILER.md#7-exec-commands)) fails to compile; any other `OBJ LOAD FILE=`, and commands UCC itself runs nothing for (or warns about and skips, as a `TEXTURE IMPORT` with no `FILE=`), are ignored with a warning. The packages it writes aren't byte-for-byte UCC's (the order of their name, import and export tables can differ), though their contents are the same. It reports the same progress messages as UCC (`Parsing`, `Compiling`, `Importing Defaults for`), so the output and progress bars are the same. |
| `--target <3369\|3374>` | With `--compiler=usagi`, the build of UCC whose code it writes (default: `build.target`, or `3369`). `3374` is OldUnreal's UT2004 patch, for mods built and played on it: its UCC compiles `foreach` through an object (`foreach A.B.AllActors(...)`) so that a `None` object on the way skips the whole loop (see [COMPILER.md](COMPILER.md#6-matching-ucc)). Changing it rebuilds every package, as changing `--compiler` does. |
| `--ucc-dumpint` | Export localization with UCC's DumpInt commandlet, one UCC for each package, rather than in-process. |
| `--debug` | Compile debug packages, for UDebugger. |
| `--ignore-dependencies` | Don't rebuild the packages after one that changed. |
| `--no-hooks` | Don't run the commands of `build.pre-build` and `build.post-build` (see [Hooks](#hooks)). |
| `--no-cache` | With `--compiler=usagi`, compile every out-of-date package, rather than using one compiled before again (see [Reusing compiled packages](#reusing-compiled-packages)). |
| `--check` | Parse the sources before compiling, and stop if a file doesn't parse. |
| `--strict` / `--no-strict` | Apply strict rules, or don't (overrides `strict`): with `--check`, a file that permissive parsing would recover from doesn't parse; with `--compiler=usagi`, an object reference that several objects match, or a number whose exponent UCC doesn't read (S026), is an error (see [Ambiguous object references](#ambiguous-object-references)). |
| `-v`, `--verbose` | Show all of UCC's output. |
| `--progress WHEN` | When to show live progress bars: `auto` (the default: when standard output is a terminal), `always` or `never`. Overrides `build.progress`. |

#### Output

When standard output isn't a terminal (a pipe, an editor or CI), or with
`--progress never`, the build prints plain lines: `Build started for ... (usagi VERSION)`,
each package to compile and why, UCC's output apart from its progress
messages, and at the end `Build: N succeeded, N failed, 0 skipped, N
up-to-date`.

In either view, and with `--verbose`, UCC's errors and warnings are
rewritten as `path:line: error: message` (or `warning:`), which terminals
and editors can link to:

```
MyMod/Classes/Foo.uc:12: error: Bad or missing expression in 'If'
MyMod/Classes/Foo.uc:87: error: defaultproperties: Unknown property in defaults: Bar=1
```

- The path is the source file on this machine, relative to the current
  directory if it's under it. Under Wine, UCC prints Windows paths
  (`Z:\home\...\Foo.uc`). The file is found among the sources of the
  packages being built, or else through Wine's drives
  (`$WINEPREFIX/dosdevices`, by default `~/.wine/dosdevices`). A path that
  can't be found is shown as UCC printed it.
- UCC reports every `defaultproperties` problem on line 1, with
  ` : defaultproperties` after the line and the class's path at the start of
  the message (`MyMod.Foo: `). The rewritten line has `defaultproperties: `
  at the start of the message instead, and the line it quotes: the whole
  line (`Unknown property in defaults: Bar=1`) or the value
  (`FloatProperty::ImportText failed in: abc`, or one in quotes, as in
  `unresolved reference to '...'`); for `redundant data`, the second line
  that sets the value; for `Unknown member X`, the struct value that sets
  `X`. For a message that quotes none of these, it's the line of the `defaultproperties` keyword.
- Some builds of UCC, such as Red Orchestra's, print `defaultproperties`
  problems with no file, line or severity
  (`MyMod.Foo: Unknown property in defaults: Bar=1`). These are recognised
  by the importer's wording while UCC is importing a class's defaults (after
  `Importing Defaults for Foo`), and shown the same way, in the class's file.
  Most are errors; `Missing '='`, `Missing ')'` and `Bad quoted string` are
  warnings.
- UCC's `Error` is an error; its `Warning`, `ExecWarning` and
  `ScriptWarning` are warnings.
- The warning `Class names shouldn't end in a digit` is never shown, even
  with `--verbose`: it has no effect, and a project often can't rename the
  classes. It stays in `UCC.log`, and `usagi lint` reports it as N007
  (`class-name-ends-in-digit`).

With `--compiler=usagi`, usagi's compiler gives its errors and warnings in
the same form, with the path relative to the current directory if it's under
it: an error in a function's code is at the statement that failed, and one in
a declaration at its line. One that isn't about a line of a file (a package
that can't be written, say) is `path: error: message`, at the package's
`Classes` folder.

`System/UCC.log` keeps UCC's own output.

On a terminal, or with `--progress always`, it shows live progress instead:

```
 usagi build v0.8.2 mod: MyMod  (3 of 7 packages out of date)
 ✓ Checked sources  142 files      0.4s
 ✓ MyModCore        38 classes     2.1s  ⚠ 1 warning
 ⠹ MyModWeapons     compiling
   ━━━━━━━━━━━━━━━━━━━━╸━━━━━━━━━━━  21/34  AssaultRifleFire
 · MyModUI          waiting   12 classes

   Overall ━━━━━━━━━━━━━━━━━━━━╸━━━━━━━━━━━  59%  4s
```

- Checking the sources has a bar of the files parsed.
- Each package being compiled has a row, with its stage (`analyzing`,
  `parsing`, `compiling`, `importing defaults`), a bar of the classes that
  stage has done, and the class it's on. They are read from UCC's output:
  the heading it logs for each of the `EditPackages`, and its `Parsing`,
  `Compiling` and `Importing Defaults for` messages.
- The next few packages are listed as waiting, and a bar shows the whole
  build's progress through parsing and compiling.
- Exporting localization has a bar of the packages exported, once UCC is
  done; with `--ucc-dumpint`, below the waiting list from when UCC starts,
  since exports run while it compiles.
- A finished step stays as a line: `✓` with its time and any warnings, or
  `✗` with its errors. A package that UCC didn't get to is `not compiled`.
- UCC's errors and warnings are collected and printed at the end, under the
  package they belong to, with the output of exports that failed and, if
  UCC failed, its other output. With `--verbose`, all of UCC's output is
  also shown as it comes.
- It ends with `Build succeeded` or `Build failed`, the number of packages
  compiled, failed and up to date, and how long the build took.

The glyphs and bars are Unicode when the locale is UTF-8 (`LC_ALL`,
`LC_CTYPE` or `LANG`), or on Windows in Windows Terminal or VS Code, and
ASCII otherwise. Colours follow `--color`.

### `usagi lsp`

Runs the language server, which an editor starts to get usagi's diagnostics,
fixes and formatting as you type (see
[LANGUAGE_SERVER.md](LANGUAGE_SERVER.md)). It speaks the Language Server
Protocol on standard input and output until the editor shuts it down. The
extension in `editors/vscode` starts it for VS Code.

- **Configuration.** It finds the configuration for each file from the file's
  folder, as `usagi lint` finds it from the current directory, and reloads it
  when the editor reports that a `usagi.toml` changed. A file that isn't saved
  takes the first workspace folder's configuration. A configuration that
  can't be read is shown as an error, and the defaults stand in for it.
- **Diagnostics.** It reports a file's syntax error, or its recovered
  problems and the problems of the lints selected for it. The lints are only
  those that look at one file: the ones that need the project aren't run yet.
- **Fixes and formatting.** Each problem with a fix offers it as a quick fix.
  `source.fixAll.usagi` applies every safe fix in the file. Formatting a
  document formats it as `usagi format` would.
- **Completion of objects' paths.** In an object reference
  (`Texture'Pkg.Group.Name'`), it offers the packages on the game's paths,
  then the groups under the path typed so far and every object below it, of
  the reference's class or a class that extends it. An object in a group
  inserts just its name, which UCC finds in any group, unless another
  object below the path has the same name. The game is found from the
  file's folder, as `usagi build` finds it: for a file outside a mod's
  folder, with the mod the configuration builds by default (`[build] mod`).
  Its packages are read again when
  they change.
- **Hover and go to definition** for names declared in the file, inherited,
  or members of other classes, and for classes' names, from the project's
  source (each package's `Classes` folder, the mod's first). Only the
  classes a lookup needs are read. Hover shows the declaration's line and
  the comments above it. **References** are found within the file only.
- **Highlighting.** It gives each file's tokens (`semanticTokens/full`),
  with names coloured by what they are (declared in the file, or looked up
  in its parents and the classes it uses), and types' names (`class Foo`,
  `var Actor A`, `extends Pawn`, `class<Weapon>`) coloured as types.

`--stdio` is accepted and changes nothing, since language clients pass it.
`--config` and `--no-config` don't apply. It exits with 0 after a shutdown,
and with 2 if the connection fails.

### `usagi pkg list <PATH>`

Prints the summary (header) of a package file (`.u`, `.utx`, `.usx`, `.ukx`,
`.uax`, `.ut2`, ...): its version, package flags, GUID, the size and
position of its name, import and export tables, and its generations. Then
it lists the packages this one depends on. With `--imports` and `--exports`,
it lists instead the objects the package refers to in other packages, and
the objects in it. A file whose extension is `.uz2`
(in any case) is decompressed first, as the engine does. The format is
described in [PACKAGE_FORMAT.md](PACKAGE_FORMAT.md).

`PATH` is a path to the file; looking packages up by name isn't supported
yet. The command doesn't read the configuration file.

| Flag | Meaning |
|---|---|
| `--dependencies[=packages\|objects]` | List the packages this one depends on; with `=objects`, also the objects referenced in each, by group. This is the default when none of these five flags is given. |
| `--groups` | List this package's groups (subpackages). |
| `--imports` | List the imports. |
| `--exports` | List the exports. |
| `--all` | List the dependencies (packages only, unless `--dependencies=objects` is given too), the groups, the imports and the exports. |
| `--no-summary` | Leave out the summary. |
| `--sort index\|path\|class\|size\|offset` | How to sort the tables. Default: `index` (table order). |
| `--reverse` | Reverse the sort order. |
| `--humanize` | Show sizes in units (`2.6 MB`) and counts with thousands separators (`15,530`). Text format only. |
| `--format text\|concise\|json` | How to print the package. Default: `text`. |

`text` prints the file's path, then the summary, one field per line:

```text
System/Engine.u
  Tag          0x9E2A83C1
  Version      128 (licensee 29)
  Flags        0x00000020 (Official)
  GUID         17158B3B4FF9A24F520996A03FACE2BE
  Names        8773 at 0x2A0
  Imports      103 at 0x259C18
  Exports      15530 at 0x259FB2
  Size         2722417 bytes
  Generations  77
     1   9629 exports  6132 names
     2   9668 exports  6158 names
     ...
```

`Tag` adds `(Red Orchestra, Killing Floor)` for packages with Tripwire's
tag, `0x9E2A83C2`. Table positions are file offsets. Offsets are always
hexadecimal in the text format (and decimal numbers in the JSON). `Flags` names each flag that is set, and any bits that aren't a
known flag as `unknown`. A `.uz2` adds its compressed size to `Size`:
`13400320 bytes (4625215 compressed)`. A package older than version 68 has a
heritage table instead of a GUID and generations; it adds a `Heritage` line
(`2 GUIDs at 0x2C`), its GUID is the last one in that table, and it has
one generation, made from its counts, as the engine does.

Then the tables, with a header row and one line per package or object. The
tables are listed in this order, whatever the order of the flags:
dependencies, groups, imports, exports. For example:

```text
Dependencies (2)
  Package  Imports  Classes
  Core           1  Class (1)
  Engine         3  Class (2), Texture (1)

Imports (7)
   #  Class           Path
  -1  Core.Package    Core
  -2  Core.Package    Engine
  -3  Core.Class      Engine.Texture
  -4  Core.Class      Core.Package
  -5  Core.Class      Engine.Actor
  -6  Core.Package    Engine.Group
  -7  Engine.Texture  Engine.Group.Rock

Exports (4)
  #  Class    Path                 Size  Offset  Super         Flags
  1  Class    MyPkg.MyClass          40    0xCA  Engine.Actor  Public,LoadForClient,LoadForServer,LoadForEdit,Standalone,Native
  2  Package  MyPkg.MyGroup           1    0xF2                Public,LoadForClient,LoadForServer,LoadForEdit
  3  Texture  MyPkg.MyGroup.MyTex     5    0xF3                Public,LoadForClient,LoadForServer,LoadForEdit
  4  Class    MyPkg.None              0
```

A dependency is a top-level package that the package imports from: a file
the engine loads with it. `Imports` is the number of objects imported from
it, in it or in its groups, and `Classes` their classes, with how many of
each, the most common first. Groups are left out: they're part of the
package, not separate files. A package that imports nothing has an empty
`Dependencies (0)` table.

With `--dependencies=objects`, each package is followed by the objects
referenced in it, as a tree under their groups. Each object is a row of the
table, with its class in the `Classes` column. Groups and objects are sorted
by name, ignoring case:

```text
Dependencies (2)
  Package     Imports  Classes
  Core              1  Class (1)
  └─ Package           Class
  Engine            3  Class (2), Texture (1)
  ├─ Actor             Class
  ├─ Group
  │  └─ Rock           Texture
  └─ Texture           Class
```

`--groups` lists this package's groups: its exports of class `Core.Package`,
with the number of objects directly in each (not counting those in its
subgroups, or the subgroups themselves) and their classes:

```text
Groups (1)
  Group          Objects  Classes
  MyPkg.MyGroup        1  Texture (1)
```

`#` is the object's number as a reference to it is stored in the file:
imports are numbered -1, -2, -3, ... and exports 1, 2, 3, ...

- An import shows its class (`ClassPackage.ClassName`) and its full path.
- An export shows its class, and its full path, which starts with the
  package's name (taken from the file name, as the engine does). Then the
  size and file offset of its data, the struct it extends (`Super`, for
  classes, structs, states and functions), and its object flags. An export
  with no data has a size of 0 and no offset; these are placeholders left by
  `ucc conform`. A column with nothing in it, such as `Super` in a texture
  package, is left out.

The class, super and outer references, as stored, are only in the JSON.

`--sort` orders the tables, and the JSON's arrays:

| Sort | Order |
|---|---|
| `index` | Table order (the default). |
| `path` | Full path (a dependency's name), ignoring case. |
| `class` | Class name, ignoring case. Dependencies and groups keep table order. |
| `size` | Size of the export's data, or the number of objects in a dependency or group; largest first. Imports keep table order. |
| `offset` | File offset of the export's data, with exports that have no data last. Imports, dependencies and groups keep table order. |

Ties keep table order. `--reverse` reverses any of these, e.g. `--sort size
--reverse` puts the smallest first. To find the largest objects in a package:
`usagi pkg list Foo.utx --exports --no-summary --sort size | head`.

With `--humanize`, sizes are in binary units with one decimal (`40 B`,
`1.3 KB`, `2.6 MB`; 1 KB is 1024 bytes) and counts have thousands separators
(`15,530`), in the summary, the table headings and the tables:

```text
  Exports      15,530 at 0x259FB2
  Size         2.6 MB
...
Exports (15,530)
     #  Class       Path                                  Size    Offset  ...
  8721  TextBuffer  Engine.PlayerController.ScriptText  201.6 KB   0xEE462  ...
```

The text is coloured on a terminal (see `--color`). Lines can be long: the
path column is as wide as the longest path.

`concise` prints names only, one per line, without the summary, headings or
colour: the dependencies' names (each followed, with `=objects`, by its
objects' full paths), then the groups', imports' and exports' full paths, for
the tables asked for. For example, `usagi pkg list Foo.u --format
concise` lists the packages `Foo.u` depends on.

`json` prints an object:

```json
{
  "path": "MyPkg.u",
  "size": 351,
  "compressed_size": null,
  "version": 128,
  "licensee_version": 29,
  "summary": {
    "tag": 2653586369,
    "file_version": 1900672,
    "package_flags": { "bits": 33, "names": ["AllowDownload", "Official"], "unknown": 0 },
    "name_count": 12,
    "name_offset": 64,
    "export_count": 4,
    "export_offset": 297,
    "import_count": 7,
    "import_offset": 248,
    "guid": "0123456789ABCDEFDEADBEEF0000002A",
    "generations": [{ "export_count": 4, "name_count": 10 }],
    "heritage": null
  },
  "dependencies": [
    {
      "name": "Engine",
      "index": -2,
      "import_count": 3,
      "classes": [{ "name": "Class", "count": 2 }, { "name": "Texture", "count": 1 }]
    },
    ...
  ],
  "imports": [
    {
      "index": -3,
      "class_package": "Core",
      "class_name": "Class",
      "outer_index": -2,
      "object_name": "Texture",
      "path": "Engine.Texture"
    },
    ...
  ],
  "exports": [
    {
      "index": 1,
      "class_index": 0,
      "class_name": "Class",
      "super_index": -5,
      "super_path": "Engine.Actor",
      "outer_index": 0,
      "object_name": "MyClass",
      "path": "MyPkg.MyClass",
      "flags": { "bits": 68091908, "names": ["Public", "LoadForClient", "LoadForServer", "LoadForEdit", "Standalone", "Native"], "unknown": 0 },
      "serial_size": 40,
      "serial_offset": 202
    },
    ...
  ]
}
```

- `size`, `compressed_size`, `version`, `licensee_version` and `summary` are
  left out with `--no-summary`; `dependencies`, `imports` and `exports` are
  only there for the tables asked for.
- A dependency's `index` is its top-level import's. With
  `--dependencies=objects`, each dependency also has `objects`: an array of
  `{index, path, class_package, class_name}`, sorted by path.
- `groups` is an array of `{index, path, object_count, classes}`.
- `compressed_size` is the size of the `.uz2` file, or `null`.
- `tag` is `2653586369` (`0x9E2A83C1`), or `2653586370` (`0x9E2A83C2`) in Red
  Orchestra and Killing Floor.
- `file_version` is the version as stored: `version` in the low 16 bits and
  `licensee_version` in the high 16.
- `heritage` is `{ "count", "offset" }` before version 68, otherwise `null`.
- The `*_index` fields are object references as stored: 0 for none (for
  `class_index`, the export is a class; for `outer_index`, the object is
  directly in its package), `n` for export `n`, and `-n` for import `-n`.
  `super_path` is `null` when there's no super, and `serial_offset` when
  there's no data.

It fails (exit code 2) if the file can't be read, isn't a package (doesn't
start with the tag `0x9E2A83C1` or `0x9E2A83C2`), or ends early, or if it
has something the engine would fail on: a negative count in the summary, a
name or object reference that's out of range, an import inside an export,
objects inside each other in a loop, or export data that isn't in the file.

### `usagi pkg flags <PATHS>...`

Shows package files' flags, or with `--set` and `--clear`, changes them:

```sh
usagi pkg flags MyMod.u                                   # show
usagi pkg flags MyMod.u --clear ServerSideOnly            # change
usagi pkg flags MyMod.u --set ClientOptional,ServerSideOnly --clear AllowDownload
usagi pkg flags System/*.u --set ServerSideOnly --dry-run
```

| Flag | Meaning |
|---|---|
| `--set FLAG,...` | Flags to set. Can be given more than once. |
| `--clear FLAG,...` | Flags to clear. Can be given more than once. |
| `--dry-run` | Show what would change without changing any file. |
| `--force` | Change packages with the `Official` flag too. |

Flags are named as in [PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#package-flags),
without the `PKG_` prefix, in any case: `AllowDownload`, `ClientOptional`,
`ServerSideOnly`, `BrokenLinks`, `Unsecure`, `Official`,
`ExtraDownloadFile` and `Need`. A flag can't be both set and cleared.

Each file gets one line: its flags, or the change.

```text
MyMod.u: 0x00000005 (AllowDownload, ServerSideOnly) -> 0x00000001 (AllowDownload)
Other.u: 0x00000001 (AllowDownload) (unchanged)
```

Only the 4 bytes of the flags change. A `.uz2` file is decompressed,
changed and compressed again (with the same blocks as `ucc compress`).

A package with the `Official` flag isn't changed without `--force`.
Changing a package's flags changes its MD5 (the engine's "QuickMD5" covers
the summary), so an official package would no longer match the stock file,
and servers that check packages' MD5s would reject it.

Each file is changed, or fails, on its own. If any fails (it can't be read,
isn't a package, or is official), the command reports each failure and exits
with code 2.

### `usagi pkg obj <PATH> [OBJECTS]...`

Prints the properties of objects in a package file: the script-visible
properties stored with each object (a texture's `Format`, `USize`, `LODSet`,
...), read as described in
[PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#tagged-properties).

```sh
usagi pkg obj MyTex.utx "Texture'MyTex.Walls.Brick'"           # one object, as T3D
usagi pkg obj MyTex.utx MyTex.Walls.Brick                      # the class is optional
usagi pkg obj MyTex.utx "Texture'MyTex.UI.*'" --property LODSet   # a table, for an audit
usagi pkg obj MyTex.utx --class Shader --format json
```

Objects are named as UnrealScript names them, `Class'Package.Group.Name'`,
or without the class, `Package.Group.Name`. Names are matched ignoring case.
In the path, `*` matches any characters within a name, `**` any characters
(including `.`), and `?` one character within a name: `MyTex.UI.*` is every
object directly in the group `UI`, and `MyTex.UI.**` every object in it and
its groups. With no objects, every object in the package is shown. Objects
are shown in the order of the export table, once each.

It's an error (exit code 2) if an object without wildcards isn't in the
package, if its class isn't the one given (`Shader'MyTex.Brick'` when it's a
texture: subclasses don't count), or if a pattern with wildcards matches
nothing. For an object that the package only refers to, in another
package, the error says which package it's in. The class in a pattern with
wildcards only filters the objects.

A class's properties are its default properties.

Properties are read by their declarations, as the engine reads them
([PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#reading-by-the-declarations)): a
texture's properties are declared by `Engine.Texture` and its superclasses,
in `System/Engine.u`. usagi finds those packages as the game does, by the
`Paths` in the `System/Default.ini` of the game the file is in: the nearest
folder above the file that has one. If that folder is a mod's (a folder in
another game folder, such as `RedOrchestra/DarkestHour`), the mod's
`Default.ini` changes the game's `Paths` with `+Paths` and `-Paths`, as UCC
does for `-mod=`. When a property's declaration can't be found (the file
isn't in a game folder, or a package is missing), its value is read as well
as its tag allows, which for some arrays is a guess.

| Flag | Meaning |
|---|---|
| `--class CLASS,...` | Only objects of these classes: by name (`Texture`) or with their package (`Engine.Texture`), in any case. Subclasses don't match. Can be given more than once. |
| `--property NAME,...` | Only these properties, in any case. In the text format, the objects are shown as a table. Can be given more than once. |
| `--raw` | Show where each property is in the object's data, its type, its size and its value's bytes. Text format only. |
| `--code` | Show classes', states' and functions' bytecode, disassembled, instead of their properties. See [Code](#code). |
| `--positions` | With `--code`, also show where the source of each object and statement is: its line and text position, and the lines of `assert`s and debug info. |
| `--format text\|t3d\|concise\|json\|toml` | How to print the properties. Default: `text`. |

`text` prints each object as T3D, as UnrealEd exports objects, after a
comment with its reference and how much native data follows its
properties:

```text
// Texture'MyTex.UI.Stamina' (32,786 bytes of native data)
Begin Object Class=Texture Name=Stamina
    InternalTime=2027224930
    InternalTime(1)=1082066665
    bAlphaTexture=True
    LODSet=5
    Format=8
    UClampMode=1
    UBits=7
    USize=128
    UClamp=128
End Object
```

Values are written as UnrealEd writes them: floats with six decimals, objects
as `Class'Package.Group.Name'` (or `None`), strings in double quotes, names
bare, bools as `True` and `False`, structs as `(Field=...,...)`, and arrays
as `(1,2,3)` (of structs, `((...),(...))`). `Foo(2)=` is element 2 of a static
array. Only the properties stored in the file are shown: a property whose
value is the class's default isn't stored. A byte is its number, even when
its property is an enum (`LODSet=5`, not `LODSet=LODSET_Interface`). Without
a property's declaration, some values can't be read from the file alone,
and are written in angle brackets, which isn't T3D:

- An array whose elements aren't structs: its length and size, since its
  element type isn't stored (`<3 elements, 12 bytes>`).
- A struct stored in binary (in packages before licensee version 28), or a
  value that doesn't fit its type: its bytes (`<4 bytes: 01 02 03 04>`, up to
  16).

For a class, the comment is followed by its default properties.

With `--property`, the text format is a table instead: a row for each object,
and a column for each property, in the order given. A property that isn't
stored is `-`; a static array is shown as `(0)=... (2)=...`. Use it to check
that a setting is the same everywhere, such as every texture in a UI group
having `LODSet=5`:

```text
  Object                      Format  LODSet  USize
  Texture'MyTex.UI.Stamina'   8       5       128
  Texture'MyTex.UI.Needle'    8       -       128
```

`concise` prints one line per property, after its object's reference, for
`grep` and the like:

```text
Texture'MyTex.UI.Stamina' LODSet=5
Texture'MyTex.UI.Stamina' Format=8
```

`--raw` prints a table for each object of where each property's tag starts in
the object's data, its type (with a struct's name), its array index, its size
and its value's bytes (the first 32), then the `None` that ends the list and
the native data after it. An object with a state frame (`RF_HasStack`, such
as an actor in a map) shows its size first, and a class the size of its own
data (`Class data`), which comes before its defaults. A struct whose tag has the wrong
size (see [PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#structs)) shows both:
`7 (tag: 6)`.

`json` prints an array with an object for each:

```json
{
  "index": 2,
  "reference": "Texture'MyTex.UI.Stamina'",
  "class": "Texture",
  "path": "MyTex.UI.Stamina",
  "offset": 73246,
  "size": 32845,
  "properties": [
    { "name": "bAlphaTexture", "type": "BoolProperty", "index": 0, "offset": 13, "size": 0, "tag_size": 0, "value": true },
    { "name": "LODSet", "type": "ByteProperty", "index": 0, "offset": 16, "size": 1, "tag_size": 1, "value": 5 }
  ],
  "native_size": 32786,
  "error": null
}
```

`index` is the export's number, `offset` and `size` its data's place in the
file, and each property's `offset` is where its tag starts in the object's
data. `type` is the engine's name for the type, and `struct` a struct's name.
A value is a number, a bool, a string (a name, a string, or an object's
reference), `null` (no object), an object of fields (a vector, rotator or
colour, or a delegate's `object` and `function`), an array of properties (a
struct), an array of values (an array read by its declaration), an array
of arrays of properties (an array of structs read without it), or
`{"length": 3, "bytes": "..."}` for any other array and `{"bytes": "..."}` for
a value that can't be read, with every byte in hex. A class's `properties`
are its defaults. `native_size` is `null` when the properties couldn't all be
read.

`t3d` prints the objects as T3D, as `text` does, but never in colour, and
never as a table: `--property` only chooses the properties.

`toml` prints the same as `json`, laid out the same, as TOML: the array of
objects is `objects`, an array of tables, and every object, property and
value is as in the JSON, in the same order. TOML has no null, so a field
that's `null` in the JSON (`error`, `native_size`, a `null` value) is left
out, and an element of an array that's `null` (an array of objects with
`None` in it) is an empty table, `{}`. And TOML puts a table's arrays of
tables (`properties`, a struct's value) after its other fields:

```toml
[[objects]]
index = 7
reference = "TexPanner'DH_GUI_Tex.MainMenu.FogPan'"
class = "TexPanner"
path = "DH_GUI_Tex.MainMenu.FogPan"
offset = 3046151
size = 131
native_size = 0

[[objects.properties]]
name = "PanRate"
type = "FloatProperty"
index = 0
offset = 0
size = 4
tag_size = 4
value = 0.01
```

The formats that write objects' properties, `t3d`, `json` and `toml`, are
the same as `pkg export --properties` writes, one object to a file.

If an object's data is malformed (a tag that runs past its end, or a name
out of range), the properties before the problem are shown, then the
problem: as a comment in T3D, a line in `--raw`, `error` in JSON, and `?` in a
table for a property that wasn't found. Each such problem is also reported on
standard error, and the command exits with code 1.

#### Code

`--code` disassembles the bytecode of classes, states and functions: the
code UCC compiled them to, read as the engine reads it (see
[PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#bytecode)). It's for checking what a
compiler wrote, not for reading the script: the source is in the class's
`ScriptText`.

```sh
usagi pkg obj System/Engine.u Engine.Pawn.TakeDamage --code
usagi pkg obj System/Engine.u Engine.Pawn --code          # the class, its states and its functions
usagi pkg obj System/Engine.u --code --class Function     # every function
```

An object asked for shows its own code and that of the states and functions
in it, in the order of the export table; with no objects, every class,
state and function in the package is shown. `--class` keeps only objects of
those classes (`Class`, `State`, `Function`). A pattern with wildcards
leaves out the objects it matches that have no code; an object without
wildcards that has none is an error (exit code 2): `Enum'MyPkg.C.E' has no
code: only classes, states and functions have`. `--code` works with the
`text` and `json` formats only, and not with `--raw` or `--property` (exit
code 2).

`text` prints each object's reference as a comment, then a line for each
statement: its offset in the code (as the engine lays it out in memory,
where jumps point), its label, and the statement, with its operands in
parentheses:

```text
// Function'MyPkg.C.F'
0000      Let (LocalVariable L, Native 150 Base.Object.Less_IntInt [<] (IntZero, IntOne))
000A      JumpIfNot L1 (BoolVariable (LocalVariable L))
0013  L1: Assert (False)
0017      Return (IntConst 1)
001D      EndOfScript
```

- Each token is named as the engine names it, without `EX_`, with what it
  stores: `IntConst 1`, `StringConst "..."` (with `\"`, `\\` and `\xNN` or
  `\u{XXXX}` escapes), `NameConst 'Foo'`, floats exactly, `PrimitiveCast
  IntToFloat`, `Context skip 5 size 4`, `Switch 4`, and so on.
- An object is named by its name if it's inside the object shown (its
  locals and parameters), and otherwise by its path (`Engine.Actor.Health`),
  or `None`. This is the one place `pkg obj` doesn't write references as
  `Class'...'`, to keep lines short.
- A native call (`Native 150`) is followed by the function it calls, found
  among the functions declared native in the package and in the packages it
  imports (as the engine would have registered them), and an operator by
  its symbol: `Base.Object.Less_IntInt [<]`. Where there's none, there's
  nothing; where there's more than one, they're separated by `|`.
- Where a jump goes (`Jump`, `JumpIfNot`, `Case`, `Iterator`, and a state's
  label table) is a label: a state's label (`Begin`), or else `L1`, `L2`, ...
  in order, or `@XXXX` (an offset) where it isn't the start of a statement.
- The engine reads some tokens' operands differently from how they're
  stored, and the listing follows the engine: a `BoolVariable`'s variable,
  and a delegate call's arguments, follow it as the next tokens.
- With `--positions`, the comment adds the object's line and text position
  (`(line 10, text pos 100)`), an `Assert` its line (`Assert line 7`), and
  `DebugInfo` (in packages compiled with `-debug`) its line and position.
  Otherwise they're left out, so that code that's the same but for where
  it is in the source reads the same.

With colour, each kind of token has its own: control flow (`Jump`,
`JumpIfNot`, `Switch`, `Case`, `Return`, `Stop`, `Assert`, iterators,
`GotoLabel`, `Skip`) magenta; calls (`Native`, `VirtualFunction`,
`FinalFunction`, `GlobalFunction`, `DelegateFunction`, `New`) blue, with a
native's function bright blue and an operator's symbol bold; variables and
assignments (`LocalVariable`, `InstanceVariable`, `Context`, `Let`, ...)
cyan; constants green; and what does nothing (`Nothing`, `EndOfScript`,
`LabelTable`, `DebugInfo`) dimmed. Labels are bold yellow, and where a jump
goes yellow, so a jump matches its label. Offsets, brackets and commas are
dimmed; what's stored with a token (a variable's name, a number) and
anything else (casts) keep the terminal's colour. A blank line separates
objects.

`json` prints an array with an object for each, with `reference`, `code`,
and with `--positions`, `line` and `text_pos`. `code` is its statements as
trees: each token is `{offset, op}`, with `note` (a native's function),
`label`, `role` (what it is to its parent: `variable`, `value`, `condition`,
`arg 1`, ...), `object` (the path of the object it refers to) or `jump` (the
offset it jumps to), and `children` (its operands), where it has them:

```json
[
  {
    "reference": "Function'MyPkg.C.F'",
    "code": [
      {
        "offset": 0,
        "op": "Let",
        "children": [
          { "offset": 1, "op": "LocalVariable L", "role": "variable", "object": "MyPkg.C.F.L" },
          { "offset": 6, "op": "Native 150", "note": "Base.Object.Less_IntInt [<]", "role": "value", "children": [...] }
        ]
      },
      ...
    ]
  }
]
```

An object whose code can't be read is reported on standard error, the
others are shown, and the command exits with code 1.

### `usagi pkg defaults <PATH> [CLASSES]...`

Prints classes' default properties, worked out as the engine works them out
when it loads a class: its superclass's defaults, with the class's own
applied on top, through every superclass, in whichever packages they are
(see [DEFAULTS.md](DEFAULTS.md)). By default each class shows what it
changes, as its `defaultproperties` would say it; with `--all`, every value it
has, inherited ones included.

```sh
usagi pkg defaults XGame.u XGame.xBombFlag          # what xBombFlag changes
usagi pkg defaults XGame.u "Class'XGame.xPawn'" --all  # all of xPawn's defaults
usagi pkg defaults MyMod.u --format json            # every class in the package
```

Classes are named as for [`pkg obj`](#usagi-pkg-obj-path-objects), with or
without `Class`, and patterns work the same way. With no classes, every
class in the package is shown, in the order of the export table. It's an
error (exit code 2) if a class isn't in the package, or if what's named isn't
a class.

The superclasses' packages are found by the game's `Paths`, as for `pkg obj`.
Each line is one element, as UnrealEd exports `defaultproperties`
(`UObject::ExportProperties`):

- `Name=Value`, and `Name(1)=Value` for an element of a static array.
- Each element of a dynamic array on its own line, `Name(0)=Value`. Like the
  engine, only elements that differ from the superclass's (or from zero) are
  shown, so a dynamic array that's shorter than its superclass's shows
  nothing for the elements it drops.
- A delegate by its name (`OnClick`, not `__OnClick__Delegate`).
- Values that are zero (`0`, `None`, `""`, `False`) are left out, with or
  without `--all`, and so are properties that are never exported (native or
  transient ones not in an editor category, and `Class`).
- Values are written as the engine writes them: floats with six decimals,
  enums by name, objects as `Class'Package.Group.Name'`, strings and names in
  double quotes, and structs as `(X=1.000000,Z=2.000000)`, without the members
  that are the same as the superclass's.
- A value usagi can't work out (a declaration that can't be read) is
  `<unknown>`, which T3D doesn't have.

```text
// Class'XGame.xBombFlag' extends Class'UnrealGame.GameObject'
defaultproperties
{
    BombLauncherClassName="XWeapons.BallLauncher"
    ThrowSpeed=1300.000000
    TeamShader(0)=Shader'XGameShaders.BRShaders.BombIconRS'
    LightType=LT_Steady
    PrePivot=(X=2.000000,Z=0.500000)
}
```

| `--format` | Output |
|---|---|
| `text` (default) | A `defaultproperties` block for each class, after a comment with the class and its superclass; the comment is dim on a terminal. |
| `json` | An array of classes: `class`, `superclass` (or `null`), and `properties`, each with its `name` (`Skins(1)`) and `value` as text. |

If a class's defaults can't be worked out (its superclass can't be found, or
a class in its chain can't be read), the reason is shown in place of its
block (`error` in JSON) and reported on standard error, and the command exits
with code 1:

```text
usagi: MyMod.u: Class'MyMod.Thing': its defaults can't be worked out: the superclass of Class'MyMod.Thing', Class'Engine.Actor', can't be found
```

### `usagi pkg dumpint <PATHS>...`

Exports each package's localization to `<Package>.int`, as UCC's DumpInt
commandlet does (`ucc dumpint`), without running UCC. The file is the same,
byte for byte, as the one DumpInt writes: the same sections, keys, values,
order and encoding.

```sh
usagi pkg dumpint MyMod.u                      # writes MyMod.int beside it
usagi pkg dumpint -o System System/*.u         # into System/
```

| Flag | Meaning |
|---|---|
| `-o DIR`, `--output DIR` | Where to write the files (made if it isn't there). Default: the folder each package is in. |

What's exported, as DumpInt exports it (see
[DEFAULTS.md](DEFAULTS.md#dumpint)):

- Each localized class's localized properties that differ from its
  superclass's, in a section named after the class (`[MyMenu]`), as
  `Key="Value"`: `Title="Options"`, `Names[1]="Two"` for an element of a
  static array, `Where.Label="Here"` for a member of a struct, and a dynamic
  array as `("One",,"Three")`. Properties the class declares itself are always
  exported. Empty values aren't.
- Objects in a class that are localized by their own name (a GUI
  component's `begin object` in `defaultproperties`), in their class's
  section: `MyButton.Caption="OK"`.
- In a package that isn't a `.u` file, every other localized object, in a
  section named after it.
- The classes and objects are in the order of their paths.

If a file is already there (with its name in any letter case), it's merged
as DumpInt merges it: its standard sections (`[Public]`, `[Language]`,
`[General]`, ...) and the sections of the package's commandlets are kept, in
front, and the rest is replaced. If what's exported is the same as the file
(comparing names and values in any letter case), the file is left as it is.
A package with nothing to export gets no file, and its file is left alone.

The packages its classes extend are found by the game's `Paths`, as for
`pkg obj`. Each package's outcome is printed:

```text
System/MyMod.int: exported 42 properties
System/MyModMaps.int: unchanged (3 properties)
MyModTextures: nothing to export
```

A package whose localization can't be worked out (a superclass can't be
found, or a class or a localized value can't be read), or whose file can't be
read or written, is reported on standard error, and the command exits with
code 1:

```text
usagi: MyMod.u: the superclass of Class'MyMod.Thing' can't be found
```

Unlike UCC, usagi only sees what's in the package files. A native package's
classes that exist only in its DLL's C++ (such as `IpDrv`'s
`CompressCommandlet`) aren't in its `.u`, so when an existing file is merged,
their sections aren't kept, as UCC keeps them. A package written in
UnrealScript alone has no such classes, and without an existing file there's
no difference either.

### `usagi pkg export <PATHS>... --output <DIR>`

Writes objects from package files to a directory: each object's native
data, and with `--properties`, its properties.

- Its native data, the bytes after its tagged properties (a texture's
  mipmaps, a sound's file, ...), in a file format where usagi has one for the
  object's class, and otherwise as it is, as `.bin`. The properties
  themselves aren't included. The formats so far:

  | Class | Format |
  |---|---|
  | `Engine.Sound` (not its subclasses) | `.wav`: the sound's file, which the engine keeps whole. Only one that's a WAV file (a RIFF file of form `WAVE`) is written as `.wav`; every sound in UT2004's, Killing Floor's and Red Orchestra's packages is. |
  | `Engine.Texture` (not its subclasses) | `.dds` for a `DXT1`, `DXT3` or `DXT5` texture, with every mipmap, as UnrealEd exports it; `.tga` for a `P8`, `RGBA8` or `L8` one, and `.png` for a `G16` one, its largest mipmap. `--native` chooses TGA, PNG or DDS instead (see below). |

  A texture's pixels are written as they're stored, with the alpha
  they have, even where the engine ignores it. A `P8` texture's are its
  palette's colours, which are found in the game's packages if they're in
  another package; with `bMasked`, its first colour is transparent black, as
  the engine draws it. PNG keeps 16 bits of a `G16` texture; TGA can't, so
  one is written as PNG by default, and as `.bin` with a note with
  `--native tga`. Textures in other formats (`RGBA7`, `RGB16`,
  `RGB8`, `RRRGGGBBB`, `NODATA`), with no mipmaps, or with no data in their
  largest, are written as `.bin` with a note; mipmaps with no data after the
  largest are left out, as some shipped textures have them. Textures from
  before package version 84 aren't read.

- With `--properties`, its properties, as
  [`pkg obj`](#usagi-pkg-obj-path-objects) prints them, in a format:
  `--properties` or `--properties=t3d` for T3D (`.t3d`), `--properties=json`
  for JSON (`.json`, the object `pkg obj --format json` prints in its array),
  `--properties=toml` for TOML (`.toml`, laid out as the JSON). They aren't
  written by default.

The files are written even when empty, and files already in the directory are
overwritten. The directory is made if it doesn't exist.

```sh
usagi pkg export MyTex.utx -o out                                # every object
usagi pkg export MyTex.utx --object "Texture'MyTex.UI.*'" -o out
usagi pkg export Textures/*.utx --class Texture -o out --layout folder
usagi pkg export MySounds.uax --class Sound -o out                # .wav files
usagi pkg export MyTex.utx --class Texture -o out                 # .dds and .tga files
usagi pkg export MyTex.utx -o out --native png --mips             # every mipmap as .png
usagi pkg export MySounds.uax -o out --native bin                 # .bin, as it's stored
usagi pkg export MyTex.utx -o out --properties                    # native data and .t3d
usagi pkg export MyTex.utx -o out --native none --properties=json # .json only
```

Objects are chosen as in `pkg obj`, but with `--object`, since every other
argument is a package file. Each pattern is looked for in every file, and it's
an error (exit code 2) only if it matches in none of them: `MyTex.Brick` only
matches in `MyTex.utx`, since the package is part of an object's path. With
no `--object`, every object in every file is exported. Groups aren't
exported: they're only containers, and appear in the files' names or folders.

| Flag | Meaning |
|---|---|
| `-o`, `--output DIR` | The directory to write to. Required. |
| `--object OBJECT,...` | The objects, as for `pkg obj`: `Texture'MyTex.Walls.Brick'`, or `MyTex.Walls.Brick`, with `*`, `**` and `?`. Can be given more than once. |
| `--class CLASS,...` | Only objects of these classes, as for `pkg obj`. |
| `--layout folder\|flat` | Where each object's files go. Default: `folder`. |
| `--native auto\|png\|tga\|dds\|bin\|none` | What to write native data as. `auto`: in a file format where there's one, otherwise `.bin`. `tga`, `png`: as `auto`, but every texture in this format. `dds`: as `auto`, but only DXT textures, as DDS; any other texture is written as `.bin`, with a note. `bin`: always `.bin`. `none`: no native data. Default: `auto`. |
| `--mips` | Write every mipmap of a texture written as PNG or TGA, each in its own file: the largest as `Brick.tga`, then `Brick.mip1.tga`, `Brick.mip2.tga`, .... DDS has every mipmap in one file anyway. |
| `--raw` | Also write the native data as it is (`.bin`) for objects written in a file format. |
| `--properties[=t3d\|json\|toml]` | Also write each object's properties, in this format. Default format: `t3d`. |

The layouts, for `Texture'MyTex.Walls.Brick'`:

| Layout | Files |
|---|---|
| `folder` | `MyTex/Texture/Walls/Brick.bin` (and `.t3d`, ...): a folder for the package, then the class, then each group. |
| `flat` | `Texture'MyTex.Walls.Brick'.bin` (and `.t3d`, ...), named as UnrealScript refers to the object, all in the directory. |

Both include everything that identifies an object (its package, class,
groups and name), so two objects never share files. The engine allows two
objects with the same path if their classes differ, such as a texture and the
combiner made from it. The exception is the same package given twice, from
two files: then the collisions are listed, nothing is written, and the command
exits with code 2.

`--native none` without `--properties` would write nothing, so it's an error
(exit code 2). A class's properties are its default properties, and its
`.bin` is empty, since its own data comes before them.

The package files are read, and the objects converted and written, on
several threads at once: as many as `-j`/`--jobs` says (by default, half the
logical CPUs). The notes on standard error still come in the order of the
objects.

If an object's native data can't be written in its format, it's written as
`.bin` instead, and a note says why on standard error: a sound that isn't a
WAV file (`it isn't a WAV file, and converting it isn't supported; written as
.bin`), a texture in a format usagi doesn't convert, or whose palette can't be
found, or native data that's malformed (a texture's or its palette's too),
which also makes the command exit with code 1. It ends with how many objects were exported, and how many of
them in a file format: `Exported 282 objects (183 in a file format) to out`. An object whose properties are malformed
isn't written: the problem is reported on standard error, the other objects
are written, and the command exits with code 1. Properties are read by their
declarations, found as for `pkg obj`.

### `usagi pkg new <PATH>`

Makes a new package with nothing in it, to add objects to with `pkg
import-texture`. The package is named after its file, as the engine names it
(the part before the first `.`: `Textures/MyPkg.utx` is `MyPkg`), and a `.uz2`
extension writes it compressed. It has the flag the engine gives every package
it saves, `AllowDownload` (change flags with `pkg flags`), and a new GUID.

```sh
usagi pkg new Textures/MyPkg.utx
usagi pkg new --game ~/games/RedOrchestra MyPkg.utx
usagi pkg new MyPkg.utx --tag 0x9E2A83C2 --version 128 --licensee 29
```

The file's format has to be the game's, or the game won't read it: its tag
(`0x9E2A83C1`, or `0x9E2A83C2` in Red Orchestra and Killing Floor), engine
version and licensee version. By default they're those of the game's `Engine`
package, found by the game's `Paths` as for `pkg obj`; the game is the one
`PATH` is in, or `--game`. With `--tag`, `--version` or `--licensee`, what's
given is used and the rest comes from `Engine`; with all three, no game is
needed.

| Flag | Meaning |
|---|---|
| `--game DIR` | The game's folder (with a `System/Default.ini`). Default: the game `PATH` is in. |
| `--tag TAG` | The file tag, in decimal or as `0x` and hexadecimal. |
| `--version N` | The engine version, 68 or later. |
| `--licensee N` | The licensee version. |
| `--force` | Replace the file if it's there. Without it, a file that's there is an error. |

It prints what it made:

```text
Created Textures/MyPkg.utx (version 128/29)
```

Anything it can't do is reported on standard error, nothing is written, and
the command exits with code 2: the file is there (without `--force`), no
game's `Engine` package can be found and the format isn't given, the tag
isn't one the engine reads, or the version is before 68.

### `usagi pkg import-texture <PATH> <OBJECT> <IMAGE>`

Adds a texture to the package `PATH` from an image file, and writes the
package. The package is changed in place unless `-o` says otherwise (it's
written to a file beside it first and moved over, so it's never left half
written). Like UnrealEd's own import, the new package gets a new GUID.

```sh
usagi pkg import-texture Textures/MyPkg.utx Walls.Brick brick.tga
usagi pkg import-texture Textures/MyPkg.utx Walls.Brick brick.dds --transparency masked
usagi pkg import-texture MyPkg.utx Texture'MyPkg.Sky' sky.tga -o Out.utx
```

`OBJECT` is the texture's path in the package: `Walls.Brick` (the group
`Walls`, made if the package doesn't have it, and the name `Brick`),
`MyPkg.Walls.Brick` (its own package's name is dropped) or
`Texture'MyPkg.Walls.Brick'`. A texture of that name already there is an
error.

`IMAGE` is a `.tga` or `.dds` file. The texture is made as follows:

- A DDS of `DXT1`, `DXT3` or `DXT5` is used as it is: its blocks and
  mipmaps are written to the texture unchanged, so nothing is compressed
  twice. Cubemaps and volume textures are refused.
- Any other image is `RGBA8`. If it has one mipmap, the rest of the chain
  down to 1×1 is made as UnrealEd makes it (a 2×2 box filter), unless
  `--no-mipmaps`. To get a compressed texture, give a DDS.
- Both sides have to be a power of two. 8-bit greyscale TGAs (`L8`, which
  the renderer can't use) are refused.
- Its properties are those that differ from the class `Engine.Texture`'s
  defaults, as the engine saves them: `Format`, `USize`, `VSize`, `UBits`,
  `VBits`, `UClamp`, `VClamp`, `MipZero` (worked out as UnrealEd works it
  out), and what the flags below set. The class is found by the game's
  `Paths`, as for `pkg obj`.
- The object has the flags of a texture others can use (`Public`,
  `Standalone`, and the three `LoadFor` flags).

| Flag | Meaning |
|---|---|
| `--transparency auto\|none\|alpha\|masked` | How the alpha is used. `none` sets neither property, `alpha` sets `bAlphaTexture`, `masked` sets `bMasked`. `auto` (the default) looks at the image's alpha: all opaque is `none`; only fully transparent and fully opaque pixels is `masked`; anything between is `alpha`. |
| `--lod-set SET` | `LODSet`: a value of the game's own `ELODSet`, read from its `Engine` package, by name with or without its prefix (`Interface`, `LODSET_Interface`; any letter case) or by number. A value the enum doesn't have is an error that lists the ones it does. Default: the class's (`World`). |
| `--no-mipmaps` | Don't make mipmaps for an `RGBA8` image that has only one. |
| `-o FILE`, `--output FILE` | Write the package to `FILE` instead of over `PATH`. |

It prints what it added:

```text
Texture'MyPkg.Walls.Brick' added to Textures/MyPkg.utx (256×256 RGBA8, 9 mipmaps)
```

Anything it can't do is reported on standard error, nothing is written, and
the command exits with code 2: an image that can't be read or made a
texture, an object that's there already, or a group's name that's a
texture's.

### `usagi pkg diff [REV [REV]] [--] PATH`

Compares two versions of a package and prints what changed: the summary, the
packages it depends on, its imports, and the objects added, removed or
changed, with their properties and native data.

```sh
usagi pkg diff System/MyMod.u                     # HEAD and the working tree
usagi pkg diff abc123 System/MyMod.u              # abc123 and the working tree
usagi pkg diff abc123 def456 System/MyMod.u       # two commits
usagi pkg diff v1.0 v1.1 Textures/MyTex.utx --class Texture
usagi pkg diff main -- System/MyMod.u             # `main` is a revision, even if there's a file named main
usagi pkg diff old/MyMod.u System/MyMod.u         # two files
usagi pkg diff HEAD~3:System/MyMod.u Other/MyMod.u   # a file in a revision and another file
```

With revisions, the package is compared in git: HEAD and the working tree,
`REV` and the working tree, or the two revisions, as `git diff` compares them.
A revision is anything git accepts as a commit (`HEAD~3`, `v1.0`, `main`, a
hash). `PATH` is an ordinary path, relative to the current directory or
absolute, in the repository the current directory is in; it needn't be in the
working tree when two revisions are given. Exactly one package is compared.

Or the arguments name the two packages: each a file, or a file in a git
revision as git names it, `REV:PATH`. There, `PATH` is as git reads it:
relative to the top of the repository, or to the current directory if it
starts with `./` or `../`.

Which is which, as in `git diff`:

- Everything before `--` is a revision, and the one argument after it is the
  path.
- Otherwise, two arguments that are both files, or `REV:PATH` (with no such
  file), are the two packages.
- Otherwise, the last argument is the path, and each one before it must be a
  revision.

`pkg diff` works offline unless `--online` is given: it never downloads a
package that isn't stored locally, and fails instead. Files in git are read as
they're stored (`git cat-file blob`, in the current directory), and one stored
in Git LFS, which is then a pointer to it, is read from the local LFS cache
(`lfs/objects` in the git folder, or `lfs.storage`) without running Git LFS.
If it isn't there, that's an error (exit code 2), and nothing is downloaded:

```text
usagi: abc123:System/MyMod.u: it's in Git LFS, and its object isn't downloaded; nothing was downloaded, since `pkg diff` works offline unless `--online` is given
```

With `--online`, files in git are read through git's filters (`git cat-file
--filters`), so Git LFS downloads what isn't cached, and other filters apply.
A file in the working tree that Git LFS hasn't downloaded is a pointer too:
that's an error either way (`it's a Git LFS pointer: its object isn't
downloaded`). A `.uz2` file is decompressed first, by the extension of the
file or of `PATH`. The package's name is taken from the
file name, as the engine does. The two files may have different names: the
old package is then given the new one's name, since its references to its
own objects include it (`Texture'MyMod.Brick'`). In the output,
a package in a revision is named `REV:PATH`, with `PATH` from the top of the
repository: `--- abc123:System/MyMod.u`.

It's an error (exit code 2) if an argument before the path is neither a file
nor a revision, if more than two revisions are given, if the current
directory isn't in a git repository, if the path is outside it, or if the
package isn't in a revision.

Properties are read by their declarations, found as for `pkg obj`, by the
game the file is in. For `REV:PATH`, that's the game the file is in in the
working tree, as it is now, not as it was in that revision. A file that isn't
in a game (a package a compiler wrote somewhere else, to compare with the
game's) is read with the other file's game, so that both are read by the
same declarations.

| Flag | Meaning |
|---|---|
| `--object OBJECT,...` | Only these objects, as for `pkg obj`: `Texture'MyTex.Walls.Brick'`, or `MyTex.Walls.Brick`, with `*`, `**` and `?`. Can be given more than once. |
| `--class CLASS,...` | Only objects of these classes, as for `pkg obj`. |
| `--all` | Also show what changes every time a package is saved, even when nothing else does: the GUID, the generations, where the tables are (and how many names there are), and each object's index and where its data is. |
| `--exit-code` | Exit with code 1 if the packages differ (counting what `--all` shows only with `--all`). |
| `--offline` | Never download a package that isn't stored locally, such as an object in Git LFS that isn't in the local cache: fail instead. The default. |
| `--online` | Let git download what the packages in revisions need, such as objects in Git LFS. The last of `--offline` and `--online` given counts. |
| `--humanize` | Show sizes in units (`2.6 MB`). Text format only. |
| `--positions` | Also compare where classes', states' and functions' source is: their lines and text positions, and the lines in their code. |
| `--match-case` | Compare names, object paths and labels in the case they're spelled in. By default they match in any case. |
| `--format text\|concise\|json` | How to print the differences. Default: `text`. |

With `--object` or `--class`, only the objects are compared: the summary,
dependencies and imports are left out. An object without wildcards that's in
neither package is an error (exit code 2), as in `pkg obj`.

What's compared:

Names are compared in any case, as the engine compares them (`FName`s
ignore case): in property values, object references, what script objects
declare and their code. Two packages can spell a name differently with
nothing else changed, as a package keeps the spelling its compiler saw
first. Strings in double quotes, and property comments, keep their case.
`--match-case` compares names as they're spelled.


- **The summary**: the tag, the version and licensee version, the package
  flags, the size (once decompressed), and the size of the `.uz2` file. With
  `--all`, the GUID, the number of generations, the heritage table, and the
  name, import and export tables' counts and offsets.
- **Dependencies**: the packages each depends on (its top-level imports), by
  name, ignoring case.
- **Imports**: added and removed, as `Class'Package.Group.Name'`, ignoring
  case.
- **Objects** (exports), matched by their class and path, ignoring case, not
  by their index, so objects that have only moved in the file aren't a
  change. An object whose class changed is one removed and one added. For an
  object in both:
  - its data's size, its object flags, and the struct it extends (a class's
    superclass). When its properties and native data are the same (and
    for a class, what it declares and its code), a change in its size is
    only how its object references and names are stored (an index takes
    more bytes once it's 64 or more), and is shown only with `--all`;
  - its properties (a class's default properties), as T3D, by name: added,
    removed or changed. A reference to an object is its path, so it's the same
    even when the object's index changed. A property whose saved value the
    engine never uses, since it works it out again before reading it, is
    volatile: its changes are shown only with `--all`, marked `(volatile)`.
    These are listed, with why, in `crates/usagi-pkg/src/volatile.rs`; so far
    `M` of the texture modifiers `TexOscillator`, `TexPanner`,
    `VariableTexPanner`, `TexRotator` and `TexScaler`, and of their
    subclasses, which their `GetMatrix` sets whenever it's used, and an
    actor's `Touching`, `PhysicsVolume` and `LastRenderTime`, which are set
    again when a map is loaded to play;
  - its native data, the bytes after its properties: changed or not, with its
    sizes. Textures (`Engine.Texture` and its subclasses, as far as the
    classes can be found) are compared by their mipmaps' pixels and sizes,
    sounds (`Engine.Sound`) by their file type, likelihood and data, and sound
    groups (`Engine.SoundGroup`) by their sounds' references, not by their
    bytes: these hold the offset in the file where their data ends (see
    [PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#absolute-offsets-inside-export-data)),
    or objects and names by their index, which change whenever the rest of
    the package does. Other native data that usagi has a type for (a static
    or skeletal mesh, a model, polygons, a level, ...) is compared as its type
    writes it, with its names and objects compared by what they are rather
    than their index, and its file offsets as if it were at the start of the
    file. Native data no type reads is compared as bytes;
  - with `--all`, its index, where its data is, a size that changed only in
    how references are stored, and its volatile properties.

  A class, and the other parts of a class's script (functions, states,
  structs, property declarations, enums, constants and its source text:
  objects of those classes in `Core`), are compared by what they declare and
  by their code, not by their bytes:
  - what they declare, as named values: a class's flags, GUID,
    dependencies, package imports, `within`, config name and hidden
    categories; a state's probe and ignore masks, label table and flags; a
    function's flags, native number, operator precedence and parameters'
    size and count; a struct's flags and the names of its fields; an
    enum's names; a constant's value; a property's type, array size,
    flags, category, replication offset and comment; and a text buffer's
    lines and CRC. A class's dependencies' CRCs, and with every struct
    (class, state, function) its line and text position, are compared only
    with `--positions`;
  - their code, disassembled as `pkg obj --code` shows it, as a diff of the
    lines. Natives are compared by their numbers, not the functions found
    for them, so that a package compared outside its game is the same.
    Without `--positions`, the lines in the code (`Assert`, `DebugInfo`)
    aren't compared either, so that a change to the source that leaves the
    code as it was (a comment added) isn't a change.

`text` prints the files' names, then a section for each kind of difference,
with `+` for what was added, `-` for what was removed and `~` for what
changed. Sizes are followed by the difference between them. Nothing is printed
when the packages are the same.

```text
--- HEAD:System/MyMod.u
+++ System/MyMod.u
Summary
  Flags        0x00000001 (AllowDownload) -> 0x00000005 (AllowDownload, ServerSideOnly)
  Size         595 -> 615 bytes (+20)
Dependencies
  + Zone
Imports
  + Class'Engine.Actor'
  + Package'Zone'
  - Class'Engine.Texture'
Exports
  - Combiner'MyMod.Button' (5 bytes)
  + Combiner'MyMod.Odd' (11 bytes)
  ~ Combiner'MyMod.UI.Bar'
      Size         6 -> 13 bytes (+7)
      ~ Format=3 -> 5
      + USize=256
      Native data  2 -> 3 bytes (+1)
```

What an object declares is shown as its properties are (`~
FunctionFlags=0x00000001 -> 0x00000000`), and its code as a unified diff, as
`git diff` shows one, with three lines around each change, in cyan with
colour:

```text
  ~ Function'MyPkg.C.F'
      ~ FunctionFlags=0x00000001 -> 0x00000000
      @@ -1,5 +1,5 @@
       Let (LocalVariable L, Native 150 Base.Object.Less_IntInt [<] (IntZero, IntOne))
       JumpIfNot L1 (BoolVariable (LocalVariable L))
       L1: Assert (False)
      -Return (IntConst 2)
      +Return (IntConst 1)
       EndOfScript
```

Objects are sorted by path, then class, ignoring case. An object added or
removed shows the size of its data. Native data that changed but is the same
size is `Native data  32786 bytes (changed)`. With `--humanize`, sizes are in
units, as for `pkg list`: `2.6 MB -> 2.6 MB (+7.5 KB)`. With `--all`, an
object can be listed for its `Index` and `Offset` alone, and the summary adds
`GUID`, `Generations` (their number), `Heritage`, and `Names`, `Imports` and
`Exports` (`8773 at 0x2A0 -> 8780 at 0x2A0`).

`concise` prints one line per difference, without headings or colour, for
`grep`: the sign, what it's in, and what changed.

```text
~ Flags: 0x00000001 (AllowDownload) -> 0x00000005 (AllowDownload, ServerSideOnly)
~ Size: 595 -> 615 bytes (+20)
+ Dependencies: Zone
- Imports: Class'Engine.Texture'
- Combiner'MyMod.Button'
~ Combiner'MyMod.UI.Bar' Size: 6 -> 13 bytes (+7)
~ Combiner'MyMod.UI.Bar' Format=3 -> 5
+ Combiner'MyMod.UI.Bar' USize=256
~ Combiner'MyMod.UI.Bar' Native data: 2 -> 3 bytes (+1)
```

Code is a line for each line added or removed: `- Function'MyPkg.C.F' Code:
Return (IntConst 2)`.

`json` prints an object:

```json
{
  "old": "HEAD:System/MyMod.u",
  "new": "System/MyMod.u",
  "summary": {
    "package_flags": {
      "old": { "bits": 1, "names": ["AllowDownload"], "unknown": 0 },
      "new": { "bits": 5, "names": ["AllowDownload", "ServerSideOnly"], "unknown": 0 }
    },
    "size": { "old": 595, "new": 615, "delta": 20 }
  },
  "dependencies": { "added": ["Zone"], "removed": [] },
  "imports": { "added": ["Class'Engine.Actor'", "Package'Zone'"], "removed": ["Class'Engine.Texture'"] },
  "exports": [
    {
      "status": "changed",
      "reference": "Combiner'MyMod.UI.Bar'",
      "old_index": 3,
      "new_index": 2,
      "size": { "old": 6, "new": 13, "delta": 7 },
      "flags": null,
      "super": null,
      "properties": [
        { "name": "Format", "old": "3", "new": "5", "volatile": null },
        { "name": "USize", "old": null, "new": "256", "volatile": null }
      ],
      "native": { "old": 2, "new": 3, "delta": 1, "changed": true },
      "declaration": [],
      "code": null,
      "old_error": null,
      "new_error": null
    },
    ...
  ]
}
```

- `summary` has only the fields that changed: `tag`, `version`,
  `licensee_version`, `package_flags`, `size` and `compressed_size`, and with
  `--all`, `guid`, `generations`, `heritage`, and `names`, `imports` and
  `exports` (each `{count, offset}`). Each is `{old, new}`; a size also has
  `delta`. `compressed_size` is `null` for a file that isn't a `.uz2`.
- `summary`, `dependencies` and `imports` are left out with `--object` and
  `--class`.
- An export's `status` is `added`, `removed` or `changed`. `old_index` and
  `new_index` are its numbers in each export table (from 1, as in `pkg list`),
  or `null`. `size` is its data's sizes and their difference, counting a
  missing object as 0, or `null` if it didn't change. `flags` and `super` are
  `{old, new}` or `null`. Property values are T3D text, and `null` where the
  property isn't stored. A property's `volatile` is why it's volatile, or
  `null`; volatile properties are only listed with `--all`. `native` is
  `null` if the native data didn't change. `declaration` is what a script
  object declares that changed, `[{name, old, new}]`, with `null` for what
  one doesn't declare. `code` is `{old, new}`, each the lines of its code,
  if it changed, or `null`.
  With `--all`, an export also has `offset`, and `encoded_size`: its sizes
  when only how its references are stored changed (and then `size` is
  `null`), or `null`.

If an object's properties or native data can't be read in either package, the
problem is shown with the object (`Error (old): ...` in the text, a line
starting with `!` in `concise`, `old_error` and `new_error` in JSON) and on
standard error, and the command exits with code 1.

### Global flags

| Flag | Meaning |
|---|---|
| `--config FILE` | Use this configuration file. |
| `--no-config` | Don't read a configuration file. |
| `--color auto\|always\|never` | When to use colour. `auto` uses colour on a terminal, unless `NO_COLOR` is set. |
| `-j N`, `--jobs N` | How many files to parse, packages to read and objects to export (`pkg export`), packages to export localization for (`pkg dumpint`, `build --dumpint`), or UCC processes to run (`build --dumpint --ucc-dumpint`), at once. Overrides `jobs`. Default: half the logical CPUs. |

The worker threads, and the UCC processes they start, run at a lower priority
(nice 10) on Linux and macOS, so that a big run doesn't make the rest of the
machine unresponsive.

## Output formats

These are the formats of `lint` and `parse`. For `pkg list`, `pkg obj`, `pkg export` and `pkg diff`,
see [their](#usagi-pkg-list-path) [sections](#usagi-pkg-obj-path-objects).

| Format | Output |
|---|---|
| `full` (default) | Each problem with the source it points at, like rustc. |
| `concise` | `path:line:column: CODE message` |
| `json` | An array of `{path, line, column, end_line, end_column, code, name, severity, message, fix}`, where `fix` is the title of the safe fix, or `null`. |
| `tsv` | `code`, `name`, `path`, `line` and `message`, separated by tabs. |
| `quiet` | Nothing. Use it with `--statistics`, or to rely on the exit code alone. |

Paths are shown relative to the current directory. Problems are sorted by
path, then by position.

Besides lint codes, a problem's code can be `parse` (a recovered problem),
`syntax` (a syntax error), `panic` (an internal error in the parser) or `io`
(the file couldn't be read).

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Nothing to report. Recovered problems alone don't count, unless `--strict` is used. |
| 1 | `lint`: a lint problem, or a file that failed to parse; with `--fix`, a problem left after fixing; with `--diff`, a change to show. `parse`: a file that failed to parse. |
| 1 | `build`: a package failed to compile, a source file failed to parse, or a hook failed. |
| 1 | `format --check`: a file would change. |
| 1 | `pkg obj`, `pkg export`, `pkg diff`: an object whose data is malformed. `pkg defaults`: a class whose defaults can't be worked out. `pkg dumpint`: a package whose localization can't be worked out, or whose `.int` file can't be read or written. `pkg diff --exit-code`: the packages differ. |
| 2 | A usage error, a configuration error or a missing path. `pkg list`, `pkg flags`, `pkg obj`, `pkg defaults`, `pkg dumpint`, `pkg export`, `pkg diff`: a file that can't be read or isn't a valid package; `pkg dumpint`: an output folder that can't be made; `pkg flags`: an official package without `--force`; `pkg obj`, `pkg export`: an object that isn't in the package (for `pkg export`, in any of them) or isn't of the class given, or an invalid object reference; `pkg defaults`: a class that isn't in the package, or a name that isn't a class's; `pkg export`: the same package given twice, or files that can't be written. `pkg diff`: an argument that's neither a file nor a git revision, more than two revisions, a path outside the repository or not in a revision, a package that isn't stored locally (offline, an object in Git LFS that isn't in the cache, or a Git LFS pointer in the working tree), an object without wildcards that's in neither package, or `git` failing to read a file. `build`: a setup problem, such as a missing folder, or a locked package that would have to be rebuilt. `format --check`: a file that couldn't be formatted (without `--check`, such a file is reported, but doesn't fail the run); `format -`: standard input couldn't be formatted. |

## Configuration

`usagi` reads the first `usagi.toml` or `.usagi.toml` it finds in the current
directory or one of its parents, skipping a mod's own file (see
[Mod configuration](#mod-configuration)) when the game directory has one.
Every setting is optional.

```toml
# Only check files matching these globs. Default: every .uc file.
include = ["*/Classes"]
# Skip files matching these globs.
exclude = ["Engine", "UnrealGame/**/Old*.uc"]
# Treat recovered problems as errors; and with usagi's compiler, object
# references that several objects match.
strict = false
# How many files to parse at once. Default: half the logical CPUs.
jobs = 6

[lint]
select = ["ALL"]          # default: ALL
extend-select = []
ignore = ["N006", "naming"]

# Lint settings for some files. Every matching entry applies, in order, so a
# later entry wins over an earlier one.
[[lint.per-path]]
paths = ["Engine", "UnrealGame"]
ignore = ["ALL"]

[[lint.per-path]]
paths = ["UnrealGame/Classes/MyClass.uc"]
extend-select = ["C"]

# Settings for `usagi format`.
[format]
line-width = 120          # the longest a line may be. Default: 120
indent-style = "spaces"   # spaces or tabs. Default: spaces
indent-width = 4          # spaces per level of indentation (not with tabs). Default: 4
max-one-per-line-arguments = 4  # calls with more non-empty arguments that don't fit are filled. Default: 4

# Settings for `usagi build`.
[build]
mod = "MyMod"             # the mod to build when --mod isn't given. Default: none
root = "."                # the game directory. Default: this file's directory
wine = "wine"             # runs UCC.exe, except on Windows. Default: wine
ini = "MyGame.ini"        # without a mod: the INI in System whose EditPackages are built
locked = ["Core", "Engine"]  # globs of packages never to delete or rebuild; ["*"] for all
fonts = ["Fonts"]         # TrueType files or folders for #exec NEW TrueTypeFontFactory (--compiler usagi)
compiler = "ucc"          # what compiles the packages: ucc or usagi (experimental). Default: ucc
target = "3369"           # with compiler = "usagi", the UCC build whose code it writes: "3369" or "3374". Default: "3369"
progress = "auto"         # live progress bars: auto (on a terminal), always or never
minimum-usagi-version = "0.8.2"  # an older usagi refuses to build (exit code 2)
pre-build = []            # commands to run before a build; see Hooks
post-build = []           # commands to run after one
post-build-on-failure = false  # run post-build even if a package failed to compile
# Without a mod, the version class is set here (with a mod, in the mod's file):
# version = "1.2.3"
# version-class = "MyPackage/Classes/MyBuildManifest.uc"
```

Globs in a configuration file are relative to the file's directory (except in a
mod's file; see above). Globs
given as flags are relative to the current directory. They match without
regard to case, and `*` doesn't cross a `/` but `**` does. A glob that
matches a directory matches everything inside it, so `Engine` means the whole
`Engine` directory.

Flags take precedence over the file:

- `--select`, `--include` and `--exclude` replace the configured lists.
- `--extend-select` and `--ignore` add to them.
- `--strict` overrides `strict`.
- `--compiler` overrides `build.compiler`.
- `--target` overrides `build.target`.

An unknown key, an invalid glob or an unknown lint selector is an error
(exit code 2), reported with the file and the key.

`build.minimum-usagi-version` is the oldest usagi that may build the project,
as `MAJOR.MINOR.PATCH`. `usagi build` with an older one stops before building
anything (exit code 2), naming the version it needs. Only the numbers are
compared, so a prerelease counts as its release. With a mod, the game
directory's file and the mod's are each checked. A usagi from before this
setting refuses it too, as an unknown key.

### Mod configuration

Each mod can have its own configuration file, `<root>/<Mod>/usagi.toml` (or
`.usagi.toml`). It's used together with the configuration found as usual (the
game directory's): by `usagi build` for the mod being built, and by every
other command for the mod named in `build.mod`. So when `usagi` runs inside a
mod's folder (one with a `System/Default.ini`, in a folder with a
`System/UCC.exe`), it finds the game directory's file, not the mod's. A mod's
file takes every setting except `build.mod`, `build.root` and `build.ini`:

```toml
include = ["MyMod_*"]
strict = false

[lint]
ignore = ["N006"]

[build]
version = "1.2.3-beta"    # MAJOR.MINOR.PATCH[-PRERELEASE]
# Generate a class with `version` and the Git commit and branch at this path,
# relative to the game directory. Requires `version`.
version-class = "MyPackage/Classes/MyBuildManifest.uc"
wine = "wine"
```

The game directory's file then needs only:

```toml
[build]
mod = "MyMod"
```

`include`, `exclude`, `strict`, `jobs`, `lint.select`, the `format` settings, `build.wine`,
`build.compiler`, `build.target`, `build.progress`, `build.minimum-usagi-version` and `build.post-build-on-failure` in the mod's file replace the game directory's; `lint.extend-select`, `lint.ignore`,
`lint.per-path`, `build.locked`, `build.fonts`, `build.pre-build` and `build.post-build` are added to them. Globs in both files are
relative to the game directory. When building a mod, `version` and
`version-class` can only be set in its file, and `mod`, `root` and `ini` only
in the game directory's; either mistake is an error. Run `usagi` from the game
directory or below it, outside the mod folder, so that the game directory's
configuration is the one found.
