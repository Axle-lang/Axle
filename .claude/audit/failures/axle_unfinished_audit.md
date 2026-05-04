# Axle — Features non finies & limitations résiduelles

> Doc de référence unique pour ce qui reste après l'AUDIT_AXLE
> structurel (5 bugs sev-high, 3 dead code, 6 bypass IdTable, 8
> dups, 5 renames, 7 misplacements, 4 splits god-files — 25 commits
> landed sur `dev`, `git log --oneline e2605e3..HEAD`).
>
> Trois axes : features manquantes (§1), limitations silencieuses
> (§2), concerns techniques (§3) plus le résiduel structurel
> cosmétique de l'AUDIT_AXLE (§5). §4 récapitule les priorités.

---

## Sommaire

1. [Features manquantes](#1-features-manquantes)
2. [Limitations silencieuses (zones grises)](#2-limitations-silencieuses-zones-grises)
3. [Concerns techniques résiduels](#3-concerns-techniques-résiduels)
4. [Priorités](#4-priorités)
5. [Résiduel cosmétique AUDIT_AXLE](#5-résiduel-cosmétique-audit_axle)

---

## 1. Features manquantes

### 1.1 Concurrence — fragments restants

**Fichiers** : `hir_codegen/concurrency.rs`

- **Un thread OS par `spawn`** : `spawn = thread::spawn`. Pour la concurrence fine-grained (`for (i of 0..10000) spawn ...`) il faut un **thread pool + task queue**. Cible : `axle_spawn_i64` soumet au pool. **Tentative pool faite + revertée** : workers persistants dans un `OnceLock<Arc<Pool>>` + sample binaires courts → race au teardown sur Windows (le static drop n'attend pas les workers, `main` ne return pas cleanly, le .exe reste alive et bloque le linker au prochain build via "permission denied"). Le ship propre demande un `axle_runtime_shutdown()` codegen-injecté avant `main` return — pas un simple swap runtime.
- ~~**Spawn avec return type composite**~~ ✅ **shipped** : `Tuple` / `User` struct / `Array<Static>` returns sont désormais boxés. Le thunk alloue via `axle_raw_alloc(size_of(T))`, store la valeur, ptrtoint vers i64. L'await fait l'inverse (inttoptr + load + `axle_raw_free`). Sample bout-en-bout : `compile_pass/concurrency/spawn_struct_return.axle` (exit 30 = `spawn make_pair(10, 20)` → `await` → `p.a + p.b`).
- **Spawn sur stdlib handle classes** : `concurrency.rs` retourne `unsupported(...)` pour les méthodes de `ArrayList`, `UnboundedChannel`, `AtomicInteger`. Limitation pratique majeure.

### 1.2 Enums avec données

**État partiel** :
- AST complet (`EnumVariant.fields` parse `Color::Mixed(i32, i32, i32)` shapes).
- HIR: `HirTypeDef::Enum { name, variants: Vec<HirEnumVariant> }` shipped, sema lowers the declaration, `HirEnumVariant.fields: Vec<HirType>` is populated.
- Codegen: field-less variants lower to their declaration index via `aggregates::scoped_path` (sample `compile_pass/control_flow/enum_tag_only.axle`).
- **Gap** : variants with payload data. The constructor expression `Color::Mixed(r, g, b)` now surfaces a typed E0001 `enum_variant_ctor_unsupported` (commit `a8b2a72`) instead of cascading into "callee not callable". Pattern destructuring `match c { Color::Mixed(r, g, b) => … }` still surfaces `HirPattern::Unsupported(VARIANT)` because the codegen side has no payload extraction yet.

**Cible (encore à shipper)** : tagged-struct repr `{ i32 tag, ptr payload }` (boxed payload — sidesteps the layout-size question), `HirExprKind::EnumVariantCtor { type_id, variant_idx, args }`, pattern destructuring with `HirPattern::EnumVariant { type_id, variant_idx, bindings: Vec<LocalId> }`, sema exhaustiveness for closed variant sets. Multi-jours.

### 1.3 Lambdas / Closures

**Fichier** : `hir_codegen/pending.rs::FEATURE_LAMBDA`

```rust
pub(super) fn lambda(...) { Err(unsupported(FEATURE_LAMBDA)) }
```

Lambda lowering = closure conversion : générer fn anonyme + struct de capture pour les variables libres. Bloque : callbacks, async blocks, collection APIs fonctionnelles.

**Sous-bug** : `EscapeCollector::visit_expr` traite `Lambda` comme leaf (`axle_hir/src/visitor.rs`). Quand le codegen lambda atterrira, ajouter `captures: Vec<LocalId>` à `HirLambda` et un walker dédié — sinon `escape::promote_stack_allocations` rate les captures (bombe à retardement).

### 1.4 RTTI & `is` runtime check — ✅ shipped

**Fichiers** : `hir_codegen/rtti.rs`, `hir_codegen/allocation.rs::stamp_type_id`, `hir_codegen/decl_types.rs`.

Tout shipped end-to-end :
- **Runtime tag** : chaque `HirTypeDef::Class` voit un `__type_id : i32` slot appendé en dernier dans son struct LLVM (`decl_types::declare_all`). Les indices des fields user-visible (`HirFieldExpr.index`) restent inchangés — le slot RTTI est strictement post-pend.
- **Stamping** : `allocation::stamp_type_id` écrit `TypeId.0` dans le slot après le ctor pour `new` (Heap / Stack / Arena / Shared). Le thunk de spawn (`emit_ctor_alloc_call`) fait pareil sur le worker.
- **`x is T` lowering** : `rtti::type_check` charge le tag, calcule `{ T ∪ descendants(T) }` via `cg.indices.class_bases`, émet une chaîne `(tag == c1) || (tag == c2) || …`. LLVM-O1+ folde en switch / icmp+or. Pour `!is`, XOR avec `true`.
- **Sema** : `type_ops::type_check` peel les wrappers (`HeapOwned` / `Nullable` / `Borrow` / `ArenaRef`) sur le `against` type — `x is Dog`, `x is Dog*`, `x is Dog?` résolvent tous le même TypeId.
- **Casts** statiques (commit `f2a0fe0`) : upcast `child as Parent` Reinterpret, downcast → E0001 `downcast_needs_rtti`, unrelated → E0001 `cast_unrelated_classes`.

Sample bout-en-bout : `compile_pass/oop/is_check_runtime.axle` (exit 7 = `dog is Dog` + `dog is Animal` + `!(cat is Animal)`).

Reste hors scope §1.4 : `throw ClassCastException` sur downcast manqué — un downcast est aujourd'hui bloqué statiquement (E0001) plutôt que vérifié à l'exécution. Si la decision design évolue vers un downcast checked-at-runtime, il faudra émettre un `is` + `if (!is) throw`.

### 1.5 Match — patterns primitifs + range + or + guards + struct + null + nested bindings + exhaustivité partielle + unreachable detection

**Fichier** : `hir_codegen/match_expr.rs`

Supportés : `Wildcard`, `Binding`, `IntLiteral`, `BoolLiteral`, `CharLiteral`, `NullLiteral` (sema exige scrutinee `Nullable<T>` — sinon E0001 ; codegen lower en `is_null`), `IntRange { lo, hi, inclusive }` (lo/hi sont des `HirExpr` arbitraires — littéraux ou identifiers résolus comme locals/params au sema), `Or` (sans binding interne — sema rejette), guards `pat if expr =>`, struct pattern `Class { field: pat, … }` (sous-patterns récursifs, bindings imbriqués `Class { f: name }` autorisés, champs manquants traités comme wildcards). Sema rejette les matches non-exhaustifs avec `match_not_exhaustive` E0001 — irréfutable (`_` / unguarded `Binding`) requis pour tous les types sauf `bool`, où la couverture des deux littéraux suffit. Sema rejette aussi les arms morts après un irréfutable avec `unreachable_match_arm` E0001. Les tags `HirPattern::Unsupported` vivent dans `axle_sema::error::msg::pattern`. Tout le reste émet `HirPattern::Unsupported`.

À ajouter (ordre) :
1. Enum variant pattern (dépend de §1.2).
2. Bindings inside or-patterns (chaque branche doit binder les mêmes noms avec les mêmes types).
3. Exhaustivité étendue : couverture par ranges sur les entiers (e.g. `0..MIN | MIN..=MAX | MAX..`).

### 1.6 Exceptions — vraie stack unwinding

Couvert par roadmap **Priority 1 — Real TryCatch with LLVM landing pads**. Voir `.claude/roadmap/remaining.md` § "Priority 1".

### 1.7 Collections stdlib — split shipped côté native

**Fichier** : `axle_stdlib/native/collections.rs`

**Status** : split landed (commit suivant). Le module expose maintenant deux familles parallèles :
- `List<T>` / `Map<K, V>` / `Set<T>` — single-threaded, zero locks. Backing store `Vec<T>` / `StdHashMap` / `StdHashSet` ; `&mut self` mutators ; le défaut quand la collection ne s'échappe pas du thread d'origine.
- `ConcurrentList<T>` / `ConcurrentMap<K, V>` / `ConcurrentSet<T>` — `Arc<Mutex<…>>` shapes. `Clone` partage le storage ; chaque méthode acquiert le lock.

`ArrayList<T>` / `HashMap<T>` / `HashSet<T>` restent comme aliases vers les `Concurrent*` shapes pour préserver les call sites existants — la migration au .axle / FFI level (Phase 5 stdlib redesign) choisira par classe quel shape exposer côté user.

**Reste à faire** : raccorder les `.axle` definitions à ces impls natives via `#[axle_native]`. Aujourd'hui les bodies user lèvent toujours `UnsupportedOperationException` (commit `43e65c1`). Couvert par `refonte/stdlib_redesign.md` Phase 5.

### 1.8 Types Nullable — ✅ shipped end-to-end

**Fichier** : `axle_hir/src/ty.rs::HirType::Nullable(Box<HirType>)`

Existe en HIR. `axle_codegen/src/hir_codegen/types.rs` mappe `Nullable(_)` vers le type interne (transparent). Tout shipped :
- Opérateurs `?.` (`SafeField`) et `??` (`NullCoalesce`) bout-en-bout (lexer / parser / sema / codegen + diagnostics + samples).
- **Strict null assignability** (`assignability::nullable_absorbs`) : `null` (`Nullable(Unit)`) flue uniquement dans un slot `Nullable<T>` ; `T → Nullable<T>` widening accepté en storage / call-arg / match-arm / return ; `let p : Box = null;` rejeté E0001 ; invariant non-null-by-default appliqué sans exception (stdlib comprise, flag `permissive_null` retiré ; stubs `collections.axle` migrés vers `throw new UnsupportedOperationException(...)`).
- **`null` pattern dans `match`** : sema exige scrutinee `Nullable<T>` (sinon E0001 `null_pattern_on_non_nullable`), codegen lower en `is_null scrutinee`.
- **Smart-narrowing** : `axle_sema::hir_builder::null_scope::NullScope` + `null_propagate` propagent `if (x != null) { x.field }` ⇒ `x` proven non-null dans le frame ; bare `x.field` sur `Nullable<T>` hors frame narrowed rejeté E0001 `field_on_nullable_receiver` (hint vers `?.`, `if (x != null)`, `(x ?? fallback).field`).
- **Pointer↔null comparison** : codegen `ops::cmp` détecte `PointerValue` et émet `icmp eq/ne` via `ptrtoint i64`.

Pas d'item ouvert. La séquence `T | null` couvre la null-safety end-to-end pour les bindings `Local` / `Param`. Field reads / call results ne sont pas narrowés (purity proof requise).

### 1.9 Generics — monomorphisation

**Fichier** : `axle_ast/src/types.rs::AxleType::Named.generic_args`

Présents dans l'AST, ignorés en sema. Pas de `MonoCache`. `List<i32>` parse mais devient `List`.

**Cible** : monomorphisation à la compilation. `MonoCache : HashMap<(FunctionId, Vec<HirType>), FunctionId>` pour ne pas regénérer.

### 1.10 ImplBlock

**Fichier** : `axle_ast/src/declaration/impl_block.rs`

Parsé, pas lowered. Cible : extension de méthodes sur classes existantes ou types stdlib.

### 1.11 Async Block

**Fichier** : `hir_codegen/pending.rs::FEATURE_ASYNC_BLOCK`

`async { ... }` retourne `Unsupported`. Dépend de la closure conversion (§1.3).

### 1.12 Optimisations HIR manquantes

- **Dead store elimination au HIR** : détecter les stores dans variables jamais lues — déjà détecté en warning `unused_variable`, passer à élagage.
- **Loop strength reduction** : `for (i of 0..n) { idx = i*stride+base; ... }` → réécrire en induction variable directe.

### 1.13 Réseau & I/O stdlib

**Fichier** : `axle_stdlib/native/net.rs`

Primitives TCP / HTTP existent en handle `i32` opaque. À wrapper dans des classes Axle ergonomiques (`http.get(url)`, `json.parse(...)`).

---

## 2. Limitations silencieuses (zones grises)

6 comportements documentés "TODO / MVP / limitation" mais sans
diagnostic utilisateur, tous gated sur des features plus larges
(Generics, Lambdas, async, design Pointer/assignability). Les
entrées initialement listées comme L01 / L02 / L06 / L07 / L08 /
L09 / L13 / L16 / L17 sont fermées et retirées — voir
`docs/limitations.md` pour le référentiel narratif des shipped et
`git log --grep="(L0[0-9])"` pour les commits.

| # | Symptôme | Fichier |
|---|---|---|
| L03 | `lambda::check` ignore les hits sur generic params | `expr/lambda.rs` |
| L04 | `async_block` toujours typé `AsyncFuture<Unit>` | `expr/async_block.rs` |
| L05 | `Pointer(T)` AST → toujours `HeapOwned<T>` HIR | `types/mod.rs` |
| L10 | `stdlib_handle_classes` méthodes spawn rejetées | `concurrency/spawn.rs` |
| L11 | `Lambda` / `Import` HirCallTarget → Unsupported | `calls.rs` |
| L15 | `assignability::pointer_wrapper_compatible` accepte `T ↔ HeapOwned<T>` | `assignability.rs` |

---

## 3. Concerns techniques résiduels

### 3.1 `bounds::check_index_access` ne checke pas l'upper bound sur `Dynamic`

Couverture partielle : la branche `lo < 0` fire désormais quel
que soit `static_len` (donc `arr[-1]` est rejeté même sur un
array dynamique). Ce qui reste ouvert, c'est l'upper-bound
runtime — un `arr[i]` avec `i ∈ [0, ???]` contre un array dont
la longueur est portée par un descripteur ne peut pas se valider
statiquement. Un check runtime nécessiterait d'émettre côté
codegen une comparaison `i < arr.len` avant chaque indexation,
plus la propagation de la longueur dans `HirType::Array { size:
Dynamic }` (qui aujourd'hui n'a pas de slot len). Multi-jours.

### 3.2 ~~`MAX_LOOP_ITERS = 8` widen silencieux après cap~~ ✅ partial

Le widen reste sound. Un opt-in `AXLE_DEBUG_OWNERSHIP_FIXPOINT=1`
log désormais sur stderr quand le cap fire, en debug **et** en
release — `debug_assert!` continue de paniquer en debug par
défaut. Pas de warning user-facing systématique parce que le cap
est bénin sur les programmes réalistes ; le switch sert aux
diagnostics ciblés.

### 3.3 `flow::check_function` (ownership tracker) gated par `--check-flow-ownership` (off par défaut)

**Décision** : reste off par défaut (commit `8845521`). Le flag est
policy-driven, pas perf-driven — le fixpoint loop est déjà linear
in body size. La logique flow-sensitive E05xx demande encore plus
de samples user avant un opt-in généralisé. Re-evaluer quand les
faux-positifs documentés (loops mutant un consume) sont fixés.

### 3.4 `TypeIndices::compute` n'est pas mis en cache

`HirProgram` n'a pas de `type_indices: OnceCell<TypeIndices>`. Sema (`exception_check`) et codegen (`program_codegen::compile`) le recomputent.

**Différé.** `TypeIndices<'hir>` borrows program data — un `OnceCell<TypeIndices<'static>>` créerait un cycle d'auto-référence non-trivial. Bénéfice marginal (2 calls/compile, pas hot-path). À reconsidérer si une 3e site de calcul apparaît.

---

## 4. Priorités

### Bloquants — empêchent des patterns courants

| Feature | Effort | Impact |
|---|---|---|
| ~~Collections sans mutex (`List<T>` rapide)~~ | ✅ done côté native | Native split shipped — `.axle` wiring sur Phase 5 |
| ~~Spawn avec return type composite~~ | ✅ done | Boxed result via `axle_raw_alloc` + `axle_raw_free` ; sample `spawn_struct_return.axle` |
| Thread pool pour spawn | ~1 semaine | Concurrence scalable |

### Fort potentiel

| Feature | Effort | Impact |
|---|---|---|
| Generics monomorphisation | ~2 semaines | `List<T>`, `fn max<T>` |
| Lambdas + closure conversion | ~2 semaines | Callbacks, `async {}`, collections fonctionnelles |
| Enums avec données + match exhaustif | ~2 semaines | Algebraic data types |
| ~~Nullable smart-narrowing~~ | ✅ done | Shipped (`null_scope` + `null_propagate` + `field_on_nullable_receiver` E0001) |
| ~~RTTI + `is` runtime check~~ | ✅ done | `x is T` shipped — `__type_id` slot + `rtti::type_check` chaîne de compares (sample `is_check_runtime.axle`) |

### Améliorations qualité

| Feature | Effort | Impact |
|---|---|---|
| Match étendu (ranges, structs, enums) | ~1 semaine | Pattern matching complet |
| ImplBlock lowering | ~1 semaine | Extension de types existants |

### Séquence optimale

```
1. Generics monomorphisation       (2s — déblocage majeur)
2. Lambdas + closures              (2s — dépend de 1)
3. Enums + match complet           (2s — dépend de 2)
```

(Collections sans mutex : split native landed ; le wiring `.axle`
↔ FFI est dans la Phase 5 stdlib redesign.)

---

## 5. Résiduel cosmétique AUDIT_AXLE

Tous les items structurels du plan AUDIT_AXLE original sont
landed (1122 tests passing / 0 failed). Ne reste que ces points
optionnels, au faible ROI — à reporter ou à shipper opportuniste-
ment quand un fichier voisin est déjà touché.

### SPLIT-4 (cosmétique)

`transforms/inline_trivial.rs` (366L après BUG-6) tient dans un
seul fichier. Le plan original le voulait splitter en
`inline_trivial/{mod, substitute, tests}.rs` mais 366L reste sous
le seuil "god-file". À reporter si le fichier regrandit.

### Bugs informationnels

- ~~**BUG-9** `exception_check::is_covered` no polymorphism~~ — closed
  in commit `cd2f3f0` : `thrown_name_chain` walks the class `base`
  chain, `catch (Parent e)` couvre tout subclass. Voir
  `docs/limitations.md` §BUG-9.
- **BUG-10** `function_builder::build` `OwnershipKind::Borrowed`
  hardcodé pour `self` — pas de bug pratique, à compléter avec
  `Destructor` dans `KindTemplate`.
