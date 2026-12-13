# Asset pipeline (design)

A design for exporting objects' native data to usable formats (textures to
DDS and PNG, sounds to WAV, meshes and animations to glTF, ...), and later for
importing those formats back into package data. **Little here is
implemented yet**: the fallback, `usagi pkg export`, writes every object's
tagged properties as T3D and its native data, unread, as `.bin` (see
[CLI.md](CLI.md#usagi-pkg-export-paths---output-dir)); the first native
data types (step 1, below) read textures and sounds, which `usagi pkg diff`
compares; sounds export as WAV, through all three layers: `Sound`, the
`Audio` model and `WavWriter`, in `usagi-io`; and textures export as DDS,
PNG and TGA, through `Texture` and `Palette`, the `Image` model, and
`DdsWriter`, `PngWriter` and `TgaWriter`. Going the other way, so far
only within `usagi-io`, `TgaReader` reads a TGA file into an `Image`,
and `DdsReader` reads a DDS of DXT1, DXT3 or DXT5, and `Image::compress`
compresses one to DXT as UnrealEd's `UTexture::Compress` does. A texture is
added to a package (`import_texture`, see below). The native data formats known so far are in
[PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#native-data).

## Goals

- Export any kind of object, not just textures, without each new kind
  meaning changes all over the code.
- No pairing of every class with every file format: N readers and M writers
  should be N + M pieces of code, not N × M.
- Anything without a reader still exports, as `.t3d` and `.bin`.
- The same pieces work the other way round: a file format read into package
  data.

## Layers

```
 package bytes ──► [1. native data] ──► [2. adapter] ──► asset model ──► [3. writer] ──► file
               ◄──                  ◄──              ◄──             ◄── [3. reader]  ◄──
                          ▲
                [0. object context]
```

### 0. Object context (`usagi-pkg`)

What every reader needs, from one place:

- The object's class chain, most derived first.
- Its properties, typed (`props.get::<u8>("Format")`), **with class
  defaults**: a property equal to its default isn't stored (a texture
  without `Format` is `TEXF_P8`).
- A resolver for the objects it refers to (a texture's `Palette`, a mesh's
  materials), in the same package or another one.
- The package's version and licensee version.

Class chains and defaults come from the game's `.u` files, not from a table
in usagi (`Packages`, in `usagi-pkg`, does this now: it finds packages by the
game's `Paths`, resolves imports, finds properties' declarations through the
class chain, and reads tagged properties by them, including classes'
defaults): a package only names its classes (`Engine.Texture`), and the
superclass and `defaultproperties` are in the package that declares the
class. This needs:

- Reading a class export's data: its `UStruct`, `UState` and `UClass`
  fields, then its default properties (tagged properties, after the script).
  Done.
- Finding a class's package from the game directory. Done, from the game's
  `System/Default.ini` (and a mod's).
- Not done: a property's value isn't yet combined with its class's default
  when it isn't stored. The defaults are a chain too: a class's are only
  those that differ from its superclass's.

### 1. Native data (`usagi-pkg`)

Types that mirror the engine's C++ `Serialize` functions one for one:
`FMipmap`, `TLazyArray`, `FColor`, and later meshes' and sounds' structures.
Each is serialized by a single function that both reads and writes, as the
engine's `FArchive` and `operator<<` do, so reading and writing can't
disagree. `TLazyArray`'s absolute `SeekPos` is handled once, in its own
type, and fixed up on writing.

Done so far, by hand, in `usagi-pkg`: `LazyArray<u8>` (in `src/archive.rs`,
which works out `SeekPos` from `Archive::file_offset` when writing),
`Mipmap`, `Texture`, `Palette` and `Sound` (in `src/media.rs`). Textures before version
84 aren't read yet, and there's no registry by class yet.

**We intend to generate these functions with a derive macro, in a
proc-macro crate of its own**, once a few have been written by hand (texture,
palette, sound and a mesh) and the pattern is clear. What matters most is
that it's bidirectional, so one declaration gives both reading and writing,
and self-documenting, so the declaration *is* the layout:

```rust
#[derive(Serialize)]
struct Mipmap {
    data: LazyArray<u8>,   // SeekPos, then the array
    u_size: i32,
    v_size: i32,
    u_bits: u8,
    v_bits: u8,
}
```

It would also give, from the same declaration:

- Round-trip tests (read, write, compare) over every object in a corpus.
- A visitor over the fields, for dumps of any native data (names, offsets,
  values) and error messages with field paths (`Mips[3].Data: ...`).
- Version differences as attributes (`#[since(84)]`, `#[licensee(...)]`)
  rather than conditions at each call site.

Layouts that don't fit (the two mipmap arrays before version 84, sizes that
depend on a property) implement the same trait by hand. Until the macro
exists, every type is written by hand against a bidirectional `Archive`
trait, in the shape the macro will generate, so that moving to it changes
nothing built on top.

Readers are registered by class path (`Engine.Texture`). Lookup walks the
class chain to the nearest registered class: a subclass's data starts with
its parent's (`Super::Serialize`), so a `Cubemap` gets its `Texture` part
read and only the rest stays unread.

### 2. Adapters

Small functions per class between native data and a game-independent asset
model: `Texture` ↔ `Image`, `Sound` ↔ `Audio`, `StaticMesh` and
`SkeletalMesh` ↔ `Mesh`, `MeshAnimation` ↔ `Animation`. The models are few:
`Image` (format, mipmaps, palette), `Audio`, `Mesh`, `Animation`.

### 3. Writers and readers of file formats (`usagi-io`)

Each declares the asset model it takes and the format it writes: `Image` →
DDS, PNG, TGA; `Audio` → WAV; `Mesh` → glTF, PSK; `Animation` → glTF, PSA.
A writer may refuse an asset it can't hold without loss (DDS and a `P8`
image). Readers of formats (the `Reader` trait), for importing, go the
other way.

Done so far: `TgaReader`, a standard TGA reader rather than a copy of
UnrealEd's importer, whose quirks (ignoring the descriptor's origin,
16-bit read as greyscale) cause more trouble than they're worth:
colour-mapped, true-colour and greyscale images, uncompressed or
run-length encoded, at every bit depth the format defines, following
the descriptor's origin. 8-bit greyscale is read as `L8` and the rest as
`RGBA8`.

