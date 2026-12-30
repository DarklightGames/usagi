# The runtime

A design for usagi's runtime: a library that loads a game's packages and
keeps their classes and objects in memory, lets a tool read and change
objects' properties, and saves packages again, as the SDK's level editor
does. A terminal UI (ratatui) is its first client, to try the API out as
it's built; a level editor follows. This is a plan; what's built so far is
step 1 of [Steps](#steps), and what [DEFAULTS.md](DEFAULTS.md) describes.

## Goals

- **Compiled packages are the only source of classes.** The SDK's editor
  builds its classes from `.u` files, not from source, and so does the
  runtime: source may be missing, or may not match what was compiled.
  Working out defaults from source (`SourceClasses` in `usagi-core`) stays
  with the lints.
- **Objects' own properties.** An object, such as an actor placed in a map,
  is its class's defaults with its own values on top. A tool sees each
  property with its type, flags, category and comment, and whether the
  value is the class's or the object's own; it can change a value or reset
  it to the class's.
- **Per-object config.** Objects of `perobjectconfig` classes also take
  values from their own `.ini` sections.
- **Saving packages.** Maps are packages (`.rom` in Red Orchestra and
  Killing Floor), so the runtime writes packages, as the editor does.
- **Any tool can use it.** A Rust API for our own SDK, and a stable,
  versioned JSON form of classes, objects and edits for any other tool.
- **Red Orchestra and Killing Floor first**, without shutting out other UE2
  games.

## Not goals, for now

- **Changing classes' defaults.** They're changed in source and compiled;
  the runtime never writes a class's defaults into a `.u`.
- **Running script.** `script.rs` decodes bytecode, but an interpreter, and
  the native functions the game's script calls, are a project of their own.
  The model shouldn't rule it out, but nothing waits on it.
- **Building geometry.** CSG and BSP rebuilding (`Editor/Src/UnBsp.cpp`,
  `UnCsg.cpp`) is a project of its own. Editing, adding and removing actors
  doesn't need it; a map's existing `Model`s are carried as they are.
- **Blender**, or any other particular tool.

## What the engine does

From the engine's source (UT2004 3369), as [DEFAULTS.md](DEFAULTS.md) does
for classes. The runtime follows these.

### An object's values

When an object is created (`StaticConstructObject`, `Core/Src/UnObj.cpp`):

1. Its properties are its class's defaults (`InitProperties`). A class's
   defaults in memory aren't only what its package holds: when a `config`
   class loads, its default object reads its `.ini` values (`LoadConfig`)
   and its localized values (`LoadLocalized`), in `UClass::Serialize`
   (`Core/Src/UnClass.cpp`), and its subclasses inherit them.
2. If its class is `perobjectconfig`, the object reads its own config
   (`LoadConfig`, `LoadLocalized`).
3. An object loaded from a package then reads its tagged properties
   (`UObject::Serialize`, after its state frame if it has one), each
   replacing an element, as a class's do.

So an object's value is, from the bottom: zero, the class's defaults (from
its package, then the class's config and localization), the object's own
config, then its own tags.

### Saving an object

`UObject::Serialize` writes an object's tagged properties against its
class's defaults *as they are in memory* (`SerializeTaggedProperties` with
the class as `DefaultsClass`): an element is written when it differs from
the class's, by the rules in [DEFAULTS.md](DEFAULTS.md#saving-a-class).
Native properties are never written, transient ones never to a file, and
deprecated ones never when saving (`UProperty::ShouldSerializeValue`,
`Core/Inc/UnType.h`).

Since the class's defaults include its `.ini` values, what a saved map holds
depends on the `.ini` files the editor had loaded: an actor's `config`
property that matches the editor's `.ini` isn't saved, and gets whatever the
game's `.ini` says when it loads. To save what the editor would, the runtime
loads the same `.ini` files.

### Config

`LoadConfig` and `SaveConfig` (`Core/Src/UnObj.cpp`), for an object of class
`C`:

- **Which file:** the class's config name (`config(User)` is `User.ini`;
  `System`, the default, is the game's main `.ini`). A `perobjectconfig`
  object whose outer isn't the transient package uses its outer's name
  instead (its outer's outer, if it has one and the class is within
  `Object`).
- **Which section:** `[Package.C]`, or for a `globalconfig` property the
  class that declares it. A `perobjectconfig` object's section is
  `[ObjectName C]`, or `[ObjectName]` if `C` is native.
- **Which properties:** every `config` property of `C`, inherited ones
  included; a `globalconfig` one also when loading a subclass of the class
  that declares it.
- **Keys:** a dynamic array is its key repeated, one element each; a static
  array's elements are `Key[i]`. Values are read as `ImportText` reads them
  (`usagi_runtime::import`), and written as `ExportTextItem` writes them.
- **Saving** writes every `config` property of the class, inherited ones
  included, into the class's section, replacing the keys that were there.

### Saving a package

`UObject::SavePackage` (`Core/Src/UnObj.cpp`):

1. Tags the objects to export: those inside the package that are reachable
   from what's being saved (`FArchiveSaveTagExports`), and the objects they
   refer to outside it as imports (`FArchiveSaveTagImports`).
2. Writes a summary. A *conformal* save (against an earlier version of the
   package) keeps its GUID and generations; otherwise the GUID is new. A
   generation is added for this save.
3. Builds the name table from the names the tagged objects use, sorted by
   use (keeping a conformal save's earlier names first, in their order),
   then the import table and the export table, each sorted by use.
4. Writes each export's data with `Serialize`, then the tables, then
   rewrites the summary with their offsets.

The bytes depend on the order the engine walks its objects, so a package
saved by usagi won't match one saved by the editor byte for byte. What has
to match is what the engine reads from it.

## The model

### A session

A **session** owns everything one tool works with: the game's `Paths` and
`.ini` files, the packages it has loaded, their classes and objects, and
what has changed. Packages load when something refers to them, as the
engine loads them. A session is the runtime's whole public face; nothing
borrows from outside it.

### Classes

A class, read from its package:

- its path, superclass, `within` class, flags (`Config`, `PerObjectConfig`,
  `Abstract`, `Placeable`, `Native`, ...), config name and hidden
  categories;
- its layout (`Layout`), with each property's category, its comment
  (`CPF_CommentString`), the class that declares it, and for an object or
  class property, the class it holds and a class property's meta class
  (what an editor offers to pick from). `var()` properties (`CPF_Edit`)
  are the ones the editor's property window shows;
- its enums and structs, by the same layouts;
- its subclasses, from an index of every class in every script package
  on the game's `Paths` (`ClassIndex`; only each class's name and
  superclass are read to build it);
- its defaults: from its package (`Defaults` over the packages, as now),
  then its config and localization.

A class the engine declares in C++ alone, which no package exports
(`Engine.StaticMesh`), has its layout and defaults from `usagi-pkg`'s table
of them (`NATIVE_CLASSES`): `CompiledClasses::native_layout` and
`native_defaults`, its superclass's defaults with those its
`StaticConstructor` sets. *Done.* Tags no declaration reads have values
worked out from the tags alone (`tag_values`), to show what's stored. The
other way, `changed_tags` makes the tags that save a class's or object's
values against its parent's (bytes, integers, floats, bools, names,
strings, and `Color`, `Vector` and `Rotator`; the rest is refused), for
writing them with `usagi-pkg`'s `write_properties`.

