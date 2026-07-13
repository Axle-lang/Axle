# axle_codegen_kernel — L0 LLVM IR construction kernel

The low-level, **HIR-agnostic** mechanism on which `axle_codegen` builds
its lowerers. It owns the raw LLVM plumbing a back-end repeats — behind a
small carrier that exposes intention-named operations.

Depends only on `inkwell`. References no HIR / Axle type (`HirProgram`,
`HirExpr`, …) — enforced by `tools/check_l0_purity.sh` (rule R-09) and
`tools/check_layers.sh`. `#![forbid(unsafe_code)]`: it exposes only safe
LLVM operations (e.g. `struct_gep`); the rare `unsafe` general GEPs stay
confined in `axle_codegen`.

## Modules

- **`builder`** — `FnBuilder<'ctx, 'a>` holds the `Context` + `Builder`
  and exposes `append` / `position` / `br` / `cond_br` / `unreachable` /
  `phi` / `zero_of` / `opaque_ptr_type` / `const_bool` / … The current
  function is derived from the builder's insert block, so acquiring one
  (`cg.ir()`) is cheap and infallible. `IrError` is either an inkwell
  `BuilderError` or a `Shape(&'static str)` structural violation. The
  invalid-IR shapes only `module.verify()` would reject downstream are
  refused up front as `Shape` errors in every build profile: an empty or
  type-mismatched φ, and any second terminator (`br` / `cond_br` / `ret`
  / `switch` / `unreachable` on an already-terminated block). The free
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
