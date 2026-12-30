# Where usagi's compiler differs from UCC

usagi's compiler (`usagi build --compiler=usagi`) aims to make the packages
UCC makes (see [COMPILER.md](COMPILER.md#6-matching-ucc)). This is the list
of where it doesn't, kept as differences are added or found. Each says what
UCC does, what usagi does, and why.

## Extensions

Behaviour UCC doesn't have, which a project turns on deliberately. Off by
default, so a package is what UCC would make unless asked otherwise. UCC
ignores them, as it ignores any parameter it doesn't know, so a source that
uses one still compiles with UCC, without the extension.

- **`Mipmaps=False` on `#exec NEW TrueTypeFontFactory`.** UCC's factory
  always compresses a font's pages with every mipmap (`UTexture::Compress`,
  whose `Mipmaps` defaults to on). With `Mipmaps=False`, a page compressed
  to DXT (`Compression`) has only its first level. Text is drawn at its
  size, or shrunk a little (a renderer's usual `DefaultTexMipBias=-0.5`
  keeps the first level in use down to about 0.7 of it), so the other
  levels are a third more data, on disk, in memory and in compile time,
  that's barely sampled; and as a font's characters are packed a pixel
  apart, its smaller levels blend neighbouring characters into each other.
  Font pages are `LODSET_None`, so no texture detail setting ever drops
  their first level. Pages left in `RGBA8` have one level either way.

## Different output

What usagi makes differently from UCC, where matching UCC isn't possible
or isn't needed.

- **Fonts' glyphs.** `NEW TrueTypeFontFactory` draws with skrifa's hinting
  and zeno's rasterizer instead of Windows' GDI, so a font is the same on
  every system, but its glyphs' pixels aren't bit for bit GDI's. The layout,
  boxes and the factory's quirks are UCC's (see
  [COMPILER.md](COMPILER.md#7-exec-commands)).
- **Fonts' glyphs are clipped to the top of their boxes.** GDI draws a
  glyph whole, so ink above its cell (an accent past the font's ascent, as
  `Ǻ`'s, or a glyph rounded a pixel above it) lands in the bottom of the
  boxes of the row above, or in the row just below them, which filtering
  reads: faint marks under other characters. A box starts a row below its
  cell (`StartV = Y+1`), so that ink is never seen in its own character,
  and usagi doesn't draw above the top of a character's box.
- **Name and object tables' order** without dumps of UCC's tables
  (`--global-order`, `--global-names`, `--global-objects`): the exports'
  content is the same (see
  [COMPILER.md](COMPILER.md#trying-the-compiler-usagi-compile)).
- **The case of names in `.ucl` files.** UCC writes a class's name in the
  case it first met it in anywhere, in any package or `.uc` file's name;
  usagi, as the package it compiled has it. The game finds classes in any
  case. It can change the order of the lines too, which are sorted by case.

## Stricter than UCC

What UCC accepts, and usagi stops at with an error, because the package
would otherwise be missing something or be made differently.

- An `#exec` command that isn't supported yet (`MESH IMPORT`,
  `NEW StaticMesh`, `Underline` or a page size that isn't a power of two in
  a font), and an object made in another package (`PACKAGE=Other`), which
  UCC makes but doesn't save.
- A font whose `Path` and `Wildcard` match no files (UCC draws the font
  without them).
- `OBJ LOAD` of a different file with an object already in the package, or
  into a group (see [COMPILER.md](COMPILER.md#7-exec-commands)).
