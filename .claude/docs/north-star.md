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
| Supertypes after one `:` | `class C : Base, Trait1, Trait2` | **Shipped** — the `:` supertype list is the only form (class base plus traits, struct and enum traits, `enum E : i32, Trait`, `exception E : Base`). Sema classifies each entry. `extends` and `implements` lex as plain identifiers. |
| One arm arrow | `=>` everywhere (`match` / `match type` / an impl-block arm / lambda) | **Shipped** — `=>` is the only arm arrow. |
| Explicit method receiver | `self` / `mut self` / `own self` as the first parameter | **Shipped** — every instance method on a `class`, `struct`, `enum` or `trait` names its receiver as the first parameter. `self` is a read-only borrow, `mut self` allows field writes, `own self` consumes the receiver. Constructors and `drop()` keep an implicit mutable receiver. `this` is not a keyword. |
| Generic bounds | `<T: A + B>` and a `where T: …` clause | **Partial** — `<T: A + B>` is **shipped** and verified at instantiation (E0601). The `where` clause and the `where T: … { … }` conditional method group are **design-only**; the shipped spelling for a conditional group is the `when` block. |
| Compile-time type switch | `match type T { … }` | **Shipped**, resolved by sema. It works in a generic class method and in a free generic `fn`. When `T` cannot be inferred from the value arguments, pin it with a turbofish (`tests/samples/compile_pass/generics/turbofish_match_type.axle`). A free generic `fn` may also be called from a generic class body with that class's own parameter (`tests/samples/compile_pass/generics/match_type_free_fn_from_generic_class.axle`). |
| Generated boilerplate | `@derive(Eq, Ord, Hashable, ToString, Clone)` | **Shipped** — synthesised by the parser. |
| Trait objects | `dyn Trait` | **Shipped** as a clarity marker over RTTI dispatch. A heterogeneous `dyn Trait[]` also ships: an array literal may mix two classes, or a class, a struct and an enum, and each element dispatches off its own `__type_id` (`tests/samples/compile_pass/generics/dyn_trait_array_dispatch.axle`). A real fat-pointer `dyn` is design-only (see the limits table). |
| Trait home impls | `impl Type : Trait { method => body }` block | **Shipped** for a concrete headerless type (primitive, `string`, `struct`, `enum`) and any number of methods. A class target is E0784 (it carries its own `:`); a generic trait is E0780 until a bound binds its arguments. |
| Third-party bridge | `extension X : Tr wraps C` | **Design-only.** The keyword is not in the lexer. |
| Externally extensible contract | `open trait` | **Design-only.** `open` is not a keyword. |
| Closures | `(x) => expr` lambdas | **Shipped** for the non-async surface. See the closures paragraph below. |
| Collections of owned or `Shared` elements | `ArrayList<Shared<T>>`, `own` elements | **In progress.** `Shared<class>` passes the ABI gate. The borrow and refcount discipline and the element teardown are not finished. |

### Closures, in one paragraph

A lambda is classified by what it captures. A **non-capturing** lambda is
hoisted to a top-level function and becomes a first-class function value
(`HirExprKind::FnValue`). A lambda capturing **by-value scalars** or a
**`Shared<T>` handle** becomes a real closure (`HirExprKind::Closure`, a
`{ code, env }` pair that codegen builds in `hir_codegen::closures`). The
lowering lives in `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda.rs`.
An `async` lambda, a lambda that references `self`, or a nested capturing
closure is rejected with **E0700**. A capture that writes back is rejected with
**E0733**. A capturing closure that crosses a `spawn` or lives across an
`await` is rejected with **E0734**.

## Shipped, and documented in detail

- **Non-async closures** — non-capturing function values, by-value scalar capture, `Shared<T>` capture. Sema: `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda.rs`. Codegen: `crates/3-codegen/axle_codegen/src/hir_codegen/closures/`.
- **Types, nullable types, generics, SIMD** — [`language/types.md`](language/types.md).
- **Traits, `<T: Trait>` bounds, `when`, `dyn`, `match type`, `@derive`** — [`language/traits-and-generics.md`](language/traits-and-generics.md) and [`sema/typing/traits-and-generics.md`](sema/typing/traits-and-generics.md).
- **Full monomorphisation and user-side instantiation of stdlib generics** — [`sema/lowering/stdlib-generic-monomorphisation.md`](sema/lowering/stdlib-generic-monomorphisation.md).
- **Memory tiers, ownership keywords, destructors** — [`memory/`](memory/).
- **Error model (`! E`, `catch`, `defer`), concurrency, exceptions** — [`language/exceptions.md`](language/exceptions.md) and [`language/concurrency-and-closures.md`](language/concurrency-and-closures.md).

## Design-only (won't compile on the current branch)

These constructs are agreed in design and do not compile on this branch:
`extension`, `open trait`, a real `dyn` fat-pointer dispatch, an `async`
lambda, the `where` clause, and collections of owned or `Shared` elements.
Each one, with the reason it is blocked, is listed in
[Limits / Uncabled](#limits--uncabled) below.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `extension X : Tr wraps C` (transparent newtype adding a trait impl to a foreign type) | Design-only. Blocked on an ownership gap in the trait-impl model. | Parser keyword, then sema trait-impl registration and the ownership checks. |
| `open trait` (externally extensible contract) | Design-only. | Parser and `axle_ast` trait declaration, then trait conformance in `hir_checks`. |
| Real `dyn` fat-pointer dispatch | Design-only, and not on the current plan. A trait-typed receiver is a thin pointer. Shipped `dyn` dispatches through a `__type_id` tag in the object header. A primitive, struct or enum reaching a trait is boxed into a synthesised class (`trait_box_synth`), which gives it that header. | Codegen trait dispatch (`hir_codegen/expr/trait_dispatch.rs`) would take a fat pointer if a design needs one. |
| Postfix `!` capture into a `Result`-like value (`expr!`) | Reserved surface. The parser rejects a trailing `!` with a signposted message (`ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED`). No `Result<T, E>` or `Option<T>` value type is synthesised. | Parser postfix expressions, then a carrier type in sema. |
| `async (params) => body` lambda | Design-only. Rejected with E0700. | Async lowering, which needs the same closure capture as an `async` block. |
| `where` clause, `where T: … { … }` conditional method group | Design-only. The `when` block is the shipped form. | Sema generics bounds, beside the `<T: A + B>` check (E0601). |
| `ArrayList<Shared<T>>`, `own` elements in collections | In progress. The element refcount discipline and the element teardown are open. Owned heap class elements are gated by E0604. | `stdlib_class/instantiate` element ownership and the stdlib collection bodies. |
