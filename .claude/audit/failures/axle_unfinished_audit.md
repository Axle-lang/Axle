# Axle — Features non finies & limitations résiduelles

> Open-only ledger of features the language doesn't yet ship.
> Closed items live in `git log` ; the high-level Effort × Impact
> récap is at the bottom.
>
> For the 2026-05-04 audit-maintenance ledger (B-CG-XX,
> B-SEMA-XX, N-XX, T-XX, P-XX, S-XX, V-XX, etc.), see
> `.claude/roadmap/remaining.md` §"Audit maintenance".

---

## 1. Features manquantes

### 1.1 Concurrence — fragments restants

- **Thread pool + task queue** in `axle_runtime`. Tentative
  shipped + reverted on Windows : workers persistants dans un
  `OnceLock<Arc<Pool>>` + sample binaires courts → race au
  teardown (le static drop n'attend pas les workers, `main` ne
  return pas cleanly, le .exe reste alive et bloque le linker au
  prochain build via "permission denied"). Ship propre demande
  un `axle_runtime_shutdown()` codegen-injecté avant `main`
  return — pas un simple swap runtime.
- **Spawn sur stdlib handle classes** : `concurrency.rs` retourne
  `unsupported(...)` pour les méthodes de `ArrayList`,
  `UnboundedChannel`, `AtomicInteger` — leur ABI i32-handle
  diffère du thunk's GEP-based unpack.

### 1.2 Enums avec données

État partiel : AST + HIR shipped, sema lowers declarations,
field-less variants lower to their declaration index. **Gap** :
variants with payload data. Constructor `Color::Mixed(r, g, b)`
surfaces typed E0001 ; pattern destructuring stays
`HirPattern::Unsupported`.

**Cible** : tagged-struct repr `{ i32 tag, ptr payload }` (boxed
payload), `HirExprKind::EnumVariantCtor`, pattern destructuring
via `HirPattern::EnumVariant`, sema exhaustiveness. Multi-jours.

### 1.3 Lambdas / Closures

**Fichier** : `hir_codegen/pending.rs::FEATURE_LAMBDA`

Closure conversion : générer fn anonyme + struct de capture pour
les variables libres. Bloque : callbacks, async blocks,
collection APIs fonctionnelles.

**Sous-bug** : `EscapeCollector::visit_expr` traite `Lambda`
comme leaf (`axle_hir/src/visitor.rs`). Quand le codegen lambda
atterrira, ajouter `captures: Vec<LocalId>` à `HirLambda` et un
walker dédié — sinon `escape::promote_stack_allocations` rate
les captures.

### 1.4 Match — patterns restants

Supportés : `Wildcard`, `Binding`, `IntLiteral`, `BoolLiteral`,
`CharLiteral`, `NullLiteral`, `IntRange`, `Or` (sans binding
interne), guards, struct pattern (sous-patterns récursifs,
bindings imbriqués, champs manquants traités comme wildcards),
exhaustivité on `bool` + irréfutable sentinel.

À ajouter (ordre) :
1. Enum variant pattern (dépend de §1.2).
2. Bindings inside or-patterns.
3. Exhaustivité étendue : couverture par ranges sur les entiers
   (`0..MIN | MIN..=MAX | MAX..`).

### 1.5 Exceptions — vraie stack unwinding

Couvert par `.claude/roadmap/remaining.md` §"Priority 1".

### 1.6 Collections stdlib — wiring `.axle` ↔ FFI

Native split shipped (`List<T>` / `Map<K,V>` / `Set<T>` sans
mutex + `ConcurrentList<T>` / `ConcurrentMap<K,V>` /
`ConcurrentSet<T>` avec `Arc<Mutex<…>>`). `ArrayList<T>` /
`HashMap<T>` / `HashSet<T>` restent en alias vers les
`Concurrent*` shapes.

**Reste à faire** : raccorder les `.axle` definitions à ces
impls natives via `#[axle_native]`. Aujourd'hui les bodies user
lèvent `UnsupportedOperationException`. Couvert par
`refonte/stdlib_redesign.md` Phase 5.

### 1.7 Generics — monomorphisation

`MonoCache : HashMap<(FunctionId, Vec<HirType>), FunctionId>`
dans sema. Lower `AxleType::Named.generic_args` (présents en
AST, ignorés). Re-lower bodies par instance. ~2 semaines.

### 1.8 ImplBlock

`axle_ast/src/declaration/impl_block.rs` parsé, pas lowered.
~1 semaine. Cible : extension de méthodes sur classes existantes
ou types stdlib.

### 1.9 Async Block

`async { ... }` retourne `Unsupported`. Dépend de la closure
conversion (§1.3).

### 1.10 Optimisations HIR manquantes

- **Dead store elimination au HIR** — déjà détecté en warning
  `unused_variable`, passer à élagage effectif.
- **Loop strength reduction** — `for (i of 0..n) { idx = i*stride+base; ... }`
  → réécrire en induction variable directe.

### 1.11 Réseau & I/O stdlib

Wrapper les primitives TCP / HTTP (handle `i32` opaque dans
`axle_stdlib/native/net.rs`) dans des classes Axle ergonomiques
(`http.get(url)`, `json.parse(...)`). Couvert par
`refonte/stdlib_redesign.md` Phase 4.

---

## 2. Limitations silencieuses (zones grises)

Behaviors documented as "TODO / MVP" but without a user-facing
diagnostic, all gated on bigger features. Detail in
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

## 3. Concerns techniques résiduels

- **`TypeIndices::compute` non mis en cache** —
  `OnceCell<TypeIndices<'static>>` créerait un cycle
  d'auto-référence non-trivial. Bénéfice marginal (2
  calls/compile, pas hot-path). À reconsidérer si une 3e site
  apparaît.

---

## 4. Priorités — Effort × Impact récap

| Feature | Effort | Impact |
|---|---|---|
| Thread pool spawn | 1s | Concurrence scalable |
| Generics monomorphisation | 2s | `List<T>`, `fn max<T>` |
| Lambdas + closures | 2s | Callbacks, async, collections fn |
| Enums avec données + match exhaustif | 2s | Algebraic data types |
| Match étendu (ranges, structs, enums) | 1s | Pattern matching complet |
| ImplBlock lowering | 1s | Extension de types existants |

**Séquence optimale** : Generics → Lambdas → Enums (Collections
natives shippées, wiring `.axle` ↔ FFI dépend de stdlib_redesign
Phase 5).
