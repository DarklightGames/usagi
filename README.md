![build status](https://github.com/DarklightGames/usagi/actions/workflows/rust.yml/badge.svg)

<p align="center">
  <img src="https://raw.githubusercontent.com/DarklightGames/usagi/main/docs/images/usagi-logo.svg" alt="usagi" width="200">
</p>

# usagi

`usagi` is a fast linter, build tool and toolkit for [**U**nreal**S**cript](https://unreal.fandom.com/wiki/UnrealScript), the
scripting language of Unreal Engine 2.

# Components

| Component | Crate | Responsibilities |
|-----------|-------|------------------|
| Library | [`usagi-core`](crates/usagi-core) | Reads UnrealScript source files and turns them into a syntax tree, then analyses that tree to find problems and suggest fixes. Other tools can build on it. |
| Packages | [`usagi-pkg`](crates/usagi-pkg) | Reads Unreal package files (`.u`, `.utx`, `.ut2`, ...) and their `.uz2` compressed form. It reads the summary, the name, import and export tables, and objects' properties, and can change a package's flags. |
| Runtime | [`usagi-runtime`](crates/usagi-runtime) | Classes and objects from compiled packages, for tools such as an SDK: class and struct layouts with each property's type, category and comment, which classes extend which, values compared as the engine compares them, classes' default properties worked out through their superclasses, and values as T3D text. |
| Export | [`usagi-io`](crates/usagi-io) | Writes package data to common file formats: sounds as WAV so far. |
| TUI | [`usagi-tui`](crates/usagi-tui) | A terminal UI for browsing a game's packages and classes: objects' properties, class trees, package tables, texture previews and sounds. See [docs/TUI.md](docs/TUI.md). |
| Merge tool | [`usagi-merge`](crates/usagi-merge) | Merges two versions of a package changed on two branches object by object, as git's mergetool: whole groups (a map's geometry, its gameplay actors) from one side at once, and a few objects from the other. See [docs/MERGE.md](docs/MERGE.md). |
| CLI | [`usagi-cli`](crates/usagi-cli) | The `usagi` command. Finds your files, reads `usagi.toml`, runs the library over them, prints the problems it finds and applies fixes when you ask it to. Also builds packages, for a mod or the game itself: it works out which are out of date and compiles them with UCC, and shows what's in package files. |

> usagi is still young. Linting, parsing and building work today; a code
> formatter and other tools are planned.

## Installation

Download `usagi` for Linux or Windows from the
[Releases](https://github.com/DarklightGames/usagi/releases) page, or install
it from [crates.io](https://crates.io/crates/usagi-cli) with
[Rust](https://rustup.rs):

```sh
cargo install usagi-cli
```

The parser and lints are also available as a library,
[`usagi-core`](https://crates.io/crates/usagi-core), the package reader as
[`usagi-pkg`](https://crates.io/crates/usagi-pkg), classes, objects and their defaults as
[`usagi-runtime`](https://crates.io/crates/usagi-runtime),
and exporting package data to file formats as
[`usagi-io`](https://crates.io/crates/usagi-io).

## Getting started

Run usagi from the root of your source tree:

```sh
usagi lint              # check every .uc file under the current directory
usagi lint --fix        # apply safe fixes, then report what's left
usagi lint --diff       # preview the fixes without changing any file
usagi lint rule S003    # explain what a lint means
usagi lint rule --all   # list every lint
```

To keep your settings with your project, add a `usagi.toml`:

```toml
exclude = ["Engine", "UnrealGame"]

[lint]
ignore = ["naming"]
```

## Building

`usagi build` compiles packages with UCC, the UE2 command-line tool (run
under [Wine](https://www.winehq.org) on Linux). It only rebuilds the packages
whose sources changed and the packages after them, and it parses the sources
first, so syntax errors are caught before UCC runs. The packages are the
`EditPackages` in the INI that UCC reads.

To build the game's own packages, name the INI, and lock the packages that
must never be rebuilt:

```toml
[build]
ini = "MyGame.ini"
locked = ["Core", "Engine"]
```

To build a mod instead, point the game directory's `usagi.toml` at it. Locking
everything keeps the game's packages in `System` safe; the mod's own packages
still build:

```toml
[build]
mod = "MyMod"
locked = ["*"]
```

and keep the mod's own settings in `MyMod/usagi.toml`:

```toml
include = ["MyMod_*"]

[build]
version = "1.0.0"
version-class = "MyMod_Engine/Classes/MyModVersion.uc"   # optional
```

The compiled packages and localization files go into the mod's `System`
folder. Then, from the game directory:

```sh
usagi build             # compile what changed
usagi build --dumpint   # also export localization (.int) files
usagi build --clean     # rebuild everything
```

## Documentation

- [CLI reference](docs/CLI.md) — every command, flag and setting, including
  [`usagi build`](docs/CLI.md#usagi-build), [locked packages](docs/CLI.md#locked-packages)
  and [mod configuration](docs/CLI.md#mod-configuration)
- [Lints](docs/STATIC_ANALYSIS.md) — what usagi checks and how to choose which lints run
- [Project analysis](docs/PROJECT_ANALYSIS.md) — how usagi indexes classes across a project, for `usagi graph` and the lints that look at other classes
- [Legacy code](docs/PERMISSIVE_PARSING.md) — how usagi handles code that relies on old compiler leniency

## License

See [LICENSE](LICENSE).
