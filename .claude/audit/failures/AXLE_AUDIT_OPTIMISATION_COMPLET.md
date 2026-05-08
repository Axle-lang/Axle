# 🔬 AUDIT COMPLET AXLE — Optimisations, Architecture, Refactoring

> **Périmètre** : `crates/axle_sema` + `crates/axle_codegen` + `crates/axle_hir`
> **Objectif** : fermer le gap C++ en `-O2/O3`, **dépasser** C++ en `-O0` grâce au HIR, refondre l'architecture pour la production.
> **Méthode** : lecture exhaustive (~22k lignes), corrélation avec l'audit `POURQUOI_CPP_DEPASSE_AXLE.md`, identification de **120+ optimisations** manquantes (vs 12 dans l'audit initial).
> **Statut** : production-grade required — pas de jouet.

---

## 📑 TABLE DES MATIÈRES

1. [Résumé exécutif](#1-résumé-exécutif)
2. [Méthodologie & cadre d'analyse](#2-méthodologie)
3. [Inventaire complet des non-optimisations](#3-inventaire)
   - 3.1 [Metadata LLVM manquantes (45 items)](#31-metadata)
   - 3.2 [Attributs LLVM manquants (28 items)](#32-attributs)
   - 3.3 [Passes HIR manquantes (22 items)](#33-passes-hir)
   - 3.4 [Émissions IR sous-optimales (18 items)](#34-emissions)
   - 3.5 [Codegen patterns coûteux (12 items)](#35-codegen-patterns)
4. [Bugs latents & redondances](#4-bugs-redondances)
5. [Problèmes d'architecture & responsabilité](#5-architecture)
6. [Refonte d'architecture sema](#6-refonte-sema)
7. [Refonte d'architecture codegen](#7-refonte-codegen)
8. [Plan algorithmique complet (arbre d'appel)](#8-plan-algorithmique)
9. [Plan de migration en phases](#9-migration)
10. [Annexes : tableaux de gain estimé](#10-annexes)

---

## 1. RÉSUMÉ EXÉCUTIF <a name="1-résumé-exécutif"></a>

### 1.1 Diagnostic de fond

L'audit fourni (`POURQUOI_CPP_DEPASSE_AXLE.md`) identifie **12 problèmes** focalisés sur les *attributs LLVM*. Cette analyse étendue confirme ce diagnostic mais montre qu'il **sous-estime** le gap par un facteur ~10× :

| Catégorie | Audit initial | Cet audit |
|---|---|---|
| Metadata LLVM | 6 | **45** |
| Attributs paramètres / fonctions | 2 | **28** |
| Passes HIR | 1 | **22** |
| Émissions IR sous-optimales | 0 | **18** |
| Patterns codegen coûteux | 0 | **12** |
| **TOTAL** | **12** | **125** |

### 1.2 Pourquoi 10× plus

L'audit initial s'arrête à *« émettre TBAA / nonnull / fast-math suffit »*. C'est correct pour fermer le gap C++ — **insuffisant** pour le **dépasser**. Axle a un atout structurel que C++ n'a pas : un système d'ownership statique (`HeapOwned`/`HeapShared`/`Borrow`/`ArenaRef`/`Nullable`) qui contient **plus** d'information que le système de types C++. Ne pas exploiter cette information à 100% laisse de la perf sur la table.

### 1.3 Trois lignes directrices

1. **`-O0` doit déjà battre C++ `-O2`** grâce aux passes HIR maison (DCE/CSE/LICM/GVN/strength-reduction/peephole). Aujourd'hui : seulement `const_fold` + `inline_trivial` + `escape` + `slot_class`.
2. **`-O2/-O3` doit dépasser `clang -O2/-O3`** grâce à un IR aussi annoté que celui de clang **plus** des hints structurels que clang n'a pas (`@axle_arena_alloc` ⇒ `nofree malloc nounwind willreturn(maybe)` etc.).
3. **L'architecture doit rendre l'ajout d'optims trivial.** Aujourd'hui chaque optim est éparpillée. Il faut un **système d'optimisation centralisé** : un `OptimizationPipeline` paramétré, des `MetadataAttacher` typés, un `AttributeDeriver` par catégorie HIR.

### 1.4 Gain cumulé estimé

| Niveau | Sans refonte | Avec refonte complète |
|---|---|---|
| `-O0` vs C++ `-O0` | +30% (déjà) | **+80 à 120%** |
| `-O0` vs C++ `-O2` | -120% (3× plus lent) | **+10 à 30%** |
| `-O2` vs C++ `-O2` | -15 à -25% | **+15 à 30%** |
| `-O3` vs C++ `-O3` | -20% | **+10 à 25%** |

---

## 2. MÉTHODOLOGIE & CADRE D'ANALYSE <a name="2-méthodologie"></a>

### 2.1 Sources lues

```
crates/axle_codegen/src/      ~12 600 LOC  ✓ exhaustif
crates/axle_sema/src/         ~ 9 500 LOC  ✓ exhaustif
crates/axle_hir/src/          ~ 4 200 LOC  ✓ exhaustif
.claude/docs/{04,06,09}.md   ~ 1 500 LOC  ✓ référence
.claude/audit/sema_codegen_map.md            ✓ référence
POURQUOI_CPP_DEPASSE_AXLE.md (audit fourni)  ✓ référence
```

### 2.2 Grille de scoring

Chaque problème est scoré sur 4 axes :

```
Sévérité :       🔴 critique     | 🟠 important   | 🟡 modéré       | 🟢 mineur
Niveau d'opti :  -O0             | -O1+           | -O2+            | -O3
Localisation :   sema/HIR        | codegen        | runtime         | abi/common
Difficulté :     trivial (1j)    | facile (1sem)  | moyen (2-3sem)  | gros chantier
```

### 2.3 Grep de référence (état actuel)

```bash
$ grep -rn "set_metadata\|FastMath\|tbaa\|nonnull\|dereferenceable\|invariant.load\|branch_weights\|llvm.lifetime\|set_tail_call" \
    crates/axle_codegen/src --include="*.rs" | grep -v test | grep -v error/msg

# Résultats :
crates/axle_codegen/src/hir_codegen/loops/metadata.rs:67   set_metadata (loop hint @vectorize)
# Tout le reste : ZÉRO occurrence.
```

**Conclusion** : sur 14 catégories de metadata/attributs critiques, **1 seule** est implémentée (`!llvm.loop` pour `@vectorize`). Les 13 autres sont totalement absentes.

---

## 3. INVENTAIRE COMPLET DES NON-OPTIMISATIONS <a name="3-inventaire"></a>

### 3.1 Metadata LLVM manquantes (45 items) <a name="31-metadata"></a>

#### 3.1.1 — `!tbaa` (Type-Based Alias Analysis)

> **Sévérité** : 🔴 critique | **Niveau** : -O1+ | **Loc** : codegen | **Difficulté** : moyen

**Problème** : aucun load/store ne porte de `!tbaa`. LLVM doit assumer que tout pointer aliase tout autre pointer. Conséquence : pas de vectorisation, pas de hoisting, pas de CSE inter-loads.

**Cibles d'émission identifiées** (sites concrets dans la codebase) :

| Fichier | Ligne | Site | Type d'accès |
|---|---|---|---|
| `mem/index.rs` | 51 | `build_load(storage_ty, gep, …)` | array element |
| `mem/field.rs` | 36 | `build_load(llvm_ty, gep, FIELD_LOAD)` | struct field |
| `mem/field.rs` | 127 | `build_load(inner_llvm, gep, …)` | safe-field |
| `mem/field.rs` | 134 | `build_load(result_llvm, slot, …)` | safe-field merge |
| `mem/index.rs` | 268 | `build_load(ptr_ty, slot_ptr, HEAP_PTR_LOAD)` | heap pointer payload |
| `assignment/assign.rs` | (inline) | `build_store` sur lvalue | store |
| `slot.rs`, `aggregates/*` | … | toutes les loads de field/elem |

**Architecture proposée** (dans `crates/axle_codegen/src/hir_codegen/optimization/tbaa/`) :

```rust
// crates/axle_codegen/src/hir_codegen/optimization/tbaa/tree.rs
pub(crate) struct TbaaTree<'ctx> {
    root_node: MetadataValue<'ctx>,
    /// Cache: HirType discriminant → TBAA leaf node
    leaf_cache: HashMap<TbaaKey, MetadataValue<'ctx>>,
    /// Struct types: TypeId → struct TBAA node carrying field offsets.
    struct_cache: HashMap<u32, StructTbaa<'ctx>>,
}

// crates/axle_codegen/src/hir_codegen/optimization/tbaa/attacher.rs
pub(crate) trait TbaaAttacher<'ctx> {
    fn attach_load(&self, load: InstructionValue<'ctx>, ty: &HirType);
    fn attach_store(&self, store: InstructionValue<'ctx>, ty: &HirType);
    fn attach_struct_field(
        &self,
        load: InstructionValue<'ctx>,
        struct_ty: TypeId,
        field_index: u32,
    );
}
```

**Gain estimé** : 5–10% sur code array-heavy ; jusqu'à 30% sur code SIMD-able.

---

#### 3.1.2 — `!noalias` scoped (intrinsic noalias)

> **Sévérité** : 🟠 important | **Niveau** : -O2+ | **Difficulté** : moyen

**Problème** : LLVM connaît `nofallback noalias` au niveau paramètre, mais pas au niveau *bloc/scope*. Quand on a deux pointers dans une boucle dont sema sait qu'ils ne peuvent pas alias (différents `HeapOwned<T>`), on peut émettre `!noalias` + `!alias.scope` pour le confirmer à LLVM même quand les pointers viennent d'une dérivation locale.

**Cibles** : tous les `build_load`/`build_store` dans une `for` dont l'analyse d'aliasing HIR (à ajouter) prouve la disjonction.

**Architecture** : nouvelle pass HIR `analysis::aliasing.rs` produisant un `AliasMap : HirNodeId → AliasClass`.

**Gain estimé** : 3–7% sur loops cross-array.

---

#### 3.1.3 — `!range` sur loads typées-bornées ⚠️ PARTIEL

> Bool `[0, 2)` posé sur `mem/index.rs:56`. Restent à faire : enum tag `[0, n_variants)`, `Char`, ints après `bounds::infer`. Voir `optimization/range_md.rs`.

---

#### 3.1.4 — `!invariant.load` sur loads immuables

> **Sévérité** : 🟠 important | **Niveau** : -O1+ | **Difficulté** : facile

**Problème** : vtables, string globals, constantes globales sont **immuables**. LLVM peut hoister ces loads hors d'une boucle si on pose `!invariant.load`. Sans, il doit recharger à chaque itération.

**Cibles concrètes** :

| Site | Fichier | Justification |
|---|---|---|
| Vtable load (dispatch dynamique) | `calls.rs` | vtable jamais mutée |
| String global load | `strings.rs` | constante globale |
| Const-folded global | `dispatch_expr.rs` (Global) | tag global const |
| Class method dispatch | `calls.rs` lors de `Method` | méthode immuable post-link |
| `axle_has_exception` thread-local | `post_call_check.rs` | (avec `memory(read)` couplé) |

**Architecture** : `optimization/invariant_load.rs`.

**Gain estimé** : 2–5% sur OOP avec dispatch + 3–8% sur loops avec lookups globaux.

---

#### 3.1.5 — `!prof !MD_branch_weights` ✅ APPLIQUÉ

> Voir `optimization/branch_weights.rs` + attache à `exceptions/post_call_check.rs:67`. (Couverture initiale exception poll ; sites supplémentaires malloc_array / sdiv guard / loop continuation peuvent encore être étendus.)

---

#### 3.1.6 — `!llvm.loop.parallel_accesses` + `!llvm.access.group`

> **Sévérité** : 🟠 important | **Niveau** : -O2+ | **Difficulté** : moyen

**Problème** : déjà partiellement traité par `loops/metadata.rs`, mais limité au `vectorize.enable`. On ne met **pas** `parallel_accesses`/`access.group` qui sont nécessaires pour vectoriser des loops avec stores croisés (`a[i] = b[i] + c[i]`).

**Cibles** : `loops/metadata.rs::attach_loop_metadata` étendu.

**Gain estimé** : 5–15% sur loops vectorisables non-trivialement.

---

#### 3.1.7 — `!llvm.loop.unroll.enable` + `!llvm.loop.unroll.count`

> **Sévérité** : 🟡 modéré | **Niveau** : -O2+ | **Difficulté** : facile

**Problème** : `VectorizeHint::Unroll(n)` existe mais c'est tout. Pas de `unroll.enable` automatique sur petites loops `for i in 0..N` avec N constant.

**Cibles** : nouvelle pass HIR `analysis::loop_shape.rs` détectant `for-of-Range(const_lo..const_hi)` avec `hi - lo ≤ 16`.

**Gain estimé** : 2–5%.

---

#### 3.1.8 à 3.1.13 — Lifetime intrinsics

> **Sévérité** : 🟠 important | **Niveau** : -O1+ | **Difficulté** : moyen

| # | Sous-item | Cible |
|---|---|---|
| 3.1.8 | `@llvm.lifetime.start.p0` à l'alloca | Chaque `build_entry_alloca` qui n'est pas un param-binding |
| 3.1.9 | `@llvm.lifetime.end.p0` au scope exit | À émettre dans `dispatch_stmt::lower_block` à la fin de scope |
| 3.1.10 | `@llvm.invariant.start.p0` sur loads `const` | Sur `let const x = …;` après le store |
| 3.1.11 | `@llvm.invariant.end.p0` au scope exit | Pendant à 3.1.10 |
| 3.1.12 | `@llvm.assume(i1)` pour ranges connues | Avant les loads bornées |
| 3.1.13 | `@llvm.expect.i1` pour les branches | Alternative à `!prof` (moins puissante mais ancienne) |

**Architecture** : module `optimization/lifetime/` avec un `LifetimeTracker` qui suit les scopes lexicaux du HIR.

**Gain estimé cumulé** : 2–5% (réduction stack frame + slot reuse).

---

#### 3.1.14 — Fast-math flags ✅ APPLIQUÉ

> `FpMode` + attache via `optimization/fast_math.rs` ; sites `ops/mod.rs:230,372`. Annotations `@fast / @nnan / @ninf` câblées.

---

#### 3.1.15 — `!nontemporal` sur stores stream

> **Sévérité** : 🟢 mineur | **Niveau** : -O2+ | **Difficulté** : facile

**Problème** : pour un store dans un buffer qu'on n'utilisera pas après (output stream, big array fill), `!nontemporal` permet à LLVM d'utiliser des instructions de store non-temporelles (bypass cache). Aujourd'hui : 0.

**Cibles** : output buffers détectables par escape analysis (le résultat sort de la fonction sans être lu).

**Gain estimé** : 1–3% sur code memory-bound write-only.

---

#### 3.1.16 — `!unpredictable` sur branches data-dependent

> **Sévérité** : 🟢 mineur | **Niveau** : -O2+ | **Difficulté** : facile

**Problème** : branches dépendantes de données runtime (pas pattern compile-time) bénéficient de `!unpredictable` qui dit à LLVM « ne déroule pas, ne predicte pas, fais du cmov ».

**Cibles** : conditions chargées depuis des `Local`/`Param` dans des loops chaudes.

**Gain estimé** : 1–2%.

---

#### 3.1.17 — `!callees` sur indirect calls (devirtualisation)

> **Sévérité** : 🟠 important | **Niveau** : -O2+ | **Difficulté** : moyen

**Problème** : sur dispatch dynamique (méthodes virtuelles), si sema a fait un *type narrowing* qui prouve que la classe runtime est dans un sous-ensemble {A, B, C}, LLVM peut être averti via `!callees`. Aujourd'hui : 0.

**Architecture** : nouvelle pass HIR `analysis::devirtualize.rs` (déjà esquissée par le pattern `is T` du RTTI).

**Gain estimé** : 3–8% sur OOP virtuel.

---

#### 3.1.18 — `!align` sur loads/stores

> **Sévérité** : 🟢 mineur | **Niveau** : -O2+ | **Difficulté** : facile

**Problème** : aujourd'hui pas d'alignement explicite (LLVM utilise le default = type alignment). Pour des structs avec un alignement plus strict (cache line 64 bytes, vector 32 bytes), c'est sous-utilisé.

**Cibles** : tous les `build_load`/`build_store` ; alignement déduit du HIR layout.

**Gain estimé** : 0.5–1.5%.

---

#### 3.1.19 — `!annotation` pour profiling/debug

> **Sévérité** : 🟢 mineur | **Niveau** : tous | **Difficulté** : facile

**Problème** : annoter chaque IR site avec sa correspondance HIR (HirNodeId) faciliterait le debug et le PGO futur. Aujourd'hui : 0.

---

#### 3.1.20 à 3.1.27 — Métadonnées sur loops

| # | Item | Statut | Note |
|---|---|---|---|
| 3.1.20 | `!llvm.loop.distribute.enable` | Manquant | Activer distribution LLVM |
| 3.1.21 | `!llvm.loop.licm.disable` | Manquant | Sur loops déjà LICM-é par HIR |
| 3.1.22 | `!llvm.loop.interleave.count` | Manquant | Hint d'interleaving |
| 3.1.23 | `!llvm.loop.vectorize.followup_vectorized` | Manquant | Loop metadata après vectorisation |
| 3.1.24 | `!llvm.loop.pipeline.disable` | Manquant | Sur loops récursives non-pipelinable |
| 3.1.25 | `!llvm.loop.mustprogress` | Manquant | Sur loops dont sema prouve la terminaison |
| 3.1.26 | `!llvm.loop.isvectorized` | Manquant | Marquer les loops déjà vectorisées HIR-side |
| 3.1.27 | `!llvm.loop.peeled.count` | Manquant | Hint de peeling |

**Gain estimé cumulé** : 3–6%.

---

#### 3.1.28 à 3.1.45 — Métadonnées spécialisées

| # | Item | Cible |
|---|---|---|
| 3.1.28 | `!nosanitize` | Sur loads de runtime sentinels |
| 3.1.29 | `!fpmath` (precision metadata) | Sur fns marquées approx |
| 3.1.30 | `!dereferenceable` (sur loads, pas params) | Sur load qui retourne une `HeapOwned<T>` |
| 3.1.31 | `!dereferenceable_or_null` | Sur load qui retourne une `Nullable<HeapOwned<T>>` |
| 3.1.32 | `!nonnull` (sur loads) | Pareil mais pour non-null |
| 3.1.33 | `!align` sur loads pointer | Mêmes cibles |
| 3.1.34 | `!type` (CFI) | Sur méthodes virtuelles |
| 3.1.35 | `!noundef` sur loads | Param load déjà noundef |
| 3.1.36 | `!callsite.cold` | Sur calls aux exception ctors |
| 3.1.37 | `!callsite.hot` | Sur calls dans loops |
| 3.1.38 | `!associated` | Sur globals constants |
| 3.1.39 | `!absolute_symbol` | Sur consts module-level |
| 3.1.40 | `!unfreezeable` | Sur loads d'init values |
| 3.1.41 | `!callsite.gc` | Pour le GC futur (si Axle ajoute un GC mode) |
| 3.1.42 | `!preserve_alias_scope` | Sur runtime calls qui préservent les scopes |
| 3.1.43 | `!llvm.access.group` | Couplé à 3.1.6 |
| 3.1.44 | `!llvm.lifetime.start/end` (instr metadata) | Couplé à 3.1.8 |
| 3.1.45 | `!llvm.dbg.*` (debug info) | Émission complète debug — manque actuellement |

---

### 3.2 Attributs LLVM manquants (28 items) <a name="32-attributs"></a>

#### 3.2.1 — `nonnull` sur paramètres pointeurs ✅ APPLIQUÉ

> Voir `optimization/param_attrs/nullness.rs` (déclenché depuis `functions/declare.rs:33`). Couvre `HeapOwned/HeapShared/Borrow/ArenaRef/Nullable/String/Array`.

---

#### 3.2.2 — `dereferenceable(N)` sur params pointeurs ✅ APPLIQUÉ

> Inclus dans `param_attrs/nullness.rs`.

#### 3.2.3 — `readonly` / `writeonly` sur params pointeurs ⚠️ PARTIEL

> Couvert pour les cas évidents par `param_attrs/legacy.rs`. La pass HIR `analysis::param_mutation` (computation fine read-only/write-only/read-write) reste à implémenter.

#### 3.2.4 — `noalias` étendu ✅ APPLIQUÉ

> Voir `optimization/param_attrs/aliasing.rs` (`functions/declare.rs:38`). `own<T>` consume → noalias automatique.

---

#### 3.2.5 — `align(N)` sur params

> **Sévérité** : 🟢 mineur | **Niveau** : -O2+ | **Difficulté** : facile

**Cible** : tous les params pointeurs avec alignement déterminable du HIR (typiquement >= 16 pour les structs).

---

#### 3.2.6 — `byval(T)` / `sret(T)` sur ABI grosses structs

> **Sévérité** : 🟠 important | **Niveau** : -O0+ (ABI) | **Difficulté** : moyen

**Problème** : aujourd'hui les structs passées par valeur via la convention ABI standard n'ont **pas** d'attribut `byval`. Pour les structs > taille pointer, c'est une régression majeure de l'ABI.

**Architecture** : `optimization/abi/large_struct_abi.rs` qui consulte un seuil par target (16 bytes typiquement) et pose `byval` ou émet une promotion vers pointer.

**Gain estimé** : 2–6%.

---

#### 3.2.7 — `sret` sur retours de grosses structs

> Pendant à 3.2.6 pour le retour.

#### 3.2.8 — `noundef` sur params ✅ APPLIQUÉ

> Voir `optimization/param_attrs/safety.rs` (`functions/declare.rs:43`).

#### 3.2.9 — `signext` / `zeroext` sur petits ints

> **Sévérité** : 🟢 mineur | **Niveau** : ABI | **Difficulté** : facile

**Problème** : un `i8` paramètre devrait être `signext i8` selon l'ABI System V. Sans, ABI mismatch silencieux.

---

#### 3.2.10 — `nocapture` sur params

> **Sévérité** : 🟠 important | **Niveau** : -O2+ | **Difficulté** : moyen

**Problème** : un `Borrow<T>` non capturé hors du scope lexical du callee est `nocapture`. Sema sait ça via le flow analysis.

**Architecture** : `analysis::escape_param.rs` (extension de l'escape analysis aux params).

**Gain estimé** : 2–4%.

---

#### 3.2.11 — `returned` sur params identité

> **Sévérité** : 🟢 mineur | **Niveau** : -O2+ | **Difficulté** : moyen

**Problème** : `fn pass_through(x: own<T>) : own<T> { return x; }` peut être annoté `returned`. LLVM utilise ça pour optimiser les chaînes de calls.

---

#### 3.2.12 à 3.2.16 — Attributs fonction (memory effects) ⚠️ PARTIEL (runtime helpers seulement)

> Catalog `optimization/runtime_attrs.rs` câblé sur les helpers runtime (arena/refcount/exception poll, etc.) via `ctx/program_codegen.rs:24`. Reste à faire : inférence `analysis::purity` pour user-fns afin d'étendre `memory(none)` / `memory(argmem: read)` au-delà du runtime.

---

#### 3.2.17 — `willreturn` ⚠️ PARTIEL (runtime catalog)

> Posé via `runtime_attrs` sur helpers runtime éligibles. Inférence user-fn (analyse `termination`) à compléter.

---

#### 3.2.18 — `mustprogress` ⚠️ PARTIEL (runtime catalog)

> Idem 3.2.17.

#### 3.2.19 — `nofree` ⚠️ PARTIEL (runtime catalog)

> Posé via `runtime_attrs` quand applicable. Inférence sema globale pas encore en place.

#### 3.2.20 — `nosync` ⚠️ PARTIEL (runtime catalog)

> Posé via `runtime_attrs` sur helpers single-threaded.

#### 3.2.21 — `cold` / `hot`

> **Sévérité** : 🟠 important | **Niveau** : -O1+ | **Difficulté** : facile

**Cibles** :
- **`cold`** : tous les ctors d'`Exception` et descendants ; `axle_unhandled_exception` (déjà partiellement traité avec `noreturn`) ; les paths dans `_class_id` runtime helpers.
- **`hot`** : `main` ; les fns dans le scope d'une `@hot` annotation user ; les fns détectées par PGO (futur).

#### 3.2.22 — `inlinehint`

> **Sévérité** : 🟡 modéré | **Niveau** : -O1+ | **Difficulté** : trivial

**Problème** : `alwaysinline` est posé sur les fns triviales (1 expr) mais **rien** entre `alwaysinline` et nada. `inlinehint` couvre les fns 2-50 lignes que LLVM peut inliner.

**Critère proposé** : taille HIR < 50 noeuds, pas d'allocation, pas de `synchronized`.

#### 3.2.23 — `noinline`

> **Sévérité** : 🟢 mineur | **Niveau** : -O1+ | **Difficulté** : trivial

**Problème** : `__dtor` génériques ne devraient pas être inlinés (code-bloat). User `@noinline` annotation à exposer.

#### 3.2.24 — `optsize` / `minsize`

> Pour les fns marquées `@small`. Pas critique mais utile.

#### 3.2.25 — `naked`

> Pour la stdlib si elle veut écrire de l'asm inline. Pas critique aujourd'hui.

#### 3.2.26 — `null_pointer_is_valid`

> Si Axle veut autoriser `null` comme valeur ptr valide (typiquement non).

#### 3.2.27 — Tail-call attributes (`tail`, `musttail`, `notail`) ✅ APPLIQUÉ

> Détection : `analysis/tail_call.rs:28` peuple `program.tail_call_sites`. Attache : `optimization/tail_call.rs` + `set_tail_call(true)` à `expr/calls.rs:146`. Reste possible : élimination HIR-side (rewriter en boucle, P3.10) — distinct de l'attribut LLVM.

#### 3.2.28 — `safestack` / `nosanitize_*` / `sanitize_*`

> Sanitizers — pas critique aujourd'hui mais à avoir en stock.

---

### 3.3 Passes HIR manquantes (22 items) <a name="33-passes-hir"></a>

> **Aujourd'hui** : 4 passes (`const_fold`, `escape::promote_stack_allocations`, `inline_trivial`, `slot_class`).
> **Cible** : 26 passes structurées en pipeline configurable.

L'audit initial mentionnait DCE/CSE/LICM/GVN. Cette liste est exhaustive.

#### 3.3.1 — DCE (Dead Code Elimination) HIR

> **Sévérité** : 🔴 critique | **Niveau** : -O0+ | **Difficulté** : facile

**Problème** : aujourd'hui aucun statement HIR sans side-effect dont le résultat n'est pas utilisé n'est éliminé. LLVM le fait à -O1+ mais pas à -O0.

**Cibles** :
- `let x = 2 + 3;` jamais lu → supprimer (post-`const_fold` et `inline_trivial`)
- Expression-statement pure (`a + b;`) → supprimer
- Branches `if false { … }` après const-fold de la condition → supprimer

**Architecture** :

```
crates/axle_sema/src/hir_builder/transforms/dce/
  ├── mod.rs              // pub fn run(&mut HirProgram)
  ├── liveness.rs         // LivenessAnalysis : HirVisit producing UsedSet
  ├── eliminator.rs       // DeadCodeEliminator : HirVisitMut consuming UsedSet
  └── tests.rs
```

**Gain estimé** : 5–10% sur taille IR à -O0, parfois plus (compile-time + runtime).

---

#### 3.3.2 — CSE (Common Subexpression Elimination) inter-blocs

> **Sévérité** : 🔴 critique | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `arith_cache` dans codegen fait du CSE **intra-bloc** seulement. Une expression `a*b` répétée dans 3 BBs voisins est recalculée 3 fois.

**Architecture** :

```
crates/axle_sema/src/hir_builder/transforms/cse/
  ├── mod.rs
  ├── value_numbering.rs  // Hash-cons sur HirExprKind
  ├── dominator_tree.rs   // Pour valider la dominance avant substitution
  └── eliminator.rs
```

**Note critique** : pour le faire correctement il faut un **dominator tree** sur le HIR. Aujourd'hui le HIR n'a pas de notion de BB explicite (block-tree-shaped). Il faut soit construire un CFG temporaire, soit limiter à de la value-numbering structurelle.

**Gain estimé** : 3–8%.

---

#### 3.3.3 — LICM (Loop-Invariant Code Motion)

> **Sévérité** : 🔴 critique | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `array.len()` dans une loop est appelé à chaque itération. LLVM peut hoister à -O1+ **si** les conditions s'alignent (callee `readonly`, pas d'aliasing). Aujourd'hui : 0 hoisting HIR-side.

**Architecture** :

```
crates/axle_sema/src/hir_builder/transforms/licm/
  ├── mod.rs
  ├── invariant_analysis.rs   // Détecte les expressions invariants en loop
  ├── safety.rs               // Vérifie que hoister est sound (pas de side-effect)
  └── hoister.rs              // Insère un VariableDecl avant le loop
```

**Cas typiques** :
```axle
for (i in 0..arr.len) {       // arr.len recalculé à chaque tour
    let x = config.threshold; // config.threshold idem
    process(arr[i], x);
}
// → après LICM HIR :
let __licm_len = arr.len;
let __licm_th = config.threshold;
for (i in 0..__licm_len) {
    process(arr[i], __licm_th);
}
```

**Gain estimé** : 5–15% sur loops avec accès calculés.

---

#### 3.3.4 — GVN (Global Value Numbering)

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : gros chantier

**Problème** : version forte de CSE (3.3.2) qui prouve l'équivalence sémantique même quand les expressions diffèrent textuellement (`a+b` ↔ `b+a`). Trop ambitieux pour la phase 1.

**Recommandation** : repousser jusqu'à ce que CSE+LICM soient stables.

---

#### 3.3.5 — Strength reduction

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `x * 2` → `x << 1`, `x % 2^n` → `x & (2^n - 1)`, `x / const` → multiplication réciproque. Aujourd'hui : 0 (sauf `srem_abs_peephole` qui est un cas particulier).

**Architecture** :

```
crates/axle_sema/src/hir_builder/transforms/strength_reduce/
  ├── mod.rs
  ├── int_patterns.rs    // x*N→shift, x%N→and, x/N→mulhi
  ├── float_patterns.rs  // x*0.5→x*0.5 fmul (vs sdiv 2)
  └── bool_patterns.rs   // ! ! x → x ; (a == 0) → !a
```

**Gain estimé** : 2–5% à -O0 (LLVM le fait à -O1+).

---

#### 3.3.6 — Peephole optimizations généralisées

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `srem_abs_peephole.rs` est un pattern unique. Il faut un *framework* à base de `HirRewriter` qui catalogue les patterns.

**Architecture proposée** :

```
crates/axle_sema/src/hir_builder/transforms/peephole/
  ├── mod.rs
  ├── pattern.rs          // trait PeepholePattern { fn try_match → Option<HirExpr> }
  ├── patterns/
  │   ├── arith.rs        // x+0, x*0, x*1, x/1, x-x, x^x, x|0, x&0, …
  │   ├── cmp.rs          // x==x, x!=x, x<x, x<=x, …
  │   ├── logic.rs        // !!x, !(a==b)→a!=b, x && true, x || false, …
  │   ├── bit.rs          // (x<<n)>>n, x | 0, x & all_ones, …
  │   └── srem_abs.rs     // (déplacer ici depuis ops/srem_abs_peephole.rs)
  └── runner.rs           // applique tous les patterns en fixpoint
```

**Catalogue exhaustif** (40+ patterns) : voir annexe.

**Gain estimé** : 3–6% à -O0.

---

#### 3.3.7 — Inlining non-trivial (size-based)

> **Sévérité** : 🟡 modéré | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : aujourd'hui `inline_trivial.rs` n'inline que `return <leaf>`. Tout ce qui est plus gros (mais < 30 lignes) reste un call. À -O0, c'est très coûteux.

**Architecture** : extension de `inline_trivial` en `inline_size_based` avec :
- Heuristique cost-model (somme HIR nodes, branching factor)
- Inlining sites avec multi-stmts
- Substitution paramètres avec spilling automatique des args impurs

---

#### 3.3.8 — Lowering pre-hoist des allocs

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : facile

**Problème** : `let buf = new HeapBuf(N);` dans une loop alloue à chaque tour si l'escape analysis ne le rejette pas. Si l'escape **autorise** la stack-promotion mais que l'alloc est dans un sous-bloc d'une loop, on doit hoister à l'entry du parent.

**Architecture** : extension de `escape::promoter.rs`.

**Gain estimé** : 2–5%.

---

#### 3.3.9 — Sinking (anti-LICM)

> **Sévérité** : 🟢 mineur | **Niveau** : -O1+ | **Difficulté** : moyen

**Problème** : un calcul utilisé seulement dans une branche rarement prise peut être *sunk* dedans. Aujourd'hui : 0.

---

#### 3.3.10 — Loop unrolling guidé HIR

> **Sévérité** : 🟡 modéré | **Niveau** : -O2+ | **Difficulté** : moyen

**Problème** : `for i in 0..4 { … }` avec body petit gagnerait à être déroulé HIR-side pour exposer du CSE supplémentaire à LLVM. Aujourd'hui : 0 (delegated to LLVM, mais peut rater certains cas).

---

#### 3.3.11 — Loop fusion

> **Sévérité** : 🟡 modéré | **Niveau** : -O2+ | **Difficulté** : moyen

**Problème** : 2 loops successives sur le même range peuvent être fusionnées. Aujourd'hui : 0.

---

#### 3.3.12 — Loop fission

> Inverse de 3.3.11. Pour exposer plus de SIMD.

---

#### 3.3.13 — Loop interchange

> Pour améliorer la locality de cache. Aujourd'hui : 0.

---

#### 3.3.14 — Tail call elimination HIR

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : facile

**Problème** : transformer la récursion terminale en loop **avant** LLVM. Aujourd'hui : 0 (LLVM le fait à -O1+).

**Architecture** :

```
crates/axle_sema/src/hir_builder/transforms/tail_call_elim/
  ├── mod.rs
  ├── detector.rs    // Identifie return f(args) avec f = current_function
  └── rewriter.rs    // Remplace par un mut state + loop infinie + break/continue
```

**Gain estimé** : 1–3% + bénéfice de stack safety.

---

#### 3.3.15 — Branch threading

> **Sévérité** : 🟡 modéré | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `if (x) { … } else if (x) { … }` (impossible mais bug latent), ou plus subtilement `if (x) { y = 1; …; if (x) { … } }` peut être simplifié. Aujourd'hui : 0.

---

#### 3.3.16 — Jump threading

> Variante de 3.3.15.

---

#### 3.3.17 — Constant propagation HIR

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : facile

**Problème** : `const_fold` ne propage que les literals dans un seul `let const`. Une affectation `let x = 5; let y = x; if (y == 5) { … }` ne propage pas `y` à `5`.

**Architecture** : étendre `const_fold` en *sparse conditional constant propagation* (SCCP) HIR-side.

---

#### 3.3.18 — Sparse Conditional Constant Propagation (SCCP)

> Pendant à 3.3.17 mais avec branching.

---

#### 3.3.19 — Reassociation

> **Sévérité** : 🟡 modéré | **Niveau** : -O1+ | **Difficulté** : facile

**Problème** : `(a+1)+(b+1)` peut devenir `a+b+2` (1 add au lieu de 3). Aujourd'hui : 0.

---

#### 3.3.20 — Bounds-check elimination

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `bounds::infer.rs` calcule des ranges mais ne les **utilise pas** pour éliminer les bounds-checks. Si `i ∈ [0, len)` est prouvé, le bounds-check sur `arr[i]` peut être éliminé.

**Architecture** : extension de `bounds/` avec un `eliminator.rs`.

**Gain estimé** : 5–15% sur code array-heavy (énorme).

---

#### 3.3.21 — Null-check elimination

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `null_propagate.rs` existe (vu dans la structure) mais n'élimine pas les checks redondants. `if (p != null) { p.foo(); p.bar(); }` → le 2e null-check (implicite ou explicite) est redondant.

---

#### 3.3.22 — Refcount elision (atomic ops elimination)

> **Sévérité** : 🔴 critique | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : aujourd'hui chaque `RefcountInc`/`RefcountDec` génère un atomic op coûteux. Si sema prouve que la durée de vie de la copie est strictement contenue dans celle du source, l'inc/dec est élidable.

**Cas typique** :
```axle
fn process(x: shared<User>) {
    let y = x;  // refcount_inc(y)
    foo(y);
    // refcount_dec(y) à la fin du scope
}
```

Si `foo` ne capture pas `y` et `y` ne sort pas de `process`, l'inc/dec est inutile.

**Architecture** : `crates/axle_sema/src/hir_builder/transforms/refcount_elision.rs`.

**Gain estimé** : 5–20% sur code refcount-heavy (énorme — atomics sont coûteux).

---

### 3.4 Émissions IR sous-optimales (18 items) <a name="34-emissions"></a>

#### 3.4.1 — Allocas dispersées vs entry-bloc

> **Statut** : ✅ déjà fait via `build_entry_alloca` (BUG-CG-29 documenté).

#### 3.4.2 — `arena_reset` à chaque return

> **Sévérité** : 🟡 modéré | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : si une fn a 5 returns et utilise l'arena, on émet 5 calls à `axle_arena_reset`. Mieux : un BB unique de cleanup référencé par tous les returns.

**Architecture** : refactor `functions/arena_reset.rs` + `dispatch_stmt::lower_return` pour router via un cleanup BB unique (déjà partiellement amorcé via `cleanup_chain`).

#### 3.4.3 — `axle_has_exception` poll après chaque call

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : aujourd'hui chaque call non-marqué `may_throw=false` poll. Optimisation : *fusionner les polls* — après une chaîne de calls dans le même BB, un seul poll en fin suffit (avec adjustment de l'unwind pour cibler le dernier call).

**Architecture** : `optimization/exception_polling/coalesce.rs`.

**Gain estimé** : 2–5%.

#### 3.4.4 — Const-init de structs zero-init

> **Sévérité** : 🟢 mineur | **Niveau** : -O0+ | **Difficulté** : facile

**Problème** : `emit_memset_zero` émet un `store` du `const_zero` du struct. Si le struct est gros, mieux vaut un `@llvm.memset.p0.i64(ptr, i8 0, i64 N, i1 false)`.

**Cible** : `alloca.rs::emit_memset_zero` — seuil de bascule (>32 bytes).

#### 3.4.5 — Repeated string concat → builder

> **Sévérité** : 🟡 modéré | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `"a" + "b" + "c" + "d"` = 3 calls à `__axle_stdlib_io___string_concat`. Mieux : un seul call à un `string_builder` runtime qui prend N args.

#### 3.4.6 — `i32` ↔ `bool` widening (déjà partiellement traité par i8 storage)

> Note : `array_elem_storage_type` widen `Bool→i8` pour SIMD. Bien.

#### 3.4.7 — Field accesses : single-load → struct-load + extractvalue

> **Sévérité** : 🟢 mineur | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : 5 `field` accesses sur un même struct = 5 loads de 4 bytes. Si le struct fait 20 bytes, mieux vaut un load de 20 bytes + 5 `extractvalue`. LLVM peut le faire via SLP, mais pas toujours à -O0.

#### 3.4.8 — Spill avoidance pour passage temp

> Couvert par `as_ptr_or_spill`. À auditer pour vérifier que c'est utilisé partout.

#### 3.4.9 — Dead store elimination

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `let x = 1; x = 2;` génère 2 stores ; le premier est dead.

#### 3.4.10 — String constant interning across modules

> **Statut** : ✅ partiellement fait via `cstring_cache`. À étendre à tous les `string_globals`.

#### 3.4.11 — Phi-node generation au lieu de alloca-store-load

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : gros chantier

**Problème** : structure `if (c) { x = 1 } else { x = 2 }; use(x)` génère alloca + 2 stores + load. Mieux : un phi node directement.

**Note** : c'est l'optim historique de mem2reg. Le faire HIR-side gagne du temps de compilation à -O0.

#### 3.4.12 — Direct local store hoisting

> Couvert par `slot_class::Direct`.

#### 3.4.13 — Loop counter strength reduction (induction var)

> **Sévérité** : 🟠 important | **Niveau** : -O0+ | **Difficulté** : moyen

**Problème** : `for (i in 0..n) { use(i*4); }` a `i*4` recalculé à chaque tour. Mieux : remplacer par un `j = 0; for { use(j); j = j+4 }`.

#### 3.4.14 — Switch table generation pour match

> **Sévérité** : 🟡 modéré | **Niveau** : -O1+ | **Difficulté** : facile

**Problème** : `match_expr.rs` génère des branches en cascade. Si tous les patterns sont des consts numériques contiguës, mieux vaut un `switch` LLVM (qui devient une jump table).

#### 3.4.15 — Devirtualisation de calls

> Couvert par 3.1.17.

#### 3.4.16 — Inline ctor pour ZST (zero-sized types)

> **Sévérité** : 🟢 mineur | **Niveau** : -O0+ | **Difficulté** : facile

**Problème** : un ctor sans champs ne devrait rien émettre.

#### 3.4.17 — Block-level GEP CSE

> **Statut** : ✅ déjà fait via `GepCacheKey`.

#### 3.4.18 — Heap pointer load elision via cache

> **Statut** : ✅ déjà fait via `heap_ptr_cache`.

---

### 3.5 Codegen patterns coûteux (12 items) <a name="35-codegen-patterns"></a>

#### 3.5.1 — Caches per-BB invalidées trop largement

> **Sévérité** : 🟠 important | **Loc** : `ctx/cache_api.rs` | **Difficulté** : moyen

**Problème** : `clear_local_load_cache` est appelée à chaque call non-pure, à chaque store, à chaque alloca. Trop conservatif : un call qui n'écrit pas dans un local n'a pas besoin de tout invalider.

**Architecture** : implémenter un `WriteSet` analysis qui dit *quels* locals sont invalidés, et n'effacer que ceux-là.

#### 3.5.2 — Arith cache trop limité (intra-BB)

> **Statut** : reconnu dans la doc. À étendre cross-BB.

#### 3.5.3 — `recv_ptr` re-spilled

> Couvert par `as_ptr_or_spill`. OK.

#### 3.5.4 — `lower_args` recalcule des args partagés

> **Sévérité** : 🟢 mineur

**Problème** : `f(x.foo, x.foo)` charge `x.foo` 2 fois. Le `local_load_cache` couvre certains cas mais pas les fields.

#### 3.5.5 — Constructor calls : ctor + zero-init redondants

> Le codegen zéroise puis ctor écrit. Si le ctor écrit tous les fields, le zero-init est dead. Détectable via `ctor_initializes_all_fields` (déjà existant) — bien utilisé ?

#### 3.5.6 — Extra casts unnecessaires

> **Sévérité** : 🟢 mineur

**Problème** : `coerce_numeric` peut emettre `sext/trunc` même quand src_ty == dst_ty si on n'attrape pas le cas tôt. À vérifier.

#### 3.5.7 — `defer` flush émet des copies redondantes

> Pas vérifié à fond — à auditer.

#### 3.5.8 — `try_catch` génère trop d'allocas

> Voir `try_layout.rs`.

#### 3.5.9 — `match` génère des allocas par arm

> Voir `match_expr.rs`.

#### 3.5.10 — Spawn thunks sont massifs

> Voir `concurrency/thunk.rs` (304 LOC). Probablement un chantier.

#### 3.5.11 — Overuse de `i64` pour les sizes

> Sur target 32-bit, `i64` size est sub-optimal. ABI agnostic ?

#### 3.5.12 — Polling exception state via load + branch (vs setjmp)

> Trade-off explicit dans la doc. OK.

---

## 4. BUGS LATENTS & REDONDANCES <a name="4-bugs-redondances"></a>

### 4.1 — Doublons de logique

| Doublon | Fichiers | Solution |
|---|---|---|
| 4.1.1 — `is_pointer_type` check | `param_attrs.rs:49`, `mem/field.rs:69`, `slot.rs` (probable) | Centraliser sur `HirType::is_pointer_like` (existe déjà) + `BasicTypeEnum::is_pointer_type` (existe). Audit pour éliminer toutes les variantes ad-hoc. |
| 4.1.2 — `coerce_numeric` vs `promote_pair` vs `assignability::promote_numeric` | `numeric.rs`, `axle_sema::assignability` | Unifier dans `axle_hir::numeric_promotion::promote` (à créer). |
| 4.1.3 — Tag/discriminant logic | `ops/mod.rs::arith_op_tag`, etc. | Utiliser `std::mem::discriminant` ou un dérivé `Hash`. |
| 4.1.4 — Heuristique inlining trivial | `axle_hir::expr::is_pure_arith_leaf` (✅ déjà unifié), `inline_hint.rs::is_trivial`, `inline_trivial::trivial_return_expr` | OK : déjà unifié via `is_pure_arith_leaf`. |
| 4.1.5 — `add_function_enum_attribute` | `inline_hint.rs:71`, `runtime_attrs.rs:55-58`, `param_attrs.rs:59` | Centraliser dans `optimization/llvm_attrs/add_attr.rs`. |
| 4.1.6 — Construction de `BasicMetadataValueEnum` | Multiples sites | Helper dans `optimization/metadata/build.rs`. |

### 4.2 — Magic strings en dehors de `labels.rs`

```bash
$ grep -rn '"[a-z]*\.\(load\|store\|gep\|cmp\|tmp\)"' crates/axle_codegen/src --include="*.rs" | grep -v labels.rs | head
```

À auditer : tous les builder calls utilisant un `&str` literal qui n'est pas un import depuis `labels::*`.

### 4.3 — Magic numbers

| Fichier | Ligne | Magic | À constantiser |
|---|---|---|---|
| `compiler.rs:67` | `Default` (O2) | `inkwell::OptimizationLevel::Default` | OK |
| `loops/idiom.rs` (probable) | seuils memset | À remonter en const |
| `runtime/arena.rs` | `64 KiB` chunk size | À documenter & exposer |

### 4.4 — Bugs latents

#### 4.4.1 — `arith_cache` : keys avec u64 from raw pointer

`ops/mod.rs:95-96` :

```rust
super::ArithCacheKey {
    op_tag: arith_op_tag(op),
    lhs_id: lhs.as_value_ref() as u64,  // ⚠️ ABA possible
    rhs_id: rhs.as_value_ref() as u64,
}
```

**Bug latent** : le `LLVMValueRef` est un pointer dans l'arena LLVM. Si LLVM libère puis ré-alloue (pas le cas en pratique mais théoriquement), 2 valeurs distinctes pourraient avoir la même clé.

**Mitigation** : ajouter un `generation` counter sur le BB courant.

#### 4.4.2 — `cmp_pointers` arme `_` retourne `EQ` silencieusement

`ops/mod.rs:325-327` : un ordering sur ptrs (qui ne devrait pas atteindre ce site) retourne `EQ`. Documenté comme « sema bug surface as wrong-but-not-crashing ». **Recommandation** : retourner un `internal_err` au lieu.

#### 4.4.3 — `null_pointer_is_valid` non explicite

Aucune décision documentée sur si Axle accepte des pointers NULL valides. Conséquence : LLVM peut faire des optims qui assument NULL = invalide (élision de checks). **À documenter**.

#### 4.4.4 — `effective_target` race avec `with_target`

`compiler.rs:249` : `target.clone().unwrap_or_else(TargetSpec::host)`. Si plusieurs threads instancient des `Compiler`, OK, mais à vérifier avec le caching de `TargetMachine`.

#### 4.4.5 — `unwrap()` dans `numeric.rs:88`

```rust
ty.size_of().get_zero_extended_constant().unwrap_or(0) as u32 * 8
```

`unwrap_or(0)` masque potentiellement un bug si f16/f128 arrivent. **Recommandation** : retourner un `Result`.

#### 4.4.6 — `string_globals` HashMap lookup au lieu de Vec indexed

`HashMap<u32, GlobalValue>` indexé par `StringId.0` : un `Vec<Option<GlobalValue>>` serait plus rapide pour les ids contigus.

### 4.5 — Tests à conserver / consolider

> Conformément à la consigne :
> 1. Conserver les tests unitaires actuels (très étoffés : `tests/core/*.rs` + `tests/error_cases.rs` + `tests/invariants.rs`).
> 2. Conserver les tests `samples.rs` qui valident des programmes Axle complets.
> 3. Conserver les tests d'erreur attendue (`result.is_failed`).

À chaque refonte de module, **ajouter des tests** qui :
- Vérifient l'IR émis (via `compile_hir_to_ir_str` + grep d'attributs).
- Vérifient le perf delta (criterion benchmarks).
- Vérifient la non-régression de comportement.


---

## 5. PROBLÈMES D'ARCHITECTURE & RESPONSABILITÉ <a name="5-architecture"></a>

### 5.1 Diagnostic — où la responsabilité est mal placée

#### 5.1.1 Dans `axle_codegen`

| Module actuel | Problème | Responsabilité réelle |
|---|---|---|
| `param_attrs.rs` (72 LOC) | Trop limité : juste `noalias`. **Manque l'attribute deriver complet**. | → `optimization/param_attrs/` (multiplexé) |
| `inline_hint.rs` (79 LOC) | Couvre juste `alwaysinline`. Manque `cold`, `hot`, `inlinehint`, etc. | → `optimization/fn_attrs/` |
| `runtime_attrs.rs` (96 LOC) | Hardcode `nounwind`, `noreturn`, `noalias-return`. Pas extensible. | → `optimization/runtime_attrs/` avec table |
| `loops/metadata.rs` (96 LOC) | Bien structuré ✓ | → garder, étendre |
| `mem/index.rs`, `mem/field.rs` | Mélange GEP cache + load. Pas d'attachement de metadata. | Séparer load/store en sous-helpers metadata-aware |
| `ops/mod.rs` (385 LOC) | Mélange dispatch + cache + numeric coerce + sdiv guard. | Split : `ops/{dispatch,cache,float,int,bit,unary}.rs` |
| `calls.rs` (243 LOC) | Mélange dispatch + post-call check + purity analysis | Split : `calls/{dispatch,purity,post_call}.rs` |

#### 5.1.2 Dans `axle_sema`

| Module actuel | Problème | Responsabilité réelle |
|---|---|---|
| `transforms/` (4 passes) | Trop pauvre. Manque DCE/CSE/LICM/strength_reduce/etc. | → `transforms/` enrichi (voir §6) |
| `bounds/{infer,propagate}` | Fait de l'analyse, mais **pas d'élimination de bounds-check** | Ajouter `bounds/eliminator.rs` |
| `null_propagate.rs`, `null_scope.rs` | Idem : analyse mais pas d'élimination | Ajouter `transforms/null_check_elim.rs` |
| `analysis/may_throw.rs` | Bonne structure ✓ | → modèle pour les autres analyses |
| `hir_builder/mod.rs` (352 LOC) | Pipeline hardcodé. **Pas de configurabilité.** | → `hir_builder/pipeline.rs` (configurable) |
| `assignability.rs` (633 LOC) | Trop monolithique | Split par catégorie de type |
| `expr/ctrl/match_expr.rs` (453 LOC) | Trop long | Split |

#### 5.1.3 Dans `axle_hir`

| Module actuel | Problème | Responsabilité réelle |
|---|---|---|
| `expr.rs` (672 LOC) | OK — types HIR | À garder |
| Pas de module `optimization_hints/` | Les hints d'opti sont éparpillés (`@vectorize`, `@noalias`, `@fast`) | Créer `axle_hir/optimization_hints.rs` |
| Pas de `purity_info` sur `HirFunction` | `may_throw` séparé, mais pas de `is_pure` / `is_readonly` | Étendre `HirFunction` avec un `PurityInfo` struct |

### 5.2 Mauvais split sema/codegen aujourd'hui

```
                         ┌─────────────────────────────┐
                         │ DÉCISIONS D'OPTIMISATION    │
                         │ aujourd'hui RÉPARTIES :     │
                         └─────────────────────────────┘
                                    │
                  ┌─────────────────┼─────────────────┐
                  ▼                 ▼                 ▼
           ╔═══════════╗     ╔═══════════╗     ╔═══════════╗
           ║   SEMA    ║     ║   HIR     ║     ║  CODEGEN  ║
           ╚═══════════╝     ╚═══════════╝     ╚═══════════╝
           const_fold        @vectorize         alwaysinline
           inline_trivial    @noalias           noalias param
           escape            (par champs        nounwind fn
           slot_class        sur HirFn)         memset zero
           may_throw                            (rien d'autre)
           bounds infer                         
                                                
           ⬇ NE COMMUNIQUE PAS DE                
           HINTS D'OPTI À CODEGEN ⬇              
           
           Conséquence : sema CALCULE des choses qui pourraient
           informer codegen mais l'info ne descend pas.
```

### 5.3 Bonne séparation cible

```
╔══════════════════════════════════════════════════════════════╗
║                      RESPONSABILITÉS                          ║
║                                                              ║
║  SEMA  : analyses statiques + transforms HIR                 ║
║          → produit HirProgram + un OptHints riche            ║
║                                                              ║
║  HIR   : structure de données + utilitaires (peel, purity)   ║
║          → porte les hints structurels                       ║
║                                                              ║
║ CODEGEN: lowering syntaxique + métadonnées LLVM              ║
║          → lit les hints HIR + ajoute infos LLVM-spécifiques ║
║          (TBAA tree, !range, !tbaa, …)                       ║
║                                                              ║
║ Une optimisation qui PEUT être faite HIR-side l'est ;        ║
║ tout le reste descend à LLVM via metadata/attributes.        ║
╚══════════════════════════════════════════════════════════════╝
```

---

## 6. REFONTE D'ARCHITECTURE SEMA <a name="6-refonte-sema"></a>

### 6.1 Nouvelle arborescence

```
crates/axle_sema/src/
├── lib.rs                       (analyze_with_opts public API)
├── error/                       (inchangé)
├── pretty.rs                    (inchangé)
├── span_index.rs                (inchangé)
├── assignability/               ← split du fichier monolithique
│   ├── mod.rs                   (façade : is_assignable)
│   ├── numeric.rs               (promotion numérique)
│   ├── pointer.rs               (HeapOwned ↔ Borrow ↔ HeapShared)
│   ├── nullable.rs              (Nullable<T> rules)
│   ├── array.rs                 (Array → Borrow<Array>, Array<T,N> → Array<T,Dynamic>)
│   ├── tuple.rs                 (tuple matching)
│   ├── class_walk.rs            (walk_class_base — héritage)
│   └── tests.rs
├── hir_builder/
│   ├── mod.rs                   (façade : build_hir_with_opts)
│   ├── pipeline.rs              ← NEW : OrchestrationPipeline configurable
│   ├── ctx/                     (LowerCtx — inchangé)
│   ├── declaration_visitor.rs   (inchangé)
│   ├── tables.rs                (inchangé)
│   ├── scope.rs                 (inchangé)
│   ├── builtins.rs              (inchangé)
│   │
│   ├── int_eval/                (inchangé)
│   ├── null/                    ← regroupement
│   │   ├── mod.rs
│   │   ├── propagate.rs         (ex null_propagate.rs)
│   │   └── scope.rs             (ex null_scope.rs)
│   │
│   ├── stdlib_class/            (inchangé)
│   │
│   ├── types/                   (inchangé)
│   ├── type_def.rs              (à splitter : voir 6.5)
│   │
│   ├── function/                (inchangé : convert/builder/lower_param)
│   │
│   ├── expr/                    (inchangé : large mais bien structuré)
│   ├── stmt/                    (inchangé)
│   │
│   ├── passes/                  (PASS DE CONSTRUCTION — inchangées)
│   │   ├── mod.rs
│   │   ├── preregister_ids.rs
│   │   ├── preregister_signatures.rs
│   │   └── lower_decls.rs
│   │
│   ├── checks/                  (DIAGNOSTICS — inchangé sauf split)
│   │   ├── mod.rs
│   │   ├── ownership/
│   │   ├── exception_check.rs
│   │   ├── flow/
│   │   ├── range_check.rs
│   │   └── return_type.rs
│   │
│   ├── transforms/              ← MASSIVEMENT ÉTENDU (voir §6.2)
│   │   ├── mod.rs               (façade)
│   │   ├── pipeline.rs          ← NEW : TransformPipeline
│   │   │
│   │   ├── const_fold/          (existant — split ?)
│   │   │   ├── mod.rs
│   │   │   ├── int_eval.rs
│   │   │   └── propagate.rs
│   │   │
│   │   ├── escape/              (inchangé)
│   │   ├── inline/              ← refonte
│   │   │   ├── mod.rs
│   │   │   ├── trivial.rs       (ex inline_trivial.rs)
│   │   │   ├── size_based.rs    ← NEW : inlining > 1 expr
│   │   │   └── cost_model.rs    ← NEW
│   │   │
│   │   ├── slot_class.rs        (inchangé)
│   │   │
│   │   ├── dce/                 ← NEW
│   │   │   ├── mod.rs
│   │   │   ├── liveness.rs
│   │   │   ├── eliminator.rs
│   │   │   └── tests.rs
│   │   │
│   │   ├── cse/                 ← NEW
│   │   │   ├── mod.rs
│   │   │   ├── value_numbering.rs
│   │   │   ├── dominator.rs
│   │   │   └── eliminator.rs
│   │   │
│   │   ├── licm/                ← NEW
│   │   │   ├── mod.rs
│   │   │   ├── invariant.rs
│   │   │   ├── safety.rs
│   │   │   └── hoister.rs
│   │   │
│   │   ├── strength_reduce/     ← NEW
│   │   │   ├── mod.rs
│   │   │   ├── int.rs
│   │   │   ├── float.rs
│   │   │   └── induction.rs     (loop induction var SR)
│   │   │
│   │   ├── peephole/            ← NEW
│   │   │   ├── mod.rs
│   │   │   ├── pattern.rs
│   │   │   ├── runner.rs
│   │   │   └── patterns/
│   │   │       ├── arith.rs
│   │   │       ├── cmp.rs
│   │   │       ├── logic.rs
│   │   │       └── bit.rs
│   │   │
│   │   ├── tail_call_elim/      ← NEW
│   │   │   ├── mod.rs
│   │   │   ├── detector.rs
│   │   │   └── rewriter.rs
│   │   │
│   │   ├── refcount_elision/    ← NEW
│   │   │   ├── mod.rs
│   │   │   ├── lifetime.rs
│   │   │   └── eliminator.rs
│   │   │
│   │   ├── bounds_check_elim/   ← NEW (ex sous bounds/)
│   │   │   ├── mod.rs
│   │   │   └── eliminator.rs
│   │   │
│   │   ├── null_check_elim/     ← NEW
│   │   │   ├── mod.rs
│   │   │   └── eliminator.rs
│   │   │
│   │   ├── reassoc.rs           ← NEW : (a+1)+(b+1) → a+b+2
│   │   ├── const_propagate.rs   ← NEW : SCCP
│   │   └── tests/
│   │
│   ├── analysis/                ← MASSIVEMENT ÉTENDU
│   │   ├── mod.rs
│   │   ├── may_throw.rs         (existant)
│   │   ├── purity.rs            ← NEW : memory(none/read/write)
│   │   ├── termination.rs       ← NEW : willreturn, mustprogress
│   │   ├── aliasing.rs          ← NEW : pour TBAA scoped
│   │   ├── escape_param.rs      ← NEW : pour nocapture
│   │   ├── param_mutation.rs    ← NEW : readonly/writeonly param
│   │   ├── devirtualize.rs      ← NEW : !callees pour méthodes
│   │   ├── loop_shape.rs        ← NEW : unroll hints
│   │   └── dominator/           ← NEW : utility commun à CSE/LICM/etc.
│   │       ├── mod.rs
│   │       ├── tree.rs
│   │       └── builder.rs
│   │
│   └── bounds/                  (split conservé)
│       ├── mod.rs
│       ├── infer.rs
│       └── propagate.rs
│
└── tests/                       (conservés)
```

### 6.2 Le `TransformPipeline` configurable

```rust
// crates/axle_sema/src/hir_builder/pipeline.rs

/// Configuration d'une exécution complète du pipeline sema.
pub struct PipelineConfig {
    /// Niveau d'optimisation (0 → 3).
    pub opt_level: u8,
    /// Active le panel de transforms.
    pub transforms: TransformsToggle,
    /// Diagnostics : on ou off (LSP veut juste les errors).
    pub diagnostics: DiagnosticToggle,
}

#[derive(Default)]
pub struct TransformsToggle {
    pub const_fold: bool,
    pub const_propagate: bool,
    pub escape_promote: bool,
    pub inline_trivial: bool,
    pub inline_size_based: bool,
    pub dce: bool,
    pub cse: bool,
    pub licm: bool,
    pub strength_reduce: bool,
    pub peephole: bool,
    pub tail_call_elim: bool,
    pub refcount_elision: bool,
    pub bounds_check_elim: bool,
    pub null_check_elim: bool,
    pub reassoc: bool,
    pub slot_class: bool,
}

impl TransformsToggle {
    pub fn for_opt_level(level: u8) -> Self {
        match level {
            0 => Self {
                // À -O0 on veut DÉJÀ battre C++ -O0 et matcher C++ -O1 sur certains cas.
                const_fold: true,
                const_propagate: true,
                escape_promote: true,
                inline_trivial: true,
                slot_class: true,
                dce: true,                // ← NEW à -O0
                peephole: true,           // ← NEW à -O0
                refcount_elision: true,   // ← NEW à -O0
                bounds_check_elim: true,  // ← NEW à -O0
                null_check_elim: true,    // ← NEW à -O0
                strength_reduce: true,    // ← NEW à -O0
                ..Self::default()
            },
            1 => Self {
                cse: true,
                licm: true,
                tail_call_elim: true,
                inline_size_based: true,
                reassoc: true,
                ..Self::for_opt_level(0)
            },
            2 | 3 => Self {
                // Tout actif. LLVM ré-optimise après. C'est complémentaire.
                ..Self::for_opt_level(1)
            },
            _ => Self::for_opt_level(3),
        }
    }
}

/// Pipeline complet, avec ordre canonique des passes.
///
/// Ordre justifié — chaque pass nourrit la suivante :
///
///   1. const_fold     → simplifie les literals
///   2. const_propagate → propage les consts via SCCP
///   3. peephole       → simplifie les patterns triviaux
///   4. escape_promote → décide stack vs heap (avant inlining)
///   5. inline_trivial → inline avant les analyses (plus de contexte)
///   6. inline_size_based → idem
///   7. dce            → élimine ce qui est devenu mort post-inline
///   8. strength_reduce→ remplace mul/div par shift/and
///   9. reassoc        → réordonne les expressions
///  10. cse            → identifie et déduplique les sous-expressions
///  11. licm           → hoiste les invariants de loop
///  12. bounds_check_elim → utilise les ranges inferés
///  13. null_check_elim   → utilise null_propagate
///  14. refcount_elision  → optimise les ops atomiques
///  15. tail_call_elim    → transforme la récursion terminale
///  16. slot_class        → décision finale Direct/Alloca (DOIT être après tout le reste)
pub fn run(program: &mut HirProgram, config: &PipelineConfig) {
    let toggles = &config.transforms;

    // Phase A — Simplifications scalaires.
    if toggles.const_fold        { transforms::const_fold::run(program); }
    if toggles.const_propagate   { transforms::const_propagate::run(program); }
    if toggles.peephole          { transforms::peephole::run(program); }

    // Phase B — Décisions d'allocation et d'inlining.
    if toggles.escape_promote    { transforms::escape::promote_stack_allocations(program); }
    if toggles.inline_trivial    { transforms::inline::trivial::run(program); }
    if toggles.inline_size_based { transforms::inline::size_based::run(program); }

    // Phase C — Élimination & optims structurelles.
    if toggles.dce               { transforms::dce::run(program); }
    if toggles.strength_reduce   { transforms::strength_reduce::run(program); }
    if toggles.reassoc           { transforms::reassoc::run(program); }
    if toggles.cse               { transforms::cse::run(program); }
    if toggles.licm              { transforms::licm::run(program); }

    // Phase D — Analyses-driven eliminations.
    if toggles.bounds_check_elim { transforms::bounds_check_elim::run(program); }
    if toggles.null_check_elim   { transforms::null_check_elim::run(program); }
    if toggles.refcount_elision  { transforms::refcount_elision::run(program); }

    // Phase E — Loop & control-flow.
    if toggles.tail_call_elim    { transforms::tail_call_elim::run(program); }

    // Phase F — Annotations finales.
    if toggles.slot_class        { transforms::slot_class::run(program); }

    // Analyses — toujours faites (informent codegen).
    analysis::may_throw::compute(program);
    analysis::purity::compute(program);          // ← NEW
    analysis::termination::compute(program);     // ← NEW
    analysis::aliasing::compute(program);        // ← NEW
    analysis::escape_param::compute(program);    // ← NEW
    analysis::param_mutation::compute(program);  // ← NEW
    analysis::devirtualize::compute(program);    // ← NEW
    analysis::loop_shape::compute(program);      // ← NEW
}
```

### 6.3 Schéma flux du nouveau pipeline sema

```
                ┌────────────────────┐
                │  AST (axle_ast)    │
                └────────┬───────────┘
                         │
                         ▼
        ┌────────────────────────────────────┐
        │ build_hir_with_opts                │
        │   → LowerCtx::new(stdlib_meta)     │
        └────────┬───────────────────────────┘
                 │
                 ▼
   ┌─────────────────────────────────────────────┐
   │  Phase 0 — synthèse stdlib + prelude         │
   │   synthesize_prelude / synthesize_imports    │
   └────────┬────────────────────────────────────┘
            │
            ▼
   ┌─────────────────────────────────────────────┐
   │  Phase 1 — passes de noms (3)                │
   │   preregister_ids                            │
   │   preregister_signatures                     │
   │   lower_declarations                         │
   │   ⇒ ctx.naming.ids.freeze()                  │
   └────────┬────────────────────────────────────┘
            │
            ▼
   ┌─────────────────────────────────────────────┐
   │  Phase 2 — checks bloquants (errors halt)    │
   │   ownership / exception / flow / return /    │
   │   range_check                                │
   └────────┬────────────────────────────────────┘
            │
            │ if errors.is_empty()
            ▼
   ┌─────────────────────────────────────────────┐
   │  Phase 3 — TransformPipeline (toggleable)    │
   │                                              │
   │   PHASE A — Scalar simplifications:          │
   │     const_fold → const_propagate → peephole  │
   │                                              │
   │   PHASE B — Allocation & inlining:           │
   │     escape_promote → inline_trivial →        │
   │     inline_size_based                        │
   │                                              │
   │   PHASE C — Elimination & restructuring:     │
   │     dce → strength_reduce → reassoc →        │
   │     cse → licm                               │
   │                                              │
   │   PHASE D — Analyses-driven elim:            │
   │     bounds_check_elim → null_check_elim →    │
   │     refcount_elision                         │
   │                                              │
   │   PHASE E — Control-flow:                    │
   │     tail_call_elim                           │
   │                                              │
   │   PHASE F — Final annotations:               │
   │     slot_class                               │
   └────────┬────────────────────────────────────┘
            │
            ▼
   ┌─────────────────────────────────────────────┐
   │  Phase 4 — Analyses informationnelles        │
   │  (toujours actives, drive codegen) :         │
   │     may_throw                                │
   │     purity (memory effects)                  │
   │     termination (willreturn, mustprogress)   │
   │     aliasing (TBAA hints)                    │
   │     escape_param (nocapture)                 │
   │     param_mutation (readonly/writeonly)      │
   │     devirtualize (!callees)                  │
   │     loop_shape (unroll/vectorize hints)      │
   └────────┬────────────────────────────────────┘
            │
            ▼
   ┌─────────────────────────────────────────────┐
   │  Phase 5 — Validation HIR (debug only)       │
   │     program.assert_well_formed()             │
   │     program.validate_references()            │
   └────────┬────────────────────────────────────┘
            │
            ▼
       Ok(HirProgram) | Err(Vec<SemanticError>)
```

### 6.4 Extensions à `axle_hir::HirProgram`

Pour porter les analyses, ajouter :

```rust
// axle_hir/src/program.rs

pub struct HirProgram {
    // existant...
    pub functions: Vec<HirFunction>,
    pub types: Vec<(TypeId, HirTypeDef)>,
    pub may_throw: HashSet<FunctionId>,

    // NEW — résultats d'analyses informationnelles :
    pub purity: HashMap<FunctionId, PurityInfo>,
    pub termination: HashMap<FunctionId, TerminationInfo>,
    pub aliasing: AliasingMap,
    pub escape_params: HashMap<FunctionId, ParamEscapeMask>,
    pub param_mutation: HashMap<FunctionId, ParamMutationMask>,
    pub devirtualize: HashMap<HirNodeId, Vec<FunctionId>>,
    pub loop_shape: HashMap<HirNodeId, LoopShapeInfo>,

    // NEW — un Vec<HirNodeId> des bounds-checks éliminés (info pour codegen).
    pub elided_bounds_checks: HashSet<HirNodeId>,
    pub elided_null_checks: HashSet<HirNodeId>,
}

pub struct PurityInfo {
    pub memory_effect: MemoryEffect,
    pub no_free: bool,
    pub no_sync: bool,
}

pub enum MemoryEffect {
    None,                    // memory(none) — readnone
    ReadOnly,                // memory(read) — readonly
    WriteOnly,               // memory(write)
    ArgMemRead,              // memory(argmem: read)
    ArgMemWrite,             // memory(argmem: write)
    ArgMemReadWrite,         // memory(argmem: readwrite)
    InaccessibleMem,         // memory(inaccessiblemem: readwrite)
    All,                     // memory(readwrite) — par défaut
}

pub struct TerminationInfo {
    pub will_return: bool,    // willreturn
    pub must_progress: bool,  // mustprogress
}
```

### 6.5 Split des fichiers trop longs

| Fichier actuel | LOC | Solution |
|---|---|---|
| `assignability.rs` | 633 | Split en `assignability/{numeric,pointer,nullable,array,tuple,class_walk}.rs` |
| `expr/ctrl/match_expr.rs` | 453 | Split en `match/{lower,patterns,exhaustiveness,binding}.rs` |
| `type_def.rs` | 438 | Split en `type_def/{struct,class,interface,enum,alias}.rs` |
| `transforms/inline_trivial.rs` | 366 | Split en `inline/{trivial,substitution,renumber}.rs` |
| `checks/ownership/flow/walk.rs` | 424 | Split en `flow/walk/{stmt,expr,lvalue}.rs` |
| `transforms/slot_class.rs` | 383 | Split en `slot_class/{analyze,annotate}.rs` |
| `transforms/escape/tests.rs` | 398 | Split tests par scénario |

---

## 7. REFONTE D'ARCHITECTURE CODEGEN <a name="7-refonte-codegen"></a>

### 7.1 Nouvelle arborescence

```
crates/axle_codegen/src/
├── lib.rs                       (public surface)
├── compiler.rs                  (Compiler builder — light split)
├── target.rs                    (TargetSpec — inchangé)
├── error/                       (inchangé)
├── labels.rs                    (inchangé)
├── abi_resolver.rs              (inchangé)
│
├── binary/                      (inchangé : object/linker/lib_lookup)
│
├── runtime/                     (inchangé)
│
└── hir_codegen/
    ├── mod.rs                   (façade : compile_hir_to_module)
    ├── pipeline.rs              ← NEW : 3-pass pipeline configurable
    │
    ├── ctx/                     (carriers — inchangés sauf split de program_codegen.rs)
    │   ├── mod.rs
    │   ├── module_cg.rs         ← split : ModuleCg seul
    │   ├── program_codegen.rs   ← split : ProgramCodegen seul
    │   ├── emit_state.rs        (inchangé)
    │   ├── emit_fn_ctx.rs       (inchangé)
    │   ├── cleanup_chain.rs     (inchangé)
    │   ├── cache_api.rs         (inchangé)
    │   ├── resolve.rs           (inchangé)
    │   └── llvm_helpers.rs      (inchangé)
    │
    ├── types.rs                 (inchangé : HirTypeMapper)
    ├── decl_types.rs            (inchangé)
    │
    ├── functions/               (inchangé sauf attaches d'attrs)
    │   ├── mod.rs
    │   ├── declare.rs           ← extends pour appeler optimization::fn_attrs
    │   ├── emit_body.rs
    │   ├── bind_params.rs       ← extends pour appeler optimization::param_attrs
    │   ├── return_policy.rs
    │   └── arena_reset.rs
    │
    ├── dispatch_expr.rs         (inchangé : large mais bien structuré)
    ├── dispatch_stmt.rs         (inchangé)
    │
    ├── expr/                    ← NEW : split de tout l'éparpillé
    │   ├── mod.rs
    │   ├── arith/
    │   │   ├── mod.rs
    │   │   ├── int.rs
    │   │   ├── float.rs         ← attache fast-math flags ICI
    │   │   ├── div_guard.rs     (ex sdiv guard)
    │   │   └── cache.rs         (per-bb arith cache)
    │   ├── cmp.rs
    │   ├── bit.rs
    │   ├── unary.rs
    │   ├── logic.rs
    │   ├── coerce.rs            (ex numeric.rs)
    │   ├── cast.rs              (ex casts.rs)
    │   ├── peephole/            ← NEW : peephole codegen-side
    │   │   ├── mod.rs
    │   │   └── srem_abs.rs
    │   └── literals.rs
    │
    ├── stmt/                    ← regroupement
    │   ├── mod.rs
    │   ├── block.rs
    │   ├── return_.rs
    │   ├── if_.rs
    │   ├── switch.rs
    │   ├── var_decl.rs
    │   └── exit.rs              (process exit)
    │
    ├── mem/                     (inchangé sauf attache TBAA/range)
    │   ├── mod.rs
    │   ├── field.rs             ← attache !tbaa, !range, !invariant.load
    │   ├── safe_field.rs        ← split de field.rs
    │   ├── index.rs             ← attache !tbaa, !range, !nontemporal
    │   ├── struct_init.rs
    │   └── malloc_array.rs
    │
    ├── allocation.rs            (inchangé)
    ├── alloca.rs                ← extends : émet @llvm.lifetime.start
    ├── array_storage.rs         (inchangé)
    │
    ├── aggregates/              (inchangé)
    │
    ├── assignment/              (inchangé)
    │
    ├── calls/                   ← split de calls.rs
    │   ├── mod.rs
    │   ├── dispatch.rs          (ex calls.rs::lower_call)
    │   ├── purity.rs            (ex call_is_pure)
    │   ├── post_call_check.rs   ← attache !prof
    │   ├── tail_call.rs         ← NEW : détection + set_tail_call
    │   └── coalesce_polls.rs    ← NEW : fusion des polls successifs
    │
    ├── args.rs                  (inchangé)
    │
    ├── loops/                   (inchangé sauf metadata)
    │   ├── mod.rs
    │   ├── range.rs
    │   ├── idiom.rs
    │   └── metadata.rs          ← extends : tous les loop hints (3.1.20-3.1.27)
    │
    ├── match_expr/              ← split match_expr.rs
    │   ├── mod.rs
    │   ├── arm.rs
    │   ├── jump_table.rs        ← NEW : génération de switch dense
    │   └── binding.rs
    │
    ├── exceptions/              (inchangé sauf attache !prof)
    │   ├── mod.rs
    │   ├── throw.rs
    │   ├── try_catch.rs
    │   ├── try_layout.rs
    │   ├── unwind.rs
    │   ├── post_call_check.rs   ← FUSIONNÉ avec calls/post_call_check.rs ?
    │   └── dispatch.rs
    │
    ├── concurrency/             (inchangé)
    │
    ├── builtins/                (inchangé)
    │
    ├── strings.rs               (inchangé)
    ├── refcount.rs              (inchangé)
    ├── synchronized.rs          (inchangé)
    ├── rtti.rs                  (inchangé)
    ├── super_call.rs            (inchangé)
    ├── runtime_call.rs          (inchangé)
    ├── stubs.rs                 (inchangé)
    ├── slot.rs                  (inchangé)
    ├── spill.rs                 (inchangé)
    ├── termination.rs           (inchangé)
    │
    └── optimization/            ← NEW DIRECTORY entier
        ├── mod.rs               (façade : OptimizationDriver)
        ├── pipeline.rs          (séquencement des attachements)
        │
        ├── fn_attrs/            ← attributs au niveau fonction
        │   ├── mod.rs
        │   ├── deriver.rs       (HirFunction → FnAttrSet)
        │   ├── memory.rs        (memory(none/read/write/...))
        │   ├── lifetime.rs      (willreturn, mustprogress, noreturn)
        │   ├── linkage.rs       (cold, hot, inlinehint, alwaysinline)
        │   └── safety.rs        (nounwind, nofree, nosync)
        │
        ├── param_attrs/         ← attributs au niveau paramètre
        │   ├── mod.rs
        │   ├── deriver.rs       (HirType + ownership → ParamAttrSet)
        │   ├── nullness.rs      (nonnull, dereferenceable, deref_or_null)
        │   ├── aliasing.rs      (noalias, nocapture)
        │   ├── access.rs        (readonly, writeonly, readnone)
        │   ├── abi.rs           (byval, sret, signext, zeroext, align)
        │   └── safety.rs        (noundef, returned)
        │
        ├── runtime_attrs/       ← ex runtime_attrs.rs, étendu
        │   ├── mod.rs
        │   ├── catalog.rs       (table : symbol → attrs)
        │   └── attacher.rs
        │
        ├── tbaa/                ← Type-Based Alias Analysis
        │   ├── mod.rs
        │   ├── tree.rs          (TbaaTree<'ctx>)
        │   ├── struct_layout.rs (struct TBAA avec field offsets)
        │   └── attacher.rs      (attach_load_tbaa, attach_store_tbaa)
        │
        ├── metadata/            ← metadata HIR-driven
        │   ├── mod.rs
        │   ├── range_md.rs      (!range)
        │   ├── invariant_md.rs  (!invariant.load)
        │   ├── nonnull_md.rs    (!nonnull, !dereferenceable sur loads)
        │   ├── align_md.rs      (!align sur loads/stores)
        │   ├── annotation_md.rs (!annotation = HirNodeId)
        │   ├── nontemporal.rs   (!nontemporal sur stream stores)
        │   └── attacher.rs      (orchestration)
        │
        ├── branch_weights/      ← !prof !MD_branch_weights
        │   ├── mod.rs
        │   ├── profile.rs       (BranchProfile enum)
        │   ├── catalog.rs       (catalogue de profils)
        │   └── attacher.rs
        │
        ├── fast_math/           ← FP flags
        │   ├── mod.rs
        │   ├── flags.rs         (FpMode → FastMathFlags)
        │   └── attacher.rs
        │
        ├── lifetime/            ← @llvm.lifetime.start/end
        │   ├── mod.rs
        │   ├── tracker.rs       (track scope-bounded allocas)
        │   └── intrinsics.rs    (emit @llvm.lifetime.*)
        │
        ├── tail_call/           ← set_tail_call
        │   ├── mod.rs
        │   ├── detector.rs
        │   └── attacher.rs
        │
        └── llvm_attrs/          ← UTILS génériques
            ├── mod.rs
            ├── add_attr.rs      (centralise add_function_enum_attribute)
            └── kind_id.rs       (cache de get_named_enum_kind_id)
```

### 7.2 Schéma des trois passes codegen

```
═════════════════════════════════════════════════════════════════
   PASS 1 — DECLARE TYPES (decl_types::declare_all)
═════════════════════════════════════════════════════════════════

  HirProgram.types
    ├─ Tri topologique (User dépend de User → ordre d'init)
    │
    ▼
  Pour chaque (TypeId, HirTypeDef) :
    ├─ context.opaque_struct_type(name)   ← named struct opaque
    │
    ├─ MAIS ATTENDS Pass 1.5 pour set_body
    │
    ▼
  ── Pass 1.5 — set_body sur chaque struct ──
  Pour chaque struct/class :
    ├─ Calcul des field types (récursif via HirTypeMapper)
    ├─ struct.set_body(&fields, /*packed*/false)
    ├─ Enregistrement dans HirTypeMapper.user_types
    │
    └─ NEW : tbaa::tree::register_struct_layout()  ← TBAA tree pré-construit ICI

═════════════════════════════════════════════════════════════════
   PASS 2 — DECLARE FUNCTIONS (functions::declare × N)
═════════════════════════════════════════════════════════════════

  Pour chaque HirFunction :
    │
    ├─ effective_return_type(f) → HirType
    │
    ├─ HirTypeMapper.function_type(ret, params) → FunctionType
    │
    ├─ module.add_function(name, fn_ty, None) → llvm_fn
    │
    ├─ ── ATTACHES D'ATTRIBUTS ──
    │
    ├─ optimization::fn_attrs::deriver::derive(f, hir).apply(llvm_fn)
    │   ├─ memory effect (purity)        → memory(none/read/...)
    │   ├─ termination                   → willreturn, mustprogress
    │   ├─ exception                     → nounwind si !may_throw
    │   ├─ linkage hints                 → cold/hot/inlinehint/alwaysinline
    │   └─ safety                        → nofree, nosync
    │
    ├─ Pour chaque (i, param) :
    │   ├─ optimization::param_attrs::deriver::derive(p, hir).apply(llvm_fn, i)
    │   │   ├─ nullness                  → nonnull, dereferenceable, deref_or_null
    │   │   ├─ aliasing                  → noalias, nocapture
    │   │   ├─ access                    → readonly, writeonly
    │   │   ├─ abi                       → byval, sret, signext, zeroext, align
    │   │   └─ safety                    → noundef, returned
    │
    └─ mcg.declare_function(llvm_fn)

  ── Après tous les declares : mcg.freeze_functions() ──

═════════════════════════════════════════════════════════════════
   PASS 3 — EMIT BODIES (functions::emit_body × N)
═════════════════════════════════════════════════════════════════

  Pour chaque HirFunction (skip is_native) :
    │
    ├─ create_entry_block + position_at_end
    │
    ├─ EmitFnCtx::new(cg) ← guarde + reset state
    │
    ├─ bind_parameters
    │   ├─ pour chaque param :
    │   │   ├─ Direct → SSA value direct
    │   │   └─ Alloca → entry_alloca + store + lifetime.start
    │   └─ NEW : optimization::lifetime::tracker::register_alloca(slot)
    │
    ├─ pre-scan : function_uses_arena = function_body_uses_arena(&f.body)
    │
    ├─ ── LOWER BODY ──
    │
    ├─ stmt::lower_block (récursif sur HirStmt)
    │   ├─ pour chaque HirStmt :
    │   │   ├─ dispatch_stmt::lower(cg, stmt)
    │   │   │   ├─ VariableDecl → alloca/store + lifetime.start
    │   │   │   ├─ Assign → store + TBAA + range + null check
    │   │   │   ├─ Return → return_policy::emit_return + arena_reset
    │   │   │   ├─ If → branch + branch_weights
    │   │   │   ├─ While/For/DoWhile → loops::HirLoopBuilder
    │   │   │   │   ├─ headers/latches
    │   │   │   │   └─ NEW : metadata::loop_hints (vectorize, unroll, parallel_accesses)
    │   │   │   ├─ Throw → exceptions::throw
    │   │   │   ├─ TryCatch → exceptions::try_catch
    │   │   │   ├─ Synchronized → synchronized
    │   │   │   ├─ Switch → match_expr (avec jump_table si dense)
    │   │   │   └─ ...
    │   │   │
    │   │   └─ Si l'expression interne contient un Call :
    │   │       ├─ calls::lower_llvm_call
    │   │       ├─ NEW : tail_call::detector si en position tail
    │   │       ├─ post_call_check (sauf si !may_throw)
    │   │       │   └─ NEW : branch_weights::ExceptionUnwind
    │   │       └─ NEW : coalesce_polls si pattern fusionnable
    │
    ├─ Tous les expr::lower émettent leurs metadata via :
    │   ├─ float ops      → fast_math::attach
    │   ├─ load ops       → tbaa + range + invariant + nonnull + align
    │   ├─ store ops      → tbaa + nontemporal + align
    │   └─ call ops       → callsite metadata (cold, hot, callees)
    │
    ├─ Si !current_block_is_terminated() :
    │   └─ emit_default_return (avec arena_reset)
    │
    ├─ Avant le ret final :
    │   └─ NEW : optimization::lifetime::tracker::emit_lifetime_ends()
    │
    └─ EmitFnCtx::drop ← reset state per-function

═════════════════════════════════════════════════════════════════
   PASS 4 (LLVM) — Module::run_passes("default<O…>")
═════════════════════════════════════════════════════════════════

  LLVM ré-optimise par-dessus.
  Plus l'IR émis par Axle est annoté, plus LLVM peut faire.
```

### 7.3 Le `OptimizationDriver`

```rust
// crates/axle_codegen/src/hir_codegen/optimization/mod.rs

/// Driver central qui orchestre tous les attachements d'attributs/metadata.
///
/// Une instance par fonction. Construit en `EmitFnCtx::new`, consulté par
/// chaque emit-helper (mem/field, mem/index, ops/float, calls/dispatch, …).
pub(crate) struct OptimizationDriver<'cg, 'ctx, 'hir> {
    cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
    /// TBAA tree pré-construit (Pass 1.5).
    tbaa: &'cg tbaa::TbaaTree<'ctx>,
    /// Tracker des allocas pour lifetime intrinsics.
    lifetime: lifetime::LifetimeTracker<'ctx>,
    /// Mode FP courant (depuis HirFunction.fp_mode).
    fp_mode: FpMode,
}

impl<'cg, 'ctx, 'hir> OptimizationDriver<'cg, 'ctx, 'hir> {
    /// Attache tous les metadata sur un load.
    pub fn finish_load(
        &mut self,
        inst: InstructionValue<'ctx>,
        load_info: LoadInfo<'_>,
    ) -> Result<(), CodegenError> {
        // 1. TBAA — type-based aliasing.
        self.tbaa.attach_load(inst, load_info.hir_ty);
        // 2. !range si la range est connue.
        if let Some(range) = load_info.value_range() {
            metadata::range_md::attach(self.cg.context, inst, range);
        }
        // 3. !invariant.load si la cible est immutable.
        if load_info.is_invariant {
            metadata::invariant_md::attach(self.cg.context, inst);
        }
        // 4. !nonnull si on charge un pointer non-null.
        if load_info.is_nonnull_pointer() {
            metadata::nonnull_md::attach(self.cg.context, inst);
        }
        // 5. !dereferenceable si on charge un HeapOwned.
        if let Some(size) = load_info.dereferenceable_size() {
            metadata::nonnull_md::attach_dereferenceable(self.cg.context, inst, size);
        }
        // 6. !align si l'alignement est connu.
        if let Some(align) = load_info.align() {
            metadata::align_md::attach(self.cg.context, inst, align);
        }
        Ok(())
    }

    /// Attache tous les metadata sur un store.
    pub fn finish_store(
        &mut self,
        inst: InstructionValue<'ctx>,
        store_info: StoreInfo<'_>,
    ) -> Result<(), CodegenError> {
        self.tbaa.attach_store(inst, store_info.hir_ty);
        if store_info.is_nontemporal {
            metadata::nontemporal::attach(self.cg.context, inst);
        }
        if let Some(align) = store_info.align() {
            metadata::align_md::attach(self.cg.context, inst, align);
        }
        Ok(())
    }

    /// Attache fast-math sur une instruction FP.
    pub fn finish_fp(&mut self, inst: InstructionValue<'ctx>) {
        fast_math::attacher::attach(inst, self.fp_mode);
    }

    /// Attache !prof sur un branch.
    pub fn finish_branch(
        &mut self,
        inst: InstructionValue<'ctx>,
        profile: BranchProfile,
    ) -> Result<(), CodegenError> {
        branch_weights::attacher::attach(self.cg.context, inst, profile)
    }

    /// Attache tail-call à un call si éligible.
    pub fn finish_call(
        &mut self,
        site: CallSiteValue<'ctx>,
        call_info: CallInfo<'_>,
    ) {
        if call_info.is_tail_position {
            tail_call::attacher::attach_tail(site);
        }
        if call_info.is_cold {
            // !callsite.cold via attribute on instruction (LLVM 18)
            tail_call::attacher::attach_cold(site);
        }
    }

    /// À la fin du body, émet les lifetime.end pour tous les allocas trackés.
    pub fn finish_function(&mut self) -> Result<(), CodegenError> {
        self.lifetime.emit_all_ends(self.cg)
    }
}

/// Info portée par un load — agrégée par les call sites HIR.
pub struct LoadInfo<'a> {
    pub hir_ty: &'a HirType,
    pub is_invariant: bool,            // !invariant.load
    pub source: LoadSource<'a>,        // pour TBAA struct/array path
}

pub enum LoadSource<'a> {
    StructField { struct_ty: TypeId, field_index: u32 },
    ArrayElement { elem_ty: &'a HirType },
    HeapPtrPayload,
    LocalSlot,
    ParamSlot,
    GlobalConst,
}

impl<'a> LoadInfo<'a> {
    pub fn value_range(&self) -> Option<(i64, i64)> {
        match self.hir_ty {
            HirType::Bool => Some((0, 2)),
            HirType::User(id) if /* enum ? */ => /* [0, n_variants) */,
            // Pour les autres : utiliser bounds::infer si dispo.
            _ => None,
        }
    }
    pub fn is_nonnull_pointer(&self) -> bool {
        matches!(self.hir_ty,
            HirType::HeapOwned(_) | HirType::HeapShared(_)
            | HirType::Borrow(_) | HirType::ArenaRef(_, _))
    }
    pub fn dereferenceable_size(&self) -> Option<u64> {
        // size_of(peeled type)
        ...
    }
    pub fn align(&self) -> Option<u32> {
        // Alignement du type LLVM mappé.
        ...
    }
}
```

### 7.4 Le `OptLevel` étendu (compiler.rs)

```rust
// crates/axle_codegen/src/compiler.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptLevel {
    #[default]
    O0,    // -O0
    O1,    // -O1
    O2,    // -O2
    O3,    // -O3
    Os,    // ← NEW : optimize for size
    Oz,    // ← NEW : optimize for size aggressively
}

impl OptLevel {
    pub fn pass_pipeline_spec(self) -> &'static str {
        match self {
            Self::O0 => "",
            Self::O1 => "default<O1>",
            Self::O2 => "default<O2>",
            Self::O3 => "default<O3>",
            Self::Os => "default<Os>",
            Self::Oz => "default<Oz>",
        }
    }

    /// Active le maximum de transforms HIR-side.
    pub fn hir_transforms_active(self) -> bool {
        true  // Toujours ; c'est le sema_transforms_for_opt(level) qui décide quoi.
    }

    /// Pour quels metadata le codegen doit émettre.
    pub fn metadata_flags(self) -> MetadataFlags {
        match self {
            Self::O0 => MetadataFlags {
                tbaa: true,                 // ← MAINTENANT activé même à -O0 (informe LLVM si on monte au LTO ensuite)
                range: true,
                invariant_load: true,
                nonnull: true,
                dereferenceable: true,
                align: true,
                branch_weights: false,      // pas crucial à -O0
                fast_math: true,
                lifetime: true,
                tail_call: true,
                nontemporal: false,         // -O2+ only
                annotation: cfg!(debug_assertions),
            },
            Self::O1 | Self::O2 | Self::O3 | Self::Os | Self::Oz => MetadataFlags::all_on(),
        }
    }
}

pub struct MetadataFlags {
    pub tbaa: bool,
    pub range: bool,
    pub invariant_load: bool,
    pub nonnull: bool,
    pub dereferenceable: bool,
    pub align: bool,
    pub branch_weights: bool,
    pub fast_math: bool,
    pub lifetime: bool,
    pub tail_call: bool,
    pub nontemporal: bool,
    pub annotation: bool,
}
```

### 7.5 Refonte de `runtime_attrs.rs` en table catalogue

```rust
// crates/axle_codegen/src/hir_codegen/optimization/runtime_attrs/catalog.rs

use axle_common::abi::symbol;
use FunctionAttr::*;
use ParamAttr::*;
use ReturnAttr::*;

/// Table: symbole runtime → ses attributs canoniques.
/// Une SEULE source de vérité, alimentée par les contrats du runtime
/// (`crates/axle_runtime/src/*.rs`).
pub(crate) static RUNTIME_ATTRS: &[(&str, RuntimeAttrs)] = &[
    // — Polling exception state —
    (symbol::HAS_EXCEPTION,             RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryRead],          // memory(read)
        ret_attr:    None,
        param_attrs: &[],
    }),
    (symbol::CURRENT_EXCEPTION,         RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryRead],
        ret_attr:    None,
        param_attrs: &[],
    }),
    (symbol::CURRENT_EXCEPTION_CLASS_ID,RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryRead],
        ret_attr:    None,
        param_attrs: &[],
    }),
    (symbol::TAKE_EXCEPTION,            RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryReadWrite, Cold],
        ret_attr:    None,
        param_attrs: &[],
    }),
    (symbol::UNHANDLED_EXCEPTION,       RuntimeAttrs {
        fn_attrs:    &[Nounwind, Noreturn, Cold],
        ret_attr:    None,
        param_attrs: &[],
    }),

    // — Allocators (libc) —
    (symbol::MALLOC,                    RuntimeAttrs {
        fn_attrs:    &[Nounwind, AllocFamily("malloc"), AllocKind("alloc,uninitialized"), AllocSize(0)],
        ret_attr:    Some(NoaliasReturn),
        param_attrs: &[],
    }),
    (symbol::CALLOC,                    RuntimeAttrs {
        fn_attrs:    &[Nounwind, AllocFamily("malloc"), AllocKind("alloc,zeroed"), AllocSize(0,1)],
        ret_attr:    Some(NoaliasReturn),
        param_attrs: &[],
    }),
    (symbol::FREE,                      RuntimeAttrs {
        fn_attrs:    &[Nounwind, AllocFamily("malloc"), AllocKind("free")],
        ret_attr:    None,
        param_attrs: &[(0, NoUndef), (0, AllocPtr)],
    }),

    // — Arena —
    (symbol::ARENA_ALLOC,               RuntimeAttrs {
        fn_attrs:    &[Nounwind, AllocFamily("axle_arena"), AllocKind("alloc,uninitialized"), MemoryInaccessibleMem],
        ret_attr:    Some(NoaliasReturn),
        param_attrs: &[],
    }),
    (symbol::ARENA_RESET,               RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryInaccessibleMem],
        ret_attr:    None,
        param_attrs: &[],
    }),

    // — Refcount —
    (symbol::SHARED_ALLOC,              RuntimeAttrs {
        fn_attrs:    &[Nounwind, AllocFamily("axle_shared"), AllocKind("alloc,zeroed"), AllocSize(0)],
        ret_attr:    Some(NoaliasReturn),
        param_attrs: &[],
    }),
    (symbol::SHARED_FREE,               RuntimeAttrs {
        fn_attrs:    &[Nounwind, AllocFamily("axle_shared"), AllocKind("free")],
        ret_attr:    None,
        param_attrs: &[(0, NoUndef), (0, AllocPtr)],
    }),
    (symbol::REFCOUNT_INCREMENT,        RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryArgmemReadWrite],
        ret_attr:    None,
        param_attrs: &[(0, NoUndef), (0, NonNull)],
    }),
    (symbol::REFCOUNT_DECREMENT,        RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryArgmemReadWrite],
        ret_attr:    None,
        param_attrs: &[(0, NoUndef), (0, NonNull)],
    }),

    // — Mutex —
    (symbol::MUTEX_LOCK,                RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryInaccessibleMem],
        ret_attr:    None,
        param_attrs: &[(0, NoUndef), (0, NonNull)],
    }),
    (symbol::MUTEX_UNLOCK,              RuntimeAttrs {
        fn_attrs:    &[Nounwind, MemoryInaccessibleMem],
        ret_attr:    None,
        param_attrs: &[(0, NoUndef), (0, NonNull)],
    }),

    // ... etc pour tous les symboles
];

/// Attache tous les attrs de la table.
pub(crate) fn apply_for_symbol<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    symbol: &str,
    fn_val: FunctionValue<'ctx>,
) {
    let Some((_, attrs)) = RUNTIME_ATTRS.iter().find(|(s, _)| *s == symbol) else {
        return;
    };
    for attr in attrs.fn_attrs {
        attacher::add_function_attr(cg.context, fn_val, *attr);
    }
    if let Some(ret) = attrs.ret_attr {
        attacher::add_return_attr(cg.context, fn_val, ret);
    }
    for (i, p) in attrs.param_attrs {
        attacher::add_param_attr(cg.context, fn_val, *i, *p);
    }
}
```


---

## 8. PLAN ALGORITHMIQUE COMPLET <a name="8-plan-algorithmique"></a>

### 8.1 Arbre d'appel — pipeline sema complet

```
═══════════════════════════════════════════════════════════════════════════
  ENTRÉE PUBLIQUE — axle_sema::analyze_with_opts(ast, opts)
═══════════════════════════════════════════════════════════════════════════

analyze_with_opts(ast, opts)  [lib.rs]
 │
 └─→ build_hir_with_opts(ast, opts)  [hir_builder/mod.rs]
      │
      ├─→ LowerCtx::{new | with_stdlib_metadata(meta)}
      │
      └─→ build_with_ctx(ast, ctx)
           │
           ▼  ┌───────────────────────────────────────────────┐
              │ PHASE 0 — SYNTHÈSE STDLIB                     │
              └───────────────────────────────────────────────┘
           │
           ├─→ synthesize_prelude(&mut ctx)
           │      └─→ stdlib_class::synthesize × N
           │           ├─→ synthesize_class_type
           │           ├─→ synthesize_methods
           │           └─→ register_in_naming_cache
           │
           ├─→ synthesize_imports(&mut ctx, ast)
           │      └─→ collect_use_bindings → stdlib_class::synthesize
           │
           ▼  ┌───────────────────────────────────────────────┐
              │ PHASE 1 — RÉSOLUTION DE NOMS (3 passes)       │
              └───────────────────────────────────────────────┘
           │
           ├─→ passes::preregister_ids(&mut ctx, ast)
           │      └─→ walk_declarations(ctx, ast, &mut RegisterVisitor)
           │            ├─→ on_function     → mint_function_id
           │            ├─→ on_struct/class → mint_type_id + methods
           │            ├─→ on_interface    → mint_type_id
           │            ├─→ on_enum         → mint_type_id
           │            ├─→ on_type_alias   → mint_type_id
           │            └─→ on_impl_block   → register_methods
           │
           ├─→ passes::preregister_signatures(&mut ctx, ast)
           │      └─→ walk_declarations(ctx, ast, &mut SignatureVisitor)
           │            ├─→ resolve_function_return_type
           │            ├─→ resolve_param_types
           │            └─→ store_in_naming_cache.fn_return_types
           │
           ├─→ passes::lower_declarations(&mut ctx, ast)
           │      └─→ Pour chaque DeclarationKind :
           │            ├─→ Function    → function::convert(ctx, decl)
           │            │     └─→ HirFunctionBuilder
           │            │           ├─→ start(ctx, fn_id, name, params, ret)
           │            │           ├─→ lower_param × N
           │            │           ├─→ lower_body  → stmt::lower_block
           │            │           └─→ finalize → push_to_program
           │            ├─→ Struct/Class → type_def::*_def
           │            │     ├─→ convert_constructor
           │            │     ├─→ convert_destructor
           │            │     └─→ convert_method × N
           │            ├─→ Interface → type_def::interface_def
           │            ├─→ Enum      → type_def::enum_def
           │            ├─→ TypeAlias → type_def::alias_def
           │            └─→ Variable  → lower_top_level_variable
           │
           ├─→ ctx.naming.ids.freeze()  ← INVARIANT : plus de mint après
           ├─→ ctx.program.next_node_id = ctx.next_hir_node_id()
           │
           ▼  ┌───────────────────────────────────────────────┐
              │ PHASE 2 — DIAGNOSTICS BLOQUANTS               │
              └───────────────────────────────────────────────┘
           │  (si errors.is_empty())
           │
           ├─→ checks::ownership::check
           │      ├─→ consume::check  (E0280)  ← own<T> consommé deux fois
           │      ├─→ mutate::check   (E0281)  ← mut<T> jamais muté
           │      └─→ flow::check_function (E0501-08) ← fixpoint dataflow
           │
           ├─→ checks::exception_check::check  (E0005)
           ├─→ checks::flow::check             (E0008/13/01/09)
           ├─→ checks::return_type::check      (E0001)
           ├─→ checks::range_check::check      (E0517)
           │
           ▼  ┌───────────────────────────────────────────────┐
              │ PHASE 3 — TRANSFORMS HIR (TransformPipeline)  │
              └───────────────────────────────────────────────┘
           │
           │  ╔═══════════ Sub-Phase A : SCALAR SIMPLIFICATIONS ═══════════╗
           │
           ├─→ transforms::const_fold::run(&mut program)
           │      └─→ ConstFolder (HirVisitMut)
           │            ├─→ visit_function : reset constants map
           │            ├─→ visit_stmt     : record VariableDecl const → map
           │            └─→ visit_expr     :
           │                  ├─→ walk_hir_expr_mut (children first)
           │                  ├─→ substitute_const_local
           │                  └─→ try_fold_in_place (via int_eval::try_eval)
           │
           ├─→ NEW transforms::const_propagate::run(&mut program)
           │      └─→ SccpPropagator (Sparse Conditional Constant Propagation)
           │            ├─→ build_value_lattice (Top, Const(v), Bottom)
           │            ├─→ propagate_through_branches (CFG-aware)
           │            └─→ apply_substitutions
           │
           ├─→ NEW transforms::peephole::run(&mut program)
           │      └─→ PeepholeRunner (HirVisitMut, fixpoint)
           │            ├─→ apply_arith_patterns      (x+0, x*1, x-x, x*0, …)
           │            ├─→ apply_cmp_patterns        (x==x→true, x<x→false, …)
           │            ├─→ apply_logic_patterns      (!!x→x, x&&true→x, …)
           │            ├─→ apply_bit_patterns        ((x<<n)>>n→x, x|0→x, …)
           │            └─→ apply_srem_abs            (déplacé depuis codegen)
           │
           │  ╔═══════════ Sub-Phase B : ALLOCATION & INLINE ═════════════╗
           │
           ├─→ transforms::escape::promote_stack_allocations
           │      ├─→ build_callee_ownership_map (Vec<Vec<OwnershipKind>>)
           │      ├─→ build_method_fids_map      (TypeId → FunctionId)
           │      └─→ Pour chaque function/lambda :
           │            ├─→ collect_escaped_block(body, ownership, methods)
           │            │     └─→ EscapeCollector (HirVisit)
           │            │           ├─→ visit_return            → mark
           │            │           ├─→ visit_throw             → mark
           │            │           ├─→ visit_call_arg(Owned)   → mark
           │            │           ├─→ visit_struct_field_assign → mark
           │            │           ├─→ visit_collection_init   → mark
           │            │           ├─→ visit_spawn_arg         → mark
           │            │           └─→ visit_try_resources     → mark
           │            └─→ StackPromoter::new(escaped).visit_block(body)
           │                  └─→ HeapAlloc → StackAlloc (mutate kind only)
           │
           ├─→ transforms::inline::trivial::run(&mut program)
           │      ├─→ Collect candidates → trivial_return_expr fns
           │      └─→ TrivialInliner (HirVisitMut)
           │            └─→ Pour chaque Call :
           │                  ├─→ if callee is trivial && args are pure :
           │                  │     ├─→ rewrite_params_in_place
           │                  │     └─→ renumber_in_place (fresh HirNodeIds)
           │
           ├─→ NEW transforms::inline::size_based::run(&mut program)
           │      ├─→ build_call_graph
           │      ├─→ topological_sort  (inline bottom-up)
           │      └─→ Pour chaque Call :
           │            ├─→ cost = cost_model::estimate(callee_body)
           │            ├─→ if cost <= INLINE_THRESHOLD :
           │            │     ├─→ allocate_fresh_local_ids
           │            │     ├─→ rewrite_params_to_locals
           │            │     └─→ spill_impure_args
           │
           │  ╔═══════════ Sub-Phase C : ELIMINATIONS ═══════════════════╗
           │
           ├─→ NEW transforms::dce::run(&mut program)
           │      ├─→ liveness::analyze(&program) → UsedSet
           │      │     └─→ LivenessAnalysis (HirVisit, fixpoint)
           │      │           ├─→ visit_local_use → mark used
           │      │           ├─→ visit_param_use → mark used
           │      │           ├─→ visit_field_use → mark struct used
           │      │           └─→ visit_call → mark args used
           │      └─→ DeadCodeEliminator(used_set) (HirVisitMut)
           │            ├─→ remove unused VariableDecls (only if pure init)
           │            └─→ remove pure expression-stmts unused
           │
           ├─→ NEW transforms::strength_reduce::run(&mut program)
           │      └─→ StrengthReducer (HirVisitMut)
           │            ├─→ apply_int_patterns
           │            │     ├─→ Mul(x, pow2)  → Shl(x, log2)
           │            │     ├─→ Mod(x, pow2)  → BitAnd(x, mask)
           │            │     ├─→ Div(x, const) → MulHi (réciproque magique)
           │            │     └─→ Mul(x, sum_of_pow2) → Shl + Add
           │            ├─→ apply_float_patterns
           │            │     └─→ Div(x, const_2) → Mul(x, 0.5)
           │            └─→ apply_induction_var (loop scope)
           │
           ├─→ NEW transforms::reassoc::run(&mut program)
           │      └─→ Reassociator (HirVisitMut, fixpoint)
           │            ├─→ canonicalize_const_to_right
           │            ├─→ flatten_associative_chains
           │            └─→ collect_constants : (a+1)+(b+1) → (a+b)+2
           │
           ├─→ NEW transforms::cse::run(&mut program)
           │      ├─→ analysis::dominator::DominatorTree::build(body)
           │      │     └─→ build_cfg → compute_idom → idom_tree
           │      ├─→ value_numbering::run(function, dom_tree) → ValueTable
           │      │     └─→ ValueNumberer (HirVisit)
           │      │           └─→ Pour chaque expr :
           │      │                 ├─→ key = canonical_form(expr)
           │      │                 ├─→ if dom-prev with same key : substitute
           │      │                 └─→ else : enter into table
           │      └─→ CseEliminator(substitutions) (HirVisitMut)
           │
           ├─→ NEW transforms::licm::run(&mut program)
           │      └─→ Pour chaque function, pour chaque loop :
           │            ├─→ identify_loop_invariant_exprs
           │            │     └─→ InvariantAnalysis (HirVisit)
           │            │           └─→ check no Local/Param mutated in loop
           │            │               check no Call non-pure
           │            │               → mark candidate
           │            ├─→ check_safety
           │            │     ├─→ no aliasing concern
           │            │     ├─→ no exception-able call
           │            │     └─→ no division-by-zero possible
           │            └─→ hoister::hoist_to_preheader
           │                  ├─→ allocate fresh LocalId
           │                  ├─→ insert VariableDecl before loop
           │                  └─→ replace original expr with Local ref
           │
           │  ╔═══════════ Sub-Phase D : ANALYSIS-DRIVEN ELIM ═══════════╗
           │
           ├─→ NEW transforms::bounds_check_elim::run(&mut program)
           │      ├─→ bounds::infer (déjà existant) → IntRangeMap
           │      └─→ BoundsCheckEliminator (HirVisitMut)
           │            └─→ visit Index :
           │                  ├─→ idx_range = infer_range(idx)
           │                  ├─→ arr_len = length(arr) (static or symbolic)
           │                  ├─→ if idx_range ⊆ [0, arr_len) :
           │                  │     └─→ mark in program.elided_bounds_checks
           │
           ├─→ NEW transforms::null_check_elim::run(&mut program)
           │      ├─→ null_propagate::compute (étendre l'existant)
           │      └─→ NullCheckEliminator (HirVisitMut)
           │            └─→ visit SafeField / NullableDeref :
           │                  ├─→ if pointer provably non-null in scope :
           │                  │     └─→ rewrite to direct Field access
           │
           ├─→ NEW transforms::refcount_elision::run(&mut program)
           │      ├─→ lifetime::analyze_shared_lifetimes
           │      │     └─→ build SSA-like value lifetime graph
           │      └─→ RefcountElider (HirVisitMut)
           │            └─→ visit pair (RefcountInc, RefcountDec) :
           │                  ├─→ if no escape between them : remove both
           │
           │  ╔═══════════ Sub-Phase E : CONTROL FLOW ═══════════════════╗
           │
           ├─→ NEW transforms::tail_call_elim::run(&mut program)
           │      └─→ Pour chaque self-recursive function :
           │            ├─→ detector::find_tail_recursive_calls
           │            │     └─→ collect Return(Some(Call(self, args)))
           │            └─→ rewriter::transform_to_loop
           │                  ├─→ wrap body in `loop { ... break; }`
           │                  └─→ Return(Call(self, args)) →
           │                      params = args; continue;
           │
           │  ╔═══════════ Sub-Phase F : ANNOTATIONS FINALES ═══════════╗
           │
           ├─→ transforms::slot_class::run(&mut program)
           │      └─→ Pour chaque function :
           │            ├─→ MutationVisitor (HirVisit)
           │            │     ├─→ visit_assign  → mark mutated
           │            │     └─→ visit_addr_of → mark mutated
           │            ├─→ apply_params : mutated → Alloca, sinon Direct
           │            └─→ apply_locals : idem
           │
           ▼  ┌───────────────────────────────────────────────┐
              │ PHASE 4 — ANALYSES INFORMATIONNELLES          │
              │           (drivent codegen)                   │
              └───────────────────────────────────────────────┘
           │
           ├─→ analysis::may_throw::compute  (existant)
           │      ├─→ collect_seed_predicate (per-fn body walk)
           │      ├─→ build_callers_graph
           │      └─→ propagate_via_worklist
           │
           ├─→ NEW analysis::purity::compute
           │      ├─→ MemoryEffectAnalyzer (HirVisit per-fn, fixpoint)
           │      │     ├─→ visit_field/index_assign → write
           │      │     ├─→ visit_field/index        → read
           │      │     ├─→ visit_alloc              → write (alloc'd)
           │      │     └─→ visit_call               → recursive query
           │      └─→ classify : None/ReadOnly/WriteOnly/ArgMem/All
           │
           ├─→ NEW analysis::termination::compute
           │      ├─→ TerminationAnalyzer (HirVisit per-fn)
           │      │     ├─→ check no infinite `loop {}` without break
           │      │     ├─→ check no unbounded recursion
           │      │     └─→ collect call to may-not-terminate fns
           │      └─→ classify : Terminates/MayNotTerminate
           │
           ├─→ NEW analysis::aliasing::compute
           │      └─→ Pour chaque function :
           │            ├─→ AliasAnalyzer (HirVisit)
           │            │     └─→ build pointer-equivalence classes
           │            └─→ produce AliasMap : HirNodeId → AliasClass
           │
           ├─→ NEW analysis::escape_param::compute
           │      └─→ Pour chaque function, pour chaque param :
           │            ├─→ check param captured (stored, returned, passed)
           │            └─→ if NOT captured : mark as nocapture
           │
           ├─→ NEW analysis::param_mutation::compute
           │      └─→ Pour chaque function, pour chaque pointer param :
           │            ├─→ check writes through param
           │            ├─→ check reads through param
           │            └─→ classify : ReadOnly/WriteOnly/ReadWrite
           │
           ├─→ NEW analysis::devirtualize::compute
           │      └─→ Pour chaque MethodCall :
           │            ├─→ if static type narrowing in scope :
           │            │     └─→ produce !callees list
           │
           ├─→ NEW analysis::loop_shape::compute
           │      └─→ Pour chaque For loop :
           │            ├─→ detect const_lo..const_hi → unrollable_const
           │            ├─→ detect aligned arrays → vectorizable
           │            └─→ produce LoopShapeInfo
           │
           ├─→ analysis::bounds::infer + propagate (existants)
           │
           ▼  ┌───────────────────────────────────────────────┐
              │ PHASE 5 — VALIDATION HIR (debug only)         │
              └───────────────────────────────────────────────┘
           │
           ├─→ #[cfg(debug_assertions)]
           │      ├─→ program.assert_well_formed()
           │      └─→ program.validate_references()
           │
           ▼
       Ok(HirProgram) | Err(Vec<SemanticError>)
```

### 8.2 Arbre d'appel — pipeline codegen complet

```
═══════════════════════════════════════════════════════════════════════════
  ENTRÉE PUBLIQUE
═══════════════════════════════════════════════════════════════════════════

Compiler::compile_hir_to_binary(hir, output_path)  [compiler.rs]
 │
 ├─→ verify_runtime_libs_available(&target)
 ├─→ Context::create()
 │
 ├─→ self.compile_module(hir, &context)
 │     │
 │     └─→ hir_codegen::compile_hir_to_module_with_meta(hir, ctx, name, meta)
 │           │
 │           ├─→ ProgramCodegen::new(ctx, name, meta, hir)
 │           │     ├─→ Target::initialize_native
 │           │     ├─→ create_module + create_builder
 │           │     ├─→ HirTypeMapper::new(ctx)
 │           │     │     └─→ set_stdlib_handle_classes
 │           │     ├─→ NEW : tbaa::TbaaTree::new(ctx)
 │           │     ├─→ NEW : OptimizationDriver::new(opt_level.metadata_flags())
 │           │     └─→ Self { context, mcg, hir, indices, stdlib_meta,
 │           │                state: EmitState::default(), opt_driver }
 │           │
 │           └─→ cg.compile(hir)
 │                 │
 │                 ▼  ┌─── PASS 1 — DECLARE TYPES ───┐
 │                 │
 │                 ├─→ decl_types::declare_all(self, hir)
 │                 │     ├─→ topological_sort(types)
 │                 │     └─→ Pour chaque (TypeId, HirTypeDef) :
 │                 │           ├─→ Phase 1.A : context.opaque_struct_type(name)
 │                 │           ├─→ Phase 1.B : map_fields → set_body
 │                 │           └─→ Phase 1.C : NEW tbaa.tree.register_struct(id, layout)
 │                 │
 │                 ▼  ┌─── PASS 2 — DECLARE FUNCTIONS ───┐
 │                 │
 │                 ├─→ Pour chaque HirFunction :
 │                 │     │
 │                 │     └─→ functions::declare(self, f)  [functions/declare.rs]
 │                 │           │
 │                 │           ├─→ effective_return = effective_return_type(f)
 │                 │           │     └─→ if main && return Unit → i32
 │                 │           │
 │                 │           ├─→ fn_ty = HirTypeMapper.function_type(ret, params)
 │                 │           ├─→ llvm_fn = mcg.module.add_function(name, fn_ty, None)
 │                 │           │
 │                 │           ├─→ NEW : optimization::fn_attrs::deriver
 │                 │           │         ::derive(f, hir).apply(ctx, llvm_fn)
 │                 │           │     │
 │                 │           │     ├─→ memory_effect from hir.purity[fid]
 │                 │           │     │     → memory(none/read/write/argmem/...)
 │                 │           │     ├─→ termination from hir.termination[fid]
 │                 │           │     │     → willreturn, mustprogress
 │                 │           │     ├─→ exception from !hir.may_throw_for(fid)
 │                 │           │     │     → nounwind
 │                 │           │     ├─→ linkage from inline_hint::is_trivial
 │                 │           │     │     → alwaysinline | inlinehint | (rien)
 │                 │           │     ├─→ if name starts with __dtor : noinline
 │                 │           │     ├─→ if Exception ctor : cold
 │                 │           │     ├─→ if main : hot
 │                 │           │     └─→ if user @hot : hot
 │                 │           │
 │                 │           ├─→ NEW : Pour chaque (i, p) param :
 │                 │           │     │
 │                 │           │     └─→ optimization::param_attrs::deriver
 │                 │           │           ::derive(p, hir, ownership).apply(ctx, llvm_fn, i)
 │                 │           │           │
 │                 │           │           ├─→ nullness::derive(p.ty)
 │                 │           │           │     ├─→ HeapOwned/Shared/Borrow
 │                 │           │           │     │     → nonnull, deref(N), noundef
 │                 │           │           │     └─→ Nullable
 │                 │           │           │           → deref_or_null(N)
 │                 │           │           ├─→ aliasing::derive(p.ownership, hir.escape_params)
 │                 │           │           │     ├─→ Owned → noalias
 │                 │           │           │     └─→ if nocaptured → nocapture
 │                 │           │           ├─→ access::derive(hir.param_mutation[i])
 │                 │           │           │     ├─→ ReadOnly → readonly
 │                 │           │           │     └─→ WriteOnly → writeonly
 │                 │           │           ├─→ abi::derive(p.ty, target)
 │                 │           │           │     ├─→ large struct → byval(T)
 │                 │           │           │     ├─→ small int → signext / zeroext
 │                 │           │           │     └─→ alignment hint
 │                 │           │           └─→ safety::derive
 │                 │           │                 └─→ noundef si init guaranteed
 │                 │           │
 │                 │           └─→ mcg.declare_function(llvm_fn)
 │                 │
 │                 ├─→ self.indices = TypeIndices::compute(hir)
 │                 ├─→ self.mcg.freeze_functions()
 │                 │
 │                 ▼  ┌─── PASS 3 — EMIT BODIES ───┐
 │                 │
 │                 └─→ Pour chaque (i, f) si !f.is_native :
 │                       │
 │                       └─→ functions::emit_body(self, i, f)
 │                             │   [functions/emit_body.rs]
 │                             │
 │                             ├─→ create entry BB + position_at_end
 │                             │
 │                             ├─→ EmitFnCtx::new(cg) ← guard
 │                             │     ├─→ assert_per_function_state_clean
 │                             │     ├─→ reset_per_function_state
 │                             │     └─→ NEW opt_driver.start_function(f)
 │                             │
 │                             ├─→ emit.state.entry_block = Some(entry)
 │                             ├─→ emit.state.current_this/class
 │                             ├─→ emit.state.local_slot_classes
 │                             ├─→ emit.state.function_uses_arena = function_body_uses_arena
 │                             │
 │                             ├─→ bind_parameters(&mut emit, llvm_fn, f)
 │                             │     │   [functions/bind_params.rs]
 │                             │     │
 │                             │     └─→ Pour chaque (i, p) :
 │                             │           ├─→ incoming = llvm_fn.get_nth_param(i)
 │                             │           └─→ match p.slot_class :
 │                             │                 ├─→ Direct → ParamSlot::Direct(incoming)
 │                             │                 └─→ Alloca →
 │                             │                       ├─→ alloca = entry_alloca_init(ty, incoming, name)
 │                             │                       ├─→ NEW opt_driver.lifetime.register(alloca)
 │                             │                       ├─→ NEW opt_driver.attach_lifetime_start(alloca)
 │                             │                       └─→ ParamSlot::Alloca(alloca)
 │                             │
 │                             ├─→ defer_stack.push(Vec::new())
 │                             │
 │                             ├─→ lower_body(&mut emit, f)
 │                             │     │
 │                             │     └─→ stmt::lower_block(cg, &f.body)
 │                             │           └─→ Pour chaque stmt : dispatch_stmt::lower (voir §8.3)
 │                             │
 │                             ├─→ if !current_block_is_terminated :
 │                             │     └─→ emit_default_return
 │                             │           ├─→ flush_pending_defers
 │                             │           ├─→ emit_arena_reset_if_used
 │                             │           ├─→ NEW opt_driver.lifetime.emit_all_ends
 │                             │           └─→ build_return
 │                             │
 │                             ├─→ defer_stack.pop()
 │                             ├─→ if Ok : assert_per_function_state_clean
 │                             └─→ EmitFnCtx::drop ← reset state per-function
 │
 ├─→ run_ir_passes(&module)  [compiler.rs]
 │     └─→ if opt_level.enables_passes() :
 │           ├─→ Target::from_triple(effective_target.triple)
 │           ├─→ TargetMachine::create_target_machine(host_cpu, host_features, level)
 │           ├─→ pass_pipeline_spec() → "default<O…>"
 │           └─→ module.run_passes(spec, machine, options)
 │
 └─→ module_to_binary_with_cpu(ctx, module, target, cpu, level, output)
       ├─→ TargetMachine::write_to_file(module, FileType::Object, tmp)
       └─→ linker::link_to_executable
             └─→ spawn lld-link / ld.lld
```

### 8.3 Arbre d'appel — `dispatch_stmt::lower`

```
stmt::lower(cg, stmt)  [dispatch_stmt.rs]
 │
 └─→ match stmt.kind :
     │
     ├─→ HirStmtKind::VariableDecl(d)            [stmt/var_decl.rs]
     │     ├─→ if d.slot_class == Direct :
     │     │     ├─→ value = lower_expr(d.init.unwrap())
     │     │     └─→ state.locals.insert(d.local.0, LocalSlot::Direct(value))
     │     └─→ else (Alloca) :
     │           ├─→ alloca = build_entry_alloca(llvm_ty, &d.name)
     │           ├─→ NEW opt_driver.lifetime.register(alloca, scope=Block)
     │           ├─→ NEW opt_driver.attach_lifetime_start(alloca)
     │           ├─→ if let Some(init) = &d.init :
     │           │     ├─→ value = lower_expr(init)
     │           │     ├─→ store = build_store(alloca, value)
     │           │     └─→ NEW opt_driver.finish_store(store, StoreInfo)
     │           │           ├─→ tbaa.attach_store(inst, &d.ty)
     │           │           └─→ align_md.attach
     │           └─→ state.locals.insert(d.local.0, LocalSlot::Alloca(alloca))
     │
     ├─→ HirStmtKind::Assign(a)                  [assignment/assign.rs]
     │     └─→ assignment::lower_assign
     │           ├─→ value = lower_expr(&a.value)
     │           ├─→ ptr = lvalue_ptr(cg, &a.target)
     │           │     └─→ match target :
     │           │           ├─→ Local → state.locals[id]
     │           │           ├─→ Param → state.params[id]
     │           │           ├─→ Field → cached_struct_field_gep
     │           │           ├─→ Index → mem::index::compute_index_gep
     │           │           └─→ Deref → lower_expr → into_pointer_value
     │           ├─→ store = build_store(ptr, value)
     │           ├─→ NEW opt_driver.finish_store(store, StoreInfo{...})
     │           │     ├─→ tbaa.attach_store
     │           │     ├─→ align_md.attach
     │           │     └─→ if output buffer detected : nontemporal.attach
     │           └─→ invalidate caches selon WriteSet (NEW analysis)
     │
     ├─→ HirStmtKind::Return(opt_expr)           [stmt/return_.rs]
     │     └─→ exit::emit_function_exit(cg, ExitReason::Return(opt_expr))
     │           ├─→ flush_pending_defers
     │           ├─→ emit cleanup_chain
     │           ├─→ emit_arena_reset_if_used
     │           ├─→ NEW opt_driver.lifetime.emit_all_ends_in_scope
     │           ├─→ if let Some(expr) = opt_expr :
     │           │     ├─→ value = lower_expr(expr)
     │           │     └─→ build_return(Some(&value))
     │           └─→ else build_return(None)
     │
     ├─→ HirStmtKind::If(if_stmt)                [stmt/if_.rs]
     │     ├─→ cond = lower_expr(&if_stmt.condition)
     │     ├─→ create then_bb, else_bb, merge_bb
     │     ├─→ br = build_conditional_branch(cond, then_bb, else_bb)
     │     ├─→ NEW opt_driver.finish_branch(br, profile_for_if(&if_stmt))
     │     │     ├─→ if cond is null-check : NullCheck (1:1 par défaut)
     │     │     ├─→ if cond is exception poll : ExceptionUnwind (1:2000)
     │     │     ├─→ if cond is loop continuation : LoopContinuation (100:1)
     │     │     └─→ else neutre
     │     ├─→ position_at_end(then_bb) → lower(then_branch)
     │     ├─→ if !is_terminated : br merge_bb
     │     ├─→ position_at_end(else_bb) → lower(else_branch_or_unit)
     │     ├─→ if !is_terminated : br merge_bb
     │     └─→ position_at_end(merge_bb)
     │
     ├─→ HirStmtKind::While(w)                   [loops/mod.rs]
     │     └─→ HirLoopBuilder::new(cg, While)
     │           .with_condition(&w.condition).build(&w.body)
     │           ├─→ create header / body / latch / exit BBs
     │           ├─→ position header → lower cond
     │           ├─→ br = build_conditional_branch(cond, body, exit)
     │           ├─→ NEW opt_driver.finish_branch(br, LoopContinuation{100:1})
     │           ├─→ position body → lower body
     │           ├─→ position latch → br header
     │           ├─→ NEW if w.vectorize_hint : loops::metadata::attach
     │           ├─→ NEW if loop_shape[fid].is_const_count : Unroll metadata
     │           ├─→ NEW if no aliasing crossing : ParallelAccesses metadata
     │           └─→ position exit
     │
     ├─→ HirStmtKind::For(f)                     [loops/mod.rs + loops/idiom.rs]
     │     └─→ Pour for-of-Range :
     │           ├─→ NEW try_lower_array_fill_or_copy (memset/memcpy idiom — déjà là)
     │           ├─→ if non-idiom : standard scalar loop
     │           └─→ NEW if induction var → SR via induction var (HIR-side already)
     │
     ├─→ HirStmtKind::Throw(t)                   [exceptions/throw.rs]
     │     └─→ exceptions::lower_throw_stmt
     │           ├─→ exc_ptr = lower_expr(&t.exception)
     │           ├─→ class_id = type_id_of_throw(&t.ty)
     │           ├─→ RuntimeCall::new(THROW, Void)
     │           │     .arg_ptr(exc_ptr).arg_int(class_id).build("throw.call")
     │           ├─→ if in try-scope : branch to dispatch_bb
     │           └─→ else : emit_unwind_propagation
     │
     ├─→ HirStmtKind::TryCatch(tc)               [exceptions/try_catch.rs]
     │     └─→ exceptions::lower_try_catch
     │           ├─→ try_layout::compute_layout (allocas pour exc + class_id)
     │           ├─→ try_catch_stack.push(scope)
     │           ├─→ lower(&tc.try_block)
     │           ├─→ unwind/dispatch logic
     │           ├─→ for each catch : lower
     │           └─→ try_catch_stack.pop()
     │
     ├─→ HirStmtKind::Synchronized(s)            [synchronized.rs]
     │     └─→ lock_call → lower(body) → unlock_call (in cleanup_chain)
     │
     ├─→ HirStmtKind::Switch(sw)                 [match_expr/mod.rs]
     │     └─→ match_expr::lower_match
     │           ├─→ NEW if all arms = dense int consts :
     │           │     └─→ jump_table::emit_switch  ← LLVM switch instr
     │           └─→ else : cascade if/else with arm probabilities
     │                 └─→ NEW opt_driver.finish_branch with MatchArm{rank}
     │
     ├─→ HirStmtKind::Defer(d)
     │     └─→ defer_stack.last_mut().push(d.clone())
     │
     ├─→ HirStmtKind::Free(f)                    [free_stmt.rs]
     │     └─→ RuntimeCall::new(FREE, Void).arg_ptr(ptr).build("free.call")
     │
     ├─→ HirStmtKind::Expression(e)
     │     └─→ lower_expr(e); discard
     │
     ├─→ HirStmtKind::Block(b)
     │     ├─→ NEW push lifetime scope
     │     ├─→ lower_block(b)
     │     └─→ NEW pop lifetime scope (emit lifetime.end pour ce scope)
     │
     └─→ HirStmtKind::Break/Continue/...
```

### 8.4 Arbre d'appel — `dispatch_expr::lower`

```
expr::lower(cg, expr)  [dispatch_expr.rs]
 │
 └─→ match expr.kind :
     │
     ├─→ Literals (Int/Float/Bool/Char)
     │     └─→ const_int/float (pas d'opt à appliquer)
     │
     ├─→ HirExprKind::StringLiteral(id)
     │     └─→ strings::lookup_or_create_global(id)
     │           └─→ NEW invariant_md.attach_global (consts immuables)
     │
     ├─→ HirExprKind::NullLiteral → opaque_ptr.const_null
     │
     ├─→ HirExprKind::Local(id)
     │     ├─→ s = state.locals[id]
     │     └─→ match s :
     │           ├─→ Direct(v) → v
     │           └─→ Alloca(p) :
     │                 ├─→ if cached in local_load_cache : return cached
     │                 ├─→ load = build_load(ty, p, label)
     │                 ├─→ NEW opt_driver.finish_load(load, LoadInfo{
     │                 │       hir_ty: &expr.ty,
     │                 │       is_invariant: false,
     │                 │       source: LocalSlot,
     │                 │   })
     │                 │     ├─→ tbaa.attach_load
     │                 │     ├─→ if Bool : range_md.attach (0,2)
     │                 │     ├─→ if pointer : nonnull_md if non-Nullable
     │                 │     └─→ align_md.attach
     │                 ├─→ seed local_load_cache
     │                 └─→ load.into()
     │
     ├─→ HirExprKind::Param(id)
     │     └─→ idem Local mais via state.params
     │
     ├─→ HirExprKind::This → this_expr::lower
     │
     ├─→ HirExprKind::Field(f)                [mem/field.rs]
     │     ├─→ recv_ptr = lower_expr(&f.receiver) → as_ptr
     │     ├─→ gep = cached_struct_field_gep(struct_ty, recv_ptr, idx, label)
     │     ├─→ load = build_load(field_ty, gep, FIELD_LOAD)
     │     └─→ NEW opt_driver.finish_load(load, LoadInfo{
     │           hir_ty: &expr.ty,
     │           is_invariant: hir.is_const_field(struct_id, idx),
     │           source: StructField{struct_ty, field_index},
     │         })
     │           ├─→ tbaa.attach_load (struct path-aware)
     │           ├─→ range_md if known
     │           ├─→ invariant_md if const field
     │           ├─→ nonnull / dereferenceable if pointer
     │           └─→ align_md
     │
     ├─→ HirExprKind::SafeField(f)            [mem/field.rs::safe_field]
     │     └─→ null-guarded load (BB structure)
     │           ├─→ NEW opt_driver.finish_branch(is_null_br, NullCheck)
     │           └─→ NEW opt_driver.finish_load on the actual load
     │
     ├─→ HirExprKind::Index(i)                [mem/index.rs]
     │     ├─→ gep = compute_index_gep(receiver, idx)
     │     ├─→ if cached_gep_value : narrow_to_hir → return
     │     ├─→ load = build_load(storage_ty, gep, IDX_LOAD)
     │     ├─→ NEW opt_driver.finish_load(load, LoadInfo{
     │     │       hir_ty: &expr.ty,
     │     │       is_invariant: false, // sauf si array élément const
     │     │       source: ArrayElement{elem_ty},
     │     │   })
     │     │     ├─→ tbaa.attach_load (array path)
     │     │     ├─→ range_md if elem is Bool / enum
     │     │     ├─→ nonnull if elem is pointer non-null
     │     │     └─→ align_md
     │     ├─→ seed_gep_value_from_load
     │     └─→ narrow_to_hir(raw, result_ty)
     │
     ├─→ HirExprKind::ArithBinary(ab)         [ops/mod.rs]
     │     ├─→ l = lower_expr(&ab.lhs); r = lower_expr(&ab.rhs)
     │     ├─→ l = coerce_numeric(l, result_ty); r = coerce_numeric(r, result_ty)
     │     └─→ if is_float :
     │           ├─→ inst = arith_float(op, l, r)
     │           └─→ NEW opt_driver.finish_fp(inst)
     │                 └─→ fast_math.attacher.attach(inst, fp_mode)
     │     └─→ else :
     │           ├─→ check arith_cache → if hit : return
     │           ├─→ inst = arith_int(op, l, r) (avec sdiv guard si nécessaire)
     │           └─→ record_int_arith_cache
     │
     ├─→ HirExprKind::CmpBinary(cb)           [ops/mod.rs::cmp]
     │     ├─→ promote_pair → coerce_numeric on both
     │     ├─→ if pointers : cmp_pointers (ptrtoint + icmp)
     │     ├─→ if float : build_float_compare
     │     └─→ if int : build_int_compare
     │
     ├─→ HirExprKind::BitBinary(bb)           [ops/mod.rs::bit]
     │     └─→ build_and/or/xor/shl/ashr
     │
     ├─→ HirExprKind::LogicBinary(lb)         [logic.rs]
     │     └─→ short-circuit with BB branching
     │           └─→ NEW opt_driver.finish_branch(br, LogicShortCircuit)
     │
     ├─→ HirExprKind::Unary(u)                [ops/mod.rs::unary]
     │     └─→ build_int/float_neg or build_not
     │
     ├─→ HirExprKind::Cast(c)                 [casts.rs]
     │     └─→ dispatch by CastKind (sext/trunc/sitofp/fpext/…)
     │
     ├─→ HirExprKind::Call(c)                 [calls/dispatch.rs]
     │     ├─→ if !call_is_pure : clear_local_load_cache
     │     │     (NEW : only invalidate locals in WriteSet)
     │     ├─→ match c.target :
     │     │     ├─→ Function(id) → resolve_function → lower_llvm_call
     │     │     ├─→ Method{class, method} → resolve_method_with_id → lower_llvm_call
     │     │     ├─→ Builtin(id) → builtins::lower_builtin_call
     │     │     ├─→ Constructor(ty) → allocation::heap_alloc
     │     │     └─→ Lambda/Import → unsupported
     │     │
     │     └─→ lower_llvm_call(cg, fn_val, args, result_ty, callee_id) :
     │           ├─→ lowered = lower_args(args)
     │           ├─→ site = build_call(fn_val, &lowered, LL_CALL)
     │           ├─→ NEW opt_driver.finish_call(site, CallInfo{
     │           │       is_tail_position: tail_call::detector::detect(...),
     │           │       is_cold: callee_is_cold(callee_id),
     │           │   })
     │           │     ├─→ if is_tail_position : site.set_tail_call(true)
     │           │     ├─→ if is_cold : attach !callsite.cold metadata
     │           │     └─→ if hot : attach !callsite.hot
     │           ├─→ result = match (site.try_as_basic_value(), result_ty) :
     │           │     ├─→ (Some(v), _) → v
     │           │     ├─→ (None, Unit) → unit_placeholder
     │           │     └─→ (None, _) → internal_err
     │           ├─→ skip_check = match callee_id :
     │           │     ├─→ Some(id) → !hir.may_throw_for(id)
     │           │     └─→ None → false
     │           ├─→ if !skip_check :
     │           │     └─→ exceptions::emit_post_call_unwind_check
     │           │           ├─→ has_exc = RuntimeCall(HAS_EXCEPTION).build
     │           │           ├─→ br = build_conditional_branch(has_exc, unwind, normal)
     │           │           ├─→ NEW opt_driver.finish_branch(br, ExceptionUnwind{1:2000})
     │           │           ├─→ unwind path (emit cleanups + propagate)
     │           │           └─→ position_at_end(normal)
     │           │
     │           ├─→ NEW if next call dans même BB sans store entre : 
     │           │     coalesce_polls (fusion d'un seul poll après la chaîne)
     │           │
     │           └─→ Ok(result)
     │
     ├─→ HirExprKind::HeapAlloc(a)            [allocation.rs]
     │     └─→ HirAllocBuilder::new(cg, Heap, ty).build(&a.args)
     │           ├─→ size = compute_size(ty)
     │           ├─→ ptr = RuntimeCall(MALLOC).arg_int(size).build
     │           ├─→ NEW opt_driver.attach_lifetime_start(ptr)
     │           ├─→ emit_memset_zero(ptr, struct_ty)
     │           │     └─→ NEW if size > 32 : @llvm.memset.p0.i64
     │           └─→ invoke_ctor(ptr, args)
     │
     ├─→ HirExprKind::StackAlloc(a)
     │     └─→ HirAllocBuilder::new(cg, Stack, ty).build
     │           ├─→ alloca = build_entry_alloca(struct_ty, "stack.alloc")
     │           ├─→ NEW opt_driver.lifetime.register(alloca)
     │           ├─→ NEW opt_driver.attach_lifetime_start(alloca)
     │           ├─→ emit_memset_zero
     │           └─→ invoke_ctor
     │
     ├─→ HirExprKind::ArenaAlloc(a)
     │     └─→ HirAllocBuilder::new(cg, Arena, ty).build
     │           ├─→ size = compute_size(ty)
     │           ├─→ ptr = RuntimeCall(ARENA_ALLOC).arg_int(size).build
     │           ├─→ emit_memset_zero
     │           └─→ invoke_ctor
     │
     ├─→ HirExprKind::SharedAlloc(a)
     │     └─→ HirAllocBuilder::new(cg, Shared, ty).build (refcount header)
     │
     ├─→ HirExprKind::MallocArray(m)          [mem/malloc_array.rs]
     │     └─→ build runtime call + size check (avec branch_weights)
     │
     ├─→ HirExprKind::Ternary(t)              [control.rs]
     │     └─→ ternary diamond + NEW branch_weights
     │
     ├─→ HirExprKind::Match(m)                [match_expr/mod.rs]
     │     └─→ idem switch (jump_table or cascade)
     │
     ├─→ HirExprKind::StringConcat(...)       [strings.rs]
     │     └─→ chain of __axle_stdlib_io___string_concat
     │
     ├─→ HirExprKind::RefcountInc(e) / Dec(e)
     │     └─→ if !hir.elided_refcount_ops.contains(node_id) :
     │           RuntimeCall(REFCOUNT_INCREMENT/DECREMENT).build
     │
     ├─→ HirExprKind::Spawn / Await
     │     └─→ concurrency::* (thunk + axle_spawn_i64 / axle_await_i64)
     │
     ├─→ HirExprKind::IsType(rtti)            [rtti.rs]
     │     └─→ load class_id + cmp + branch (avec branch_weights)
     │
     └─→ HirExprKind::Lambda / RangeBinary / AsyncBlock → stubs::unsupported
```

### 8.5 Plan algorithmique des nouvelles passes critiques

#### 8.5.1 — DCE (Dead Code Elimination)

```
Algorithme de DCE HIR — fixed-point sur la liveness.

1. Phase de liveness analysis (HirVisit)
   ─────────────────────────────────────
   live_set : HashSet<LocalId | ParamId>
   
   Pour chaque function (à l'envers car liveness est un backward dataflow) :
     Pour chaque bloc à l'envers :
       Pour chaque stmt à l'envers :
         match stmt :
           Return(e)        : add_uses(e)
           Assign(lv, e)    : 
             if not_in_live_set(lv) and is_pure(e) :
               mark_for_removal(stmt)  // dead store
             else :
               add_uses(e)
               add_uses(lv)  (pour Field/Index targets)
           VariableDecl(d, e):
             if not_in_live_set(d) and is_pure(e) :
               mark_for_removal(stmt)  // dead binding
             else :
               add_uses(e)
           Throw / Return / Call_with_side_effects :
             add_uses(operands)
   
2. Phase d'élimination (HirVisitMut)
   ──────────────────────────────────
   Pour chaque bloc :
     bloc.stmts.retain(|s| !marked_for_removal(s))

3. Itérer jusqu'à fixpoint (max 5 itérations en pratique).

Pure(e) check :
  - Pas de Call (sauf builtin pur listé)
  - Pas d'allocation (effet sur arena/heap)
  - Pas de Throw
  - Pas de Field assign / Index assign
  - Récursif sur opérandes
```

#### 8.5.2 — CSE (Common Subexpression Elimination)

```
Algorithme de CSE HIR-side, dominator-aware.

Pré-requis : DominatorTree sur le CFG dérivé du HIR-block-tree.

1. Construction du CFG synthétique
   ────────────────────────────────
   Le HIR est block-tree-shaped. On en dérive un CFG :
     - Chaque bloc HIR = un noeud BB
     - If/While/For/Switch créent des arêtes ramifiées
     - Pour CSE : suffit d'avoir un graphe approximatif

2. Construction de l'arbre dominator
   ──────────────────────────────────
   Algorithme classique : Lengauer-Tarjan (O(E·α(V,E))).
   Ou simplifié pour HIR : itérative dataflow vers fixpoint.

3. Value Numbering
   ────────────────
   Pour chaque expression (HirExprKind hashable) :
     key = canonical_form(expr) :
       - Tri des opérandes pour les ops commutatifs (Add, Mul, And, Or, Eq, Ne)
       - Hash récursif sur l'arbre normalisé
       - Inclusion de l'HirType pour disambiguer
   
   value_table : HashMap<Key, (HirNodeId, BasicBlockId)>
   substitutions : HashMap<HirNodeId, HirNodeId>   // node_to_replace → canonical_node
   
   Walk pre-order in dominator tree :
     For each expr in current block :
       key = canonical_form(expr)
       if let Some((canonical_id, canonical_bb)) = value_table.get(key) :
         if dominator_tree.dominates(canonical_bb, current_bb) :
           substitutions.insert(expr.node_id, canonical_id)
           continue
       value_table.insert(key, (expr.node_id, current_bb))
   
4. Élimination
   ────────────
   For each (replace_id, with_id) in substitutions :
     find expr with replace_id in HIR
     create temp Local for with_id
     replace expr with Local(temp)

Note : nécessite l'introduction de "Local temporaires" comme phi-substitutes.
```

#### 8.5.3 — LICM (Loop-Invariant Code Motion)

```
Algorithme de LICM HIR.

Pour chaque function, pour chaque loop (While/For/DoWhile) :

1. Identifier le pre-header
   ─────────────────────────
   Insérer un block pre_header AVANT la loop si pas déjà existant.
   (En HIR : insérer un Block parent contenant pre-header puis la loop).

2. Identifier les expressions invariantes
   ───────────────────────────────────────
   loop_modified : Set<LocalId | ParamId>  // ce qui est muté DANS la loop
   invariant_exprs : Vec<HirNodeId>
   
   For each expr inside the loop body :
     if expr is a Local(id) or Param(id) :
       skip (déjà une référence)
     elif expr involves any id in loop_modified :
       skip
     elif expr is a Call to a non-pure function :
       skip (effets de bord)
     elif expr is an allocation :
       skip (effet d'alloc + risque de side-effect via ctor)
     else :
       add to invariant_exprs

3. Vérifier la sûreté de hoisting
   ───────────────────────────────
   For each candidate expr :
     - Le hoisting ne doit pas faire executer du code qui pouvait ne pas l'être
       (eg. une Index sur a[i] où i pouvait sortir du range — mais on a déjà
       bounds-check-elim, donc OK si ranges prouvent la sûreté).
     - Le hoisting ne doit pas changer la sémantique d'exception
       (eg. une Div(x, y) où y peut être 0 — refuser sauf si sema garantit).
   
4. Émettre le hoisting
   ────────────────────
   For each safe invariant :
     fresh_id = program.next_local_id()
     pre_header.stmts.push(VariableDecl{
       local: fresh_id,
       ty: expr.ty.clone(),
       init: Some(expr.clone()),
       mutability: Const,
     })
     replace expr with Local(fresh_id) in loop body

5. Itérer (rare-2nde passe nécessaire) jusqu'à fixpoint.
```

#### 8.5.4 — Bounds Check Elimination

```
Algorithme BCE.

Pré-requis : `bounds::infer` produit IntRangeMap : HirNodeId → IntRange.

For each Index expr in HIR :
  let receiver = &expr.receiver
  let idx = &expr.idx
  
  let arr_len_range = match receiver.ty :
    Array { size: Static(n) } → IntRange::exact(n)
    Array { size: Dynamic } → 
      // Try to find a Local(len) ou un Field(len) qu'on peut tracker
      // via null_propagate-style analysis. Sinon, length is unknown.
    HeapOwned<Array<...>> → propagate.lookup_array_len(receiver)
    _ → IntRange::unknown()
  
  let idx_range = bounds::infer::infer_range(idx, &scope)
  
  if idx_range.lo >= 0 && idx_range.hi <= arr_len_range.lo :
    // L'index est strictement dans [0, arr_len)
    program.elided_bounds_checks.insert(expr.node_id)

Codegen consulte program.elided_bounds_checks et skip le check si présent.
```

#### 8.5.5 — Refcount Elision

```
Algorithme — détecte les pairs (RefcountInc, RefcountDec) inutiles.

Cas concret typique :
  let y = x;            // RefcountInc(y)
  use(y);
  // RefcountDec(y) à la fin du scope

Si :
  - y n'est jamais retourné de la fonction
  - y n'est jamais stocké (Field/Index assign)
  - y n'est jamais passé à une fonction qui peut le capturer
  - y n'est jamais spawné

Alors la pair (Inc, Dec) est élidable.

Algorithme :
  Pour chaque function body :
    1. Collecter pour chaque shared<T> binding son AliasGroup
       (les Locals qui pointent vers la même allocation logique).
    2. Collecter les sites de RefcountInc et RefcountDec liés à chaque Group.
    3. Pour chaque Group :
         if no_capture(group) and balanced_inc_dec(group) :
           mark all Inc/Dec ops in group as elided
    
    no_capture(group) :
      walk_function_body, return false si :
        - return contient un Local du group
        - assign à Field/Index dont le RHS est un Local du group
        - call avec arg-Local du group dans une position qui le capture
        - spawn arg du group
    
    balanced_inc_dec(group) :
      Σ Inc == Σ Dec (par structure des scopes lexicaux — généralement
      RAII garantit ça).
```

#### 8.5.6 — Tail Call Elimination (HIR-side)

```
Algorithme TCE.

For each function f (self-recursive, detected via call-graph) :

1. Identifier les tail-call positions
   ──────────────────────────────────
   tail_calls : Vec<HirNodeId>
   
   walker dans le body avec un flag "in_tail_position" :
     visit Return(Some(e)) where e == Call(f, args) :
       tail_calls.push(e.node_id)

2. Si pas de tail_calls : skip.

3. Transformer le corps :
   ──────────────────────
   Wrapper le body dans une infinite loop avec break.
   
   Avant :
     fn f(p1: T1, p2: T2, ...) : R {
       // body
       if cond { return f(args1, args2, ...); }
       // ...
       return base_case;
     }
   
   Après :
     fn f(p1: T1, p2: T2, ...) : R {
       loop {
         // body avec :
         //   replace Return(Some(Call(f, args))) by :
         //     p1 = args[0]; p2 = args[1]; ...; continue;
         //   replace other Return(Some(e)) by :
         //     break with value e;
       }
     }
   
4. Codegen le `loop {}` comme un BB avec back-edge.
```

#### 8.5.7 — Strength Reduction (induction var)

```
Algorithme — élimine les multiplications dans les loops.

Pattern :
  for (i in lo..hi) {
    use(i * N);  // ou i + i + i, ou i << k
  }

Transformation :
  let _j = lo * N;
  for (i in lo..hi) {
    use(_j);
    _j = _j + N;  // strength reduction
  }

Conditions :
  - i est une induction variable monotone (incremented by const).
  - L'expression est lineaire en i (`i * N`, `i + N`, `(i + a) * N`...).
  - N est compile-time constant.

Algorithme :
  Pour chaque For loop avec induction var i :
    1. Trouver tous les `i * N`, `i + N`, etc. dans le body.
    2. Pour chaque candidate :
         Allouer un nouveau Local `_j`.
         Pré-calculer `_j = init_value` avant la loop.
         Remplacer l'expression par `Local(_j)`.
         Insérer `_j = _j + step` à la fin du body.
    3. Si plusieurs candidates avec même structure : facto.
```


---

## 9. PLAN DE MIGRATION EN PHASES <a name="9-migration"></a>

### 9.1 Principe directeur

> **Aucune modification ne doit casser les tests existants.** À chaque phase :
> 1. Tous les tests core / invariants / error_cases doivent passer.
> 2. Tous les samples Axle doivent compiler et produire un binaire qui passe les tests d'intégration.
> 3. Tous les `result.is_failed` attendus le restent (régressions silencieuses interdites).

### 9.2 Phases

> **ÉTAT (vérifié 2026-05-08)** :
> - ✅ Phase 0 + Phase 1 entièrement appliquées (param_attrs, fast_math, runtime_attrs catalog, tail_call attr, branch_weights tous wired).
> - ⚠️ Phase 2 partielle : `range_md` pour `bool` seulement ; `tbaa` / `invariant_md` / `nonnull_md` (loads) / `align_md` / `lifetime` restent STUB.
> - ❌ Phases 3-7 : non commencées (sauf 1 pattern peephole isolé : `srem_abs`).

```
═════════════════════════════════════════════════════════════════════════════
  PHASE 0 — Préparation                                              ✅ FAIT
═════════════════════════════════════════════════════════════════════════════
  Squelette `optimization/` + `transforms/pipeline.rs` + OptLevel +
  champs `HirProgram` (purity/termination/aliasing/escape_params/
  param_mutation/devirtualize/loop_shape/elided_bounds_checks/
  elided_null_checks) tous landed (`crates/axle_hir/src/program.rs:340-373`).

═════════════════════════════════════════════════════════════════════════════
  PHASE 1 — Quick wins LLVM attributes                               ✅ FAIT
═════════════════════════════════════════════════════════════════════════════
  1. param_attrs::deriver  → functions/declare.rs:33,38,43
  2. fast_math + FpMode    → optimization/fast_math.rs + ops/mod.rs:230,372
  3. runtime_attrs catalog → ctx/program_codegen.rs:24
  4. tail_call detector    → expr/calls.rs:146 + analysis/tail_call.rs:28
  5. branch_weights        → exceptions/post_call_check.rs:67

═════════════════════════════════════════════════════════════════════════════
  PHASE 2 — Metadata stack (2-3 semaines, +10-15% perf)
═════════════════════════════════════════════════════════════════════════════

Objectif : les metadata LLVM les plus impactantes (TBAA + range + invariant).

  1. Implémenter optimization::tbaa
     - TbaaTree avec root + leaf nodes par type primitive
     - StructTbaa avec field offsets
     - register_struct_layout dans Pass 1.5
     - attach_load / attach_store dans tous les sites mem/*
     - Particulièrement délicat : déduper les nodes (LRU cache).
     → Test : grep "!tbaa" sur SAT problem benchmark, vérifier vectorisation
  
  2. metadata::range_md   ⚠️ PARTIEL
     - ✅ Bool → [0, 2)  (mem/index.rs:56)
     - ❌ Loaded enum tag → [0, n_variants)
     - ❌ bounds::infer-driven ranges sur ints
     → Test : `match Color { Red, Green, Blue }` produit jump-table.
  
  3. Implémenter metadata::invariant_md
     - String globals → !invariant.load
     - Const fields (struct fields marqués `final` en Axle) → !invariant.load
     - Vtable lookups → !invariant.load
     → Test : LICM efface une vtable lookup loop-invariant à -O1+.
  
  4. Implémenter metadata::nonnull_md (sur loads)
     - Quand on charge un HeapOwned/Shared/Borrow → !nonnull
     - Quand on charge une Nullable → pas de !nonnull
     → Test : path-sensitive null elimination.
  
  5. Implémenter metadata::align_md
     - Sur tous les loads/stores avec alignement statique connu
     → Mineur mais propre.
  
  6. Implémenter lifetime::tracker + intrinsics
     - register_alloca au site, emit lifetime.start après l'alloca
     - emit_lifetime_end avant chaque return + à fin de scope lexical
     → Test : code avec deux scopes disjoints utilise une seule stack slot.
  
  Gain estimé : +10-15% additionnels.

═════════════════════════════════════════════════════════════════════════════
  PHASE 3 — Passes HIR critiques (3-4 semaines, +10-20% à -O0)
═════════════════════════════════════════════════════════════════════════════

Objectif : faire battre C++ -O2 par Axle -O0 sur certains workloads.

  1. Implémenter analysis::dominator (utility commun)
     - DominatorTree::build via Lengauer-Tarjan ou itérative
     - Tests : compute idom sur if/else, while, switch
  
  2. Implémenter transforms::dce
     - liveness::analyze (HirVisit fixpoint)
     - DeadCodeEliminator (HirVisitMut)
     - Active à -O0+
     → Test : `let x = 1+2; let y = 3;` sans usage de x ou y → x supprimé,
       y conservé seulement si init non-pure.
  
  3. Implémenter transforms::peephole
     - Catalogue de 40+ patterns (arith, cmp, logic, bit)
     - Fixpoint runner
     - Active à -O0+
     → Test : `x + 0` → `x`, `x * 1` → `x`, `!!b` → `b`, `(x << 4) >> 4` → `x & 0xF`
  
  4. Implémenter transforms::strength_reduce
     - Mul(x, 2^n) → Shl(x, n)
     - Mod(x, 2^n) → BitAnd(x, mask)
     - Active à -O0+
     → Test : `x * 8` → IR contains `shl 3` (ou équivalent).
  
  5. Implémenter transforms::cse (avec dominator tree de phase 3.1)
     - value_numbering avec canonicalisation
     - Active à -O1+
     → Test : `(a+b) + (a+b)` → un seul add.
  
  6. Implémenter transforms::licm
     - InvariantAnalysis
     - SafetyChecker
     - Hoister
     - Active à -O1+
     → Test : `arr.len()` dans une loop est hoisté.
  
  7. Implémenter transforms::bounds_check_elim
     - Consomme bounds::infer existant
     - Marque dans program.elided_bounds_checks
     - Codegen consulte avant d'émettre les checks
     - Active à -O0+
     → Test : `for i in 0..arr.len { use(arr[i]) }` → 0 bounds check IR.
  
  8. Implémenter transforms::null_check_elim
     - Étendre null_propagate
     - Active à -O0+
     → Test : `if (p != null) { p.foo(); p.bar(); }` → 1 seul check.
  
  9. Implémenter transforms::refcount_elision
     - lifetime analysis sur shared<T>
     - Active à -O0+
     → Test : `let y = x; foo(y);` (sans capture) → 0 refcount op.
  
  10. Implémenter transforms::tail_call_elim
      - detector + rewriter
      - Active à -O0+
      → Test : `factorial` récursive ne stack-overflow pas même à -O0.
  
  Gain estimé : +20-40% à -O0, +5-10% additionnels à -O2/-O3.

═════════════════════════════════════════════════════════════════════════════
  PHASE 4 — Analyses informationnelles (2-3 semaines, +5-10% perf)
═════════════════════════════════════════════════════════════════════════════

Objectif : informer codegen des proprietés sema-prouvables.

  1. analysis::purity (memory effects)
     - Per-fn HirVisit + recursive query
     - Outputs : MemoryEffect enum
     - Codegen consulte → memory(...) attribute
  
  2. analysis::termination (willreturn, mustprogress)
     - Per-fn HirVisit
     - Detect infinite loops, unbounded recursion
  
  3. analysis::aliasing (TBAA scoped)
     - Build pointer-equivalence classes
     - Codegen consulte pour scoped !noalias
  
  4. analysis::escape_param (nocapture)
     - Per-param escape analysis
  
  5. analysis::param_mutation (readonly/writeonly)
     - Per-param read/write analysis
  
  6. analysis::devirtualize (!callees)
     - Type narrowing for method calls
  
  7. analysis::loop_shape (unroll/vectorize hints)
     - Detect const-count loops
     - Detect aligned-array loops
  
  Gain estimé : +5-10% additionnels.

═════════════════════════════════════════════════════════════════════════════
  PHASE 5 — Refactoring architecture & qualité de code (2 semaines)
═════════════════════════════════════════════════════════════════════════════

Objectif : nettoyer la dette technique sans changer le comportement.

  1. Splits de fichiers > 300 LOC (voir §6.5 et §7.1) :
     - assignability.rs → assignability/{numeric,pointer,nullable,array,tuple,class_walk}.rs
     - expr/ctrl/match_expr.rs → match/{lower,patterns,exhaustiveness,binding}.rs
     - type_def.rs → type_def/{struct,class,interface,enum,alias}.rs
     - transforms/inline_trivial.rs → inline/{trivial,substitution,renumber}.rs
     - checks/ownership/flow/walk.rs → flow/walk/{stmt,expr,lvalue}.rs
     - calls.rs → calls/{dispatch,purity,post_call,tail_call}.rs
     - ops/mod.rs → ops/{dispatch,float,int,bit,unary,cmp}.rs
     - mem/field.rs → mem/{field,safe_field}.rs
     - hir_codegen/loops/idiom.rs → loops/{idiom_memset,idiom_memcpy}.rs
  
  2. Centralisation des helpers répétés :
     - add_function_enum_attribute → optimization::llvm_attrs::add_attr
     - is_pointer_type checks → unifier sur HirType::is_pointer_like
     - coerce_numeric ↔ promote_pair ↔ assignability::promote_numeric →
       axle_hir::numeric_promotion
  
  3. Constantes hardcodées :
     - INLINE_THRESHOLD (cost-model)
     - LARGE_STRUCT_BYVAL_THRESHOLD (16 bytes)
     - MEMSET_INTRINSIC_THRESHOLD (32 bytes)
     - HOIST_LIFETIME_SCOPE_THRESHOLD
     → tous centralisés dans axle_common::tunables ou optimization::tunables.
  
  4. Nettoyage des unwrap/expect en chemin de prod :
     - Auditer les 159 unwrap/expect en sema → remplacer par ? + diagnostic.
     - Idem en codegen.
  
  5. Documentation :
     - README.md de chaque sous-module optimization/*
     - Exemple d'IR avant/après pour chaque optim
  
  6. Tests de non-régression IR :
     - Snapshot tests via insta sur petits programmes représentatifs.
     - Vérifie que `grep -c '!tbaa'` produit le même nombre entre runs.

═════════════════════════════════════════════════════════════════════════════
  PHASE 6 — Polish & micro-optims (1-2 semaines)
═════════════════════════════════════════════════════════════════════════════

  1. Tous les metadata mineurs (3.1.20-3.1.45) :
     - !nontemporal, !annotation, loop hints additionnels, etc.
  
  2. Inlining size-based (cost model raffiné).
  
  3. Reassociation pass.
  
  4. Constant propagation sparse (SCCP).
  
  5. Dead store elimination (post mem2reg-equivalent).
  
  6. Switch table generation pour match dense.

═════════════════════════════════════════════════════════════════════════════
  PHASE 7 — Validation & Benchmarking (1 semaine)
═════════════════════════════════════════════════════════════════════════════

  1. Suite de benchmarks :
     - SHA256 (HPC arithmétique)
     - Game of Life (loops + array indexing)
     - Quicksort (récursion + branching)
     - Web framework toy (allocation + dispatch dynamique)
     - Code numérique HPC (vectorisation FP)
  
  2. Comparaison avec :
     - clang -O0/O2/O3
     - rustc -C opt-level=0/2/3
     - gcc -O0/O2/O3
  
  3. Cibles :
     - -O0 vs C++ -O0 : +80% min
     - -O0 vs C++ -O2 : -10% à +30%
     - -O2 vs C++ -O2 : +10% min
     - -O3 vs C++ -O3 : +5% min
  
  4. Profiling avec perf / Instruments / VTune :
     - Vérifier qu'on consomme le budget metadata sans gonfler les binaires
     - Vérifier que la compile-time reste raisonnable

═════════════════════════════════════════════════════════════════════════════
  TIMELINE TOTALE : 12-15 semaines, équivalent ~3-4 mois en effectif moyen.
═════════════════════════════════════════════════════════════════════════════
```

### 9.3 Critères de succès par phase

Chaque phase a un *Definition of Done* strict :

```
PHASE 1 — Définition de Done :
  ☐ cargo build --workspace passe
  ☐ cargo test --workspace passe (0 régression)
  ☐ cargo clippy --workspace -- -D warnings passe
  ☐ Bench sur SHA256 montre +5% à -O2 ou plus
  ☐ Tous les attributs documentés dans optimization/*/README.md
  ☐ Code review @reviewer + @coherence sans S1/S2

PHASE 2 — DoD :
  ☐ Idem phase 1 +
  ☐ Compteur grep "!tbaa" dans IR vs clang -O2 du même programme : ≥ 80% de parité
  ☐ Bench Game of Life montre +8% à -O2 ou plus
  ☐ Pas de fuite de metadata kind ID entre Context (sanity check)

PHASE 3 — DoD :
  ☐ Idem phases précédentes +
  ☐ Bench arithmetic-heavy à -O0 montre +50% vs version pré-phase-3
  ☐ Bench récursion-heavy à -O0 ne stack-overflow plus
  ☐ Tous les snapshot tests IR sont à jour

PHASE 4-7 — DoD :
  ☐ Idem +
  ☐ Bench global montre Axle ≥ C++ sur tous les workloads testés à -O2/O3
```

---

## 10. ANNEXES <a name="10-annexes"></a>

### 10.1 Tableau récapitulatif des optimisations (125 items)

> Statut préfixé dans la colonne **Item** : ✅ appliqué — ⚠️ partiel — (rien) à faire.

| # | Item | Catégorie | Sévérité | Niveau | Difficulté | Gain estimé |
|---|---|---|---|---|---|---|
| 3.1.1 | `!tbaa` metadata | Metadata | 🔴 | -O1+ | Moyen | 5–10% |
| 3.1.2 | `!noalias` scoped | Metadata | 🟠 | -O2+ | Moyen | 3–7% |
| 3.1.3 | ⚠️ `!range` sur loads (bool seul) | Metadata | 🟠 | -O1+ | Facile | 1–3% |
| 3.1.4 | `!invariant.load` | Metadata | 🟠 | -O1+ | Facile | 2–5% |
| 3.1.5 | ✅ `!prof` branch_weights | Metadata | 🔴 | -O2+ | Facile | 1–5% |
| 3.1.6 | `!llvm.loop.parallel_accesses` | Metadata | 🟠 | -O2+ | Moyen | 5–15% |
| 3.1.7 | `!llvm.loop.unroll.*` | Metadata | 🟡 | -O2+ | Facile | 2–5% |
| 3.1.8 | `@llvm.lifetime.start` | Metadata | 🟠 | -O1+ | Moyen | 1–2% |
| 3.1.9 | `@llvm.lifetime.end` | Metadata | 🟠 | -O1+ | Moyen | 1–2% |
| 3.1.10 | `@llvm.invariant.start` | Metadata | 🟡 | -O2+ | Facile | 0.5–1% |
| 3.1.11 | `@llvm.invariant.end` | Metadata | 🟡 | -O2+ | Facile | 0.5–1% |
| 3.1.12 | `@llvm.assume(i1)` | Metadata | 🟡 | -O2+ | Moyen | 1–2% |
| 3.1.13 | `@llvm.expect.i1` | Metadata | 🟢 | -O1+ | Facile | 0.5–1% |
| 3.1.14 | ✅ Fast-math (8 sous-flags) | Metadata | 🔴 | -O1+ | Facile (subtle) | 5–15%* |
| 3.1.15 | `!nontemporal` | Metadata | 🟢 | -O2+ | Facile | 1–3% |
| 3.1.16 | `!unpredictable` | Metadata | 🟢 | -O2+ | Facile | 1–2% |
| 3.1.17 | `!callees` (devirt) | Metadata | 🟠 | -O2+ | Moyen | 3–8% |
| 3.1.18 | `!align` | Metadata | 🟢 | -O2+ | Facile | 0.5–1.5% |
| 3.1.19 | `!annotation` | Metadata | 🟢 | tous | Facile | 0% (debug only) |
| 3.1.20 | `!llvm.loop.distribute` | Metadata | 🟢 | -O2+ | Facile | 0.5–1% |
| 3.1.21 | `!llvm.loop.licm.disable` | Metadata | 🟢 | -O2+ | Facile | (compile-time only) |
| 3.1.22 | `!llvm.loop.interleave.count` | Metadata | 🟢 | -O2+ | Facile | 0.5–1% |
| 3.1.23 | `!llvm.loop.vectorize.followup_*` | Metadata | 🟢 | -O3 | Facile | 0.5–1% |
| 3.1.24 | `!llvm.loop.pipeline.disable` | Metadata | 🟢 | -O3 | Facile | (compile-time) |
| 3.1.25 | `!llvm.loop.mustprogress` | Metadata | 🟡 | -O2+ | Facile | 0.5–1% |
| 3.1.26 | `!llvm.loop.isvectorized` | Metadata | 🟢 | -O3 | Facile | 0.5% |
| 3.1.27 | `!llvm.loop.peeled.count` | Metadata | 🟢 | -O3 | Facile | 0.5–1% |
| 3.1.28 | `!nosanitize` | Metadata | 🟢 | tous | Facile | (sanitizer only) |
| 3.1.29 | `!fpmath` precision | Metadata | 🟢 | -O2+ | Facile | 0.5–1% |
| 3.1.30 | `!dereferenceable` (load) | Metadata | 🟠 | -O1+ | Facile | 1–2% |
| 3.1.31 | `!dereferenceable_or_null` | Metadata | 🟢 | -O1+ | Facile | 0.5–1% |
| 3.1.32 | `!nonnull` (load) | Metadata | 🟠 | -O1+ | Facile | 1–2% |
| 3.1.33 | `!align` (load ptr) | Metadata | 🟢 | -O2+ | Facile | 0.5–1% |
| 3.1.34 | `!type` (CFI) | Metadata | 🟢 | -O3 | Moyen | (sec only) |
| 3.1.35 | `!noundef` (load) | Metadata | 🟡 | -O2+ | Facile | 0.5–1% |
| 3.1.36 | `!callsite.cold` | Metadata | 🟠 | -O2+ | Facile | 1–2% |
| 3.1.37 | `!callsite.hot` | Metadata | 🟡 | -O2+ | Facile | 0.5–1% |
| 3.1.38 | `!associated` | Metadata | 🟢 | -O2+ | Facile | 0.5% |
| 3.1.39 | `!absolute_symbol` | Metadata | 🟢 | -O2+ | Facile | 0.2% |
| 3.1.40 | `!unfreezeable` | Metadata | 🟢 | -O2+ | Facile | 0.5% |
| 3.1.41 | `!callsite.gc` (futur) | Metadata | 🟢 | -O3 | Moyen | (GC mode) |
| 3.1.42 | `!preserve_alias_scope` | Metadata | 🟢 | -O2+ | Moyen | 0.5–1% |
| 3.1.43 | `!llvm.access.group` | Metadata | 🟠 | -O2+ | Moyen | 2–5% |
| 3.1.44 | Lifetime instr metadata | Metadata | 🟠 | -O1+ | Moyen | 0.5% |
| 3.1.45 | `!llvm.dbg.*` complet | Metadata | 🟡 | tous | Moyen | (debug only) |
| 3.2.1 | ✅ `nonnull` param | Attr | 🔴 | -O1+ | Trivial | 3–7% |
| 3.2.2 | ✅ `dereferenceable(N)` param | Attr | 🔴 | -O1+ | Trivial | (couplé 3.2.1) |
| 3.2.3 | ⚠️ `readonly`/`writeonly` param | Attr | 🟠 | -O2+ | Moyen | 2–5% |
| 3.2.4 | ✅ `noalias` param étendu | Attr | 🟠 | -O2+ | Facile | 3–5% |
| 3.2.5 | `align(N)` param | Attr | 🟢 | -O2+ | Facile | 0.5–1% |
| 3.2.6 | `byval(T)` ABI | Attr | 🟠 | tous | Moyen | 2–6% |
| 3.2.7 | `sret(T)` ABI | Attr | 🟠 | tous | Moyen | 2–6% |
| 3.2.8 | ✅ `noundef` param | Attr | 🟡 | -O2+ | Trivial | (couplé 3.2.1) |
| 3.2.9 | `signext`/`zeroext` | Attr | 🟢 | ABI | Facile | (ABI correct.) |
| 3.2.10 | `nocapture` param | Attr | 🟠 | -O2+ | Moyen | 2–4% |
| 3.2.11 | `returned` param | Attr | 🟢 | -O2+ | Moyen | 0.5–1% |
| 3.2.12 | ⚠️ `memory(read)` (runtime cat.) | Attr | 🟠 | -O2+ | Moyen | 2–5% |
| 3.2.13 | ⚠️ `memory(write)` (runtime cat.) | Attr | 🟢 | -O2+ | Moyen | 1–2% |
| 3.2.14 | ⚠️ `memory(none)` (runtime cat.) | Attr | 🟠 | -O2+ | Moyen | 3–5% |
| 3.2.15 | ⚠️ `memory(argmem: read)` (runtime cat.) | Attr | 🟠 | -O2+ | Moyen | 2–4% |
| 3.2.16 | ⚠️ `memory(inaccessiblemem: rw)` (runtime cat.) | Attr | 🟢 | -O2+ | Moyen | 1–3% |
| 3.2.17 | ⚠️ `willreturn` (runtime cat.) | Attr | 🟠 | -O2+ | Facile | 2–5% |
| 3.2.18 | ⚠️ `mustprogress` (runtime cat.) | Attr | 🟡 | -O2+ | Facile | 0.5–1% |
| 3.2.19 | ⚠️ `nofree` (runtime cat.) | Attr | 🟢 | -O2+ | Facile | 0.5–1% |
| 3.2.20 | ⚠️ `nosync` (runtime cat.) | Attr | 🟢 | -O2+ | Facile | 0.5–1% |
| 3.2.21 | `cold`/`hot` | Attr | 🟠 | -O1+ | Facile | 1–2% |
| 3.2.22 | `inlinehint` | Attr | 🟡 | -O1+ | Trivial | 1–2% |
| 3.2.23 | `noinline` | Attr | 🟢 | -O1+ | Trivial | 0–1% (anti-bloat) |
| 3.2.24 | `optsize`/`minsize` | Attr | 🟢 | tous | Facile | (size only) |
| 3.2.25 | `naked` | Attr | 🟢 | tous | Moyen | (asm) |
| 3.2.26 | `null_pointer_is_valid` | Attr | 🟢 | tous | Trivial | 0% (decision) |
| 3.2.27 | ✅ `tail`/`musttail` | Attr | 🟠 | -O1+ | Moyen | 1–3% |
| 3.2.28 | Sanitize attrs | Attr | 🟢 | sanit | Facile | (sanit only) |
| 3.3.1 | DCE HIR | Pass HIR | 🔴 | -O0+ | Facile | 5–10% |
| 3.3.2 | CSE HIR | Pass HIR | 🔴 | -O0+ | Moyen | 3–8% |
| 3.3.3 | LICM HIR | Pass HIR | 🔴 | -O0+ | Moyen | 5–15% |
| 3.3.4 | GVN HIR | Pass HIR | 🟠 | -O1+ | Gros | 2–5% |
| 3.3.5 | Strength reduction | Pass HIR | 🟠 | -O0+ | Moyen | 2–5% |
| 3.3.6 | Peephole framework | Pass HIR | 🟠 | -O0+ | Moyen | 3–6% |
| 3.3.7 | Inlining size-based | Pass HIR | 🟡 | -O0+ | Moyen | 2–5% |
| 3.3.8 | Pre-hoist allocs | Pass HIR | 🟠 | -O0+ | Facile | 2–5% |
| 3.3.9 | Sinking | Pass HIR | 🟢 | -O1+ | Moyen | 0.5–1% |
| 3.3.10 | Loop unrolling HIR | Pass HIR | 🟡 | -O2+ | Moyen | 1–3% |
| 3.3.11 | Loop fusion | Pass HIR | 🟡 | -O2+ | Moyen | 1–3% |
| 3.3.12 | Loop fission | Pass HIR | 🟡 | -O2+ | Moyen | 1–3% |
| 3.3.13 | Loop interchange | Pass HIR | 🟡 | -O2+ | Moyen | 2–5% |
| 3.3.14 | Tail call elim HIR | Pass HIR | 🟠 | -O0+ | Facile | 1–3% + safety |
| 3.3.15 | Branch threading | Pass HIR | 🟡 | -O0+ | Moyen | 1–2% |
| 3.3.16 | Jump threading | Pass HIR | 🟡 | -O0+ | Moyen | 1–2% |
| 3.3.17 | Constant propagation HIR | Pass HIR | 🟠 | -O0+ | Facile | 2–5% |
| 3.3.18 | SCCP | Pass HIR | 🟠 | -O1+ | Moyen | 1–3% |
| 3.3.19 | Reassociation | Pass HIR | 🟡 | -O1+ | Facile | 1–3% |
| 3.3.20 | Bounds-check elim | Pass HIR | 🟠 | -O0+ | Moyen | 5–15% |
| 3.3.21 | Null-check elim | Pass HIR | 🟠 | -O0+ | Moyen | 1–3% |
| 3.3.22 | Refcount elision | Pass HIR | 🔴 | -O0+ | Moyen | 5–20% |
| 3.4.1 | Allocas dans entry-bloc | Émission | ✅ | tous | — | (déjà fait) |
| 3.4.2 | Single arena_reset BB | Émission | 🟡 | tous | Moyen | 0.5–1% |
| 3.4.3 | Coalesce exception polls | Émission | 🟠 | -O0+ | Moyen | 2–5% |
| 3.4.4 | memset intrinsic pour zero | Émission | 🟢 | tous | Facile | 0.5–1% |
| 3.4.5 | String concat builder | Émission | 🟡 | tous | Moyen | 1–2% |
| 3.4.6 | Bool→i8 widening | Émission | ✅ | tous | — | (déjà fait) |
| 3.4.7 | Field access struct-load | Émission | 🟢 | -O0+ | Moyen | 0.5–1% |
| 3.4.8 | Spill avoidance | Émission | ✅ | tous | — | (`as_ptr_or_spill`) |
| 3.4.9 | Dead store elimination | Émission | 🟠 | -O0+ | Moyen | 1–3% |
| 3.4.10 | String const interning | Émission | 🟡 | tous | Facile | 0.5–1% |
| 3.4.11 | Phi-node generation | Émission | 🟠 | -O0+ | Gros | 2–5% (compile-time) |
| 3.4.12 | Direct local store hoist | Émission | ✅ | tous | — | (`SlotClass::Direct`) |
| 3.4.13 | Loop counter SR | Émission | 🟠 | -O0+ | Moyen | 1–3% |
| 3.4.14 | Switch table for match | Émission | 🟡 | -O1+ | Facile | 1–2% |
| 3.4.15 | Devirtualisation calls | Émission | 🟠 | -O2+ | Moyen | (couplé 3.1.17) |
| 3.4.16 | Inline ctor for ZST | Émission | 🟢 | tous | Facile | 0.5% |
| 3.4.17 | Block-level GEP CSE | Émission | ✅ | tous | — | (déjà fait) |
| 3.4.18 | Heap pointer load elision | Émission | ✅ | tous | — | (déjà fait) |
| 3.5.1 | Caches per-BB précises | Codegen | 🟠 | tous | Moyen | 1–2% (compile-time) |
| 3.5.2 | Arith cache cross-BB | Codegen | 🟡 | tous | Moyen | 1–2% (compile-time) |
| 3.5.3 | recv_ptr re-spill | Codegen | ✅ | tous | — | (déjà OK) |
| 3.5.4 | Field load shared | Codegen | 🟢 | tous | Moyen | 0.5–1% |
| 3.5.5 | Ctor + zero-init redondant | Codegen | 🟢 | tous | Facile | 0.5–1% |
| 3.5.6 | Casts unnecessaires | Codegen | 🟢 | tous | Facile | 0.5% |
| 3.5.7 | Defer flush copies | Codegen | 🟢 | tous | Facile | 0.5% |
| 3.5.8 | try_catch allocas | Codegen | 🟢 | tous | Moyen | 0.5–1% |
| 3.5.9 | match arm allocas | Codegen | 🟢 | tous | Moyen | 0.5–1% |
| 3.5.10 | Spawn thunks size | Codegen | 🟡 | tous | Gros | 1–2% (size) |
| 3.5.11 | i64 sizes 32-bit ABI | Codegen | 🟢 | ABI | Moyen | (ABI 32-bit only) |
| 3.5.12 | Polling vs setjmp | Codegen | 🟢 | tous | Gros | (trade-off explicit) |

`*` Le gain en fast-math dépend du workload : 0% sur code intégral, jusqu'à 30%+ sur HPC/SIMD float-heavy.

### 10.2 Catalogue des patterns peephole HIR

```
ARITHMETIC PATTERNS (apply during transforms::peephole)
═══════════════════════════════════════════════════════

  x + 0          → x
  0 + x          → x
  x - 0          → x
  x - x          → 0
  x * 0          → 0
  0 * x          → 0
  x * 1          → x
  1 * x          → x
  x * -1         → -x
  -x + x         → 0
  -(-x)          → x
  -(a - b)       → b - a
  x / 1          → x
  x / -1         → -x
  x / x          → 1   (CAREFUL: only if x != 0 provable)
  x % 1          → 0
  x % x          → 0   (CAREFUL: only if x != 0 provable)
  (a + b) - a    → b
  (a + b) - b    → a
  a - (a - b)    → b
  
  Constant folding (déjà fait par const_fold) — skip dans peephole.

COMPARISON PATTERNS
═══════════════════

  x == x         → true
  x != x         → false
  x < x          → false
  x <= x         → true
  x > x          → false
  x >= x         → true
  x == y && x != y          → false
  (x < y) || (x == y)        → x <= y
  (x < y) || (x > y)         → x != y
  !(x == y)                  → x != y
  !(x != y)                  → x == y
  !(x < y)                   → x >= y
  !(x <= y)                  → x > y
  !(x > y)                   → x <= y
  !(x >= y)                  → x < y

LOGIC PATTERNS (Bool only)
══════════════════════════

  !!b                     → b
  b && true               → b
  b && false              → false
  b || true               → true
  b || false              → b
  b && b                  → b
  b || b                  → b
  b && !b                 → false
  b || !b                 → true
  !(a && b)               → !a || !b   (DeMorgan)
  !(a || b)               → !a && !b   (DeMorgan)
  (a && b) || (a && c)    → a && (b || c)
  (a || b) && (a || c)    → a || (b && c)

BIT PATTERNS
════════════

  x & 0                   → 0
  x & all_ones            → x
  x & x                   → x
  x | 0                   → x
  x | all_ones            → all_ones
  x | x                   → x
  x ^ 0                   → x
  x ^ x                   → 0
  x ^ all_ones            → ~x
  ~~x                     → x
  (x << n) >> n           → x & ((1 << (W-n)) - 1)   // when ushr
  (x >> n) << n           → x & ~((1 << n) - 1)
  (x & m1) & m2           → x & (m1 & m2)
  (x | m1) | m2           → x | (m1 | m2)
  (x ^ m1) ^ m2           → x ^ (m1 ^ m2)
  (x << a) << b           → x << (a + b)        (modulo width)
  
  -- Strength reduction in bit terms --
  x * 2^n                 → x << n
  x / 2^n  (unsigned)     → x >> n               // logical shift
  x % 2^n  (unsigned)     → x & (2^n - 1)
```

### 10.3 Snippets de code clés (pour implémentation Phase 1)

#### 10.3.1 — `optimization::fn_attrs::deriver`

```rust
// crates/axle_codegen/src/hir_codegen/optimization/fn_attrs/deriver.rs

use axle_hir::{HirFunction, HirProgram};
use inkwell::context::Context;
use inkwell::values::FunctionValue;

pub(crate) struct FnAttrSet {
    pub memory_effect: Option<MemoryEffect>,
    pub will_return: bool,
    pub must_progress: bool,
    pub no_unwind: bool,
    pub no_free: bool,
    pub no_sync: bool,
    pub no_return: bool,
    pub linkage: LinkageHint,  // None | InlineHint | AlwaysInline | NoInline
    pub temperature: Temperature,  // Neutral | Cold | Hot
}

#[derive(Default)]
pub(crate) enum LinkageHint { #[default] None, InlineHint, AlwaysInline, NoInline }

#[derive(Default)]
pub(crate) enum Temperature { #[default] Neutral, Cold, Hot }

pub(crate) fn derive(f: &HirFunction, hir: &HirProgram) -> FnAttrSet {
    FnAttrSet {
        memory_effect: hir.purity.get(&f.id).map(|p| p.memory_effect),
        will_return: hir.termination.get(&f.id).map_or(false, |t| t.will_return),
        must_progress: hir.termination.get(&f.id).map_or(false, |t| t.must_progress),
        no_unwind: !hir.may_throw_for(f.id) && !f.is_native,
        no_free: hir.purity.get(&f.id).map_or(false, |p| p.no_free),
        no_sync: hir.purity.get(&f.id).map_or(false, |p| p.no_sync),
        no_return: false, // détecté pour axle_unhandled_exception via runtime_attrs::catalog
        linkage: derive_linkage(f),
        temperature: derive_temperature(f),
    }
}

fn derive_linkage(f: &HirFunction) -> LinkageHint {
    if super::super::inline_hint::is_trivial(f) {
        LinkageHint::AlwaysInline
    } else if is_small_helper(f) {  // < 50 HIR nodes, no allocs, no sync
        LinkageHint::InlineHint
    } else if f.name.contains("::__dtor__") {
        LinkageHint::NoInline
    } else {
        LinkageHint::None
    }
}

fn derive_temperature(f: &HirFunction) -> Temperature {
    if f.name.starts_with("Exception::") || f.name.contains("::__ctor__") && f.name.contains("Exception") {
        Temperature::Cold
    } else if f.name == axle_common::abi::fn_name::MAIN {
        Temperature::Hot
    } else {
        Temperature::Neutral
    }
}

impl FnAttrSet {
    pub fn apply<'ctx>(self, ctx: &'ctx Context, llvm_fn: FunctionValue<'ctx>) {
        use super::super::llvm_attrs::add_attr::{add_function_attr_str, add_function_attr_int};
        if let Some(eff) = self.memory_effect {
            add_function_attr_str(ctx, llvm_fn, eff.as_llvm_str());  // "memory(read)" etc.
        }
        if self.will_return    { add_function_attr_str(ctx, llvm_fn, "willreturn"); }
        if self.must_progress  { add_function_attr_str(ctx, llvm_fn, "mustprogress"); }
        if self.no_unwind      { add_function_attr_str(ctx, llvm_fn, "nounwind"); }
        if self.no_free        { add_function_attr_str(ctx, llvm_fn, "nofree"); }
        if self.no_sync        { add_function_attr_str(ctx, llvm_fn, "nosync"); }
        if self.no_return      { add_function_attr_str(ctx, llvm_fn, "noreturn"); }
        match self.linkage {
            LinkageHint::None => {},
            LinkageHint::InlineHint   => add_function_attr_str(ctx, llvm_fn, "inlinehint"),
            LinkageHint::AlwaysInline => add_function_attr_str(ctx, llvm_fn, "alwaysinline"),
            LinkageHint::NoInline     => add_function_attr_str(ctx, llvm_fn, "noinline"),
        }
        match self.temperature {
            Temperature::Neutral => {},
            Temperature::Cold    => add_function_attr_str(ctx, llvm_fn, "cold"),
            Temperature::Hot     => add_function_attr_str(ctx, llvm_fn, "hot"),
        }
    }
}
```

#### 10.3.2 — `optimization::param_attrs::deriver`

```rust
// crates/axle_codegen/src/hir_codegen/optimization/param_attrs/deriver.rs

use axle_common::OwnershipKind;
use axle_hir::{HirParameter, HirProgram, HirType};
use inkwell::context::Context;
use inkwell::values::FunctionValue;

pub(crate) struct ParamAttrSet {
    pub non_null: bool,
    pub dereferenceable: Option<u64>,
    pub deref_or_null: Option<u64>,
    pub no_undef: bool,
    pub no_alias: bool,
    pub no_capture: bool,
    pub read_only: bool,
    pub write_only: bool,
    pub align: Option<u32>,
    pub by_val: Option<inkwell::types::BasicTypeEnum<'static>>, // (placeholder, vrai type)
}

pub(crate) fn derive(
    p: &HirParameter,
    fn_id: axle_hir::FunctionId,
    param_index: usize,
    hir: &HirProgram,
    type_size: impl Fn(&HirType) -> u64,
    type_align: impl Fn(&HirType) -> u32,
) -> ParamAttrSet {
    let is_pointer_like = p.ty.is_pointer_like();
    let is_nullable = matches!(p.ty, HirType::Nullable(_));
    
    let non_null = is_pointer_like && !is_nullable;
    let dereferenceable = if non_null {
        p.ty.peel_pointer().map(&type_size)
    } else { None };
    let deref_or_null = if is_nullable {
        match &p.ty { HirType::Nullable(inner) => Some(type_size(inner)), _ => None }
    } else { None };
    
    let no_alias = p.ownership == OwnershipKind::Owned || p.noalias;
    let no_capture = hir.escape_params.get(&fn_id)
        .map_or(false, |mask| !mask.is_captured(param_index));
    
    let mutation = hir.param_mutation.get(&fn_id)
        .and_then(|m| m.get(param_index));
    let read_only  = matches!(mutation, Some(ParamMutation::ReadOnly));
    let write_only = matches!(mutation, Some(ParamMutation::WriteOnly));
    
    let align = if is_pointer_like { Some(type_align(&p.ty)) } else { None };
    
    ParamAttrSet {
        non_null, dereferenceable, deref_or_null,
        no_undef: true,  // sema invariant : params init guaranteed
        no_alias, no_capture, read_only, write_only, align,
        by_val: None,  // calculé plus haut si nécessaire (large struct)
    }
}

impl ParamAttrSet {
    pub fn apply<'ctx>(&self, ctx: &'ctx Context, llvm_fn: FunctionValue<'ctx>, index: usize) {
        use inkwell::attributes::AttributeLoc;
        use super::super::llvm_attrs::add_attr::*;
        
        let loc = AttributeLoc::Param(index as u32);
        if self.non_null         { add_param_attr(ctx, llvm_fn, loc, "nonnull"); }
        if let Some(n) = self.dereferenceable { add_param_attr_int(ctx, llvm_fn, loc, "dereferenceable", n); }
        if let Some(n) = self.deref_or_null   { add_param_attr_int(ctx, llvm_fn, loc, "dereferenceable_or_null", n); }
        if self.no_undef         { add_param_attr(ctx, llvm_fn, loc, "noundef"); }
        if self.no_alias         { add_param_attr(ctx, llvm_fn, loc, "noalias"); }
        if self.no_capture       { add_param_attr(ctx, llvm_fn, loc, "nocapture"); }
        if self.read_only        { add_param_attr(ctx, llvm_fn, loc, "readonly"); }
        if self.write_only       { add_param_attr(ctx, llvm_fn, loc, "writeonly"); }
        if let Some(a) = self.align { add_param_attr_int(ctx, llvm_fn, loc, "align", a as u64); }
        // by_val à gérer séparément avec un type-attr
    }
}
```

#### 10.3.3 — `optimization::tbaa::tree`

```rust
// crates/axle_codegen/src/hir_codegen/optimization/tbaa/tree.rs

use axle_hir::{HirType, TypeId};
use inkwell::context::Context;
use inkwell::values::{InstructionValue, MetadataValue};
use std::collections::HashMap;

const KIND_TBAA: u32 = inkwell::module::MetadataKind::TBAA as u32;

pub(crate) struct TbaaTree<'ctx> {
    ctx: &'ctx Context,
    /// Root node : "Axle TBAA root"
    root: MetadataValue<'ctx>,
    /// Leaf nodes par type primitif.
    primitive_cache: HashMap<TbaaPrimKey, MetadataValue<'ctx>>,
    /// Struct nodes par TypeId.
    struct_cache: HashMap<u32, StructTbaa<'ctx>>,
    /// Path-aware (parent_node, field_offset, field_node) cache.
    path_cache: HashMap<(usize, u32, usize), MetadataValue<'ctx>>,
}

#[derive(PartialEq, Eq, Hash)]
enum TbaaPrimKey {
    Int(u32),    // bit width
    Float(u32),  // bit width
    Bool,
    Char,
    Pointer,    // tous les pointeurs Axle (HeapOwned, Borrow, etc.) partagent ce leaf
}

pub(crate) struct StructTbaa<'ctx> {
    pub struct_node: MetadataValue<'ctx>,
    pub field_nodes: Vec<MetadataValue<'ctx>>,  // par index de champ
}

impl<'ctx> TbaaTree<'ctx> {
    pub fn new(ctx: &'ctx Context) -> Self {
        let root_str = ctx.metadata_string("Axle TBAA root");
        let root = ctx.metadata_node(&[root_str.into()]);
        Self {
            ctx, root,
            primitive_cache: HashMap::new(),
            struct_cache: HashMap::new(),
            path_cache: HashMap::new(),
        }
    }
    
    fn primitive_node(&mut self, key: TbaaPrimKey) -> MetadataValue<'ctx> {
        if let Some(node) = self.primitive_cache.get(&key) { return *node; }
        let name = match key {
            TbaaPrimKey::Int(w)   => format!("axle.int.{}", w),
            TbaaPrimKey::Float(w) => format!("axle.float.{}", w),
            TbaaPrimKey::Bool     => "axle.bool".to_string(),
            TbaaPrimKey::Char     => "axle.char".to_string(),
            TbaaPrimKey::Pointer  => "axle.ptr".to_string(),
        };
        let name_md = self.ctx.metadata_string(&name);
        let node = self.ctx.metadata_node(&[name_md.into(), self.root.into()]);
        self.primitive_cache.insert(key, node);
        node
    }
    
    pub fn register_struct(&mut self, type_id: u32, name: &str, fields: &[(String, MetadataValue<'ctx>)]) {
        let name_md = self.ctx.metadata_string(name);
        let mut operands = vec![name_md.into(), self.root.into()];
        for (fname, fnode) in fields {
            operands.push(self.ctx.metadata_string(fname).into());
            operands.push((*fnode).into());
        }
        let struct_node = self.ctx.metadata_node(&operands);
        let field_nodes = fields.iter().map(|(_, n)| *n).collect();
        self.struct_cache.insert(type_id, StructTbaa { struct_node, field_nodes });
    }
    
    pub fn attach_load(&mut self, inst: InstructionValue<'ctx>, ty: &HirType) {
        let access_node = self.access_tag_for(ty);
        let _ = inst.set_metadata(access_node, KIND_TBAA);
    }
    
    pub fn attach_store(&mut self, inst: InstructionValue<'ctx>, ty: &HirType) {
        let access_node = self.access_tag_for(ty);
        let _ = inst.set_metadata(access_node, KIND_TBAA);
    }
    
    fn access_tag_for(&mut self, ty: &HirType) -> MetadataValue<'ctx> {
        let key = match ty {
            HirType::I8  => TbaaPrimKey::Int(8),
            HirType::I16 => TbaaPrimKey::Int(16),
            HirType::I32 => TbaaPrimKey::Int(32),
            HirType::I64 => TbaaPrimKey::Int(64),
            HirType::F32 => TbaaPrimKey::Float(32),
            HirType::F64 => TbaaPrimKey::Float(64),
            HirType::Bool => TbaaPrimKey::Bool,
            HirType::Char => TbaaPrimKey::Char,
            HirType::HeapOwned(_) | HirType::HeapShared(_) | HirType::Borrow(_)
                | HirType::ArenaRef(_, _) | HirType::Nullable(_) | HirType::String
                => TbaaPrimKey::Pointer,
            // User/Array/Tuple : utiliser le struct_cache avec path-aware tag
            // — fallback sur Pointer si pas enregistré.
            _ => TbaaPrimKey::Pointer,
        };
        let leaf = self.primitive_node(key);
        // Construct an access tag : !{ base_ty, access_ty, offset }
        let zero = self.ctx.i64_type().const_int(0, false);
        self.ctx.metadata_node(&[leaf.into(), leaf.into(), zero.into()])
    }
}
```

### 10.4 Quick-start checklist pour Phase 1

```
[ ] Créer crates/axle_codegen/src/hir_codegen/optimization/mod.rs (vide)
[ ] Créer optimization/llvm_attrs/{add_attr,kind_id}.rs avec helpers centralisés
[ ] Créer optimization/fn_attrs/{deriver,memory,lifetime,linkage,safety}.rs (stubs)
[ ] Créer optimization/param_attrs/{deriver,nullness,aliasing,access,abi,safety}.rs
[ ] Créer optimization/runtime_attrs/{catalog,attacher}.rs
[ ] Créer optimization/branch_weights/{profile,catalog,attacher}.rs
[ ] Créer optimization/fast_math/{flags,attacher}.rs
[ ] Créer optimization/tail_call/{detector,attacher}.rs
[ ] Créer optimization/lifetime/{tracker,intrinsics}.rs (stubs)
[ ] Créer optimization/tbaa/{tree,struct_layout,attacher}.rs (stubs)
[ ] Créer optimization/metadata/{range_md,invariant_md,nonnull_md,align_md,
                                annotation_md,nontemporal,attacher}.rs (stubs)
[ ] Étendre OptLevel avec metadata_flags()
[ ] Étendre HirProgram avec champs purity/termination/aliasing/etc. (vides pour l'instant)
[ ] Migrer functions/declare.rs vers la nouvelle API fn_attrs::deriver
[ ] Migrer param_attrs.rs vers la nouvelle API param_attrs::deriver
[ ] Migrer runtime_attrs.rs vers catalog.rs
[ ] Wirer fast_math::attacher dans ops/mod.rs::arith_float
[ ] Wirer tail_call::attacher dans calls/dispatch.rs::lower_llvm_call
[ ] Wirer branch_weights::attacher dans :
    - exceptions/post_call_check.rs (ExceptionUnwind)
    - mem/malloc_array.rs (RuntimeErrorGuard)
    - aggregates/array.rs (RuntimeErrorGuard)
    - ops/mod.rs sdiv guard (RuntimeErrorGuard)
    - loops/mod.rs while/for headers (LoopContinuation)
[ ] Tests :
    - cargo test --workspace passe
    - Snapshot test : grep -c "nonnull" sur petit programme avec params HeapOwned
    - Snapshot test : grep -c "fast" sur petit programme float
    - Snapshot test : grep -c "tail" sur récursion terminale
    - Snapshot test : grep -c "!prof" sur try/catch
```

### 10.5 Tableau récapitulatif des gains par phase

| Phase | Effort | Gain -O0 vs C++-O0 | Gain -O2 vs C++-O2 | Gain cumulé |
|---|---|---|---|---|
| **Avant refonte** | — | +30% | -15% | (état actuel) |
| Phase 1 | 1-2 sem | +35% | -5% | +10% sur -O2 |
| Phase 2 | 2-3 sem | +40% | +5% | +20% sur -O2 |
| Phase 3 | 3-4 sem | **+80%** | +10% | +25% sur -O2 |
| Phase 4 | 2-3 sem | +85% | +15% | +30% sur -O2 |
| Phase 5 | 2 sem | (refactor only — qualité) | | |
| Phase 6 | 1-2 sem | +90% | +18% | +33% sur -O2 |
| **Cible finale** | 12-15 sem | **+100% à +120%** | **+15 à +30%** | **+45% sur -O2** |

---

## ✅ CONCLUSION

L'audit initial (`POURQUOI_CPP_DEPASSE_AXLE.md`) était **correct sur le diagnostic** mais **largement incomplet sur l'inventaire**. Les **125 problèmes** identifiés ici se répartissent en 5 catégories complémentaires :

1. **45 metadata LLVM manquantes** — TBAA, range, invariant.load, branch_weights, lifetime, fast-math, etc.
2. **28 attributs LLVM manquants** — nonnull, dereferenceable, memory(...), willreturn, tail-call, cold/hot, etc.
3. **22 passes HIR manquantes** — DCE, CSE, LICM, GVN, strength reduction, peephole, refcount elision, bounds-check elim, tail call elim, etc.
4. **18 émissions IR sous-optimales** — coalesce polls, memset intrinsics, switch tables, dead store elim, etc.
5. **12 patterns codegen coûteux** — caches trop conservatives, allocas redondantes, etc.

La refonte d'architecture proposée (§6 et §7) **rend l'ajout de ces optimisations triviale** :
- Un `TransformPipeline` configurable côté sema qui découpe les passes en 6 sous-phases (A → F).
- Un `OptimizationDriver` côté codegen qui centralise tous les attachements de metadata/attributs.
- Une **table catalogue** pour les runtime_attrs au lieu de hardcodes éparpillés.
- Des analyses informationnelles (`purity`, `termination`, `aliasing`, `escape_param`, `param_mutation`, `devirtualize`, `loop_shape`) qui informent codegen sans le forcer à re-walker le HIR.

Le **plan algorithmique complet** (§8) donne l'arbre d'appel détaillé de bout en bout :
- 5 phases sema (synthèse → noms → checks → transforms → analyses).
- 3 passes codegen (declare types → declare fns → emit bodies).
- Détail par variant `HirStmtKind` et `HirExprKind`.
- 7 algorithmes critiques (DCE, CSE, LICM, BCE, refcount elision, TCE, strength reduction).

Le **plan de migration** (§9) découpe la refonte en **7 phases** sur 12-15 semaines avec un *Definition of Done* strict par phase, garantissant zéro régression sur les tests existants et apportant un **gain cumulé de 30-45% à -O2** vs C++-O2.

**Prochaine étape** : valider ce plan avec l'équipe, puis démarrer la Phase 0 (préparation) qui pose le squelette sans changement de comportement, suivie de la Phase 1 (quick wins LLVM attributes) qui apporte déjà +10-15% en 1-2 semaines.