Not done: importing 16-bit heightmaps, which terrains need. A terrain's
heightmap is a `G16` texture, and UnrealEd's importer reads any 16-bit
TGA (types 2 and 10) as `G16` greyscale, not as 5:5:5 colour as
`TgaReader` does. Importing a heightmap needs a way to ask for that
reading of a 16-bit TGA (an option, or a reader of its own), and `G16`
from other formats too, such as 16-bit greyscale PNG, which `PngWriter`
already writes.

`PcxReader` and `BmpReader` read PCX and BMP files exactly as UnrealEd's
texture factory does (`UTextureFactory::FactoryCreateBinary`,
`Editor/Src/UnEdFact.cpp:2074`), as they're only ever imported for
`TEXTURE IMPORT`:

- PCX (manufacturer 10): 8 bits in one plane is `P8`, one run-length
  stream for the whole image, its palette the file's last 768 bytes, every
  colour opaque. 8 bits in 3 planes is `RGBA8` with alpha 0, read a line at
  a time, red, green then blue, each `min(BytesPerLine, width)` bytes long;
  a run that goes past a plane's end goes on into the next plane of the
  line.
- BMP (`BM`, uncompressed, rows from the bottom): 8 bits is `P8`, its
  palette's alpha kept only when some colour's alpha isn't 0 (else all
  255), the palette made up to 256 with opaque black; 24 bits is opaque
  `RGBA8`; 16 bits is `G16`, its rows not padded to 4 bytes.
- Both refuse a size that isn't a power of two, as the factory does.

`texture_factory(extension, bytes)` is the factory as a whole: `bmp` and
`pcx` to those readers (when the file is one), `tga` read as the factory
reads it (types 2 and 10; 16 bits as `G16`, 24 as opaque `RGBA8`, 32 as it
is; rows always from the bottom, whatever the descriptor says, unlike
`TgaReader`), and anything else "Bad image format for texture import".

