# usagi-tui

A terminal UI for browsing an Unreal Engine 2 game's packages and classes.
It's the first client of `usagi-runtime` (see [RUNTIME.md](RUNTIME.md)):
everything it shows comes through the runtime's API, so what it needs and
can't get is a gap in the runtime. It only reads; it never writes to the
game.

```sh
cargo run --release -p usagi-tui -- "<game folder>"
usagi-tui [PATH] [--graphics auto|kitty|sixel|iterm2|halfblocks]
```

`PATH` is the game's folder, a mod's, or any folder inside one: the nearest
folder, it or one above it, with a `System/Default.ini` (`Game::find`). It
defaults to the current folder. Packages are found by the game's `Paths`,
changed by the mod's `Default.ini` for a mod, as UCC changes them.

## Screen

```
 usagi ─ Red Orchestra  1 Packages │ 2 Classes                     / find  ? help
┌ Packages ──────┐┏ Engine (15155 objects) ━━┓┌ Details ──────────────────────────┐
│▾ Scripts       │┃▾ Engine  package         ┃│Class'Engine.Light'                │
│    Core.u      │┃  ▸ Actor  Class          ┃│extends Engine.Actor               │
│    Engine.u    │┃  ▸ Light  Class          ┃│placeable native                   │
│▸ Maps          │┃  ▸ Material  Class       ┃│showing editable properties (a)    │
│▸ Textures      │┃                          ┃│Lighting                           │
└────────────────┘┗━━━━━━━━━━━━━━━━━━━━━━━━━━┛│  LightHue        0       inherited│
 ↑↓ move  ←→ fold  Enter open  Tab pane  Backspace back  q quit
```

The pane with the focus has a thick, coloured border. The status line shows
the focused pane's keys, a message after a key that did something worth
saying (or couldn't), or what's being searched for.

### 1 Packages

- **Packages:** every package file on the game's paths (the first of each
  name, as the engine finds it), grouped by kind from the extension:
  Scripts (`.u`), Maps (`.rom`, `.ut2`, ...), Textures (`.utx`), Sounds
  (`.uax`), Static meshes (`.usx`), Animations (`.ukx`). Scripts are
  unfolded to start with. Enter or → opens a package.
- **Objects:** the open package's exports, each under its outer (groups,
  and a class's fields under the class), in order of name, with each one's
  class.
- **Details:** for the package itself, its summary and its name, import and
  export tables (Enter on an import or export goes to it). For an object,
  its properties, and for a texture or sound, a preview.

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
its comment.

`a` cycles through which properties are shown: **editable** (as UnrealEd's
property window: `var()` properties, without the class's hidden
categories), **set** (its own tags only) and **all**. `t` shows the object
as T3D instead (`Begin Object` with what differs from its class, or a
class's `defaultproperties`).

An object whose class is built into the engine, with no properties in a
package (`Core.Package` for a group, `IntProperty`, `Function`, ...), shows
what's known of it instead: a group's object count; a property's type,
flags, category and comment; and its tags as they're stored.

### Previews

- **Textures** (`Engine.Texture` itself): the largest mipmap, with its
  format, size and mipmap count. Drawn with the terminal's graphics protocol
  if it's recognised from its environment (Kitty for kitty and Ghostty;
  iTerm2's for iTerm2 and WezTerm; Sixel for foot, mlterm and Contour), and
  with half-block characters otherwise: in Konsole, whose Kitty graphics
  don't do the Unicode placeholders that images are drawn with, and inside
  tmux. `--graphics` chooses one. A terminal keeps an image until it's told
  to remove it, so when the image shown changes or goes away, the old one
  is deleted (Kitty's) and the screen drawn again whole (Sixel's and
  iTerm2's); and on quitting.
  The terminal isn't asked which it has: a terminal that doesn't answer
  leaves the reader of its answer waiting on standard input, where it takes
  the first key pressed.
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
| ↑ ↓ `j` `k`, PgUp PgDn, Home End `g` `G` | Move. |
| ← → `h` `l` | Fold and unfold; → on a folded node unfolds it, on an unfolded one moves into it, ← moves to the parent. |
| Enter | Open a package; move to the details; follow an object reference to what it refers to; go to an import or export. |
| Backspace | Go back to where you were before following a reference. |
| `/` | Find in the focused pane, as you type: a whole name first, then one that starts with it, then one that has it anywhere. Enter or Esc ends it, Backspace removes a letter. What the search unfolds to show a match folds again when it moves on, unless you fold or unfold something meanwhile. |
| `n` | The next match. |
| `[` `]` | The details' tabs. |
| `t` | Properties as T3D, or as a table. |
| `a` | Show editable, set or all properties. |
| Space | Play or stop a sound. |
| `?` | Help. |
| `q`, Ctrl-C | Quit. |
