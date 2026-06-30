# Axle — the north-star surface

The coherent **target** surface (decided in `.claude/rethink/**`), and where the
shipped branch stands against it. This is the reference the `showcase.axle`
north-star encodes; use it to tell an intended-but-unbuilt construct from a
shipped one. `language.md` documents the **shipped** surface in detail.

## Surface decisions (the coherent target)

| Decision | Target | Status |
|---|---|---|
| One capability contract keyword | `trait` (no `interface`) | **Shipped** — the `interface` keyword is fully removed (lexer, parser, sema, doc tooling); stdlib, samples and docs are trait-only. `interface` now lexes as a plain identifier. |
| Supertypes after one `:` | `class C : Base, Trait1, Trait2` | **Shipped** (`:` form); legacy `extends`/`implements` still parse. |
| One arm arrow | `=>` everywhere (`match` / `match type` / `impl Self` / lambda) | **Shipped**; `->` accepted as an alternative spelling, the two may mix. |
| Generic bounds | `<T: A + B>` and a `where T: …` clause | `<T: A+B>` **shipped** (verified at instantiation, E0601); the `where` *clause* and `where T: … { … }` conditional method group are **design-only** — shipped spelling is the `when` block. |
| Compile-time type switch | `match type T { … }` | **Shipped** (sema-resolved). Reaching it from a **free** generic `fn` has a parser gap; a generic *class method* works. |
| Generated boilerplate | `@derive(Eq, Ord, Hashable, ToString, Clone)` | **Shipped** (parser-synthesised). |
| Trait objects | `dyn Trait` | **Shipped** as a clarity marker over RTTI dispatch; the real fat-pointer (`dyn Trait[]` heterogeneous boxing) is **design-only** (roadmap D15/D16). |
| Trait home impls | `impl Self { Type => … }` table | **Shipped** for single-method traits; dispatch on a concrete/primitive receiver works. |
| Third-party bridge | `extension X : Tr wraps C` | **Design-only** — a transparent newtype that adds a trait impl to a type you don't own. Reverted once (ownership gap); see roadmap C12. |
| Externally-extensible contract | `open trait` | **Design-only.** |
| Closures | `(x) -> expr` lambdas | **Design-only** (E0700); the `->`/`=>` lambda surface parses, codegen is pending. |
| Collections of owned/`Shared` elements | `ArrayList<Shared<T>>` / `own` elements | **In progress** — `Shared<class>` now passes the ABI gate (step 1); the borrow/refcount discipline and the element teardown follow. See [`.claude/plans/owned-collections.md`](../plans/owned-collections.md). |

## Shipped, and documented in detail

- **Types / nullable / generics / SIMD** — [`language.md`](language.md) §Types.
- **Traits, `<T: Trait>` bounds, `when`, `dyn`, `match type`, `@derive`** —
  [`language.md`](language.md) §Traits onward and
  [`sema/typing/traits-and-generics.md`](sema/typing/traits-and-generics.md).
- **Full monomorphisation + user-side stdlib-generic instantiation** —
  [`sema/lowering/stdlib-generic-monomorphisation.md`](sema/lowering/stdlib-generic-monomorphisation.md).
- **Memory tiers, ownership keywords, destructors** — [`memory/`](memory/).
- **Error model (`! E`, `catch`, `defer`), concurrency, exceptions** —
  [`language.md`](language.md) §Exceptions / §Concurrency.

## Design-only (won't compile on the current branch)

`extension`, `open trait`, real `dyn` fat-pointer dispatch, lambdas (codegen),
the `where` clause, and owned/`Shared`-element collections. Each is tracked in
[`.claude/roadmap/remaining.md`](../roadmap/remaining.md) with its blockers;
the larger ones have a turnkey plan under [`.claude/plans/`](../plans/).
