# Language server

A design for an editor language server (LSP) for UnrealScript, built on
usagi's crates. [Milestones](#milestones) marks what's built: the rest is a
plan to check against the code as it's written.

## Why the parser is the problem

The parser (`usagi-core`, pest) is all-or-nothing. `parse_program_with_precedences`
returns an error on the first failure, and PEG parsing has no error recovery.
While someone types, the file is almost always broken for a moment, so the
whole file loses its tree, and everything built on the tree (highlighting,
symbols, lints, completion) stops with it. The error position is the furthest
point the parser reached, which is often not where the mistake is.

Fixing this is a separate question from the server itself. The options, in
rough order of cost, are:

1. **Lexer-based highlighting.** A token-level lexer never fails. Highlighting
   always works, whatever the parser does.
2. **Keep the last good tree per file.** Show diagnostics and symbols from the
   last parse that succeeded, and mark them stale until the next one does.
3. **Chunked reparsing.** UnrealScript is mostly top-level declarations and
   brace-delimited functions. A brace-matching pass splits the file into
   chunks, and an edit only reparses the chunk it touches with the existing
   parser. A broken function loses only its own symbols.
4. **Statement-level recovery in pest.** A fallback alternative for statements
   and declarations that skips to the next `;` or matching `}` and records an
   error node. It handles a half-typed line, but nested blocks and unbalanced
   braces are awkward, and it changes the grammar the compiler uses, so it
   would need a mode of its own.
5. **A tolerant editor grammar.** A tree-sitter grammar used only by the editor,
   with its own error nodes and incremental reparsing. This is the most robust
   option and the most work. It would need a test that every file pest parses
   also parses here with no error nodes, using the corpus, so the two grammars
   can't drift apart unnoticed.
6. **A hand-written recursive-descent parser** with a lossless tree and error
   recovery (as rust-analyzer and Roslyn do). The best result and a rewrite of
   the front end, so it's worth it only if the compiler is replaced anyway.

Editor behaviour around these: reparse after a short pause, not on every
keystroke; parse on save for lints; report errors at the end of the previous
token, not at the furthest point the parser reached.

**Recommendation:** 1 to 3 first, with no new parser. They fix most of the
typing problem and reuse what exists. Add 5 only when features need a tree
through a broken expression, such as member completion inside a half-written
line.

### What's most disruptive while typing (options 1 to 3)

If the server uses only lexer highlighting, a last good tree, and chunked
reparsing, the hardest parts to get right are these.

- **Stale spans drift.** A stale tree holds byte offsets from the old text.
  Adding or deleting a line above a function shifts every stale diagnostic,
  symbol and span, so squiggles and go-to-definition land on the wrong lines
  until the next successful parse. Each edit's delta must be applied to any
  span after the edit point, on every change, not only on save. Clear the
  stale spans when a reparse succeeds. This is the easiest part to get wrong,
  and the easiest to test: write tests for edits above, inside and across
  chunks.
- **Locals vanish in the function being edited.** While a function is
  half-written, its chunk fails to parse and the server keeps the old version.
  That old version lacks the locals and parameters just added, so completion
  and "undefined name" errors inside that function are wrong when they matter
  most. Suppress diagnostics for the chunk containing the cursor, and take the
  names it declares from a lexical scan of its text, not from the tree.
- **Brace matching fails where the user is working.** Chunk boundaries come
  from matching braces. An unmatched `{` shifts every later boundary, so the
  rest of the file can become one broken chunk and lose its symbols until the
  brace is closed. Treat a line beginning with a declaration keyword
  (`function`, `state`, `var`, ...) as a boundary even when the braces don't
  balance, so one missing `}` stays within its own chunk.

## Object reference completion

Hand-writing object references is the most common friction, for example:

```
Texture'DH_Breda30_anm.BREDA30_1ST'
```

Typing `.` after `DH_Breda30_anm` should offer the objects and groups under
it, filtered to `Texture` objects. Typing `Texture'` should offer packages.

### This doesn't need the parser

