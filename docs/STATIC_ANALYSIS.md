# Static analysis

usagi checks UnrealScript code for likely bugs, redundant code and
style problems. Every problem found by a lint carries the lint's **code** and
**name** (e.g. `S003 self-assignment`) on `ProgramError::lint`, alongside a
severity (`Error` or `Warning`).

The registry of lints is in [`src/lint.rs`](../crates/usagi-core/src/lint.rs). The checks are in
[`src/visitor.rs`](../crates/usagi-core/src/visitor.rs), and some of them use the per-file symbol
table in [`src/symbols.rs`](../crates/usagi-core/src/symbols.rs).

## Categories

A lint code is its category's letter followed by three digits.

| Prefix | Category | What it finds |
|---|---|---|
| `C` | correctness | Code that is wrong: it won't compile, or won't do what it says. |
| `S` | suspicious | Code that is very likely a mistake. |
| `P` | performance | Code that is needlessly slow. |
| `R` | redundancy | Code that does nothing and can be removed. |
| `N` | naming | Naming conventions. |
| `D` | documentation | How code is documented. |

## Choosing lints

Every lint is reported by default. `LintSelection` chooses which to keep, like
Ruff's `select` and `ignore`. A selector is `ALL`, a code or code prefix (`S`,
`S00`, `S003`), a lint name (`self-assignment`) or a category name
(`suspicious`), all case-insensitive. A lint is reported if a `select` selector
matches it and no `ignore` selector does.

```rust
let mut result = usagi_core::parse_program(source)?;
LintSelection::new(["C", "S"], ["S008"]).retain(&mut result.errors);
```

`usagi lint` accepts the same selectors, on the command line or in a
`usagi.toml` (see [CLI.md](CLI.md)):

```sh
usagi lint --select C,S --ignore S008 Foo.uc
usagi lint --format tsv --statistics <root> > lints.tsv
```

`--statistics` prints the number of problems and files for each lint.

### Lints that look at other classes

A lint that needs the classes of the whole project (see
[PROJECT_ANALYSIS.md](PROJECT_ANALYSIS.md)) is **opt-in**: only a selector
that names it, by its code or its name, selects it. `ALL`, a code prefix and a
category don't. They're marked "needs the project" in the list below. C022
to C026 are the exception: they're selected by default, since UCC fails on
what they report; and so is S025, since what it reports compiles to an object
nobody chose. A few
lints that need no project are opt-in too, being too noisy to run by default
(S022); they're marked "opt-in".

```sh
usagi lint --extend-select C017 <root>
```

They run once every class under the paths is indexed, including the files
that `include` and `exclude` skip, and `--no-project` turns them off. A
lint reports a name only when the class's whole chain of parents is in the
project: a class that extends one that isn't is never reported for what it
may inherit. In the library, [`usagi_core::project_lint`] runs them on a
[`Project`](usagi_core::Project); `parse_program` doesn't.

## Suppression comments

A comment that starts with `usagi:` suppresses lints in the code itself:

```unrealscript
A = A; // usagi: ignore[S003] the setter has side effects

// usagi: ignore[switch-case-fallthrough, R001]
case 1: X = 0;

// usagi: ignore-file[naming]
```

- `usagi: ignore[...]` suppresses the listed lints on one line: the
  comment's own line if code shares it, or the next line if the comment is
  alone on its line. A block comment (`/* usagi: ignore[...] */`) works the
  same way. A problem is on the line where it starts.
- `usagi: ignore-file[...]` suppresses them in the whole file, wherever the
  comment is.
- Between the brackets is a comma-separated list of lint selectors, as for
  `LintSelection` (`S003`, `S`, `self-assignment`, `suspicious`, `ALL`).
  Anything after the `]` is ignored, so it can give the reason.

The comment must start with `usagi:` (after the `//` or `/*` and any spaces),
so `// see usagi: ignore[S003]` is an ordinary comment. Stacked comments
don't combine: the line after `// usagi: ignore[S003]` is the next comment,
so list every lint in one comment instead.

Suppression happens in `parse_program_with`, before `LintSelection`, so a
suppressed problem is not in `ProgramResult::errors` and its fix is never
applied. Problems that aren't lints, and R016 and S017 themselves, can't be
suppressed (use `ignore` or `[[lint.per-path]]` for those).

A selector that suppresses nothing is reported as R016 `unused-suppression`,
with a fix that removes it (or the whole comment, when none of its selectors
suppress anything). A selector counts as used if it suppresses a problem of
any lint, even one that `LintSelection` leaves out. A malformed comment
(`usagi: ignore` without brackets, an unknown directive, a missing `]`, empty
brackets) or a selector that matches no lint is reported as S017
`invalid-suppression`, and suppresses nothing.

C016 `class-name-mismatch` is checked by `check_file_name`, after parsing,
which applies the suppressions too. Until it's called, a selector suppressing
only C016 is reported as unused. The lints that need the project are checked
by `project_lint::lint`, which applies them too; a selector that names one is
never reported as unused, because parsing can't tell. Such a lint is
suppressed only by a selector that names it, as it's selected: `ignore[ALL]`
and `ignore[correctness]` don't suppress it.

## Fixes

Some problems come with a suggested fix (`ProgramError::fix`): a list of text
edits. The **Fix** column below says whether a lint's problems have one:
**Yes** for every problem, **Sometimes** for some of them.

