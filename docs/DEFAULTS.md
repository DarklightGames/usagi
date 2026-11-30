# Classes' defaults

How usagi works out a class's default properties, the same way from a
compiled package or from source, and what uses them: `usagi pkg defaults`
and the R019 `redundant-default-property` lint. The code follows this
document; when one changes, change the other with it.

| Crate | Path | Contents |
|---|---|---|
| `usagi-object` | `src/types.rs` | Properties' types, and the layouts of classes and structs (`Type`, `Property`, `Layout`). |
| | `src/value.rs` | Values (`Value`, `Values`), zero, `identical`, and what a class changes (`Values::changes`). |
| | `src/defaults.rs` | `ClassSource`, `ClassLibrary` and `Defaults`, which works a class's defaults out through its chain and keeps them. |
| | `src/text.rs` | Values as text: `ExportTextItem`, `ExportText`, `ExportProperties`. |
| | `src/import.rs` | Text as values: `ImportProperties`, `ImportText`, and reading `defaultproperties` lines. |
| `usagi-pkg` | `src/defaults.rs` | `Packages` as a `ClassSource`. |
| `usagi-core` | `src/defaults.rs` | `SourceClasses`: a project's source as a `ClassSource`. |
| | `src/project_lint.rs` | R019. |
| `usagi-cli` | `src/pkg/defaults.rs` | `usagi pkg defaults`. |

`usagi-object` reads neither packages nor source: its users give it
classes. `usagi-core` doesn't depend on `usagi-pkg`, so a project's classes
and a game's packages meet through its traits.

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
| object | `None`; `Class'Path'`, found by `StaticFindObject` or loaded by `StaticLoadObject`; or a bare path, found among loaded objects (`ANY_PACKAGE`). Not found is `None`. |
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

`Packages` (`usagi-pkg`) is a `ClassSource` over the classes of a set of
packages, found by a game's `Paths`. A class's layout is its declarations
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

## Next

- The packages' `ClassLibrary`, and `usagi lint` finding a game's packages,
  so that a mod whose source tree lacks the engine's classes gets its
  defaults (step 5 of [PROJECT_ANALYSIS.md](PROJECT_ANALYSIS.md)). With the
  packages loaded, objects named without their group could be resolved as
  the engine resolves them.
- DumpInt: a class's localized properties, from its defaults, as `.int`
  sections (`IntExport` in `Editor/Src/xEdInt.cpp`).
- Instances: a placed actor's values are its class's defaults with its own
  tags on top, the same way. [RUNTIME.md](RUNTIME.md) designs this, with
  config, editing and saving packages.
