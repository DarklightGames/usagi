# The Unreal Engine 2 package format

This document describes the binary layout of UE2 packages (`.u`, `.utx`,
`.usx`, `.ukx`, `.uax`, `.ut2`, ...) as written by UT2004 build 3369, which is
`PACKAGE_FILE_VERSION` 128, licensee version 29. Every extension is the same
format: the extension only says what is usually inside.

Red Orchestra, Killing Floor and their mods (such as Darkest Hour) are built
on Tripwire's version of the engine. Their packages have the same container,
also at version 128 and licensee version 29, but a different
[tag](#summary-fpackagefilesummary). This was checked on 4,122 packages from
those games' installs and the Darkest Hour source tree.

The [`usagi-pkg`](../crates/usagi-pkg) crate reads this format (so far, the
summary, the name, import and export tables, objects' tagged properties,
classes and the other native data marked below, and `.uz2` files), and finds
the packages a package refers to. `usagi pkg list` prints a package's
summary, imports and exports, and `usagi pkg obj` objects' properties.

It covers the *container*: the summary, the name, import and export tables, and
how they reference each other. Of what's inside an export's data, it covers
the [tagged properties](#tagged-properties) at its start and, for some
classes, the [native data](#native-data) after them: classes, states,
functions and structs (with their [bytecode](#bytecode)), property
declarations, enums, constants and text buffers, which usagi reads and writes
back; and textures, palettes and sounds, which it reads (`src/media.rs`).

The references are to the engine source (`Core/...`) and were checked by
reading all 847 packages of a UT2004 install, versions 68 to 128, with a
throwaway reader. Every one of them matched the layout below.

| Source | Contents |
|---|---|
| `Core/Inc/UnObjVer.h` | Tag and version constants. |
| `Core/Inc/UnLinker.h`, `Core/Src/UnLinker.cpp` | The summary, import and export records, and the loader (`ULinkerLoad`). |
| `Core/Src/UnObj.cpp` | `UObject::SavePackage` (the writer) and `FCompactIndex`. |
| `Core/Src/UnName.cpp` | Name table entries. |
| `Core/Src/UnMisc.cpp` | `FString`. |
| `Core/Src/UnCoreNet.cpp` | `UPackageMap`, which uses generations. |
| `Core/Inc/FFileManagerGeneric.h` | `.uz2` compression. |
| `Core/Src/UnClass.cpp` | `FPropertyTag` and `UStruct::SerializeTaggedProperties`: tagged properties. `UField`, `UStruct`, `UState`, `UClass`, `UFunction` and `UConst`'s `Serialize`, and `UStruct::SerializeExpr`: bytecode. |
| `Core/Inc/UnStack.h` | The bytecode's tokens (`EExprToken`). |
| `Core/Src/UnProp.cpp` | Each property type's `Serialize` (its declaration), `SerializeItem` (its value) and `ExportTextItem` (its T3D text). |
| `Core/Src/UnMisc.cpp` | `appFindPackageFile`: finding a package's file by its name. |
| `Engine/Inc/UnTex.h`, `Engine/Src/UnTex.cpp` | `UTexture`, `FMipmap` and `UPalette`: textures' native data. |
| `Engine/Inc/UnRenderResource.h` | `ETextureFormat` and `FColor`. |

## Primitive types

All multi-byte values are **little-endian** (the engine byte-swaps on
big-endian platforms).

| Type | Size | Encoding |
|---|---|---|
| `u8` | 1 | Byte. |
| `i32`, `u32` | 4 | Little-endian integer. The engine's `INT` and `DWORD`. |
| `index` | 1–5 | Compact index, a signed variable-length integer. See below. |
| `guid` | 16 | Four `u32`s: `A`, `B`, `C`, `D`. |
| `string` | variable | `FString`. See below. |
| `name` | 1–5 | An `index` into the package's name table. |
| `object` | 1–5 | An `index` that is an object reference. See [Object references](#object-references). |

### Compact index (`FCompactIndex`)

`Core/Src/UnObj.cpp`, `operator<<(FArchive&, FCompactIndex&)`. Written with
the `AR_INDEX(x)` macro.

A sign-and-magnitude integer, least significant bits first:

| Byte | Bits |
|---|---|
| 0 | bit 7: sign (1 = negative). bit 6: another byte follows. bits 0–5: value bits 0–5. |
| 1–3 | bit 7: another byte follows. bits 0–6: the next 7 value bits. |
| 4 | All 8 bits are the next value bits (only reached after bytes 1–3 all had bit 7 set). |

```text
fn read_index(r) -> i32:
    b0 = r.u8()
    value = b0 & 0x3f
    if b0 & 0x40:
        shift = 6
        for i in 1..=4:
            b = r.u8()
            if i == 4:
                value |= b << shift          # the 5th byte has no continuation bit
                break
            value |= (b & 0x7f) << shift
            shift += 7
            if b & 0x80 == 0: break
    return if b0 & 0x80 { -value } else { value }
```

Values below 64 in magnitude take one byte. The writer takes `Abs(value)`, so
`i32::MIN` can't be written correctly, and a negative zero (`0x80`) reads as 0.

### String (`FString`)

`Core/Src/UnMisc.cpp`, `operator<<(FArchive&, FString&)`.

```text
count: index
if count >= 0: count bytes, Latin-1
else:          -count u16s, UTF-16LE
```

`count` **includes the null terminator**, which is stored. An empty string is
written as `count = 0` with nothing after it; a string that reads as just the
terminator (`count = 1`) is also empty. The writer uses the single-byte form
when every character is at most `0xFF`.

## File layout

```text
offset 0                     Summary
Summary.NameOffset           Name table     (NameCount entries)
                             Export data    (each export's serialized object)
Summary.ImportOffset         Import table   (ImportCount entries)
Summary.ExportOffset         Export table   (ExportCount entries)
                             end of file
```

That's the order `UObject::SavePackage` writes the sections in: the summary
(with placeholder values), the names, each export's data in export-table
order, the imports, the exports, and then it seeks back to 0 and writes the
summary again with the real counts and offsets. Every package in the UT2004
install has exactly this order, with the export data contiguous and the export
table ending at the end of the file.

A reader shouldn't rely on the order, only on the offsets in the summary:
the loader seeks to each table's offset and reads it, and seeks to each
export's `SerialOffset` to load it. Nothing else in the container is located
by position, but see [Absolute offsets inside export data](#absolute-offsets-inside-export-data).

## Summary (`FPackageFileSummary`)

`Core/Src/UnLinker.cpp`, `operator<<(FArchive&, FPackageFileSummary&)`.

| Field | Type | Notes |
|---|---|---|
| `Tag` | `u32` | `0x9E2A83C1` (`PACKAGE_FILE_TAG`), bytes `C1 83 2A 9E`. Anything else isn't a package; the engine stops reading the summary there. Tripwire's engine (Red Orchestra, Killing Floor) writes `0x9E2A83C2` (bytes `C2 83 2A 9E`) instead; UEViewer accepts both. |
| `FileVersion` | `u32` | Low 16 bits: engine version (128). High 16 bits: licensee version (29 for UT2004; 0 in older files). |
| `PackageFlags` | `u32` | `PKG_*`; see below. |
| `NameCount` | `i32` | |
| `NameOffset` | `i32` | Absolute file offset. |
| `ExportCount` | `i32` | |
| `ExportOffset` | `i32` | |
| `ImportCount` | `i32` | |
| `ImportOffset` | `i32` | |
| `Guid` | `guid` | Version ≥ 68. Identifies the package; see [Generations](#guid-and-generations). |
| `GenerationCount` | `i32` | Version ≥ 68. A plain `i32`, not an `index`. |
| `Generations` | `GenerationCount` × (`ExportCount: i32`, `NameCount: i32`) | Version ≥ 68. |

Before version 68 the `Guid` and generations are replaced by
`HeritageCount: i32, HeritageOffset: i32`, pointing at a table of
`HeritageCount` GUIDs elsewhere in the file; the last one is the package's
GUID, and the engine makes up a single generation from `ExportCount` and
`NameCount`. `PACKAGE_MIN_VERSION` is 60: older files make the engine ask
before loading. Name table entries changed at version 64 (see below).

When saving, the engine always writes the current version, `128 | 29 << 16`
(the licensee half only when `GSys->LicenseeMode` is set).

### Package flags

`Core/Inc/UnObjBas.h`, `EPackageFlags`.

| Flag | Value | Meaning |
|---|---|---|
| `PKG_AllowDownload` | `0x0001` | Clients may download it. `SavePackage` always sets this. |
| `PKG_ClientOptional` | `0x0002` | Optional for clients. |
| `PKG_ServerSideOnly` | `0x0004` | Only needed on the server. |
| `PKG_BrokenLinks` | `0x0008` | Set in memory when imports failed to resolve; not meaningful on disk. |
| `PKG_Unsecure` | `0x0010` | Not trusted. |
| `PKG_Official` | `0x0020` | Official package: no downloads or download replacements. Set when saving if `[Packages] SavePackagesAsOfficial` is true in `Official.ini`. |
| `PKG_ExtraDownloadFile` | `0x4000` | Not a real package; a file to download (e.g. `.ogg`). |
| `PKG_Need` | `0x8000` | The client needs to download it. |

In the UT2004 install the values seen are `0x21`, `0x01`, `0x20`, `0x05`,
`0x24` and `0x25`.

## Name table

`Core/Src/UnName.cpp`, `operator<<(FArchive&, FNameEntry&)`. `NameCount`
entries starting at `NameOffset`:

| Field | Type | Notes |
|---|---|---|
| `Name` | `string` | Version ≥ 64. Before 64, a null-terminated Latin-1 string with no length. The engine truncates to 63 characters (`NAME_SIZE` is 64). |
| `Flags` | `u32` | Object flags (`RF_*`, below). |

Every `name` in the file is an index into this table, and every name is
case-insensitive, as names are everywhere in Unreal.

The loader only keeps a name if `Flags` has one of the `RF_LoadForClient`,
`RF_LoadForServer` or `RF_LoadForEdit` bits for the current context; others
become `None`. That's how editor-only names are dropped from a game client.
The other bits are whatever the in-memory name had when the package was saved
(e.g. `RF_TagExp`, `0x10`, is left on by the save). Common values in UT2004:
`0x00070010` (all three contexts), `0x00040010` (editor only) and `0` (no
context).

The writer sorts names by how often they're used, most used first, so `None`
is usually, but not necessarily, index 0. (With a conformal save, see below,
the previous generation's names keep their indices and only the new ones are
sorted.)

## Object references

This is the indexing scheme the import and export tables, and object data,
use for "an object", in this package or another. It's an `i32` (an `index`
on disk, except where noted) that is one of:

| Value | Refers to |
|---|---|
| `0` | Nothing (`None`/null). In a few fields it has a specific meaning instead; see below. |
| `n > 0` | Export `n - 1`. |
| `n < 0` | Import `-n - 1`. |

So exports are numbered 1, 2, 3, ... and imports −1, −2, −3, ...
(`ULinkerLoad::IndexToObject`). The same scheme is used for object references
inside export data (`ULinkerLoad::operator<<(UObject*&)`).

Note that the indices are only meaningful **within one package**. Another
package is never referred to by index: an import names the object it wants,
and the loader resolves it by name when it loads the other package (see
[Resolving imports](#resolving-imports)).

## Import table

`Core/Src/UnLinker.cpp`, `operator<<(FArchive&, FObjectImport&)`.
`ImportCount` entries starting at `ImportOffset`:

| Field | Type | Notes |
|---|---|---|
| `ClassPackage` | `name` | The package that defines the object's class, e.g. `Core`, `Engine`. |
| `ClassName` | `name` | The object's class, e.g. `Package`, `Class`, `Texture`. |
| `PackageIndex` | **`i32`** | The import's outer, as an object reference. **A plain 4-byte `i32`, not an `index`.** |
| `ObjectName` | `name` | |

An import's outer is always another import (`PackageIndex < 0`), or `0` for a
top-level package. A top-level import must be `Core.Package` (`ClassPackage =
Core`, `ClassName = Package`); its `ObjectName` is the package to load, found
by file name on the search paths. Groups within another package are imports of
class `Core.Package` whose outer is another import. For example, from
`DM-Rankin.ut2`:

```text
-2   Core.Package   outer 0    HumanoidArchitecture
-3   Core.Package   outer -2   Bases                  → HumanoidArchitecture.Bases
-4   Engine.Texture outer -3   bas02HAb               → HumanoidArchitecture.Bases.bas02HAb
```

An import's full path is its outer chain, joined with `.`, and its full name
is `ClassName Path` (`ULinker::GetImportFullName`).

Since the class package and name are both names, the class of an import needs
no import of its own. (It does get one if the package refers to the class
object itself, e.g. as some export's class.)

## Export table

`Core/Src/UnLinker.cpp`, `operator<<(FArchive&, FObjectExport&)`.
`ExportCount` entries starting at `ExportOffset`:

| Field | Type | Notes |
|---|---|---|
| `ClassIndex` | `index` | The object's class, as an object reference. **`0` means the export is itself a class** (its class is `Core.Class`). |
| `SuperIndex` | `index` | For structs (classes, structs, states and functions): the parent struct (`UStruct::SuperField`), as an object reference. `0` for none, and for everything else. |
| `PackageIndex` | **`i32`** | The export's outer, as an object reference. **A plain 4-byte `i32`, not an `index`.** `0` means the package itself. |
| `ObjectName` | `name` | |
| `ObjectFlags` | `u32` | `RF_*`, masked to `RF_Load` (the flags that are saved). |
| `SerialSize` | `index` | Size in bytes of the export's data. |
| `SerialOffset` | `index` | Absolute file offset of the export's data. **Only present if `SerialSize != 0`.** |

An export's outer is always another export (`PackageIndex > 0`) or the
package (`0`); the writer asserts this. Groups are exports whose class is
`Core.Package`. An export's full name is `ClassName Package.Group.Object`
(`ULinker::GetExportFullName`).

The package the export's class comes from (`GetExportClassPackage`) is:

- `ClassIndex < 0`: the class is an import; its class package is the `ObjectName` of
  the import's outer (which must be an import).
- `ClassIndex > 0`: the class is defined in this package.
- `ClassIndex == 0`: `Core` (the class is `Core.Class`).

When loading, the engine reads exactly `SerialSize` bytes at `SerialOffset` by
calling the class's `Serialize`, and fails if it reads a different amount.

**Empty exports.** An export with `SerialSize = 0` has no data. In the UT2004
install these are all placeholders: `ClassIndex = 0`, `ObjectName = None`,
`ObjectFlags = 0`. A conformal save (below) writes one for each export of the
previous generation that no longer exists, to keep the other exports'
indices.

### Object flags

`Core/Inc/UnObjBas.h`, `EObjectFlags`. Only the `RF_Load` flags are saved
with exports:

| Flag | Value | Meaning |
|---|---|---|
| `RF_Transactional` | `0x00000001` | Supports undo/redo in the editor. |
| `RF_Public` | `0x00000004` | Visible outside the package. **Only public exports can be imported** by another package. |
| `RF_SourceModified` | `0x00000020` | Modified relative to source files. |
| `RF_Final` | `0x00000080` | Not visible outside the class. |
| `RF_PerObjectLocalized` | `0x00000100` | Localized by instance name, not by class. |
| `RF_Protected` | `0x00000800` | Protected property. |
| `RF_LoadForClient` | `0x00010000` | Load in a game client. |
| `RF_LoadForServer` | `0x00020000` | Load in a server. |
| `RF_LoadForEdit` | `0x00040000` | Load in the editor. |
| `RF_Standalone` | `0x00080000` | Keep even if unreferenced. |
| `RF_NotForClient` | `0x00100000` | Don't load in a game client. |
| `RF_NotForServer` | `0x00200000` | Don't load in a server. |
| `RF_NotForEdit` | `0x00400000` | Don't load in the editor. |
| `RF_HasStack` | `0x02000000` | Has an execution stack (state code). |
| `RF_Native` | `0x04000000` | Native (classes). |

The loader only creates an export if its `ObjectFlags` has one of the
`RF_LoadFor*` bits for the current context, like names.

## Resolving imports

`ULinkerLoad::VerifyImport`. This is how references between packages work,
and why there's no cross-package index to keep consistent:

1. A top-level import (`PackageIndex = 0`) loads the package file named by its
   `ObjectName`.
2. Any other import first resolves its outer, and uses the same package
   (the one at the top of its outer chain).
3. In that package, it looks for an export whose `ObjectName`, class name
   and class package (from `GetExportClassName`/`GetExportClassPackage`)
   all equal the import's. The comparison is by name, case-insensitively.
4. The export's outer must match the import's outer: if the import's outer is
   the top-level package, the export's `PackageIndex` must be 0; if it
   resolved to export `j`, the export's `PackageIndex` must be `j + 1`.
   **Quirk:** an export with `PackageIndex = 0` is also accepted when the outer
   doesn't match. So an import of `Pkg.Group.Obj` can resolve to a top-level
   `Pkg.Obj`.
5. The export must be `RF_Public`. Otherwise loading fails (or the import is
   left unresolved, with `LOAD_Forgiving`).
6. If nothing matches, a public, native, transient object of that class
   and name already in memory is accepted. Otherwise the import fails.

Legacy quirk: an import of class `Mesh` that isn't found is retried as
`LodMesh`.

So rebuilding a package that others import from doesn't break them as long
as the names, classes, outers and `RF_Public` flags they import stay the same.
The indices can change freely.

## Finding packages

A package is found by its name (`appFindPackageFile`, `Core/Src/UnMisc.cpp`):
the engine tries each of the game's `Paths` (`[Core.System]` in its ini) in
turn. A path is a folder and a file pattern, `../Textures/*.utx`, relative to
the game's `System` folder: the engine looks for the file named the package's
name and the pattern's extension (what follows the `*`) in the folder (what
comes before it), and the first that exists is the package.

A mod's `Paths` (with UCC's `-mod=`) come from its configuration, which UCC
makes from the game's `Default.ini` changed by the mod's (`+Paths=` adds,
`-Paths=` removes). They're still relative to the game's `System` folder, so
a mod's own folders are written `../MyMod/System/*.u`.

## GUID and generations

Each package has a GUID, generated when it is first saved, and a list of
*generations*, each recording the `ExportCount` and `NameCount` of one save.
These exist for network play, not for loading.

Over the network, objects and names are sent as indices into the concatenated
export and name tables of every package in the `UPackageMap` (`Core/Src/UnCoreNet.cpp`). A client and
server with different builds of a package (same GUID) agree on a generation,
the older of the two, and only use the exports and names that existed in it.
That only works if a newer build keeps the older one's indices, which is what
a **conformal save** does (`SavePackage` with a `Conform` linker, used by
`ucc conform`): it copies the old GUID and generations, keeps the old names at
their old indices, keeps old exports at their old indices (with empty
placeholders for deleted ones), puts anything new after them, and appends a
new generation. A normal save makes a new GUID and a single generation.

Most packages in UT2004 have one generation; 39 have more (`Engine.u` has 77).

## Absolute offsets inside export data

The container has no other absolute offsets, but some export data does:
`TLazyArray` (`Core/Inc/UnTemplate.h`), used for large arrays such as texture
mipmaps and sounds' data, is written as an `i32` absolute file offset of the
end of the array (`SeekPos`), followed by the array. The loader uses it to skip
the array and load it later, and carries on reading from `SeekPos`, wherever the
array really ends. Before version 62 there's no `SeekPos`: only the array, and
the loader works out where it ends. So **moving an export's data within the
file breaks it** unless those offsets are fixed up, which needs knowledge of the
object's format. Copying export data verbatim is only safe at the same offset.
It also means that the same texture or sound has different bytes in two
packages if its data is at different offsets, which is why `pkg diff` reads
them rather than comparing their bytes.

usagi (`LazyArray` in `src/archive.rs`) skips to `SeekPos` when it's after
the end of the array, as the engine does, and rejects one before it, which
would mean reading the array's own bytes again as what follows it. When
writing, it works out `SeekPos` from where the data will be in the file.

## Tagged properties

Most objects' data starts with their *tagged properties*: the script-visible
properties whose values differ from their class's defaults (`UObject::Serialize`
in `Core/Src/UnObj.cpp`, then `UStruct::SerializeTaggedProperties` in
`Core/Src/UnClass.cpp`). Each is a tag followed by its value, and the list
ends with the name `None`. What follows is the object's native data, if its
class has any: a texture's mipmaps, a mesh's vertices, a function's bytecode.

usagi reads them as described here; `usagi pkg obj` prints them. This was
checked on the 1,703 packages of a Red Orchestra install with Darkest Hour
(textures, meshes, sounds, scripts and maps): every object's properties read
to their `None`.

### Where they are

- An object with `RF_HasStack` (such as an actor in a map) starts with its
  state frame (`FStateFrame`): `Node` (an object reference), `StateNode` (an
  object reference), `ProbeMask` (`u64`), `LatentAction` (`i32`) and, if
  `Node` isn't 0, the offset in its code (a compact index). The properties
  follow it.
- A class (`ClassIndex` 0) has no tagged properties at the start: its data is
  its `UStruct`, `UState` and `UClass` fields (including its bytecode; see
  [Classes](#classes-states-functions-and-structs)), and its default
  properties come at the end, as tagged properties.
- Every other object starts with its properties. Objects of native classes
  with no script properties (functions, properties, enums, ...) start with
  `None` alone.

### The tag (`FPropertyTag`)

| Field | Type | Notes |
|---|---|---|
| `Name` | compact index | A name. `None` ends the list, and the tag has nothing else. |
| `Info` | `u8` | Bits 0-3: the type. Bits 4-6: the size. Bit 7: an array index follows, or for a bool, its value. |
| `StructName` | compact index | A name. Only for a struct (type 10). |
| `Size` | `u8`, `u16` or `i32` | Only if bits 4-6 are 5, 6 or 7. |
| `ArrayIndex` | 1, 2 or 4 bytes | Only if bit 7 is set and the type isn't bool. |

Bits 4-6 of `Info` are the value's size: 0 to 4 for 1, 2, 4, 12 and 16
bytes, and 5, 6 and 7 for a size in a `u8`, `u16` or `i32` after the tag.

The array index is the element of a static array (`var int Foo[4]`). If the
first byte's top bit is clear, it's the index; if the top two bits are `10`,
the index is the other 6 bits and the next byte (big-endian, 14 bits);
if they're `11`, it's the other 6 bits and the next three bytes (30 bits).

The types (`Core/Inc/UnNames.h`), and their values (`SerializeItem`):

| Type | Name | Value |
|---|---|---|
| 1 | `ByteProperty` | `u8`. An enum's value is its number: which enum isn't stored. |
| 2 | `IntProperty` | `i32` |
| 3 | `BoolProperty` | None: the value is bit 7 of `Info`, and the size is 0. |
| 4 | `FloatProperty` | `f32` |
| 5 | `ObjectProperty` | An object reference (compact index). |
| 6 | `NameProperty` | A name (compact index). |
| 7 | `DelegateProperty` | An object reference, then a name: the function. |
| 8 | `ClassProperty` | An object reference. |
| 9 | `ArrayProperty` | A dynamic array: see [Arrays](#arrays). |
| 10 | `StructProperty` | A struct: see [Structs](#structs). |
| 11 | `VectorProperty` | 3 `f32`s. Not in Red Orchestra's packages: a vector is a struct. |
| 12 | `RotatorProperty` | 3 `i32`s. Not in Red Orchestra's packages: a rotator is a struct. |
| 13 | `StrProperty` | An `FString`. |
| 14 | `MapProperty` | Not in Red Orchestra's packages. |
| 15 | `FixedArrayProperty` | Not in Red Orchestra's packages, but for two tags in one Darkest Hour map, whose name (`None,Tree_round_Lowpoly3,1All_Trees_veg`) isn't a property's. The engine skips them by their size. |

When the engine loads an object, it looks each tag's name up in the class.
A property it doesn't find, or whose type or struct name doesn't match, is
skipped by its size, with a warning. So a reader without the classes can skip
any property by its size, except, from licensee version 28, a struct
(below).

### Structs

From licensee version 28 (`0x1C`; UT2004 and Red Orchestra are 29), a
struct's value is itself a list of tagged properties ending in `None`, except
for `Vector`, `Rotator` and `Color`, which are stored in binary
(`UStructProperty::SerializeItem`). Before it, every struct is stored in
binary: its fields in order, with no tags, so reading one needs its
definition.

In binary, `Vector` is `X`, `Y`, `Z` (`f32`s), `Rotator` is `Pitch`, `Yaw`,
`Roll` (`i32`s), and `Color` is `B`, `G`, `R`, `A` (bytes), in the order the
struct declares them in `Object.uc`.

**The size in a tagged struct's tag can be wrong**, and the loader ignores
it: from licensee version 28, it reads the struct by its tags, and doesn't
seek to where the size says it ends. The size is wrong because of how the
engine works it out when it saves: it serializes the value to a counting
archive (`FArchiveCountSize`), and to build each tag inside the struct, it
counts that property's value with a second counting archive whose
`MapObject` and `MapName` are the first's, which aren't overridden and return
0. So every object and name inside the struct is counted as one byte. When
the real index takes 3 bytes or more (an index of 8,192 or more), the
property's real size is 3 or more, so its tag gets a size byte (bits 4-6 are
5), which the struct's size didn't count. A struct's size is short by one
byte for each such property in it. It can be long, too: a size of 1, 2, 4,
12 or 16 has no size byte, so a property whose real size is 4, counted as 3,
gets a size byte in the count that it doesn't have in the file. This happens in big maps, where export
and name indices are large: an actor's `Region`, whose `Zone` is an object.

So a tagged struct must be read by its tags, as usagi does.

### Arrays

A dynamic array's value is its length (a compact index), then its elements,
each as `SerializeItem` writes the element type. The tag doesn't say what the
element type is, so the elements can't be read without the class, except
that an array of tagged structs is self-describing.

The size of an array of tagged structs is wrong in the same way as a
struct's (Materials of a static mesh in a big map, for example), and in some
other ways too: Darkest Hour's class defaults have arrays of structs whose
size is 2 bytes short, with no large indices involved, and its
`RandomAttachmentGroups` (structs holding structs holding arrays of structs)
is 6 bytes long in `DH_OpelBlitzSupport`. The loader doesn't look at it
([below](#reading-by-the-declarations)).

Without the declarations, usagi takes an array's elements to be tagged
structs if they read as such (each a non-empty list of properties of known
types ending in `None`), and either end where the tag's size says, or a tag
follows them. If a property's tag is also where the size says, the size
wins if the rest of the list reads from there to its `None`, and so does it
if the rest doesn't read from where the elements end; otherwise they win.
Reading the rest is how an array whose size is wrong is told apart from
elements that only happen to read as structs and swallow the properties
after them. (While reading the rest, an array in it ends where its elements
do, without reading on again.) A `None` where the size says doesn't count:
in a short array, the size can end at the `None` that ends its last element.
Otherwise it skips the array by its size. This is a guess, and it's wrong
for some of Darkest Hour's arrays: an array of names whose bytes happen to
read as structs, followed by properties. With the declarations, nothing is
guessed.

### Reading by the declarations

The loader reads each property by its declaration, which it finds by the
tag's name in the class (or, for a struct's properties, the struct) and its
superclasses (`UStruct::SerializeTaggedProperties`):

1. If there's no such property, the value is skipped, by the tag's size.
2. Old packages: a static array saved before the property became a dynamic
   array (the tag's type is the array's element type) is read as one element
   at the tag's array index; and a byte saved before the property became a
   float is read as a byte.
3. If the tag's type isn't the property's (`GetID`, the index of its class's
   name: a `ClassProperty`'s is `ObjectProperty`'s), the array index is
   beyond a static array's size, a struct's name isn't the property's struct's,
   or the property isn't stored (`CPF_Native`, or `CPF_Transient`), the value is
   skipped, by its size.
4. Otherwise, it's read as the declaration's type reads it (`SerializeItem`),
   whatever the tag's size says. From licensee version 28, that's where it
   ends. Before it, the loader then seeks to where the tag's size says it
   ends, if that's elsewhere (for a struct that has changed).

`SerializeItem` reads a byte, int, float or pointer as such; a bool inside
an array or struct as a byte (a property's own bool is in its tag); an
object or name as a compact index; a string as an `FString`; a delegate as an
object and a name; a dynamic array as its length (a compact index) and its
elements; a static array (`FixedArrayProperty`) as its elements; a struct as
[above](#structs), and in binary by its declaration (its own properties, then
its superclass's, each element of a static array in turn, except those that
aren't stored); and a map (`MapProperty`) as nothing at all.

usagi reads tagged properties this way when it can find the declarations: in
the package or the packages it imports, which it finds as
[the engine does](#finding-packages). A class's declarations are its
`Children`, a chain of fields through each one's `Next`, and its superclass is
its `SuperField`. For a property whose declaration can't be found, because a
package or a superclass can't be read, it guesses as above. This reads every
class's defaults in UT2004's, Red Orchestra's and Darkest Hour's `.u` files
(15,147 classes) to their last byte.

### Classes declared in C++

Some classes are in no package: the engine declares them in C++ alone
(`IMPLEMENT_CLASS` with no `.uc` file), and makes their properties'
declarations in the class's `StaticConstructor` when it starts. A
package's import of one (`Engine.StaticMesh`) resolves to no export.
usagi keeps those it needs in a table (`NATIVE_CLASSES`, in
`crates/usagi-pkg/src/native.rs`), transcribed from the engine's source:
each class's superclass (from its `DECLARE_CLASS`), its properties and
structs, the defaults its `StaticConstructor` sets, and its hidden
categories. A class a package exports is used before the table's.

The constructor declares each property with `CPP_PROPERTY` and no category;
`UStruct::AddCppProperty` adds each to the front of the class's
`Children`, so the engine goes through them in the reverse of the order
they're declared in, which is the order a struct's members are in binary.

| Class | Extends | Properties |
|---|---|---|
| `Engine.StaticMesh` (`UStaticMesh::StaticConstructor`, `Engine/Src/UnStaticMesh.cpp`) | `Engine.Primitive` | `UseSimpleLineCollision`, `UseSimpleBoxCollision` (default true), `UseSimpleKarmaCollision` (default true), `UseVertexColor` (bools, `CPF_Edit`), and `Materials` (`CPF_Edit`, `CPF_EditConstArray`), an array of `StaticMeshMaterial`: `Material` (a `Material`) and `EnableCollision` (a bool). It hides `Object`. |
| `Engine.Primitive` (`Engine/Inc/UnPrim.h`) | `Core.Object` | none |
| `Engine.Mesh` (`Engine/Inc/UnMesh.h`), `Engine.LodMesh` (`UnLodMesh.h`), `Engine.SkeletalMesh` (`UnSkeletalMesh.h`) | `Engine.Primitive`, `Engine.Mesh`, `Engine.LodMesh` | none |
| `Engine.Font` (`Engine/Inc/UnTex.h`) | `Core.Object` | none |
| `Engine.Viewport` (`Engine/Inc/UnCamera.h`) | `Engine.Player`, which a package exports | none |
| `Engine.LevelBase`, `Engine.Level`, `Engine.Client`, `Engine.RenderResource`, `Engine.VertexStreamBase`, `Engine.VertexBuffer`, `Engine.TerrainSector`, `Engine.FluidSurfacePrimitive`, `Engine.Model`, `Engine.ConvexVolume`, `Engine.StaticMeshInstance`, `Engine.MeshInstance`, `Engine.TerrainPrimitive`, `Engine.IndexBuffer`, `Engine.PendingLevel`, `Engine.AudioSubsystem`, `Engine.RenderDevice` (`UnLevel.h`, `UnCamera.h`, `UnRenderResource.h`, `UnTerrain.h`, `UnFluidSurface.h`) | the chain of each, ending at `Core.Object`, `Engine.Primitive` or `Core.Subsystem` | none |
| `Core.Field`, `Core.Enum` (`Core/Inc/UnClass.h`), `Core.Property` (`Core/Inc/UnType.h`) | `Core.Object`, `Core.Field`, `Core.Field` | none |

In UT2004's source, `UStaticMesh` is the only class saved in packages
that's declared this way and has properties; the others with a
`StaticConstructor` that declares some are subsystems, drivers, clients
and factories, whose settings are in `.ini` files. Every one of Red
Orchestra's 19,642 static meshes' tags and Killing Floor's 4,963 are read
by these declarations, with none skipped.

### A class's defaults

A class's tagged properties are only what it changes. The loader starts the
class's defaults as a copy of its superclass's, with zero for the properties
the class adds (`UClass::Serialize` calls `UObject::InitClassDefaultObject`,
whose `InitProperties` copies them), then reads each tag into the element it
names, replacing it whole: a dynamic array or a struct is replaced, not
merged. When it saves a class, it writes a tag for every element of every
stored property that differs from the superclass's (`UProperty::Matches`), or
from zero for a property the superclass doesn't have (one past the end of its
defaults, by offset). Nothing records what a class sets to the value it
inherits. [DEFAULTS.md](DEFAULTS.md) describes how usagi works out a class's
defaults from this, which `usagi pkg defaults` prints.

## Native data

After an object's tagged properties (after their `None`) comes its class's
native data, written by the class's C++ `Serialize` after `Super::Serialize`
has written the properties. Its layout depends on the class, and isn't
described anywhere in the data: a reader has to know the class. `usagi pkg
export` writes it, unread, to an object's `.bin` file.

### Classes, states, functions and structs

Each serializes its parent's data, then its own (`Core/Src/UnClass.cpp`). A
class's data comes right after its state frame, if it has one; a state's,
function's or struct's, after its tagged properties (`None` alone).

`UField`:

| Field | Type | Notes |
|---|---|---|
| `SuperField` | object | The superclass, parent state, or the function or struct this one overrides or extends. |
| `Next` | object | The next field of the struct this one is in. |

`UStruct`, after `UField`:

| Field | Type | Notes |
|---|---|---|
| `ScriptText` | object | The source code, a `TextBuffer`. |
| `Children` | object | The first of its fields. |
| `FriendlyName` | name | |
| `StructFlags` | `u32` | From licensee version 26 (`0x1A`). |
| `Line`, `TextPos` | `i32`, `i32` | Where it is in the source. |
| `ScriptSize` | `i32` | The size of the [bytecode](#bytecode) in memory. |
| `Script` | | The bytecode. |

`UState`, after `UStruct`: `ProbeMask` (`u64`), `IgnoreMask` (`u64`),
`LabelTableOffset` (`u16`) and `StateFlags` (`u32`).

`UClass`, after `UState`, then its default properties as tagged properties:

| Field | Type | Notes |
|---|---|---|
| `OldClassRecordSize` | `i32` | Up to version 61. |
| `ClassFlags` | `u32` | |
| `ClassGuid` | GUID | |
| `Dependencies` | array | Each a class (object), `Deep` (`u32`) and `ScriptTextCRC` (`u32`) (`FDependency`). |
| `PackageImports` | array of names | |
| `ClassWithin` | object | From version 62. |
| `ClassConfigName` | name | From version 62. |
| `HideCategories` | array of names | From version 99. |

An array is a compact index count, then the items.

`UFunction`, after `UStruct`:

| Field | Type | Notes |
|---|---|---|
| `ParmsSize` | `u16` | Up to version 63. |
| `iNative` | `u16` | Its native function number, or 0. |
| `NumParms` | `u8` | Up to version 63. |
| `OperPrecedence` | `u8` | |
| `ReturnValueOffset` | `u16` | Up to version 63. |
| `FunctionFlags` | `u32` | |
| `RepOffset` | `u16` | Only if replicated (`FUNC_Net`, `0x40`). |

A struct (`Core.Struct`) is `UStruct` alone.

A function's children are its properties: its parameters first, in the order
they're passed (`CPF_Parm`, `0x80`), then its return value (`CPF_ReturnParm`,
`0x400`, named `ReturnValue`) and its locals (no `CPF_Parm`). A state's children are its
functions, and a class's are its properties, functions, states, enums,
structs and constants. `Packages::own_functions`, `find_functions` and
`find_state_functions` read them as `FunctionDecl`s, through superclasses.

An operator's export is named by its **signature**, which UCC builds
(`CompileDeclaration`, `Editor/Src/UnScrCom.cpp`): its symbol spelled out
with `CppTags` (`==` is `EqualEqual`), `_`, `Pre` for a prefix operator, then
each parameter's type (`EqualEqual_IntInt`, `Subtract_PreFloat`). Its
symbol is the `FriendlyName` of its `UStruct`, and it's what a call finds the
function by, so overloads are the functions of one symbol, and
`OperPrecedence` is the operator's precedence (`operator(24)`). `skip`
parameters (`CPF_SkipParm`, `0x200`) are short-circuited (`&&`, `||`).

### Bytecode

The `ScriptSize` before a struct's code is its size **in memory**, which
isn't its size in the file: in memory, an object reference or a name takes 4
bytes, and in the file it's a compact index of 1 to 5. So the code can't be
skipped by its size. The loader reads it expression by expression
(`UStruct::SerializeExpr`), keeping count of the size in memory, until that
reaches `ScriptSize`; it fails if it doesn't match exactly. Jump offsets in
the code are offsets in memory too.

An expression is a token (`EExprToken`, `Core/Inc/UnStack.h`), a byte, then
what that token reads: values, and other expressions. A token from `0x70`
calls the native final function with that number; from `0x60`, the native
function `(token - 0x60) << 8 | next byte`. Both are followed by their
arguments, expressions up to `EX_EndFunctionParms` (`0x16`). So are
`EX_VirtualFunction` and `EX_GlobalFunction` (after a name),
`EX_FinalFunction` (after an object). A function call that's followed by an
`EX_DebugInfo` (`0x42`) whose version is 100 reads it as part of the call.
Tokens the engine doesn't read (`0x03`, `0x15`, `0x2B`, `0x35`, `0x3A` to
`0x3F`, `0x46`, `0x48` to `0x5F`) are an error.

The expressions are as `SerializeExpr` reads them, which isn't always what
they mean: `EX_BoolVariable` (`0x2D`) has nothing after it, since the
variable it's about is read as an expression of its own. An `EX_LabelTable`
(`0x0C`) must start 4-byte aligned in memory; its entries are a name and an
`i32` each (8 bytes in memory), up to the one named `None`.

Every class, state, function and struct in UT2004's and Red Orchestra's
and Darkest Hour's `.u` files reads this way to the last byte, and is
written back the same, byte for byte.

#### Disassembly

`usagi_pkg::disasm` (`pkg obj --code`, the TUI's Code tab, and `pkg diff`)
reads the expressions again as the engine runs them, which is what they
mean, rather than as `SerializeExpr` stores them:

- `EX_BoolVariable` is followed by the variable it reads, an expression
  (`execBoolVariable`, `Core/Src/UnCorSc.cpp`), so that expression is its
  operand, not a statement.
- `EX_DelegateFunction` (`0x43`) is followed by its call's arguments, up to
  `EX_EndFunctionParms`, which `SerializeExpr` reads as statements after it
  (`execDelegateFunction`).
- An `EX_DebugInfo` of version 100 after a call is part of it, as
  `HANDLE_OPTIONAL_DEBUG_INFO` reads it. Debug info is written only by UCC
  with `-debug` (`bEmitDebugInfo`).

So the tokens are first flattened, in the order they're stored, then read
again by those rules. Each expression's offset is where it starts in memory
(`Script::offsets`, which lays the code out as the loader does), so that
jump targets can be matched to statements.

Native numbers index the engine's table of native functions (`GNatives`),
which classes fill as their packages load (`IMPLEMENT_FUNCTION`): the
number isn't in the package that calls it, nor is the function imported.
`Packages::natives` finds them among the functions declared with a native
number (`iNative`) in the package and every package it imports, directly or
not.

### Property declarations

A property declaration (`IntProperty`, `ArrayProperty`, ...) is a field of a
class, struct or function: after its tagged properties, `UField`, then
`UProperty::Serialize` (`Core/Src/UnProp.cpp`), then its class's:

| Field | Type | Notes |
|---|---|---|
| `ArrayDim` | `i32` | A static array's size; 1 otherwise. |
| `PropertyFlags` | `u32` | `CPF_` flags. |
| `Category` | name | |
| `RepOffset` | `u16` | Only if replicated (`CPF_Net`, `0x20`). |
| `CommentString` | `FString` | Only with `CPF_CommentString` (`0x02000000`). |

then, by its class: `ByteProperty`, its enum (object, or 0);
`ObjectProperty`, its class; `ClassProperty`, its class and metaclass;
`DelegateProperty`, its function; `StructProperty`, its struct;
`ArrayProperty`, its element, `Inner` (a property, an object reference);
`FixedArrayProperty`, `Inner` and its count (`i32`); `MapProperty`, its key
and value (objects). `IntProperty`, `BoolProperty`, `FloatProperty`,
`NameProperty`, `StrProperty` and `PointerProperty` add nothing.

### Enums, constants and text buffers

After `UField`, an enum (`UEnum`) has its values, an array of names; a
constant (`UConst`), its value as source text, an `FString`. A text buffer
(`UTextBuffer`, a class's source code), after its tagged properties, has
`Pos` and `Top` (`i32`s) and `Text` (an `FString`).

### Textures (`Engine.Texture`)

`UTexture::Serialize` (`Engine/Src/UnTex.cpp`) writes only the mipmaps, with
`SerializeMips`; `UMaterial` and `UBitmapMaterial` write nothing of their own.
The mipmaps are an array of `FMipmap` (`Engine/Inc/UnTex.h`, its
`operator<<`):

| Field | Type | Notes |
|---|---|---|
| Count | compact index | The number of mipmaps, largest first. |

then for each mipmap:

| Field | Type | Notes |
|---|---|---|
| `SeekPos` | `i32` | The absolute offset in the file of the end of `Data` (see [Absolute offsets inside export data](#absolute-offsets-inside-export-data)). It's only there to skip the data; it's not needed to read it. |
| `Data` | compact index count, then that many bytes | The pixels, in the texture's `Format` (a `TLazyArray<BYTE>`, `Core/Inc/UnTemplate.h`). |
| `USize`, `VSize` | `i32`, `i32` | The mipmap's width and height. |
| `UBits`, `VBits` | `u8`, `u8` | Their base-2 logarithms: `USize` is `1 << UBits`. |

The texture's format isn't in the native data: it's the tagged property
`Format` (`ETextureFormat`, `Engine/Inc/UnRenderResource.h`), and when it
isn't stored, it's the default, 0 (`TEXF_P8`). How each format stores a
mipmap's pixels, with the number of textures of each in UT2004's
`Textures/*.utx`:

| `Format` | Name | Pixels | Textures |
|---|---|---|---|
| 0 | `TEXF_P8` | 1 byte per pixel: an index into the texture's `Palette` (a tagged property, a reference to a `Palette` object). | 559 |
| 1 | `TEXF_RGBA7` | Not found in UT2004's textures, so not described here. | 0 |
| 2 | `TEXF_RGB16` | Not found in UT2004's textures, so not described here. | 0 |
| 3 | `TEXF_DXT1` | BC1: 8 bytes per 4×4 block. | 2,992 |
| 4 | `TEXF_RGB8` | Not found in UT2004's textures, so not described here. | 0 |
| 5 | `TEXF_RGBA8` | 4 bytes per pixel, in the order **B, G, R, A** (`FColor` in memory on Intel; UModel reads it as BGRA8). | 663 |
| 6 | `TEXF_NODATA` | Not found in UT2004's textures, so not described here. | 0 |
| 7 | `TEXF_DXT3` | BC2: 16 bytes per 4×4 block. | 1,511 |
| 8 | `TEXF_DXT5` | BC3: 16 bytes per 4×4 block. | 3,860 |
| 9 | `TEXF_L8` | 1 byte per pixel, grey. | 0 |
| 10 | `TEXF_G16` | 2 bytes per pixel, grey. | 3 |
| 11 | `TEXF_RRRGGGBBB` | Not found in UT2004's textures, so not described here. | 0 |

A compressed mipmap smaller than a block (a 2×2 or 1×1 DXT mipmap) still
takes a whole block. Rows run top to bottom.

Every one of those 9,588 textures (objects of class `Texture` exactly, not
its subclasses) read this way to the last byte of its data, with each
mipmap's size matching its format and dimensions and its `UBits` and `VBits`
matching its size, except for mipmaps with no data at all: seven textures
have some (four of them their largest), and one has no mipmaps. Killing
Floor's and Red Orchestra's textures are the same, in `TEXF_P8`, `DXT1`,
`DXT3`, `DXT5`, `RGBA8` and `G16`. No texture in the three games is
`TEXF_RGB8` or `TEXF_L8`, and the engine never makes or converts one, so
how `TEXF_RGB8`'s bytes are ordered isn't known.

Things to allow for, from the engine and UModel (`Unreal/UnrealMaterial/
UnTexture2.cpp`):

- A mipmap's data can be empty; UModel uses the first mipmap that has data
  (it cites `DemoPlayerSkins.utx`). `usagi pkg export` writes the mipmaps
  before the first after the largest that's empty, and nothing if the
  largest is.
- A procedural texture (`bParametric`, such as `FireTexture`) has its data
  emptied when it's saved: it's made at run time.
- Before version 84, a texture with `bHasComp` has two arrays of mipmaps,
  and the first is thrown away.
- The engine's subclasses of `Texture` don't write anything of their own,
  so their data is a texture's too. usagi reads only textures from version 84
  (`Package::texture`).

The engine draws a `TEXF_P8` texture by its palette's colours as they are,
alpha included, except that with `bMasked`, the first is transparent black
(`FStaticTexture::GetTextureData` in `Engine/Src/UnTex.cpp`). Whether the
alpha is used depends on the material (`bAlphaTexture`, for one): 575 of
UT2004's 1,029 palettes have colours whose alpha isn't 255, and 21 textures
that are neither masked nor `bAlphaTexture` use such colours, as some
`TEXF_RGBA8` textures store alpha that's never used. `usagi pkg export`
keeps the alpha as it's stored.

UnrealEd exports DXT1, DXT3 and DXT5 textures as DDS (`UTextureExporterDDS`
in `Editor/Src/UnEdFact.cpp`): a DDS header, then every mipmap's data as it
is. It exports `TEXF_RGBA8` as TGA (`UTextureExporterTGA`), the rows of the
first mipmap bottom to top, the bytes as they are, since TGA is BGRA too.
`usagi pkg export` writes DDS the same way, and TGA too, but with the
header's alpha bits set to 8, where UnrealEd's are 0, so that readers keep
the alpha.

#### What the engine requires of a texture

For making a texture rather than reading one (`Texture::problems`, with a
`TextureSpec` of what its tagged properties say). From `UTexture::Init`,
`UTexture::PostLoad` (`Engine/Src/UnTex.cpp`), `FStaticTexture::GetTextureData`
and the renderer's upload (`FD3D9Texture::Cache` in
`D3D9Drv/Src/D3D9Resource.cpp`), and what UnrealEd's texture factory makes
(`UTextureFactory::FactoryCreateBinary`, `Editor/Src/UnEdFact.cpp`):

- **Properties.** `Format`, `USize`, `VSize`, `UBits`, `VBits`, `UClamp` and
  `VClamp` are saved when they differ from the defaults (P8, and 0 for the
  rest): a texture with none of them is 0 by 0. `UBits` and `VBits` are the
  base-2 logarithms of the sizes. Both sizes are powers of two (`Init`
  checks). `PostLoad` clamps `UClamp` and `VClamp` to `0..=Size`, so the
  factory sets them to the sizes.
- **Palette.** Only `TEXF_P8` has one; `PostLoad` drops it from the others, and
  makes a grey one for a P8 texture with none.
- **Formats.** The renderer uploads P8, RGBA8, DXT1, DXT3, DXT5 and G16
  (P8 and G16 are converted to RGBA8). `GetBytesPerPixel` has no size for
  `NODATA` and `RRRGGGBBB`, and the upload has no Direct3D format for RGBA7,
  RGB16, RGB8 and L8 (which has a size, and nothing makes it). The factory makes RGBA8 (from 24- and 32-bit images), P8, G16
  and DXT1, DXT3 and DXT5 (from DDS).
- **Mipmaps.** Mipmap `i` is `max(USize >> i, 1)` by `max(VSize >> i, 1)` with
  `UBits` and `VBits` to match. The factory makes the whole chain of a DDS
  as it comes (`dwMipMapCount`), and a single one for an image. The renderer
  uploads `min(count, log2(min(USize, VSize)) + 1)` of them, so a short chain
  is drawn as far as it goes (Darkest Hour's textures include chains that end
  at 4×4 or 32×32), and a longer one is cut off. A mipmap's data is
  `width × height × bytes per pixel` bytes (1 for P8 and L8, 2 for G16, 4 for
  RGBA8), or for DXT, a whole 4×4 block for a side under 4: `max(width, 4) ×
  max(height, 4)` pixels, at 4 bits (DXT1) or 8 (DXT3 and DXT5) each. The
  engine tolerates a mipmap after the first with no data, as noted above.
- **The export.** Class `Engine.Texture` (an import of class `Core.Class`
  named `Texture`, in an import of the package `Engine`). In Darkest Hour's
  `.utx` files, 4,581 of 5,048 textures have the flags `RF_Public |
  RF_Standalone | RF_LoadForClient | RF_LoadForServer | RF_LoadForEdit`
  (`0x000F0004`) and 467 have `RF_LoadFor*` alone (`0x00070000`: textures only
  their own package refers to); all of the maps' 5,445 have `0x000F0004`. The
  outer is a group (an export of class `Core.Package`) for all but 61 of the
  `.utx` textures and 661 of the maps'. Other packages refer to an object by an
  import, which finds it by path, so a texture that's to be used from another
  package needs `RF_Public`.

Checked on all 10,627 textures of class `Engine.Texture` in Red Orchestra
with Darkest Hour's packages: none has a problem (`tests/corpus.rs`,
`textures_meet_the_engines_requirements`).

### Sounds (`Engine.Sound`)

`USound::Serialize` (`Engine/Src/UnAudio.cpp`) writes, after the tagged
properties:

| Field | Type | Notes |
|---|---|---|
| `FileType` | name | The format of `Data`, such as `WAV`. |
| `Likelihood` | `f32` | From licensee version 2. |
| `Data` | `TLazyArray<BYTE>` | The sound file: `SeekPos` (see [Absolute offsets inside export data](#absolute-offsets-inside-export-data)), then a compact index count and the bytes. |

Its subclasses don't start with this: `UProceduralSound` and `USoundGroup`
call `UObject::Serialize` (`Super::Super`), then write their own data. A
`SoundGroup` writes, before licensee version 27, `Package`, an `FString`,
and from it, its `Sounds`, an array of object references (`SoundGroup` in
`src/media.rs`).

### Palettes (`Engine.Palette`)

`UPalette::Serialize` writes its colours, a `TArray<FColor>`: a compact index
count (256 in every palette in UT2004's textures), then 4 bytes each, in the
order **R, G, B, A** (`FColor`'s `operator<<`). Before version 66, the alpha
isn't stored right: the engine sets it to 255 when loading.

### Brushes' polygons (`Engine.Polys`)

A brush's polygons, as the editor built it: `UPolys::Serialize`
(`Engine/Inc/UnObj.h`) writes the number of polygons and `DbMax` (the same
number) as plain `INT`s, not compact indices, then each `FPoly`
(`operator<<` in `Engine/Src/UnModel.cpp`):

| Field | Type | Notes |
|---|---|---|
| `NumVertices` | compact index | At most 16 (`FPoly::MAX_VERTICES`): `Vertex` is an array of 16, which the engine would write past. A negative count reads no vertices. |
| `Base` | vector | The texture's origin. |
| `Normal` | vector | |
| `TextureU`, `TextureV` | vector | The texture's axes. |
| `Vertex` | vector × `NumVertices` | |
| `PolyFlags` | `DWORD` | `PF_` flags (`EPolyFlags`, `Engine/Inc/UnObj.h`). |
| `Actor` | object | The brush it came from (`ABrush`), or `None`. |
| `Material` | object | |
| `ItemName` | name | |
| `iLink` | compact index | The BSP surface, or the first identical polygon of its brush. |
| `iBrushPoly` | compact index | The polygon of the editor's brush it came from. |
| `PanU`, `PanV` | `SWORD` × 2 | Before version 78. Loading moves `Base` back along each texture axis by the panning over the axis's length squared. |
| `LightMapScale` | float | From version 106; older ones get 32. |

A vector (`FVector`) is three floats, X, Y and Z. Every one of the 396,937
`Polys` of Red Orchestra's packages and the 43,243 of Killing Floor's reads
this way to the end of its data.

### Skeletal meshes (`Engine.SkeletalMesh`)

After the tagged properties come, in turn, `UPrimitive`'s, `UMesh`'s (none),
`ULodMesh`'s and `USkeletalMesh`'s data (`Serialize` in
`Engine/Src/UnPrim.cpp`, `UnMesh.cpp`, `UnLodMesh.cpp` and
`UnSkeletalMesh.cpp`; the types in `Engine/Inc/UnLodMesh.h` and
`UnSkeletalMesh.h`). `TArray`s are a compact index count, then the items;
`UBOOL`s are 4 bytes.

| Part | Fields |
|---|---|
| `UPrimitive` | `BoundingBox` (`FBox`: min and max vectors, then `IsValid`, a byte); `BoundingSphere` (`FSphere`: a vector, and from version 62 a radius float). |
| `ULodMesh` | `InternalVersion` (`INT`), `ModelVerts` (`INT`), `Verts` (`TArray<DWORD>`, packed vertices), `Materials` (objects), `Scale`, `Origin` (vectors), `RotOrigin` (`FRotator`: pitch, yaw, roll `INT`s), `FaceLevel` (`WORD`s), `Faces` (`FMeshFace`: three wedge `WORD`s and a material `WORD`), `CollapseWedgeThus` (`WORD`s), `Wedges` (`FMeshWedge`: a vertex `WORD` and U, V floats), `MeshMaterials` (`FMeshMaterial`: `PolyFlags` and an index), `MeshScaleMax`, `LODHysteresis`, `LODStrength` (floats), `LODMinVerts` (`INT`), `LODMorph`, `LODZDisplace` (floats); from internal version 3, `bImpostorPresent` and `ImpostorProps` (material, location, rotation, scale, an `FColor`, three `INT` modes); from 4, `SkinTesselationFactor`. Before internal version 2 there's legacy data (`FMeshTri`s and more), which usagi doesn't read. |
| `USkeletalMesh` | `Points` (vectors), `RefSkeleton` (`FMeshBone`: name, flags, `VJointPos`, `NumChildren`, `ParentIndex`), `DefaultAnim` (object), `SkeletalDepth` (`INT`), `MultiBlends` (`VWeightIndex`: `WORD`s and an `INT`), `Weights` (`VBoneInfluence`: two `WORD`s), `TagAliases`, `TagNames` (names, pairwise: an alias and the bone it's on), `TagCoords` (`FCoords`: four vectors); then `LODModels` (`FStaticLODModel`, below), `DefaultRefMesh` (object), and the lazy arrays `RawVerts` (vectors), `RawWedges`, `RawFaces` (`VTriangle`: three `WORD`s, two bytes, a `DWORD`), `RawInfluences` (`FVertInfluence`: a float and two `WORD`s), `RawCollapseWedges`, `RawFaceLevel` (`WORD`s); from version 120 `AuthenticationKey` (`DWORD`); from 122 `KPhysicsProps` (object), `BoneCollisionSpheres` and `BoneCollisionBoxes` (a bone name, an offset, a radius float or radii vector, then from 124 `bBlockKarma` and from 125 `bBlockNonZeroExtent` and `bBlockZeroExtent`), `BoneCollisionBoxModels` (objects); from 127 `CollisionStaticMesh` (object). |

A `VJointPos` is an `FQuat` (X, Y, Z, W floats), a position vector,
`Length`, then **`XSize`, `XSize`, `ZSize`**: the engine writes `XSize`
twice and never `YSize`, and reads the second into `XSize`.

An `FStaticLODModel` is `SkinningStream` (`DWORD`s), `SmoothVerts`
(`FSkinPoint`: a vector and a packed normal `DWORD`), `SmoothStreamWedges`
(`INT`), `SmoothSections` and `RigidSections` (`FSkelMeshSection`: nine
`WORD`s, `MaterialIndex`, `FirstIndex`, `MinIndex`, `MaxIndex`,
`TotalVerts`, `MaxInfluences`, `ShaderIndex`, `FirstFace`, `TotalFaces`;
`TotalWedges` isn't stored), `SmoothIndexBuffer` and `RigidIndexBuffer`
(`FRawIndexBuffer`: `WORD`s and an `INT` revision), `RigidVertexStream`
(`FSkinVertexStream`: an `INT` revision, two `UBOOL`s, then
`FAnimMeshVertex`es of a position, a normal and U, V), the lazy arrays
`Influences`, `Wedges`, `Faces` and `Points`, then `DisplayFactor`,
`LODHysteresis` (floats), `DupVertCount`, `MaxInfluences` (`INT`s),
`bUniqueSubset` and `bUseSmoothing`.

A lazy array (`TLazyArray`, `Core/Inc/UnTemplate.h`) of anything is as a
sound's data is: from version 62, `SeekPos` (an `INT`, the absolute file
offset of its end), then the array, after which the engine carries on
from `SeekPos`.

Every one of Red Orchestra's 1,739 and Killing Floor's 398 skeletal meshes
reads this way to the end of its data; all are internal version 4.

### Animations (`Engine.MeshAnimation`)

`UMeshAnimation::Serialize` writes `InternalVersion` (`INT`), `RefBones`
(`FNamedBone`: name, flags, `ParentIndex`), `Moves` and `AnimSeqs`, each a
`TArray`:

- A move (`MotionChunk`) is `RootSpeed3D` (vector), `TrackTime` (float),
  `StartBone` (`INT`), `Flags` (`DWORD`), `BoneIndices` (`INT`s),
  `AnimTracks`, then `RootTrack`; a track (`AnalogTrack`) is `Flags`, then
  arrays of `KeyQuat` (`FQuat`s), `KeyPos` (vectors) and `KeyTime` (floats).
- A sequence (`FMeshAnimSeq`, `Engine/Src/UnMesh.cpp`) starts, from version
  115, with `Bookmark` (float); then `Name`, `Groups` (names),
  `StartFrame`, `NumFrames` (`INT`s), `Notifys`, and `Rate` (float, frames
  a second).
- A notify (`FMeshAnimNotify`) is `Time` (float, from 0 to 1 through the
  sequence), `Function` (name), and from version 112 `NotifyObject`.

All of Red Orchestra's 798 and Killing Floor's 188 read to the end of their
data.

### Models (`Engine.Model`)

A brush's or a level's BSP. After the tagged properties, `UPrimitive`'s
bounds (see skeletal meshes), then `UModel::Serialize`
(`Engine/Src/UnModel.cpp`; the types in `Engine/Inc/UnObj.h` and
`UnModel.h`). usagi reads models from version 110; before it, the light
maps and render data are in older forms, which it doesn't read. Compact
indices are marked *index*; `QWORD`s are 8 bytes.

| Field | Type |
|---|---|
| `Vectors`, `Points` | vectors |
| `Nodes` | `FBspNode`: `Plane` (`FPlane`: a vector and W), `ZoneMask` (`QWORD`), `NodeFlags` (byte), `iVertPool`, `iSurf`, `iChild[3]`, `iCollisionBound`, `iRenderBound` (*index*), `ExclusiveSphereBound` (sphere), before version 123 an `InclusiveSphereBound` (sphere), `iZone[2]`, `NumVertices` (bytes), `iLeaf[2]`, `iSection`, `iFirstVertex`, `iLightMap` (`INT`s) |
| `Surfs` | `FBspSurf`: `Material` (object), `PolyFlags` (`DWORD`), `pBase`, `vNormal`, `vTextureU`, `vTextureV`, `iBrushPoly` (*index*), `Actor` (object), `Plane`, `LightMapScale` (float) |
| `Verts` | `FVert`: `pVertex`, `iSide` (*index*) |
| `NumSharedSides`, `NumZones` | `INT`s; `NumZones` at most 64 (`Zones` is an array of 64, which the engine would write past) |
| `Zones` | `NumZones` of `FZoneProperties`: `ZoneActor` (object), `Connectivity`, `Visibility` (`QWORD`s), `LastRenderTime` (float) |
| `Polys` | object |
| `Bounds` | `FBox`es |
| `LeafHulls` | `INT`s |
| `Leaves` | `FLeaf`: `iZone`, `iPermeating`, `iVolumetric` (*index*), `VisibleZones` (`QWORD`) |
| `Lights` | objects |
| `RootOutside`, `Linked` | `UBOOL`s |
| `Sections` | `FBspSection`: `Vertices` (`FBspVertexStream`: `FBspVertex`es of a position, U, V, U2, V2 and a normal, then an `INT` revision), `Material` (object), `NumNodes` (`INT`), `PolyFlags` (`DWORD`), `iLightMapTexture` (`INT`) |
| `LightMaps` | `FLightMap`: `iTexture`, `iSurf`, `iZone`, `OffsetX`, `OffsetY`, `SizeX`, `SizeY` (*index*), `WorldToLightMap` (`FMatrix`: 16 floats), `LightMapBase`, `LightMapX`, `LightMapY` (vectors), `Bitmaps` (`FLightBitmap`: `LightActor` (object), `Bits` (bytes), `SizeX`, `SizeY`, `Stride`, `MinX`, `MinY`, `MaxX`, `MaxY` (`INT`s)), `Level` (object), `Revision` (`INT`) |
| `LightMapTextures` | `FLightMapTexture`: `Level` (object), `LightMaps` (`INT`s), `CacheId` (`QWORD`), `Revision` (`INT`), from version 116 `StaticTexture` (two lazy byte arrays, the mipmaps, then `Format` (byte), `Width`, `Height`, `Revision` (`INT`s)) |

All 396,951 models in Red Orchestra's folder (with Darkest Hour's maps)
and 43,245 in Killing Floor's read to the end of their data.

### Karma properties (`Engine.KMeshProps`)

A mesh's Karma mass properties and collision shapes (`UKMeshProps` in
`Engine/Inc/KTypes.h`): the inertia tensor's upper half (six floats; it's
symmetric: `[0 1 2; 1 3 4; 2 4 5]`), `COMOffset` (vector), then
`FKAggregateGeom`'s arrays. Each shape starts with its transform, an
`FMatrix` (16 floats, by rows; the last row is where it puts its origin):

| Shape | Then |
|---|---|
| `FKSphereElem` | `Radius` |
| `FKBoxElem` | `X`, `Y`, `Z`: its length (not radius) along each axis |
| `FKCylinderElem` | `Radius`, `Height` (the whole height) |
| `FKConvexElem` | `VertexData` (vectors); its planes aren't stored |

From version 113 the arrays are spheres, boxes, cylinders and convex
hulls. Before it there are no convex hulls, and the spheres are stored
twice: spheres, boxes, spheres, cylinders; the engine keeps the second.

All 6,418 in Red Orchestra's folder and 2,341 in Killing Floor's read to
the end of their data; nearly all their shapes are convex hulls.

### Static meshes (`Engine.StaticMesh`)

`UStaticMesh::Serialize` (`Engine/Src/UnStaticMesh.cpp`; the types in
`Engine/Inc/UnStaticMesh.h` and `UnkDOP.h`). usagi reads static meshes from
version 126; before it, their collision and vertices are in older forms.
After the tagged properties (a static mesh's are declared in C++, by
`UStaticMesh::StaticConstructor`, so no package declares them: its
`Materials`, an array of structs of `Material` and `EnableCollision`, are
read by their tags alone) and `UPrimitive`'s bounds:

| Field | Type |
|---|---|
| `Sections` | `FStaticMeshSection`: `IsStrip` (`UBOOL`), then `FirstIndex`, `MinVertexIndex`, `MaxVertexIndex`, `NumTriangles`, `NumPrimitives` (`WORD`s); an empty one's vertex indices are `INDEX_NONE`, as a `WORD` |
| `BoundingBox` | `FBox` |
| `VertexStream` | `FStaticMeshVertex`es (a position and a normal), then an `INT` revision |
| `ColorStream`, `AlphaStream` | `FColor`s, then an `INT` revision |
| `UVStreams` | `FStaticMeshUVStream`s: U, V floats, then `CoordinateIndex` and `Revision` (`INT`s) |
| `IndexBuffer`, `WireframeIndexBuffer` | `FRawIndexBuffer`s |
| `CollisionModel` | object |
| `kDOPTree` | `Nodes` (`FkDOPNode`: three minimum and three maximum floats, `bIsLeaf` (`UBOOL`), then two `WORD`s: a leaf's triangle count and start, or another's children), `Triangles` (`FkDOPCollisionTriangle`: three vertex `WORD`s and a material `WORD`) |
| `RawTriangles` | a lazy array of `FStaticMeshTriangle`: three vertices, `NumUVs` (`INT`, at most 8, as `UVs` is `[3][8]`), for each UV channel each vertex's U, V; three `FColor`s, `MaterialIndex` (`INT`), `SmoothingMask` (`DWORD`) |
| `InternalVersion` | `INT` |
| by licensee | licensee version `0x16`: a float, `SmoothingThreshold`; later ones: `MaxSmoothingAngles`, floats; earlier ones: nothing |
| `KPhysicsProps` | object (from version 100) |
| `AuthenticationKey` | `DWORD` (from version 120) |

UT2004, Red Orchestra and Killing Floor are licensee 29.

A placed static mesh's lighting, `UStaticMeshInstance` (from version 112),
is its baked vertex colours (`FRawColorStream`) and `Lights`
(`FStaticMeshLightInfo`: the light, `VisibilityBits` (bytes, a bit for each
vertex it reaches) and `Applied` (`UBOOL`)).

A convex volume, `UConvexVolume`, is `UPrimitive`'s bounds, `Faces`
(`FConvexVolumeFace`: an `FPlane` and its vertices), `Edges`
(`FConvexVolumeEdge`: two face and two vertex `INT`s) and a `BoundingBox`.

A vertex-animated mesh, `UVertMesh`, is `ULodMesh`'s data (see skeletal
meshes), then `VertexStream` (`FAnimMeshVertex`es and an `INT` revision),
`AnimVerts` (packed `DWORD`s), `FrameKeys` (floats), `AnimSeqs` (see
animations), `AnimNormals` (packed `DWORD`s), `FrameVerts` and `AnimFrames`
(`INT`s), `BoundingBoxes` and `BoundingSpheres`.

All of Red Orchestra's 19,618 static meshes, 2,516,481 instances and 2,225
convex volumes, and Killing Floor's 4,971, 115,076 and 200 and its 3
vertex-animated meshes, read to the end of their data.

### Terrain sectors (`Engine.TerrainSector`)

`UTerrainSector::Serialize` (`Engine/Src/UnTerrain.cpp`; `UnTerrain.h`).
After the tagged properties:

| Field | Type |
|---|---|
| bounds | before version 94, when a sector was a primitive: an `FBox` and an `FSphere`, skipped |
| `Info` | object (the `TerrainInfo`) |
| `QuadsX`, `QuadsY`, `OffsetX`, `OffsetY` | `INT`s |
| `BoundingBox` | from version 117, an `FBox`; before, its 8 corners (`FVector`s), which the engine makes a box around |
| `LightInfos` | `FTerrainSectorLightInfo`: the light, then `VisibilityBitmap` (bytes) |
| a vertex stream | before version 89: an object, skipped |
| a colour stream | before version 117: an `FRawColorStream`, skipped |

The rest (its index buffer, projectors and render passes) is serialized
only when neither loading nor saving. All of Red Orchestra's 371,941
sectors and Killing Floor's 3,492 read to the end of their data.

### Terrain infos (`Engine.TerrainInfo`)

`ATerrainInfo::Serialize` (`Engine/Src/UnTerrain.cpp`; `UnTerrain.h`). After
the tagged properties, from version 83 (older ones have an old heightmap and
decoration layers, which aren't read):

| Field | Type |
|---|---|
| `Sectors` | array of objects (`TerrainSector`s) |
| `Vertices` | array of `FVector`: the grid, `HeightmapX` by `HeightmapY` |
| `SectorsX`, `SectorsY` | `INT`s |
| `FaceNormals` | array of two `FVector`s (`FTerrainNormalPair`) |
| `ToWorld`, `ToHeightmap` | `FCoords` |
| `HeightmapX`, `HeightmapY` | `INT`s |
| `QuadVisibilityBitmap` | versions 86 and 87 only: array of `DWORD`s |
| `VertexColors` | from version 117: array of `FColor` |

It's a plain array each time, with no lazy arrays: 10 MB for a large map's
grid, but nothing in it depends on where it is. The rest (selected vertices,
decoration layer data, render passes) is serialized only when neither loading
nor saving.

### Levels (`Engine.Level`)

`ULevelBase::Serialize` and `ULevel::Serialize` (`Engine/Src/UnLevel.cpp`).
After the tagged properties, from version 98 (older levels start with old reach
specs, which aren't read):

| Field | Type |
|---|---|
| `Actors` | `ArrayNum` and `ArrayMax` (`INT`s, not compact indices), then `ArrayNum` objects, with no length of their own |
| `URL` | `FURL`, in the order `Protocol`, `Host`, `Map`, `Portal` (strings), `Op` (array of strings), `Port`, `Valid` (`INT`s) |
| `Model` | object |
| `ApproxTime` | `FLOAT` |
| `FirstDeleted` | object |
| `TextBlocks` | 16 objects |
| `TravelInfo` | array of `Key`, `Value` strings (`TMap<FString,FString>`'s pairs) |

The level's actors are exports of the package and refer to the level, so a map
is a package whose tables and level are written together.

### Fonts (`Engine.Font`)

`UFont::Serialize` (`Engine/Src/UnFont.cpp`). After the tagged properties,
from licensee version 29 (earlier fonts have pages, which the engine converts
when it reads them, so what it saves isn't what it read; they aren't read):

| Field | Type |
|---|---|
| `Characters` | array of `StartU`, `StartV`, `USize`, `VSize` (`INT`s), `TextureIndex` (byte) |
| `Textures` | array of objects (the glyphs' textures) |
| `Kerning` | `INT` |
| `CharRemap` | from version 69: array of pairs of `TCHAR`s (`u16` each: this is a Unicode build) |
| `IsRemapped` | from version 69: `INT` |

### Procedural sounds (`Engine.ProceduralSound`)

`UProceduralSound::Serialize` (`Engine/Src/UnAudio.cpp`) skips `USound`'s
data. After the tagged properties: `Likelihood` (`FLOAT`), `BaseSound`
(object), then `PitchModification`, `VolumeModification`, `PitchVariance` and
`VolumeVariance` (`FLOAT`s).

### Subclasses

A class that adds no `Serialize` of its own is written as the nearest
superclass that has a type: `Engine.Cubemap` has none, so it's a texture.
`Packages::resave` follows the class's superclasses to find it; with
`Package::resave` alone, only the class itself is known.

## Compressed packages (`.uz2`)

Packages for redirect downloads are compressed with `ucc compress` into
`<file>.uz2` (`Core/Inc/FFileManagerGeneric.h`, `FILECOPY_Compress`). The
file is a sequence of blocks, one per 32 KiB (`COPYBLOCKSIZE`) of the
original:

| Field | Type | Notes |
|---|---|---|
| `CompressedSize` | `u32` | At most 33096 (`MAXCOMPSIZE`). |
| `UncompressedSize` | `u32` | At most 32768. |
| `Data` | `CompressedSize` bytes | A zlib stream (zlib's `compress`). |

until the end of the file. Concatenating the decompressed blocks gives the
original package.

## Reading a package

1. Read the summary; check the tag; take the version from the low 16 bits.
2. Seek to `NameOffset` and read `NameCount` names.
3. Seek to `ImportOffset` and read `ImportCount` imports (resolving their
   names).
4. Seek to `ExportOffset` and read `ExportCount` exports.
5. For an export's data, read `SerialSize` bytes at `SerialOffset`.

Checks worth making, since the engine makes them: name indices in range,
object references in range, import outers that are imports, export outers
that are exports, top-level imports of class `Core.Package`, and export data
within the file.

`Package::read` reads the whole file into memory. `Package::open` reads only
steps 1 to 4, which is all that looking up a package's objects needs: the
summary's first block, the name table (reading a bigger block until the names
end), and the file from the import or export table, whichever is first, to the
end. The exports' data is read, as the whole file, the first time it's needed.
`Packages` opens packages this way, since a build looks up classes in many
packages but reads the data of few. If the file's size or modification time
has changed by then, reading the data panics, as the tables already read may
no longer be the file's. A `.uz2` file, or one whose names aren't between their
offset and the end of the file, is read whole, as `read` does.

## Writing a package

`Package::to_bytes` writes a package as `UObject::SavePackage` lays it out
(see [File layout](#file-layout)): the summary, the names, each export's data
in export order, the imports and the exports. `Summary::write` writes the
summary alone.

- The summary's counts and offsets are worked out from the tables. Its tag
  (`0x9E2A83C1` or Tripwire's `0x9E2A83C2`), version, flags, GUID and
  generations are kept as they are.
- Names are written as the engine writes them: Latin-1 when every character
  fits in a byte, UTF-16 when not, and an empty name as a count of 0. A file
  may store a name differently (an empty name as just its terminator, or text
  that fits in Latin-1 as UTF-16); it reads the same, but is written back in
  the engine's form, so the bytes differ.
- Compact indices are written in their shortest form, as the engine does.
- Export data is copied as it is. Because [it holds absolute file
  offsets](#absolute-offsets-inside-export-data), `to_bytes` refuses (with
  `Error::Unwritable`) when an export's data would land at a different offset
  than it has, rather than writing a package the engine can't read. Moving
  data needs it to be read and written again by its type (below).
- Summaries before version 68 (a heritage table in place of the GUID and
  generations) aren't written.

Checked on Red Orchestra with Darkest Hour's 701 packages (`.u`, `.utx`,
`.ukx`, `.uax`, `.usx` and `.rom`, up to 440 MB): every one is written back
byte for byte. `crates/usagi-pkg/tests/corpus.rs` does the check (ignored by
default: set `USAGI_PKG_CORPUS` to a folder of packages, and
`USAGI_PKG_CORPUS_SAMPLE=1` for only the largest of each extension). It
writes nothing to disk.

### Writing tagged properties

`write_properties` (`src/tagged.rs`) writes a list of properties as
`UObject::SerializeTaggedProperties` does, the inverse of `Package::properties`:
name, info byte (type in bits 0-3; size class in bits 4-6: 1, 2, 4, 12 or 16
bytes, or 1, 2 or 4 size bytes for the others; bit 7 for an array index, or a
`bool`'s value), struct name for structs, size, array index, value, and a
closing `None`. Names come from a `Names` trait (a `&Package` looks them up and
refuses names it doesn't have; an editable package will add them). Sizes use the
smallest form the engine picks. A value that doesn't fit its type, or a struct
with no name, is `Error::Unwritable`.

The engine's size for a struct or an array of structs counts the value with
`FArchiveCountSize`, whose nested archives write objects and names as one byte
(`MapObject`/`MapName` return 0 there): the writer counts them the same way, so
a rewritten tag is the size the engine would write, though nothing reads it.

Checked on the 701 packages' 3,552,019 exports, read by their declarations: 3,547,347
are written back byte for byte. The other 4,672 read back as the same
properties but differ in bytes, because the name table lists `None` twice and
the export used the second: the first is written (and takes one byte where the
second takes two, so sizes of enclosing arrays change too).
`tests/corpus.rs` checks it (`tagged_properties_are_written_as_they_were_read`).

### Writing an export's data again

`Package::resave(export, file_offset)` is how data moves: it reads an export's
data with the type of its class and writes it as it would be at `file_offset`,
so the absolute offsets in it come out right without anything keeping track of
where they are. It never copies data it can't read with a type:

| Export | Written as |
|---|---|
| No data | Nothing. |
| A state frame (`RF_HasStack`) | By `StateFrame`, first. |
| A class | Its native data by `Class`, then its default properties, copied. |
| `Engine.Texture`, `Palette`, `Sound`, `ProceduralSound`, `SoundGroup`, `Font`, `Level`, `TerrainInfo`, `Polys`, `Model`, `StaticMesh`, `StaticMeshInstance`, `ConvexVolume`, `VertMesh`, `SkeletalMesh`, `MeshAnimation`, `KMeshProps`, `TerrainSector`, `Core.TextBuffer`, `Enum`, `Const`, `Struct`, `State`, `Function` and the property classes | Tagged properties, copied (they hold no absolute offsets), then native data by its type, which must reach the end of the data. |
| Any other class | Tagged properties, copied, which must reach the end of the data. |

Anything else is `Error::Unwritable`: data after the tagged properties that no
type reads (a class we have no type for), or after what the type read (a
subclass with more than its superclass has).

Checked on the same 701 packages (`USAGI_PKG_CORPUS`, the test
`exports_are_written_through_their_types`, which fails on anything but a
byte-for-byte match). All 3,552,019 exports with data are written back as
they were, each at its own offset, through its type, with no gaps:

- Tagged properties must be found where they end by reading them by their
  declarations (`Packages::resave`). The guess `Package::resave` makes (see
  [Arrays](#arrays)) is wrong for 14 objects in Darkest Hour: 9 classes and 4
  `DHObstacleInfo`s with arrays of structs, and a `MaterialSequence`.
- `Engine.Level` (204 maps), `Engine.TerrainInfo` (279), `Engine.Font` (91),
  `Engine.Cubemap` (20, a texture) and `Engine.ProceduralSound` (1) were the
  other gaps.

Versions this doesn't read (the engine converts or skips older formats):
levels before 98, terrains before 83, fonts before licensee version 29.

### Changing a package

`PackageEditor` (`src/editor.rs`) adds names, imports and exports to a package
and writes it again. Nothing already in a package is changed or removed, so
every index (names, `ObjectRef`s) stays what it is and what refers to it
stays right: a name in a tagged property is still the same name.

Adding anything moves the data after it, so `PackageEditor::to_bytes` lays the
package out as [Writing a package](#writing-a-package) does, and for each
export in order writes its data at the offset it gets: an original export
through `Packages::resave`, a new one by the function that was given for it,
which is told that offset. Every export is written through its type, so what
has no type is refused (`Error::Unwritable`, naming the export), and nothing
is copied.

The summary's last generation gets the new name and export counts, as
`SavePackage` does (`Core/Src/UnObj.cpp`: `Generations.Last()`), and the GUID
is a new one, as the engine saves a package with (`appCreateGuid`, a random
version 4 GUID: `Guid::generate`), which is what tells a game that the package
has changed. `PackageEditor::create` starts a package with nothing in it, for a file tag,
version and licensee version given: it has the flag the engine gives every
package it saves, `AllowDownload` (`UObject::SavePackage`, `Core/Src/UnObj.cpp`),
and a new GUID. `PackageEditor::keep_guid` keeps the original's, and
`PackageEditor::summary` can set any. A name that's added has the
flags `RF_Public` and the three `RF_LoadFor*`. `PackageEditor::group` adds
groups (exports of class `Core.Package`, flags `0x00070004`, whose data is
only the `None` ending their tagged properties, as the corpus's are) and
`PackageEditor` is a `Names`, so tagged properties can be written with names
the package gains as they go. A package needs its name set
(`Package::name`, which a package read from a file has): `Packages` keeps what
it works out about classes by it.

`PackageEditor::snapshot` gives the package as it is so far, for looking things
up in while it's being made (the compiler adds it to its `Packages` after each
class): its tables, and its exports' data written as `to_bytes` would write it,
though not where the file would have it. The snapshot's data isn't a file: each
export's data is made for the offset it has in the snapshot, and the summary
and tables aren't in it. So that a snapshot costs what changed rather than the
whole package, the editor keeps each export's data from the last one. An export
added with `add_versioned` has a version function, and its data is made again
only when the version changes. Any other export's data is made again each time,
and kept where it was if the bytes are the same; if they aren't, it goes after the rest.
Snapshots share the data they have in common: each new one adds one chunk to the
last one's. When more than half the bytes are old data, plus 1 MiB, or there are
more than 256 chunks, the kept data is copied into one chunk again.
Reordering the tables starts the snapshots over.

`PackageEditor::set_super_struct` sets the struct a new export extends in the
export table (`SuperField`: a class's superclass, a function's overridden
function), which `add` leaves as none; the struct's own data has it as well
(`UField::SuperField`), written by its type.

`PackageEditor::merge` puts every object of another package in this one, as
the engine does when it loads a file into a package of another name
(`LoadPackage( Pkg, ... )`, which `#exec OBJ LOAD FILE=... PACKAGE=...` runs,
`Editor/Src/UnEdSrv.cpp:501`): each export becomes an export at the same path,
and each import an import; a group that's here already is used. Every name of
the other package is added. Each export's data is written again with the
names and objects changed to this package's: its tagged properties are read
by their declarations (`Packages::properties`) and written with
`write_properties`, and its native data is read by its type and written
through `SaveHooks`. A function given to `merge` gives hooks to apply after
that, each time the package is written, for a package that's reordered later
(the compiler's). An object's state frame (an actor's, in a map) is written
first, by `StateFrame`, its objects changed as well; where it is in its
function's code doesn't change, since the code doesn't. What can't be moved
this way is refused before anything is changed: a class, a property
declaration, data no type reads, and a tag whose value is bytes that may hold
names or objects
(`Value::Raw`, `Value::Array`), as is a package of another version, an object
at a path that's taken (by anything but a group), or an import of the package
merged into. The native data is read once at the merge, so writing it can't
fail. On the ten Killing Floor packages that KFTurbo merges into its own (its
textures, materials, sounds, sound groups, static and skeletal meshes,
animations, models and Karma data), every object of the result is the same as
the one it came from, with each name and object compared by what it is
rather than its index.

`PackageEditor::compose(like, picks)` makes a package from objects of other
packages, as a merge of two versions of one package writes it
(`usagi-merge`, see [MERGE.md](MERGE.md)): its summary is `like`'s (with a new
GUID), its exports are the picks in their order, each written again as `merge`
writes them, its imports are those the picks use (in their package's order),
and its names those of every package picked from. A pick's references to
objects of its own package become references to the pick of the same class and
path, whichever package that's from, so objects of two versions refer to each
other as they did in their own. Each level (`Engine.Level`) picked is made
again: its actors are its own package's that are picked, in its order (its
empty slots kept), then the picks that are actors of another package's level,
in the order of the picks. A pick of an animation set (`Engine.MeshAnimation`)
can name the sequences to make it of (`Pick::sequences`), from any package,
each with its keys: the set is its own (its properties, version and
skeleton) but for its sequences, whose names and notifies' objects become
this package's. Before anything is made, it's refused if a package picked
from is of another version, two picks have the same class and path, a pick
can't be written this way, a level of a package picked from doesn't read, a
sequence is of what isn't an animation set (or isn't there, or its set's
skeleton isn't the pick's, by its bones' names, flags and parents), or a
pick refers to an object of its own package that isn't picked (a pick made
of sequences, to what its other data and those sequences' notifies refer
to): the error lists the first ten such references and how many more there
are. A level's
actors aren't such references, and neither are the objects of a volatile
property (`VOLATILE_PROPERTIES`, such as an actor's `Touching`), which are
written as none.

`Packages::references(package, export)` is what an object needs: the objects
its data refers to (its state frame, tagged properties and native data, through
the same types and `SaveHooks` that write them), each once, but those of its
volatile properties.

`PackageEditor::save` writes the file, compressed if its extension is `.uz2`:
to a file beside it first (`<path>.usagi-tmp`), then moved over `path`, so a
failure leaves `path` as it was.

Checked on all 701 packages: each with a name added reads back with the same
names, imports, and exports (classes, outers, names and flags) and writing
that again gives the same bytes. `tests/corpus.rs`
(`packages_are_edited_and_written`) does it.