A fix is never offered if it would delete or move a comment, or leave one
describing code that's gone: a fix that deletes a statement or block isn't
offered if a comment is on any of its lines (`X=0 // off for now`), and
removing parentheses or trailing commas isn't offered if a comment is among
them. Comments are found by `usagi_core::source::comment_ranges`, which skips
string and name literals, so `"http://..."` isn't a comment. The exception is
R020's fix, which removes a whole function, comments in it included, and
leaves any comment above it.

Where there's no one fix but several to choose from, a problem has them as
`ProgramError::choices` instead: an editor offers each as a quick fix, for a
person to pick, and `usagi lint --fix` applies none of them. S025 has one
choice for each object an ambiguous reference may mean.

A fix is either *safe* (it never changes what the code does) or *unsafe*.
`usagi lint --fix` applies safe fixes, and `usagi lint --diff` shows what they
would change without writing anything (see [CLI.md](CLI.md)). Unsafe fixes are
applied only with `--unsafe-fixes` as well, and an editor may offer them.

## Lints

### Correctness

| Code | Name | Severity | Fix | Reports |
|---|---|---|---|---|
| C001 | `multiple-function-types` | Error |  | A function that declares more than one of `function`, `event`, `delegate`, and so on. |
| C002 | `exec-consecutive-float-arguments` | Error |  | An `exec` function with consecutive `float` arguments, which the console can't parse. |
| C003 | `defaultproperties-name-literal` | Error |  | A `defaultproperties` value that is a name literal. These don't work, so use a string. |
| C004 | `break-outside-loop` | Error |  | `break` outside a loop or `switch`. |
| C005 | `continue-outside-loop` | Error |  | `continue` outside a loop. |
| C006 | `division-by-zero` | Warning |  | Division or modulo (`/`, `%`, `/=`) by a literal zero. |
| C007 | `array-index-out-of-bounds` | Warning |  | A literal index outside a static array declared in the file, in code or in `defaultproperties`. |
| C008 | `latent-call-outside-state-code` | Warning |  | A latent function (`Sleep`, `FinishAnim`, `MoveTo`, ...) called from a function rather than from state code. |
| C009 | `conflicting-access-modifiers` | Warning |  | More than one of `private`, `protected` and `public`. |
| C010 | `byte-value-out-of-range` | Warning |  | A literal outside [0..255] assigned to a `byte`, in code or in `defaultproperties`. |
| C011 | `duplicate-declaration` | Error |  | A name declared more than once in the same scope. Operator overloads, and the same value in different enums, are allowed. |
| C012 | `assignment-to-constant` | Error |  | An assignment (including `+=` and `++`) to a const, an enum value or a function. Assigning a function to a delegate is allowed. |
| C014 | `undeclared-replicated-member` | Error |  | A member in the replication block that isn't declared in the class itself. UE2 only lets a class replicate its own members. |
| C015 | `return-form-mismatch` | Error |  | `return X;` in a function with no return type, or a bare `return;` in a function that has one. |
| C016 | `class-name-mismatch` | Error |  | A class whose name differs from its file's name (without `.uc`), ignoring case. UCC rejects it. Only checked when linting files, since it needs the file name. |
| C017 | `undeclared-default-property` | Warning |  | A property assigned in `defaultproperties` that the class doesn't declare, or any class it extends. Needs the project, and is opt-in. Only reported when every parent of the class is in the project. `Begin Object` blocks aren't checked, and neither are names that are declared but aren't variables (a `const`, an enum value). |
| C018 | `actor-reference-in-object` | Error |  | A variable of a class that isn't an `Actor` subclass whose type is an `Actor` (or a subclass), an array of them, or a struct with such a member (however deep, through arrays and other structs). The garbage collector doesn't clear such a reference when the actor is destroyed, and the game can crash on it. `class<Actor>` variables are fine, and so are locals and arguments. `Actor` is `Engine.Actor`, or any class named `Actor` when packages aren't known. A struct's members inherited from a struct it `extends` aren't looked at. Needs the project, and is opt-in. Only reported when every parent of the class is in the project. |
| C019 | `unassigned-object-local` | Error |  | A read of a local that may hold an object (a class or `class<...>` type, not an array) where nothing can have assigned it, so it is always `None`: `P.X` is an Accessed None, `P == None` is always true, and passing or returning `P` passes `None`. The function's flow is followed: an assignment on any path that reaches the read, around a loop too, counts, so `if (Best == None) Best = X;` in a loop is fine. A local is assigned by `L = ...`, by a `foreach` iterator it's given, and by a call it's given to as an `out` argument. A call whose function can't be found (a parent not in the project, a call through `Super` or a `static` call on a class, a delegate held in a variable) may assign anything it's given, so nothing after it is reported. A call to a name that is a class, struct or enum and not a function is a cast. Code after `return`, `break` or `continue` isn't looked at, and neither is a function with `goto` or a label. Needs the project, and is opt-in. |
| C020 | `unassigned-bool-condition` | Error |  | A `bool` local tested in a condition (`if (B)`, `!B`, `B && C`, a loop's condition) where nothing can have assigned it, so it is always `False`. Followed as for C019: an assignment on any path that reaches the test counts, and a call it's given to may assign it unless the project knows the argument isn't `out`. Other reads of the local aren't reported. Needs the project, and is opt-in. |
| C021 | `known-none-access` | Error |  | A local or argument used (`P.X`, `P.F()`, `P.default.X`) where it's known to be `None`: in the branch of `if (P == None)` or `else` of `if (P != None)`, on the right of `P != None \|\| P.X` or `P == None && P.X`, or after `P = None`. Known only if known on every path, around loops too; an assignment, or a call it's given to, forgets it. Each use is reported. Class variables aren't followed, as any call may change them. |
| C022 | `undeclared-name` | Error |  | A name read or assigned in code (`A = B;`) that nothing declares: not a local, argument, variable, `const` or enum value of the class or any class it extends, or of the class it's `within` (its own or a parent's) and its parents. UCC fails on it with `Bad or missing expression`. Needs the project, but is selected by default. Only reported when every parent of the class, and the `within` class, is in the project. Not reported: classes' names, enums and their values declared by any class (UCC finds them through the type expected, and enums in any package), a `const` any function of the class's chain declares, and the compiler's own words (`Self`, `Super`, `Default`, `ArrayCount`, `vect`, the built-in types, ...), and classes the game's compiled packages declare. Calls are checked only when the game's packages can be read, since one may be a cast to a class only they declare (`Viewport(Player)`); a delegate called is a declared name. |
| C023 | `missing-argument` | Error |  | A call of a function it can find that leaves out an argument the function requires, a parameter that isn't `optional`: UCC fails with `missing or bad parameter`. Each comma-separated slot is an argument, so `F(,B)` leaves out the first, and a trailing `F(A,)` the second. Needs the project, but is selected by default. Not reported: a function that can't be found (it may be inherited from a class outside the project, or the call a cast), and an operator. |
| C024 | `too-many-arguments` | Error |  | A call of a function it can find with more arguments than the function has parameters (empty ones count, `F(A,,)`): UCC fails with `Bad ',' or missing ')'`. Reported at the first extra argument. Needs the project, but is selected by default, and exempts what C023 does. |
| C025 | `type-mismatch` | Error |  | A value whose type doesn't fit where it's used, and can't be converted without a cast (see S024 for the conversions that lose part of the value). UCC fails with `Type mismatch`. Types are worked out as UCC does them (see [Types](#types)), and only what's known for sure is checked. A value fits if it's of the same type, of a subclass (or `None`) for an object or a `class<...>`, of a struct that extends the one wanted, or converts without a cast: byte, int and float to each other, and nothing else; an enum takes only its own values. It checks: **assignments** (`=`); **`return`s**, against what the function returns; **arguments**, against the parameter's type: a `coerce` parameter takes any type that converts at all, with or without a cast (so `$`, `@` and `Log` take numbers, objects, names, vectors and so on), an `out` parameter takes only a variable (not a literal, a const or an expression) of exactly its type (a struct may extend it), an iterator's second argument is of the class its first argument names if that's a class literal (`foreach AllActors(class'Pawn', P)`), and it exempts what C023 does (calls that may be casts, and operators); **operators**, anywhere an expression is, a condition or a bare statement included: reported when no overload of the operator takes its operands' types (`Location + (Offset >> "")`: no `>>` takes a `Vector` and a `string`), and for a compound assignment (`+=`, `-=`, `*=`, `/=`, `$=`, `@=`) when none takes the target and the value; **conditions**, which are `bool`: of `if`, `else if`, `while`, `for`, `until`, `assert` and a `replication` statement; **array indexes**, which are `int`; the parts of **`new (Outer, Name, Flags) Class`**, an `Object`, a `string`, an `int` and a `class<Object>`; the arguments of **`Insert` and `Remove`** on a dynamic array (not on an object that declares a function of that name), which are `int`; and **`case` labels**, which are of the `switch` subject's type (an enum takes only its own values); and the argument of **`ArrayCount`**, which is a static array. UCC wants each of them of that type (`CompileExpr`'s required type, `Editor/Src/UnScrCom.cpp`). Whole arrays fit only arrays (see [Types](#types)). Not checked yet: `goto`'s name in state code. An operator whose name no class in the chain declares isn't checked, as a project without the game's `Object` has no table to check against. Needs the project, but is selected by default. |
| C026 | `unresolved-object-reference` | Error |  | An object reference, in code or in `defaultproperties` (`Texture'MyPkg.Walls.Bricc'`), that no object in the game's compiled packages matches (by S025's rules: an object of that name and class, or a subclass, anywhere inside the path's package or group), or whose package can't be found. In code, UCC fails with `Can't find Texture 'MyPkg.Walls.Bricc'` (`StaticFindObject`, `Editor/Src/UnScrCom.cpp`); in `defaultproperties`, it logs an unresolved reference and leaves the property `None` (`UObjectProperty::ImportText`, `Core/Src/UnProp.cpp`). Only checked when the game's packages can be read. Not checked: a path with no package (`Texture'Brick'`), which any object of that name may match, and a reference to the class's own package or to any other package the project has source for, as its objects are being made and its compiled copy may be missing or out of date. Needs the project, but is selected by default. |

### Suspicious

| Code | Name | Severity | Fix | Reports |
|---|---|---|---|---|
| S001 | `empty-body` | Warning |  | An `if`, `else`, loop or `foreach` whose body is a lone `;`. Not reported for a `for` loop with a post clause, or a `while` loop whose condition has side effects, because there the header does the work. |
| S002 | `useless-expression` | Warning |  | An expression statement that has no effect, e.g. `A == B;`. |
| S003 | `self-assignment` | Warning |  | A variable assigned to itself. `for (i = i; ...)` is allowed. |
| S004 | `identical-operands` | Warning |  | Both operands of a comparison, logical or arithmetic operator are the same. `X != X`, the NaN check, is allowed. |
| S005 | `constant-condition` | Warning |  | An `if` or `while` condition that is a literal. `while (true)` is allowed. |
| S006 | `unreachable-code` | Warning |  | A statement after `return`, `break`, `continue`, `goto` or `stop`. A `break` straight after a `return` is allowed. |
| S007 | `duplicate-switch-case` | Warning |  | The same `case` value more than once in a `switch`. |
| S008 | `switch-case-fallthrough` | Warning |  | A non-empty `case` that falls through to the next one. |
| S009 | `negated-comparison-operand` | Warning |  | `!A == B`, which means `(!A) == B`. |
| S010 | `duplicate-default-property` | Warning |  | The same property assigned more than once in a `defaultproperties` block. Only the last value is used. |
| S011 | `rotator-component-out-of-range` | Warning |  | A rotator literal component outside the 16-bit range. |
| S012 | `rotator-component-not-integer` | Warning |  | A rotator literal component that isn't an integer. |
| S013 | `default-property-type-mismatch` | Warning |  | A `defaultproperties` value whose literal type doesn't match the variable's type. |
| S014 | `duplicate-replicated-member` | Warning |  | A member listed more than once in the replication block. |
| S015 | `shadowed-variable` | Warning |  | A local or argument with the same name as a variable or const of the class (or state). In a `static` function only consts count, since instance variables aren't accessible there. Arguments of a function without a body, such as a delegate or native function, aren't checked. |
| S016 | `missing-return` | Warning |  | A function with a return type where some path reaches the end without `return`; UCC returns zero or `None` there. Understands `if`/`else`, `switch` with `default` (including fallthrough into a case that returns) and `while (true)`/`for (;;)` loops without `break`. |
| S017 | `invalid-suppression` | Warning |  | A `usagi:` comment that is malformed, such as `usagi: ignore` without brackets, or a selector in one that matches no lint (see [Suppression comments](#suppression-comments)). |
| S018 | `non-exhaustive-switch` | Warning |  | A `switch` on an enum with no `default` that has no `case` for some of the enum's values. The enum can be declared in the class or in any class it extends, and the subject can be a local, an argument, a variable (also a parent's, another object's, a struct's or an array element), what a function returns, or a cast to the enum. A bare `case` label is a value if the enum has one of that name, wherever the enum is declared: a class that only `dependson`s the enum's class sees it too, as in UCC. A `switch` whose subject's type isn't known, or with a `case` that isn't known to be a value of the enum (a literal, another enum's value, an expression), isn't reported. A `switch` with a `default` isn't reported, even if its cases leave out values. Needs the project, and is opt-in. |
| S019 | `could-be-static` | Warning |  | A function that uses nothing of the object it's called on, so could be `static`: it names no variable or non-static function, and no `Self`, `Super` or `global`, whether declared in the class or inherited (`Default.X`, `Static.F()`, consts and static functions are fine). Only a class's own plain functions are reported: not `static`, `native`, `exec`, `latent`, `iterator` or `singular` functions, events, delegates, operators, state functions, functions with no body, functions that override or are overridden (changing them would change the signature), replicated functions, or functions used as a value (assigned to a delegate, in code or in `defaultproperties`). A function that calls a non-static function isn't reported, even one that could itself be `static`. A name that can't be looked up, because a parent isn't in the project, stops the function being reported. Needs the project, and is opt-in. |
| S020 | `unassigned-out-argument` | Warning |  | An `out` argument that the function never uses at all, so the caller's variable is left as it was. Only a class's own plain functions are reported: not events, delegates, state functions, functions that override or are overridden, functions assigned to a delegate (in code, or in the `defaultproperties` of the class or a class that extends it), or hooks whose body does nothing or only returns a literal. An `out` argument that is only read isn't reported: `out` passes a struct without copying it. Needs the project, and is opt-in. |
| S021 | `loop-runs-once` | Warning |  | A `for`, `while` or `do` loop whose body can never go round again, because every path through it returns or breaks: often a `return` that belongs after the loop. `foreach` isn't reported, as taking the first actor it finds is an idiom. |
| S022 | `unchecked-spawn` | Warning |  | A variable assigned the result of `Spawn` or `DynamicLoadObject` (or a cast of one), then used (`A.X`, `A.F()`) on a path with no `None` check: they return `None` when they fail. An assignment, or a call it's given to, forgets it; a class variable is also forgotten at any call. Reported once per result. Opt-in, as most spawned actors don't collide and practically never fail, but needs no project. |
| S023 | `default-as-out-argument` | Warning |  | A `default.X` (or `Obj.default.X`, or an element or member of it, such as `default.Slots[1]` or `default.Obj.X`) passed as an argument that the called function declares `out`: if the function assigns it, that changes the class's default rather than an object's value, which is rarely meant. A function that can't be found, or an argument that isn't `out`, isn't reported. Needs the project, and is opt-in. |
| S024 | `implicit-narrowing` | Warning |  | A value converted without a cast to a type that may not hold it, as UCC does silently: `int` to `byte`, and `float` to `int` or `byte` (`TRUNCATE` in `GetConversion`). An explicit cast (`byte(I)`) states that it's meant, and isn't reported, nor is a constant that fits (UCC types every integer literal as `int`, so `B = 5` is a conversion: a whole number in the type's range isn't reported). Checks assignments, `return`s and arguments, by C025's rules. Arithmetic counts: `B = B + 1` adds two `int`s, as there's no `byte + int`. A compound assignment narrows its right-hand side to the overload UCC picks: `B += I` is `byte += byte`, so `I` is narrowed, but `B += 1` isn't reported, nor is `B++`. Needs the project, and is opt-in. |
| S025 | `ambiguous-object-reference` | Warning |  | An object reference, in code or in `defaultproperties` (`SoundGroup'Vehicle_Weapons.75mm_L_fire01'`), that more than one object in the game's compiled packages matches. UCC looks an object up by its name among the objects it has loaded (`StaticFindObject` with `ANY_PACKAGE`, `Core/Src/UnObj.cpp`): any object of that name and class (or a subclass) anywhere inside the path's package or group matches, at the path itself or in a group inside it at any depth (`Vehicle_Weapons.PanzerIV_F2.75mm_L_fire01` and `Vehicle_Weapons.StugIIIG.75mm_L_fire01`). Of several, it takes the one it loaded last, so which one depends on what the build loaded before, and can change with an unrelated edit. Write the full path of the one meant: in an editor, there's a quick fix for each object whose full path would find it alone (not the one at the path as written, which the others still match). Only checked when the game's packages can be read; a reference to the class's own package isn't checked, as its objects are being made. `usagi build --compiler=usagi` warns about the same references, and fails on them with `--strict` (or `strict = true`). Needs the project, but is selected by default. |
| S026 | `misread-exponent` | Warning | Sometimes | A number in code whose exponent UCC doesn't read (`GetToken`, `Editor/Src/UnScrCom.cpp`; see [PERMISSIVE_PARSING.md](PERMISSIVE_PARSING.md#lexical)): with a sign, the exponent is a number of its own after an operator (`1.401298E-45f` is `1.401298 - 45`, which is -43.598702, and `X * 1.5E+3` is `(X * 1.5) + 3`), and on a number without a `.` it's ignored (`1E5` is the int 1). usagi's compiler compiles it as UCC does. The fix, which is unsafe since it changes the value, writes the number meant so that UCC reads it: a positive exponent without its sign, after a `.` (`3.40282347E+38f` is written `3.40282347E38f`, and `1E5` is written `1.0E5`), and a number with a negative exponent in full, with no exponent (`1.401298E-45f` is written `0.000000000000000000000000000000000000000000001401298`). There's none if that's longer than UCC reads a number (63 characters) or isn't a number (`1E+999`). `usagi build --compiler=usagi` warns about the same numbers, and fails on them with `--strict` (or `strict = true`). Not reported in `defaultproperties`, which read exponents. |

### Performance

| Code | Name | Severity | Fix | Reports |
|---|---|---|---|---|
| P001 | `actor-iterator-in-per-frame-function` | Warning |  | `foreach AllActors`, `DynamicActors` or `AllObjects` in a function that runs every frame (`Tick`, `PlayerTick`, `PostRender`, `DrawHUD`, `RenderOverlays`). |
| P002 | `could-be-const` | Warning | Sometimes | A `var` that only its own class's `defaultproperties` sets, and that nothing changes, so every object of the class and its subclasses holds the same value: a `const` would hold it without taking space in each object. So is a `var` that code reads but nothing sets, which is always its type's zero (`0`, `false`, `""`, `'None'`, `vect(0.0, 0.0, 0.0)`); one that nothing reads or sets is R021's. The message gives the const to write, and for a `bool`, that code testing it always goes the same way. The const's name is the variable's in SCREAMING_SNAKE_CASE, as N001 wants, without a `bool`'s `b` (`bUseFlash` is `USE_FLASH`). The fix, which is unsafe as the change can break what the project can't see (see below), makes the variable that const: its declaration becomes `const NAME = value;`, written as the formatter writes it (`true`, `vect(1.0, 2.0, 3.0)`) so that a formatted file stays formatted, with the value `defaultproperties` gives it, or the zero (a declaration of several names loses this one, and the const goes on the next line, indented as it is), the `defaultproperties` lines that set it are removed, and the code that reads it reads `NAME`. A fix takes the lines from the declaration to `defaultproperties`, so `--fix` makes one const of a file each run. There's none when that can't be done in the class's file alone, or without losing a comment: code of another class uses the variable (or a use of that name that may be of it), a `defaultproperties` line that sets it has a comment, or a declaration of several names has a comment in it; nor when the new name would be taken for something else, as a rename would refuse it (see [RENAME.md](RENAME.md)). A const holds a single literal, which UCC reads again where it's used (`CompileConst`, `Editor/Src/UnScrCom.cpp`), so only a `bool`, `byte`, `int`, `float`, `string`, `name`, `vector` or `rotator` is reported: not a `range` (UCC reads `rng(...)`, but usagi's parser and compiler don't), not an enum (UCC reads an enum's value only where it knows the enum, which a const's declaration doesn't), an object or a class (a literal in code finds only an object already loaded, where `defaultproperties` loads its package), a struct of another kind, or an array. The const has its literal's type, not the variable's: a `float` is written with a `.` (`5.0`, since `5` is an `int` and `F / 2` would divide whole numbers), and a `byte` becomes an `int`. Changed means assigned, stepped (`X++`, anywhere) or changed through a part (`X.Y = ...`, `X[0] = ...`), in code of any class (`Other.X = ...`, `Default.X = ...`), or given to a call as an argument that is `out`, or to a call whose function can't be found (a cast isn't a call). Not reported: a variable whose default is read (`Default.X`, `Class'Foo'.default.X`), as a const has none and UCC fails on it; one a subclass's `defaultproperties` (or a `Begin Object` block's, matched by name) sets; `var()` ones, which a level may set; native, `config`, `globalconfig`, `localized`, `input`, `automated`, `deprecated` and `travel` ones, which the engine sets; replicated ones; and those of a `native` class. Uses are looked up as R021's are, and where what a use is of isn't known, any variable of that name is kept. Strings aren't looked at, so a variable that `SetPropertyText`, `GetPropertyText` or a console `set` reach by name is reported. The project is only the files linted: a package that uses the variable but isn't in the project (another mod's subclass, or one built against the class) fails to load once the variable is gone, so select it only for a package nothing outside the project builds on. Only variables of a class whose every parent is in the project are reported. Needs the project, and is opt-in. |

### Redundancy

| Code | Name | Severity | Fix | Reports |
|---|---|---|---|---|
| R001 | `empty-statement` | Warning | Sometimes | A lone `;`. |
| R002 | `redundant-parentheses` | Warning | Sometimes | Parentheses that don't change the meaning of an expression. Parentheses around a unary expression that is the operand of `.`, `[]`, a call or another unary operator are needed, e.g. `(-A).B` and `-(-A)`, so they aren't reported. Parentheses around a binary expression in `&&`, `^^` or `\|\|` are reported where they change nothing and don't help the reader: around a comparison (`A \|\| (B != None)`), or around the same operator, grouped as it would be anyway (`(A && B) && C`, `A \|\| (B \|\| C)`). Whether they change the grouping is decided by the operators' precedences, as the file was parsed. `(A && B) \|\| C` isn't reported. Parentheses on the left of any other operator aren't reported, even around a single value: UCC compiles the first operand of an expression with the type the expression must have, and parentheses pass that type inside, so in `I = (F / G) / 2`, with `I` an `int`, the quotient is made an `int` before `/ 2`, which is then an `int` division (`Editor/Src/UnScrCom.cpp`, `CompileExpr`); without them, it's a `float` division. The fix isn't offered when a comment is inside the parentheses. |
| R003 | `duplicate-modifier` | Warning | Yes | The same modifier more than once on a class, variable or function. |
| R004 | `redundant-default-value` | Warning | Sometimes | A `defaultproperties` value equal to the type's zero value. |
| R005 | `empty-defaultproperties` | Warning | Sometimes | An empty `defaultproperties` block. |
| R006 | `empty-replication-block` | Warning | Sometimes | An empty `replication` block. |
| R007 | `duplicate-replication-condition` | Warning |  | Two replication statements with the same reliability and condition. |
| R008 | `trailing-empty-arguments` | Warning | Sometimes | Empty arguments at the end of a call, e.g. `Foo(A,,)`. |
| R009 | `unused-local` | Warning |  | A local variable that is never used. |
| R010 | `local-set-but-never-used` | Warning |  | A local variable that is only ever assigned, incremented or compound-assigned. Passing it to a function, `X.Y = ...` and `X[i] = ...` count as uses. |
| R011 | `unused-private-member` | Warning |  | A `private` variable or function that nothing in the file uses. Replication and `defaultproperties` count as uses, including a function assigned to a delegate there (in a `Begin Object` block too). Not reported for native classes or members, events, delegates or `exec` functions. |
| R012 | `redundant-self` | Warning | Yes | A `Self.` qualifier that doesn't change what a name refers to: no argument, local or const of the enclosing function hides the member. |
| R013 | `redundant-return` | Warning | Sometimes | A bare `return;` as the last statement of a function. A body that is only `return;` is left to R017. |
| R014 | `redundant-case-before-default` | Warning | Sometimes | An empty `case` label directly before `default:`, which runs the same code without it. Labels whose value has side effects, such as a function call, are allowed. |
| R015 | `redundant-var-category` | Warning | Yes | A `var(Category)` whose category is the class's name, e.g. `var(Foo)` in class `Foo`. `var()` already uses the class's name. |
| R016 | `unused-suppression` | Warning | Yes | A lint selector in a `usagi: ignore[...]` or `usagi: ignore-file[...]` comment that suppresses nothing (see [Suppression comments](#suppression-comments)). The fix removes the selector, or the comment if none of its selectors suppress anything. |
| R017 | `redundant-default-return` | Warning | Sometimes | A function whose body is only `return` of its return type's default value (`0`, `False`, `""`, `''`, `None`, `vect(0,0,0)`, `rot(0,0,0)`), which is what it returns without a body, or a function with no return type whose body is only `return;`. A function without a body still overrides its parent's version, so `function F() { return; }` and `function F();` both stub it out. The fix replaces the body with `;`, unless a comment is in it. |
| R018 | `empty-function-body` | Warning | Sometimes | A function whose body is empty, `{}` (or holds only stray `;`). A function without a body is the same: it still overrides its parent's version and returns the default value, so `function F() {}` is written `function F();`. The fix replaces the body with `;`, unless a comment is in it. A body with only `local` declarations isn't reported. |
| R019 | `redundant-default-property` | Warning | Sometimes | A `defaultproperties` line that doesn't change the class's defaults: the property comes out the same without it, because the value is what the class inherits, another line sets it again, or (for an element of a dynamic array) a line for a later element adds it. The class's defaults are worked out as UCC works them out, through every parent (see [DEFAULTS.md](DEFAULTS.md)), and lines are imported as UCC imports them, so `X=1.5` for an `int` is `1`, and a struct's line changes only the members it names. A line whose value isn't known isn't reported: a parent not in the project, or an object named without its package (`Texture=S_Actor`), which the engine finds among the objects it has loaded. `config` properties aren't reported: their inherited default is the value in UCC's `.ini`, which the source doesn't say. The fix removes the line when it's a line of its own with no comment on it; lines are removed only if the property still comes out the same without every line removed, so that two lines that are each redundant because of the other aren't both removed. Needs the project, and is opt-in. A parent's default that UCC sets natively (`Texture.Specular`) can't be seen in its source, so a line that sets it back isn't known to matter. |
| R020 | `unused-function` | Warning | Sometimes | A function that nothing in the project calls or refers to. A use is looked up as the compiler would: a name in the class and the classes it extends (a function in state code, in the state first), and a member in the class of the type of what it's on (`Other.F()`, `Pawn(X).F()`, `Class'Foo'.static.F()`, `SomeClass.static.F()`, `Super.F()`, `Super(Foo).F()`), so `G.Fire()` on a `Gun` doesn't keep a `Bow`'s `Fire`. Where the type isn't known (an expression with no type, a struct, a class whose chain isn't in the project), any function of that name is kept. A function assigned to a delegate counts, in code or in `defaultproperties` (`OnClick=InternalOnClick`, or `Page.InternalOnClick`; `Button.InternalOnClick`, a subobject's, keeps any function of that name). A function, the functions that override it and those they override are a family: a call of one may run any other, so a family is used, or not, as a whole, and only its head is reported. A state's function overrides the one its state would have without it: in the state it `extends`, in the state of the same name in the class's parent, or the class's. A state's function that overrides nothing is reported as such ("it's declared in state `S`, but `C` has no function of that name for it to override"): it's often meant to override a function the class doesn't have, misnamed or another class's, such as a weapon's function declared in a pawn's state. Uses within the family's own functions, such as a function's calls to itself or an override's `Super.F()`, don't count, and neither does being named in the replication block or a state's `ignores`. Only plain functions of a class whose every parent is in the project are reported: not events, delegates or operators; not `exec`, `native`, `latent` or `iterator` functions, nor any function of a `native` class, which native code or the console may call by name; not `private` functions (R011 reports those); and not a function that overrides another, since the engine may call it by the name it overrides. The project is only the files linted: a function that only code outside them calls, such as a mod's, is reported, and so is one that only an animation calls, by the `NotifyName` of an `AnimNotify_Script` saved in a package; suppress those with `// usagi: ignore[R020]`. The fix is unsafe, for those reasons: it removes the declaration, from its first modifier to its closing brace or `;` and a `//` comment after it, with the blank lines above it (a comment above it stays); if other code is on its first or last line, it removes only the declaration. It isn't offered where the code wouldn't compile without the function: when another function of its family may call it with `Super`, or a replication block or a state's `ignores` (in any class) names it. Removing functions may leave others unused that weren't: lint again to find them. Needs the project, and is opt-in. |
| R021 | `unused-variable` | Warning |  | A `var` of a class that nothing in the project reads, assigns or gives a default to. Uses are looked up as R020's are: a name in the class and the classes it extends, and a member in the class of the type of what it's on (`Other.V`, `Pawn(X).V`, `Class'Foo'.default.V`), and where the type isn't known, any variable of that name is kept. Being named in the replication block isn't a use. Strings are not looked at, so a variable that only `GetPropertyText`, `SetPropertyText` or `ConsoleCommand` reach by name is reported; suppress it with `// usagi: ignore[R021]`. Only variables of a class whose every parent is in the project are reported: not those of a `native` class, nor `native`, `config`, `globalconfig`, `localized`, `input`, `automated` or `deprecated` ones (which native code, `.ini` and `.int` files, input, the engine's components or old packages may use), nor `private` ones (R011 reports those). `var()` variables are reported: a level may set them, but if no code reads them they do nothing. A variable that is set but not read is R022's. Needs the project, and is opt-in. |
| R022 | `variable-set-but-never-read` | Warning |  | A `var` that the project only ever sets and never reads: it's assigned (`X = ...`, `X++;`) in code, or given a value in `defaultproperties` (a subclass's, or a `Begin Object` block's, included; a block's is matched by name, as its class isn't followed), but no code reads it. Setting a variable isn't using it. Passing it to a function, `X.Y = ...` and `X[i] = ...` count as reads. It is exempt and reported as R021 is. Needs the project, and is opt-in. |
| R023 | `unused-const` | Warning | Sometimes | A `const` that nothing in the project uses. Unlike a variable's, a const's name is looked up through the classes a class extends (the compiler's `FindField`), so a const is used by its own class's code (or its state's or function's, where it's declared there), by the code of the classes that extend it, and as a member of an object or class of one of them (`Other.MAX_ITEMS`); uses are looked up as R021's are, and where the type of what it's a member of isn't known, any const of that name is kept. A use in a static array's size (`var int Slots[MAX_SLOTS];`) counts. Consts of a `native` class aren't reported: they're exported to C++ as `UCONST_` macros. A class whose parent isn't in the project is checked too, since only its own code and its subclasses' can use its consts. The project is only the files linted: a const that only a class outside them uses, such as another mod's subclass, is reported. The fix is safe: it removes the declaration's line, and isn't offered if anything else, or a comment, is on it. Needs the project, and is opt-in. |

### Naming

| Code | Name | Severity | Fix | Reports |
|---|---|---|---|---|
| N001 | `const-name-case` | Warning |  | A `const` name that isn't SCREAMING_SNAKE_CASE. |
| N002 | `function-name-case` | Warning |  | A function name that doesn't begin with a capital letter. Operators are exempt. |
| N003 | `enum-name-prefix` | Warning |  | An enum name that doesn't begin with `E`. |
| N004 | `bool-name-prefix` | Warning |  | A `bool` variable name that doesn't begin with `b`. |
| N005 | `object-literal-type-case` | Warning |  | An object literal type that doesn't begin with a capital letter, e.g. `texture'Foo'`. |
| N006 | `identifier-case-mismatch` | Warning | Sometimes | A name written with different capitalization than its declaration in the same file, including a function assigned to a delegate in `defaultproperties`. |
| N007 | `class-name-ends-in-digit` | Warning |  | A class name that ends in a digit. UCC warns about it too, but `usagi build` hides that warning, since renaming a class can break everything that refers to it and fixing it may not be practical. The engine strips trailing digits when naming instances, so `Tank_M4A3E8` makes `Tank_M4A3E0`, `Tank_M4A3E1`, …, which is confusing in logs but harmless.

### Documentation

| Code | Name | Severity | Fix | Reports |
|---|---|---|---|---|
| D001 | `continued-trailing-comment` | Warning |  | An end-of-line `//` comment continued by `//` comments on the lines below it, lined up in the same column (a tab reaches the next multiple of 4 columns), e.g. `var int A; // The quick brown fox` followed by `           // jumps over the lazy dog.` Document a declaration with comments above it instead. One problem covers the comment and its continuations. `usagi format` keeps the continuations lined up under the comment (see [FORMATTING.md](FORMATTING.md#comments)). |

### Formatting

There are no formatting lints: `usagi format` formats code (see
[FORMATTING.md](FORMATTING.md)). The formatting lints that came before it,
F001 `boolean-literal-case`, F002 `object-literal-keyword-case` and F003
`unsorted-modifiers`, were removed, and their codes aren't reused.

## Types

C025 and S024 work out the types of values as UCC does
(`crates/usagi-core/src/type_check.rs`, after `FPropertyBase::MatchesType` in
`Editor/Src/UnScrCom.h` and `GetConversion`, `ConversionCost` and
`CompileExpr` in `Editor/Src/UnScrCom.cpp`). The table of conversions
(`GConversions`) is `usagi_runtime::conversion`, which the compiler uses too.

Where UCC does something a plain reading of the language wouldn't predict (an
`out` array that takes a subclass's, `array<int> X[2]` being a static array),
it's in [UCC_TYPE_QUIRKS.md](UCC_TYPE_QUIRKS.md), and the code follows it.

- **Literals.** A whole number is an `int` (even one that fits a byte), a
  number with a point a `float`, `vect(...)` a `Vector`, `rot(...)` a
  `Rotator`, `class'C'` a `class<C>` and `None` fits any object or class. An
  object literal (`Material'Pkg.Name'`) isn't checked: its type is the class
  of the object UCC loads, which may be a subclass of the one written.
- **Names, members, elements and calls** have their declared types, looked up
  through the project. A `const` has its value's type. `default.X` and
  `Obj.default.X` have `X`'s. A bare `class` type is `class<Object>`. As UCC
  compiles a member in its object's class, `Class` is a `class<C>` of the class
  `C` of the object it's read through (`Class` and `self.Class`: the class
  compiled; `P.Class`: `P`'s class; `default.Class`: the class itself), and
  `Outer` is of the class that `C` is `within`. A call of `Spawn` is of the class its first
  argument holds (`CreateDataObject` and `LoadDataObject`, their second).
- **Operators** are the overload UCC picks: of those with the right number of
  operands, declared in the class or a class it extends, the one whose worst
  conversion costs least. `==` and `!=` compare two structs of the same type
  without one.
- **Arrays** fit only an array of the same kind (dynamic or static) whose
  elements fit as they would anywhere (a subclass's elements do, but an `int`
  array isn't a `float` array): UCC can't convert an array (`Array mismatch`),
  and neither does an array fit a non-array place or the reverse. `array<int>
  X[2]` is a static array of `int`, as UCC reads it, and two static arrays are
  taken to be of the same size. A dynamic array's elements keep only some of
  the parameter's flags, not `out`: an `out array<Object>` takes an
  `array<Pawn>`, and isn't held to being a variable. `X.Length` is an `int`,
  and `ArrayCount(X)` is an `int` that wants a static array (it fails on a
  dynamic one).
- **Not checked:** anything whose type isn't known for sure. That covers names
  that can't be found, classes outside the project, operators in a class
  whose chain of parents isn't all in the project, an operator with two
  overloads that are as good, delegates, and other classes the engine
  declares in C++ alone.

### Finding what C025 misses

A blind spot in C025 is code UCC rejects that C025 passes, and the
differential test finds them without anyone thinking of them first:
`crates/usagi-compiler/tests/mutation.rs` (ignored; it needs a compiled mod, as
`oracle.rs` does: `USAGI_ORACLE_MOD` and `USAGI_ORACLE_SOURCE`). It takes the
functions of a package's source that compile, replaces one expression at a time
with a literal of each type (`""`, `1`, `1.5`, `true`, `'Zz'`, `None`,
`vect(...)`), and asks both the compiler (`compile_function`, a port of UCC's
`CompileExpr`) and C025 about each mutant. It reports

- **false positives**, where the compiler accepts and C025 reports (the test
  fails if there is one), and
- **blind spots**, where the compiler rejects and C025 is silent, grouped by
  UCC's message with examples.

`USAGI_MUTATE_PACKAGES` picks the packages, `USAGI_MUTATE_STRIDE` takes every
nth site and `USAGI_MUTATE_EXAMPLES` sets how many examples of each kind to
show. Sites in state code and `replication` blocks aren't mutated yet.

Most blind spots it reports now are artifacts of the mutation (an enum value
beside a literal, a statement with no effect, a cast that became needless),
or in types no source declares (`StaticMesh`, declared in C++ alone), whose
values have no type here.

## Problems that aren't lints

Problems that permissive parsing recovers from have no lint code
(`ProgramError::lint` is `None`) and can't be deselected. Examples are
discarded `defaultproperties` lines and malformed float literals like `0.0.5`.
In strict mode they are returned as `ParsingError::Strict` instead.