A class's path, superclass, `within` class, flags, config name and hidden
categories are its `ClassInfo` (`CompiledClasses::class_info`). An object
or class property's classes are paths as the package's tables name them, so
reading a layout loads no other package for them.

A class's functions are read by `CompiledClasses::find_functions` (by name,
through its superclasses, nearest first; an operator by its symbol, with its
overloads) and `find_state_functions`: each a `usagi_pkg::FunctionDecl` with
its parameters, return value, flags, native number and operator precedence,
which a compiler checks calls against. `CompiledClasses::operators` gives the
operators a class can use as an `OperatorTable`, in the order UCC looks at
them (the class's own, then each superclass's), each with its symbol, kind
(binary, prefix or postfix), precedence and overloads; `precedence` is that
of the last overload, as UCC takes it. `conversion` is UCC's table of the
conversions between base types (`GConversions`): which exist, which it makes
without a cast, and which truncate. The compiler and the type-checking lints
(C025, S024) both read it.

### Objects

An object is a class, a name, an outer and its values. Each element of each
value comes from a **layer**:

| Layer | Where from |
|---|---|
| `Default` | The class's defaults, as in memory (package, config and localization). |
| `Config` | The object's own `.ini` section (which file and section). |
| `Own` | The object's own tags, or an edit. |

