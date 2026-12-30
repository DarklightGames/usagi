# An UnrealScript compiler (design)

A design for compiling UnrealScript to UE2 packages (`.u` files) without UCC.
**Nothing here is implemented yet.** It builds on what usagi already has:
the parser, AST and symbol table in `usagi-core`, and in `usagi-pkg`, the
native data of classes, states, functions, structs and property declarations,
and their bytecode, read and written by one function per type (see
[PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#native-data) and
[ASSET_PIPELINE.md](ASSET_PIPELINE.md)).

## Why

- Building without Wine, and much faster than UCC.
- Better error messages than UCC's, from the same front end as the linter.
- A compiler checked against UCC is the strongest test of usagi's
  understanding of the language and the format.

## What compiling produces

A `.u` package that the engine loads as if UCC had made it:

- For each class, its exports: the class, and its fields (its properties,
  functions with their parameters and locals, states, structs, enums and
  constants), each a `UField` linked to the next through `Next`, the first
  being the class's `Children`; and its source as a `TextBuffer`.
- Each function's and state's bytecode, with jump and skip offsets in
  memory, where object references and names take 4 bytes
  ([Bytecode](PACKAGE_FORMAT.md#bytecode)).
- Each class's default properties, as tagged properties: only those that
  differ from the superclass's defaults.
- The name, import and export tables and the summary, laid out as
  `UObject::SavePackage` writes them.

## The parts

### 1. Writing packages

`usagi-pkg` can write native data (`Saver`), but not whole packages: the
summary, name table, import and export tables, and tagged properties. This
comes first, and can be tested on its own: reading every package in a game
and writing it again must give the same bytes (or, where the engine's
choices aren't reproducible, a package that reads the same).

### 2. Default properties

Parsing `defaultproperties` (with the `t3d` crate), checking each value
against its property's declaration, and writing the values that differ from
the superclass's defaults. This needs the inherited defaults (see
[WISHLIST.md](WISHLIST.md#packages)), but no bytecode. It's useful on its own:
a class whose code doesn't change could be rebuilt with new defaults.

### 3. Declarations

Classes, structs, enums, constants, properties and function signatures:
their flags (`CPF_`, `FUNC_`, `CLASS_`, `STRUCT_`), `ArrayDim`, `Category`,
replication offsets, `ClassWithin`, `ClassConfigName`, `HideCategories`,
`Dependencies` and `PackageImports`. Declarations from other packages come
from their `.u` files, through `Packages`, as they do for reading properties.

### 4. Semantic analysis

Most of the work, and what the linter's symbol table grows into:

- Types: every expression's type, and the implicit conversions UCC inserts
  as `EX_PrimitiveCast` (`ECastToken`).
- Operators: each is a function chosen by its operands' types (overloads,
  and their precedence and the conversions they allow), called by its
  number (`iNative`) if it's native, and otherwise like any function. They
  are read from the declarations, not from a table. UCC looks an operator
  up by its **friendly name** (`==`, `Dot`) among the functions of the
  class and then its superclasses, takes the precedence of the **last**
  overload it finds, whatever the operands' types are (`-=` is declared at
  45 for strings and 34 for the rest, and the 34 is found last), and
  resolves the overload by `ConversionCost`. The export is named by a
  signature (`EqualEqual_IntInt`, `Subtract_PreFloat`: `CppTags` spells
  the symbol out). Operators are lexed as a single punctuation character,
  one of nineteen pairs or `>>>`, or an identifier; an arbitrary symbol such
  as `+++` is not one. Games declare overloads of the usual symbols in
  script (`==` for `MapItem`, `+=` for `array<string>`). What's built:
  `usagi_pkg::Packages::find_functions` and `usagi_runtime::OperatorTable`
  (`CompiledClasses::operators`) read them from compiled classes in UCC's
  order, and the parser groups expressions by a `usagi_core::Precedences`
  made from one (`parse_program_with_precedences`), the stock `Object`
  table otherwise. The table doesn't vary with the class: UCC takes the last overload,
  which is in the farthest superclass, so for an operator `Object`
  declares it's `Object`'s (all 2,505 classes in UT2004 give the same table
  as `Object`). So `usagi parse`, `lint` and `build` use the one of the
  game's compiled `Object` (`config::game_precedences`). The formatter uses it too
  (`FormatOptions::precedences`). Outside a game the hard-coded stock table
  still stands in, to be reconciled (see [WISHLIST.md](WISHLIST.md#operator-precedences)). Not yet: operators that only a class below `Object`
  declares, whether compiled or in source, which would need the class's
  chain.
- Functions: whether a call is virtual (`EX_VirtualFunction`, by name),
  final (`EX_FinalFunction`, by reference), global, a delegate, or native by
  number; optional and `out` parameters; `super` and `Class.static`.
- Contexts: `a.b` (`EX_Context`, with its skip size and the size to zero),
  `default.` and `static.` (`EX_ClassContext`, `EX_DefaultVariable`).
- Variables: local, instance, default, bool (`EX_BoolVariable` and its
  mask), struct members, static and dynamic array elements, and array
  methods.

### 5. Code generation

The bytecode for each statement and expression: assignments (`EX_Let`,
`EX_LetBool`, `EX_LetDelegate`), control flow (`EX_JumpIfNot`, `EX_Jump`,
`switch` as `EX_Switch` and a chain of `EX_Case`), `foreach`
(`EX_Iterator`), `assert`, state code with its labels (`EX_LabelTable`,
4-byte aligned, and `LabelTableOffset`), `goto`, `stop`, `return`, and
`EX_EndOfScript` at the end. Offsets are in memory, so code is laid out
with each expression's size in memory, which `Script` already works out.

### 6. Matching UCC

Where the engine depends on UCC's choices, the compiler must make the same
ones: names and flags, the order of fields, `FriendlyName`, `ClassGuid`,
the dependencies' `ScriptTextCRC`, and when `EX_DebugInfo` is written.
Where it doesn't, the compiler can differ, but the closer it is, the easier
it is to test. Where it does differ, [UCC_DIFFERENCES.md](UCC_DIFFERENCES.md)
lists it.

It writes 3369's code, unless told to write another build's (`Target`, on
`Make`, `Builder` and `Env`; `usagi build --target`). Where they differ:

- **`foreach` through an object context (3374).** 3369 compiles
  `foreach A.AllActors(...)` as `EX_Iterator`, then `EX_Context` with a
  skip over the call alone. When `A` is `None`, the context skips the call
  (`UObject::execContext`, `Core/Src/UnCorSc.cpp`), and the interpreter
  goes on into the iterator's end offset, which the call would have read
  (`PRE_ITERATOR`), as if it were code. OldUnreal's 3374 skips the whole
  loop instead: the context around the iterator's call, and every context
  in the object it's called on, at any depth (in a function's argument or
  an array's index there too, and `EX_ClassContext`s), skip to just past
  the loop's `EX_IteratorPop`. Contexts in the iterator's own arguments
  keep their skip, and so does one through `Outer` that UCC adds by itself
  in a class `within` another (`EmitOuterContext`, always 5), though not
  one written out (`Outer.A`). Only the skips change: the result's size,
  the iterator's end offset and the loop's code are as 3369's. Worked out
  from 3374's packages and a test package its UCC compiled, whose code
  usagi's matches; a package compiled this way runs the same on 3369.
  `skip_loop` (`compile.rs`) does it once the loop is laid out, telling
  UCC's `Outer` contexts apart by a skip they're given meanwhile.

Once the packages are compiled, `usagi build` records them in the game's
cache (`.ucl` files), as `ucc make` does
(`UCacheManager::CreatePackageEntry`, `Engine/Src/UnCacheManager.cpp`):
`usagi_runtime::ucl` makes the records from the compiled packages. `ucc make`
loads classes without their config or localization, so the records hold just
what the packages do. What the source doesn't say:

- A package is recorded in `CacheRecords.ucl` if a class in
  `Engine.CacheManager`'s `DefaultContent` has a path that starts with its
  name. 3369's source compares the file's name (`XGame.u`), but the UCCs
  of Red Orchestra and of OldUnreal's UT2004 compare the package's, so
  `XGame` and even `UTV` are recorded there.
- Descriptions registered in `.int` files aren't used: only the game reads
  them (`InitRegObjects`).

The check: from the packages UCC compiled, the records of Darkest Hour (747),
of six of Red Orchestra's packages (138) and of a test package with the
corner cases (11) are UCC's byte for byte.

### 7. `#exec` commands

A class's `#exec`, `#AlwaysExec` and `#ForceExec` lines are commands to
UCC's editor, which it runs as it parses the class when it makes the
package from scratch, as `ucc make` does (`FScriptCompiler::CompileDirective`,
`Editor/Src/UnScrCom.cpp:3730`). Most import an asset into the package being
compiled. `src/exec.rs` reads them as UCC does:

- A line is a directive the lexer finds, so one in a comment or a string
  isn't taken. Its command runs to a `//` or `/*` comment (`GetRawToken`).
- The command is the one `UEditorEngine::SafeExec` (`Editor/Src/UnEdSrv.cpp:387`)
  would run, with its aliases: `OBJ LOAD` is `LOAD`; `AUDIO IMPORT` is the
  `NEW SOUND` line it builds (the file written back unquoted, `GROUP=`
  appended to the package); `FONT IMPORT` is `NEW FONTFACTORY`; `OBJ IMPORT
  TYPE=` is `NEW STANDALONE`; `DECAANIM` and `DECAMESH` are `ANIM` and `MESH`
  (`NODECA` is 1).
- Arguments are found as `Parse` finds them (`Core/Src/UnMisc.cpp`): a key
  in any case, anywhere in the line but only at the start of a word
  (`FILE=` isn't found in `ANIVFILE=`); a quoted value runs to the closing
  quote, with `\\` and `\"` escaped, any other to a space, tab or comma.
  `NEW` takes the object's name from the file's when it has no `NAME=`.

A class's commands run in order, after its superclass's declarations and
before its own (`Builder::run_execs`, `src/build/execs.rs`), as UCC's
first pass meets them, so the code and defaults of the package can name what
they make. A file is found from the package's folder (`<game>/<Package>`,
UCC's current folder as it compiles the class, `UnScrCom.cpp:6638`), each
part of its path in any case, as Windows finds it.

- `NEW SOUND` (and `AUDIO IMPORT`) makes a `Sound`, as `USoundFactory`
  does (`Editor/Src/UnEdFact.cpp:1754`): its data is the `.wav` or `.mp3`
  file's bytes and its file type the file's extension, spelled as the first
  package loaded that has the name spells it (UCC wrote `WAV` for Darkest
  Hour's `.wav`). From licensee version 2, its `Likelihood` is 1, as in
  Darkest Hour's packages (Red Orchestra's `USound` isn't in the engine's
  source). Its flags are the command's (`RF_Public|RF_Standalone` unless it
  says `PUBLIC` or `PRIVATE`) and `RF_LoadForClient|RF_LoadForServer|
  RF_LoadForEdit`. `GROUP=` makes the group in the package. Built this way,
  `DH_AdminMenuMutator.Klaxon` is the same as UCC's.
- A command that `SafeExec` runs nothing for (`STATICMESH SETPROJECTION`,
  `MESHMAP NEW`, or `OBJ LOAD` with no `FILE=`) is ignored with a warning,
  as UCC ignores it.
- `OBJ LOAD FILE=... PACKAGE=<this package>` puts every object of the file
  in this package, as `LoadPackage` loads a file into a package of another
  name (`UnEdSrv.cpp:501`; see `PackageEditor::merge` in
  [PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#changing-a-package)): each keeps
  its path (`Group.Name`) and its data, and a group that's here already is
  used. The file is found as `appFindPackageFile` finds it
  (`Core/Src/UnMisc.cpp:1868`): as named, from the package's folder, and
  else by its name among the game's packages. Killing Floor's KFTurbo
  merges its textures and meshes this way. A package of one class that
  merges `KFTurboHUD.utx` has all 1,183 of its objects, each the same as in
  the file (`pkg diff` shows only the class's own objects added). Loading
  the same file again, as several classes of a mod may, does nothing (UCC
  resets the loader after each load, so it loads the same objects back in
  place); a different file with an object already here is an error. The
  file's own package isn't loaded as a package of its own, so a bare name in
  code finds its objects only in this package. Loading
  into a group (`PACKAGE=<this package>.Group`) is an error, as not yet
  supported.
- Any other `OBJ LOAD FILE=` is ignored with a warning, as packages are
  found without it, but the package it loads is noted: a bare name in code
  finds objects in it.
- `TEXTURE IMPORT` (`UnEdSrv.cpp:532`) makes a `Texture` as UnrealEd
  does, with `usagi_io::texture_factory` and `editor_texture` (see
  [ASSET_PIPELINE.md](ASSET_PIPELINE.md)): from a PCX, BMP or TGA file, a
  power of two on each side. Its options are read as `Parse` reads them:
  `MIPS=` (on unless off), `MASKED=`, `ALPHA=`/`ALPHATEXTURE=`,
  `MODULATED=`, `ADDITIVE=`, `LODSET=` (set whenever the key is there, as a
  number), `NORMALLOD=`, `DXT=` (1, 3, or else 5), `UCLAMPMODE=` and
  `VCLAMPMODE=` (`CLAMP` or `WRAP`, else left), `GROUP=` and `NAME=` (else
  the file's name, to its first dot); `TexFlags=` is read and unused, as
  in UCC. With no `FILE=`, or a package of `None`, UCC warns "Missing file
  or name" and makes nothing; so does usagi, with a warning. Its saved
  properties are those that differ from `Engine.Texture`'s defaults, the
  enum values taken from the game's declarations by name (`TEXF_DXT5`,
  `TC_Clamp`). Its flags are `RF_Public|RF_Standalone` and the package's.
  A `P8` texture (an 8-bit PCX or BMP) has a `Palette` export in the same
  place, with `RF_Public` only, named as `MakeUniqueObjectName` names it,
  `Palette` and a count kept for the whole run (UCC's `ClassUnique`):
  each `P8` import takes two numbers, as the texture's `PostLoad` makes a
  grey palette that nothing keeps, a PCX's after its own (so its palette
  has the second number, as all of Killing Floor's `Engine` palettes are
  odd) and a BMP's before (the first); a number whose name is taken there
  is passed over. The count goes on from package to package in the order
  they're compiled (`Make` works out how many each package's lines make
  from their files, whether the package is built or taken from the cache,
  and the count it starts at is part of its key), so it's UCC's for the
  same set of packages rebuilt. A palette with the same colours as one
  made before in the same place is that one (`ReplaceWithExisting`): no
  new export. Imported again this way from UT2004's files, Killing
  Floor's `Engine` textures `S_Camera`, `S_Actor`, `S_Interp`,
  `DefaultTexture` (`P8`, 8 mipmaps), `LargeVertex` and
  `WhiteSquareTexture` have the same mipmaps, palettes, `MipZero` and
  `MaxColor` as in its `Engine.u`; a DXT one's blocks differ, as the
  encoder isn't nvDXT (see ASSET_PIPELINE.md). Errors, as not yet
  supported: `NEXT=`, `ALPHATRICK=`, a name that makes animation frames
  (`Name_A01` next to `Name_A00` or `Name_A02`, which the factory links
  through `AnimNext`), an 8-bit BMP with alpha in its palette (which the
  factory marks in the texture's object flags), `DXT=` with `MODULATED=`
  or `ADDITIVE=` (nvDXT's border and fade), and importing over a texture
  already there (UCC keeps some of the old one's properties).
- `NEW TrueTypeFontFactory` (`Editor/Src/TTFontImport.cpp`) makes a
  `Font`, with `usagi_io::true_type_font`. The factory's properties are
  set from the rest of the line as `UObject::ParseParms` sets them: each
  `Name=` found as `Parse` finds it, read by the property's type (an int
  only from a sign or digit, a bool only from `1`/`True`/`0`/`False`), with
  the factory's defaults otherwise (`MS Sans Serif`, `Height=16`,
  `USize`/`VSize` 256, `XPad`/`YPad` 1, `Style=400`, `Compression=5`).
  The font file is found by `FontName`, as a family or full name, nearest
  the `Style` weight and `Italic`, first in `build.fonts` and then the
  system's fonts (see [CLI.md](CLI.md)); a variable font's named instances
  are families of their own, as GDI lists them. A font that isn't found is
  an error, and so is one with no fonts given (`Builder::with_fonts`).
  The characters (`Chars`, or `UnicodeRange` as hex ranges with anything
  else skipped, so an en dash in `3000–303F` adds nothing, as in UCC; or
  all 256; and with `Path` and `Wildcard`, every character of the files in
  folder `Path`, found from the package's folder as `#exec` files are, that
  `Wildcard` matches, read as `appLoadFileToString` reads them: UTF-16
  after a byte-order mark, otherwise a byte each), the case remap of a letter missing its other case, the
  `CharRemap` of characters past 255, the row and page layout, the boxes
  (`XPad`, `YPad`, `ExtendBox*`, `Kerning`) and the pixels (anti-aliased
  white with the drop shadow in alpha, or masked) are the factory's,
  including its quirks: a character that starts a new page doesn't count
  towards that row's height, and a page taller than `VSize` reads white
  below GDI's bitmap (`CLR_INVALID`), as a negative `DropShadowX` reads
  the shadow of the page's right column from right of it. The glyphs are drawn by usagi
  (skrifa's hinting, zeno's rasterizer), the same on every system, at
  `Height*96/72` pixels: their shapes aren't bit for bit GDI's. As GDI
  does, a control character (below space, `DEL`, and `0x80` to `0x9F`)
  is drawn as nothing in a cell as wide as its glyph's advance (the font's
  `.notdef`, when it doesn't map the character), so a `Chr(4)` in text
  stays invisible; other characters the font doesn't map are `.notdef`. And
  nothing is drawn above a character's box, where it would bleed into the
  row above (see [UCC_DIFFERENCES.md](UCC_DIFFERENCES.md)). The `Font`
  has the line's flags (`RF_Public|RF_Standalone`) and the package's; its
  pages, `<Font>_PageA` on (`_PageAA` from the 27th), are `Texture`s
  inside it with the package's flags only, as in the fonts UCC saved
  (`ROFontsTwo.utx`), `RGBA8` with one mipmap (or `DXT` by `Compression`,
  with every mipmap, or only the first with usagi's own `Mipmaps=False`;
  see [UCC_DIFFERENCES.md](UCC_DIFFERENCES.md)), `LODSET_None` by name. The package's key includes the bytes of each font
  file drawn from, and of each file its characters are read from. A `Path`
  and `Wildcard` that match no files are an error (UCC draws the font
  without them). Errors, as not yet supported: `Underline`, and sizes that
  aren't powers of two.
- Any other command is an error naming it (`MESH IMPORT`,
  `NEW StaticMesh`): the package would be missing what it makes.
  So is an object made in another package (`PACKAGE=Other`), which UCC
  makes but doesn't save, a file that isn't there, and a name used twice.

#### Commands left to do

What `SafeExec` runs that usagi doesn't yet, with how many lines of
UT2004's source use each. The mods checked so far (Darkest Hour, Red
Orchestra, KFTurbo) need none of them, since they import meshes in UnrealEd
and load the package; these matter for building packages like UT2004's own.

| Command | Makes / does | File | UT2004 lines |
|---|---|---|---|
| `NEW STATICMESH` | `StaticMesh`, through `UStaticMeshFactory` (`Editor/Src/UnStaticMesh.cpp:409`) | `.ase` or `.t3d` | 2 |
| `STATICMESH IMPORT` | `StaticMesh`, through `CreateStaticMeshFromLWO` (`Editor/Src/UnEdSrvExecImporters.cpp:385`) | `.lwo` only; UCC warns on anything else | 43 |
| `MESH MODELIMPORT` | `SkeletalMesh` | `.psk` | 1 (+1 `DECAMESH`) |
| `ANIM IMPORT` | `MeshAnimation` | `.psa` | 1 (+1 `DECAANIM`) |
| `ANIM SEQUENCE`, `NOTIFY`, `DIGEST` | the animation's sequences and their compression | | some of the `SEQUENCE`/`NOTIFY` lines below |
| `MESH IMPORT` | `VertMesh` | `_a.3d` and `_d.3d` | 24 |
| `MESH SEQUENCE`, `NOTIFY`, `ORIGIN`, `SCALE`, `SETTEXTURE`, `LODPARAMS`, `DEFAULTANIM`, `LODMODEL`, `FLIPFACES`, `DROPFRAMES`, `ATTACHNAME`, `BOUNDINGBOX` | change a mesh made before; `LODMODEL` can import a `.psk` | | `SEQUENCE` 230, `NOTIFY` 94, `ORIGIN` 24, `LODPARAMS` 7, the rest 1 or none |
| `MESHMAP SCALE`, `SETTEXTURE` | as `MESH SCALE` and `SETTEXTURE` (`Editor/Src/UnEdSrv.cpp:790`) | | 24, 13 |
| `FONT IMPORT` (`NEW FONTFACTORY`) | a bitmap `Font` | a texture | 1 |
| `PREFAB IMPORT` (`NEW Prefab`) | `Prefab` | `.t3d` | 0 |
| `NEW` with `Model`, `Polys` or `Level` factories | a brush, model or level | `.t3d` | 0 |
| `MACRO` / `EXEC` | runs a file of commands | | 0 |

The order they'd be worth doing in: skeletal meshes and animations
together with the commands that change them (an import alone has the wrong
scale, materials and sequences; `DIGEST`'s compression is the hardest to
match), then `.ase` static meshes (which means porting the static mesh
build: triangle sorting, collision and the kDOP tree), then the older
`.3d` and `.lwo` formats, and the rest as a mod needs them.

### Trying the compiler: `usagi-compile`

`cargo run -p usagi-compiler --bin usagi-compile -- <mod dir> --out <dir>
[--package NAME]... [--lenient]` compiles a mod's packages with this crate
instead of UCC, in `EditPackages` order, those with a `Classes` folder in the
game's folder and no compiled `.u` on the game's paths yet (`--package`
forces one). It writes only to `--out` (never the game's `System` folder),
and packages it wrote there are what later ones see. `#exec` lines are
read as [above](#7-exec-commands). `--global-order`, `--global-names` and
`--global-objects` take dumps of UCC's tables (see above); without them the
tables' order differs from UCC's, though the exports' content is the same.
`--cache DIR` keeps compiled packages in `DIR` and uses them again (see
[Reusing packages](#reusing-packages)).
`usagi build --compiler=usagi` compiles with the same code (`Make::package`),
in the game's folders, in place of UCC; see [CLI.md](CLI.md).

### Speed

A `Make` (`Make::new`) reads the game's packages once and shares them among the
packages it compiles. A package it has written takes the place of the one on
the game's paths. `Packages` opens a package's tables alone, and reads its data
only when that's needed (`Package::open`). A package's source files are read and
parsed in parallel (rayon), and their warnings and errors are reported in file
order. The rest of a package is made in one thread, as UCC makes it, since each
class can see the ones made before it.

What made the compiler slow was making the package being built visible to lookups
after each step. That's `PackageEditor::snapshot`: it remakes only the exports
whose data changed, by the version the builder gives each one. A version is a
count of the changes to its record, plus an epoch that changes when the defaults
or hooks do, since those change what an export writes. The builder also
remembers what it has worked out:
- each class's text, script CRC and token positions;
- the objects found in other packages;
- each package's members and visible packages (`EnvCache`, shared by every
  `Env` of a build);
- each package's classes by name (`Packages::class_scope`), kept for the next
  version of a package that's only been added to.

Since then:
- The packages a build will compile are parsed ahead, on a thread of their
  own, while the ones before them compile (`Make::parse_ahead`); the build
  waits only for a package's sources that aren't parsed yet.
- Each class's text and token positions are worked out in parallel before
  the build starts (`Builder::prepare_texts`), rather than when first asked
  for.
- A snapshot asks only the exports marked changed for their version
  (`PackageEditor::track_changes`, `Changes`): the builder marks a record's
  export when it changes it, and every export when the epoch changes. In a
  debug build, every unmarked export is still asked, and a change found is
  a panic.
- A record's version is an atomic counter, read without its lock.
- Each package's exports are indexed by path and by name once per version
  of it (`Packages::export_index`), and the index is shared by every lookup
  and by the defaults' searches of a group by name.
- Names in a package's name table are `Arc<str>`, so a snapshot copies the
  table without copying each name; and a package's class index, kept for
  the next snapshot, checks that its classes are where they were by their
  names' `Arc`s.
- A stub's package imports, which come from its superclasses', are kept for
  each class of another package, rather than read from each superclass's
  record for each stub.
- A subclass's defaults start as its superclass's, made once
  (`Values::inherit`), not zero and then copied over.
- Opening a package (`Package::open`) reads its tables from the parts of the
  file read, rather than from a copy of them in a buffer the size of the
  file: opening the texture and sound packages that defaults name was much
  of the time defaults took.

On Red Orchestra with Darkest Hour, `usagi-compile` makes the 18 packages it
can in 4.8 s, from 45 s (7.9 s before the changes above). Each is
byte-identical to before, apart from its GUID.

### Reusing packages

`Make::with_cache` keeps each package it compiles in a folder, and uses it
again, rather than compiling it, when nothing it was made from has changed.
`usagi build --compiler=usagi` keeps them in `.usagi-cache`; see
[CLI.md](CLI.md#reusing-compiled-packages).

A compiled package is kept under a key, a digest of everything it was made
from that's known before compiling it: the compiler's file (its size and
time) and target, the package's name and where it's written, the game's paths, the
`.ini` files, the packages that are visible and loaded, its sources,
with their names, and the files its `#exec` lines import or load into it. Along with it, its entry says what else it was made from:
each package it asked `Packages` for, in order (`Packages::record_requests`,
`Request`), and what each one was then:
- a package of the build (one in the session, or an `EditPackages` package
  on the game's paths): its interface, below;
- any other package: its file's path, size and time;
- none, if it wasn't found.

A package is used again when one of the entries for its key matches: each
package it asked for is the same now. A package of the build is the same
when its interface is: a digest of what compiling against it can see. That's
each export, in order, with its path, class, outer, flags and record (as
read by its type), its defaults' tagged properties (read through a set of
packages of their own, so that the build's load order is untouched), and
any other data as bytes; with references as objects' paths, not indexes.
Left out are what's in the code: functions' and states' bytecode, their line
numbers and text positions, the label table's and replication's offsets,
classes' dependencies and their script text. Nothing that compiles against
a package reads those, but for one thing: each class's dependencies hold the
checksum of the script text of each class it depends on (`str_crc`). So
when a package is used again, the checksums are worked out again from the
packages as they are now, and written into its classes' records in place
(`patch_crcs`), each record written by its type, after checking that it
writes back as it was read; a checksum always takes four bytes, so nothing
moves.

To make what's used again the same as compiling it, `Make` asks the
packages for what the package asked for, in the same order, so that the
load order is what it would be. A package isn't kept when it can't be told
what it depends on that way:
- when its defaults looked an object up by the order packages were loaded
  in (`loaded_named_by_load_order`), as its own package was only partly
  made then (in Darkest Hour, `DH_Engine`);
- when it asked for its own package before adding it, finding the one on
  the game's paths.

And before a package is kept, its checksums are worked out again as they
would be when it's used: if that changes anything, it isn't kept.

A package's interface is worked out after it's compiled. A package on the
game's paths has its interface worked out once, and kept by its file's
path, size and time in the folder's `interfaces` file, with the compiler's
file. The last 8 entries for each package are kept.

On Red Orchestra with Darkest Hour, after a change to a function's body in
any package, the 18 packages take 2.6 s, rather than 4.8 s: every package
after it is used again. (`DH_Engine` is always compiled, as its defaults
look objects up by load order; it takes most of the 2.6 s.) Compiling with
an empty folder takes 0.8 s more than without one, to work out the
interfaces of the game's packages the first time. After a change
to `DH_Engine`'s declarations or defaults, those after it are compiled
again. In every case tried (a function's body, a new local variable, a
default property and undoing it, a change in `UCore`, in `DH_Weapons`, and
to the `.ini`), each package was byte-identical to compiling it.

`Make::package` reports UCC's progress lines as it goes (`Parsing <class>`,
`Compiling <class>`, `Importing Defaults for <class>`), which `usagi build`
shows as it shows UCC's.

A `CompileError` carries its file and line when they're known: a statement's
error is at the innermost statement that failed, and one outside a statement
at the function, state, replication block or declaration it's in; an `#exec`
line's at that line, a `defaultproperties` error at the block, and anything
else about a class at its `class` declaration. `Make::package` returns it as
`path:line: error: message` (`path: error: message` without a line, the
package's `Classes` folder if it's in no file), the form its warnings and UCC's
rewritten messages take.

## Testing

The round-trip checks give an exact reference: compile a game's source and
compare each package with UCC's, first by structure (the same exports,
fields, flags and default properties), then by bytecode, then byte for byte.
UT2004's, Red Orchestra's and Darkest Hour's sources and `.u` files are the
corpus. As for the parser, every class should compile, and a difference from
UCC is a bug until shown otherwise.

## Scope (decided)

- Only **mod** packages: the base packages (`Core`, `Engine`, ...) can't be
  recompiled, so a mod compiles against the game's compiled packages.
- The goal is **byte-identical functions**. Package GUIDs and timestamps are
  regenerated each time and aren't compared.
- It sits behind a flag of `usagi build`, next to the UCC path, until it
  matches UCC.
- The language is what `usagi-core` parses: a straight port, with none of
  the extensions below for now. Most `#exec` imports (all but sounds,
  textures and packages loaded into it) and
  debug info (`EX_DebugInfo`) can wait.
- Comparison packages built by UCC stay local to the machine.

## Extending the language

With its own compiler, usagi isn't limited to the language UCC accepts. The
engine only runs bytecode, so any syntax that can be lowered to the existing
tokens works in the shipped game, with no engine changes and no transpiling
to UnrealScript first. For example:

- Expressions: the ternary operator (`a ? b : c`, as `EX_JumpIfNot` and
  `EX_Jump`), `??`-style defaults for `None`, string interpolation (as
  concatenation), compound assignments that UCC lacks.
- Declarations: `local` anywhere in a function, declared and assigned at
  once, with its type inferred (`local x = 5;`), all hoisted to the
  function's locals as UCC requires.
- Control flow: `for` over a dynamic array's elements, early `continue` and
  `break` with labels, `switch` on names and strings, pattern-like `case`s.
- Types: enums and constants used across classes without the workarounds,
  struct literals in code (not only in `defaultproperties`), `const`
  locals, and stricter checks (nullability of object references, exhaustive
  `switch`) that the linter can share.
- Sugar for common engine patterns: iterators, timers, replication blocks,
  `default.` access.

Some limits come from the engine, not the compiler: anything that needs new
tokens, new native functions or a different object layout (generics with
runtime types, closures that capture locals, new property types) can't run
on the shipped engine. Lambdas without captures could be lowered to
delegates on generated functions.

The extended syntax is not separated by file. There is one grammar, with the
new rules added to `UnrealScript.pest`, and the project chooses the compiler:
`usagi build --compiler=usagi` accepts the extended syntax, and the UCC path
doesn't. A build with UCC that meets a construct from the extension fails
with a message naming the construct and the file, not a UCC parse error. The
editor takes the dialect from the project's configuration, not the file name.
The linter and formatter need to understand the extended syntax.

Plain UnrealScript must still compile exactly as UCC compiles it. This is a
property of the grammar, not of the file, so it's checked by a test rather
than by structure:

- New alternatives are ordered so that they match only where the plain
  grammar fails. PEG takes the first alternative that matches, so an
  alternative placed before an existing one can change how existing code
  parses. For example, a `?.` rule placed before the ternary would take
  `a ?.5 : b` if ordered wrongly.
- Permissive recovery (see [`PERMISSIVE_PARSING.md`](PERMISSIVE_PARSING.md))
  runs on the same grammar, so the new rules must not change what it
  recovers in a file UCC accepts.
- A corpus test parses every `.uc` file with the extended grammar and
  compares each tree with the one from the plain grammar, failing on any
  difference.

## Limits

Native functions and classes are C++: their code comes from the shipped
packages and DLLs. Script calls them by the numbers their declarations give,
so a compiler can compile calls to them, and classes that extend them, but
not the natives themselves. A package of native classes (`Engine.u`) can be
recompiled only as far as its script.

## Order

1. A package writer, tested by rewriting existing packages.
2. Default properties only.
3. Declarations: compiling a class with no code.
4. Function bodies, one construct at a time, each checked against UCC.
5. States and state code.
6. Replacing UCC in `usagi build`, behind a flag, then by default.
7. Extended syntax, once plain UnrealScript compiles as UCC compiles it.

## Progress

`crates/usagi-compiler` compiles a mod's packages, and `usagi build
--compiler=usagi` uses it in place of UCC (the first half of step 6 of the
order above). Function bodies came first: `compile_function(env, linker, class, function, declaration)` turns
a function's syntax tree into the `Expr`s UCC writes for it, ending with
`EX_EndOfScript`. It follows `CompileExpr`, `CompileFieldExpr` and
`CompileCommand`; each expression is the list of tokens UCC would write
(`Frag`), and what UCC does by going back and wrapping code (an operator
around its left operand, a cast, a context) is building a new one. A bool
variable is two tokens, `EX_BoolVariable` and the variable, so an operand
may be two expressions, and the second goes where `SerializeExpr` would
read it (see `node` in `compile.rs`).

Declarations come from compiled packages, not source, for now: the class's
and its superclasses' variables and functions (`Packages::find_declaration`,
`own_functions`), and a function's parameters and locals (`FunctionDecl`).
Reading the declarations from source is the next stage (class and struct
layouts). Objects and names are looked up by path through a `Linker`: the
oracle test links to the package UCC wrote, so the code can be compared as
it is, and a package being written will add what it hasn't got.

`tests/oracle.rs` (ignored; `USAGI_ORACLE_MOD`, `USAGI_ORACLE_SOURCE` and
`USAGI_ORACLE_PACKAGES`) compiles every function of a mod package's source
and compares it with the compiled package's, listing what differs and what
isn't compiled yet, by frequency.

Compiled so far, identical to UCC's: constants (including `const` names,
local `const`s, enum tags, `vect(...)`, `rot(...)` and object constants such
as `Texture'Pkg.Name'`), `self`, variables (local, member, of another
object, struct members, array elements and `.Length`, `default.`,
`static.`), calls (final, virtual, native, delegates, through a context,
`super(Class).F()`, `Spawn`'s return class, an iterator's second parameter
taking the first's class), `new`, primitive, struct, enum, class and
`class<>` casts, `ArrayCount`, operators with UCC's overload choice
(`ConversionCost`, implicit casts, `skip` parameters, struct `==`/`!=`),
assignments, `return` (popping iterators), `if`/`else if`/`else`, `while`,
`do`/`until`, `for`, `foreach`, `switch`/`case`/`default`, `break`,
`continue` and `assert`. Struct sizes (`Env::struct_size`) follow
`UProperty::Link`. An expression with no error tag (inside parentheses)
doesn't fail on a type mismatch, as `CompileExpr` returns -1 for it, and a
dynamic array's element type keeps only `CPF_PropagateToArrayInner`'s flags.
A call's arguments end at the first `EX_EndFunctionParms`, which a delegate
call's own is.

Also compiled: members of the outer class of a class declared `within`
another (`EmitOuterContext`: a context through `Object.Outer`, skip 5),
`global.F()`, `Class'X'.static.F` as a delegate, `None` as a delegate, a
class's members as `Object`'s, `goto` and labels in functions (jumps fixed up
at the end of the function or `foreach`), the functions of states (their own
and those of the states they `extend` or override come first, and `super`
starts at the state a state extends; `compile_state_function`), and states'
own code (`compile_state`: each label's statements, `stop`, the label table
aligned as UCC aligns it with the newest label first, `GotoLabel` for
`goto 'Name'` and `GoTo('Name')`). A class name found in several packages is
the one of the package that imports the rest (`FindObject( ANY_PACKAGE`
finds the newest object).

On the Darkest Hour mod's packages, 4,763 of 4,766 functions and states'
code in the packages tried are the same. The three that aren't are the
oracle's own limits (an object the compiled package doesn't import) and
source that isn't the source of the compiled package (known).

Declarations from source have started (`declare.rs`): `function_header`
makes what a function's header gives its `Function` object: `FUNC_` flags,
the operator signature name (`CppTags`), native number, precedence and the
parameters with their `CPF_` flags, matching the compiled package for every
function of the mod packages tried. Two findings: the flags `FuncInfo` takes
from an overridden function (`FUNC_Exec`, `FUNC_Event`) never reach the
function, as the function has taken `FuncInfo`'s flags before it looks for
the one it overrides; and a name has the spelling the engine saw first (a
name is case-insensitive), so an object's name in a package may differ in
case from the source.

Variables follow (`variable_headers`, `variable_types`, `delegate_variable`):
a `var` declaration's names, fixed array sizes (a constant's value too),
`CPF_` flags, category and type (a byte's enum, an object's or `class<>`'s
class, a struct, a dynamic array's element), matching the compiled
package's for every class of the mod packages tried. What the oracle showed:
variable order is source order (UCC's property sorting is switched off,
`if( 0 )`); `var()` with no category, or `automated`, takes the class's name
as its category; a variable of a class with `CLASS_AutoInstancedProps` gets
`CPF_EditInline | CPF_ExportObject` when the property is saved
(`UObjectProperty::Serialize`); a delegate declaration adds a `__Name__Delegate`
variable after the variables declared before it; and `array<int> V[2]` is
a fixed array of `int`, as the size replaces the dynamic dimension. Not yet:
comment strings (a string literal after the declaration), offsets.

Consts, enums and structs follow (`const_header`, `enum_tags`,
`struct_header`, `function_consts`), matching the compiled package's for
every class of the mod packages tried. A const's value is the source text
from just after the `=` to the end of its token, so the space after the `=`
is part of it (`" 163"`); a `const` in a function's code, however deeply
nested, is the class's; an enum's tags are checked for duplicates and for
at least one and at most 255; a struct's `STRUCT_` flags come from its
modifiers and, for `STRUCT_Long`, from the struct it extends, and its
members follow the rules of variables (an editable member's category is the
struct's name, and a member of an auto-instanced class gets the inline and
export flags; a `pointer` member is transient, as `UPointerProperty::Link`
makes it). Also checked: the struct it extends (`struct_parent`, by name or
`Class.Name`, against the compiled super), its record (friendly name, no
line, no script text), its C++ text, and its size in memory
(`struct_size`, with the layout `UProperty::Link` gives: bools share a word,
struct members align by their size, and the extended struct's size comes
first), against the size worked out from the compiled members. Types of
structs from other classes are by path, since a bare name is ambiguous.
The oracle finds no difference in the mod packages, and in the game's own
packages (compiled against themselves) only types that don't resolve yet
(`Color`, `Level`, `Matrix`, ... : classes and structs of the package being
declared that no earlier package holds).

A class's record follows (`class_header`, `package_imports`,
`probe_mask`, `state_header`, `class_text`), and matches the compiled one
for every class of the mod packages tried:

- Its flags start with what its superclass passes on (`CLASS_ScriptInherit`)
  and the modifiers change them in order (`notplaceable` after `placeable`,
  `showcategories` taking categories out of the list the superclass's
  `hidecategories` made). `config` with no name sets nothing; the class is
  `CLASS_Config` if one of its own variables is `config`, `CLASS_Localized`
  or `CLASS_Cacheable` if one holds a `localized` or `cache` value, in a
  struct or an array too (`ClassHasPropsWithFlagsStruct`). The saved flags
  have `CLASS_Parsed` and `CLASS_Compiled`. A class with no superclass has
  the config name `System`; the others take their superclass's.
- A class C++ declares (`Console`, `SavedMove`) is native without saying so:
  the existing class keeps `RF_Native`, so what a package says is the only
  way to know.
- Its package imports are its package, then each superclass's package and
  imports; its dependencies are itself and its superclass (deep), then one
  shallow dependency for each `.` that reaches a member of an object
  (`AddDependency` doesn't look for duplicates, so there is one every time),
  and `Core.Class` and the class it limits to for a class object. They come
  in the order UCC compiles the code: the class's functions and states from
  the last declared back, a state's functions the same way, then its code;
  and a `for`'s increment is compiled twice, once before the body (its code
  dropped) and once after it. Each dependency has the checksum of that
  class's script text (`appStrCrc`, `usagi_pkg::str_crc`: both bytes of each
  UTF-16 unit): from the package for a class it already holds, not from
  source that may have changed since.
- The script text isn't the file: `class_text` imports it as
  `UClassFactoryUC` does, every line with CR/LF ends but for the
  `defaultproperties` block (the same comment rules, so a block inside a
  `/* */` isn't one), and the `cpptext` block, whose lines become
  `// (cpptext)` comments. Lines are read 4,095 characters at a time.
- A class's and a state's probe mask has a bit for each of the events whose
  names the engine fixes (`NAME_PROBEMIN`) that it or the class or state it
  extends defines; the class's ignore mask is every bit, the label table
  offset `0xFFFF`. A state's ignore mask has the probes its `ignores` names
  cleared, and its flags come from `state()`, `auto` and `simulated`.
- Objects of native classes that scripts name, which no package exports
  (`Level`, `Client`, `VertexBuffer`, ...), are in `usagi-pkg`'s native
  table.

- Replication (`compile_replication`) is compiled first in the class's second
  pass, before its functions and states: each condition is a `bool`
  expression written one after the other into the class's script (then
  `EX_EndOfScript`, which `UStruct::Link` appends), with its offset as the
  `RepOffset` of every variable and function it names (`CPF_Net`;
  `FUNC_Net`, and `FUNC_NetReliable` for `reliable`). Its dependencies come
  right after the class's and its superclass's. The class records where the
  block starts: its `Line` and `TextPos` are the line and the UTF-16 offset
  just past the `{` in the class's script text (`replication_position`),
  and `-1`, `-1` and an empty script without a block. A function that
  overrides another takes the net flags of the one it overrides, not
  its `RepOffset` (`net_flags`); a state's function overrides the class's
  own of the same name as well as the parent state's.

- `Builder` (`build.rs`) builds a package's objects from source into a
  `PackageEditor`, against the compiled base packages: every class first as a
  stub (the export, its `ScriptText`, its super), then each class after the
  one it extends: constants, enums, structs, variables, functions (with
  parameters, `ReturnValue`, delegates' properties) and states, then, in a
  second pass, replication, locals, function and state code, and the class's
  dependencies (with each class's script-text checksum). The oracle
  (`tests/build_oracle.rs`, ignored) compares the objects by path with UCC's
  package; `DH_LevelActors` is identical (376 of 376, code included) and
  `DH_Artillery` too. Where the source is newer than the compiled packages,
  `Builder::lenient` leaves the classes that can't be built out.
- A function's `Line` and `TextPos` are where UCC's first pass stops reading
  it: at its first token that isn't a `local` or `const` (the `}` if there
  is none; a function with no body, at its `;`), found in the class's script
  text by counting the characters before it that aren't line ends
  (`code_position`, `token_position`). A state's are those of its first label,
  or just past its `}`.

What whole-package parity needs, from reading `UObject::SavePackage`
(`Core/Src/UnObj.cpp`) and `GetVarType`:

- Names, imports and exports are sorted by how many times each is used
  (`LinkerNameSort`, `LinkerImportSort`, `LinkerExportSort`, by the
  C runtime's `qsort`, which isn't stable), starting from the order the
  objects were created in. Matching the tables' order byte for byte means
  counting uses as the save does, reproducing the creation order, and
  using the same sort; the first goal is a package that holds the same
  objects with the same data, compared by path, and the order comes last.
- The builder sorts the tables as `SavePackage` does (`sort_tables`): it
  counts how often the exports' data writes each object and name (every
  reference once; an import's packages once more each time it's named; each
  export's class once, `Core.Class` for a class), and sorts each table by
  that count, most first, with the C runtime's `qsort` (`qsort.rs`) from the
  order the entries were made in. UCC runs under Wine, and `Core.dll`
  imports `qsort` from `MSVCR71.dll`, which Wine replaces with its own
  built-in one (`dlls/msvcrt/misc.c`): a median-of-three quicksort that
  leaves ranges of up to eight entries to a selection sort. `qsort.rs` is a
  port of it, and with it the order of entries with equal counts is the
  order they were made in, as UCC's tables show.
- Exports' creation order (what the sort starts from) is found by
  logging UCC: a stand-in `msvcr71.dll` forwarding to Wine's, which writes
  each `qsort`'s array before and after (and the global object and name
  tables). On every compilable package of Darkest Hour the order the builder makes its
  exports in is UCC's exactly, and so are the sorted tables. It is:
  - UCC imports the files in `FindFiles`' order, which under Wine is by name
    with case folded to upper case (`DHA` before `DH_`); a class is made
    when its file is imported, and a superclass of this package not yet made
    is made first, as a stub, with its `ScriptText` after the class's own.
  - Then the classes are parsed from `Object` down (`ParseScripts`): a
    class's subclasses are visited in the order of `AllClasses`, the global
    object array, so this package's come after the classes of other
    packages, which are in the order they were loaded in
    (`Builder::with_global_order`: for now taken from a dump of UCC's object
    array, since its native classes and loading order aren't derived), and
    this package's in the order they were made. A class's `dependson`
    classes are parsed before it, each with all its subclasses, and a class
    whose superclass isn't parsed yet parses that first (`parse_dfs`).
    Declarations are made in that order; the second pass (code) and the
    defaults follow the plain walk from `Object`.
  - For each class its variables, constants, structs and enums, and
    functions, each function followed by its parameters, its return value
    and its locals (and a local array's element property right after the
    array); a constant declared in a function belongs to the class and is
    made there, but only if the function's body opens with it: the first pass
    stops at the first command, so a constant after one (or nested in a
    block) is made by the second pass, when the class's code is compiled,
    after every class's declarations. `ignores A, B;` in a state makes a
    function for each name that isn't a probe: the same parameters (copied
    property by property), `FUNC_FuncOverrideMatch` flags, no code, and
    the position of the name. The defaults' `Begin Object` blocks come last, after every
    class's declarations, and only those reachable from the defaults are
    saved (`SavePackage` tags exports by what the objects it saves refer
    to, so a block no property names isn't an export). A value
    `Pkg.Name` that names no object of the package is the class's block of
    that name (UCC finds it by name), but `OtherPkg.Name` is that package's.
- Names and imports start the sort in the order of UCC's global name table
  and object array (names are tagged in `FName` index order, imports in
  `FObjectIterator` order). The builder takes both from an optional input
  (`Builder::with_global_tables`: the names, and the objects as
  `path|class`, lower case, from a dump of UCC's tables), and with them every
  compilable package of Darkest Hour but `DH_Engine`, `DH_Interface` and
  `DH_AdminMenuMutator` has all three tables in UCC's order. Deriving those
  tables (the native classes and names, and the order packages were loaded
  in) is what's left to do without UCC's dump.
- A default property's object is found as UCC finds it: `Pkg.Name` by its
  name within the package, whether it's in a group or not (of several of one
  name, the one made last: the global array's order); a bare name among all
  the objects loaded; of the class given where there are several. Without a
  dump of UCC's object array, the objects loaded are those of the packages
  read so far, the newest package first (`Packages::load_order`): a package
  a value or the code names as `Package.Name` is loaded, as UCC loads it, so
  a later bare name finds its objects (`Class'ATCannonDestroyedEmitter'`
  after `Class'AHZ_ROVehicles.ATCannonDestroyedEmitter'`). A
  reference equal to the superclass's default isn't written, so the same
  object has to come out as the same path on both sides.
- Classes' defaults are imported in `ImportPropertiesScripts`' order: from
  `Object` down, a class waiting (with its subclasses) for another pass when
  a class its `Begin Object` blocks make hasn't been imported yet ("...
  deferring"). An enum named in a cast (`EReloadState(x)`) is the one
  `FindObject` finds first by name: the one made last, by the global array.
- In a state function `super.F()` starts at the state it extends, then the
  class that declares that state (not the superclass), so it may call this
  class's own `F`.
- `Core.Class` is always imported (every class export's class is it).
- A class's default properties (`build_defaults`, `defaults.rs`) are its
  `defaultproperties`, imported over its superclass's defaults as
  `usagi_runtime::Defaults` does (`Building` is the package being built
  and the compiled ones as a `ClassSource`), and what differs from the
  superclass's is written as tagged properties after the class's record, as
  `UClass::Serialize` saves them. Their names and objects are counted for
  the sort like any other. A `Begin Object` block is an export of the
  named class whose outer is the compiled class (flags `RF_Public` and the
  load flags), saved with what differs from its class's defaults
  (`ImportProperties`, `Editor/Src/UnEditor.cpp`); a bare name in an
  assignment names a subobject of the class or a superclass in source, and a
  bare delegate function is the outer class's. Structs other than `Vector`,
  `Rotator` and `Color` are written whole, each member and element, since
  `UStructProperty::SerializeItem` gives them no defaults to leave any out.
  Not yet built: subobjects of compiled superclasses named by a bare name,
  and objects the package makes with an `#exec` command that isn't
  supported yet (see [`#exec` commands](#7-exec-commands)).
- `ignores` stubs take the net flags of the function they ignore (as the
  second pass visits them, so the order of the class's children matters), and
  a function of this package only passes its own flags on once the second
  pass or a `replication` block has set them.
- Classes UCC loaded before it set `GUglyHackFlags |= 64`
  (`UMakeCommandlet.cpp:48`: `Core`, `Engine`, `Editor` and `UnrealEd`) read
  their config properties from the game's `.ini` files (`UObject::LoadConfig`,
  `UnClass.cpp:867`), and the defaults of classes compiled from them start
  from those values: `Builder::with_config` takes the files and the packages.
  Later packages' classes don't (`UnClass.cpp:1045`).
- `ArrayCount(x)` compiles `x` only for its type (`RequireSizeOfParm` rewinds
  the script), so it makes no import or name; its class dependencies stay.
- After the second pass, properties of auto-instanced classes get
  `CPF_EditInline|CPF_ExportObject` (`UObjectProperty::Serialize`), class
  properties are tagged as object properties, and subobjects of
  `CLASS_Localized` classes are `RF_PerObjectLocalized`.
- A class's variables are sorted by type when it may be (`CanSortProperties`,
  `CompareTypes`), so their order in the package isn't their order in the
  source.
- A name's spelling is the first the engine saw, so names have to be taken
  from the base packages first.

Not yet: the tables' order without dumps of UCC's global tables (deriving
the native classes and names, and the order packages were loaded in),
`#exec` imports other than sounds, textures and packages, `EX_DebugInfo` and line numbers
(`usagi build --debug`), making `--compiler=usagi` the default, and the
extended syntax.
