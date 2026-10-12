# Axle — the north-star surface

The coherent **target** surface, and where the shipped branch stands
against it. Use it to tell an intended-but-unbuilt construct from a
shipped one. `language.md` documents the **shipped** surface in detail.

## Surface decisions (the coherent target)

| Decision | Target | Status |
|---|---|---|
| One capability contract keyword | `trait` (no `interface`) | **Shipped** — there is no `interface` keyword (lexer, parser, sema, doc tooling); stdlib, samples and docs are trait-only. `interface` lexes as a plain identifier. |
| Supertypes after one `:` | `class C : Base, Trait1, Trait2` | **Shipped** — the `:` supertype list is the only form (class base + traits, struct/enum traits, `enum E : i32, Trait` backing-then-traits, `exception E : Base`); sema classifies each entry. There is no `extends` / `implements` keyword (both lex as plain identifiers). |
| One arm arrow | `=>` everywhere (`match` / `match type` / `impl Self` / lambda) | **Shipped** — `=>` is the only arm arrow. |
| Explicit method receiver | `self` / `mut self` / `own self` first parameter (no `this` keyword) | **Shipped** — every instance method on a `class` / `struct` / `enum` / `trait` names its receiver as the first parameter; `self` is a read-only borrow, `mut self` allows field writes, `own self` consumes. The body refers to the receiver through `self`; constructors and `drop()` keep an implicit mutable receiver. `this` is not a keyword. |
| Generic bounds | `<T: A + B>` and a `where T: …` clause | `<T: A+B>` **shipped** (verified at instantiation, E0601); the `where` *clause* and `where T: … { … }` conditional method group are **design-only** — shipped spelling is the `when` block. |
| Compile-time type switch | `match type T { … }` | **Shipped** (sema-resolved). Works in a generic *class method* and in a **free** generic `fn` (pin `T` via turbofish when it is not inferrable from the value arguments — `tests/samples/compile_pass/generics/turbofish_match_type.axle`), including a free generic `fn` called from a generic class's body with that class's own parameter (`tests/samples/compile_pass/generics/match_type_free_fn_from_generic_class.axle`). |
| Generated boilerplate | `@derive(Eq, Ord, Hashable, ToString, Clone)` | **Shipped** (parser-synthesised). |
| Trait objects | `dyn Trait` | **Shipped** as a clarity marker over RTTI dispatch, and so is a heterogeneous `dyn Trait[]`: an array literal mixing concrete implementers — two classes, or a class, a struct and an enum — compiles and dispatches each element off its own `__type_id` (`tests/samples/compile_pass/generics/dyn_trait_array_dispatch.axle`). |
| Trait home impls | `impl Self { Type => … }` table | **Shipped** for single-method traits; dispatch on a concrete/primitive receiver works. |
| Third-party bridge | `extension X : Tr wraps C` | **Design-only** — a transparent newtype that adds a trait impl to a type you don't own (blocked on an ownership gap; tracked in [`.claude/roadmap/README.md`](../roadmap/README.md)). |
| Externally-extensible contract | `open trait` | **Design-only.** |
| Closures | `(x) => expr` lambdas | **Shipped** for the non-async surface. A non-capturing lambda hoists to a plain top-level function (a first-class `HirExprKind::FnValue`); a lambda capturing by-value scalars (Stage 1) or a `Shared<T>` handle (Stage 2, co-owned into the environment) hoists to a real closure (`HirExprKind::Closure`, a fat `{ code, env }` value codegen lowers in `hir_codegen::closures`). An `async (params) => body` lambda, one referencing `self`, or a nested capturing closure still reject with E0700; a capture that writes back (E0733) or escapes a `spawn` / outlives an `await` (E0734) is also rejected. A few residual capture sites (built-in comparator callbacks) are tracked in [`.claude/roadmap/README.md`](../roadmap/README.md). |
| Collections of owned/`Shared` elements | `ArrayList<Shared<T>>` / `own` elements | **In progress** — `Shared<class>` passes the ABI gate; the borrow/refcount discipline and the element teardown remain open. See [`.claude/audit/design/owned-collections.md`](../audit/design/owned-collections.md). |

## Shipped, and documented in detail

- **Non-async closures** (non-capturing function values, Stage 1 by-value-scalar capture, Stage 2 `Shared<T>` capture) — `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda.rs` + `crates/3-codegen/axle_codegen/src/hir_codegen/closures/`.
- **Types / nullable / generics / SIMD** — [`language/types.md`](language/types.md).
- **Traits, `<T: Trait>` bounds, `when`, `dyn`, `match type`, `@derive`** —
  [`language/traits-and-generics.md`](language/traits-and-generics.md) and
  [`sema/typing/traits-and-generics.md`](sema/typing/traits-and-generics.md).
- **Full monomorphisation + user-side stdlib-generic instantiation** —
  [`sema/lowering/stdlib-generic-monomorphisation.md`](sema/lowering/stdlib-generic-monomorphisation.md).
- **Memory tiers, ownership keywords, destructors** — [`memory/`](memory/).
- **Error model (`! E`, `catch`, `defer`), concurrency, exceptions** —
  [`language/exceptions.md`](language/exceptions.md) and
  [`language/concurrency-and-closures.md`](language/concurrency-and-closures.md).

## Design-only (won't compile on the current branch)

`extension`, `open trait`, real `dyn` fat-pointer dispatch, an `async`
lambda, the `where` clause, and owned/`Shared`-element collections. Each is tracked in
[`.claude/roadmap/README.md`](../roadmap/README.md) with its blockers;
the larger ones have a turnkey plan under [`.claude/audit/design/`](../audit/design/).
