# usagi-tui

A terminal UI for browsing an Unreal Engine 2 game's packages and classes.
It's the first client of `usagi-runtime` (see [RUNTIME.md](RUNTIME.md)):
everything it shows comes through the runtime's API, so what it needs and
can't get is a gap in the runtime. It only reads; it never writes to the
game.

```sh
cargo run --release -p usagi-tui -- "<game folder>"
usagi-tui [PATH]
```

`PATH` is the game's folder, a mod's, or any folder inside one: the nearest
folder, it or one above it, with a `System/Default.ini` (`Game::find`). It
defaults to the current folder. Packages are found by the game's `Paths`,
changed by the mod's `Default.ini` for a mod, as UCC changes them.

## Screen

```
 usagi ─ Red Orchestra  1 Packages │ 2 Classes                     / find  ? help
┌ Packages ──────┐┏ Engine (15155 objects) ━━┓┌ Class'Engine.Light' ──────────────┐
│▸ Maps          │┃▾ Engine  package         ┃│extends Engine.Actor          102 B│
│▾ System        │┃  ▸ Actor  Class   1.2 KiB┃│placeable native                   │
│    Core.u      │┃  ▸ Light  Class     102 B┃│showing editable properties (a)    │
│    Engine.u    │┃  ▸ Material  Class   96 B┃│Lighting                           │
│▸ Textures      │┃                          ┃│  LightHue        0       inherited│
└────────────────┘┗━━━━━━━━━━━━━━━━━━━━━━━━━━┛└───────────────────────────────────┘
 ↑↓ move  ←→ fold  Enter open  Tab pane  Backspace back  q quit
```

The details pane can be maximized with `z` while it has the focus, to take
up the whole screen between the header and the status line, and restored
with `z` again. The pane with the focus has a thick, coloured border. The status line shows
the focused pane's keys, a message after a key that did something worth
saying (or couldn't), or what's being searched for.

### 1 Packages

- **Packages:** every package file on the game's paths (the first of each
  name, as the engine finds it), in its folders, nested as they are on disk
  from the game's root (a mod's folder is one of them), in the order
  they're found. The folders leading to a `System` folder are
  unfolded to start with. Each file shows its size on disk at the right,
  and each folder the total of what's in it.
  Enter or → opens a package.
- **Objects:** the open package's exports, each under its outer (groups,
  and a class's fields under the class), in the export table's order, with each one's
  class and, at the right, the size of its native data: everything saved
  for it but its tagged properties (a state frame, a class's own data, what
  follows the tags), in binary units (`527 B`, `12.4 KiB`, `3.0 MiB`). The
  selected object's is also at the right of the details' first line.
- **Details:** titled with what it shows (`Package'Engine'`,
  `Light'Engine.Lamp'`). For the package itself, its summary and its name, import and
  export tables (Enter on an import or export goes to it). For an object,
  its properties, and for a texture or sound, a preview. Enter on a group
  expands or folds it, as there's nothing in its details.

### 2 Classes

Every class in the game's script packages (`ClassIndex::of_scripts`), each
under its superclass, with its package; and the selected class's details.
The index is built the first time the tab is shown.

### Properties

