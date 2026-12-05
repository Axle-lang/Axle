# Axle — user language spec

Consolidated spec of what the user writes. Source of truth for syntax and
observable semantics. For the coherent **target** surface and what is shipped vs
design-only, see [`north-star.md`](north-star.md).

This page is the index. Each area below is its own page under
[`language/`](language/), sized to be read whole.

## Philosophy

- **Strict static typing.** Signatures and fields are explicitly typed. A `let` may omit its type when the initialiser settles it (`let n = 5;`), and states it when the reader would have to work it out.
- **Manual memory with help.** Two ownership prefixes (`own`, `mut`, default = borrow) on params, plus the `Shared<T>` type for refcounted pointers + automatic escape analysis. No GC.
- **Hybrid error model.** Error sets in the return type (`: R ! E1, E2`) with implicit propagation and inline `catch`.
  Every thrown / propagated exception — checked *or* unchecked — must be declared in the enclosing `!` set or caught (E0005); there is no unchecked exemption.
  `Option` is `T | null` and `Result` is `T ! E` — surface spellings over the existing exception machinery, not first-class value types (no `Result<T, E>` / `Option<T>` types are synthesised by sema).

## Identity

| Property | Value |
|---|---|
| Extension | `.axle` |
| Paradigm | Imperative + OOP (classes, traits, single inheritance) + optional low-level |
| Inspirations | TypeScript (syntax), Kotlin (OOP, exceptions, generics) |
| Memory | Stack/RAII by default, arena, refcount (`Shared<T>`), manual `malloc`/`drop` |
| Concurrency | `spawn` → `Future<T>` (stackful task) + `async fn` → `Future<T>` (coroutine state machine); one handle type, one consuming verb `await` — plus the `Thread` class, an OS thread consumed by `.join()` |
| Typing | Strict static, types explicit on signatures and fields |

## The surface, by area

| Page | Covers |
|---|---|
| [`language/declarations.md`](language/declarations.md) | Canonical declaration order, the `pub` visibility keyword and the modifier table, statement termination, `let` / `var` and the file-scope `const`, function declarations |
| [`language/types.md`](language/types.md) | Primitives, strings and conversions, composite and generic types, SIMD vector types, type aliases, nullability |
| [`language/classes-and-structs.md`](language/classes-and-structs.md) | `class` (reference type, single inheritance, methods, overriding, runtime type tests) and `struct` (value type) |
| [`language/traits-and-generics.md`](language/traits-and-generics.md) | `trait` contracts, `<T: Bound>`, `when` blocks, `match type`, `@derive(...)` |
| [`language/enums-and-matching.md`](language/enums-and-matching.md) | Payload-bearing enums as inline tagged unions; `match` forms, guards, exhaustiveness |
| [`language/expressions-and-control-flow.md`](language/expressions-and-control-flow.md) | Operator table and precedence, short-circuit rules, `if` / `while` / `for` / `defer` / `synchronized` |
| [`language/exceptions.md`](language/exceptions.md) | `!` error sets, implicit propagation, `throw` / `catch` / `finally`, the exception hierarchy |
| [`language/concurrency-and-closures.md`](language/concurrency-and-closures.md) | `spawn` → `Future<T>`, `async fn` → `Future<T>`, `await`, the `async fn` gates; `Thread`; lambda syntax and capture rules |
| [`language/resources-and-annotations.md`](language/resources-and-annotations.md) | `Closeable` and the E0511 release contract; `@upsert` container-method hints |
| [`language/modules-and-imports.md`](language/modules-and-imports.md) | `use` — symbol imports, module aliases, the checked stdlib path rule (E0756), `pub use` re-exports, what the prelude gives for free |
| [`language/interop-and-crates.md`](language/interop-and-crates.md) | `extern "C" fn`, `extern … from` blocks, `@link(symbol = …)`, `ptr<T>`, `unsafe`, C callbacks; `axle.toml`, crates and workspaces |
| [`language/unimplemented.md`](language/unimplemented.md) | Surface the parser accepts and sema rejects (E0700–E0709) — reserved shapes, not bugs |

