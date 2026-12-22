# usagi-pkg

Reads and writes UE2 package files, following `docs/PACKAGE_FORMAT.md`.

Read a package exactly as the engine does (`ULinkerLoad` in
`Core/Src/UnLinker.cpp`), including what it accepts that looks wrong, and
reject only what it would fail on. Coverage is checked with
`cargo llvm-cov --summary-only -p usagi-pkg --all-features`.

Objects are addressed UnrealScript-style: `Class'Package.Group.Name'` (e.g.
`Texture'MyPkg.Walls.Brick'`). Use this form wherever the CLI prints an
object reference. Where it takes one, the class is optional.

Check changes against a real game's packages (every one should read),
read-only.

| Path | Contents |
|---|---|
| `src/package.rs` | `Package`: reads a file (decompressing `.uz2`), opens it lazily (`Package::open`, what `Packages` uses), or maps it (`Package::map`, `unsafe`; only `pkg export` uses it); names, paths, outers, references; writing it back (`to_bytes`). |
| `src/packages.rs` | `Packages`: finding packages by a game's `Paths`, resolving imports, finding properties' declarations. |
| `src/summary.rs` | The package summary, its GUID and generations. |
| `src/tables.rs` | Name, import and export tables, `ObjectRef`, and the checks the engine would fail on. |
| `src/flags.rs` | Package and object flags. |
| `src/reader.rs` | The byte cursor: integers, compact indices, strings. |
| `src/archive.rs` | `Archive` and `Serialize`: native data read and written by one function per type, as the engine does (`Loader`, `Saver`), `FString`, `LazyArray`. |
| `src/uz2.rs` | `.uz2` compression. |
| `src/edit.rs` | Changing package files in place (`set_package_flags`). |
| `src/editor.rs` | `PackageEditor`: adds names, imports and exports and writes the package again, or `snapshot`s it; `merge`s another package into it. |
| `src/editor/compose.rs` | `PackageEditor::compose`: a package made of objects of other packages (two versions of one, for usagi-merge), its levels' actors made again, and animation sets made of sequences from any of them; `Packages::references`: what an object needs. |
| `src/resave.rs` | `Package::resave`: an export's data written again for another offset, through the types that read it. Never copies data it can't read with a type. |
| `src/properties.rs` | Tagged properties (`Package::properties`), read by their declarations when found, and as T3D. |
| `src/tagged.rs` | `write_properties`: tagged properties written as the engine writes them. |
| `src/class.rs` | Classes, states, functions, structs, properties, enums, constants, text buffers (`Package::class`, `Package::read_native`). |
| `src/script.rs` | Bytecode (`Script`, `Expr`), expression offsets (`Script::offsets`) and a walk over an expression with them (`Expr::visit_mut`). |
| `src/disasm.rs` | Bytecode disassembled (`disassemble`, `Listing`, `Node`), with jump labels and natives from `Packages::natives`. |
| `src/declaration.rs` | What a script object declares, and its code's lines, for `pkg diff`. |
| `src/diff.rs` | Comparing two versions of a package (`diff`, `diff_with`). |
| `src/volatile.rs` | Properties whose saved value the engine never uses (`VOLATILE_PROPERTIES`), hidden by `pkg diff` without `--all`. Add a row citing where the engine works the value out. |
| `src/native.rs` | Classes declared only in C++ (`NATIVE_CLASSES`), with properties, structs and defaults. Add an entry citing its `StaticConstructor`. |
| `src/pattern.rs` | Object references and globs (`ObjectPattern`). |
| `src/level.rs` | Levels (`Level`, `Url`). |
| `src/geometry.rs` | Brush polygons (`Polys`, `Poly`, `Vector`). |
| `src/bsp.rs` | BSP models (`Model`). |
| `src/karma.rs` | Karma properties (`KMeshProps`). |
| `src/static_mesh.rs` | Static meshes, their instances' lighting, convex volumes, vertex meshes (`VertMesh`). |
| `src/terrain.rs` | `TerrainSector`, `TerrainInfo`. |
| `src/mesh.rs` | Skeletal meshes and animations. |
| `src/media.rs` | Textures (and `Texture::problems`), palettes, sounds, sound groups, fonts. |
| `src/error.rs` | `Error`. |
| `tests/` | Mostly one file per module, plus `write.rs` (writing packages) and `corpus.rs` (ignored; round-trips a real game with `USAGI_PKG_CORPUS`). `tests/common/mod.rs` writes packages as bytes and `tests/common/builder.rs` builds packages whose objects refer to each other; other crates' tests include it by path. |
