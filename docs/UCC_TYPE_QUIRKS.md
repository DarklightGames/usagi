# UCC's type rules that surprise

What UCC does with types that a reading of the language wouldn't predict, as
found by checking the type-checking lints (C025, S024) against code that
compiles. Each entry says where the engine does it (paths are within
`UT2k4_v3369/Editor/`), where usagi follows it, and how it was found. Code
that UCC accepts must never be reported, so each is a place where an obvious
rule would be a false positive.

The differential test that finds more of them is described in
[STATIC_ANALYSIS.md](STATIC_ANALYSIS.md#finding-what-c025-misses). Add an
entry when it, or the corpus, turns one up.

## Arrays

- **`array<int> X[2]` is a static array of `int`.** `GetVarType` reads
  `array<...>` and sets the element's `ArrayDim` to 0, then the declaration's
  size sets it to 2 (`Src/UnScrCom.cpp`, around `Illegal array size`): the
  dynamic array is forgotten. `X[i]` is an `int`, and `X` fits a static
  `int` array, not a dynamic one. Red Orchestra's `var array<int>
  TrackHealth[2]` is one. usagi: `typing::typed` and
  `type_check::parameters`. Found by the corpus (a false `no '-=' takes a
  array<int> and a int`).
- **A dynamic array's elements don't keep `out`.** The element property
  gets only the flags in `CPF_PropagateToArrayInner`, and `out` isn't one
  (`Env::ty_of` in `usagi-compiler` follows it). So `MatchesType`
  doesn't see an l-value: an `out array<Object>` takes an `array<Pawn>`
  (generalizing, where `out int` needs exactly an `int`), and isn't held to
  being a variable. A *static* array parameter keeps `out`. usagi:
  `type_check::parameters` clears `out` for a dynamic array. Found by the
  corpus (`USort.Sort(out array<Object>, ...)` called with arrays of
  subclasses).
- **`ArrayCount(X)` fails on a dynamic array.** It wants `ArrayDim > 1`, which
  only a static array has (`GetToken`, `ArrayCount argument is not an
  array`). usagi: `Target::StaticArray`.
- **Arrays aren't converted, ever.** After `MatchesType` fails, any array on
  either side is `Array mismatch`, before any conversion is tried
  (`CompileExpr`), even for a `coerce` parameter. usagi: `type_check::fit`
  and `cost`.
- **`X.Length` is an `int` and an l-value** (it gets `CPF_OutParm`), so
  `X.Length = 3` and `X.Length++` work. usagi: `type_check::value_of`.

## Assignment and parameters

- **A `coerce` parameter takes any conversion when assigned to**, not only
  when passed to: `S = 1` compiles in `function F(coerce string S)`
  (`GetConversion`/`ConversionCost`, `Dest.PropertyFlags & CPF_CoerceParm`).
  usagi: assignments to a `coerce` parameter aren't checked. Found by the
  mutation test (`Engine/PlayerController.uc`'s `ClientMessage`).
- **`switch (None)` compiles with object labels** (`case SomeButton:`), so
  the labels aren't held to the subject's type when it's `None`. Only that
  case was seen. usagi: a `None` subject isn't checked. Found by the
  mutation test.

- **Parentheses pass the type an expression must have inside.** The first
  operand of an expression is compiled with the expression's required type,
  and `(` compiles what's inside with that type too (`Src/UnScrCom.cpp`,
  `CompileExpr`, `Parenthesis. Recursion will handle all error checking`),
  where an operator's right operand gets none. So with `I` an `int`,
  `I = (F / G) / 2` makes the quotient an `int` before `/ 2`, which is an
  `int` division, while `I = F / G / 2` is a `float` division made an `int`
  at the end. Parentheses on the left of an operator can matter, even
  around a single value. usagi: R002 doesn't report them there, except in
  `&&`, `^^` and `||`, whose operands are all `bool`. Found by comparing
  Darkest Hour's bytecode before and after R002's fixes
  (`DHConstructionProxy.uc`).

## Names

- **A class hides a struct or enum of the same name** (`FindObject` before
  `FindField` in `GetVarType`): `var Font Font` is a `Font` object.
  usagi: `type_check::resolve_ref`.
- **`class` alone is `class<Object>`.** `Class` is declared in C++ alone, so
  no source has it. usagi: `type_check::resolve_ref`.
- **An enum value is found through the type expected** where it's written,
  so `Level.NetMode == NM_DedicatedServer` compiles and `1 ==
  NM_DedicatedServer` is `Unknown identifier`. usagi doesn't check this: it
  is the largest group of blind spots the mutation test reports, and none of
  it is code anyone wrote.
- **`Super.F()` and `Super(Class).F()`** call the version of the function in
  the parent (or `Class`), whichever state the call is in. usagi:
  `Operand::Super`, looked up as a function of that class.
- **`Class'X'.static.F()`, `Obj.static.F()`** look `F` up in the class the
  operand is of (`class<X>` for a variable). usagi reads `.static.` as a
  member of that class.

## Not followed yet

- Types no source declares (`StaticMesh`, declared in C++ alone)
  have no type in usagi, so a value of the wrong type for them isn't
  reported. The compiled packages know them.
- A static array's size isn't tracked: two static arrays are taken to be of
  the same size.
- `goto`'s name expression in state code.
