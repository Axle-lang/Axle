# Axle — Features non finies & limitations résiduelles

> **User-visible language-feature gaps** + silent limitations.
> The compiler-level "audit-maintenance" ledger (B-CG-XX, etc.)
> lives in `.claude/roadmap/remaining.md`; the per-feature
> roadmap (Generics, Lambdas, Enums-with-data, Match étendu,
> ImplBlock, Async block) is in
> `.claude/roadmap/remaining.md` §"Features manquantes (gated on
> bigger items)". Closed items live in `git log`.

---

## 1. Limitations silencieuses (zones grises)

Behaviors documented as "TODO / MVP" but without a user-facing
diagnostic, all gated on bigger features. Narrative detail in
`.claude/docs/limitations.md`.

| # | Symptôme | Gated on |
|---|---|---|
| L01 | `is_covered` (E0005) basé sur le nom seul | RTTI design (no-RTTI decision documented) |
| L03 | `lambda::check` ignore les hits sur generic params | Generics |
| L04 | `async_block` toujours typé `AsyncFuture<Unit>` | Async block lowering |
| L05 | `Pointer(T)` AST → `HeapOwned<T>` HIR | Pointer semantics question |
| L08 | `Downcast` rejeté codegen | RTTI runtime check (cast variant) |
| L09 | `stubs::range_binary` pas optimisé const | stdlib `Range<T>` |
| L10 | spawn sur stdlib handle classes rejetées | Async follow-ups |
| L11 | `Lambda` / `Import` HirCallTarget Unsupported | Lambda lowering |
| L13 | `match_expr::Binding` alloca cleanup | Codegen follow-up |
| L15 | `pointer_wrapper_compatible` `T ↔ HeapOwned<T>` | Assignability design |

---

## 2. Concerns techniques résiduels

- **`TypeIndices::compute` non mis en cache** —
  `OnceCell<TypeIndices<'static>>` créerait un cycle
  d'auto-référence non-trivial. Bénéfice marginal (2
  calls/compile, pas hot-path). À reconsidérer si une 3e site
  apparaît.

---

## 3. Priorités — Effort × Impact récap

(See `.claude/roadmap/remaining.md` §"Features manquantes" for
the full per-feature implementation breakdown.)

| Feature | Effort | Impact |
|---|---|---|
| Thread pool spawn | 1s | Concurrence scalable |
| Generics monomorphisation | 2s | `List<T>`, `fn max<T>` |
| Lambdas + closures | 2s | Callbacks, async, collections fn |
| Enums avec données + match exhaustif | 2s | Algebraic data types |
| Match étendu (ranges, structs, enums) | 1s | Pattern matching complet |
| ImplBlock lowering | 1s | Extension de types existants |

**Séquence optimale** : Generics → Lambdas → Enums (Collections
natives shippées, wiring `.axle` ↔ FFI dépend de
`refonte/stdlib_redesign.md` Phase 5).
