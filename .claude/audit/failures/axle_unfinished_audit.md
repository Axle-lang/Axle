# Axle — Features non finies (résiduel)

> Audit profond originel élagué. Items DONE retirés : `synchronized` cleanup sur return/throw (cleanup_stack `MutexUnlock` landed dans `synchronized.rs:29-31`), `switch` codegen (`stmt.rs::lower_switch` + `build_switch`), CPU native dans `run_ir_passes`. Le reste ci-dessous est à faire.

---

## 1. Concurrence — fragments restants

**Fichiers** : `hir_codegen/concurrency.rs`

### Un thread OS par `spawn`

`spawn = pthread_create`. Pour la concurrence fine-grained (`for (i of 0..10000) spawn ...`) il faut un **thread pool + task queue**. Cible : `axle_spawn_i64` soumet au pool, ne crée pas de thread OS.

### Spawn avec return type composite

Structs / tuples ne tiennent pas dans `i64`. Boxer dans un struct résultat alloué.

### Spawn sur stdlib handle classes

`hir_codegen/concurrency.rs` retourne `unsupported(...)` pour les méthodes de `ArrayList`, `UnboundedChannel`, `AtomicInteger`. Limitation pratique majeure.

### `defer` pour `synchronized` ergonomique (déjà implémenté via cleanup_stack — laissé pour info)

`synchronized` emit déjà l'unlock via `Cleanup::MutexUnlock`. Si Axle gagne un `defer` user-facing un jour, l'aligner sur le même mécanisme.

---

## 2. Enums avec données

**État** : AST complet (`axle_ast/src/declaration/enum_decl.rs` avec `EnumVariant.fields`), aucun `HirTypeDef::Enum` dans `axle_hir`, aucun codegen. Les enums parsent sans erreur et disparaissent silencieusement.

**Cible** : `HirTypeDef::Enum { variants }` + tag `i32` discriminant + payload union, codegen via struct `{ tag, payload }`, sema vérification d'exhaustivité.

---

## 3. Lambdas / Closures

**Fichier** : `hir_codegen/pending.rs::FEATURE_LAMBDA`

```rust
pub(super) fn lambda(...) { Err(unsupported(FEATURE_LAMBDA)) }
```

Lambda lowering = closure conversion : générer fn anonyme + struct de capture pour les variables libres. Bloque : callbacks, async blocks, collection APIs fonctionnelles.

**Sous-bug** : `EscapeCollector::visit_expr` traite `Lambda` comme leaf (`axle_hir/src/visitor.rs:201-216`). Quand le codegen lambda atterrira, ajouter `captures: Vec<LocalId>` à `HirLambda` et un walker dédié.

---

## 4. RTTI & Downcast

**Fichier** : `hir_codegen/casts.rs::CastKind::Downcast`, `hir_codegen/pending.rs::FEATURE_IS_CHECK`

`x is Animal` et `x as Dog` (downcast) → `Unsupported`. Cible : tag `__type_id: i32` en premier champ de chaque struct LLVM, comparaison runtime, throw `ClassCastException` si miss.

---

## 5. Match — patterns primitifs seulement

**Fichier** : `hir_codegen/match_expr.rs`

Supportés : `Wildcard`, `Binding`, `IntLiteral`, `BoolLiteral`, `CharLiteral`. Tout le reste émet `HirPattern::Unsupported`.

À ajouter (ordre) :
1. Range pattern `0..10` → `icmp sge + slt`.
2. Struct pattern `Point { x: 0 }` → GEP + comparaisons par champ.
3. Enum variant pattern (dépend de §2).
4. Guard pattern `n if n > 0`.
5. Sema : vérification d'exhaustivité.

---

## 6. Exceptions — vraie stack unwinding

Couvert par roadmap **Priority 1 — Real TryCatch with LLVM landing pads**. Voir `.claude/roadmap/remaining.md` § "Priority 1".

---

## 7. Collections stdlib — overhead mémoire massif

**Fichier** : `axle_stdlib/native/collections.rs`

`ArrayList<T>` = `Arc<Mutex<Vec<T>>>`. Chaque op acquiert un mutex → ~10-20× plus lent qu'un tableau Axle pour usage single-thread.

**Cible** : deux types distincts.
- `List<T>` : `Vec<T>` sans mutex, alloué sur le heap Axle.
- `ConcurrentList<T>` : version mutex-protected.

---

## 8. Types Nullable

**Fichier** : `axle_hir/src/ty.rs::HirType::Nullable(Box<HirType>)`

Existe en HIR, mais codegen ne le traite pas. `is_pointer_like` (`casts.rs`) ne le liste pas. Sema crée `Nullable` pour `null` (`literals.rs:86-91`) mais aucun walker ne le propage.

**Cible** : codegen Nullable + opérateurs `?.` / `??` + smart-narrowing dans le sema (`if (x != null) { x.field }` → x non-null dans le bloc).

---

## 9. Generics — monomorphisation

**Fichier** : `axle_ast/src/types.rs::AxleType::Named.generic_args`

Présents dans l'AST, ignorés en sema. Pas de `MonoCache`. `List<i32>` parse mais devient `List`.

**Cible** : monomorphisation à la compilation. `MonoCache : HashMap<(FunctionId, Vec<HirType>), FunctionId>` pour ne pas regénérer.

---

## 10. ImplBlock

**Fichier** : `axle_ast/src/declaration/impl_block.rs`

Parsé, pas lowered. Cible : extension de méthodes sur classes existantes ou types stdlib.

---

## 11. Async Block

**Fichier** : `hir_codegen/pending.rs::FEATURE_ASYNC_BLOCK`

`async { ... }` retourne `Unsupported`. Dépend de la closure conversion (§3).

---

## 12. Optimisations HIR manquantes

### Constant folding au sema

`2 + 3` génère un `add` LLVM à O0. `eval_const_expr` dans le sema pour expressions purement littérales éliminerait du bruit IR.

### `alwaysinline` sur fonctions triviales

Sema connaît la taille des fonctions. Ajouter automatiquement l'attribut LLVM `alwaysinline` sur les fonctions à 1 statement (`function_is_trivial`).

### Dead store elimination au HIR

Détecter les stores dans variables jamais lues — déjà détecté en warning `unused_variable`, passer à élagage.

### Loop strength reduction

`for (i of 0..n) { idx = i*stride+base; ... }` → réécrire en induction variable directe.

---

## 13. Réseau & I/O stdlib

**Fichier** : `axle_stdlib/native/net.rs`

Primitives TCP / HTTP existent en handle `i32` opaque. À wrapper dans des classes Axle ergonomiques (`http.get(url)`, `json.parse(...)`).

---

## Priorités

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
| Constant folding au sema | ~2 jours | O0 plus propre |
| `alwaysinline` sur fonctions triviales | ~1h | Inlining garanti à O0 |
| Match étendu (ranges, structs, enums) | ~1 semaine | Pattern matching complet |
| ImplBlock lowering | ~1 semaine | Extension de types existants |

### Séquence optimale

```
1. Collections sans mutex      (1j)
2. Generics monomorphisation   (2s — déblocage majeur)
3. Lambdas + closures          (2s — dépend de 2)
4. Enums + match complet       (2s — dépend de 3)
5. Nullable                    (1s — dépend de 2)
```
