# usagi-compiler

The UnrealScript compiler, ported from UCC (`Editor/Src/UnScrCom.cpp`),
compiling against the game's compiled packages. `docs/COMPILER.md` describes
it and tracks its progress.

- `Make::package` builds a mod's packages from source; it's behind
  `usagi build --compiler=usagi`.
- `Builder` makes a package's classes, declarations, code and defaults;
  `compile_function` turns a function's syntax tree into the `Expr`s UCC
  writes.
- `cache.rs` (`Make::with_cache`) reuses packages compiled before when
  nothing they were made from has changed.
- `src/bin/` holds `usagi-compile`, a binary for trying it out.

Its tests are mostly checked against what UCC wrote for a real mod: `oracle.rs`
(function bodies), `build_oracle.rs` (whole packages) and `mutation.rs` (the
type-checking lints, with the compiler as the oracle) are ignored unless
`USAGI_ORACLE_MOD` and `USAGI_ORACLE_SOURCE` are set; each file's header
says how. `class.rs` needs no package.