`editor_texture` is what `TEXTURE IMPORT` (`Editor/Src/UnEdSrv.cpp:532`)
does to the image next, with its options (`EditorOptions`):
`UTexture::CreateMips`, `CreateColorRange` and `Compress`.

- `P8`: `MipZero` is the average of the palette's colours the pixels use.
  Mipmaps (with `MIPS`) are averaged in true colour from the level before
  and matched to the palette (`FColor::BestMatch`: green weighed 8, red 4,
  blue 1, the first of equals); a masked texture's average only the pixels
  that aren't colour 0, and are colour 0 where fewer than 2 are.
- `RGBA8`: `bMasked` is cleared; `MipZero` is a quarter of the average, or,
  for `MODULATED` (grey, alpha 0) and `ADDITIVE` (black) textures, the
  border colour, which is then the edge of every mipmap but the first, and
  those always get mipmaps.
- `G16` is left as it is, with no `MipZero`.
- `MaxColor` is the largest of each channel over every mipmap's palette
  colours, or white without a palette.
- With `DXT=`, the first mipmap is compressed (`Image::compress`), with
  mipmaps if asked for, colour 0 transparent for a masked `P8` texture; the
  palette is kept. Not for `MODULATED` or `ADDITIVE` textures, whose
  border and fade options aren't supported.

The mipmaps' arithmetic is the engine's: each channel scaled by `1/255` in
`f32` (as `FPlane(FColor)` does), summed in `f32`, multiplied by the
reciprocal of the count, and turned back into a byte as `FColor(FPlane)`
does, `appFloor(x * 255)`, with no rounding. That gives every byte of Darkest Hour's
`RGBA8` mipmaps (21,030,236 of them, in 239 textures) and of Killing
Floor's `Engine.u` textures imported from UT2004's source files (`P8`
`DefaultTexture` with 8 mipmaps, masked `S_Camera`, `S_Actor`, `S_Interp`,
`RGBA8` `LargeVertex` and `WhiteSquareTexture`). `editor_texture_tags`
gives its tags (those that differ from `Engine.Texture`'s defaults, in
the properties' order, with `Palette` as an object reference the caller
gives) and `editor_texture_data` its native data.

`DdsReader` keeps a DDS's blocks and mipmaps exactly as they are (it
refuses cubemaps, volumes and files with no linear size), so that
importing it adds no compression artifacts: `import_texture` writes them
into the texture unchanged.

`import_texture` (`usagi-io`, `texture.rs`) adds a `Texture` to a
`PackageEditor` at a path (`Walls.Brick`: groups are made as needed). The
image is `RGBA8`, `DXT1`, `DXT3` or `DXT5`, a power of two on each side
(`P8`, `L8` and `G16` are refused: a `P8` texture needs a palette export,
which only `TEXTURE IMPORT` in the compiler makes, `L8` can't be drawn,
`G16` is for terrains). An `RGBA8`
image with one mipmap gets a chain from `Image::with_mipmaps`, as
`UTexture::CreateMips` makes it, with the engine's arithmetic (see
`editor_texture` above). A compressed image with one mipmap
isn't given more, as that would decode and compress it again. `MipZero`
is the engine's, a quarter of the average (`Image::mip_zero`, exact on all
of Darkest Hour's `RGBA8` textures). The saved properties are those that
differ from `Engine.Texture`'s defaults (`usagi_runtime::changed_tags`),
and `Texture::problems` is checked before anything is added. The values of the
enum properties (`Format`, `LODSet`) are the game's own, read from the
declarations of those properties (`ETextureFormat`, `ELODSet`) by the names
the engine gives them (`TEXF_DXT1`), not from a table.

