# Classes' defaults

How usagi works out a class's default properties, the same way from a
compiled package or from source, and what uses them: `usagi pkg defaults`,
`usagi pkg dumpint` and the R019 `redundant-default-property` lint. The code follows this
document; when one changes, change the other with it.

| Crate | Path | Contents |
|---|---|---|
| `usagi-runtime` | `src/types.rs` | Properties' types, and the layouts of classes and structs (`Type`, `Property`, `Layout`). |
| | `src/value.rs` | Values (`Value`, `Values`), zero, `identical`, and what a class changes (`Values::changes`). |
| | `src/defaults.rs` | `ClassSource`, `ClassLibrary` and `Defaults`, which works a class's defaults out through its chain and keeps them. |
| | `src/text.rs` | Values as text: `ExportTextItem`, `ExportText`, `ExportProperties`. |
| | `src/import.rs` | Text as values: `ImportProperties`, `ImportText`, and reading `defaultproperties` lines. |
| | `src/localization.rs` | `.int` files (`ConfigFile`, `IntExport`) and an object's localized properties as lines (`localized`): DumpInt's `IntExport`. |
| | `src/compiled.rs` | `CompiledClasses`: a set of packages as a `ClassSource`. |
| | `src/dumpint.rs` | `dump_int`: the objects of a package DumpInt exports, and their values. |
| `usagi-core` | `src/defaults.rs` | `SourceClasses`: a project's source as a `ClassSource`. |
| | `src/project_lint.rs` | R019. |
| `usagi-cli` | `src/pkg/defaults.rs` | `usagi pkg defaults`. |
| | `src/pkg/dumpint.rs` | `usagi pkg dumpint`. |

`Defaults` reads neither packages nor source itself: a `ClassSource` gives
it classes, `CompiledClasses` from a game's packages and `SourceClasses`
(`usagi-core`) from a project's source, so a project's classes and a game's
packages meet through its traits.

## What the engine does

From the engine's source (UT2004 3369). Everything below follows these.

### Loading a class

`UClass::Serialize` (`Core/Src/UnClass.cpp`) gives the class's defaults
`GetPropertiesSize()` bytes and calls `UObject::InitClassDefaultObject`,
whose `InitProperties` copies the superclass's defaults into them. The
properties the class adds, past the end of the superclass's, are zero. Then
`UStruct::SerializeTaggedProperties` reads the class's tagged properties:
each tag names a property and an element, and its value replaces that
element whole. A dynamic array or a struct is replaced, not merged.

### Saving a class

The same function writes a tag for every element of every stored property
(not `CPF_Native` or `CPF_Transient`) that differs from the superclass's,
by `UProperty::Matches`, or from zero for a property past the end of the
superclass's defaults. So a compiled class holds only what differs, and
nothing records a value set to what was inherited.

Which superclass element an element is compared with is decided by offset:
a property is inherited if it's within the superclass's size. A class can
declare a property with an inherited one's name (`ParticleEmitter` has a
`string Name`, and `Object` a `name Name`); it's a different property, and
compared with zero.

### Comparing values

`UProperty::Identical` (`Core/Src/UnProp.cpp`), per type:

| Type | Same when |
|---|---|
| byte, int, pointer, bool | Equal. |
| float | Equal as numbers: `0.0` is `-0.0`, NaN isn't itself. |
| string | Equal with case. |
| name | Equal without case (`FName`). |
| object, class | The same object. |
| delegate | The same object and function name. |
| dynamic array | The same length, and every element the same. |
| struct | Every member the same, stored or not. |
| map | Always. |

### Compiling `defaultproperties`

UCC imports a class's `.uc` with `UClassFactoryUC::FactoryCreateText`
(`Editor/Src/UnEdFact.cpp`), which keeps the `defaultproperties` lines:

