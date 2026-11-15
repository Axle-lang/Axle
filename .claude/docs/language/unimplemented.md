# Parsed but not implemented

**What it is.** The surface the parser accepts and sema rejects with a specific code (E0700, E0701 and E0705 on this page). **Why it matters.** A program that uses one of these shapes fails at sema with a span, so the reader can match the diagnostic to its cause. **How to read it.** Each entry is a reserved shape, not a bug: the diagnostic names the shape and the gap.

## Parsed but not implemented

Several constructs parse and type-check, then sema rejects them with a
spanned error because codegen has no lowering for them:

| Construct | Example | Error | Sample (under `tests/samples/compile_fail/unsupported/`) |
|---|---|---|---|
| Lambda referencing `self`, or a lambda nested in a capturing lambda | `(x : i32) => self.n + x` | E0700 | none located; refused by `reject_capture` in `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda_capture.rs` |
| `async { … }` expression block | `let f = async { compute() };` | E0701 | `async_block.axle` |
| Nested type declaration (`class`, `struct`, `enum`, `trait`, `exception` or a type alias in a fn body) | — | E0705 | `nested_type_in_body.axle` |

The `spawn` shapes that codegen cannot lower are gated by the same check, with
E0710 to E0713 (see [`concurrency-and-closures.md`](concurrency-and-closures.md)
and the samples under `tests/samples/compile_fail/concurrency/`).

The gate is `crates/2-sema/axle_sema/src/hir_checks/unsupported_features.rs`.
Codegen holds the matching `*_LEAKED_PAST_SEMA` messages as internal errors, so a
sema-clean program never reaches them.

Non-async lambdas ship (see [`concurrency-and-closures.md`](concurrency-and-closures.md)).
An `async { … }` expression block, unlike `async fn`, needs the same closure
capture as an `async` lambda, so both stay gated by E0700 and E0701.

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations, including top-level constants
- [`modules-and-imports.md`](modules-and-imports.md) — `use`, module aliases, short stdlib paths
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `async (params) => body` lambda | Not produced by the parser: every lambda it builds is non-async, so the form has no producer. Sema refuses an async lambda with E0700 should the AST ever carry one. | `crates/1-frontend/axle_parser/src/expressions/lambda.rs`, and the `is_async` arm of `crates/2-sema/axle_sema/src/hir_builder/expr/mod.rs`. |
| `async { … }` expression block | Rejected with E0701. | The same capture as the async lambda above. |
| Nested `class` / `struct` / `enum` / `trait` in a function body | Rejected with E0705. Only a nested `fn` is lifted. | Sema's nested-item lifting, in `crates/2-sema/axle_sema/src/hir_builder/stmt/mod.rs`. |
| `spawn` of a native function, of a stdlib handle-class method, of `new` on a handle class, or of a non-call target | Rejected with E0710, E0711, E0712 and E0713. | The spawn thunk in codegen's concurrency lowerers, which builds one shape of call. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Nested class, struct, enum or trait is refused by sema's nested-item lifting in `stmt/mod.rs` | The refusal and the nested-fn lifting live in `stmt/nested.rs` (`lower`, `lower_function`); `stmt/mod.rs` only dispatches the statement arm | wrong | `crates/2-sema/axle_sema/src/hir_builder/stmt/nested.rs` (`lower`) |
| The spawn thunk in codegen's concurrency lowerers "builds one shape of call" | The thunk builder handles a plain call, a constructor sequence and a driven coroutine; sema refuses the other shapes before codegen | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/thunk.rs` (`build_thunk`) |
| "The gate is `unsupported_features.rs`" for E0700 and E0705 | E0705 is raised by the statement lowering; the walk is only a backstop for a nested-type marker no lowering builds. A self-capturing or nested lambda is refused by `reject_capture`; the walk sees the async lambda only | miswired | `crates/2-sema/axle_sema/src/hir_checks/unsupported_features.rs`, `crates/2-sema/axle_sema/src/hir_builder/stmt/nested.rs` (`lower`), `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda_capture.rs` (`reject_capture`) |
| E0700 `self` lambda row: sample "none located" | A compile-fail sample holds it, outside the `unsupported/` folder | stale | `tests/samples/compile_fail/functions/closure_capture_self.axle` |