Resetting a property removes its `Own` layer. Saving the object writes the
elements whose value differs from `Default`'s (`Values::changes` against the
class's defaults), so an element set back to its class's value is no longer
saved, as in the editor.

Objects are addressed by **handles** inside a session (an index into the
session's objects), since a map's objects refer to each other. Outside a
session, an object is its path (`Class'Package.Group.Name'`), which is
stable.

### Edits and change

An edit sets one element of one property of one object, from a value or
from text (read by `usagi_runtime::import`, as UnrealEd reads what's typed
into its property window), or resets it. The session records which objects
and packages have changed.

When a class's inputs change (an `.ini` file is edited, or a package is
reloaded), its defaults are dropped and worked out again, with its
subclasses' and its objects' `Default` layers. `Defaults::forget` drops one
class and what was worked out from it; the session also needs to know which
classes read which `.ini` sections, so that editing one drops only those.

## Writing packages

`usagi-pkg` reads every part of a package; writing is the same parts in
reverse, and `archive.rs` already writes native data (`Saver`). What's new:

- **Tables and summary:** the name, import and export tables, the summary,
  generations and GUID, with offsets filled in afterwards, as the engine
  does.
- **Tagged properties:** an object's changed elements as tags
  (`FPropertyTag`), the reverse of [Tagged properties](PACKAGE_FORMAT.md#tagged-properties),
  including how the engine writes bools, arrays, structs and the size of
  each value.
- **Native data, by class.** Objects whose native data the runtime models
  are written from their model. Every other object's native data is
  carried as bytes. Native data can hold object references (compact
  indices into the package's tables) and absolute file offsets, so carrying
  it is only safe when the tables don't change under it; the classes a map
  needs (`Level`, `Model`, `Polys`, `Brush`, the actors' own native data,
  ...) have to be modelled before objects can be added or removed freely.
- **The state frame** of objects that have one (`RF_HasStack`).

**The check:** load a package, save it, and load what was saved: every
object should have the same values and the same native data. On a copy of
the corpus, every map and `.u` should round-trip this way, and the SDK
should open what was saved. Byte-for-byte equality isn't the goal (see
[Saving a package](#saving-a-package)).

## Interfaces

### The Rust API

The runtime's public API is non-generic and owns its data: a session, and
handles to its classes and objects, with errors as values. Reading
borrows the session and changing it takes `&mut`, so an editor's undo,
redraw and save see one state. Each edit returns what it changed, and the
session can list the changes since a revision, for redrawing.
`Layout`, `Value`, `Values` and `Defaults` stay public underneath it, for
tools that want them.

### JSON

A versioned form of everything the API gives, for files, copy and paste,
and tools in other languages. Every document carries its format version.

- **Classes:** a class's path, superclass, flags, config name, hidden
  categories and properties (name, type, array size, flags, category,
  comment, declaring class), with the enums and structs they use.
- **Objects:** an object's path, class and values. Each element gives its
  value, its layer, and its text as UnrealEd shows it.
- **Values** are typed by the class, so they're plain JSON: numbers, bools
  and strings; an enum value by name; an object reference as its path (or
  `null` for `None`); a struct as an object keyed by member; an array as an
  array. A value JSON can't hold exactly (a float that's not finite) and an
  unknown one have `"unknown": true` and their text in place of a value.
- **Types** name what an editor needs for a picker: an object property's
  class, an enum's values, a struct's members.
- **Edits:** `{object, property, index, value}` or `{..., text}`, or a
  reset; the answer says what changed.

A tool can always read and write a value as text, so values of types the
runtime doesn't model yet still pass through unchanged.

## Crates

*Done (step 1).* `usagi-object` became `usagi-runtime`, which depends on
`usagi-pkg` rather than the other way round:

- **`usagi-runtime`** holds the data model (layouts, values, defaults, text,
  localization), and now the packages' `ClassSource` (`CompiledClasses`,
  which owns the layout and enum caches that `Packages` used to hold),
  `dump_int`, a package's cache records (`ucl`), `ClassInfo` and `ClassIndex`. Sessions, config and JSON
  (behind a `serde` feature, as `usagi-pkg` has) are to come here.
- **`usagi-pkg` stays the package format**: reading packages, and later
  writing them. For the runtime it made public what it uses: a struct's own
  declarations (`own_properties`), its superclass (`superclass`), where an
  export's native data starts (`native_start`), and the package files on its
  search paths (`available`).
- **`usagi-core` depends on `usagi-runtime`** for R019's model, and so on
  `usagi-pkg`, which costs it `flate2` and `memmap2`. In return, the
  packages' `ClassLibrary` (so that `usagi lint` can use a game's packages
  for classes the source lacks; see [DEFAULTS.md](DEFAULTS.md#next)) can
  live in the runtime and be used by the lints directly.
- **`usagi-tui`**, a terminal UI built with ratatui, is the runtime's first
  client: its own crate and binary, so that ratatui stays out of the CLI. It
  opens a game directory and is read-only: a package browser, objects'
  properties, a class browser and asset previews. *Built:* see
  [TUI.md](TUI.md). For it, finding a game's folders and `Paths`
  (`Game`) and reading `.ini` files (`ini`) moved into the runtime from the
  CLI.

The published crates are `usagi-pkg`, `usagi-runtime` (in place of
`usagi-object`), `usagi-core`, `usagi-io` and
`usagi-cli`.

## Games

What differs between games (package versions, licensee quirks, where their
`.ini` and `.int` files are, how `Paths` are found) belongs in one profile
per game, so that supporting another game is a new profile rather than
changes throughout. Red Orchestra and Killing Floor (both UE2.5) are the
first two, and the corpus for every check.

## Steps

1. **Rearrange the crates** as in [Crates](#crates), with the class and
   property metadata passed on into the layout, and the subclass index.
   *Done.*
2. **Write packages**, until every map and `.u` of Red Orchestra and
   Killing Floor round-trips (see [Writing packages](#writing-packages)).
   This is the riskiest step, and everything after it saves through it.
3. **Sessions and objects:** open a map, list its objects with their
   classes and values, and each element's layer; config and localization
   for classes and `perobjectconfig` objects.
4. **Edit and save:** change, reset and save actors' properties; check by
   loading the result in usagi and, on a copy, in the SDK.
5. **JSON**, and CLI commands that print classes and objects with it.
6. **Adding and removing objects**, with the native data that needs.

## Open questions

- **Which `.ini` files does a session load?** To save what the SDK would,
  the ones it would load: the game's, or a mod's (`-mod=`), as
  `usagi build` already works out. A tool might want to choose.
- **Subobjects** (`begin object` in `defaultproperties`, and objects inside
  a map's actors): are they shown as their own objects, or inside their
  owner's values?
- **Undo:** in the session (every edit can be undone), or left to each tool.
- **Reading packages the runtime can't save:** an object whose native data
  isn't modelled can still be edited and saved by carrying its bytes, until
  the tables change. Whether to refuse such a save or only warn is open.
