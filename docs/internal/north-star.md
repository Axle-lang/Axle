# Axle — the north-star surface

**What this page is.** The coherent *target* surface of the language: the
decisions that shape every construct, and, for each one, whether the compiler
on this branch already implements it. Its purpose is to tell an
intended-but-unbuilt construct from a shipped one before you read a design
page or write a sample.

**What it is not.** It does not describe syntax in detail. The shipped surface,
construct by construct, is [`language.md`](language.md) and its pages under
[`language/`](language/).

Each status reads as follows:

| Status | Meaning |
|---|---|
| **Shipped** | Accepted by the parser, checked by sema, lowered by codegen, covered by a sample. |
| **Partial** | Shipped for a stated subset; the rest is listed in the limits table at the end. |
| **In progress** | The first gate is passed; the discipline that makes it sound is not finished. |
| **Design-only** | Agreed in design, not implemented. Such a construct does not compile on this branch. |

## Surface decisions (the coherent target)

| Decision | Target | Status |
|---|---|---|
| One capability contract keyword | `trait` (no `interface`) | **Shipped** — there is no `interface` keyword: the lexer, parser and sema know only `trait`, and `interface` lexes as a plain identifier. |
| Supertypes: `extends` + `:` | `class C extends Base : Trait1, Trait2` | **Shipped** — `extends` names the base of a class or an exception, `:` lists the traits implemented (classes, structs, enums `enum E as i32 : Trait`, traits' super-traits). `extends` is contextual and lexes as an identifier. |
| One arm arrow | `=>` everywhere (`match` / `match type` / lambda) | **Shipped** — `=>` is the only arm arrow. |
| Explicit method receiver | `self` / `mut self` / `own self` as the first parameter | **Shipped** — every instance method on a `class`, `struct`, `enum` or `trait` names its receiver as the first parameter. `self` is a read-only borrow, `mut self` allows field writes, `own self` consumes the receiver. Constructors and `drop()` keep an implicit mutable receiver. `this` is not a keyword. |
| Generic bounds | `<T: A + B>` and a `where T: …` clause | **Partial** — `<T: A + B>` is **shipped** and verified at instantiation (E0601). The `where` clause and the `where T: … { … }` conditional method group are **design-only**; the shipped spelling for a conditional group is the `when` block. |
| Compile-time type switch | `match type T { … }` | **Shipped**, resolved by sema. It works in a generic class method and in a free generic `fn`. When `T` cannot be inferred from the value arguments, pin it with a turbofish (`tests/samples/compile_pass/generics/turbofish_match_type.axle`). A free generic `fn` may also be called from a generic class body with that class's own parameter (`tests/samples/compile_pass/generics/match_type_free_fn_from_generic_class.axle`). |
| Generated boilerplate | `@derive(Eq, Ord, Hashable, ToString, Clone)` | **Shipped** — synthesised by the parser. |
| Trait objects | `Trait` | **Shipped**: a trait name is the type, dispatched over RTTI. A heterogeneous `Trait[]` also ships: an array literal may mix two classes, or a class, a struct and an enum, and each element dispatches off its own `__type_id` (`tests/samples/compile_pass/generics/trait_typed_array_dispatch.axle`). Fat-pointer dispatch is design-only (see the limits table). |
| A trait for a foreign type | module-level `impl Trait for Type { fn … }` | **Shipped** for a type declared elsewhere (primitive, `string`, a struct or enum of another crate), under the orphan rule (E0800). A type of the crate names the trait in its header (E0784); a generic trait is E0780 until a bound binds its arguments. |
| Third-party bridge | `extension X : Tr wraps C` | **Design-only.** The keyword is not in the lexer. |
| Externally extensible contract | `open trait` | **Design-only.** `open` is not a keyword. |
| Constructor | `Name(params) { … }` inside the class `Name`, created with `new Name(…)`; no `constructor` word, no primary constructor in the class header | **Design-only.** Today the member is written `constructor(params) { … }`. A named factory stays a `static fn`. |
| Enum payload | `V { field : T }` declared, built `V { field: value }`, matched `V { field }`; no positional payload | **Design-only.** Today a payload is positional, `V(T, U)`. |
| Suspension in the signature | `parks fn`, written on every function whose frame may park, checked in both directions, `main` excepted | **Design-only.** Today the fact is derived and `@wait(parks)` is the standard library's alone (E0011, E0012). |
| Closures | `(x) => expr` lambdas | **Shipped** for the non-async surface. See the closures paragraph below. |
| Collections of `Shared` elements | `ArrayList<Shared<T>>`, `HashMap<K, Shared<V>>`, `HashSet<Shared<T>>` | **Shipped** — the collection co-owns each element: a public-mutator store increments the count and the synthesised destructor decrements each live slot. |
| Collections of by-value owned elements | `ArrayList<Job>` over a class with a destructor or an owned heap field, `own` elements | **Design-only.** E0604 refuses a by-value owned class element. The per-element teardown and the move-only reader surface are not built. A `string` element works (owned by the instance, copied at the call site). |

### Closures, in one paragraph

A lambda is classified by what it captures. A **non-capturing** lambda is
hoisted to a top-level function and becomes a first-class function value
(`HirExprKind::FnValue`). A lambda capturing **by-value scalars** or a
**`Shared<T>` handle** becomes a real closure (`HirExprKind::Closure`, a
`{ code, env }` pair that codegen builds in `axle_codegen_lowering::closures`). The
lowering lives in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/lambda.rs`.
A lambda that references `self`, or a nested capturing
closure, is rejected with **E0700**; an `async` lambda is a parse error. A capture of an owning or non-scalar value
is rejected with **E0731**. A capture that writes back is rejected with
**E0733**. A capturing closure that crosses a `spawn` or lives across an
`await` is rejected with **E0734**.

## Shipped, and documented in detail

- **Non-async closures** — non-capturing function values, by-value scalar capture, `Shared<T>` capture. Sema: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/lambda.rs`. Codegen: `crates/3-codegen/axle_codegen_lowering/src/closures/`.
- **Types, nullable types, generics, SIMD** — [`language/types.md`](language/types.md).
- **Traits, `<T: Trait>` bounds, `when`, `match type`, `@derive`** — [`language/traits-and-generics.md`](language/traits-and-generics.md) and [`sema/typing/traits-and-generics.md`](sema/typing/traits-and-generics.md).
- **Full monomorphisation and user-side instantiation of stdlib generics** — [`sema/lowering/stdlib-generic-monomorphisation.md`](sema/lowering/stdlib-generic-monomorphisation.md).
- **Memory tiers, ownership keywords, destructors** — [`memory/`](memory/).
- **Error model (`! E`, `catch`, `defer`), concurrency, exceptions** — [`language/exceptions.md`](language/exceptions.md) and [`language/concurrency-and-closures.md`](language/concurrency-and-closures.md).

## Design-only (won't compile on the current branch)

These constructs are agreed in design and do not compile on this branch:
`extension`, `open trait`, a fat-pointer trait dispatch, an `async`
lambda, the `where` clause, collections of by-value owned class elements, the
constructor named after its class, the named enum payload and `parks fn`.
Each one, with the reason it is blocked, is listed in
[Limits / Uncabled](#limits--uncabled) below.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `extension X : Tr wraps C` (transparent newtype adding a trait impl to a foreign type) | Design-only. Blocked on an ownership gap in the trait-impl model. | Parser keyword, then sema trait-impl registration and the ownership checks. |
| `open trait` (externally extensible contract) | Design-only. | Parser and `axle_ast` trait declaration, then trait conformance in `hir_checks`. |
| Fat-pointer trait dispatch | Design-only, and not on the current plan. A trait-typed receiver is a thin pointer, dispatched through a `__type_id` tag in the object header. A primitive, struct or enum reaching a trait is boxed into a synthesised class (`trait_box_synth`), which gives it that header. | Codegen trait dispatch (`axle_codegen_lowering/src/expr/trait_dispatch.rs`) would take a fat pointer if a design needs one. |
| Postfix `!` capture into a `Result`-like value (`expr!`) | Reserved surface. The parser rejects a trailing `!` with a signposted message (`ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED`). No `Result<T, E>` or `Option<T>` value type is synthesised. | Parser postfix expressions, then a carrier type in sema. |
| `async (params) => body` lambda | Design-only. A parse error (`ERR_EXPECTED_LBRACE_AFTER_ASYNC`). | Async lowering, which needs the same closure capture as an `async` block. |
| `where` clause, `where T: … { … }` conditional method group | Design-only. The `when` block is the shipped form. | Sema generics bounds, beside the `<T: A + B>` check (E0601). |
| `ArrayList<Job>` and `own` elements: a by-value owned class element in a stdlib collection | Design-only. A class with a destructor or an owned heap field is refused by E0604; the per-element teardown and the move-only readers are open. `Shared<T>` elements are the shipped route. | `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/` element ownership and the stdlib collection bodies. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Closures paragraph and Limits row: an `async (params) => body` lambda is "rejected with E0700" | The parser sets `is_async: false` on every lambda, and an `async` not followed by `{` is a parse error, so E0700 has no producer for this form | wrong | `crates/1-frontend/axle_parser/src/expressions/lambda.rs` (`finish_lambda`), `crates/1-frontend/axle_parser/src/expressions/suspension.rs` (`parse_async_block_expr`) |
| Limits row: a primitive, struct or enum "reaching a trait is boxed" | Coercion boxes a struct or enum only when every field is a copy-safe scalar; a `string` and resource-owning values are never boxed | wrong | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs` (`classify`, `is_copy_safe_value`) |
| Closures paragraph: "The lowering lives in `lambda.rs`" | The E0700, E0731 and E0733 refusals are decided in `reject_capture` in `lambda_capture.rs`; E0734 is a separate concurrency pass | missing | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/lambda_capture.rs` (`reject_capture`), `crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/closure_capture.rs` |