`Image::from_texture_object` (`usagi-io`, `image.rs`) is a texture
object's image, from its package: its `Format`, `bMasked` and `Palette`
from its tagged properties (with the type's defaults where they aren't
stored: `TEXF_P8`, not masked, no palette), its palette found through
`Packages` and read, and its mipmaps. Only `Engine.Texture` itself, as a
subclass's native data isn't a texture's alone. The language server's hover
uses it; `pkg export` and the TUI have their own, older copies of the
same steps. `Image::thumbnail` is an image to show at a height: its largest
mipmap no taller, or its largest scaled down by a whole factor until it
is, keeping its shape, as `RGBA8`, each pixel the average of those it
covers.

`Image::compress` makes DXT1, DXT3 and DXT5 images from `P8` and `RGBA8`
ones, with box-filtered mipmaps down to 1×1, as `UTexture::Compress`
asks NVIDIA's nvDXTlib for: DXT1 without alpha (`kDXT1`), allowing
three-colour blocks, without dithering. nvDXTlib is only in the engine's
source as a compiled library, so the encoder is usagi's own (a
principal-axis fit refined by least squares, exact for solid colours),
and its blocks aren't bit for bit UnrealEd's. `Compress`'s border and
fade options, which `TEXTURE IMPORT` sets for modulated and additive
textures, aren't supported (`editor_texture` refuses them).

`true_type_font` (`usagi-io`, `font.rs`) is UnrealEd's TrueType font
factory (`Editor/Src/TTFontImport.cpp`) without Windows: a `Font`'s
characters, kerning, remap and page images from a font file and the
factory's properties (`TrueTypeOptions`, read as `ImportText` reads them).
`FontLibrary` finds the file by family or full name and weight, in given
files and folders before the system's; `skrifa` hints and outlines the
glyphs and `zeno` fills them, so a page is the same on every system but
not bit for bit what GDI draws. The layout and pixels follow the factory
line by line, quirks included (see COMPILER.md). `font_page_tags` is a
page's tags: `editor_texture_tags` with `LODSET_None` by its name in the
game's `ELODSet`.

They're in a crate of their own, `usagi-io`, so that `usagi-pkg` stays a
reader of the package format without image or audio dependencies.

## Previews

`usagi_io::preview` (`preview.rs`) is what an object looks like, for a tool
to show: a `Preview`, a line about the object and its picture, an `Image`
no taller than the height asked for. It's one system for every kind of
object. Each class that has a preview is a row of `PREVIEWERS`: the class's
path, and a function from the object (its package, export and the game's
`Packages`) and the height to its preview. Only that class's objects, not a
subclass's, whose native data isn't the class's alone.

Built: `Engine.Texture`, its largest mipmap no taller than the height
(`Image::thumbnail`), and its format, size and mipmaps. The language
server's hover over an object's path shows it.

To add a kind (static meshes, skeletal meshes, ...), add a row, with a
function that makes its picture: a render of the mesh at that height,
for example. Nothing that shows previews changes.

## CLI

`usagi pkg export --native <FORMAT>` picks the writer, with a default for
each kind of asset (DDS for DXT textures, PNG for other images, ...).
`--raw` writes `.bin` as well. Objects without a reader or a writer are
written as `.t3d` and `.bin`, as now.

Done so far, with the flag named `--native` rather than `--format`, since
`--properties[=t3d|json|toml]` chooses the properties' format: `--native
auto` (the default) uses the default writer for each kind (WAV for sounds,
DDS for DXT textures and TGA for other textures, or PNG for 16-bit
greyscale ones, which TGA can't hold), `--native tga`, `png` and `dds`
choose textures' writer, `--native bin` turns writers off, and
`--native none` writes no native data; `--raw` works as above, and
`--mips` writes each mipmap of an image in a file of its own. Properties
aren't written unless asked for. Which class has a writer is still a check
in `pkg export` (`Engine.Sound` and `Engine.Texture` exactly), not yet the
registry by class chain that step 1 describes.

A texture's `Format`, `Palette` and `bMasked` are taken as 0 (`TEXF_P8`,
`None`, `False`) when they aren't stored, since `Engine.Texture` and its
superclasses don't give them defaults: class defaults aren't combined yet
(see layer 0).

## Open questions

- When to move this onto a persistent runtime (see
  [WISHLIST.md](WISHLIST.md#a-persistent-runtime)), since resolving
  references and class defaults means reading many packages.