The grammar already treats this as one token. `object_literal` is an
identifier followed by a single-quoted string (`UnrealScript.pest:53`), and the
string runs to the closing quote on the same line. So the context is lexical:
on the current line, before the cursor, find `Identifier'`, with no closing
quote after it. Everything after the quote up to the cursor is the path typed
so far.

That means this completion:

- works in a file the parser rejects, because the parser isn't involved;
- can ship before any tolerant parser exists;
- doesn't depend on the AST or the symbol table at all.

Pitfalls for the lexical check: `'` also starts name literals (`'Foo'`) and
`goto` labels, and it appears inside `"` strings and `//` comments. The
detection should use the real lexer's token boundaries, not a plain regex
over the line, so that text inside a string or comment is never completed.

### What the server offers

The server reads the game's packages through `usagi-pkg`, using the game's
`Paths` (`usagi_runtime::Game`), and a `Packages` instance that it keeps for
the session (`Packages::get`, `Packages::add`, and `Packages::available` for
the list of package names).

Given the class and the path typed so far:

- **Before the first `.`** (the package): the names of the packages on the
  game's paths (`Packages::available`), with no reads of package contents.
- **After the package and a `.`**: the groups directly under the typed path,
  then every object of the class below it, in its groups too, since groups
  needn't be typed (see [Milestones](#milestones)).
- **The class**: an object reference's class is a class and accepts its
  subclasses, so `Material'...'` accepts any object whose class extends
  `Material`. Use `usagi_runtime::ClassIndex` for this. Names match ignoring
  case, as `ObjectPattern` does, but insert the name as the package stores it.
- **Imports** are references in another package, not objects this package
  owns. Completion reads the target package's exports, so imports are not
  offered.

### Accepting an item

The text edit replaces the partial segment after the last `.` (or after the
quote) up to the cursor, not the whole literal. If the editor has already
inserted a closing `'` after the cursor (many editors auto-pair quotes), the
edit must not add a second one. The trigger characters are `.` and `'`. The
client filters by the typed prefix, but the server also filters when a list is
large and marks the result as incomplete, so the client asks again as the user
types more.

### Costs and caching

A large package can have thousands of exports. `Package::open` reads the
tables and leaves the data for later, so the tables are the cost to keep. A
cache of opened packages, keyed by path and modification time, means a
keystroke reads nothing from disk. A package that changes on disk (after a
build) is reopened on its next use.

### Limits

- Packages are binary and change only when they're built. An object a mod is
  about to write, in its own source, isn't in any package yet. Completing
  those needs the source's declarations (`usagi-core`'s `SourceClasses`) as a
  second source, which is a separate piece of work.
- If the package isn't on the game's paths, there's nothing to complete. The
  server should say which packages it searched, not show an empty list.

### Related

On `class'Pkg.Name'`, only the last segment is the class: hover and
go-to-definition on `Pkg` give nothing. The same lookup gives hover on an
object literal (built; see below); go-to-definition on one, to the export it
names, isn't built. Lints C026 and S025 check every object literal against
the packages, reporting a reference that no object matches, or several do.

## How this shapes the server

- **Two sources of context.** Completion inside an object literal uses the
  lexer and the package index. Completion of members, locals and functions
  uses the AST and symbols, which need a tree. The server should keep these
  separate, so the first doesn't wait on the second.
- **A long-lived runtime.** The package index is the start of the "persistent
  runtime" in [WISHLIST.md](WISHLIST.md#a-persistent-runtime). The server
  should hold one `Packages` per game for the session, not reopen the game on
  each request.
- **Position in the text.** Completion needs the cursor's line and the text
  before it. The server keeps the document's text up to date from the editor's
  change events, so it doesn't reread the file.

## The server as built

- **`usagi-lsp`.** The server is a crate of its own (`crates/usagi-lsp`),
  and `usagi lsp` runs it, so an editor needs only the `usagi` binary. It
  reads the configuration through `usagi-config`, as the CLI does.
