# Rename

Design notes for renaming in the language server (`textDocument/rename`),
and for the project-wide index of uses it stands on. Decisions are recorded
here so later work can follow them. What's built is marked.

## Scope

Rename variables, arguments, locals, labels, class members (functions,
states, consts, enums and their values, structs and their members) and
classes, in code only.

- **Code only.** `.ini` and `.int` files aren't edited, and neither are
  names inside string and name literals (`GotoState('Foo')`, `"Pkg.Foo"`).
  A class rename can't update saved maps, packages or config either.
- **Refuse outside the workspace.** If the declaration, or any use of it,
  is in a file outside the workspace folders (the game's own source, say),
  the rename is refused with a message that names the file. So is renaming
  a function that overrides one declared there.
- **Refuse what C++ names.** A `native` function or class, and an `event`
  that overrides a native one.
- **Refuse unparsed text.** An affected document with changes the last tree
  doesn't have.
- **Collisions are refused.** The new name can't be declared in the same
  scope, in the class's chain or its subclasses, and can't capture another
  symbol the renamed uses are in the scope of.
- **A class rename also renames its file** (`Foo.uc` to `Bar.uc`), as UCC
  needs the two to match: a `RenameFile` in the edit, so the client has to
  support resource operations. Without that, the rename is refused.

## Order

1. **The project-wide index of uses** (`usagi_core::project_refs`): every
   use in the project of a declaration, a class, or the overrides of a
   function. Built first, as everything else stands on it. **Built.**
2. **Type names with spans** in the syntax tree (below), which classes need.
   **Built.**
3. **Phase 1, in the file:** locals and arguments, with `prepareRename` and
   `rename` through the last tree. **Built.** Labels wait for phase 2: code
   elsewhere jumps to them by name (`GotoState('Busy', 'Begin')`), which a
   rename of code only can't follow.
4. **Phase 2, members** through the index. **Built**, except labels, which
   stay refused: other code jumps to them by name in strings.
5. **Phase 3, classes**, with the file rename. **Built.**

## Type names with spans

A type written as a name (`var Foo X;`, `local Foo.Bar B;`) is
`Type::Identifier`. It carries the name's span, as `Type::Class` does, so
that a class named there can be found exactly. Finding them with the lexer
was the other choice, and was rejected: it's a guess, and a wrong guess in a
rename breaks the build, as in `var Controller Controller;`, where the same
word is a type and a name.

## Bare names and qualified names

The index resolves a written name by what it's written as, and keeps the span
of each part:

| Written | Means |
|---|---|
| `Name` | A class, or a struct or enum the class (or its parents) declares. |
| `Class.Name` | A struct or enum declared in the class or its parents. |
| `Package.Class` | A class, told apart from classes of the same name in other packages. |
| `Package.Class.Name` | A struct or enum of that class. |

`Project::class_from` and `Project::resolve_type` already resolve these. The
grammar takes `Name` and `Class.Name` in a declared type, as UCC does
(`GetVarType`, `Editor/Src/UnScrCom.cpp`: a class found by name, then `.` and
a member of it). Package-qualified names are written in object literals,
`defaultproperties` and strings (`class'Pkg.Foo'`), where the index resolves
them and renames the class part alone.

A two-part name may be `Package.Class` or `Class.Name`: it's a class in a
package first, if the project has one, and a class's member otherwise.

## The index

`usagi_core::project_refs::uses(project, subject)` gives a subject's uses in
every class of a [`Project`](PROJECT_ANALYSIS.md), as spans in each class's
file, in two lists:

- **`found`**: the names that are the subject's, and its declarations. A use
  has a `UseKind` (its own declaration, a reference in its file, an
  inherited name, a member of another object, `defaultproperties`, or a
  name written in a declaration or literal).
- **`uncertain`**: names written as the subject's that the index can't tell
  from a use of it, or from another's. A rename refuses when there are any,
  naming them.

The subject is a `Declaration` (a variable, function, state, const, struct,
enum, enum value, struct member, local, argument) or a `ClassId`. A function
stands for its whole family (`project_lint::family`): the functions that
override each other, in classes and in states.

Where the names come from, all recorded by the symbol table:

| What | Where it's recorded |
|---|---|
| Names in code that its file resolves | `references_to` |
| Names it doesn't (inherited, or another class's, or a class used as a name) | `unresolved_uses`, resolved as the compiler would (`inherited_lookup`, `in_within`, then a class or a type) |
| Members of other objects, classes and structs | `member_uses`, through the type of what they're members of (`typing`) |
| Properties and functions `defaultproperties` assigns, struct members and `Begin Object` properties inside values | `unresolved_default_properties`, `unresolved_default_functions`, `default_members` |
| Types, `extends`, `within`, `dependson`, `class<...>`, struct and state parents, `ignores`, casts to `class<...>` | `written_names` (`NameRole`) |
| Class names in `Class'...'` literals, `class'Pkg.Name'` paths and `Begin Object Class=`, in code and in `defaultproperties` | `written_names` (`ObjectClass`, `ClassPath`) |

### Known gaps