- A line is cut at `//`, and one `/* */` comment is removed from it (or begins
  one that runs to a later line's `*/`). A comment marker inside the line's
  *first* double-quoted string doesn't count; one in a later string does.
- Empty lines are dropped; a line that starts with `}` ends the block.

`ImportProperties` (`Editor/Src/UnEditor.cpp`) then applies the lines in
order, on top of the inherited defaults. Each is read by `ParseLine`: cut at
`//` outside double quotes, and split at `|`, which starts another line.

- `Begin Object ... End Object` makes a subobject, whose lines are its own.
  Its outer is the class (during `make`, `GEditor->Bootstrapping`), so its
  path is `Package.Class.Name`.
- Otherwise the property's name is what comes before `=`, `(` or `[`, without
  the spaces after it. A subscript, `(1)` or `[1]`, is read with `appAtoi`,
  so `(SomeName)` is 0. Then `=`, and the value: the rest of the line, without
  the spaces after `=` and the `;`, spaces and tabs at the end.
- A name the class doesn't have is looked for as a delegate,
  `__Name__Delegate`. A name with no property is an error, skipped.
- A static array's subscript past its size is skipped. The same property and
  subscript twice is "redundant data": the second is skipped, so the *first*
  value is used. No subscript and `(0)` are different subscripts.
- A property named `Name` is never imported.
- A dynamic array with a subscript grows (with zeros) to hold the element,
  and the element is imported. A delegate whose value has no `.` gets the
  class's name in front: `OnClick=Clicked` is `ThisClass.Clicked`, so the
  delegate's object is the class. Anything else is imported into its element
  (element 0 without a subscript).

Each type's `ImportText` reads the value a character at a time:

| Type | How |
|---|---|
| byte | An enum's value by name (`ReadToken`, then the enum's names without case). Otherwise digits, with `appAtoi`, as a byte. A byte with an enum reads the token as a name first, so a number alone fails. |
| int, pointer | `appAtoi`, if the text starts with `-` or a digit; otherwise unchanged. `1.5` is 1. |
| bool | `True`, `False`, `1` or `0`, without case; anything else fails, unchanged. |
| float | `appAtof`: `1.f` is 1, text that isn't a number is 0. |
| name | `ReadToken`: a quoted string or a name; `""` is `None`. |
| string | `ParseToken` with escapes: a quoted string, where `\` takes the next character, or the text up to a space. |
| object | `None`; `Class'Path'`, found by `StaticFindObject` or loaded by `StaticLoadObject`; or a bare path, found among loaded objects (`ANY_PACKAGE`) of the property's class (`UObjectProperty::ImportText`, `Core/Src/UnProp.cpp`): for a class property, `Engine.Texture` is the class, never another object named `Texture` in `Engine`. Not found is `None`. |
| delegate | `Object.Function`: the object found, and its function by the name it was declared with. Not found is none. |
| dynamic array | `(a,b,,d)`: emptied, then each element imported; an empty element is zero. |
| struct | `(X=1,Y[1]=2)`: each member named is imported in place, the rest are kept. A member it doesn't have is skipped to its `,` or `)`. A space makes a name it doesn't have: `(X =1)`. |

What fails can leave a struct's or array's members changed, as in the
engine.

### Exporting

`ExportTextItem` writes floats with six decimals, enums by name, objects as
`Class'Package.Group.Name'`, strings and names in double quotes when
delimited (and nothing for an empty one), a delegate as `Object.Function`,
an array as `(a,b)`, and a struct as `(X=1.000000)` without the members that
are the same as the default it's exported against, or zero.
`UObject::ExportProperties` writes a class's `defaultproperties`: each
element that differs from the superclass's, `Name(1)=` for a static array's,
and each element of a dynamic array on its own line. Like the engine, it
writes nothing for a dynamic array that's shorter than its superclass's.

## The model

A **layout** is a class's or struct's properties, inherited ones included,
in the engine's order: its own, then its superclass's. Each element of each
property is a slot. A layout ends with its superclass's properties, so a
subclass's property is the inherited one when it's at the same place from
the end, with the same name (`Layout::inherited`).

A **value** is typed; an object is a path that doesn't depend on any package
(`ObjectPath`, compared without case), so values inherited across packages
compare. `Value::Unknown` is a value that couldn't be worked out. Nothing is
known to be the same as it, or different: comparisons that meet one answer
`None`, and whatever uses them says nothing.

A **`ClassSource`** gives a class's layout, its superclass, and applies its
own defaults on top of what it inherits. `Defaults` asks it, works a class's
defaults out from the top of its chain, and keeps each class's, with the
superclass's it was worked out from. A class whose layout, superclass or own
defaults can't be read, or whose chain loops, has unknown defaults, and so
does every class below it. `Defaults::forget` drops a class and everything
worked out from it, for a long-lived process (an editor) where a class
changes.

A **`ClassLibrary`** is a `ClassSource` whose classes can be found by name,
with their structs, enums, functions and consts: where the classes that a
project's source extends but doesn't have come from.

## From packages

`CompiledClasses` (`usagi-runtime`) is a `ClassSource` over the classes of a
set of packages (`usagi-pkg`'s `Packages`), found by a game's `Paths`. A class's layout is its declarations
and its superclasses', read as in [PACKAGE_FORMAT.md](PACKAGE_FORMAT.md),
with structs' layouts and enums' values. Its own defaults are its tagged
properties, read by their declarations: each one the engine reads replaces
its element (`Reading::Declared`); one the engine skips is skipped
(`Reading::Skipped`); one whose declaration can't be read makes its element
unknown. An old package's element of a static array that became dynamic
grows the array, as the loader does.

The check: for every class, the elements that differ from its superclass's
(`Values::changes`) are exactly the class's tags. That holds for every class
of Red Orchestra (2,583) and Killing Floor (3,757), and of UT2004 (2,546)
except two whose structs have native `pointer` members that weren't zero in
memory when UCC saved them: `Engine.SubActionOrientation` and
`Engine.StreamTag`. The packages hold no value that explains those tags.

## From source

`SourceClasses` (`usagi-core`) is a `ClassSource` over a project's classes,
with a `ClassLibrary` for parents outside it. The symbol table keeps what it
needs: each variable's category, the const naming a static array's size if
the file doesn't declare it, structs' `extends`, and the text of
`defaultproperties`.

- A class's layout is its variables and delegates (`__Name__Delegate`), in
  the order declared, then its parent's. Types are resolved through the
  project: an enum, a struct (its members, then those of the struct it
  extends), `pointer`, and otherwise a class. A name the project doesn't
  know, in a chain that ends outside it, is looked for in the library.
- Its own defaults are its `defaultproperties`, read and imported as above.
  Names the engine would find in the world are resolved like this:

| Text | Value |
|---|---|
| `class'Name'`, `Class'Pkg.Name'` | The class in the project (or the library), by its path; a path that isn't found, as written. |
| `Class'Owner.Name'`, `Owner.Name` where `Owner` is a class | A subobject: `Package.Owner.Name`. |
| `Class'Pkg.Group.Name'`, `Pkg.Name` | The object at that path, as written. |
| `Class'Pkg.Name'` where `Name` is a subobject's name in the class's chain | Unknown: the engine finds one of the subobjects with that name. |
| `Name`, `Class'Name'` | A subobject of that name in the class's `defaultproperties`, or a parent's; otherwise unknown (the engine looks among all loaded objects). |
| `Function`, for a delegate | `Package.Class` and the function, found in the class's chain; none if the chain has no such function. |

The check: Red Orchestra's and Darkest Hour's source (7,548 classes) against
their compiled packages. Every class's layout is the same. Of the values,
all but these are the same:

- Objects whose text leaves out their group, or names another class: source
  says `sound'Vehicle_Engines.track_broken'`, and the engine found
  `Sound'Vehicle_Engines.tracks.track_broken'` (41,256 values). The engine
  searches the package's groups; without the package loaded, usagi takes
  the path as written.
- Unknown values (5,961): mostly objects named without a path
  (`Texture=S_Actor`), which the engine finds among what it has loaded.
- What UCC sets while it compiles, which isn't in the source: `config`
  properties hold UCC's `.ini` values (`GameEngine.CacheSizeMegs` is 32, not
  the source's 2), and native classes set some defaults in C++
  (`Texture.Specular` is 0, not the source's 1).

UT2004's packages, as patched by OldUnreal, aren't the 3369 source
(`Object.ObjectInternal` is gone, `Actor.NetInitialCache` is new), so they
don't check it.

## R019 `redundant-default-property`

A `defaultproperties` line is redundant if the class's defaults come out
the same without it. A line sets only its own property, so the property's
other lines are imported again, without it, on top of what the class
inherits, and the property compared. The message says why: the value is
inherited, another line sets it, or (for a dynamic array's element) the
line for a later element adds it.

Not reported:

- A line whose property comes out unknown either way.
- `config` properties: their inherited default, at compile time, is UCC's
  `.ini` value, which the source doesn't say, so a line that repeats the
  parent's source value may still change the compiled class.

The fix deletes the line, when it's alone on its line with no comment. Lines
are each redundant given all the others, but two can each be redundant only
because of the other (`A=(1)` and `A(0)=1`), so fixes are chosen one at a
time, each checked against the lines chosen before it.

The check, on Red Orchestra and Darkest Hour: of the 9,074 lines reported
for a static property's element, none has a tag in the compiled class (UCC
saved none of them, so none changed the class). Applying every fix (9,319
lines in 2,095 files) left every class's defaults the same.

A default that a native class sets in C++ isn't in its source, so a line
that sets it back can't be told from a redundant one.

## `usagi pkg defaults`

Prints a class's defaults from packages, as `ExportProperties` would, by
default against its superclass's (what its `defaultproperties` would say),
or with `--all` against zero. See [CLI.md](CLI.md#usagi-pkg-defaults-path-classes).

## DumpInt

`ucc dumpint` (`UDumpIntCommandlet`, `Editor/Src/UDumpIntCommandlet.cpp`)
loads a package and writes its localization file with `IntExport`
(`Editor/Src/xEdInt.cpp`). It sets `GUglyHackFlags |= 64` first, so classes
load without their config or localization (`UClass::Serialize`): their
defaults are exactly the package's, as worked out above. Checked on RO's
UCC: an existing `.int`, in the game's `System` or the mod's, doesn't
change what's exported.

### Which objects

Every object in the package (`FObjectIterator`, `IsIn`), except those with
`RF_NotForClient` or `RF_NotForServer`:

- A class whose `ClassFlags` have `CLASS_Localized`, which a class inherits
  (`CLASS_Inherit`, `UClass::Link`).
- An object whose class is localized. One in a class (its outer is a class)
  is exported only if it has `RF_PerObjectLocalized`, which `ImportProperties`
  gives a `begin object` of a localized class (`Editor/Src/UnEditor.cpp`);
  any other only if `ExportInstances`, which the commandlet sets unless the
  file is a `.u` (`Right(2) != ".u"`, in any case).

A class with no data was deleted, and isn't loaded. The objects are sorted
by their path names, compared with case (`Compare`, whose first line
returns: the rest of it is dead code).

### Each object's lines

`IntExportStruct` goes through the object's properties in `TFieldIterator`
order (its class's own, then its superclass's) and skips those that aren't
localized: `IsLocalized` is `CPF_Localized`, or for a struct a localized
member, and for an array a localized inner property (which has the array's
`CPF_Localized`: `CPF_PropagateToArrayInner`). Each element is a key, `Name`
or `Name[1]`; a struct's members are each a key of their own, after the
struct's and a dot (`Where.Label`), the same way down.

`IntExportProp` compares each other value with what it inherits, and leaves
it out if it's the same (`UProperty::Identical`):

| Object | Section | Keys | Compared with |
|---|---|---|---|
| A class | its name | `Name` | its superclass's defaults, for a property the superclass has (`SuperClass->IsChildOf(OuterClass)`); one the class declares itself is never left out |
| An object in a class | the class's name | `Object.Name` | its class's defaults |
| Any other object | its name | `Name` | its class's defaults |

The exception is for the cache: a class whose superclass is
`CLASS_NoCacheExport` and which isn't itself still exports a value that's the
same, if its property is `CPF_Cache` or a struct's member.

The value is `ExportTextItem` with `PPF_Delimited | PPF_LocalizedOnly`, with
no default: strings and names in double quotes (nothing for an empty one,
and nothing inside them escaped), numbers and enums as T3D has them, and a
dynamic array as `("One",,"Three")`, an element that's zero left empty
(`UArrayProperty::ExportTextItem`), and a struct in one as its localized
members. A value whose text is empty (or `""`) isn't exported.

Each line is set with `FConfigCacheIni::SetString`: in the section, added at
the end if it isn't there yet; a key that's there (in any case) has its
first value replaced, unless that's the same in any case. "Exported N
properties" counts every line set.

### The file

The lines are set in a temporary file. If the package's `.int` is there,
its standard sections (`DecoText`, `Errors`, `General`, `KeyNames`,
`Language`, `Progress`, `Public`, `Query`, `TcpNetDriver`, `UpgradeDrivers`,
`UdpBeacon`) and those named after the package's commandlet classes are
first written to the temporary file, under those names, each value in double
quotes unless it's a number (`FString::IsNumeric`), and read back
(`FConfigFile::Read`, which takes off trailing spaces and the enclosing
quotes).

The temporary file replaces the `.int` only if a line was set (`Dirty`) and
the two aren't the same (`FConfigFile`'s `operator==`): the same sections and
keys in the same order, names and values compared in any case, and a value
the same as the other with its quotes taken off. Otherwise the `.int` is left
as it is, and a package with nothing to export gets none.

`FConfigFile::Write` writes each section as `[Name]`, its `Key=Value` lines
and a blank line, every line ending in CR LF (it's a Windows build), values
as they are. `appSaveStringToFile` saves single bytes if every character is
below 256, and otherwise UTF-16 after a byte order mark.

What usagi can't see: classes that exist only in a native package's C++,
which aren't in its `.u` but are in memory, in the package, when UCC runs
(`IpDrv`'s `CompressCommandlet` and `DecompressCommandlet`, `Engine`'s
`MasterMD5Commandlet` and `UModUnpackCommandlet`). UCC keeps their sections
of an existing `.int`, as commandlets', and usagi doesn't.

### The check

On Red Orchestra and Darkest Hour, against RO's `UCC.exe` (under Wine) on a
scratch copy of the game:

- With no `.int` beforehand, as `usagi build` runs it: all 67 packages (27 of
  RO's, 20 of Darkest Hour's as released, and 20 built from its current
  source). The 54 files are the same, byte for byte, the 13 packages UCC
  wrote no file for get none, and every "Exported N properties" is the same.
- Over an existing `.int`: RO's and Darkest Hour's shipped files, unchanged
  and with values changed, values in other cases, trailing spaces, standard
  sections in another case, duplicate keys and sections that aren't kept.
  The same, except `Engine.int` and `IpDrv.int`, for the C++ classes above.

UCC took 79 seconds for Darkest Hour's 20 packages, one after another (about
4 seconds each, mostly starting the engine under Wine), and 41 seconds for
RO's 27; `usagi pkg dumpint` took 0.6 and 0.2 seconds, on one thread.

### In a build

`usagi build --dumpint` exports with `dump_int` once UCC has compiled the
packages (`--ucc-dumpint` runs UCC's DumpInt instead). Clean builds of
Darkest Hour (19 packages) on a scratch copy took 37 seconds in-process and
41 with UCC's DumpInt, most of which is the compile both share.

Within a build, UCC's DumpInt isn't always the same as on its own: now and
then it writes every string of a package in doubled quotes
(`MenuName=""Paratroopers""`), as if it had loaded the package's old
localization into its defaults. Which package varies from build to build
(`DH_Artillery` in one, `DH_SovietPlayers` in another); run on its own, on
the same package, it writes `MenuName="Paratroopers"`, as `dump_int` does
every time. The game reads the doubled value as `"Paratroopers"`, quotes
included. Why it happens isn't known.

## Next

- The packages' `ClassLibrary`, and `usagi lint` finding a game's packages,
  so that a mod whose source tree lacks the engine's classes gets its
  defaults (step 5 of [PROJECT_ANALYSIS.md](PROJECT_ANALYSIS.md)). With the
  packages loaded, objects named without their group could be resolved as
  the engine resolves them.
- Instances: a placed actor's values are its class's defaults with its own
  tags on top, the same way. [RUNTIME.md](RUNTIME.md) designs this, with
  config, editing and saving packages.