- **`lsp-server` and `lsp-types`**, rust-analyzer's synchronous library,
  with no async runtime.
  - **Threads.** The main loop (`server.rs`) waits on the connection, on the
    worker's results and on a timer, and handles messages in the order they
    come. Parsing and formatting run on one worker thread (`worker.rs`) with
    the parser's large stack (`check::STACK_SIZE`).
  - **The pause.** A change is parsed 250 ms after the last one, and a
    document just opened is parsed at once. Of the parses waiting, the worker
    runs only each document's latest.
  - **Stale results.** A result for a version that has since changed is
    dropped.
- **Configuration.** For each file, the server finds the configuration from
  the file's folder (`config::find`, `with_default_mod`) and keeps it by its
  path, since loading one reads the game's `Object` for its operator
  precedences. A document that isn't a file takes the first workspace
  folder's. Everything is loaded again when the editor reports that a
  `usagi.toml` changed (`workspace/didChangeWatchedFiles`, which the client
  registers). The server reads `build.pre-build` and `build.post-build` with
  the rest of the file, and never runs them: only `usagi build` does.
- **Text and encoding.** The editor sends decoded text, so the server never
  reads the file. The VS Code extension sets `files.encoding` to
  `iso88591` for UnrealScript, to read files as UCC does. A UTF-16 file is
  recognised by its byte order mark. Positions are UTF-16 code units
  (`document.rs`).
- **Syntax errors.** pest's position is the furthest the parser got. When
  only whitespace and comments, over a line break, separate it from the
  token before, the error marks that token's last character instead: the
  usual mistake is a missing `;` at the end of the line before.