These are `uncertain`, so a rename refuses rather than miss them:

- An enum's value written where its enum is known only by the type expected
  (`Mood == M_Calm`, `Mood=M_Calm` in `defaultproperties`), as UCC finds it,
  when another enum has a value of the same name. If the subject is the only
  value of its name in the project, those names are it.
- A member of something whose type isn't known, such as `default.X.Member`
  (the table doesn't give a `default.X` access a type yet).
- A member through a name that isn't a function's, an object's or a
  struct's.

A name that's both a function and a class (`Trigger(Other)` in a class with
a `Trigger` function) is taken as the function. UCC tries the class first for
a call of one argument, so a cast to it is a use of the class.

### Checking it

`tests/project_refs_corpus.rs` (ignored; `USAGI_REFS_CORPUS=<folder>`) runs
the index on real classes and functions and checks that every use found is
the subject's name at its span, and lists the words of that name that aren't
a use. On Red Orchestra's source with Darkest Hour's (7,547 classes) every
span is right, one subject takes about 0.2 s, and the words left over are
variables, members and arguments that are named as a class is.

## Phase 1: locals and arguments

`Tree::prepare_rename` and `Tree::rename` (`navigation.rs`) answer
`textDocument/prepareRename` and `textDocument/rename` for a local or an
argument, from the last tree. The edit is the declaration and every
reference (`references_to`), in the one file.

Refused, with the reason as the error's message:

- Text the tree hasn't seen (an edit since the last parse): spans could be
  wrong.
- Anything but a local or an argument, for now.
- A new name that isn't a name, or that the language gives a meaning to.
- A new name already declared in the scope.
- A new name that something else the symbol is visible to uses, which the
  renamed symbol would then be taken for: a reference to another symbol, or
  a name the file doesn't declare (an inherited variable), in the scope of
  the symbol or inside it.

Another case of the same name (`Left` to `LEFT`) is a rename, and skips the
collision checks, as UnrealScript names compare without case.

`rename_corpus` (ignored; `USAGI_RENAME_CORPUS=<folder>`) renames sampled
files' locals and arguments one at a time, and checks that the text still
parses and has the same references.

## Phase 2: members

Variables, consts, functions (with their overrides), states, structs, enums,
enum values and struct members, from their declaration or from any use the
index finds: in the file, inherited, through another object, in
`defaultproperties` or written in a type. The name at the cursor is found by
`project_refs::subject_at`, which runs the same resolution as `uses` on the
one class.

The language server answers from its project thread (`project.rs`,
`Projects::rename`), against the index of the game's source with the
document's last tree in its file's place (as the project lints do), and
sends one `WorkspaceEdit` with the edits of every file. The index's tables
are trimmed, so the rename parses the files again whole, in a project of
its own that `prepareRename` builds and the rename reuses (see
[LANGUAGE_SERVER.md](LANGUAGE_SERVER.md)).

Refused, with the reason as the error's message, as well as phase 1's:

- Text the last tree hasn't seen, in the document renamed from; and an
  open document, affected by the rename, whose text isn't what's on disk
  (its uses were found in the file as saved).
- A file of the project that doesn't parse: uses in it can't be found.
- Any name in `uncertain` (see above): the message gives where.
- A use in a file outside the workspace folders, or no workspace folders.
- A `native` function or variable, or an operator, in the function's
  overrides too (`check_rename`). An `event` that nothing native declares is
  renamed: only script calls it.
- A new name declared in the scope, in a class the declaration's class
  extends, or in one that extends it (variables and functions share
  names), or one that a use would be taken for (a local or argument of that
  name where it's used). Another case of the same name is a rename.
- A new enum value that's already the name of one.

The Latin-1 source UCC reads isn't what an editor assumes: the edits' ranges
count characters of the file as `usagi_core::source::decode` reads it. An
editor that opens such a file as UTF-8 may write the other characters back
wrong; set its encoding for UnrealScript files (VS Code: `files.encoding`).

`rename_members` in `tests/project_refs_corpus.rs` (ignored) renames sampled
members one after another in memory, checks that every changed file parses,
that the declaration has the same uses afterwards and none uncertain, and
that the project has no more problems than before.

## Phase 3: classes

A class is renamed from its declaration or any use of its name: `extends`,
`within`, `dependson`, types, `class<...>`, casts, `Class'...'` and
`class'Pkg.Name'` literals, `Begin Object Class=`, and `Class.Member`. Only
the class part of a qualified name changes.

The edit is `documentChanges`: the text edits of every file, in the files as
they are, then a `RenameFile` of `Foo.uc` to `Bar.uc` in its folder. The
editor has to say it handles `documentChanges` and the `rename` resource
operation (`workspace.workspaceEdit`); otherwise the rename is refused, as
a class renamed without its file doesn't compile.

Refused, as well as what members are:

- A `native` class.
- A name that's a class already, or a struct or enum somewhere in the
  project (a bare type name finds classes first, so uses of the struct would
  become uses of the class).
- A file not named for its class, or a file of the new name that exists.

Names inside strings and name literals, `.ini` and `.int` files and saved
packages keep the old name, as decided above.
