# axle_codegen_kernel — L0 LLVM IR construction kernel

The low-level, **HIR-agnostic** mechanism on which `axle_codegen` builds
its lowerers. It owns the raw LLVM plumbing a back-end repeats — behind a
small carrier that exposes intention-named operations.

Depends only on `inkwell`. References no HIR / Axle type (`HirProgram`,
`HirExpr`, …) — enforced by `tools/watchdogs/check_l0_purity.sh` (rule R-09) and
`tools/watchdogs/check_layers.sh`.

## What belongs here

**Any LLVM mechanism that names no Axle type.** If a helper in `axle_codegen`
takes inkwell values and returns inkwell values, it is plumbing and it belongs
in this crate — the back-end should be reading stamped HIR fields and choosing
shapes, not re-deriving how to call an intrinsic. The test is mechanical: if
the code would still make sense to a back-end for a different language, move it.

`tools/watchdogs/check_no_burst_builder.sh` protects that boundary: every codegen IR op
goes through this crate's guarded `FnBuilder` (via `cg.ir()`), and a raw
`cg.mcg.builder` use — re-implementing an op this crate already exposes, such
as `extract_value` / `int_add` / `int_compare` / `is_null` — is rejected. The
gate carries fixtures of its own (`tools/watchdogs/test_watchdogs.sh`).

## `unsafe`

`#![deny(unsafe_code)]`, with exactly one `#[allow]`: `builder/gep.rs`.

inkwell marks `build_gep` / `build_in_bounds_gep` `unsafe` because nothing in
the type system keeps the computed address inside the allocation. That proof
belongs to the caller and **no wrapper can discharge it** — so the GEP family
here stays `unsafe fn` and propagates the obligation. What it does own is the
mechanism: the block-position guard, the `IrError` mapping, one audited place
where the contract is written down. The alternative is every call site
re-deriving that plumbing behind its own `// SAFETY:` note. Centralising
`unsafe` is what `unsafe` encapsulation is for; `deny` rather than `forbid`
exists only to make that one `allow` expressible. No other module may repeat
it.

## Modules

- **`builder`** — `FnBuilder<'ctx, 'a>` holds the `Context` + `Builder`
  and exposes `append` / `position` / `br` / `cond_br` / `unreachable` /
  `phi` / `zero_of` / `opaque_ptr_type` / `const_bool` / … The current
  function is derived from the builder's insert block, so acquiring one
  (`cg.ir()`) is cheap and infallible. `IrError` is either an inkwell
  `BuilderError` or a `Shape(&'static str)` structural violation. The
  invalid-IR shapes only `module.verify()` would reject downstream are
  refused up front as `Shape` errors in every build profile: an empty φ, a
  type-mismatched φ, a φ naming one predecessor twice with two different
  values, and any second terminator (`br` / `cond_br` / `ret` / `switch` /
  `unreachable` on an already-terminated block). Both φ builders — the
  one-shot `phi` and the two-phase `PhiSeal` — report a given malformation
  in the same words. The free
  `expect_int` / `expect_float` / `expect_ptr` / `expect_struct` /
  `expect_vector` downcasts are the `IrResult` alternative to inkwell's
  panicking `into_*_value()` — the caller states its operand-kind
  invariant and a mismatch surfaces as the named `Shape` error.

- **`builtins`** — `BuiltinDispatcher<C, A, V, E>`, the generic id →
  (arity, lowering) router. A back-end `register`s each builtin with an
  `Arity` contract and a `fn(&mut C, &[A]) -> Result<V, E>` lowering, then
  `dispatch`es a call: the kernel validates the argument count and routes
  to the lowering, or hands the caller a shaped error (`on_arity_err` /
  `on_unknown`). Generic over carrier / arg / value / error, so it names
  no HIR / Axle type. Collapses a back-end's parallel arity-check and
  dispatch string-compare chains into one declarative registration.

- **`diamond`** — `Diamond::seal` joins a 2-way control-flow diamond with
  a φ, handling both-live / one-live / both-dead shapes. Decoupled from
  any HIR carrier: the caller lowers each branch (reading the HIR) and
  hands in the resulting `(value, exit_block)` pairs.

## Consumers

`axle_codegen` reaches this crate through `ProgramCodegen::ir()` and maps
`IrError` back to `CodegenError` via one `From` impl (structural
violations render through `error::msg::ir_shape_violation`). The decision
of *what* to emit — reading the HIR — stays in `axle_codegen`; this crate
only assembles the IR it is told to.