## Limits — what this spec does not cover

- **Design-only surface.** Shapes that are agreed but unimplemented live in
  [`north-star.md`](north-star.md), not here. This page describes only what the
  compiler accepts and lowers. The one exception is
  [`language/unimplemented.md`](language/unimplemented.md), which records shapes the
  *parser* accepts so the reader can match a diagnostic to its cause.
- **Diagnostics.** Codes are cited inline where a rule is stated, but the
  authoritative text and the mint site of each `E0xxx` live in
  [`errors/catalogue.md`](errors/catalogue.md).
- **How a rule is enforced.** Which pass checks a rule, and what it stamps, is
  [`sema/`](sema/); how the result is emitted is [`codegen/`](codegen/). A rule
  here states the observable contract, never the mechanism.
- **The standard library.** Types and methods the language does not define
  itself are in [`stdlib/`](stdlib/).

## See also

- [`memory/`](memory/) — memory model: tiers, ownership keywords, escape analysis
- [`sema/`](sema/) — how each feature is checked and stamped
- [`codegen/`](codegen/) — how each feature is lowered
- [`errors/catalogue.md`](errors/catalogue.md) — the `E0xxx` catalogue
- [`simd/`](simd/) + [`gpu/`](gpu/) — low-level features
- [`runtime/lang.md`](runtime/lang.md) — the pre-loaded root types (`Object`, `Exception`, `Closeable`)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `where` clause and the `where T: … { … }` method group | Parser rejects it as a generic parse error: the `ERR_WHERE_CLAUSES_UNIMPLEMENTED` refusal is unreachable (see the table below). The `when` block is the shipped form. | Sema bounds beside the `<T: A + B>` check (E0601). |
| `extension`, `open`, `wraps`, `implements`, `interface`, `this` | Not keywords: they lex as plain identifiers. | Lexer keyword table, then the parser. |
| Postfix `!` capture into a `Result`-like value | Rejected by the parser with a signposted message. No `Result<T, E>` or `Option<T>` type is synthesised. | Parser postfix expressions, then a carrier type in sema. |
| `async (params) => body` lambda | Rejected as a parse error (`ERR_EXPECTED_LBRACE_AFTER_ASYNC`), not with E0700. | Async lowering, which needs the closure capture of an `async` block. |

`north-star.md` lists the same items with their status and the reason each is blocked.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `async (params) => body` lambda is "Rejected with E0700" | The parser never builds an async lambda: `finish_lambda` always sets `is_async: false`, so the form is a parse error and E0700 has no producer. `language/unimplemented.md`, `language/concurrency-and-closures.md` and `docs/public/language/tour.md` say so | wrong | `crates/1-frontend/axle_parser/src/expressions/lambda.rs` (`finish_lambda`) |
| `where` clause is rejected by the parser with `ERR_WHERE_CLAUSES_UNIMPLEMENTED` | That constant is raised only when `build_function_decl` runs with `check_where` true; its only caller passes `false`, so the signposted refusal is unreachable and a `where` after a signature fails as a generic parse error | unwired | `crates/1-frontend/axle_parser/src/declarations/functions.rs` (`build_function_decl`, `parse_fn_function_decl_with_modifiers`) |
| Limits "lists the same items" as `north-star.md` | `north-star.md` Limits also holds a fat-pointer trait dispatch row and an `ArrayList<Job>` own-elements row; neither appears here | contradiction | `docs/internal/north-star.md` (Limits / Uncabled) |
| Index: `language/unimplemented.md` covers "E0700–E0709 — reserved shapes, not bugs" | E0707 and E0708 are the live unsafe gate and E0709 a live trait-field gate; the catalogue lists them as live rules, not reserved shapes | wrong | `docs/internal/errors/codes/unimplemented.md`, `docs/public/errors/errors.md` (Code ranges) |
