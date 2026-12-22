# usagi-merge

`usagi-merge` merges two versions of an Unreal Engine 2 package (`.utx`,
`.usx`, `.ukx`, `.uax`, `.umx`, `.rom`) object by object, the way a merge tool
merges text: a package changed on two branches no longer means taking one
version and redoing the other's changes by hand. It runs as git's mergetool
or on its own, and shows the merge in a terminal UI.

```sh
cargo install --path crates/usagi-merge     # or cargo run --release -p usagi-merge --
usagi-merge --install                       # once per repository: git's mergetool `usagi`
git mergetool --tool=usagi                  # in a merge with conflicted packages
usagi-merge                                 # or: the conflicted packages, on its own
```

## How it merges

Each version is compared with the base by `pkg diff`'s comparison
(`usagi_pkg::diff`): objects are matched by their class and path, and what
changes each time a package is saved (where data is, table order, volatile
properties) isn't a change. Each object that differs gets an outcome:

| Ours (from the base) | Theirs (from the base) | Auto |
|---|---|---|
| changed, added or removed | unchanged | ours |
| unchanged | changed, added or removed | theirs |
| the same change | the same change | the same: either |
| removed | removed | the same: left out |
| changed | changed differently | conflict |
| removed | changed (or the other way) | conflict |
| added | added at the same path, differently | conflict |

A renamed object is a removal and an addition. Without a base (it's declined,
or the package was added on both sides), every difference is a conflict: a
two-way merge.

Objects are decided whole; a property can't come from one side and another
property of the same object from the other. The exception is an animation
set, which is merged by sequence (below).

### Choices

Each object is taken from ours or theirs, or left on Auto (the table above:
open if it's a conflict). Choices are made at three levels, and the most
specific one set wins:

1. the package (`O`, `T`, `A`);
2. a group (`o`, `t`, `a` in the groups pane), over the package's;
3. objects (`o`, `t` on a selection), over their group's. The list marks them
   with `•`, and the group shows how many it has (`Theirs +1`).

`r` hands a selection (or a group) back to the level above it. `u` undoes the
last choice, however many objects it covered.

### Groups

The objects that differ are sorted into groups by rules, so a whole group can
be taken from one side at once. The built-in rules (`usagi-merge
--print-groups` prints them) make these groups:

| Group | Objects |
|---|---|
| Editor views | In a map: the editor's viewports (`Engine.Camera`). They start on ours. |
| Game | In a map: objects of the project's own classes, whose package is one of the project's (`include` in the nearest `usagi.toml` above the package that has it; `DH_*` and `UCore` for Darkest Hour). |
| Engine | In a map: everything else (brushes, BSP, static meshes, lights, lighting, paths, terrain, and the engine's and the base game's actors). |
| By group | In any other package: each of the package's top groups (`Walls`, `UI`), or `(top)`. |

The rules are a TOML file, so they can be changed without changing
usagi-merge: `usagi-merge.toml` at the top of the repository is used if it's
there, or the file `--groups` names. Each `[[group]]` is a rule; the first
whose conditions all hold names an object's group, and an object no rule
matches is in `Other`. The conditions, each optional (a list holds if any of
its globs matches, in any case):

| Key | Holds for |
|---|---|
| `map` | `true`: a map (a package with a level); `false`: any other package. |
| `class` | The object's class, with its package: `Engine.Light`. |
| `class-package` | The package its class is in: `DH_*`. `@project` stands for the project's packages. |
| `subclass-of` | The class or one of its superclasses: `Engine.Actor`. |
| `path` | The object's path in the package: `Walls.*`. |

`choice` (`ours`, `theirs` or `auto`) is the choice the group starts with. A
group's `name` may use `{group}` (the first part of the object's path),
`{class}`, `{class-name}` and `{class-package}`. Groups are listed in the
order of their rules, then by name.

### Animation sets

An animation set (`Engine.MeshAnimation`) holds every sequence of a skeleton
in one object, with its keys, so two branches that each add animations change
the same object. When both sides changed a set differently, and nothing of it
but its sequences differs between them (its properties and skeleton are the
same, and no two of its sequences share a name), it's merged by sequence:
each sequence that differs is listed as an object of its own, under
"Sequences of" the set, and gets an outcome as an object does (by its name:
a renamed sequence is a removal and an addition). Its reference is
`Sequence'Set.Name'`, and its path, for the group rules and `/`, is
`Set.Name`.

