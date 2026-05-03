# Axle — Features non finies & limitations résiduelles

> Items non couverts par `AUDIT_AXLE.md` (qui traite bugs, dups, splits structurels).
> Ce doc liste les **features manquantes** et les **limitations silencieuses** documentées mais sans diagnostic.

---

## Sommaire

1. [Features manquantes](#1-features-manquantes)
2. [Limitations silencieuses (zones grises)](#2-limitations-silencieuses-zones-grises)
3. [Concerns techniques résiduels](#3-concerns-techniques-résiduels)
4. [Priorités](#4-priorités)

---

## 1. Features manquantes

### 1.1 Concurrence — fragments restants

**Fichiers** : `hir_codegen/concurrency.rs`

- **Un thread OS par `spawn`** : `spawn = pthread_create`. Pour la concurrence fine-grained (`for (i of 0..10000) spawn ...`) il faut un **thread pool + task queue**. Cible : `axle_spawn_i64` soumet au pool.
- **Spawn avec return type composite** : structs / tuples ne tiennent pas dans `i64`. Boxer dans un struct résultat alloué.
- **Spawn sur stdlib handle classes** : `concurrency.rs` retourne `unsupported(...)` pour les méthodes de `ArrayList`, `UnboundedChannel`, `AtomicInteger`. Limitation pratique majeure.

### 1.2 Enums avec données

**État** : AST complet (`axle_ast/src/declaration/enum_decl.rs` avec `EnumVariant.fields`), aucun `HirTypeDef::Enum` dans `axle_hir`, aucun codegen. Les enums parsent sans erreur et disparaissent silencieusement.

**Cible** : `HirTypeDef::Enum { variants }` + tag `i32` discriminant + payload union, codegen via struct `{ tag, payload }`, sema vérification d'exhaustivité.

### 1.3 Lambdas / Closures

**Fichier** : `hir_codegen/pending.rs::FEATURE_LAMBDA`

```rust
pub(super) fn lambda(...) { Err(unsupported(FEATURE_LAMBDA)) }
```

Lambda lowering = closure conversion : générer fn anonyme + struct de capture pour les variables libres. Bloque : callbacks, async blocks, collection APIs fonctionnelles.

**Sous-bug** : `EscapeCollector::visit_expr` traite `Lambda` comme leaf (`axle_hir/src/visitor.rs`). Quand le codegen lambda atterrira, ajouter `captures: Vec<LocalId>` à `HirLambda` et un walker dédié — sinon `escape::promote_stack_allocations` rate les captures (bombe à retardement).

### 1.4 RTTI & Downcast

**Fichiers** : `hir_codegen/casts.rs::CastKind::Downcast`, `hir_codegen/pending.rs::FEATURE_IS_CHECK`

`x is Animal` et `x as Dog` (downcast) → `Unsupported`. Cible : tag `__type_id: i32` en premier champ de chaque struct LLVM, comparaison runtime, throw `ClassCastException` si miss.

### 1.5 Match — patterns primitifs seulement

**Fichier** : `hir_codegen/match_expr.rs`

Supportés : `Wildcard`, `Binding`, `IntLiteral`, `BoolLiteral`, `CharLiteral`. Tout le reste émet `HirPattern::Unsupported`.

À ajouter (ordre) :
1. Range pattern `0..10` → `icmp sge + slt`.
2. Struct pattern `Point { x: 0 }` → GEP + comparaisons par champ.
3. Enum variant pattern (dépend de §1.2).
4. Guard pattern `n if n > 0`.
5. Sema : vérification d'exhaustivité.

### 1.6 Exceptions — vraie stack unwinding

Couvert par roadmap **Priority 1 — Real TryCatch with LLVM landing pads**. Voir `.claude/roadmap/remaining.md` § "Priority 1".

### 1.7 Collections stdlib — overhead mémoire massif

**Fichier** : `axle_stdlib/native/collections.rs`

`ArrayList<T>` = `Arc<Mutex<Vec<T>>>`. Chaque op acquiert un mutex → ~10-20× plus lent qu'un tableau Axle pour usage single-thread.

**Cible** : deux types distincts.
- `List<T>` : `Vec<T>` sans mutex, alloué sur le heap Axle.
- `ConcurrentList<T>` : version mutex-protected.

### 1.8 Types Nullable

**Fichier** : `axle_hir/src/ty.rs::HirType::Nullable(Box<HirType>)`

Existe en HIR. `axle_codegen/src/hir_codegen/types.rs` mappe `Nullable(_)` vers le type interne (transparent), mais les opérateurs `?.` / `??` ne sont pas implémentés et le sema ne fait pas de smart-narrowing.

**Cible** : opérateurs `?.` / `??` + smart-narrowing dans le sema (`if (x != null) { x.field }` → x non-null dans le bloc).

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

15 comportements documentés "TODO / MVP / limitation" mais sans diagnostic utilisateur — 7 fermés (L02, L06, L07, L09, L13, L16, L17), 8 restants gated sur des features plus larges (Generics, Lambdas, RTTI, async, design Pointer/assignability). À soit documenter dans `docs/limitations.md`, soit transformer en diagnostics.

| # | Symptôme | Fichier |
|---|---|---|
| L01 | `is_covered` (E0005) basé sur le nom seul, pas l'inheritance | `exception_check.rs` |
| ~~L02~~ | ~~`type_name` ne peel pas `Nullable` pour exception types~~ ✅ shipped | `exception_check.rs` |
| L03 | `lambda::check` ignore les hits sur generic params | `expr/lambda.rs` |
| L04 | `async_block` toujours typé `AsyncFuture<Unit>` | `expr/async_block.rs` |
| L05 | `Pointer(T)` AST → toujours `HeapOwned<T>` HIR | `types/mod.rs` |
| ~~L06~~ | ~~`try_resources` ne push pas `current_locals`~~ ✅ shipped | `stmt/exceptions.rs` |
| ~~L07~~ | ~~`super_call` aucune vérif d'être dans méthode/ctor classe enfant~~ ✅ shipped | `stmt/misc.rs` |
| L08 | `Downcast` rejeté codegen, mais sema émet `Reinterpret` | `casts.rs` |
| ~~L09~~ | ~~`pending::range_binary` pas optimisé pour const~~ ✅ shipped | `stubs.rs` |
| L10 | `stdlib_handle_classes` méthodes spawn rejetées | `concurrency/spawn.rs` |
| L11 | `Lambda` / `Import` HirCallTarget → Unsupported | `calls.rs` |
| ~~L13~~ | ~~`match_expr::Binding` alloca pas cleanup post-arm~~ ✅ shipped | `match_expr.rs` |
| L15 | `assignability::pointer_wrapper_compatible` accepte `T ↔ HeapOwned<T>` | `assignability.rs` |
| ~~L16~~ | ~~`free` (stmt/misc) — aucune vérif type pointer-like~~ ✅ shipped | `stmt/misc.rs` |
| ~~L17~~ | ~~`inc_dec` accepte n'importe quel type (pas de check numérique)~~ ✅ shipped | `expr/assignment.rs` |

---

## 3. Concerns techniques résiduels

### 3.1 `panic!()` en chemin de prod sema (~79 occurrences / 29 fichiers)

Les vrais invariants HIR doivent remonter comme `internal_err` typé. Les vrais bugs structurels restent en `panic!()` documenté. Audit ligne-à-ligne nécessaire — split en ≥ 2 batches (escape + expr/access + expr/calls d'abord).

### 3.2 `bounds::check_index_access` ignore les receveurs `Dynamic`

Aucune diag pour les array dynamiques out-of-range. Cible : étendre `check_index_access` pour produire un warning ou un check runtime quand le receveur est `Dynamic`.

### 3.3 `MAX_LOOP_ITERS = 8` widen silencieux après cap

Sound mais aucune diag quand le fixpoint loop-body atteint la limite. Cible : émettre un warning user-facing ou au moins un log debug quand le widen kick in.

### 3.4 `flow::check_function` (ownership tracker) gated par `--check-flow-ownership` (off par défaut)

La logique flow-sensitive E05xx ne tourne pas en CI utilisateur. Décision à prendre : activer par défaut, ou intégrer dans `-O*` flags, ou retirer le flag.

### 3.5 `TypeIndices::compute` n'est pas mis en cache

`HirProgram` n'a pas de `type_indices: OnceCell<TypeIndices>`. Sema (`exception_check`) et codegen (`program_codegen::compile`) le recomputent.

**Différé.** `TypeIndices<'hir>` borrows program data — un `OnceCell<TypeIndices<'static>>` créerait un cycle d'auto-référence non-trivial. Bénéfice marginal (2 calls/compile, pas hot-path). À reconsidérer si une 3e site de calcul apparaît.

### 3.6 ~~macOS triples potentiellement obsolètes~~ ✅ shipped (commit `a9a69f1`)

Bumpé de `x86_64-apple-macosx10.7.0` / `aarch64-apple-macosx11.0.0` (Lion 2011 / Big Sur 2020) vers `x86_64-apple-darwin` / `aarch64-apple-darwin` — le linker pick le SDK default plutôt qu'un baseline incompatible avec libc++ LLVM 18.

---

## 4. Priorités

### Bloquants — empêchent des patterns courants

| Feature | Effort | Impact |
|---|---|---|
| Collections sans mutex (`List<T>` rapide) | ~1 jour | Perf collections ×10-20 |
| Spawn avec return type composite | ~2 jours | `spawn fn_retournant_objet()` |
| Thread pool pour spawn | ~1 semaine | Concurrence scalable |

### Fort potentiel

| Feature | Effort | Impact |
|---|---|---|
| Generics monomorphisation | ~2 semaines | `List<T>`, `fn max<T>` |
| Lambdas + closure conversion | ~2 semaines | Callbacks, `async {}`, collections fonctionnelles |
| Enums avec données + match exhaustif | ~2 semaines | Algebraic data types |
| Nullable + `?.` / `??` | ~1 semaine | Null-safety |
| RTTI + downcast | ~1 semaine | `x is T`, `x as T` sûrs |

### Améliorations qualité

| Feature | Effort | Impact |
|---|---|---|
| `panic!()` → `Result` (§3.1) | ~2 jours | Robustesse prod |
| Match étendu (ranges, structs, enums) | ~1 semaine | Pattern matching complet |
| ImplBlock lowering | ~1 semaine | Extension de types existants |
| Limitations silencieuses (§2 L01-L17) → diagnostics | ~3 jours | UX correctness |

### Séquence optimale

```
1. Collections sans mutex      (1j)
2. panic!() → Result           (2j — robustesse avant nouvelles features)
3. Generics monomorphisation   (2s — déblocage majeur)
4. Lambdas + closures          (2s — dépend de 3)
5. Enums + match complet       (2s — dépend de 4)
6. Nullable                    (1s — dépend de 3)
```