- **The last good tree** of each document is kept, but nothing uses it yet.
  While the text doesn't parse, only its syntax error is reported. The
  problems found in the last good tree aren't shown, since their spans would
  drift with the edits (see [above](#whats-most-disruptive-while-typing-options-1-to-3)).
- **The VS Code extension** is in `editors/vscode`. It's plain JavaScript
  using `vscode-languageclient`. A workflow (`.github/workflows/vscode.yml`)
  packages it as a `.vsix`, and its README says how to install it.

## Milestones

1. **Diagnostics end to end (built).** This covers:
   - the document store;
   - parsing after a pause;
   - syntax errors, recovered problems, and the lints selected for the file,
     as `usagi lint` reports them for that file;
   - quick fixes from lints' `Fix`es, one for each of a problem's
     `choices` too (none of them preferred: S025's, one for each object an
     ambiguous reference may mean), and `source.fixAll.usagi` for every
     safe fix;
   - document formatting;
   - the VS Code extension.
2. **A lexer and semantic tokens (built).**
   - **The lexer** (`usagi_core::lexer`) never fails. It reads comments,
     strings and names as `source::comment_ranges` does. Its keywords are the
     words the grammar matches in any case, and a test keeps the two lists
     the same. A quote right after an identifier or `class` starts an
     object's path (`Texture'Pkg.Tex'`); after anything else, a name.
   - **The corpus check** (`tests/lexer.rs`, ignored, with
     `USAGI_LEXER_CORPUS`): every file lexes, the tokens cover it exactly,
     and its comments are the ones `comment_ranges` finds. It passes on
     UT2004's source (2,503 files) and Red Orchestra's with Darkest Hour
     (7,547).
   - **Highlighting** comes from `semanticTokens/full` (`semantic.rs`).
     Keywords, comments, strings, numbers, directives and the compiler's
     own types (as keywords) come from the lexer. The extension's TextMate
     grammar (`syntaxes/`) marks comments, strings, directives, numbers,
     keywords and the built-in types: it colours the declarations in
     hovers, which semantic tokens don't reach, and makes the editor's
     bracket pair colouring skip the brackets in comments and strings.
   - **Colours follow** EliotVU's UnrealScript language service
     (`server/src/UC/documentSemanticsBuilder.ts`): classes are `class`,
     structs `struct`, enums `enum`, a `const` a `readOnly` property, a
     static function `static`, a state a `namespace`, and labels and names
     (`'Begin'`) strings (a label `readOnly`, a name `static`).
   - **Types' names** are found by where they are, from the lexer alone, so
     they're coloured in broken code too. Each is a `struct` or `enum` if
     the file declares one by that name, and otherwise a `class`:
     - a name followed by another name (a type and what it declares:
       `var Actor A`, `local Pawn P`, `function Actor F(Pawn Other)`), and
       both halves of a struct or enum named with its class
       (`local DarkestHourGame.ArtilleryResponse R`);
     - the class's own name, after `class`;
     - a name after `extends`, `expands` or `within`, in `class<...>` or
       `array<...>`, or in `dependson(...)` or `super(...)`;
     - the class before an object literal (`Texture'...'`).

     Past `defaultproperties`, nothing is declared, so none of these apply,
     and neither do the compiler's types (`Name=G` is a property).
   - **Names** come from the last tree's symbol table: properties,
     functions, parameters, locals, constants, enums and their values,
     structs, states and labels. A `const` and a `var const` are
     `readOnly`, which themes colour as constants, as they do enum values.
   - **Names declared in other classes** aren't coloured until the lookups thread has found
     what they are (`Classes::classify`). After each parse, the worker
     sends it the tree's table, and it looks up each name the file uses but
     doesn't declare, as hover does; a name it finds no declaration for but
     a class (a cast, `Pawn(Other)`) is a class. The main loop adds what it finds to
     that version's names and asks the editor to fetch the tokens again.
     The classification comes on the same queue as the tree, after it; if
     the document has parsed again since, it's dropped. On Darkest Hour
     it takes 8 to 26 ms after a parse, once the class's chain is read
     (0.3 to 0.6 s the first time).
     - When the tree is of the current text, each name is coloured by what
       it declares or refers to, by position.
     - When the text has changed since, each name is coloured by what the
       tree declares it as, by name. This means names keep their colours
       while you type, since the editor asks for tokens before the parse.
   - **After each parse** the server asks the editor to fetch the tokens
     again (`workspace/semanticTokens/refresh`), if the editor can.
   - **Not yet:** tokens for a range, and deltas.
3. **Object literal completion (built)**, as [designed above](#object-reference-completion).
   - **Where.** `completion.rs` finds the object reference the cursor is in
     with the lexer alone: an `ObjectPath` token, after its opening quote and
     before its closing one. The class is the token before it. An item
     replaces the whole segment the cursor is in, up to the next `.` or the
     closing quote, and the trigger characters are `'` and `.`.
   - **What.** `library.rs` keeps one `Packages` per game, found from the
     document's folder (`Game::find`), on a thread of its own, so a parse
     never holds a completion up. Outside a mod's folder, the game is the
     mod the configuration builds by default (`[build] mod`), as `usagi
     build` takes it, since a mod's source packages are in the game's
     folder.
     - Before the first `.`, it offers every package on the game's paths:
       for `class'...'`, only script packages (`.u`).
     - After it, the groups directly under the path, then every object
       below it, in its groups too, sorted by name. An object shows the
       groups it's in, and inserts just its name. UCC finds an object
       literal in any package (`StaticFindObject(Type, ANY_PACKAGE, ...)`,
       `Editor/Src/UnScrCom.cpp`), and there `Pkg.Name` also finds
       `Pkg.Group.Name` (`StaticFindObjectFast`, `Core/Src/UnObj.cpp`). A
       name that two objects below the path have inserts its groups too, so
       the reference can't find the other one. It works the same in a
       group. An object is offered if its class is the reference's class or
       extends it.
       That's found by walking the class's superclasses with
       `Packages::class_scope` and `superclass`, one class at a time, and
       remembered. For a class the engine declares in C++ alone
       (`StaticMesh`), its `native_class`.
     - `ClassIndex` isn't used, since it reads every `.u` file in full.
     - What's typed so far filters the list, ignoring case. With more than
       500 items, the list is marked incomplete, and the editor asks again
       as more is typed.
   - **Why not.** When there's nothing to offer (no game above the file, or
     no such package), the list has one item that says why and changes
     nothing if it's accepted. It names the game's search paths
     (`Textures/*.utx`).
   - **Packages that change.**
     - `Packages` never lists a folder again, and `Package::open` panics if
       a file changes before its data is first read. So the library watches
       the folders on the game's paths and every package file it has read,
       and starts over with a new `Packages` when one's modification time
       changes (a build).
     - If reading a package panics anyway, the panic is caught, that
       completion says it failed, and the library starts over.
   - **On Red Orchestra** (release build), a list takes 0 to 14 ms,
     including opening packages the first time.
   - **Hover** over an object's path (built, in `objects.rs`): the
     packages thread finds the reference the cursor is in with the lexer
     (`completion::reference_at`; not a class's, `class'...'`, whose hover
     is the source's), and the objects it stands for as UCC finds them
     (`Packages::objects_named`). One shows its class and full path
     (`Texture `DH_Weapon_tex.AlliedSmallArms.50CalMain``); several are
     listed, as S025 reports them; none gives no hover. An object whose
     class has a preview (`usagi_io::preview`, see
     [ASSET_PIPELINE.md](ASSET_PIPELINE.md#previews); for now, textures)
     also shows the preview's line (a texture's format, size and mipmaps)
     and its picture, no taller than 128 pixels, so that the hover needn't
     scroll (a texture's largest mipmap that short, or its largest scaled
     down by a whole factor until it is, keeping its shape), as a PNG in base 64 in a
     `data:` URI in the Markdown, which editors show where they wouldn't
     show a file the server wrote. VS Code cuts Markdown past 100,000
     characters (`preprocessMarkdownString`,
     `src/vs/base/browser/markdownRenderer.ts`), which would leave the
     picture's link as text, so a picture that would take more (a very wide
     or noisy texture) is halved in height again until it doesn't, down to
     a pixel tall: there's always a picture. One that can't be drawn
     says why. On Darkest Hour, a 1024×1024 DXT1 texture's hover takes
     about 0.1 s (release build), and its Markdown is about 20 KB.
   - **Not yet:** objects a mod's source is about to add (see
     [Limits](#limits)), and go-to-definition on a reference.
4. **Stale trees, chunked reparsing and navigation.** This covers:
   - moving the last good tree's spans with each edit, and showing its
     problems while the text doesn't parse (built). The server keeps each
     document's last tree with its problems, and records each change's
     bytes in `edits.rs` (`Edits`). When a parse fails, it publishes the
     syntax error and the tree's problems, each moved by the edits since.
     A problem whose text an edit changed, or inserted text into, is
     dropped. Text inserted at either end of its span doesn't change it.
     These problems offer no fixes until the text parses again, since
     their edits were found in the old text;
   - chunked reparsing;
   - hover, go-to-definition and references within the file (built), in
     `navigation.rs`, from the last tree's `SymbolTable`: the name at the
     cursor (or just before it) is a reference (`reference_at`), a
     declaration (`symbol_at`), or a struct or enum named alone as a type
     in a declaration (`written_names`: a variable's, argument's, local's
     or return type, `array<E>`, a struct's `extends`) that the file
     declares.
     - **Hover** shows the declaration as written, over all its lines
       (from its modifiers to the `;` or the `{` that opens its body, found
       with the lexer), what kind of symbol it is, and the comments just
       above the declaration. A blank line between a comment and the
       declaration makes the comment not its documentation.
     - **References** are the declaration and `references_to`, and for a
       struct or enum, the declarations that name it as a type.
     - **While the file is broken,** the cursor's offset is moved back
       through the edits since the tree (`Edits::backward`) and the spans
       found are moved forward. A name an edit has touched gives nothing.
   - the outline (built), `textDocument/documentSymbol` in `outline.rs`,
     which also feeds breadcrumbs and Go to Symbol in Editor. From the last
     tree's `SymbolTable`: the class holds its consts, variables, enums
     (holding their values), structs (holding their members), functions,
     and states (holding their consts, functions and labels). Arguments,
     locals and functions' consts are left out. Each symbol's range is its
     whole declaration (`declaration_span`: a variable's names share their
     `var` line) and its selection is its name; the detail is a variable's
     or function's type, or what a class or state extends. While the file
     is broken, a symbol whose name an edit has touched is left out with
     what it holds, and a declaration an edit changed inside stretches over
     the edit (`Edits::forward_near`), so typing in a function keeps it.
     A request for a file that hasn't parsed yet waits for its first parse
     (or its close) rather than answering with nothing: VS Code keeps an
     empty outline until the next edit, leaving breadcrumbs and sticky
     scroll without the class's functions;
   - hover and go-to-definition across the project (built), in
     `classes.rs`, for what the file's table can't resolve: an inherited
     name (`unresolved_uses`), another object's member (`member_uses`:
     `Other.X`, `class'C'.static.F`, `default.X`, `Super.F`,
     `Super(C).F`), a type named in a declaration that the file doesn't
     declare (looked up as a struct or enum through the class's chain, or
     else a class: `var EPhysics P`), a word that names a class, or a
     struct or enum named with its class
     (`DarkestHourGame.ArtilleryResponse`). The project's source
     is read lazily, only the classes a lookup walks into:
     - **The index** of class names is a folder listing of each source
       root's `<Package>/Classes/*.uc` (the mod's root first, then the
       game's), with nothing parsed. It's listed again when a root or a
       `Classes` folder changes.
     - **A lookup** builds a `Project` of the document's last tree and the
       classes loaded so far, and uses its rules (`Project::lookup`,
       `lookup_function_in_state`, `typing::type_of`). Where a chain of
       parents it needs is missing a class, it loads that class from the
       index and builds the project again.
     - **Parsed classes** are kept until their file's modification time
       changes. The document's own class is always its tree, not the file
       on disk.
     - **Threads.** Lookups run on a thread of their own, with the parser's
       stack, so parsing a class never holds diagnostics up. When a
       document parses, the worker asks that thread to read its parent and
       the parent's chain, once per class. On Darkest Hour, reading
       `DHPawn`'s chain takes about 1.2 s (release build); afterwards a
       lookup takes 10 to 20 ms.
     - **Rename** (`prepareRename`, `rename`) of locals and arguments, from
       the last tree, and of class members, across files, through the
       project index (`project.rs`), with refusals for what would change
       the code's meaning; and of classes, with their files, for editors that
       can rename files in an edit. See [RENAME.md](RENAME.md).
     - **Signature help** (`signature.rs`) shows the declaration of the
       function the cursor is calling, with the parameter it's at
       highlighted (`(` and `,` trigger it). The call is found with the
       lexer, so it works while the text doesn't parse: the nearest open
       `(` after a name that isn't a declaration's or a keyword's, and the
       commas since in its own parentheses. The function is the file's own
       (from the last tree), or else looked up in the parents as a name
       used in code is; one the tree doesn't know of and whose class isn't
       in the project gives nothing. A call on another object's member
       (`Other.F(`) is found only when the last tree had that call (a
       [wishlist](WISHLIST.md#language-server) item).
     - **`defaultproperties`.** A property assigned there that the file
       doesn't declare is looked up in the parents like a name used in
       code: hover, go-to-definition and highlighting work on it. So do
       the names inside a value: a struct's member (`Hurt=(Depth=3)`, also
       in arrays and nested), found through the property's type, and a
       property assigned in a `Begin Object` block, found in the block's
       `Class=`.
     - **Hover** shows the declaration, its kind and the class
       that declares it, and the comments above it. A comment counts only
       if it starts its own line and no blank line comes between it and
       the declaration, and rules (`-----`, `=====`) are left
       out.
     - **Structs.** A member of a struct (`Response.Type`) is found in the
       struct's own scope, as `typing` finds it, whether the struct is
       named alone or with its class (`DarkestHourGame.ArtilleryResponse`).
     - **Other classes' enums.** UCC finds a value of an enum another
       class declares through the type it expects (`Hint->Enum` in
       `FScriptCompiler::GetToken`): the other side of a comparison or
       assignment, or a `switch`'s subject. The table doesn't record those,
       so a value not found in the class's chain is looked for in the enums
       of the classes the document declares things with (its variables',
       locals', arguments' and return types, and the class in
       `Class.Struct`).
     - **Classes' names.** A name with no other declaration is a class's,
       if the project has one by that name: a cast (`Pawn(Other)`) or
       `super(TeamGame)`. In a class literal (`class'Engine.Pawn'`), the
       last segment of the path names the class; other objects' paths
       aren't looked up.
     - **Not yet:**
       - classes that only compiled packages have;
       - members of a struct a struct extends;
       - references across the project, which needs every class (a
         background index, as `usagi lint` builds);
       - object literals.
5. **The lints that need the project (built)** (`project.rs`). They run
   after each parse, on a thread of their own, against an index of every
   class in the game's source, as `usagi lint` would run them.
   - **The index** is every class file under the source roots (the mod's
     first; `<root>/<Package>/Classes/*.uc`), each parsed for its symbol
     table, in parallel, the first time a document asks: 1.3 s for Red
     Orchestra with Darkest Hour. Before each run, the files are checked:
     one that changed on disk is parsed again, and the folders are listed
     again when they change; then the project is built again.
   - **Each table is held once.** The project takes the files' tables
     rather than copying them, and gives them back (`Project::into_files`)
     to be built again, with only the changed files parsed again.
   - **Tables are trimmed** (`SymbolTable::trim`) as they're parsed: the
     lints read other classes' declarations and uses of names, but only the
     linted class's calls, typed values, operators and the like, so those
     are dropped, about half of each table. An open document's table, from
     the worker, is whole; a trimmed one's dropped parts panic when read,
     in debug builds. On Red Orchestra with Darkest Hour the thread holds
     about 270 MB; with whole tables about 420 MB, and with a copy of each,
     as it was, about 720 MB.
   - **A rename** reads every file's table whole, so it builds a project of
     its own: the open documents' tables, and the files parsed again whole
     (1.3 s and about 320 MB more on Darkest Hour). The project
     `prepareRename` builds is kept for the rename that follows it, which
     then takes about 0.5 s, and dropped when the rename is done or
     anything else is asked; on Linux, `malloc_trim` then gives its memory
     back, as glibc would keep it.
   - **The document's own table** replaces its file's
     (`Project::replace_table`), so the problems are those of the text in
     the editor; a document not on disk is added. The project is built
     again only when files changed on disk, or the document's class or
     parent changed. A run after an edit takes about 60 ms on Darkest Hour.
   - **Other open documents** count with their text as it was when they
     were last linted (or asked for inlay hints or a rename), saved or not,
     even after the project is built again, and whether or not they're on
     disk. When one is closed, its file is parsed again (or, never saved,
     it's dropped), so changes that weren't saved don't outlive it.
   - **Only the lints enabled** for the file run
     (`project_lint::lint_selected`): C022 to C026 and S025 by default,
     the others when the configuration selects them.
   - **C022 checks calls** with the names of the classes in the game's
     compiled packages (`usagi_runtime::class_names`, from
     `Settings::game_dir`), as `usagi lint` does; and **S025 and C026
     check object references** against the same packages
     (`Packages::objects_named`): several objects matching one, or none.
   - **Packages that change** (`compiled.rs`). Every package file on the
     game's paths, and their folders, are watched by modification time
     alone: any change of it counts, as an edited package is often as long
     as it was.
     - Before each run, the packages are read again if one changed.
     - The project thread also checks every 1.5 seconds, for any editor and
       wherever the packages are, which a file watcher in the client
       wouldn't cover. When a change is found, and the next check finds
       nothing newer (the file isn't still being written), every open
       document is linted again. So a reference to an object just added to
       a package stops being an error a few seconds after it's saved.
     - If reading a package panics (it was replaced after its tables were
       read, or it's malformed), the packages are read again and the lints
       run again; if that fails too, they run without the packages.
   - **Publishing.** A document's problems are published twice: its own
     after the parse, then with the project lints' once they've run. Until
     they have, the last run's stay, moved with the edits, so they don't
     flicker.
   - **Not yet** (on the [wishlist](WISHLIST.md#language-server)):
     other open documents linted again when the source of a class they use
     changes, and the unsaved text of open documents the project lints
     don't run on (outside the configuration's `include`).
   - **Inlay hints (built, `textDocument/inlayHint`):** each argument's
     name before it at a call (`Hit(Damage: 3, bFatal: true)`), from the
     function's declaration, found through the index as S023 finds it
     (`project_lint::called_function`; `F(...)` or `Obj.F(...)`). Not before
     an argument that's a name the same as the argument's, or in a call of
     one argument. The symbol table records each call (`SymbolTable::calls`)
     with its arguments' spans, which are moved with the edits since the
     last tree; one that was edited has none. A document outside a game
     has hints for its own functions. More hints are on the
     [wishlist](WISHLIST.md#language-server).
6. **Completion of names in code (built)** (`members.rs`). After a dot,
   the members of what's before it; elsewhere, every name the code can use.
   - **Where.** The text rarely parses while a name is half typed, so what
     the name is of is found with the lexer (`members::context`), walking
     back from the cursor: the name being typed, and before a dot, the
     expression it's a member of, as a chain from a name, `Self`, a call or
     cast (`F()`, `Pawn(X)`) or a class literal (`class'Pawn'`), through
     members, calls, elements (`[...]`), `.default` and `.static`. `Super`,
     `Super(Class)` and `Global` before the dot are kept apart. Nothing is
     offered in a comment, a string, a name, an object's path or a number,
     or after anything else (`(A).`, an operator).
   - **Locals from the text.** The last tree lacks what was written since,
     so the arguments and locals of the function the cursor is in are read
     from the text too (`function F(Pawn P)`, `local Foo A, B;`), and a name
     found there has the type the text gives it.
   - **The scope** is that of the innermost function of the last tree whose
     declaration holds the cursor, moved back through the edits since
     (`Edits::backward_near`: text inserted since goes back to where it was
     inserted); outside one, the class's.
   - **Types.** On the lookups thread, the chain's type is worked out step
     by step (`typing::type_of`, `typing::member`, `typing::element`),
     loading each class it goes through and its parents, as hover does.
   - **What's listed** (`Project::members`, `Project::struct_members`): each
     name's nearest declaration in the class's chain, those the document's
     class can use (`is_accessible`), never operators.
     - an object: its variables and functions;
     - a struct: its fields, and those of the structs it extends;
     - a dynamic array: `Length`, `Insert` and `Remove`;
     - a class (`class<Pawn>`, `class'Pawn'`): `default` and `static`;
     - `default.`, `X.default.`: variables;
     - `static.`, `X.static.`: static functions;
     - `Super.`, `Super(Class).`: the parent's, or the class's, functions;
       `Global.`: the class's own;
     - a name alone: the function's locals and arguments (from the text and
       the tree; the tree's when both have it with the same type, since
       it knows `out` and a static array's size), the class's members (variables, consts, enum values and
       functions) and types, every class in the project's source (from the
       index, unparsed), and `Self`, `Super`, `Global`, `default`,
       `static`, `None`, `true` and `false`.
   - **Items.** Locals first, then members, nearest class first, then
     types, classes and words. A function is inserted with its parentheses
     (a snippet, with the cursor inside if it has arguments), unless
     they're already written after the name. Each shows its type after
     its label (`labelDetails.detail`, with a space before it, as the
     editor puts it right against the label): a variable's, with a static
     array's size (`int[4]`), what a function returns, a const's (`int` or
     `float`, from its value), an enum value's enum; and the class that
     declares it on the right (`labelDetails.description`). Its kind marks
     an `out` argument (a reference) and a delegate (an event).
   - **Size.** A name alone lists about 9,600 items on Darkest Hour, so the
     list is kept small: only items whose labels have what's typed in them,
     in order (the editor filters the rest itself, without asking again);
     the range they replace from the list's defaults
     (`itemDefaults.editRange`) when the editor takes it; and each item's
     declaration line and comments only when it's chosen
     (`completionItem/resolve`), kept on the lookups thread for the last
     list. That's about 1.3 MB with nothing typed, 40 to 330 KB after a
     letter or more, in 40 to 60 ms once the classes are read.
   - **Not yet:** members of classes that only compiled packages have
     (`Class`'s own, for `class<Pawn>`), the type of an expression in
     parentheses (`(A).`), and `Super.` in a state (the state it extends).
7. **A tolerant grammar**, if completion in broken code needs more than
   the lexer finds.
