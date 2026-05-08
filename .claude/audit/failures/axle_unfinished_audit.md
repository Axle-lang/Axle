# Axle — Features non finies & limitations résiduelles

User-visible language-feature gaps + silent limitations.
Compiler-internal open work lives in
`.claude/roadmap/remaining.md`. Per-feature implementation
roadmap (Generics, Lambdas, Enums-with-data, Match étendu,
ImplBlock, Async block) is in `.claude/roadmap/remaining.md`
§"Features manquantes".

---

## Limitations silencieuses (zones grises)

Behaviors documented as "TODO / MVP" but without a user-facing
diagnostic, all gated on bigger features. Narrative detail in
`.claude/docs/limitations.md`.

| Symptôme | Gated on |
|---|---|
| `is_covered` (E0005) basé sur le nom seul | RTTI design |
| `lambda::check` ignore les hits sur generic params | Generics (doc-note landed in `expr::ctrl::lambda` module header) |
| `Pointer(T)` AST → `HeapOwned<T>` HIR | Pointer semantics |
| `Downcast` rejeté codegen | RTTI runtime check (diagnostic now points to spec section) |
| spawn sur stdlib handle classes rejetées | Async follow-ups |
| `Lambda` / `Import` HirCallTarget Unsupported | Lambda lowering |
| `match_expr::Binding` alloca cleanup | Codegen follow-up (alloca cleanup contract now documented in `expr::match_expr`; lifetime intrinsics gated on P3.1 EmitState split) |
| `pointer_wrapper_compatible` `T ↔ HeapOwned<T>` | Assignability design |

**Landed**:
- `async_block` typed on the block's actual result type — see
  `expr::ctrl::async_block` + `async_block_inner_type_matches_block_result`.

---

## Concerns techniques résiduels

- `TypeIndices::compute` non mis en cache —
  `OnceCell<TypeIndices<'static>>` créerait un cycle
  d'auto-référence. Bénéfice marginal (2 calls/compile, pas
  hot-path).

---

## Priorités — Effort × Impact

| Feature | Effort | Impact |
|---|---|---|
| Thread pool spawn | 1s | Concurrence scalable |
| Generics monomorphisation | 2s | `List<T>`, `fn max<T>` |
| Lambdas + closures | 2s | Callbacks, async, collections fn |
| Enums avec données + match exhaustif | 2s | Algebraic data types |
| Match étendu (ranges, structs, enums) | 1s | Pattern matching complet |
| ImplBlock lowering | 1s | Extension de types existants |

**Séquence optimale** : Generics → Lambdas → Enums.