The set is written again: ours' sequences in their order, each from the side
chosen (left out if that side doesn't have it), then those only theirs has.
A sequence's notifies refer to objects of the package; keeping a sequence
whose notify's object is left out is a broken reference.

A set whose skeletons differ, or that can't be read, is one object, chosen
whole.

### Package flags

The package's flags (`ServerSideOnly`, `AllowDownload`, ...) aren't an
object, and aren't chosen: each flag is taken from the side that changed it
from the base (both sides can't change one flag differently). Without a base,
they're the package's choice's: ours', or theirs' if the package takes
theirs. When the sides' flags differ, the header shows what's written, and
the write screen each side's.

### Maps

A map's level holds a list of its actors. The list isn't chosen: it's made
again from the level of the side chosen for the level, without the actors
that are left out, and with the actors added from the other side. Everything
else is an object like any other.

Lighting, paths and BSP are worked out by UnrealEd from the geometry; a merge
that takes them from one side and the geometry from the other can leave them
not matching it. When a map takes objects from both sides, writing it says to
rebuild it in UnrealEd before committing.

### References

Nothing kept may refer to an object that's left out: keeping theirs' shader
needs the texture it uses, and an object ours removed can't be left out while
theirs' new object refers to it. Such references are found as choices are
made (`!ref` in the list, and `b` goes to the next), and the merge can't be
written until they're settled: by keeping the object referred to, or taking
the one that refers from the other side. A level's actors and the objects of
volatile properties (an actor's `Touching`, which the game works out again)
don't count; those are written as none. Packages outside the merge that
import an object it leaves out can't be checked: writing lists what's left
out.

### Writing

The merged package is ours' objects, in ours' order, each from the side chosen
(left out if that side doesn't have it), then the objects only theirs has,
taken from theirs, in theirs' order. Each is written again through its type,
with its names and references made the merged package's
(`PackageEditor::compose`, see [PACKAGE_FORMAT.md](PACKAGE_FORMAT.md)), and
the flags merged as above. If every object comes from one side, that side's
file is written as it is, but for its flags.

A package that can't be written this way (one with a class in it, or data no
type reads) is refused, with the object that can't be.

## Running it

| Command | Does |
|---|---|
| `usagi-merge BASE LOCAL REMOTE MERGED` | As git's mergetool: the four files git gives. An empty `BASE` is a two-way merge. Writes `MERGED`; exits with 0 if it did, 1 if not, so git marks the file resolved only when it is. |
| `usagi-merge [PATH]` | On its own, in a repository: the conflicted packages (or only `PATH`), one after another. |
| `usagi-merge --revisions BASE OURS THEIRS PATH -o OUT` | Merges `PATH` at three revisions rather than a conflict's, to try a merge. |
| `usagi-merge --install` | Makes usagi-merge git's mergetool `usagi` in this repository (`mergetool.usagi.cmd` and `trustExitCode`). |
| `usagi-merge --print-groups` | Prints the built-in group rules. |

| Option | |
|---|---|
| `--apply` | No view: write the merge if nothing is left to decide, or say what is (open conflicts, broken references) and exit with 1. |
| `--package ours\|theirs\|auto` | The package's choice. |
| `--group NAME=SIDE` | A group's choice. Repeatable. |
| `--object PATTERN=SIDE` | The choice for the objects whose path or `Class'Path'` matches `PATTERN` (`*`, `?`). Repeatable. |
| `--plan FILE` | The plan file to start from and save to. |
| `--groups FILE` | The group rules. |
| `--no-base` | A two-way merge. |
| `--download` | Download versions that aren't on this machine without asking. |
| `-o`, `--output FILE` | Where to write. Default: the conflicted file. |

Exit codes: 0 when the package was written, 1 when it wasn't (quit, or
`--apply` with something left to decide), 2 for an error.

### Git LFS

In a conflict, git's index holds the base, ours and theirs (stages 1, 2 and 3).
In a repository that keeps packages in Git LFS each is a pointer, and the
package is only on this machine if it's in the local LFS cache: ours always
is, theirs only if its branch was checked out here, and the base rarely. Run as
a mergetool, git has downloaded all three. On its own, usagi-merge reads them
from the cache, and shows which are missing, with their sizes, before it
downloads anything (`git cat-file --filters`); `b` merges without the base
instead.

The work tree's file is a broken pointer with conflict markers (git merges the
pointers as text), so the merged package is written over it, and `git add`
(`g` on the list) marks it resolved.

### Plan files

Every choice is saved as it's made, in `.git/usagi-merge/<path>.json` (`/`
written as `~`), so a merge can be stopped and picked up again. The plan
names the versions (their git blobs) it was made for, and isn't used for
others. It's removed once the package is written. It's JSON:

```json
{
  "path": "Maps/DH-Rederitz_Advance.rom",
  "versions": { "base": "…", "ours": "…", "theirs": "…" },
  "package": "auto",
  "groups": { "Engine": "theirs" },
  "objects": { "Light'Light12'": "ours" }
}
```

## Screens

### The conflicted packages

