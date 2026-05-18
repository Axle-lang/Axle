# Audit de maintenance — `axle_sema/hir_builder` ↔ `axle_codegen/hir_codegen`

> **Périmètre strict** : ce rapport ne couvre **que** :
> - `crates/axle_sema/src/hir_builder/**`
> - `crates/axle_codegen/src/hir_codegen/**`
> - leur interface (HIR enrichi côté sema → consommé côté codegen)
>
> **Hors périmètre** : `axle_hir`, `axle_parser`, `axle_runtime`, `axle_lsp`, `axle_cli`, `axle_stdlib`, etc.
> Ces zones ne sont mentionnées que lorsqu'elles influencent le contrat sema → codegen.
>
> **Aucune feature** ajoutée. Tous les comportements observables existants (sample-tests, code Axle qui compile, code Axle volontairement défectueux qui est `result.is_failed`) doivent **rester identiques**.

---

## Table des matières

1. [Constat de la situation actuelle](#1-constat)
2. [Problèmes critiques (P0)](#2-p0)
3. [Problèmes majeurs d'architecture (P1)](#3-p1)
4. [Problèmes secondaires (P2)](#4-p2)
5. [Doublons & symétries non factorisées (P2/P3)](#5-doublons)
6. [Architecture corrigée — schéma ASCII complet](#6-archi)
7. [Plan algorithmique d'appel — arbre complet](#7-plan)
8. [Inventaire des renommages / déplacements](#8-renames)
9. [Inventaire des helpers/classes à créer](#9-helpers)
10. [Plan de migration par étapes](#10-migration)
11. [Annexe — constantes & messages d'erreurs à centraliser](#11-constants)

---

<a name="1-constat"></a>
## 1. Constat de la situation actuelle

### 1.1 Volumes mesurés

| Zone | Fichiers | LOC totales | Plus gros fichier |
|---|---:|---:|---|
| `axle_sema/src/hir_builder` | ~95 fichiers | ~24 k | `transforms/escape/arena.rs` (~682) |
| `axle_codegen/src/hir_codegen` | ~110 fichiers | ~30 k | `loops/range.rs` (399), `emit_state.rs` (405), `program_codegen.rs` (383), `loops/auto_hint/strided.rs` (374), `alloc/heap.rs` (347), `cache_api.rs` (353) |

### 1.2 Ce qui est sain

- **Layering R-06 respecté** : zéro `use axle_sema::` dans `axle_codegen`, zéro `use axle_codegen::` dans `axle_sema`. Validé par `tools/check_layers.sh`.
- **Dispatchers exhaustifs** : `expr/dispatcher.rs` et `stmt/dispatcher.rs` n'ont **pas** d'arm `_ => …` sur `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Ajouter une variante HIR casse la compilation tant qu'elle n'est pas lowée.
- **Centralisation labels LLVM** : `axle_codegen/src/labels.rs` (436 lignes) — tous les `name` passés aux builders inkwell viennent de constantes `LL_*`.
- **Centralisation symboles ABI** : `axle_common::abi::*` est la seule source pour les noms FFI runtime/stdlib.
- **Centralisation messages d'erreur** : `axle_sema/src/error/msg/*.rs` (10 sous-fichiers thématiques), `axle_codegen/src/error/msg/*.rs` (7 sous-fichiers thématiques). Factories nommées sémantiquement (pas de `format!` sauvage).
- **Contrat `sema décide / codegen transcrit` partiellement matérialisé** : `HirFunction` porte déjà `may_throw`, `uses_arena`, `ctor_inits_all`, `effective_return_type`, `inline_hint`, et `HirProgram` porte `tail_call_sites`. Bon début.
- **Pipeline sema documenté et propre** : 6 étapes ordonnées, freeze de l'IdTable, sort déterministe des erreurs, asserts well-formed en debug.

### 1.3 Ce qui ne va pas (synthèse)

| # | Problème | Sévérité | Catégorie |
|---|----------|---------:|-----------|
| **1** | **Auto-hint de boucles (4 détecteurs)** vit en codegen alors que c'est une analyse pure HIR | **P0** | Responsabilité |
| **2** | **`effective_vectorize_hint`** (combine source + auto-detect) recalculé au codegen pour `while` et `do-while` | **P0** | Responsabilité |
| **3** | **Auto-hint décidé dans le dispatcher `stmt/dispatcher.rs`** (lignes 126-148) — décision dans un router | **P0** | Responsabilité + SRP |
| **4** | **`coerce_numeric`** en codegen — coercion implicite décidée à la lowering au lieu d'être stampée par un `HirExprKind::Cast` | **P0** | Responsabilité |
| **5** | **`call_is_pure`** en codegen — décision de cache-purity recomputée par HIR-walk à chaque call | **P0** | Responsabilité |
| **6** | **`pointer_is_nonnull` / `nullness.rs`** — codegen relit le type pour décider `nonnull` (déjà reconnu comme une fuite par la doc) | **P1** | Responsabilité |
| **7** | **`needs_zero_init`** en codegen — lookup HIR.functions[ctor_fid].ctor_inits_all alors qu'on pourrait stamper `HirAllocation.requires_zero_init` | **P1** | Responsabilité |
| **8** | **`lower_body` (functions/emit_body.rs)** — décide si la trailing-expression est un return par match sur `f.return_type` + `effective_return_type` | **P1** | Responsabilité |
| **9** | **Fichiers volumineux** (>350 LOC) : `range.rs`, `emit_state.rs`, `program_codegen.rs`, `auto_hint/strided.rs`, `alloc/heap.rs`, `cache_api.rs`, `loops/mod.rs`, `transforms/escape/arena.rs` | **P1** | Découpage |
| **10** | **`stmt/dispatcher.rs`** — pattern de duplication structurel `HirForOfStmt` / `HirForInStmt` via or-pattern : signe que les deux variantes auraient dû partager une structure | **P2** | Doublon |
| **11** | **Compat re-exports** dans `hir_codegen/mod.rs` (lignes 52-65) — alias historiques `dispatch_expr`, `allocation`, `free_stmt`, etc., conservés pour ne pas migrer les 28 sites callers | **P2** | Hygiène |
| **12** | **`runtime_attrs.rs` (ctx/)** — 41 lignes qui ne font que déléguer à `optimization::runtime_attrs::apply` | **P2** | Hygiène |
| **13** | **`LowerCtx::generic_instances`** typé `HashMap<(TypeId, Vec<&'static str>), TypeId>` — `&'static str` louche dans une key persistante | **P2** | Type leak |
| **14** | **Aliasing field flag `nonnull`** sur `HirParameter::noalias` + `HirParameter::abi_attrs` — duplication conceptuelle, deux sources de vérité pour des trucs proches | **P2** | Doublon |
| **15** | **Absence de classe `LoopShape` analysée et stampée** — `loop_shape::run` ne stampe que `has_outer_continue`, pas un `Affine/Strided/RandomAccess/Generic` complet | **P2** | HIR pauvre |
| **16** | **Pas de `HirBlock.terminal_expression: ExprRole`** — la décision tail-return est refaite chaque fois | **P3** | HIR pauvre |
| **17** | **Auto-hint detector files (`strided.rs`, `random_access.rs`)** — 600+ LOC de walkers HIR vivant en codegen | **P0** | Responsabilité + Volume |

> Les sévérités sont **classées** comme suit :
> **P0** = bloquant pour respecter le contrat "codegen transcrit".
> **P1** = architecture compromise mais le binaire compile.
> **P2** = hygiène / dette technique.
> **P3** = nice-to-have.

---

<a name="2-p0"></a>
## 2. Problèmes critiques (P0) — violations du contrat `sema décide / codegen transcrit`

> **Règle de fer** : tout ce qui est une **décision** (purity, coercion, vectorize-hint, layout, tail-position, nonnull-ness, type-id-stamping, zero-init nécessité, etc.) doit vivre **en sema** et être lue **en codegen**. Le codegen ne doit faire que de la **traduction** mécanique HIR → LLVM.

### 2.1 [P0] L'auto-hint des boucles est une analyse, pas un lowering

**Localisation actuelle** :
```
axle_codegen/src/hir_codegen/loops/auto_hint/
├── mod.rs              (24 lignes — pure re-export)
├── nested.rs           (44 lignes — walker HIR)
├── random_access.rs    (230 lignes — walker HIR + 2 HashSet)
├── small_unroll.rs     (30 lignes — pattern-match HIR)
└── strided.rs          (374 lignes — walker HIR + 4 helpers)
```

**Total** : ~700 lignes de **walkers HIR purs** vivant en codegen.

**Symptômes** :

1. `loops/mod.rs::effective_vectorize_hint(source, body)` — fonction qui combine le `vectorize_hint` source-level avec `auto_hint::is_strided_scatter(body)` au moment de la lowering du `while` / `do-while`. Cette logique de combinaison est de la **décision**.
2. `stmt/dispatcher.rs` lignes 126-148 — la même chose pour `for-of-range` (small_const + heavy_inner + has_non_affine), **dans le dispatcher** (un router ne doit pas décider).
3. Trois walkers HIR récursifs (`contains_heavy_inner_loop`, `has_non_affine_indexed_read`, `is_strided_scatter`) implémentés en codegen — ils ne consultent **aucune** info LLVM, ils ne font qu'inspecter le HIR.

**Conséquences** :

- Impossible d'optimiser le HIR avant LLVM sans dupliquer ces walkers.
- Le dispatcher de codegen mélange routage et décision (SRP cassé).
- 700 LOC de logique non-LLVM vivent dans le crate qui ne devrait faire que de la traduction.
- Tester ces heuristiques nécessite un `Context::create()` LLVM même si rien n'est émis.

**Correction**:

Voir [§7.3.B](#7-plan) (`vectorize_hint` analysis). En résumé :

- Créer `axle_sema/src/hir_builder/analysis/vectorize_hint.rs` qui :
  1. Reprend exactement les walkers existants (`is_strided_scatter`, `has_non_affine_indexed_read`, `contains_heavy_inner_loop`, `small_const_zero_to_n`).
  2. Décide le `effective_vectorize_hint` par boucle (combine source + auto-detect).
  3. Stampe le résultat dans `HirForOfStmt::vectorize_hint`, `HirForInStmt::vectorize_hint`, `HirWhileStmt::vectorize_hint`, `HirDoWhileStmt::vectorize_hint` — qui deviennent **autoritatifs** (plus de "combiner après").
- Codegen : la fonction `effective_vectorize_hint` disparaît ; la dispatcher pour `ForOf`/`ForIn` se simplifie à passer `*vectorize_hint` directement à `for_of_range`.
- Le dossier `axle_codegen/src/hir_codegen/loops/auto_hint/` est **entièrement supprimé**.

---

### 2.2 [P0] La coercion numérique est implicite côté codegen

**Localisation** : `axle_codegen/src/hir_codegen/expr/numeric.rs::coerce_numeric` (~76 lignes).

**Symptôme** : appelée depuis `ops::arith`, `ops::cmp`, `loops/range.rs`, etc., pour insérer `sext` / `zext` / `trunc` / `sitofp` / `fpext` / `fptrunc` selon les types des opérandes. Donc :

- Sema produit un `HirArithBinary { op: Add, lhs: <i32>, rhs: <i64> }` sans typage uniforme.
- Codegen regarde les types, décide quelle conversion appliquer, et l'émet.

**Pourquoi c'est mal** :

- La logique de conversion est **identique** à ce que ferait `HirExprKind::Cast` — mais elle est laissée implicite.
- Sema devrait insérer un `Cast(lhs, target_ty, CastKind::IntWiden)` quand il typifie un `Add(i32, i64) → i64`.
- À ce moment, codegen lit juste le `Cast` et émet l'instruction LLVM correspondante.

**Conséquence pratique** : aujourd'hui, codegen contient **deux** mécanismes de cast : `expr/casts.rs` (qui lit `HirExprKind::Cast` explicite) et `expr/numeric.rs` (qui devine la coercion implicite). C'est un doublon de responsabilité.

**Correction** :

- Sema : `hir_builder/expr/binary/arith.rs::check` insère des `HirExprKind::Cast` au-dessus des opérandes pour normaliser au type commun (déjà calculé pour le typage).
- Codegen : `expr/numeric.rs::coerce_numeric` **disparaît** ; tous les call-sites (`ops::arith`, `ops::cmp`, `loops/range.rs::for_of_range`) deviennent triviaux car ils manipulent déjà des valeurs LLVM au bon type.

**Régression-tests** : tous les `tests/samples/compile_pass/arith_*.axle` doivent toujours produire un binaire identique.

---

### 2.3 [P0] `call_is_pure` recompute une décision à chaque appel

**Localisation** : `axle_codegen/src/hir_codegen/expr/calls.rs::call_is_pure` (~30 lignes).

**Symptôme** : à chaque `HirExprKind::Call`, le codegen :
1. regarde le `HirCallTarget`,
2. interroge `cg.callee_may_throw(id)`,
3. itère sur `args` pour vérifier `a.ty.is_by_value_scalar()`,
4. décide de `clear_local_load_cache()` ou non.

C'est une décision **complètement déterminée par le HIR** — elle pourrait être stampée à la création de l'expression Call.

**Correction proposée** :

Sema (nouveau passe `analysis::call_effects` ou intégré dans `purity::run`) calcule pour chaque `HirCallExpr` :

```rust
pub struct HirCallEffects {
    pub may_alias_caller_locals: bool,  // = !call_is_pure
}
```

Stampé sur `HirCallExpr.effects` (nouveau champ) ou sur une side-table `HirProgram.call_effects: HashMap<HirNodeId, HirCallEffects>` symétrique à `tail_call_sites`.

Codegen → `if cg.hir.call_effects_for(expr.id).may_alias_caller_locals { cg.clear_local_load_cache() }`.

---

### 2.4 [P0] `dispatcher.rs` mélange routage et décision

**Localisation** : `axle_codegen/src/hir_codegen/stmt/dispatcher.rs` lignes 99-160.

**Code actuel** :

```rust
HirStmtKind::ForOf(...) | HirStmtKind::ForIn(...) => match &iterable.ty {
    HirType::Range(elem_ty) => {
        use super::loops::auto_hint::{
            contains_heavy_inner_loop, has_non_affine_indexed_read, small_const_zero_to_n,
        };
        let effective_hint = if vectorize_hint.is_some() {
            *vectorize_hint
        } else if small_const_zero_to_n(iterable).is_some()
            && contains_heavy_inner_loop(body)
        { Some(VectorizeHint::UnrollDisable) } else {
            // ... encore 15 lignes de décision ...
        };
        super::loops::for_of_range(cg, pattern, iterable, elem_ty, body, effective_hint, ...)
    }
    _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
},
```

**Pourquoi c'est mal** :

- Le `stmt/dispatcher.rs` doit **router** : `match HirStmtKind` → call un lowerer thématique. Point.
- Inclure 40 lignes de logique de hint dans le router viole le SRP du dispatcher et casse l'abstraction.
- L'or-pattern `ForOf(...) | ForIn(...)` masque le fait que **les deux structures sont structurellement identiques** (toute la suite use `pattern`, `iterable`, `body`, `vectorize_hint`, `has_outer_continue`).

**Correction** (intervient après la fix de §2.1) :

```rust
HirStmtKind::ForOf(s) | HirStmtKind::ForIn(s) => super::loops::for_of_range_stmt(cg, s),
```

Une seule ligne, un seul nom de fonction. Tout le reste est en sema (via `vectorize_hint` analysis) et dans `loops::for_of_range_stmt`.

> **Sous-problème** : voir [§5.1](#5-doublons) — `HirForOfStmt` et `HirForInStmt` mériteraient d'être unifiés en `HirForRangeStmt` avec un discriminant `iteration_kind: ForOf | ForIn`.

---

### 2.5 [P0] Auto-hint walker files sont énormes

**`strided.rs` — 374 lignes**, **`random_access.rs` — 230 lignes**. Ces deux fichiers contiennent uniquement des walkers HIR récursifs ; aucune dépendance LLVM. Ils doivent être déplacés en sema (qui a l'infrastructure `HirVisit` / `HirVisitMut` adéquate), pas portés tels quels.

**Tracker** : voir [§6 schéma](#6-archi) — nouvelle localisation `axle_sema/src/hir_builder/analysis/vectorize_hint/`.

---

<a name="3-p1"></a>
## 3. Problèmes majeurs d'architecture (P1)

### 3.1 [P1] `pointer_is_nonnull` lit le type au codegen

**Localisation** : `axle_codegen/src/hir_codegen/optimization/param_attrs/` (sous-dossier).

**Doc actuel** (`.claude/docs/codegen/optimization/attrs-param.md`) :
> "This 'from-the-type' computation is a **slight leak** of responsibility — sema should stamp the `nonnull: bool` bit on the HIR, and codegen would just read it. Tracking: `HirAccess.metadata.nonnull` future field, see remaining.md §6.2."

**Bonne nouvelle** : `analysis::param_abi_attrs::run` existe déjà et stampe `HirParameter::abi_attrs`. Donc une partie est faite. Il reste à :
- Déprécier `nullness.rs` ou ne plus l'appeler — utiliser `HirParameter::abi_attrs.nonnull`.
- Étendre aux loads (`!nonnull` metadata) : ajouter `HirAccess::is_nonnull_load` (sema) au lieu de relire le type.

### 3.2 [P1] `needs_zero_init` réinterroge la HIR

**Localisation** : `axle_codegen/src/hir_codegen/alloc/heap.rs::needs_zero_init` lignes 189-197.

**Code** :
```rust
fn needs_zero_init(cg: &ProgramCodegen, ty: TypeId) -> bool {
    let Some(&ctor_fid) = cg.indices.constructors.get(&ty) else { return true; };
    let Some(ctor) = cg.hir.functions.get(ctor_fid.0 as usize) else { return true; };
    !ctor.ctor_inits_all
}
```

C'est **une décision** — peut-être faut-il un memset, peut-être non — qui devrait être stampée sur la HIR au moment où sema crée le `HirAllocation`. Sema sait déjà `ctor_inits_all` (c'est lui qui l'a calculé !) ; il doit donc directement stamper `HirAllocation::requires_zero_init: bool`.

### 3.3 [P1] `lower_body` dans `functions/emit_body.rs`

**Code actuel** (lignes 144-166) :
```rust
fn lower_body(cg: &mut ProgramCodegen, f: &HirFunction) -> Result<(), CodegenError> {
    let tail = f.body.result.as_ref();
    let tail_returns = tail.is_some()
        && !matches!(f.return_type, HirType::Unit)
        && !matches!(*effective_return_type(f), HirType::Unit);
    if !tail_returns { return stmt::lower_block(cg, &f.body); }
    // ... lower stmts, then route tail through ExitReason::TailExpr
}
```

C'est une **décision** — la trailing-expression doit-elle être traitée comme un return ? Sema peut la stamper sur `HirBlock` ou sur `HirFunction` directement (`HirFunction.tail_expr_returns: bool`), évitant à codegen de refaire le double `matches!` sur `Unit`.

### 3.4 [P1] Fichiers > 350 LOC à split

| Fichier | LOC | Action |
|---|---:|---|
| `hir_codegen/loops/range.rs` | 399 | Split en `range/header.rs`, `range/body.rs`, `range/update.rs`, `range/induction.rs` |
| `hir_codegen/ctx/emit_state.rs` | 405 | Split par sub-struct : `bindings.rs`, `scopes.rs`, `caches.rs`, `cache_keys.rs` (déjà partiellement fait via les sub-structs `BindingState`/`ScopeStacks`/`BlockCaches`, mais tous sur le même fichier) |
| `hir_codegen/ctx/program_codegen.rs` | 383 | Split en `program_codegen.rs` (le struct + ctor) et `program_compile.rs` (la méthode `compile`) |
| `hir_codegen/loops/auto_hint/strided.rs` | 374 | Déplacer en sema (résolution de §2.5) |
| `hir_codegen/ctx/cache_api.rs` | 353 | Split par cache : `cache_locals.rs`, `cache_heap_ptr.rs`, `cache_gep.rs`, `cache_arith.rs`, `cache_cast.rs` |
| `hir_codegen/alloc/heap.rs` | 347 | Split en `kinds.rs` (AllocKind + allocate_storage), `init.rs` (memset zero), `ctor.rs` (invoke_ctor + stamp_type_id), `stdlib_handle.rs` |
| `hir_codegen/loops/mod.rs` | 269 | Split en `mod.rs` (juste re-exports), `builder.rs` (HirLoopBuilder), `entry_points.rs` (while_stmt / do_while / for_loop) |
| `hir_codegen/expr/calls.rs` | 268 | Split en `dispatch.rs` (lower_call), `purity.rs` (call_is_pure — qui disparaîtra avec §2.3), `lower.rs` (lower_llvm_call) |
| `hir_codegen/error/msg/invariants.rs` | 377 | Split par thème : `invariants/expr.rs`, `invariants/stmt.rs`, `invariants/types.rs`, `invariants/runtime.rs` |
| `hir_builder/transforms/escape/arena.rs` | 682 (rapporté par audit existant) | Split en `arena/scope.rs`, `arena/promote.rs`, `arena/diagnostics.rs` |
| `hir_builder/type_def.rs` | 537 | Split en `type_def/class.rs`, `type_def/struct.rs`, `type_def/interface.rs`, `type_def/alias.rs` |

### 3.5 [P1] Compat re-exports laissent traîner la migration

**Localisation** : `axle_codegen/src/hir_codegen/mod.rs` lignes 47-65.

**Code** :
```rust
// ── Compat re-exports for the Phase J.1 reorg ────────────────────
pub(crate) use expr::{args, calls, casts, control, dispatcher as dispatch_expr, logic, ...};
pub(crate) use alloc::{free as free_stmt, heap as allocation, refcount, stack as alloca};
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
pub(crate) use stmt::dispatcher as dispatch_stmt;
```

Ces alias gardent `super::numeric::*` valide au lieu de `super::expr::numeric::*`. Justification donnée : "let existing 28 super::foo call sites keep working until they migrate organically".

**Problème** : "organically" = jamais. Faut migrer en une PR de search/replace mécanique :
- `grep -rn "super::dispatch_expr"` → `super::expr::dispatcher`
- `grep -rn "super::allocation"` → `super::alloc::heap`
- etc.

Puis virer le bloc de compat re-exports.

### 3.6 [P1] `LowerCtx::generic_instances` mauvais typage

**Code actuel** :
```rust
pub generic_instances: HashMap<(TypeId, Vec<&'static str>), TypeId>,
```

Le `&'static str` dans une key persistante d'un HashMap force soit du `Box::leak` (string-leak permanent), soit un set restreint hardcodé. Les deux sentent mauvais.

**Correction** : `Vec<MonoDim>` avec :
```rust
pub enum MonoDim { I32, I64, F64, String, /* HandleClass */ }
```

ce qui est de toute façon le set fini déjà encodé dans la doc (`crates/axle_stdlib/README.md`).

### 3.7 [P1] Double source de vérité : `HirParameter::noalias` + `HirParameter::abi_attrs`

`HirParameter` a un champ `noalias: bool` ET un champ `abi_attrs: ParamAbiAttrs` (qui contient `nonnull`, etc.). Question : `noalias` devrait être dans `abi_attrs` aussi, pas un champ séparé. Sinon, on a deux endroits qui stockent des hints LLVM ABI.

**Correction** : déplacer `noalias` dans `ParamAbiAttrs`. Un seul stamp.

---

<a name="4-p2"></a>
## 4. Problèmes secondaires (P2)

### 4.1 [P2] Trace shim `runtime_attrs.rs` dans `ctx/`

41 lignes qui ne font que :
```rust
pub(super) fn apply_runtime_purity_attrs(...) {
    super::super::optimization::runtime_attrs::apply(ctx, symbol, fn_val);
}
```

À supprimer ; le seul callsite (`program_codegen.rs`) appelle directement `optimization::runtime_attrs::apply`.

### 4.2 [P2] `random_access.rs` 230 lignes + `strided.rs` 374 lignes en codegen

Déjà couvert par §2.1 / §2.5. Mention ici pour le compteur global LOC.

### 4.3 [P2] L'or-pattern `HirForOfStmt | HirForInStmt` (stmt/dispatcher.rs)

Voir §5.1 (doublons).

### 4.4 [P2] `LoopShape` enum manque

`analysis::loop_shape` ne stampe que `has_outer_continue: bool`. Il devrait y avoir un `LoopShape` enum complet :

```rust
pub enum LoopShape {
    Affine { trip_count: Option<u32> },   // for(i of 0..N), N const ou non
    Strided { stride: i32 },              // i = i + k
    RandomAccess,                          // body lit arr[v], v non-induction
    Generic,                               // tout le reste
}
```

Et stampé sur `HirForOfStmt`, `HirForInStmt`, `HirWhileStmt`, `HirDoWhileStmt`, `HirForLoopStmt`.

→ ferait disparaître les 4 walkers d'auto-hint (qui deviennent un seul `match loop.shape`).

### 4.5 [P2] `passes/` n'a que 3 sous-fichiers, mais ils sont gros

| Fichier | LOC |
|---|---:|
| `preregister_ids.rs` | 284 |
| `lower_decls.rs` | 245 |
| `preregister_signatures.rs` | 130 |
| `mod.rs` | 246 |

`mod.rs` mélange les entry points (`preregister_ids`, `preregister_signatures`, `lower_declarations`) et des helpers privés (`reg_fn`, `reg_type`, `try_resolve_type`, etc.). À split.

### 4.6 [P2] `LowerCtx::with_scope` push/pop 3 scopes mais aucun comment ne lie l'ordre

```rust
pub fn with_scope<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
    self.fn_ctx.scope.push();
    self.fn_ctx.bounds_scope.push();
    self.fn_ctx.null_scope.push();
    let r = f(self);
    self.fn_ctx.null_scope.pop();      // ordre inverse — OK
    self.fn_ctx.bounds_scope.pop();
    self.fn_ctx.scope.pop();
    r
}
```

C'est correct (LIFO), mais sans test, si quelqu'un ajoute une 4e scope et oublie le pop, on a un leak silencieux. **Recommandation** : encapsuler dans une struct `ScopeGuard` avec `Drop` impl, ou au moins une assertion en debug.

### 4.7 [P2] Tests inline volumineux dans certains fichiers

Pas un drame (idiome Rust), mais des fichiers comme `mem/tests.rs` (16K), `assignment/tests.rs` (20K), `ops/tests.rs` (8K) cohabitent avec leur fichier de prod dans le même dossier (`mem/`, `assignment/`, `ops/`). Bien. Cependant `hir_codegen/expr/tests.rs` (file inlined in `hir_builder/expr/`) — pareil. **Garder en l'état**.

---

<a name="5-doublons"></a>
## 5. Doublons & symétries non factorisées

### 5.1 `HirForOfStmt` ↔ `HirForInStmt`

**Constat** : le dispatcher `stmt/dispatcher.rs` traite les deux avec un or-pattern identique :

```rust
HirStmtKind::ForOf(HirForOfStmt { pattern, iterable, body, vectorize_hint, has_outer_continue })
| HirStmtKind::ForIn(HirForInStmt { pattern, iterable, body, vectorize_hint, has_outer_continue }) => …
```

et l'analyse `loop_shape::run` les traite avec deux arms strictement copy-paste.

**Cause profonde** : ce sont **deux statements HIR distincts pour deux mots-clés (`for of` vs `for in`)** mais structurellement identiques. C'est une décision côté `axle_hir` qui pénalise les consumers.

**Note** : `axle_hir` étant hors périmètre, **ne pas modifier** mais factoriser le **traitement** dans un helper unique appelé depuis les deux arms.

**Helper proposé** (en sema **et** en codegen) :

```rust
// Vue commune des deux variantes
pub struct ForRangeView<'a> {
    pub pattern: &'a HirForPattern,
    pub iterable: &'a HirExpr,
    pub body: &'a HirBlock,
    pub vectorize_hint: Option<VectorizeHint>,
    pub has_outer_continue: bool,
}

impl HirStmtKind {
    pub fn as_for_range(&self) -> Option<ForRangeView<'_>> {
        match self {
            HirStmtKind::ForOf(s) => Some(ForRangeView { ... }),
            HirStmtKind::ForIn(s) => Some(ForRangeView { ... }),
            _ => None,
        }
    }
}
```

Une seule fois en `axle_hir` (out-of-scope mais signalé) ; sema et codegen consomment le helper.

### 5.2 La trifecta `effective_return_type` / `f.return_type` / `f.body.result`

Trois sources de vérité partielles co-existent dans le code de codegen :

- `HirFunction::return_type` (déclaré par l'utilisateur)
- `HirFunction::effective_return_type` (stampé par `analysis::main_signature::run` après promotion `void main` → `i32 main`)
- `HirFunction::body.result` (trailing expression que sema laisse comme implicite return ou non)

`functions/emit_body.rs::lower_body` combine les trois. C'est lié à §3.3 — il faudrait que **sema** stampe la décision finale (`tail_expr_is_return: bool`) en une seule fois.

### 5.3 `clear_local_load_cache` ≠ `rotate_caches_for_current_block`

Le codegen a deux mécanismes d'invalidation de cache :
- "appel non-pur → clear le cache local" (`clear_local_load_cache`)
- "passage à un nouveau BB → flush tous les caches per-block" (`rotate_for_new_block`)

Les deux sont nécessaires mais la granularité crée des doublons :
- 5 hashmaps clearés en lockstep dans `rotate_for_new_block`.
- 1 hashmap cleared dans `clear_local_load_cache`.

**Question** : un call non-pur doit-il aussi flusher `heap_ptr_cache`, `gep_value_cache`, `arith_cache` ? Aujourd'hui non. Justifié ?

> *Réponse fournie par l'audit existant `01_BUGS_HUNT.md`* : oui, un call non-pur peut écrire à travers un alias passé en `addr_of`, donc il peut invalider une charge `heap_ptr_cache` ou `gep_value_cache`. Le mécanisme actuel laisse des cache hits potentiellement faux. **Bug à investiguer hors périmètre strict**, mais signalé.

### 5.4 Symétrie `BindingState` / `ScopeStacks` / `BlockCaches` (sub-structs de `EmitState`)

Les trois sub-structs ont un `reset` :
```rust
impl BindingState { pub fn reset(&mut self) { *self = Self::default(); } }
impl ScopeStacks  { pub fn reset(&mut self) { self.loop_stack.clear(); ... } }
impl BlockCaches  { pub fn reset(&mut self) { *self = Self::default(); } }
```

Mais ils ne sont jamais appelés indépendamment ; seule la fonction `reset_per_function_state` du `ProgramCodegen` fait `self.state = EmitState::default()`. Donc les trois `reset` sont **dead code marqués `#[allow(dead_code)]`**.

**Correction** : soit les supprimer, soit migrer `reset_per_function_state` pour qu'il appelle les trois (et bénéficier du fait que `ScopeStacks::reset` ne réalloue pas, contrairement à `Default::default()`).

### 5.5 `current_class` vit en double

- `BindingState::current_class: Option<u32>` (= `TypeId.0`)
- `FunctionCtx::current_class: Option<TypeId>` (côté sema)

Aucun doublon entre crates (sema et codegen sont disjoints) mais **conceptuellement** la même info — l'un en `u32`, l'autre en `TypeId`. **Recommandation** : utiliser `TypeId` côté codegen aussi (type-safe au lieu de raw `u32`).

### 5.6 `HirAllocation` / `HirHeapAllocation` / `HirStackAllocation` / `HirArenaAllocation` / `HirSharedAllocation`

5 structs pour 4 variantes d'allocation, avec le **même payload** (`ty: TypeId`, `args: Vec<HirExpr>`, + parfois `arena: ArenaId`). Les 4 variantes du `HirExprKind` ne diffèrent que par le discriminant.

**Hors périmètre** (c'est dans `axle_hir`), mais signalé : pourrait être un `HirAllocation { tier: AllocTier, ty, args, arena: Option<ArenaId> }` avec :
```rust
pub enum AllocTier { Heap, Stack, Arena, Shared }
```

ce qui simplifierait les 4 arms dans le dispatcher de codegen et le `match alloc_kind` dans `alloc/heap.rs`.

---

<a name="6-archi"></a>
## 6. Architecture corrigée — schéma ASCII complet

### 6.1 Vue d'ensemble (avant / après)

#### AVANT (état actuel)

```
                      ┌────────────────────────────────────────┐
                      │           axle_ast::Program            │
                      └───────────────────┬────────────────────┘
                                          │
                                          ▼
         ┌────────────────────── axle_sema/hir_builder ───────────────────────┐
         │                                                                     │
         │   stage 0 : synthesis (prelude / stdlib injection)                  │
         │   stage 1 : passes/ (preregister_ids → signatures → lower_decls)    │
         │   stage 2 : transforms/ pre-check (const_fold, peephole,            │
         │             abs_idiom, array_idioms, escape::promote)               │
         │   stage 3 : checks/ (ownership, exception, flow, return_type,      │
         │             range_check, double_await, unsupported_features)        │
         │   stage 4 : transforms/ post-check (inline_trivial,                 │
         │             strength_reduce, dce, uninit_alloc, monotonic_break,    │
         │             slot_class)                                             │
         │   stage 5 : analysis/                                               │
         │             may_throw, tail_call, purity, termination,              │
         │             arena_usage, ctor_init, loop_shape (1 bool !),          │
         │             main_signature, param_abi_attrs, inline_decision        │
         │                                                                     │
         │   ◄ POINT DOULEUR : pas de vectorize_hint, pas de LoopShape         │
         │   complet, pas de call_effects, pas de tail_expr_return.            │
         └─────────────────────────────────┬───────────────────────────────────┘
                                           │
                                ┌──────────▼─────────────┐
                                │  HirProgram (enrichi)  │
                                │  ◄ INCOMPLET           │
                                └──────────┬─────────────┘
                                           │
                                           ▼
       ┌────────────────────── axle_codegen/hir_codegen ────────────────────────┐
       │                                                                         │
       │   Pass 0 : decl_types (toposort + LLVM struct declare)                  │
       │   Pass 1 : functions::declare (signatures + LLVM attrs)                 │
       │   Pass 2 : functions::emit_body                                         │
       │            │                                                            │
       │            ├─▶  stmt::dispatcher  ◄ contient 40 lignes de décision      │
       │            │     │                  d'auto-hint (P0 §2.4)               │
       │            │     ├─▶ loops::for_of_range                                │
       │            │     │      ├─▶ HirLoopBuilder                              │
       │            │     │      └─▶ effective_vectorize_hint ◄ décision (P0)    │
       │            │     ├─▶ loops::while_stmt                                  │
       │            │     │      └─▶ effective_vectorize_hint ◄ décision (P0)    │
       │            │     ├─▶ alloc::heap_alloc                                  │
       │            │     │      ├─▶ needs_zero_init ◄ décision (P1)             │
       │            │     │      └─▶ invoke_ctor                                 │
       │            │     └─▶ ...                                                │
       │            │                                                            │
       │            └─▶  expr::dispatcher                                        │
       │                  ├─▶ calls::lower_call                                  │
       │                  │     └─▶ call_is_pure ◄ décision (P0 §2.3)            │
       │                  ├─▶ ops::arith                                         │
       │                  │     └─▶ coerce_numeric ◄ décision (P0 §2.2)          │
       │                  ├─▶ mem::field, index, struct_init                     │
       │                  │     └─▶ nullness ◄ décision (P1 §3.1)                │
       │                  └─▶ ...                                                │
       │                                                                         │
       │   loops/auto_hint/ ◄  ~700 LOC de walkers HIR (P0 §2.5)                │
       │                                                                         │
       └─────────────────────────────────┬───────────────────────────────────────┘
                                         │
                                         ▼
                                ┌──────────────────┐
                                │  LLVM IR + .o    │
                                └──────────────────┘
```

#### APRÈS (cible)

```
                      ┌────────────────────────────────────────┐
                      │           axle_ast::Program            │
                      └───────────────────┬────────────────────┘
                                          │
                                          ▼
         ┌────────────────────── axle_sema/hir_builder ───────────────────────┐
         │                                                                     │
         │   stage 0 : synthesis/                                              │
         │   stage 1 : passes/                                                 │
         │   stage 2 : transforms/ pre-check                                   │
         │   stage 3 : checks/                                                 │
         │   stage 4 : transforms/ post-check                                  │
         │   stage 5 : analysis/                                               │
         │             ├── effects/                                            │
         │             │     ├── may_throw.rs                                  │
         │             │     ├── purity.rs                                     │
         │             │     ├── termination.rs                                │
         │             │     └── call_effects.rs       ◄ NOUVEAU §2.3          │
         │             ├── shape/                                              │
         │             │     ├── loop_shape.rs         ◄ ENRICHI §4.4          │
         │             │     ├── arena_usage.rs                                │
         │             │     ├── ctor_init.rs                                  │
         │             │     ├── main_signature.rs                             │
         │             │     └── tail_expr.rs          ◄ NOUVEAU §3.3          │
         │             ├── hints/                                              │
         │             │     ├── vectorize_hint.rs     ◄ NOUVEAU §2.1          │
         │             │     ├── inline_decision.rs                            │
         │             │     ├── tail_call.rs                                  │
         │             │     ├── nested_loop.rs        ◄ EX-codegen            │
         │             │     ├── strided_scatter.rs    ◄ EX-codegen            │
         │             │     ├── random_access.rs     ◄ EX-codegen            │
         │             │     └── small_unroll.rs      ◄ EX-codegen            │
         │             └── abi/                                                │
         │                   ├── param_abi_attrs.rs                            │
         │                   └── alloc_init.rs         ◄ NOUVEAU §3.2          │
         │                                                                     │
         │   sortie ▼                                                          │
         │   HIR enrichi avec **tout** ce dont codegen a besoin                │
         └─────────────────────────────────┬───────────────────────────────────┘
                                           │
                                ┌──────────▼─────────────┐
                                │  HirProgram (riche)    │
                                │  ◄ AUTO-SUFFISANT      │
                                └──────────┬─────────────┘
                                           │
                                           ▼
       ┌────────────────────── axle_codegen/hir_codegen ────────────────────────┐
       │                                                                         │
       │   Pass 0 : types/decl_types                                             │
       │   Pass 1 : functions/declare                                            │
       │   Pass 2 : functions/emit_body                                          │
       │            │                                                            │
       │            ├─▶ stmt/dispatcher  ◄ ROUTAGE PUR — 1-2 lignes par arm     │
       │            │    ├─▶ loops/for_of_range_stmt(cg, s)  ◄ s.vectorize_hint │
       │            │    │     │                                deja calculé    │
       │            │    │     ├── header.rs                                    │
       │            │    │     ├── body.rs                                      │
       │            │    │     └── update.rs                                    │
       │            │    ├─▶ loops/while_stmt(cg, w)                            │
       │            │    ├─▶ alloc/heap_alloc(cg, a) ◄ a.requires_zero_init lu  │
       │            │    └─▶ ...                                                │
       │            │                                                            │
       │            └─▶ expr/dispatcher  ◄ ROUTAGE PUR                          │
       │                 ├─▶ calls/lower_call                                   │
       │                 │     └── cache_invalidate_if_needed (lit              │
       │                 │           call_effects précomputé)                   │
       │                 ├─▶ ops/arith  (pas de coerce — opérandes deja typés   │
       │                 │     via Cast nodes insérés en sema)                  │
       │                 ├─▶ mem/field  (lit field.is_nonnull stampé sema)      │
       │                 └─▶ ...                                                │
       │                                                                         │
       │   ◄ DISPARAIT : loops/auto_hint/ (déplacé en sema)                    │
       │   ◄ DISPARAIT : expr/numeric.rs::coerce_numeric                       │
       │   ◄ DISPARAIT : optimization/param_attrs/nullness.rs                  │
       │   ◄ DISPARAIT : ctx/runtime_attrs.rs (shim)                           │
       │                                                                         │
       └─────────────────────────────────┬───────────────────────────────────────┘
                                         │
                                         ▼
                                ┌──────────────────┐
                                │  LLVM IR + .o    │
                                └──────────────────┘
```

### 6.2 Détail : flux interne `axle_sema/hir_builder/` cible

```
axle_sema/src/hir_builder/
├── mod.rs                         (orchestrator : build_with_ctx)
├── AnalyzeOptions                 (config publique)
│
├── ctx/                           (état partagé pendant la lowering)
│   ├── mod.rs
│   ├── lower_ctx.rs               (struct LowerCtx — < 200 LOC)
│   ├── function_ctx.rs            (struct FunctionCtx — état par fn)
│   ├── snapshot.rs                (FunctionSnapshot / LowerFnCtx RAII)
│   ├── callable.rs                (resolution cascade)
│   └── scope_guard.rs             ◄ NOUVEAU — RAII pour with_scope (§4.6)
│
├── synthesis/                     (prelude + imports)
│   ├── mod.rs
│   ├── prelude.rs
│   └── imports.rs
│
├── passes/                        (pré-passes ordonnées)
│   ├── mod.rs                     (juste entry points — split de l'actuel)
│   ├── helpers.rs                 ◄ NOUVEAU — reg_fn, reg_type, etc.
│   ├── preregister_ids.rs
│   ├── preregister_signatures.rs
│   └── lower_decls.rs
│
├── expr/                          (déjà bien organisé)
│   ├── mod.rs                     (dispatcher convert_expression)
│   ├── leaves/                    (literals, idents, this, scoped_path)
│   ├── binary/                    (arith, cmp, logic, bit, range)
│   ├── coerce/                    (cast, string_concat, type_ops, unary)
│   ├── ctrl/                      (block, ternary, lambda, match)
│   ├── access_grp/                (field, lvalue, pointer_ops)
│   ├── mem/                       (allocation, collections)
│   └── dispatch/                  (calls, concurrency)
│
├── stmt/                          (déjà bien organisé)
│   ├── mod.rs
│   ├── block.rs, if_stmt.rs, loops.rs, switch.rs, var_decl.rs
│   ├── return_stmt.rs, misc.rs, exceptions.rs
│
├── function/
│   ├── mod.rs, builder.rs, lower_param.rs
│
├── types/                         (résolution + cache HirType)
│   └── mod.rs (+ tests.rs)
│
├── tables.rs                      (NamingCache, IdTable, …)
├── scope.rs                       (ScopeEnv)
├── declaration_visitor.rs
├── type_def.rs                    ◄ A SPLIT — voir §3.4
├── null_propagate.rs, null_scope.rs
├── int_eval/
├── bounds/
├── stdlib_class/
│
├── transforms/                    (pre-check + post-check passes)
│   ├── mod.rs
│   ├── pipeline.rs                (TransformsToggle + PipelineConfig)
│   ├── const_fold.rs
│   ├── peephole.rs
│   ├── abs_idiom.rs
│   ├── array_idioms.rs
│   ├── escape/                    ◄ A SPLIT (arena.rs 682 LOC)
│   ├── inline_trivial.rs
│   ├── strength_reduce.rs
│   ├── dce.rs
│   ├── uninit_alloc.rs
│   ├── monotonic_break.rs
│   └── slot_class.rs
│
├── checks/                        (blocking diagnostics)
│   ├── mod.rs
│   ├── ownership/                 (consume + mutate + flow)
│   ├── exception_check.rs
│   ├── flow/                      (bare_return, break_continue, bool_cond, reachable_return)
│   ├── return_type.rs
│   ├── range_check.rs
│   ├── double_await.rs
│   └── unsupported_features.rs
│
└── analysis/                      ◄ REORGANISATION COMPLETE
    ├── mod.rs                     (re-exports orchestration)
    ├── effects/
    │   ├── mod.rs
    │   ├── may_throw.rs           (mouvement de analysis/may_throw.rs)
    │   ├── purity.rs              (mouvement de analysis/purity.rs)
    │   ├── termination.rs         (mouvement de analysis/termination.rs)
    │   └── call_effects.rs        ◄ NOUVEAU — stampe HirCallEffects
    ├── shape/
    │   ├── mod.rs
    │   ├── loop_shape.rs          (enrichi : produit LoopShape complet)
    │   ├── arena_usage.rs
    │   ├── ctor_init.rs
    │   ├── main_signature.rs
    │   └── tail_expr.rs           ◄ NOUVEAU — stampe tail_expr_returns
    ├── hints/
    │   ├── mod.rs
    │   ├── vectorize_hint.rs      ◄ NOUVEAU — combine source + auto-detect
    │   ├── inline_decision.rs
    │   ├── tail_call.rs
    │   ├── nested_loop.rs         (ex-codegen/auto_hint/nested.rs)
    │   ├── strided_scatter.rs     (ex-codegen/auto_hint/strided.rs)
    │   ├── random_access.rs       (ex-codegen/auto_hint/random_access.rs)
    │   └── small_unroll.rs        (ex-codegen/auto_hint/small_unroll.rs)
    └── abi/
        ├── mod.rs
        ├── param_abi_attrs.rs     (enrichi : intègre noalias §3.7)
        └── alloc_init.rs          ◄ NOUVEAU — stampe HirAllocation.requires_zero_init
```

### 6.3 Détail : flux interne `axle_codegen/hir_codegen/` cible

```
axle_codegen/src/hir_codegen/
├── mod.rs                                 (compile_hir_to_module + Pass orchestration)
│                                            ◄ vire les compat re-exports §3.5
│
├── ctx/                                   (carriers d'état codegen)
│   ├── mod.rs
│   ├── program/
│   │   ├── mod.rs                         (struct ProgramCodegen)
│   │   ├── new.rs                         (ctor)
│   │   ├── compile.rs                     (méthode compile() — Pass orchestration)
│   │   └── api.rs                         (méthodes-helpers (abi(), lower_expr, …))
│   ├── module/                            ◄ NOUVEAU sub-dir
│   │   ├── mod.rs                         (struct ModuleCg)
│   │   └── declare_runtime_fn.rs
│   ├── emit_state/                        ◄ split de l'actuel emit_state.rs (405 LOC)
│   │   ├── mod.rs                         (struct EmitState — re-exports)
│   │   ├── bindings.rs                    (BindingState + LoopContext + Cleanup)
│   │   ├── scopes.rs                      (ScopeStacks + TryScope)
│   │   ├── caches.rs                      (BlockCaches)
│   │   └── cache_keys.rs                  (ArithCacheKey, GepCacheKey, CastCacheKey)
│   ├── emit_fn_ctx.rs                     (RAII guard, inchangé)
│   ├── llvm_helpers.rs
│   ├── resolve.rs                         (resolve_function, resolve_method_with_id)
│   ├── cleanup/                           (déjà sub-dir)
│   ├── cleanup_chain.rs                   ◄ migrer dans cleanup/ pour cohérence
│   ├── block_caches.rs                    (BlockCacheRegistry)
│   ├── cache_api/                         ◄ split de cache_api.rs (353 LOC)
│   │   ├── mod.rs
│   │   ├── locals.rs                      (cached_local_load + variants)
│   │   ├── heap_ptr.rs                    (record_heap_ptr / cached_heap_ptr)
│   │   ├── gep.rs                         (cached_gep)
│   │   ├── arith.rs                       (cached_arith)
│   │   └── cast.rs                        (cached_sext / zext / trunc)
│   └── attr/                              (déjà sub-dir, OK)
│
├── decl_types/                            (Pass 0 — actuellement decl_types.rs)
│   ├── mod.rs
│   ├── toposort.rs
│   └── struct_layout.rs
│
├── functions/                             (Pass 1 + Pass 2)
│   ├── mod.rs                             (re-exports)
│   ├── declare.rs
│   ├── emit_body.rs                       (utilise tail_expr_returns stamp §3.3)
│   ├── bind_params.rs
│   ├── return_policy.rs
│   ├── main_prologue.rs
│   └── arena_reset.rs
│
├── stmt/                                  (dispatcher — ROUTAGE PUR)
│   ├── mod.rs
│   ├── dispatcher.rs                      ◄ simplifié — pas de décision §2.4
│   ├── if_stmt.rs, switch_stmt.rs, var_decl.rs
│   ├── return_stmt.rs, break_continue.rs
│   └── tests.rs
│
├── expr/                                  (dispatcher — ROUTAGE PUR)
│   ├── mod.rs
│   ├── dispatcher.rs
│   ├── leaves/
│   ├── args.rs
│   ├── calls/                             ◄ split de calls.rs (268 LOC)
│   │   ├── mod.rs
│   │   ├── dispatch.rs                    (lower_call)
│   │   ├── lower.rs                       (lower_llvm_call)
│   │   └── cache_invalidate.rs            (utilise call_effects stamp §2.3)
│   ├── casts.rs                           ◄ étendu pour gérer numeric coerce §2.2
│   ├── control.rs, logic.rs, match_expr.rs
│   ├── strings.rs, range_value.rs, rtti.rs
│   ├── super_call.rs, dispatcher.rs
│   └── stubs.rs
│   ── (DISPARAIT : numeric.rs §2.2)
│
├── ops/                                   (arith / cmp / bit / unary lowering)
│   ├── mod.rs                             ◄ plus simple sans coerce_numeric
│   └── tests.rs
│
├── aggregates/
│   ├── mod.rs, scoped_path.rs, this_expr.rs, tuple.rs
│   └── array/
│
├── alloc/                                 (Heap/Stack/Arena/Shared lowering)
│   ├── mod.rs                             (re-exports)
│   ├── kinds.rs                           ◄ AllocKind + allocate_storage (§3.4)
│   ├── init.rs                            ◄ memset zero (lit alloc.requires_zero_init)
│   ├── ctor.rs                            ◄ invoke_ctor + stamp_type_id
│   ├── stdlib_handle.rs                   ◄ stdlib handle short-circuit
│   ├── arena_inline.rs                    (inchangé)
│   ├── refcount.rs                        (inchangé)
│   ├── stack.rs                           (alloca helpers)
│   └── free.rs
│
├── mem/                                   (field / index / struct_init / malloc_array)
│   ├── mod.rs
│   ├── field.rs                           (lit field.is_nonnull stamp)
│   ├── index.rs
│   ├── struct_init.rs
│   ├── malloc_array.rs
│   └── tests.rs
│
├── loops/                                 (HirLoopBuilder + range)
│   ├── mod.rs                             ◄ re-exports seulement (§3.4)
│   ├── builder.rs                         ◄ HirLoopBuilder (split de mod.rs)
│   ├── entry_points.rs                    ◄ while_stmt / do_while / for_loop
│   ├── range/                             ◄ split de range.rs (399 LOC)
│   │   ├── mod.rs
│   │   ├── header.rs                      (preheader + cond)
│   │   ├── body.rs                        (lower body + outer-continue branch)
│   │   ├── update.rs                      (emit_range_update)
│   │   └── induction.rs                   (build_induction_inc + dead-bb path)
│   ├── idiom.rs                           (array_fill / array_copy)
│   ├── metadata.rs                        (attach_loop_metadata — lit vectorize_hint stamp)
│   └── ── (DISPARAIT : auto_hint/* §2.1)
│
├── exceptions/                            (déjà sub-dir, OK)
├── concurrency/                           (déjà sub-dir, OK)
├── builtins/                              (déjà sub-dir, OK)
├── assignment/                            (déjà sub-dir, OK)
├── runtime/                               (déjà sub-dir, OK)
├── optimization/
│   ├── mod.rs
│   ├── fn_attrs.rs, inline_hint.rs
│   ├── runtime_attrs.rs
│   ├── param_attrs/
│   │   ├── mod.rs
│   │   ├── attrs.rs                       (apply nonalias / dereferenceable / readonly)
│   │   └── ── (DISPARAIT : nullness.rs §3.1)
│   ├── tbaa.rs, range_md.rs, invariant_md.rs, nonnull_md.rs
│   ├── fast_math.rs, branch_weights.rs, align_md.rs, lifetime.rs
│   └── fn_attrs.rs
│
├── error/                                 (déjà bien organisé)
│   └── msg/                               ◄ A SPLIT invariants.rs (§3.4)
│       ├── invariants/                    ◄ NOUVEAU sub-dir
│       │   ├── mod.rs
│       │   ├── expr.rs
│       │   ├── stmt.rs
│       │   ├── types.rs
│       │   └── runtime.rs
│       └── ...
│
└── labels.rs                              (au niveau du crate, hors hir_codegen)
```

### 6.4 Contrat sema → codegen (champs HirFunction + HirProgram cible)

```
HirFunction {
    // ── Déjà présent ──
    kind, id, name, params, return_type, body, throws,
    is_async, is_native, locals, span, fp_mode,
    may_throw,                  // ← analysis::effects::may_throw
    uses_arena,                 // ← analysis::shape::arena_usage
    ctor_inits_all,             // ← analysis::shape::ctor_init
    effective_return_type,      // ← analysis::shape::main_signature
    inline_hint,                // ← analysis::hints::inline_decision

    // ── A AJOUTER (P0/P1) ──
    tail_expr_returns: bool,    // ← analysis::shape::tail_expr  (§3.3)
}

HirParameter {
    // ── Déjà présent ──
    id, name, ty, ownership, span, noalias, slot_class,
    abi_attrs: ParamAbiAttrs,   // ← analysis::abi::param_abi_attrs

    // ── A INTÉGRER (P1) ──
    // (le champ `noalias` doit migrer dans `abi_attrs.noalias`, §3.7)
}

HirForOfStmt + HirForInStmt + HirWhileStmt + HirDoWhileStmt {
    // ── Déjà présent ──
    pattern, iterable, body, has_outer_continue,
    vectorize_hint: Option<VectorizeHint>,    // ← source-level uniquement aujourd'hui

    // ── A AUGMENTER (P0) ──
    // `vectorize_hint` doit devenir le hint **effectif** (post-auto-detect),
    // pas seulement le hint source. analysis::hints::vectorize_hint le stampe (§2.1).

    // ── A AJOUTER (P2) ──
    shape: LoopShape,           // ← analysis::shape::loop_shape enrichi (§4.4)
                                //   Affine|Strided|RandomAccess|Generic
}

HirCallExpr {
    // ── Déjà présent ──
    target, args,

    // ── A AJOUTER (P0) ──
    effects: HirCallEffects {
        may_alias_caller_locals: bool,   // ← analysis::effects::call_effects (§2.3)
    }
}

HirAllocation (HeapAlloc / StackAlloc / ArenaAlloc / SharedAlloc) {
    // ── Déjà présent ──
    ty, args, arena (pour ArenaAlloc),

    // ── A AJOUTER (P1) ──
    requires_zero_init: bool,   // ← analysis::abi::alloc_init (§3.2)
}

HirProgram {
    // ── Déjà présent ──
    functions, types, globals, lambdas, strings,
    tail_call_sites: HashSet<HirNodeId>,
    stdlib_handle_classes: HashSet<TypeId>,
    next_node_id, ... ,

    // ── A AJOUTER (P0/P2) ──
    // (optionnel) call_effects: HashMap<HirNodeId, HirCallEffects>  ◄ alt à HirCallExpr.effects
}
```

> **Note** : les `axle_hir` types ne sont **pas dans le périmètre** stricto sensu. Mais les champs ci-dessus sont l'**interface** sema → codegen. Ils doivent être ajoutés à `axle_hir` (PR séparée), puis remplis en sema, puis consommés en codegen.

---

<a name="7-plan"></a>
## 7. Plan algorithmique — arbre d'appel complet

### 7.1 Vue racine — la fonction `axle_sema::analyze_with_opts`

```
analyze_with_opts(ast, opts) [crate::lib.rs]
└── hir_builder::build_hir_with_opts(ast, opts) [hir_builder/mod.rs]
    └── build_with_ctx(ast, ctx) [hir_builder/mod.rs]
        │
        ├── [stage 0]  synthesis::synthesize_imports(&mut ctx, ast)
        │              └── stdlib_class::* (déjà OK)
        │
        ├── [stage 1]  passes::preregister_ids(&mut ctx, ast)
        │              └── declaration_visitor::walk_declarations(&mut RegisterVisitor)
        │
        │              passes::preregister_signatures(&mut ctx, ast)
        │              └── declaration_visitor::walk_declarations(&mut SignatureVisitor)
        │
        │              passes::lower_declarations(&mut ctx, ast)
        │              └── declaration_visitor::walk_declarations(&mut LowerDeclarationsVisitor)
        │                  ├── lower function bodies → expr::convert_expression / stmt::convert_statement
        │                  ├── lower type defs (class / struct / interface / enum / alias)
        │                  └── ctx.naming.ids.freeze()
        │
        ├── [stage 2]  transforms::pipeline::run_pre_check(&mut program, &cfg)
        │              ├── const_fold::fold_program(p)         (if cfg.const_fold)
        │              ├── peephole::run(p)                   (if cfg.peephole)
        │              ├── abs_idiom::run(p)                  (if cfg.peephole)
        │              ├── array_idioms::run(p)               (if cfg.peephole)
        │              └── escape::promote_stack_allocations(p) (if cfg.escape_promote)
        │
        ├── [stage 3]  checks::ownership::check(&p, &mut errors)
        │              checks::exception_check::check(&p, &mut errors)
        │              checks::flow::check(&p, &mut errors)
        │              checks::return_type::check(&p, &mut errors)
        │              checks::range_check::check(&p, &mut errors)
        │              checks::double_await::check(&p, &mut errors)
        │              checks::unsupported_features::check(&p, &mut errors)
        │
        ├── [stage 4]  transforms::pipeline::run_post_check(&mut program, &cfg)
        │              ├── inline_trivial::run(p)             (if cfg.inline_trivial)
        │              ├── strength_reduce::run(p)            (if cfg.strength_reduce)
        │              ├── dce::run(p)                        (if cfg.dce)
        │              ├── uninit_alloc::run(p)               (if cfg.uninit_alloc)
        │              ├── monotonic_break::run(p)            (if cfg.monotonic_break)
        │              └── slot_class::run(p)                 (if cfg.slot_class)
        │
        ├── [stage 5]  analysis::pipeline::run(&mut program)  ◄ NOUVEAU dispatcher unique
        │              │
        │              ├── effects/
        │              │   ├── may_throw::compute(p)
        │              │   ├── purity::run(p)
        │              │   ├── termination::compute(p)
        │              │   └── call_effects::run(p)           ◄ NOUVEAU (§2.3)
        │              │       └── pour chaque HirCallExpr, calcule may_alias_caller_locals
        │              │
        │              ├── shape/
        │              │   ├── arena_usage::compute(p)
        │              │   ├── ctor_init::run(p)
        │              │   ├── main_signature::run(p)
        │              │   ├── loop_shape::run(p)             ◄ enrichi (§4.4)
        │              │   │   └── pour chaque loop, calcule LoopShape complet
        │              │   └── tail_expr::run(p)              ◄ NOUVEAU (§3.3)
        │              │       └── pour chaque HirFunction, calcule tail_expr_returns
        │              │
        │              ├── hints/
        │              │   ├── tail_call::compute(p)
        │              │   ├── inline_decision::run(p)
        │              │   └── vectorize_hint::run(p)         ◄ NOUVEAU (§2.1)
        │              │       └── pour chaque loop, calcule effective_vectorize_hint
        │              │           via les détecteurs déplacés :
        │              │           ├── strided_scatter::is_strided_scatter(body)
        │              │           ├── nested_loop::contains_heavy_inner_loop(body)
        │              │           ├── random_access::has_non_affine_indexed_read(body, ind)
        │              │           └── small_unroll::small_const_zero_to_n(iter)
        │              │
        │              └── abi/
        │                  ├── param_abi_attrs::run(p)        ◄ intègre noalias (§3.7)
        │                  └── alloc_init::run(p)             ◄ NOUVEAU (§3.2)
        │                      └── pour chaque HirAllocation, calcule requires_zero_init
        │
        ├── [stage 6]  #[cfg(debug_assertions)] {
        │                  p.assert_well_formed();
        │                  p.validate_references();
        │              }
        │
        └── sort_errors(&mut errors) → Ok(program) | Err(errors)
```

### 7.2 Vue racine — `axle_codegen::Compiler::compile_hir_to_*`

```
Compiler::compile_hir_to_binary(hir, out) [lib.rs]
└── compile_hir_to_module_with_meta(hir, ctx, name, meta) [hir_codegen/mod.rs]
    └── ProgramCodegen::new(ctx, name, meta, hir)
        └── self.compile(hir) [ctx/program_codegen.rs::compile]
            │
            ├── [Pass 0] decl_types::declare_all(self, hir)
            │            ├── toposort.rs : DFS sur le graphe de dépendance struct→struct
            │            └── struct_layout.rs : LLVM struct declare avec __type_id trailing
            │
            ├── [Pass 1] for f in hir.functions:
            │              functions::declare(self, f)
            │              ├── declare.rs : signature LLVM
            │              ├── return_policy::effective_return_type(f)  ◄ lit f.effective_return_type
            │              ├── optimization::fn_attrs::apply(f)
            │              │   └── lit f.may_throw / f.purity / f.termination / f.inline_hint
            │              └── optimization::param_attrs::apply(f.params)
            │                  └── lit p.abi_attrs (nonnull / noalias / dereferenceable)
            │
            ├── self.indices = TypeIndices::compute(hir)
            ├── self.mcg.freeze()
            │
            └── [Pass 2] for f in hir.functions:
                          if !f.is_native:
                            functions::emit_body(self, i, f)
                            │
                            ├── append entry BB
                            ├── EmitFnCtx::new (reset state)
                            ├── stamp state.bindings.{current_this, current_class, current_fp_mode,
                            │                        current_fn_uses_arena, local_slot_classes}
                            ├── bind_params::bind_parameters(emit, llvm_fn, f)
                            │
                            ├── if f.name == "main": main_prologue::emit_class_registry(emit)
                            │
                            ├── push fresh defer frame
                            │
                            ├── lower_body(emit, f)
                            │   ├── if f.tail_expr_returns:  ◄ lit le stamp (§3.3)
                            │   │     for s in f.body.stmts: stmt::lower(emit, s)
                            │   │     emit_function_exit(ExitReason::TailExpr { value: lower_expr(tail) })
                            │   └── else:
                            │         stmt::lower_block(emit, &f.body)
                            │
                            ├── if !terminated:
                            │     emit_default_return(emit, f, &effective_return)
                            │
                            ├── pop defer frame
                            └── assert_per_function_state_clean (debug)
```

### 7.3 Arbre d'appel détaillé — passes critiques nouveaux / refactorés

#### A. `analysis::effects::call_effects::run` (NOUVEAU — §2.3)

```
call_effects::run(program: &mut HirProgram)
├── for each f in program.functions:
│   └── visit_block(f.body, &mut effects_map)
│       └── pour chaque HirExprKind::Call(c) trouvé:
│           ├── effects = compute_effects_for(target, args, program)
│           │   ├── if target == Function(id):
│           │   │     ├── if program.may_throw_for(id): mark may_alias_caller_locals = true
│           │   │     └── else: mark = !args.iter().all(|a| a.ty.is_by_value_scalar())
│           │   ├── if target == Builtin(_): mark = false
│           │   └── else: mark = true
│           └── effects_map.insert(expr.id, effects)
└── program.call_effects = effects_map
```

> **Réutilise** exactement la logique de `expr/calls.rs::call_is_pure` (la déplacer telle quelle).

#### B. `analysis::hints::vectorize_hint::run` (NOUVEAU — §2.1)

```
vectorize_hint::run(program: &mut HirProgram)
├── for each f in program.functions:
│   └── visit_block_mut(&mut f.body, |loop_kind| {
│       compute_effective_hint(loop_kind)
│       └── classify_by_loop_type(loop_kind)
│           ├── While / DoWhile:
│           │   if source_hint.is_some(): return source_hint
│           │   if strided_scatter::is_strided_scatter(body): return VectorizeHint::Disable
│           │   return None
│           ├── ForOf / ForIn over Range:
│           │   if source_hint.is_some(): return source_hint
│           │   if small_unroll::small_const_zero_to_n(iter).is_some()
│           │      && nested_loop::contains_heavy_inner_loop(body):
│           │     return VectorizeHint::UnrollDisable
│           │   if let Identifier(ind) = pattern:
│           │     if random_access::has_non_affine_indexed_read(body, ind):
│           │       return VectorizeHint::Unroll(8)
│           │   return None
│           └── ForLoop / generic: return source_hint
│   })
└── visit_block_mut écrit dans loop.vectorize_hint
```

#### C. `analysis::shape::loop_shape::run` (enrichi — §4.4)

```
loop_shape::run(program: &mut HirProgram)
├── for each f in program.functions:
│   └── visit_block_mut(&mut f.body, |stmt| match stmt {
│       ForOf(s) => {
│           s.has_outer_continue = body_contains_outer_continue(&s.body);
│           s.shape = classify_loop_shape(&s);
│             ◄── classify_loop_shape produit Affine|Strided|RandomAccess|Generic
│       },
│       ForIn(s) => same,
│       While(s) => { s.shape = ...; },
│       DoWhile(s) => { s.shape = ...; },
│       ForLoop(s) => { s.shape = ...; },
│       _ => {}
│   })
```

#### D. `analysis::shape::tail_expr::run` (NOUVEAU — §3.3)

```
tail_expr::run(program: &mut HirProgram)
└── for each f in program.functions:
    f.tail_expr_returns =
        f.body.result.is_some()
        && !matches!(f.return_type, HirType::Unit)
        && !matches!(f.effective_return_type, HirType::Unit);
```

(Trivial — c'est exactement le calcul que faisait `lower_body`.)

#### E. `analysis::abi::alloc_init::run` (NOUVEAU — §3.2)

```
alloc_init::run(program: &mut HirProgram)
├── for each f in program.functions:
│   └── visit_block_mut(&mut f.body, |expr| match expr.kind {
│       HirExprKind::HeapAlloc(a) | StackAlloc(a) | ArenaAlloc(a) | SharedAlloc(a) => {
│           a.requires_zero_init = compute_requires_zero_init(a.ty, program);
│           ◄── lit program.constructors_index.get(&a.ty) puis program.functions[ctor].ctor_inits_all
│       },
│       _ => {}
│   })
```

#### F. `expr/dispatcher::lower` après refactor

```
expr::dispatcher::lower(cg, expr) [hir_codegen/expr/dispatcher.rs]
├── (PRE) cache_invalidate::clear_if_needed(cg, expr)
│         └── lit cg.hir.call_effects_for(expr.id).may_alias_caller_locals
│
├── match expr.kind:
│   ├── leaves::* (literals / locals / params / global / null / this / scoped_path)
│   ├── ops::arith / cmp / bit / unary / logic        ◄ opérandes déjà bien typés (Cast inséré sema)
│   ├── calls/dispatch::lower_call(cg, target, args, ty, expr.id)
│   │   └── plus de call_is_pure — lit cg.hir.call_effects_for(expr.id)
│   ├── alloc/heap_alloc, stack_alloc, arena_alloc, shared_alloc
│   │   └── plus de needs_zero_init — lit a.requires_zero_init
│   ├── mem::field    (lit field.is_nonnull stampé)
│   ├── mem::index, struct_init, malloc_array
│   ├── refcount::refcount_inc / refcount_dec
│   ├── aggregates::tuple_init / array_init / array_repeat
│   ├── casts::lower (étendu pour gérer les cast numériques)
│   ├── control::ternary / if_expr / block_expr / null_coalesce
│   ├── concurrency::spawn_expr / await_expr / async_block (stub)
│   ├── strings::string_concat
│   ├── rtti::type_check
│   ├── match_expr::match_expr
│   └── Error / Lambda / RangeBinary (stubs / errors)
```

#### G. `stmt/dispatcher::lower` après refactor

```
stmt::dispatcher::lower(cg, stmt) [hir_codegen/stmt/dispatcher.rs]
└── match stmt.kind:
    ├── Return(opt) => return_stmt::lower_return(cg, opt.as_ref())
    ├── Expression(e) => { expr::lower(cg, e)?; Ok(()) }
    ├── VariableDecl(v) => var_decl::lower_variable_decl(cg, v.local.0, &v.name, &v.ty, v.init.as_ref())
    ├── If(i) => if_stmt::lower_if(cg, ...)
    ├── While(w) => loops::while_stmt(cg, w)
    ├── DoWhile(dw) => loops::do_while(cg, dw)
    ├── Break => break_continue::lower_break(cg)
    ├── Continue => break_continue::lower_continue(cg)
    ├── Block(b) => lower_block(cg, b)
    ├── ForLoop(fl) => loops::for_loop(cg, fl)
    ├── ForOf(s) | ForIn(s) => loops::for_of_range_stmt(cg, ForRangeView::from(s))
    │                                                     ◄ s.vectorize_hint deja final (sema)
    │                                                     ◄ s.shape deja stampé
    │                                                     ◄ 1 ligne pour les 2 variants
    ├── Switch(s) => switch_stmt::lower_switch(cg, &s.value, &s.cases, s.default.as_ref())
    ├── Throw(e) => exceptions::throw_stmt(cg, e)
    ├── Free(e) => alloc::free::free_stmt(cg, e)
    ├── TryCatch(t) => exceptions::try_catch_stmt(cg, &t.try_block, &t.catches)
    ├── TryResources(_) => Err(internal_err(TRY_RESOURCES_LEAKED_PAST_SEMA))
    ├── Synchronized(s) => runtime::synchronized::synchronized_stmt(cg, s.lock.as_ref(), &s.body)
    ├── Defer(inner) => state.scopes.defer_stack.last_mut().push((**inner).clone())
    ├── SuperCall(sc) => expr::super_call::super_call(cg, sc)
    ├── ArrayFill(af) => loops::array_fill(cg, af)
    ├── ArrayCopy(ac) => loops::array_copy(cg, ac)
    ├── Unset(_) => Err(internal_err(UNSET_LEAKED_PAST_SEMA))
    ├── NestedItem(Function(_)) => Ok(()) (lifted)
    ├── NestedItem(Type(_)) => Err(internal_err(NESTED_TYPE_LEAKED_PAST_SEMA))
    └── Error => Err(internal_err(HIR_STMT_ERROR_REACHED_CODEGEN))
```

**Constate** : aucune décision dans le dispatcher. Une-deux lignes par arm. Routage pur.

#### H. `loops::for_of_range_stmt` (entry point unifié — §5.1)

```
loops::for_of_range_stmt(cg, view: ForRangeView)
├── match view.iterable.ty:
│   ├── HirType::Range(elem_ty) => for_of_range::emit(cg, view, elem_ty)
│   │   ├── unpack_range_pattern(view.pattern, view.iterable)?
│   │   ├── lower_expr(range.lo) → lo_val (coerced via Cast nodes sema)
│   │   ├── lower_expr(range.hi) → hi_val
│   │   ├── range/header::emit_preheader_and_cond(cg, lo_val, hi_val, ...)
│   │   ├── range/body::emit_body(cg, view.body, view.has_outer_continue)
│   │   ├── range/update::emit_update_or_inline(cg, ...)
│   │   │     ├── if view.has_outer_continue: emit_range_update (dedicated bb)
│   │   │     └── else: emit_range_increment_in_body_tail (inline)
│   │   └── range/induction::build_induction_inc (avec attach_loop_metadata via view.vectorize_hint)
│   └── _ => Err(unsupported(UNSUPPORTED_FOR_OVER_NON_RANGE))
```

#### I. `alloc::heap_alloc` après refactor

```
alloc::heap_alloc(cg, ty, args, alloc_attrs: &HirAllocAttrs)
├── if cg.is_stdlib_handle(ty): return stdlib_handle::new(cg, ty, args)
├── build_alloc(cg, AllocKind::Heap, ty, args, alloc_attrs)
│   ├── kinds::resolve_struct_type(cg, ty)?
│   ├── kinds::allocate_storage(cg, AllocKind::Heap, st)?
│   │   └── builder.build_malloc(st, LL_HEAP_ALLOC)
│   ├── if alloc_attrs.requires_zero_init:    ◄ lit le stamp, plus de needs_zero_init
│   │     init::emit_memset_zero(cg, ptr, st)?
│   ├── ctor::invoke_ctor(cg, ty, ptr, args)?
│   └── if is_class(cg, ty):
│         ctor::stamp_type_id(cg, ty, ptr, st)?
└── Ok(ptr.into())
```

### 7.4 Garanties de complétude (zéro cas non-traité)

Tous les couples (variante HIR → action codegen) couverts par les dispatchers :

| Variante `HirExprKind` (28) | Lowerer / Stub |
|---|---|
| IntLiteral, FloatLiteral, BoolLiteral, CharLiteral, StringLiteral, NullLiteral | leaves::literals |
| Local, Param, Global | leaves::locals (+ Global → unsupported) |
| ArithBinary, CmpBinary, BitBinary, Unary, LogicBinary | ops::* |
| Call | calls/dispatch |
| Assign, Compound, IncDec, AddrOf, Deref | assignment::* |
| Ternary, If, Block | expr::control::* |
| Cast | casts::lower |
| TupleInit, TupleAccess, ArrayInit, ArrayRepeat, This, ScopedPath | aggregates::* |
| Field, SafeField, Index, StructInit | mem::* |
| HeapAlloc, StackAlloc, ArenaAlloc, SharedAlloc, MallocArray | alloc::* (+ mem::malloc_array) |
| RefcountInc, RefcountDec | alloc::refcount::* |
| RangeBinary | range_value::range_binary (en dehors de for-of) |
| StringConcat | strings::string_concat |
| Spawn, AsyncBlock, Await | concurrency::* |
| TypeCheck | rtti::type_check |
| Match | match_expr::match_expr |
| Lambda | stubs::lambda → Unsupported |
| NullCoalesce | control::null_coalesce |
| Error | Err(internal_err(HIR_ERROR_REACHED_CODEGEN)) |

| Variante `HirStmtKind` (~22) | Lowerer |
|---|---|
| Return, Expression, VariableDecl | basic stmts |
| If, While, DoWhile, ForLoop, ForOf, ForIn, Switch | control |
| Break, Continue, Block, Defer | scope |
| Throw, TryCatch, Synchronized | exceptions |
| TryResources, Unset, NestedItem(Type) | Err(internal_err) — sema doit avoir rejeté |
| NestedItem(Function) | Ok (lifted by sema) |
| Free | alloc::free |
| SuperCall | expr::super_call |
| ArrayFill, ArrayCopy | loops::idiom |
| Error | Err(internal_err) |

| Variante `HirCallTarget` (5) | Branch dans `calls/dispatch` |
|---|---|
| Function(id) | resolve_function + lower_llvm_call |
| Method { class, method } | resolve_method_with_id + lower_llvm_call |
| Builtin(id) | builtins::lower_builtin_call |
| Constructor(ty) | alloc::heap_alloc (escape ne s'applique pas si on a atteint ce variant) |
| Lambda(_) | Err(internal_err(LAMBDA_LEAKED_PAST_SEMA)) |
| Import(_) | Err(unsupported(...)) |

**Aucun arm `_ => …`** — l'exhaustivité est garantie par le compilateur Rust.

---

<a name="8-renames"></a>
## 8. Inventaire des renommages / déplacements

### 8.1 Déplacements de fichiers (sema)

| De | Vers | Raison |
|---|---|---|
| `analysis/may_throw.rs` | `analysis/effects/may_throw.rs` | Réorg par thème |
| `analysis/purity.rs` | `analysis/effects/purity.rs` | Réorg par thème |
| `analysis/termination.rs` | `analysis/effects/termination.rs` | Réorg par thème |
| `analysis/arena_usage.rs` | `analysis/shape/arena_usage.rs` | Réorg par thème |
| `analysis/ctor_init.rs` | `analysis/shape/ctor_init.rs` | Réorg par thème |
| `analysis/main_signature.rs` | `analysis/shape/main_signature.rs` | Réorg par thème |
| `analysis/loop_shape.rs` | `analysis/shape/loop_shape.rs` | Réorg par thème |
| `analysis/tail_call.rs` | `analysis/hints/tail_call.rs` | Réorg par thème |
| `analysis/inline_decision.rs` | `analysis/hints/inline_decision.rs` | Réorg par thème |
| `analysis/param_abi_attrs.rs` | `analysis/abi/param_abi_attrs.rs` | Réorg par thème |
| — (NOUVEAU) | `analysis/effects/call_effects.rs` | §2.3 |
| — (NOUVEAU) | `analysis/shape/tail_expr.rs` | §3.3 |
| — (NOUVEAU) | `analysis/abi/alloc_init.rs` | §3.2 |
| — (NOUVEAU) | `analysis/hints/vectorize_hint.rs` | §2.1 |
| — (DEPLACÉ de codegen) | `analysis/hints/strided_scatter.rs` | §2.5 |
| — (DEPLACÉ de codegen) | `analysis/hints/random_access.rs` | §2.5 |
| — (DEPLACÉ de codegen) | `analysis/hints/nested_loop.rs` | §2.5 |
| — (DEPLACÉ de codegen) | `analysis/hints/small_unroll.rs` | §2.5 |
| `synthesis.rs` | `synthesis/mod.rs` + `prelude.rs` + `imports.rs` | Split — déjà mono-fichier |
| `type_def.rs` (537 LOC) | `type_def/class.rs` + `struct.rs` + `interface.rs` + `alias.rs` | Split P1 §3.4 |
| `transforms/escape/arena.rs` (682) | `transforms/escape/arena/scope.rs` + `promote.rs` + `diagnostics.rs` | Split P1 §3.4 |
| — | `ctx/scope_guard.rs` (NOUVEAU) | §4.6 — RAII guard |

### 8.2 Déplacements / suppressions de fichiers (codegen)

| De | Vers / Action | Raison |
|---|---|---|
| `loops/auto_hint/strided.rs` | **SUPPRIMER** (déplacé en sema) | §2.5 |
| `loops/auto_hint/random_access.rs` | **SUPPRIMER** | §2.5 |
| `loops/auto_hint/nested.rs` | **SUPPRIMER** | §2.5 |
| `loops/auto_hint/small_unroll.rs` | **SUPPRIMER** | §2.5 |
| `loops/auto_hint/mod.rs` | **SUPPRIMER** (dossier vidé) | §2.5 |
| `expr/numeric.rs` (123 LOC) | **SUPPRIMER** ; sema émet Cast | §2.2 |
| `optimization/param_attrs/nullness.rs` | **SUPPRIMER** ; lire param.abi_attrs.nonnull | §3.1 |
| `ctx/runtime_attrs.rs` (41 LOC shim) | **SUPPRIMER** ; callsite direct | §4.1 |
| `ctx/emit_state.rs` (405) | Split → `emit_state/{mod, bindings, scopes, caches, cache_keys}.rs` | §3.4 |
| `ctx/program_codegen.rs` (383) | Split → `ctx/program/{mod, new, compile, api}.rs` + `ctx/module/{mod, declare_runtime_fn}.rs` | §3.4 |
| `ctx/cache_api.rs` (353) | Split → `ctx/cache_api/{mod, locals, heap_ptr, gep, arith, cast}.rs` | §3.4 |
| `alloc/heap.rs` (347) | Split → `alloc/{kinds, init, ctor, stdlib_handle}.rs` | §3.4 |
| `loops/mod.rs` (269) | Split → `loops/{mod, builder, entry_points}.rs` | §3.4 |
| `loops/range.rs` (399) | Split → `loops/range/{mod, header, body, update, induction}.rs` | §3.4 |
| `expr/calls.rs` (268) | Split → `expr/calls/{mod, dispatch, lower, cache_invalidate}.rs` | §3.4 (+ disparition de `call_is_pure` §2.3) |
| `error/msg/invariants.rs` (377) | Split → `error/msg/invariants/{mod, expr, stmt, types, runtime}.rs` | §3.4 |

### 8.3 Renommages

| Nom actuel | Nom cible | Raison |
|---|---|---|
| `effective_vectorize_hint` (codegen) | (disparaît) | Stampé en sema |
| `call_is_pure` (codegen) | `cache_invalidate::should_clear_local_load_cache` (lit le stamp) | Stamp lu, pas calcul |
| `needs_zero_init` (codegen) | (disparaît — lu sur l'HirAllocation) | Stamp lu |
| `body_contains_outer_continue` (codegen) | (déjà disparu — lit `s.has_outer_continue`) | OK |
| `lower_body` (functions/emit_body.rs) | `lower_function_body_with_tail_return` (clarté) | Clarté nom |
| `BlockCacheRegistry` | `PerBlockCacheRegistry` | Clarté (distingue de fn-scope) |

### 8.4 Compat re-exports à virer (`hir_codegen/mod.rs` lignes 52-65)

```rust
// SUPPRIMER tout ce bloc
pub(crate) use expr::{args, calls, casts, control, dispatcher as dispatch_expr, logic, ...};
pub(crate) use alloc::{free as free_stmt, heap as allocation, refcount, stack as alloca};
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
pub(crate) use stmt::dispatcher as dispatch_stmt;
```

et faire un search/replace mécanique sur les ~28 sites callers.

---

<a name="9-helpers"></a>
## 9. Helpers / classes à créer (avec nommages sémantiques)

### 9.1 Côté sema (analysis)

```rust
// analysis/effects/call_effects.rs
pub fn run(program: &mut HirProgram);
fn classify_call_effects(target: &HirCallTarget, args: &[HirExpr], program: &HirProgram) -> HirCallEffects;
fn args_are_by_value_scalars(args: &[HirExpr]) -> bool;
fn function_may_throw(program: &HirProgram, id: FunctionId) -> bool;

// analysis/hints/vectorize_hint.rs
pub fn run(program: &mut HirProgram);
fn classify_loop_hint(loop_view: LoopHintView<'_>) -> Option<VectorizeHint>;
fn fold_for_of_range_hint(iter: &HirExpr, body: &HirBlock, pattern: &HirForPattern, src: Option<VectorizeHint>) -> Option<VectorizeHint>;
fn fold_while_like_hint(body: &HirBlock, src: Option<VectorizeHint>) -> Option<VectorizeHint>;

// analysis/shape/tail_expr.rs
pub fn run(program: &mut HirProgram);
fn function_has_tail_expr_return(f: &HirFunction) -> bool;

// analysis/abi/alloc_init.rs
pub fn run(program: &mut HirProgram);
fn allocation_requires_zero_init(alloc_ty: TypeId, program: &HirProgram) -> bool;

// analysis/shape/loop_shape.rs (enrichi)
pub fn run(program: &mut HirProgram);
fn classify_loop_shape(loop_view: LoopShapeView<'_>) -> LoopShape;
// (+ déjà : body_contains_outer_continue / stmt_has_outer_continue)
```

### 9.2 Helpers de visite

```rust
// hir_builder/util/visit.rs (étendre l'existant)
pub fn visit_block_loops_mut(b: &mut HirBlock, f: impl FnMut(&mut HirLoopRefMut<'_>));
pub fn visit_block_calls_mut(b: &mut HirBlock, f: impl FnMut(&mut HirCallExpr));
pub fn visit_block_allocs_mut(b: &mut HirBlock, f: impl FnMut(&mut HirAllocationRefMut<'_>));

// Vue commune ForOf / ForIn (§5.1)
pub struct ForRangeView<'a> {
    pub pattern: &'a HirForPattern,
    pub iterable: &'a HirExpr,
    pub body: &'a HirBlock,
    pub vectorize_hint: Option<VectorizeHint>,
    pub has_outer_continue: bool,
    pub shape: LoopShape,
}

// Vue commune des boucles "while-like" (While / DoWhile / ForLoop)
pub struct WhileLikeView<'a> {
    pub condition: Option<&'a HirExpr>,
    pub body: &'a HirBlock,
    pub vectorize_hint: Option<VectorizeHint>,
    pub shape: LoopShape,
}
```

### 9.3 Côté sema (ctx)

```rust
// hir_builder/ctx/scope_guard.rs (NOUVEAU — §4.6)
/// RAII helper pour les push/pop balancés de scope/bounds/null.
pub struct ScopeGuard<'a> { ctx: &'a mut LowerCtx }
impl<'a> ScopeGuard<'a> {
    pub fn new(ctx: &'a mut LowerCtx) -> Self {
        ctx.fn_ctx.scope.push();
        ctx.fn_ctx.bounds_scope.push();
        ctx.fn_ctx.null_scope.push();
        Self { ctx }
    }
}
impl<'a> Drop for ScopeGuard<'a> {
    fn drop(&mut self) {
        self.ctx.fn_ctx.null_scope.pop();
        self.ctx.fn_ctx.bounds_scope.pop();
        self.ctx.fn_ctx.scope.pop();
    }
}
// → `with_scope(f)` devient un thin wrapper qui crée le guard
```

### 9.4 Côté codegen

```rust
// hir_codegen/expr/calls/cache_invalidate.rs (NOUVEAU)
/// Lit le stamp sema HirCallEffects et flush le cache local approprié.
pub(in crate::hir_codegen) fn clear_cache_if_needed_for_call(
    cg: &mut ProgramCodegen,
    expr_id: HirNodeId,
);

// hir_codegen/loops/for_range_view.rs (NOUVEAU — §5.1)
/// Vue commune ForOf / ForIn (mirror sema-side).
pub(in crate::hir_codegen) struct ForRangeView<'a> { ... }
impl<'a> ForRangeView<'a> {
    pub fn from_for_of(s: &'a HirForOfStmt) -> Self { ... }
    pub fn from_for_in(s: &'a HirForInStmt) -> Self { ... }
}

// hir_codegen/alloc/init.rs (NOUVEAU — refactor de heap.rs)
pub(in crate::hir_codegen) fn emit_memset_zero(
    cg: &mut ProgramCodegen,
    ptr: PointerValue,
    st: StructType,
) -> Result<(), CodegenError>;

// hir_codegen/alloc/ctor.rs (NOUVEAU — refactor de heap.rs)
pub(in crate::hir_codegen) fn invoke_ctor(
    cg: &mut ProgramCodegen,
    ty: TypeId,
    ptr: PointerValue,
    args: &[HirExpr],
) -> Result<(), CodegenError>;
pub(in crate::hir_codegen) fn stamp_type_id(
    cg: &mut ProgramCodegen,
    ty: TypeId,
    ptr: PointerValue,
    st: StructType,
) -> Result<(), CodegenError>;
```

### 9.5 Centralisation des constantes spread

Voir [§11 — Annexe constantes](#11-constants).

---

<a name="10-migration"></a>
## 10. Plan de migration par étapes

Ordre **strict** (chaque étape doit compiler **et** passer la suite de tests avant la suivante) :

### Étape 1 — Préparation (zéro modification de comportement)

- [ ] **1.1** Virer le shim `ctx/runtime_attrs.rs` (§4.1) — 41 LOC supprimées, 1 callsite redirigé.
- [ ] **1.2** Migrer les ~28 callers de compat re-exports (§3.5), puis virer le bloc.
- [ ] **1.3** Renommer le mauvais typage `LowerCtx::generic_instances` (§3.6) — passer à un `Vec<MonoDim>`.

### Étape 2 — Splits de fichiers volumineux (§3.4) — zéro changement de logique

- [ ] **2.1** Split `emit_state.rs` (405) → `emit_state/{mod, bindings, scopes, caches, cache_keys}.rs`.
- [ ] **2.2** Split `program_codegen.rs` (383) → `program/{mod, new, compile, api}.rs` + `module/{mod, declare_runtime_fn}.rs`.
- [ ] **2.3** Split `cache_api.rs` (353) → `cache_api/{mod, locals, heap_ptr, gep, arith, cast}.rs`.
- [ ] **2.4** Split `alloc/heap.rs` (347) → `alloc/{kinds, init, ctor, stdlib_handle}.rs`.
- [ ] **2.5** Split `loops/mod.rs` (269) → `loops/{mod, builder, entry_points}.rs`.
- [ ] **2.6** Split `loops/range.rs` (399) → `loops/range/{mod, header, body, update, induction}.rs`.
- [ ] **2.7** Split `expr/calls.rs` (268) → `expr/calls/{mod, dispatch, lower}.rs` (la `cache_invalidate.rs` arrive en §6).
- [ ] **2.8** Split `error/msg/invariants.rs` (377) → `error/msg/invariants/{mod, expr, stmt, types, runtime}.rs`.
- [ ] **2.9** Split `hir_builder/type_def.rs` (537) → `type_def/{class, struct, interface, alias}.rs`.
- [ ] **2.10** Split `hir_builder/transforms/escape/arena.rs` (682) → `escape/arena/{scope, promote, diagnostics}.rs`.

### Étape 3 — Réorganisation `analysis/` thématique (§6.2)

- [ ] **3.1** Créer les sub-dirs `analysis/{effects, shape, hints, abi}/`.
- [ ] **3.2** Déplacer les 10 fichiers existants — `mod.rs` re-exports inchangés pour préserver les import paths externes.
- [ ] **3.3** Ajouter `analysis/mod.rs::pipeline::run(program)` qui appelle toutes les analyses dans l'ordre actuel. `build_with_ctx` appelle juste `pipeline::run` (consolidation de 10 lignes → 1 ligne).

### Étape 4 — Déplacement des walkers auto-hint codegen → sema (§2.5)

- [ ] **4.1** Copier `loops/auto_hint/{strided, random_access, nested, small_unroll}.rs` vers `hir_builder/analysis/hints/`.
- [ ] **4.2** Convertir les imports `axle_hir` (déjà OK, pas de dépendance LLVM dedans).
- [ ] **4.3** Ne **pas encore** supprimer les originaux codegen (étape 5).

### Étape 5 — Nouvelles analyses (§2.1, §2.3, §3.2, §3.3) — stamping de l'HIR

> **Préalable** : ajouts mineurs à `axle_hir` (champs sur HirFunction / HirCallExpr / HirAllocation / loop stmts). Une PR séparée bien isolée.

- [ ] **5.1** Ajouter le champ `tail_expr_returns: bool` à `HirFunction`. Implémenter `analysis::shape::tail_expr::run` (§3.3).
- [ ] **5.2** Ajouter `requires_zero_init: bool` à `HirAllocation` (les 4 variantes). Implémenter `analysis::abi::alloc_init::run` (§3.2).
- [ ] **5.3** Ajouter `effects: HirCallEffects` à `HirCallExpr`. Implémenter `analysis::effects::call_effects::run` (§2.3). Stratégie alternative : `HirProgram.call_effects: HashMap<HirNodeId, HirCallEffects>` si modifier `HirCallExpr` est trop disruptif.
- [ ] **5.4** Implémenter `analysis::hints::vectorize_hint::run` (§2.1) qui combine source + auto-detect et **écrase** le champ `vectorize_hint` existant des loop statements avec le hint **effectif**.
- [ ] **5.5** Enrichir `analysis::shape::loop_shape::run` pour produire un `LoopShape` complet (§4.4) — stamper sur `HirLoopStmt.shape`.
- [ ] **5.6** Câbler `pipeline::run` pour appeler les nouvelles analyses dans l'ordre correct (effects avant hints).

### Étape 6 — Réécriture codegen pour lire les stamps (§2.1, §2.2, §2.3, §2.4, §3.1, §3.2, §3.3)

- [ ] **6.1** `functions/emit_body::lower_body` lit `f.tail_expr_returns` au lieu de recalculer (§3.3).
- [ ] **6.2** `alloc/init::emit_memset_zero` n'est plus call sur la base de `needs_zero_init` mais de `alloc.requires_zero_init` (§3.2). Supprimer la fonction `needs_zero_init`.
- [ ] **6.3** Créer `expr/calls/cache_invalidate.rs` qui lit `call_effects` et supprime `call_is_pure` (§2.3).
- [ ] **6.4** Sema émet désormais des `HirExprKind::Cast` pour les coercions implicites dans `expr/binary/arith.rs::check`, `expr/binary/cmp.rs::check`, etc. Codegen : supprimer `expr/numeric.rs::coerce_numeric` ; tous les callsites passent par `casts::lower` (qui existe déjà) (§2.2).
- [ ] **6.5** Dans `stmt/dispatcher.rs`, simplifier l'arm `ForOf | ForIn` à une ligne (§2.4) — l'auto-hint est lu sur le stamp.
- [ ] **6.6** Dans `loops/mod.rs`, supprimer `effective_vectorize_hint` ; `while_stmt` / `do_while` passent `w.vectorize_hint` directement à `HirLoopBuilder` (§2.1).
- [ ] **6.7** Supprimer `optimization/param_attrs/nullness.rs` ; lire `param.abi_attrs.nonnull` (§3.1).
- [ ] **6.8** Migrer `HirParameter::noalias` dans `ParamAbiAttrs::noalias` (§3.7).

### Étape 7 — Suppressions finales

- [ ] **7.1** Supprimer `hir_codegen/loops/auto_hint/` (le dossier entier — déplacé en §4 / lu depuis stamp en §6).
- [ ] **7.2** Supprimer `hir_codegen/expr/numeric.rs`.
- [ ] **7.3** Vérifier qu'il n'y a aucun référencement résiduel — `grep -rn auto_hint`, `grep -rn coerce_numeric`, `grep -rn call_is_pure`, `grep -rn nullness::`, `grep -rn needs_zero_init`, `grep -rn effective_vectorize_hint` doivent tous retourner zéro hit (sauf docs).

### Étape 8 — Hygiène finale

- [ ] **8.1** Ajouter `ScopeGuard` RAII (§4.6).
- [ ] **8.2** Renommer `lower_body` en `lower_function_body_with_tail_return` (§8.3).
- [ ] **8.3** Supprimer les `reset` dead-code des sub-structs `BindingState` / `ScopeStacks` / `BlockCaches` (§5.4) **ou** rebrancher `reset_per_function_state` dessus.
- [ ] **8.4** Vérifier que `unit-tests` + `tests/samples/compile_pass` + `tests/samples/compile_fail` passent identiques.
- [ ] **8.5** Mettre à jour `.claude/docs/codegen/lowering/auto-hint.md` → pointer vers `.claude/docs/sema/analyses/hints.md` (nouveau doc).

### Étape 9 — Vérification du contrat

- [ ] **9.1** `tools/check_layers.sh` — 0 violation.
- [ ] **9.2** `tools/check_no_inline_ll_label.sh` — 0 hit hors `labels.rs`.
- [ ] **9.3** `tools/check_no_dummy_span.sh` — 0 hit.
- [ ] **9.4** `tools/check_no_debug_format_in_diag.sh` — 0 hit.
- [ ] **9.5** Visite manuelle : 0 `match HirExprKind` ou `match HirStmtKind` avec arm `_ => …` dans `hir_codegen` (sauf le `_` final qui retourne `unsupported`/`internal_err` — toléré).
- [ ] **9.6** Visite manuelle : 0 décision basée sur la **forme** du HIR dans `hir_codegen` (codegen ne fait que `match` sur stamp).

---

<a name="11-constants"></a>
## 11. Annexe — Constantes & messages d'erreurs à centraliser

### 11.1 Constantes hardcodées encore éparpillées

Vérifications de bonne pratique sur l'existant — selon l'audit :

| Constante | Localisation actuelle | À déplacer vers |
|---|---|---|
| Petites trip-counts (small_unroll `1..=8`) | `loops/auto_hint/small_unroll.rs:25` | `axle_common::limits::SMALL_UNROLL_MAX` (après déplacement en sema) |
| Random-access bump factor (`8` dans `Unroll(8)`) | `stmt/dispatcher.rs:144` | `axle_common::limits::RANDOM_ACCESS_UNROLL_FACTOR` |
| Heavy-inner-loop threshold (any nested loop) | `loops/auto_hint/nested.rs` doc | (laisser tel quel — pas un seuil numérique) |
| `MAX_INHERITANCE_DEPTH` | `axle_common::limits` (déjà OK) | OK |
| `BlockCaches::CAP = 64` | `emit_state.rs:284` | `axle_common::limits::BLOCK_CACHE_INITIAL_CAPACITY` |
| Arena CHUNK_SIZE / HUGE_THRESHOLD / HEADER_SIZE | `axle_runtime::arena` | OK — décision sprint-01 de NE PAS centraliser |

### 11.2 Messages d'erreur — vérifications structurelles

Les modules `axle_sema/src/error/msg/*` et `axle_codegen/src/error/msg/*` sont déjà thématisés. **Recommandation maintenance** :

- Le découpage thématique est correct (`access.rs`, `arith.rs`, `bounds.rs`, etc. côté sema ; `builtin.rs`, `cast.rs`, `exception.rs`, `invariants.rs`, `layout.rs`, `linker.rs`, `runtime.rs` côté codegen).
- Le file géant `invariants.rs` (377 LOC) doit être split (§3.4) en sous-dossier `invariants/{expr, stmt, types, runtime}.rs`.
- Adopter une nomenclature stricte : tout message d'erreur DOIT être produit par une fonction `msg::*` qui retourne `String`, **jamais** par `format!(...)` inline au site de `internal_err`. Le `tools/check_no_debug_format_in_diag.sh` valide déjà.

### 11.3 Labels LLVM — règle déjà bien appliquée

`axle_codegen/src/labels.rs` (436 LOC) — RAS, à ne pas casser. Toutes les chaînes données à inkwell comme `name` doivent venir d'une constante `LL_*` ou d'un factory `ll_*(...)`. Le `tools/check_no_inline_ll_label.sh` valide.

### 11.4 Bilan de la séparation des constantes

| Bucket | Source unique | Statut |
|---|---|---|
| Labels LLVM | `axle_codegen::labels` | ✓ OK |
| ABI symbols runtime | `axle_common::abi::symbol` | ✓ OK |
| ABI symbols stdlib | via `AbiResolver` + `StdlibMetadata` | ✓ OK |
| Mangling helpers | `axle_hir::naming` | ✓ OK |
| Erreurs sema | `axle_sema::error::msg::*` | ✓ OK (à split) |
| Erreurs codegen | `axle_codegen::error::msg::*` | ✓ OK (à split) |
| Limites numériques | `axle_common::limits` | partiel — ajouter SMALL_UNROLL_MAX, etc. |
| Hints LLVM (vectorize, unroll) | `axle_common::VectorizeHint` | ✓ OK |

---

## 12. Résumé final — Qu'est-ce qui se passe par ces changements ?

### 12.1 Bénéfices structurels

1. **Codegen redevient un vrai transcriber.** Plus aucune décision dans `hir_codegen/` — uniquement de la lecture de stamps et de l'émission LLVM. Le contrat documenté `.claude/docs/overview/philosophy.md` (« Everything proved in sema ») est **réellement** appliqué.
2. **HIR enrichi est l'unique surface contractuelle.** Codegen lit `HirFunction.tail_expr_returns`, `HirCallExpr.effects`, `HirAllocation.requires_zero_init`, `HirForOfStmt.vectorize_hint` (effective), `HirForOfStmt.shape`, etc. Tous les autres champs nécessaires existent déjà.
3. **Optimisation HIR avant LLVM = facilitée.** Les futurs passes (CSE, LICM, bounds-check-elim, …) ont **toute** l'info sémantique sur la HIR ; pas besoin de descendre en codegen pour comprendre ce qu'une boucle fait.
4. **Tests d'auto-hint deviennent du test sema.** Plus besoin de `Context::create()` LLVM pour tester que `is_strided_scatter` détecte un pattern. Bench-tests rapidisés.
5. **41 → 27 fichiers > 400 LOC** (audit estimation). Mais surtout : les plus gros (`escape/arena.rs`, `type_def.rs`, `range.rs`, `program_codegen.rs`, `emit_state.rs`, `cache_api.rs`, `invariants.rs`, `alloc/heap.rs`) sont **structurellement** plus petits via split par sous-thème.
6. **Doublons éliminés.** Plus de `coerce_numeric` parallèle à `casts::lower`. Plus de `nullness` parallèle à `param_abi_attrs.nonnull`. Plus de re-derivation `tail_expr_returns` à chaque emit_body.
7. **Bonus** : `analysis/pipeline::run` consolide les 10+ appels d'analyses en une ligne dans `build_with_ctx`. Ajouter une analyse → un export dans `pipeline::run`.

### 12.2 Risques / vigilances

1. **Modifications de `axle_hir` requises** : ajouts de champs sur `HirFunction`, `HirCallExpr`, `HirAllocation`, `HirForOfStmt`, `HirForInStmt`, `HirWhileStmt`, `HirDoWhileStmt`. Tout est additif — pas de champs supprimés — donc backward-compat préservée pour le LSP et axle_doc qui consomment aussi le HIR.
2. **Cast nodes insérés en sema (§2.2)** : modifie le HIR produit par sema. Les snapshot tests `pretty/*` doivent être mis à jour. Aucun changement observable côté binaire — c'était déjà ce que codegen produisait, juste explicite.
3. **`HirParameter::noalias` migration (§3.7)** : breaking change interne (lecteurs externes — LSP, axle_doc — doivent consommer `abi_attrs.noalias` à la place).
4. **Tests samples** : aucun changement observable, ils doivent passer identiquement après chaque étape.
5. **Performance compile-time** : l'ajout de 4 nouveaux passes sema (`call_effects`, `tail_expr`, `alloc_init`, `vectorize_hint` + l'enrichissement de `loop_shape`) coûte au plus 4 walks supplémentaires de la HIR par programme. Compensé par la disparition du même travail au codegen (qui le refaisait à chaque fonction). Net : neutre à légèrement positif.

### 12.3 Estimation effort

- **Étape 1 (préparation)** : 1-2 jours.
- **Étape 2 (splits volumineux)** : 3-4 jours (mécanique, à risque faible).
- **Étape 3 (réorg analysis/)** : 1 jour.
- **Étape 4 (déplacement auto_hint vers sema)** : 1 jour (copier-coller + tests).
- **Étape 5 (nouvelles analyses)** : 3-4 jours (avec ajouts axle_hir).
- **Étape 6 (codegen relit les stamps)** : 3-5 jours.
- **Étape 7-9 (clean-up + vérifs)** : 2 jours.

**Total** : ~15-19 jours-personne, séquentiel, low-risk si chaque étape est gated par "tests verts".

---

> **Fin du rapport.** Tous les éléments ci-dessus respectent les contraintes :
> - **Aucune feature** ajoutée ; consolidation d'existant uniquement.
> - **Aucune merde** sur la mémoire / pointers (toutes les structures de bas niveau — arena, refcount, allocator routing — sont préservées telles quelles).
> - **Tests unitaires + samples + compile-fail** conservés à l'identique ; la sortie binaire / IR LLVM est observable-identique après refactor.