An object's properties are its class's defaults with its own tags on top; a
class's are its defaults against its superclass's. They're grouped by
category, categories and properties in order of name, as UnrealEd's property
window sorts them. Each row has the value as T3D writes it and where it
comes from: `own` (the object's or class's own tag), `default` (an object's
class's default) or `inherited` (a class's superclass's). Under the table,
the selected property's type, the class that declares it, `editconst`, and
its comment. A `Color`'s value starts with a block of that colour (`██`),
so a column of them lines up.

Whichever tab of the details was showing stays showing from one object to
the next of the same kind (each mesh class, a package's tables, a
texture's or sound's preview), separately in each of the screen's tabs.

A property with parts opens, as a tree: a dynamic or static array to its
elements (`[0]`, `[1]`, ...), and a struct to its members, as deep as they
go (an array of structs whose members are arrays, ...). Folded, an array
says how many elements it has and a struct shows its T3D text. → opens a
row, or moves into one that's open; ← folds it, or moves to the row it's
in; Enter follows an object reference, and otherwise opens or folds the
row. The rows inside a property have no `own`/`default` of their own:
they're the property's, apart from a static array's elements, which each
have their own. The footer gives the selected row's type.

`a` cycles through which properties are shown (and the choice stays for
the next object or class selected, in each tab): **editable** (as UnrealEd's
property window: `var()` properties, without the class's hidden
categories), **set** (its own tags only) and **all**. `t` shows the object
as T3D instead (`Begin Object` with what differs from its class, or a
class's `defaultproperties`).

An object whose class is declared in C++ (`Engine.StaticMesh`; see
[PACKAGE_FORMAT.md](PACKAGE_FORMAT.md#classes-declared-in-c)) has its
properties from usagi's table of them, as any other's: `class
Engine.StaticMesh (declared in C++)`.

Tags no declaration reads come last, under **(stored, not read)**, in every
filter: those the engine skips (no such property, or a tag that doesn't
fit its declaration), and all of an object's whose class can't be found.
Their types are worked out from the tags (`usagi_runtime::tag_values`), so
they open and follow references as the others do, and under the table
says why each isn't read. T3D lists them as `// not read:` comments. An
object whose class is built into the engine, with no properties in a
package (`Core.Package` for a group, `IntProperty`, `Function`, ...), also
shows what's known of it: a group's object count, or a property's type,
flags, category and comment.

### Text

A `TextBuffer` (a class's source code, `ScriptText`, under the class in the
object tree) shows its text with line numbers. It's read as the engine
reads an `FString` (`operator<<` in `Core/Src/UnMisc.cpp`): single bytes
as Latin-1 (`FromAnsi` widens each byte to a character), or UTF-16, up to
the first NUL. Lines end at line feeds, without the carriage returns before
them; tabs go to the next multiple of 4 columns. ↑↓, PgUp PgDn (a pane at a
time) and Home End scroll it, ←→ sideways, and `/` finds a line, which is
highlighted.

### Code

A function (`Core.Function`) and a state (`Core.State`) show tabs, switched
with `[` `]`:

- **Code**: its bytecode, disassembled as `usagi pkg obj --code` shows it
  (see [CLI.md](CLI.md#code)), with how many statements it has. Each
  statement is a row: its offset, its label (`Begin:`, `L1:`), and the
  statement, with its operands written out after it while it's folded.
  → opens it to a row for each operand, named by its offset and what it is
  to the statement (`variable`, `value`, `condition`, `arg 1`), and those
  open the same way. A native call is followed by the function it calls,
  found in the packages the package imports, and an operator by its
  symbol: `Native 150 Core.Object.Less_IntInt [<]`. Enter on a variable,
  function or other object goes to it; on a jump (`Jump`, `JumpIfNot`,
  `Case`, `Iterator`), it goes to the statement it jumps to. The status line
  says which. It's coloured as `pkg obj --code` colours it (labels and
  where jumps go yellow, control flow magenta, calls blue, variables cyan,
  constants green, the rest dimmed), with operands' roles in grey italics.
- **Summary**: what it declares, as `pkg diff` compares it: a function's
  flags, native number, operator precedence and parameters' size and count,
  a state's probe and ignore masks, label table and flags, the names of its
  fields, and where its source is (`Line`, `TextPos`).
- **Properties**: its properties, as any object's.

A class's code is its replication conditions, which `pkg obj --code` shows.

### Brushes' polygons

A `Polys` object (`Engine.Polys`, a brush's polygons) shows how many
polygons and vertices it has, their bounds, and the materials on them, the
commonest first; then each polygon, which folds open to its normal, base,
texture axes, flags (by their `PF_` names; a bit with two names shows
both), material and brush, item name, `iLink`, `iBrushPoly`, light map
scale (and an old one's panning), and its vertices. The first polygon is
open to start with. ← → fold and open, Enter on a material or brush goes to
it and otherwise folds or opens, and `/` finds a row by its name or value.
Positions are shown to a tenth of a unit, directions to a thousandth.

### Skeletal meshes and animations

A skeletal mesh (`Engine.SkeletalMesh`) and an animation
(`Engine.MeshAnimation`) show tabs, switched with `[` `]`:

- A mesh's **Summary**: bones and the skeleton's depth, vertices (its raw
  vertices, as imported), faces, wedges, its LODs (each one's faces, points
  and display factor), its materials, bounds and bounding sphere, scale,
  origin and rotation, its default animation (Enter goes to it), and its
  collision: each bone's sphere or box, the collision static mesh and Karma
  properties. **Skeleton**: each bone under its parent, the root open; an
  open bone shows its reference position, orientation and length, then its
  children. **Tags**: each attachment alias and the bone it's on.
- An animation's **Summary**: how many sequences, bones and frames, and its
  compressed keys (rotations, positions and times, and their size).
  **Sequences**, in stored order: each one's frames, rate and length,
  opening to its start frame, groups and notifies, each at its frame, with
  Enter going to the notify object. **Bones**: each bone under its parent,
as a mesh's skeleton is shown.
- Either's **Properties**: its properties, as any object's.

A model (`Engine.Model`, a brush's or a level's BSP) shows a **Summary**:
how many nodes, surfaces, vertices, points, vectors, shared sides, zones,
leaves, leaf hulls, bounds, lights, render sections, light maps and light
map textures it has, its bounding box and sphere, `RootOutside` and
`Linked`, and its `Polys` (Enter goes to them); then its **Properties**.

A static mesh (`Engine.StaticMesh`) shows a **Summary**: its vertices,
triangles, sections, UV channels, whether it has vertex colours and alpha,
its raw triangles, bounding box and sphere, smoothing and version;
**Sections**: each one's triangles and material (from its `Materials`,
whose properties the engine declares in C++, so they're read from its tags
as stored), opening to the material (Enter goes to it), first index,
vertex range, whether it's a strip and whether it collides;
**Collision**: its collision model and Karma properties (Enter goes to
them) and its kDOP tree's size; and **Properties**.

A static mesh instance (`Engine.StaticMeshInstance`, a placed static
mesh's baked lighting) shows how many vertex colours it has and the
lights on it, each opening to how many vertices it reaches and whether
it's applied; a convex volume (`Engine.ConvexVolume`), its edges,
vertices, bounding box and faces, each opening to its vertices; and a
vertex-animated mesh (`Engine.VertMesh`), its vertices, frames, faces,
wedges, sequences, materials and bounds, and its **Sequences**, as an
animation's.

A terrain sector (`Engine.TerrainSector`, a patch of a terrain's quads)
shows only a summary: its `TerrainInfo` (Enter goes to it), its quads, its
offset into the terrain's, its bounding box and the lights on it, each
opening to how many vertices it reaches.

Karma properties (`Engine.KMeshProps`, a mesh's physics) show a
**Summary**: the inertia tensor's three rows, the centre of mass's offset,
and how many spheres, boxes, cylinders and convex hulls there are;
**Shapes**: each one's size and where its transform puts it, a convex hull
opening to its vertices; and **Properties**.

The lists fold, follow references and find as a `Polys` object's do.

### Previews

- **Textures** (`Engine.Texture` itself), shown first: the largest mipmap, with its
  format, size and mipmap count, drawn with half-block characters (`▀`, two
  pixels to a character, in true colour) as big as fits, keeping its shape.
  Each pixel drawn is the average of the texture's pixels it covers, over a
  dark grey where they're transparent.
- **Sounds** (`Engine.Sound` itself): format, channels, rate and length.
  Space plays it, and stops it, with the first player found: `pw-play`,
  `paplay`, `aplay` or `ffplay` on Linux, `afplay` on macOS, PowerShell's
  `Media.SoundPlayer` on Windows. The WAV file is written to the temporary
  folder while it plays.

## Keys

| Keys | What they do |
|---|---|
| `1` `2` | The Packages and Classes tabs. |
| Tab, Shift-Tab | The next and previous pane. |
| ↑ ↓, PgUp PgDn, Home End | Move. |
| ← → | In text, scroll sideways. In properties, open and fold arrays and structs. Elsewhere, fold and unfold; → on a folded node unfolds it, on an unfolded one moves into it, ← moves to the parent. |
| Enter | Open a package; expand or fold a group; move to the details; follow an object reference to what it refers to, or else open or fold a property's array or struct; go to an import or export; in code, go to where a jump goes. |
| Backspace | Go back to where you were before following a reference. |
| `/` | Find in the focused pane, as you type: a whole name first, then one that starts with it, then one that has it anywhere. Enter or Esc ends it, Backspace removes a letter. What the search unfolds to show a match folds again when it moves on, unless you fold or unfold something meanwhile. |
| `n` | The next match. |
| `f` | Filter the focused list or tree, as you type: only the rows whose name or class (or a class's package) contains it are shown, with what's inside them and the rows they're inside, which are held open. The part of a name or class that matches is highlighted. Each pane has its own filter, shown in its title; the object tree's stays on when another package is opened. `f` again edits it; Enter keeps it, Esc clears it, Backspace removes a letter. |
| `A` | Expand everything in the focused list or tree. |
| `s` | Sort the focused list or tree: natural (as the data has it: packages as they're found, objects in the export table's order, classes in the index's), alphabetical, or by size, largest first (skipped where nothing has a size). Each pane has its own, shown with the key in its bottom border; the object tree's stays when another package is opened. |
| `[` `]` | The details' tabs. |
| `z` | Maximize the details, so they take up the whole screen, or restore them. Only while the details have the focus: they're restored once they lose it (Tab, a tab switched). Following a reference and going back keep them maximized. |
| `t` | Properties as T3D, or as a table. |
| `a` | Show editable, set or all properties. |
| Space | Play or stop a sound. |
| `?` | Help. |
| `q`, Ctrl-C | Quit. |