Run on its own, it lists the conflicted packages with which of their versions
are on this machine: `✓`, or a size (in yellow) still to download. `Enter`
merges one, `g` marks a written one resolved (`git add`), `q` quits. Opening a
package whose versions aren't all here shows them first: `d` downloads what's
missing, `b` merges without the base.

### The merge

```
 DH-Rederitz_Advance   ours main  theirs rederitz-geo
 35490 objects differ  from ours 29  from theirs 1309  same on both 33021  ready to write (w)
╭ Groups ──────────────────────────╮╭ Engine · changed only by ours ── 1 selected ───────────────╮
│ Package      Auto                ││ Engine.Light  1                                            │
│   35327 ours · 35466 theirs      ││ [x]• ~  Light12                            ours            │
│                                  ││ Engine.ReachSpec  24                                       │
│ Editor views Ours                ││ [ ]  +  ReachSpec104                       theirs: gone    │
│   5 ours · 5 theirs              ││ [ ]  +  ReachSpec105                       theirs: gone    │
│ Game         Auto                ││                                                            │
│   1146 ours · 1224 theirs        ││                                                            │
│ Engine       Theirs +1           ││                                                            │
│   34176 ours · 34237 theirs      ││                                                            │
╰──────────────────────────────────╯╰────────────────────────────────────────────────────────────╯
 Light12 takes ours
 Space select  a/n/i all/none/invert  f filter  / name  o/t take  r reset  u undo  Enter open  w write
```

The header names the sides and counts what comes from each, and what's left
to settle. On the left are the package and the groups: each one's choice
(dimmed when it's the level above's), how many of its objects are chosen on
their own (`+1`), its open conflicts (`!`), and how many objects each side
changed, but those both changed the same way (a group of only those says
there's nothing to choose). On the right are the objects of the group under
the cursor, by class, each with what each side did (`+` added, `-` removed,
`~` changed, in each side's colour), and what it takes: `ours`, `theirs`,
`…: gone` (the side taken doesn't have it) or `conflict`.

The list shows what differs between ours and theirs: conflicts, and what only
one side changed. An object both sides changed the same way (most of a map
saved again on both branches) has nothing to choose, and is hidden; the
pane's title counts them, and `f` shows them (as `same`).

| Key | Does |
|---|---|
| `Tab`, `←` `→` | The groups pane or the objects pane. |
| `↑` `↓`, `PgUp` `PgDn`, `Home` `End` | Move. |
| `o` `t` | Take ours or theirs: in the groups pane, for the group (or the package); in the objects pane, for the selection, or the object or class under the cursor. |
| `a` | In the groups pane: the group takes Auto. |
| `O` `T` `A` | The whole package takes ours, theirs or Auto. |
| `Space` | Select the object; on a class, every object of it shown. |
| `a` `n` `i` | In the objects pane: select everything shown, nothing, the opposite. |
| `f` | Show what differs between the sides (the default), the open conflicts, what only ours changed, only theirs, both (differently), or everything, the same on both too. |
| `/` | Show the objects whose path (or `Class'Path'`) matches: a part of it, or a glob with `*` and `?`. `Esc` goes back to the default. |
| `r` | Hand the selection (or the group) back to the level above. |
| `u` | Undo the last choice. |
| `c` `b` | Go to the next open conflict, or broken reference. |
| `Enter` | The object's versions side by side. |
| `w` | What will be written; `y` writes it. |
| `?` | The keys. |
| `q` | Quit: the choices are kept in the plan file. |

A selection stays as the filters change, so it can be built from several, and
the pane's title counts it. Taking a side for thousands of objects is one step
to undo.

The colours mean one thing on every screen: blue is ours, orange theirs, red
a conflict or a broken reference, green resolved or the same on both, yellow
needs attention (a rebuild, a download, a filter), grey unchanged or a label,
and cyan the keys and the pane with the focus.

### An object

`Enter` shows an object: what each side did to it, what it takes, any
reference that would break, and the properties either side changed, as they
are in the base, ours and theirs (a side's value in its colour where it
changed it). A change to its native data (a texture's pixels, a mesh), flags
or size is noted below. `o`, `t` and `r` choose for it; `Esc` goes back.

### Writing

`w` shows how many objects come from each side, what's left out, what's still
open, the references that would break, and for a map with objects from both
sides, that it needs rebuilding in UnrealEd. `y` writes it once nothing is
open and nothing would break.

## Trying it

`--revisions` merges any three revisions of a package, so merges can be tried
without making a conflict, and `--apply` with `--group` and `--object` does
it without the view:

```sh
usagi-merge --revisions 2e4c3b1e8 64a84c34a 8b442914e \
    DarkestHourDev/Maps/DH-Rederitz_Advance.rom -o /tmp/merged.rom \
    --apply --package theirs --object 'DHAdvanceObjective*=ours'
```

It reads the versions from git and the local LFS cache, and downloads only
with `--download`.
