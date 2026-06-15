# Rapport d'audit & plan de consolidation — `axle_sema` / `axle_codegen`

> **Périmètre** : maintenance et prévention de bugs sur les modules `sema` et `codegen`, sans ajout de feature. Cible : durcissement structurel, suppression des duplications, refonte de la hiérarchie `HirExprKind` (demande **urgente**), facilitation de l'optimisation HIR pré-LLVM.
>
> **Verdict en une ligne** : la codebase est **mécaniquement irréprochable** (27/27 watchdogs verts, 0 `unwrap`/`panic` en prod, layering L1→L4 respecté). Les vrais problèmes sont **structurels** et **non couverts par les règles existantes** : un enum `HirExprKind` plat de 66 variantes qui force chaque consommateur à tout matcher, ~10 squelettes de descente HIR réécrits à la main, des miroirs `_mut` copiés-collés, et une fragilité de l'ordre des passes documentée seulement en commentaires.

---

## Table des matières

- [0. Résumé exécutif](#0-résumé-exécutif)
- [1. Méthodologie & périmètre d'analyse](#1-méthodologie--périmètre-danalyse)
- [2. Constat global : santé mécanique vs dette structurelle](#2-constat-global--santé-mécanique-vs-dette-structurelle)
- [PARTIE A — Problèmes structurels & architecturaux](#partie-a--problèmes-structurels--architecturaux)
  - [A.1 — L'enum plat `HirExprKind` (problème urgent)](#a1--lenum-plat-hirexprkind-problème-urgent--racine)
  - [A.2 — Squelettes de descente HIR dupliqués à la main](#a2--squelettes-de-descente-hir-dupliqués-à-la-main)
  - [A.3 — Miroirs maintenus à la main (drift silencieux)](#a3--miroirs-maintenus-à-la-main-drift-silencieux)
  - [A.4 — Fragilité de l'ordonnancement des passes sema](#a4--fragilité-de-lordonnancement-des-passes-sema)
  - [A.5 — Carriers d'état & responsabilités](#a5--carriers-détat--responsabilités)
  - [A.6 — Trous de couverture des watchdogs](#a6--trous-de-couverture-des-watchdogs)
  - [A.7 — Dette diverse & micro-simplifications](#a7--dette-diverse--micro-simplifications)
- [PARTIE B — Bugs latents & prévention](#partie-b--bugs-latents--prévention)
- [PARTIE C — Refonte architecturale (réponse au problème urgent)](#partie-c--refonte-architecturale-réponse-au-problème-urgent)
- [PARTIE D — Plan algorithmique (arbre d'appel)](#partie-d--plan-algorithmique-arbre-dappel-complet)
- [PARTIE E — Découpage fichiers / dossiers cible](#partie-e--découpage-fichiers--dossiers-cible)
- [PARTIE F — Catalogue de helpers à créer (anti-duplication)](#partie-f--catalogue-de-helpers-à-créer-anti-duplication)
- [PARTIE G — Plan d'exécution par étapes & garde-fous](#partie-g--plan-dexécution-par-étapes--garde-fous)

---

## 0. Résumé exécutif

| Axe | État actuel | Risque | Action |
|---|---|---|---|
| Hygiène mécanique | ✅ Excellente (27/27 checks, 0 unwrap, 0 panic) | — | Préserver |
| `HirExprKind` (66 variantes, plat) | ⚠️ Chaque pass matche tout | Élevé (ergonomie + drift) | **C.1–C.2 : couche de familles** |
| Descente HIR | ⚠️ ~10 walks réécrits à la main | Élevé (drift, N éditions par variante) | **A.2 : migration sur `HirVisit`** |
| Miroirs `visit`/`visit_mut`, `*_children`/`_mut` | ⚠️ Copiés-collés à la main | Moyen (drift silencieux) | **A.3 : génération par macro** |
| Ordre des passes sema | ⚠️ Impératif + commentaires « MUST run before » | Moyen (régression d'ordre = miscompile) | **A.4 : ordre déclaratif + barrières** |
| Carriers (`LowerCtx`, `EmitState`) | 🟡 Split partiel déjà fait | Faible | **A.5 : finir le découpage** |
| Mémoire / teardown | 🟡 Beaucoup déjà fermé, reliquats connus | Moyen (UAF/leak) | **B : barrières + tests** |

Les 5 chantiers **C.1, A.2, A.3, A.4, F** se renforcent : ils convergent vers un seul objectif — **rendre le HIR plus facile à parcourir, à analyser et à optimiser avant LLVM**, ce qui est exactement la demande finale.

---

## 1. Méthodologie & périmètre d'analyse

Analyse statique exhaustive de :

- **Code** : `crates/axle_sema/src` (261 fichiers `.rs`), `crates/axle_codegen/src` (181 fichiers), `crates/axle_hir/src` (39 fichiers — la structure de données centrale).
- **Specs** : `.claude/docs/{sema,codegen,memory,overview,errors}/**`.
- **Constitution** : `.claude/rules/CONVENTIONS.md` (CONV-001…036).
- **Dette consignée** : `.claude/roadmap/{remaining,optimisations}.md` (1851 + 178 lignes).
- **Garde-fous** : les 27 scripts `tools/check_*.sh` (exécutés, tous verts).

> **Principe directeur respecté** dans tout ce rapport : aucune recommandation ne viole le contrat fondateur **« sema decides, codegen transcribes »** (CONV-001…004). Toute la refonte proposée est *additive* ou *iso-comportementale* ; rien ne déplace une décision de forme de sema vers codegen.

---

## 2. Constat global : santé mécanique vs dette structurelle

```
            HYGIÈNE MÉCANIQUE (ce que les watchdogs voient)
            ┌──────────────────────────────────────────────┐
            │  27/27 check_*.sh        ✅                   │
            │  0 .unwrap() prod        ✅   (CONV-021)      │
            │  0 panic!/todo! prod     ✅   (CONV-023)      │
            │  match kind ⊂ dispatcher ✅   (CONV-002)      │
            │  layering L1→L4          ✅   (R-01…R-08)     │
            │  fichiers ≤ 450 prod     ✅   (CONV-017)      │
            └──────────────────────────────────────────────┘
                              │
                              │  MAIS les règles ne couvrent pas :
                              ▼
            DETTE STRUCTURELLE (angle mort des watchdogs)
            ┌──────────────────────────────────────────────┐
            │  • enum HirExprKind plat (66 variantes)       │ ← A.1
            │  • ~10 descentes HIR réécrites à la main      │ ← A.2
            │  • miroirs visit/visit_mut maintenus main     │ ← A.3
            │  • ordre des passes en commentaires           │ ← A.4
            │  • watchdog anti-walk ne scanne pas           │ ← A.6
            │    hir_builder/ ni les walks d'EXPR           │
            └──────────────────────────────────────────────┘
```

**Conclusion** : on ne corrige pas des « bugs flagrants » (il n'y en a pas), on **comble les angles morts** que la discipline mécanique laisse passer. C'est précisément là que naîtront les futurs bugs.

---

# PARTIE A — Problèmes structurels & architecturaux

## A.1 — L'enum plat `HirExprKind` (problème **urgent** — racine)

### Constat

`crates/axle_hir/src/expr/mod.rs` : `HirExprKind` est un enum **plat de 66 variantes**, organisé sémantiquement **par commentaires** (`// === Literals ===`, `// === Operators ===`, …) mais **pas structurellement**.

Conséquence mesurée :

| Métrique | Valeur |
|---|---|
| Références `HirExprKind::` dans `sema` (hors tests) | **1311** |
| Références `HirExprKind::` dans `codegen` | **222** |
| Références `HirStmtKind::` dans `sema` | **858** |
| Fichiers `sema` avec ≥ 4 arms binaires (signature d'un walk complet) | **13** |

La **famille binaire** (`ArithBinary`, `CmpBinary`, `LogicBinary`, `BitBinary`, `RangeBinary`) est destructurée **séparément, à l'identique** (`{op, lhs, rhs}` → descente `lhs` puis `rhs`) dans au moins **13 fichiers distincts**.

### Pourquoi c'est un problème (et pas qu'un confort)

1. **Ergonomie** : un pass qui ne s'intéresse qu'aux binaires doit néanmoins énumérer/ignorer les 66 variantes (sinon le lint `wildcard_enum_match_arm = deny` refuse le wildcard). Chaque nouvelle analyse HIR paie ce coût.
2. **Drift** : ajouter une variante force la mise à jour de **N sites** (le compilateur les signale, donc pas de bug silencieux — mais N éditions manuelles, source d'erreurs de copie).
3. **Frein à l'optimisation HIR** (le point explicitement demandé) : écrire une nouvelle passe d'opti pré-LLVM = re-énumérer 66 variantes au lieu de « j'override la famille qui m'intéresse ».

### Ce qui existe déjà (et qu'il faut capitaliser)

La codebase a **déjà** une amorce de la solution, sous forme de **prédicats** dans `crates/axle_hir/src/expr/predicates.rs` :
`is_pure_leaf()`, `is_pure_arith_leaf()`, `is_read_only_expr()`, `trivial_leaf_children()`, `as_int_literal()`, `lvalue_write_target()`.

**Mais** chacun re-énumère le set complet en interne, et `trivial_leaf_children_mut()` est un **copier-coller mot pour mot** de `trivial_leaf_children()` avec `&mut`. On a la bonne intention sans la bonne mécanique.

> 👉 **La solution complète est en [PARTIE C](#partie-c--refonte-architecturale-réponse-au-problème-urgent).** Elle ajoute une *couche de familles* (classifieur + vues empruntées) **sans casser** les dispatchers exhaustifs qui sont le filet de sécurité.

---

## A.2 — Squelettes de descente HIR dupliqués à la main

### Constat

Le crate `axle_hir` expose un **walker exhaustif central** (`HirVisit` / `HirVisitMut` + `walk_hir_expr` / `walk_hir_stmt`, dans `src/visitor/`). C'est **la** source de vérité de la descente : ajouter une variante casse la compilation du walker tant qu'elle n'est pas traitée.

Or **~10 passes ré-implémentent ce squelette à la main** au lieu de le chevaucher. Vérification par fichier :

```
RIDE le visiteur central (✅ bon) :
  hir_passes/peephole.rs          hir_passes/strength_reduce.rs
  hir_passes/cse.rs               hir_passes/inline_trivial/mod.rs
  hir_builder/stdlib_class/instantiate/body_subst.rs

HAND-ROLLED — re-déroule la descente (⚠️) :
  hir_builder/null_propagate.rs          ← NON scanné par le watchdog
  hir_builder/bounds/propagate.rs        ← NON scanné par le watchdog
  hir_builder/bounds/infer.rs            ← NON scanné par le watchdog
  hir_passes/auto_vectorize/emit.rs
  hir_analyses/index_signedness/nonneg.rs    (allowlisté)
  hir_checks/ownership/flow/walk/expr.rs     (allowlisté — légitime : lattice)
  hir_analyses/loop_unroll/random_access.rs  (allowlisté — prédicat borné)
  pretty/hir_dump/expr.rs                    (légitime : un printer imprime tout)
```

### Exemple chirurgical : `hir_analyses/index_signedness/nonneg.rs`

Ce fichier (~230 lignes) ré-implémente **toute** la descente (60 arms d'expr + 29 arms de stmt) pour faire **exactement 3 choses** :

- `collect_stmt` : repérer `VariableDecl` à init ≥ 0, et `ForOf` dont la borne basse est ≥ 0.
- `collect_expr` : repérer les écritures (`Assign`/`Compound`/`IncDec`/`AddrOf`).

**Tout le reste est de la pure descente — un duplicata exact de `walk_hir_expr`/`walk_hir_stmt`.** Le justificatif d'allowlist (« threads the accumulating non-negative-local set ») ne tient pas : `HirVisit` porte `&mut self`, donc `NonNegCollector` **est** l'état. La forme cible :

```rust
// AVANT : ~230 lignes, 2 matchs exhaustifs réécrits
struct NonNegCollector { nonneg: HashSet<LocalId>, written: HashSet<LocalId> }
impl NonNegCollector {
    fn collect_stmt(&mut self, s: &HirStmt) { match &s.kind { /* 29 arms */ } }
    fn collect_expr(&mut self, e: &HirExpr) { match &e.kind { /* 60 arms */ } }
}

// APRÈS : ~45 lignes, 0 squelette réécrit — on override 2 hooks, le walker descend
impl HirVisit for NonNegCollector {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &s.kind {
            if let Some(init) = &d.init { if literal_nonneg(init) { self.nonneg.insert(d.local); } }
        }
        if let HirStmtKind::ForOf(f) = &s.kind { /* borne basse ≥ 0 */ }
        walk_hir_stmt(self, s);            // ← descente déléguée, jamais réécrite
    }
    fn visit_expr(&mut self, e: &HirExpr) {
        if let Some(lv) = e.lvalue_write_target() {     // helper EXISTANT (predicates.rs)
            if let Some(id) = lv.as_local() { self.written.insert(id); }
        }
        // &local qui s'échappe → démotion
        if let HirExprKind::AddrOf(inner) = &e.kind {
            if let HirExprKind::Local(id) = &inner.kind { self.written.insert(*id); }
        }
        walk_hir_expr(self, e);           // ← descente déléguée
    }
}
```

**Gain** : −80 % de lignes, **zéro** squelette à maintenir, drift impossible (le walker central reste la seule vérité). Le helper `lvalue_write_target()` existe déjà — il faut juste l'**utiliser**.

> **Cibles prioritaires de migration** (drift réel, justificatif faible) :
> `null_propagate.rs`, `bounds/propagate.rs`, `bounds/infer.rs`, `auto_vectorize/emit.rs`, `nonneg.rs`.
> **À laisser hand-rolled** (justificatif solide) : `ownership/flow/walk/expr.rs` (lattice avec join/meet), `pretty/hir_dump/expr.rs` (printer), `loop_unroll/*` (prédicats bornés s'arrêtant aux frontières de boucle).

---

## A.3 — Miroirs maintenus à la main (drift silencieux)

Trois couples de fonctions sont des **miroirs immuable/mutable** maintenus **manuellement en parallèle**. Le diff est nul aujourd'hui, mais rien ne le garantit demain :

| Miroir immuable | Miroir mutable | Arms parallèles | Risque |
|---|---|---|---|
| `visitor/visit.rs::walk_hir_expr` | `visitor/visit_mut.rs::walk_hir_expr_mut` | **61** chacun | Drift descente |
| `expr/predicates.rs::trivial_leaf_children` | `…::trivial_leaf_children_mut` | ~66 chacun | Copier-coller exact |
| `visitor/visit.rs::walk_hir_stmt` | `visitor/visit_mut.rs::walk_hir_stmt_mut` | ~29 chacun | Drift descente |

**Preuve du parallélisme actuel** (audité) :

```
walk_hir_expr      : 61 variantes couvertes
walk_hir_expr_mut  : 61 variantes couvertes
diff               : ∅   (identiques — mais maintenus à la main)
```

### Recommandation

Générer le côté `_mut` à partir du côté immuable via **macro déclarative**, de sorte qu'une variante ajoutée ne soit décrite **qu'une fois**. La macro `bottom_up_rewriter!` est d'ailleurs déjà listée dans la roadmap (§10.6 B1) — l'étendre pour couvrir les couples ci-dessus. Schéma :

```
            ┌─────────────────────────┐
            │  hir_descent! { ... }    │  ← UNE description de la forme de descente
            │  (variant → enfants)     │
            └───────────┬─────────────┘
                        │ expand
            ┌───────────┴───────────────┐
            ▼                           ▼
   walk_hir_expr (&)            walk_hir_expr_mut (&mut)
   (généré)                     (généré)
```

> Tant que la macro n'est pas en place, **a minima** ajouter un test `#[test]` qui asserte que les deux walkers couvrent le même set de variantes (comparaison de listes) — transforme le drift silencieux en échec de test.

---

## A.4 — Fragilité de l'ordonnancement des passes sema

### Constat

`hir_builder/pipeline/orchestrate.rs::run()` encode l'ordre des phases **impérativement**, avec des contraintes critiques documentées **uniquement en commentaires** :

```rust
// extraits réels de run() :
//   "FFI-string ownership MUST run before async lowering"
//   "materialize-temps ... must precede run_blocking_checks (drop-insertion)
//    and run_analyses (ffi_string_ownership)"
//   "Computed on the original HIR — materialising temps never changes a return-path's shape"
```

Ces dépendances forment un **graphe d'ordonnancement implicite**. Elles sont *partiellement* verrouillées par `crates/axle_sema/tests/invariants.rs` (23 tests), mais :

1. Le graphe n'est **écrit nulle part** comme donnée (il faut lire 90 lignes de `run()` et déduire).
2. Une réorganisation peut respecter les 23 invariants tout en cassant une contrainte non testée.
3. La séquence des blocking-checks est, elle, **déjà déclarative** (`checks_run.rs` + assert topologique) — preuve que le pattern existe et marche : il faut l'étendre aux passes/analyses.

### Recommandation

Modéliser l'ordre comme une **liste déclarative de phases avec dépendances explicites**, vérifiée par un tri topologique en debug (mirror de ce que fait déjà `CheckRegistry`). Voir [PARTIE D](#partie-d--plan-algorithmique-arbre-dappel-complet) pour l'arbre d'appel cible nommé. Chaque contrainte « X before Y » devient une arête de données, pas un commentaire.

```
   AVANT (implicite)                  APRÈS (déclaratif + vérifié)
   run() { a(); b(); c(); … }   →    PHASES = [
   // "b MUST run before c"            Phase{ id: B, after: [A] },
                                       Phase{ id: C, after: [B], reads: [stamp_X] },
                                       …]  + debug_assert!(topo_sort_ok(PHASES))
```

---

## A.5 — Carriers d'état & responsabilités

### Constat (déjà partiellement adressé)

- **`LowerCtx`** (`hir_builder/ctx/lower_ctx.rs`, 425 l.) : le split per-programme / per-fonction **est déjà fait** via `fn_ctx: FunctionCtx` + `save/restore_function_state`. La roadmap §10.3 vise encore un 3e niveau `ExprCtx<'f>` — utile mais **pas prioritaire** pour la consolidation.
- **`EmitState`** (codegen) : **déjà splitté** en `BindingState` + `ScopeStacks` + `DenseMap` (`ctx/emit_state.rs`). La roadmap §10.4 note l'exposition `pub(crate)` directe des champs (~64 sites) — chantier invasif, **faible priorité**.

### Ce qui reste pertinent

Le point #C du cahier des charges (« certaines notions méritent une classe avec état dans `self` + appels chaînés ») est **déjà bien appliqué** (`SemaPipeline`, `ProgramCodegen`, `EmitState`). La seule opportunité nette : le **walker** (A.2) — transformer les collecteurs hand-rolled en *structs-visiteurs* à appels chaînés est exactement cette idée appliquée à la descente.

---

## A.6 — Trous de couverture des watchdogs

Le garde-fou `tools/check_no_manual_full_hir_walk.sh` est excellent **mais a deux angles morts** :

1. **Périmètre** : il ne scanne que `hir_passes/`, `hir_checks/`, `hir_analyses/`. Il **ignore `hir_builder/`** — où vivent justement `null_propagate.rs`, `bounds/propagate.rs`, `bounds/infer.rs` (walks complets non vérifiés).
2. **Type de nœud** : il ne détecte que les walks de **statements** (≥ 4 variantes de boucle). Les walks d'**expressions** réécrits à la main passent au travers (cf. `nonneg.rs::collect_expr`, 60 arms).

### Recommandation

- Ajouter `crates/axle_sema/src/hir_builder` au `SCAN_DIRS`.
- Ajouter une heuristique « walk d'expression » : un `match *.kind` couvrant ≥ 4 variantes binaires **et** ≥ 1 variante de chaque autre famille = signature d'un squelette d'expr, à rejeter hors `impl HirVisit*` / délégation `walk_hir_expr*`.
- Une fois A.2 fait, **retirer** les entrées d'allowlist devenues injustifiées (`nonneg.rs`).

---

## A.7 — Dette diverse & micro-simplifications

| # | Lieu | Constat | Action |
|---|---|---|---|
| A.7.1 | `codegen/.../expr/dispatcher.rs:120` | `RangeBinary` fait un `match &expr.ty { Range(e) => …, _ => Err }` **inline** dans le dispatcher | Extraire `HirType::range_elem(&self) -> Option<&HirType>` dans `axle_hir`, appeler `expr.ty.range_elem().ok_or(...)` |
| A.7.2 | `axle_diagnostics::code::ErrorCode` vs `axle_sema::error::code::ErrorCode` | **Deux enums `ErrorCode`** coexistent (roadmap §17) | Décision de consolidation : un seul enum SSOT |
| A.7.3 | `predicates.rs` | `is_read_only_expr` / `is_pure_arith_leaf` / `trivial_leaf_children` re-énumèrent chacun les 66 variantes | Les exprimer via le **classifieur de familles** (C.1) → 1 seul match SSOT |
| A.7.4 | Commentaires périmés (roadmap §0.2) | `config.rs:3`, `post_call_check.rs:135`, refs `E0292`/`E0706` mortes | Passe mécanique de nettoyage (CONV-031) |
| A.7.5 | `hir_passes/uninit_alloc.rs` (515 l.) | Seul fichier réellement > 450 prod (roadmap §10.1) | Extraire la boucle de pattern-match dans `uninit_alloc/loop_overwrite_match.rs` |

> **Note sur les `if let … else` / `match {}` superflus** (point du cahier des charges) : la base est déjà très propre de ce côté (les `as_int_literal`/`as_local` existent). Les micro-simplifications restantes sont surtout les **3 prédicats de A.7.3** et le **match inline A.7.1** — toutes résorbées par la couche de familles de la PARTIE C.

---

# PARTIE B — Bugs latents & prévention

> Rappel du cahier des charges : *« il reste à coup sûr des bugs dans sema et codegen, anticipe-les pour qu'ils ne surviennent pas »* et *« aucune merde mémoire / pointeurs »*. La codebase n'a **aucun bug flagrant** (pas d'unwrap, pas de panic). Les risques ci-dessous sont **latents** : ils ne se déclenchent pas aujourd'hui mais le feront sous une modification future. Pour chacun : la **barrière** qui empêche la régression.

## B.1 — Drift sema ↔ codegen (le risque #1 du contrat fondateur)

**Mécanisme** : codegen lit des champs *stampés* par sema (CONV-001). Si une passe sema cesse de stamper un champ (ou stampe la mauvaise valeur), codegen produit un binaire **silencieusement faux** — pas de diagnostic.

**Surfaces concrètes** :
- `HirAllocStrategy` (alloc tier) : codegen dispatche dessus (`alloc/*.rs`) sans re-dériver. Si `alloc_routing` ne tourne pas, le tier est faux.
- `idx_signedness`, `load_attrs`, `abi_attrs`, `effect.tail_position` : tous lus sans re-calcul.

**Barrière existante** : `HirProgram::analyses_run` + `assert_analyses_ran` (debug) — chaque passe flippe son bit, l'assert vérifie avant codegen. ✅ **Bonne barrière.**

**Renforcement recommandé** :
1. Étendre `assert_analyses_ran` pour qu'il vérifie aussi que **chaque nœud alloc-shaped** porte une `HirAllocStrategy` ≠ défaut (pas seulement que la passe a tourné).
2. Côté codegen, les stubs `internal_err` (`expr/stubs.rs` : `Lambda`, `AsyncBlock`) sont la bonne défense — **garder ce pattern** pour toute variante « sema doit rejeter ». Ne jamais remplacer un `internal_err` par un `unreachable!`.

## B.2 — Mémoire : teardown des tableaux heap (soundness-critical, OUVERT)

**Source** : roadmap §3.2 « Heap array-local teardown — OPEN, soundness-critical ». `promote_array_size` réécrit **tout** array-local heap en `HeapOwned<T>`, donc `drop_insertion` ne matche plus `is_heap_array` → **tous les array-locals heap fuient** (libc *et* huge). Deux complications : deux layouts (`ArrayRepeat` sans header vs `MallocArray` avec header 16 o), et l'ordre de tier (`HirAllocStrategy` stampé en phase 5, *après* `drop_insertion` en phase 3).

**Pourquoi c'est dans ce rapport** : c'est exactement « une merde mémoire ». La consolidation **prépare le terrain** :
- La barrière anti-double-free existe déjà : `cargo test -p axle_cli --test integration` (un double-free = exit `None`/SIGSEGV).
- **Recommandation de prévention** : avant de toucher au teardown, exposer `__axle_runtime_huge_free(base, size)` (constante ABI manquante, self-route munmap vs free) — **libérer un buffer mmap huge avec `libc::free` est un UB de mismatch de désallocateur**. Tant que la constante n'existe pas, la passe ne *peut pas* être écrite correctement : c'est un garde-fou structurel.

## B.3 — Mémoire : exception throw dans `spawn` (OUVERT, cross-crate)

**Source** : roadmap §2. Un `throw` dans une fonction `spawn`-ée est **avalé** sur le thread worker (slot d'exception thread-local meurt avec le thread ; le thunk n'émet pas de poll `axle_has_exception`). Correction **impossible côté codegen seul** (pas de canal worker→joiner). Fix = 3 morceaux cross-crate (runtime capture + re-stash + thunk inchangé).

**Prévention** : ne pas tenter un patch codegen-only (il masquerait le problème sans le résoudre). Le garde-fou est un sample `compile_pass` « `spawn f()` où `f` throw, `await`-é dans `try/catch` » — à ajouter **avant** la correction comme oracle.

## B.4 — Const-folding : largeur d'évaluation intermédiaire (à vérifier)

**Constat** : `int_eval/mod.rs` évalue **tout en `i64`** avec `checked_*` (overflow → `None` → skip fold ✅, div/mod par 0 gardés ✅). C'est **correct** pour le débordement du résultat final (vérifié contre `fits()` au site du binding).

**Risque latent** : une sous-expression d'un arbre `i8` (ex. `(i8)100 + (i8)100`) est évaluée à `200` en `i64` (pas d'overflow i64), alors que le runtime en `i8` *wrappe* à `-56`. Si Axle ne promeut pas implicitement les sous-expressions arithmétiques en largeur supérieure, le fold **change la sémantique**.

**Action** : confirmer la règle de promotion d'Axle. Si pas de promotion, le `checked_*` doit se faire **à la largeur du type du nœud**, pas en `i64`. Sinon, documenter explicitement que la promotion i64 est la sémantique voulue. C'est le seul risque de *miscompile par optimisation* que j'ai identifié hors roadmap.

## B.5 — Soundness des peephole d'égalité (vérifié — OK, à préserver)

`peephole.rs` : `x == x → true`, `x != x → false` sont **correctement gardés** non-float (NaN rend `x == x` faux) **et** pure-leaf. `c ? x : x → x` est gardé `c` pur. ✅ Sound aujourd'hui.

**Prévention** : ces gardes reposent sur `same_pure_leaf` / `is_pure_leaf` (predicates.rs). Si on refactore ces prédicats (A.7.3 / C.1), **conserver les tests `compile_pass/optimize/*`** qui pinnent ces folds — ils sont l'oracle de non-régression.

## B.6 — Récapitulatif des barrières à NE PAS retirer

| Barrière | Rôle | Si retirée |
|---|---|---|
| `analyses_run` + `assert_analyses_ran` | Une passe non exécutée = panic debug | Drift silencieux codegen |
| anti-double-free corpus (`--test integration`) | Double-free = SIGSEGV visible | UAF en prod |
| `tests/invariants.rs` (23) | Ordre des passes | Miscompile par réordonnancement |
| dispatchers exhaustifs (CONV-003) | Variante non gérée = erreur compile | Bug runtime silencieux |
| `wildcard_enum_match_arm = deny` | Force la décision sur nouvelle variante | Prédicat obsolète silencieux |
| `for_lsp()` désactive `inline_trivial` | Hover sur identifiants inlinés | Régression LSP |

---

# PARTIE C — Refonte architecturale (réponse au problème **urgent**)

> Objectif : permettre des **« match intelligents sur des familles d'expressions »** au lieu de matcher les 66 variantes — **sans** casser les dispatchers exhaustifs (le filet de sécurité) ni violer CONV-002/003.

## C.0 — Le dilemme de conception

Le cahier des charges demande littéralement « créer divers types ou extends HirExp ». En Rust, « extends » se traduit en **sous-enums imbriqués**. Mais un big-bang de restructuration touche **1311 + 222 sites** + tous les dispatchers + les deux walkers. C'est :
- Le plus **fidèle** à la demande (« familles » réelles),
- Le plus **risqué** et **coûteux** pour une phase « on consolide, pas de feature ».

**Recommandation honnête** : ne **pas** big-banger. Livrer d'abord une **couche de familles additive** (C.1) qui donne 90 % de l'ergonomie pour 10 % du risque, puis garder le sous-enum (C.2) comme **étoile polaire** stagée. La couche additive est *iso-comportementale* (zéro changement de génération de code).

```
   COÛT / RISQUE                          BÉNÉFICE ERGONOMIQUE
   ┌────────────────────────┐
   │ C.1 couche familles    │  faible    │ ████████░░  ~90 %   │  ← FAIRE D'ABORD
   │ (additif, iso-comport.) │            │                    │
   ├────────────────────────┤            │                    │
   │ C.2 sous-enums          │  ÉLEVÉ     │ ██████████  100 %   │  ← étoile polaire,
   │ (1500+ sites)           │            │                    │     stagé, optionnel
   └────────────────────────┘
```

## C.1 — Couche de familles (RECOMMANDÉE — additive, faible risque)

Trois briques, toutes dans `crates/axle_hir/src/expr/`, **sans toucher** à l'enum `HirExprKind` :

### Brique 1 — Le classifieur de familles (`family.rs`, SSOT)

```rust
// crates/axle_hir/src/expr/family.rs
/// Famille sémantique d'une expression. Source unique de vérité
/// pour "à quelle catégorie appartient cette variante".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExprFamily {
    Literal,       // Int/Float/Bool/Char/String/Null
    Place,         // Local/Param/Global/Field/SafeField/Index/ScopedPath/This/TupleAccess
    Operator,      // Arith/Cmp/Logic/Bit/Range/Unary/StringConcat
    Call,          // Call
    Alloc,         // Stack/Arena/Heap/Shared/MallocArray/ArrayRepeat
    Aggregate,     // StructInit/ArrayInit/TupleInit/EnumCtor
    ControlFlow,   // Block/If/Ternary/Match/NullCoalesce
    Mutation,      // Assign/Compound/IncDec
    MemoryOp,      // Deref/AddrOf
    RcOp,          // RefcountInc/Dec/ShareOwned/TryUnwrap/Downgrade/Upgrade/WeakDec
    Cast,          // Cast/TypeCheck
    Concurrency,   // Spawn/AsyncBlock/Await/TaskIsAlive/FutureIsDone/AwaitTimeout/CoroCreate
    Lambda,        // Lambda
    Error,         // Error
}

impl HirExprKind {
    /// LE seul match exhaustif "variante → famille" de la codebase.
    /// Le lint `wildcard_enum_match_arm = deny` force la classification
    /// de toute nouvelle variante ICI, et nulle part ailleurs.
    pub fn family(&self) -> ExprFamily { /* match exhaustif unique */ }
}
```

**Effet** : un pass qui route par catégorie écrit `match e.kind.family() { ExprFamily::Operator => …, _ => … }` — un `_` est ici **légitime** (le set de familles est petit, stable, et fermé). Les 13 fichiers qui re-matchent les binaires se simplifient.

### Brique 2 — Les vues empruntées (`views.rs`, pour les familles co-matchées)

Pour les familles dont les variantes **partagent une forme**, exposer une vue qui unifie l'accès :

```rust
// crates/axle_hir/src/expr/views.rs
/// Vue unifiée d'une expression binaire, quelle que soit sa sous-famille.
pub struct BinaryView<'e> { pub family: BinaryFamily, pub lhs: &'e HirExpr, pub rhs: &'e HirExpr }
pub enum BinaryFamily { Arith(ArithOp), Cmp(CmpOp), Logic(LogicOp), Bit(BitOp), Range }

impl HirExpr {
    /// `Some` ssi `self` est Arith/Cmp/Logic/Bit/Range — accès lhs/rhs unifié.
    pub fn as_binary(&self) -> Option<BinaryView<'_>> { /* 5 arms → 1 vue */ }
    /// L'opérande unique des wrappers mono-opérande (Deref/AddrOf/RcOp/Spawn/Cast/...).
    pub fn single_operand(&self) -> Option<&HirExpr> { … }
    /// L'`HirAllocation` partagé par Stack/Heap/Shared (et Arena via variante sœur).
    pub fn as_allocation(&self) -> Option<&HirAllocation> { … }
}
```

**Effet** : `nonneg.rs::collect_expr`, `bounds/infer.rs`, etc. font `if let Some(b) = e.as_binary() { descend(b.lhs); descend(b.rhs); }` — **un** arm au lieu de **cinq**.

### Brique 3 — L'accesseur d'opérandes générique (le tueur de duplication)

```rust
impl HirExpr {
    /// Tous les sous-HirExpr directs de `self`, dans l'ordre d'évaluation.
    /// C'est EXACTEMENT ce dont un walk a besoin : il rend les ~10
    /// squelettes hand-rolled (A.2) inutiles.
    pub fn child_exprs(&self) -> ChildExprs<'_> { … }      // itérateur, pas d'alloc
    pub fn child_exprs_mut(&mut self) -> ChildExprsMut<'_> { … }
}
```

> **Combiné à A.2** (migration sur `HirVisit`), `child_exprs` est la pièce qui fait que *plus jamais* une passe ne réécrit la descente.

### Tableau : familles `HirExprKind` (la taxonomie)

```
 FAMILLE        VARIANTES                                           FORME PARTAGÉE
 ─────────────  ──────────────────────────────────────────────     ─────────────────
 Literal        Int Float Bool Char String Null                     feuille (ty porte tout)
 Place          Local Param Global This ScopedPath                  feuille / receveur
                Field SafeField Index TupleAccess                   receveur + clé
 Operator       Arith Cmp Logic Bit Range                           {op, lhs, rhs}  ◄── 13× dupliqué
                Unary                                               {op, operand}
                StringConcat                                        parts[]
 Call           Call                                                target + args[]
 Alloc          Stack Arena Heap Shared                             HirAllocation
                MallocArray ArrayRepeat                             count/elem
 Aggregate      StructInit ArrayInit TupleInit EnumCtor             champs[]/elems[]
 ControlFlow    Block If Ternary Match NullCoalesce                 cond + branches
 Mutation       Assign Compound IncDec                              lvalue + value     ◄── lvalue_write_target()
 MemoryOp       Deref AddrOf                                        operand
 RcOp           RefcountInc/Dec ShareOwned TryUnwrap                operand (compiler-inserted)
                Downgrade UpgradeWeak WeakDec
 Cast           Cast TypeCheck                                      expr + type
 Concurrency    Spawn AsyncBlock Await TaskIsAlive                  future/operand
                FutureIsDone AwaitTimeout CoroCreate
 Lambda         Lambda                                              id (codegen reject)
 Error          Error                                               — (internal_err)
```

### Idem côté `HirStmtKind` (la famille teardown vaut le coup)

```
 FAMILLE        VARIANTES                                           NOTE
 ─────────────  ──────────────────────────────────────────────     ─────────────────
 Decl           VariableDecl NestedItem
 Value          Expression
 Terminator     Return Break Continue Throw SuperCall
 Conditional    If
 Loop           While DoWhile ForLoop ForOf
 Scope          TryCatch TryResources Synchronized Defer Block
 Teardown       Free FreeArray StringFree MutexDestroy             ◄── 8 variantes,
                StackDtor DropOwnedObject DropEnumPayload DropArray     toutes {ptr} compiler-inserted,
                                                                        traitées À L'IDENTIQUE par
                                                                        nonneg/escape/etc.
 ArrayBulk      ArrayFill ArrayCopy
 Error          Error
```

La famille **Teardown** (8 variantes, toutes `{ptr, …}` insérées par le compilateur) est traitée *identiquement* (`collect_expr(ptr)`) par plusieurs passes → une vue `stmt.teardown_ptr() -> Option<&HirExpr>` supprime 8 arms répétés à chaque site.

## C.2 — Sous-enums (étoile polaire — gros chantier stagé, optionnel)

La forme cible « fidèle à extends », si un jour le budget le permet :

```rust
pub enum HirExprKind {
    Literal(HirLiteral),       // enum interne {Int, Float, Bool, Char, String, Null}
    Place(HirPlace),           // {Local, Param, Global, Field, Index, ...}
    Operator(HirOperator),     // {Binary(HirBinary), Unary, StringConcat}
    Call(HirCallExpr),
    Alloc(HirAlloc),
    Aggregate(HirAggregate),
    ControlFlow(HirControlFlow),
    Mutation(HirMutation),
    MemoryOp(HirMemoryOp),
    Rc(HirRcOp),
    Cast(HirCast),
    Concurrency(HirConcurrency),
    Lambda(LambdaId),
    Error,
}
```

**Pourquoi le différer** :
- Touche les **1533 sites** `HirExprKind::` + les 2 walkers + les dispatchers.
- Les dispatchers deviennent à **deux niveaux** (famille puis variante) — plus lisibles mais c'est une réécriture.
- **Aucun gain de génération de code** : c'est une réorganisation pure.

**Plan de migration si entrepris** (par familles indépendantes, une PR chacune, sous le corpus anti-régression) : commencer par les familles **fermées et homogènes** (`Literal`, `Alloc`, `Rc`) qui ont le moins de sites, finir par `Place` / `ControlFlow`. Chaque PR garde les 23 invariants + le corpus verts.

## C.3 — Schéma : architecture HIR cible (couche de familles)

```
                         ┌───────────────────────────────────────────┐
                         │           axle_hir (L1, pur)               │
                         │                                            │
                         │   HirExprKind  (enum plat, 66 variantes)   │   ◄ INCHANGÉ
                         │        │                                   │     (dispatchers
                         │        │ classé par                        │      exhaustifs
                         │        ▼                                   │      préservés)
                         │   ┌──────────────┐                         │
                         │   │ family.rs    │  fn family()->ExprFamily│   ◄ SSOT classification
                         │   │ (SSOT)       │  (1 seul match exhaustif)│
                         │   └──────┬───────┘                         │
                         │          │                                 │
                         │   ┌──────▼───────┐   ┌──────────────────┐  │
                         │   │ views.rs     │   │ visitor/         │  │
                         │   │ as_binary()  │   │ walk_hir_expr    │  │   ◄ descente unique
                         │   │ single_oper()│   │ child_exprs()    │  │     (A.2/A.3)
                         │   │ teardown_ptr │   │ (généré par macro)│  │
                         │   └──────┬───────┘   └────────┬─────────┘  │
                         └──────────┼──────────────────┼─────────────┘
                                    │                   │
              ┌─────────────────────┼───────────────────┼─────────────────────┐
              │  CONSOMMATEURS       ▼                   ▼                      │
              │                                                                │
              │  axle_sema           axle_sema           axle_codegen          │
              │  hir_passes/*        hir_analyses/*      expr/dispatcher.rs    │
              │  hir_checks/*                                                  │
              │                                                                │
              │  AVANT : match 60 arms à la main                               │
              │  APRÈS : impl HirVisit + override(famille) + délègue descente  │
              └────────────────────────────────────────────────────────────────┘

   LÉGENDE :  ──►  "fournit à"        SSOT = Single Source Of Truth
              ┌─┐  module / fichier   INCHANGÉ = aucune modif de l'existant
```

## C.4 — Comment chaque exigence du cahier des charges est satisfaite

| Exigence | Réponse |
|---|---|
| « match intelligents sur des familles » | `family()` + vues (`as_binary`, `single_operand`, `teardown_ptr`) |
| « pas remplacer par `_` » sur les dispatchers | Dispatchers exhaustifs **inchangés** ; le `_` n'est permis que sur le **petit** enum `ExprFamily` |
| « optimiser plus facilement le HIR » | Nouvelle passe = `impl HirVisitMut` + override d'**une** famille, descente déléguée |
| « détecter massivement les doublons → helpers » | `child_exprs`, `as_binary`, `teardown_ptr`, `range_elem` (PARTIE F) |
| « notions méritant une classe » | Collecteurs hand-rolled → structs-visiteurs à appels chaînés |
| « pas de feature, on consolide » | C.1 est **iso-comportemental** (0 changement de codegen) |

---

# PARTIE D — Plan algorithmique (arbre d'appel complet)

> Objectif du cahier des charges : *« un arbre d'appel complet, avec de bonnes fonctions bien nommées sémantiquement, en faisant en sorte que chaque cas puisse être traité, afin de ne jamais donner place à l'imprévu »*.
>
> Les noms ci-dessous reprennent l'existant quand il est déjà bon (`SemaPipeline::run`, `lower_expr`, …) et proposent les ajouts (préfixés `▲ NOUVEAU`). La **garantie d'exhaustivité** (« chaque cas traité ») est assurée à 3 endroits, détaillés en [D.4](#d4--garantie-dexhaustivité--jamais-dimprévu).

## D.1 — Pipeline `sema` : AST → HIR (arbre d'appel cible)

```
analyze_with_opts(program, opts)                         [entrée publique — INCHANGÉ]
└── SemaPipeline::run(self)                              [orchestrate.rs — ordre des phases]
    │
    ├─ PHASE 1 · NOMS  ───────────────────────────────────────────────
    │  lower_all_crates()
    │  └── pour chaque crate (dépendance d'abord) :
    │      ├── synthesize_prelude / imports / user_class_bases
    │      ├── register_names()
    │      │   ├── preregister_ids()              (TypeId/FunctionId)
    │      │   ├── preregister_signatures()
    │      │   └── preregister_field_layouts()    (layout aplati base-first)
    │      └── lower_bodies()                     (AST→HIR récursif, voir D.1.1)
    │  freeze()                                   (tables write-once gelées — CONV-027)
    │
    ├─ [gate] errors.is_empty() ? sinon → sort_errors + Err
    │
    ├─ PHASE 2 · SYNTHÈSE  ───────────────────────────────────────────
    │  synthesize_destructors()                   (synth_dtor : dtor par classe à champs heap)
    │
    ├─ PHASE 3 · PRE-CHECK TRANSFORMS  ───────────────────────────────
    │  run_pre_check()  ▲ ORDRE DÉCLARATIF (A.4)
    │  └── hir_passes::pipeline::run_pre_check(program, cfg)
    │      ├── const_fold        (int_eval::try_eval — checked_*, div0 gardé)
    │      ├── peephole          [HirVisitMut ✅]
    │      ├── strength_reduce   [HirVisitMut ✅]
    │      ├── abs_idiom / array_idioms
    │      ├── escape::{collect, promote}   (stack/arena promotion)
    │      ├── inline_trivial    [HirVisitMut ✅ — désactivé en for_lsp]
    │      ├── self_tail_call    (récursion terminale → boucle)
    │      ├── licm / cse / dce
    │      ├── uninit_alloc / monotonic_break
    │      ├── auto_vectorize    [▲ migrer emit.rs sur HirVisit — A.2]
    │      └── slot_class
    │
    ├─ returns_owned_string::compute()            (avant materialize-temps + ffi)
    ├─ materialize_temps::run()                   (hoist temporaires owned-string)
    │
    ├─ PHASE 4 · BLOCKING CHECKS  ────────────────────────────────────
    │  run_blocking_checks()  [checks_run.rs — DÉJÀ déclaratif + assert topo ✅]
    │  └── CheckRegistry (ordre = donnée vérifiée) :
    │      ├── ownership::check          (consume/borrow, lattice flow)
    │      ├── exception_check           (checked/unchecked, throws)
    │      ├── return_type / flow::{reachable, non_bool_cond}
    │      ├── double_await / range_check / closeable_check
    │      ├── abstract_methods (E0023/24/25) / main_present / unsupported_features
    │      └── [interleaved] refcount_balance · drop_insertion · return_widening
    │
    ├─ run_ffi_string_ownership()                 (MUST précéder lower_async — A.4 arête)
    ├─ lower_async()                              (async_lowering : coroutine state machines)
    │
    ├─ PHASE 5 · POST-CHECK TRANSFORMS  ──────────────────────────────
    │  run_post_check()                           (passes dépendant des checks)
    │
    ├─ PHASE 6 · ANALYSES (stamps read-only)  ────────────────────────
    │  run_analyses()
    │  └── hir_analyses::run_all(program)         [chaque passe flippe analyses_run]
    │      ├── may_throw · tail_call · call_effects · purity · termination
    │      ├── arena_usage · ctor_init · loop_shape · main_signature
    │      ├── param_abi_attrs · load_abi_attrs · inline_decision
    │      ├── ffi_string_ownership · subclass_closure
    │      ├── alloc_routing      (▲ HirAllocStrategy — barrière B.1 renforcée)
    │      ├── index_signedness  [▲ migrer nonneg.rs sur HirVisit — A.2]
    │      ├── loop_unroll · loop_arena_scope
    │      └── …
    │
    ├─ assert_invariants()                        [debug : assert_analyses_ran — B.1]
    └─ [gate] errors.is_empty() ? Ok(program) : sort_errors + Err
```

### D.1.1 — Le cœur récursif : `lower_bodies` → `lower_expr` (dispatch par famille proposé)

L'AST→HIR par expression. Aujourd'hui un grand match ; cible avec **dispatch par famille** pour rester < 40 lignes/fonction (CONV-017) :

```
lower_declaration(ctx, decl)
└── lower_function_body(ctx, fn)
    └── lower_block(ctx, block)
        ├── lower_stmt(ctx, stmt)          [dispatch HirStmtKind — exhaustif]
        │   └── route par famille → lower_decl_stmt / lower_loop_stmt /
        │                            lower_scope_stmt / lower_terminator / …
        └── lower_expr(ctx, expr) -> HirExpr   [dispatch HirExprKind — exhaustif]
            │  ▲ NOUVEAU : routeur de 1er niveau par ExprFamily
            ├── ExprFamily::Literal     → lower_literal_expr
            ├── ExprFamily::Place       → lower_place_expr   (Local/Param/Field/Index/…)
            ├── ExprFamily::Operator    → lower_operator_expr (→ as_binary unifie 5 cas)
            ├── ExprFamily::Call        → lower_call_expr
            ├── ExprFamily::Alloc       → lower_alloc_expr
            ├── ExprFamily::Aggregate   → lower_aggregate_expr
            ├── ExprFamily::ControlFlow → lower_control_expr
            ├── ExprFamily::Mutation    → lower_mutation_expr
            ├── ExprFamily::MemoryOp    → lower_memory_expr
            ├── ExprFamily::Rc          → lower_rc_expr        (compiler-inserted)
            ├── ExprFamily::Cast        → lower_cast_expr
            ├── ExprFamily::Concurrency → lower_concurrency_expr
            ├── ExprFamily::Lambda      → lower_lambda_expr
            └── ExprFamily::Error       → propagate_error_node
```

> Le **routeur de famille** est lui-même exhaustif (petit match sur `ExprFamily`), et chaque `lower_*_family` est exhaustif sur **ses** variantes uniquement. Aucune variante ne peut être oubliée : si on en ajoute une, `family()` casse à la compilation (D.4 §1) **et** le `lower_*` de sa famille casse (D.4 §2).

## D.2 — Pipeline `codegen` : HIR → LLVM IR (3 passes — arbre d'appel)

```
Compiler::compile_hir_to_binary(hir, out)               [entrée — emit.rs]
└── compile_hir_to_module(hir)                          [hir_codegen/mod.rs — 3 passes]
    │
    ├─ PASSE 1 · TYPES  ──────────────────────────────────────────────
    │  decl_types(mcg, hir)                    (struct LLVM par type user)
    │
    ├─ PASSE 2 · SIGNATURES  ─────────────────────────────────────────
    │  declare_functions(mcg, hir)             (signature LLVM par HirFunction)
    │  └── effective_return_type / function_type (Cow, pas de clone)
    │  freeze()                                (ModuleCg.functions gelé — CONV-027)
    │
    ├─ PASSE 3 · CORPS  ──────────────────────────────────────────────
    │  emit_function_bodies(cg, hir)
    │  └── pour chaque fn : emit_body(cg, fn)
    │      └── lower_block(cg, block)
    │          ├── stmt::dispatcher::lower(cg, stmt)   [match HirStmtKind — EXHAUSTIF]
    │          │   └── lower_if / lower_while / lower_return / lower_try_catch /
    │          │       lower_free / lower_drop_* / …    (1 lowerer par variante)
    │          │
    │          └── expr::dispatcher::lower(cg, expr) -> BasicValueEnum
    │              [match HirExprKind — EXHAUSTIF, finit par Error => internal_err]
    │              ├── leaves::literals::lower_{int,float,bool,char}
    │              ├── leaves::{locals,globals,string_literal}
    │              ├── ops::{arith,cmp,bit,unary} · logic::logic
    │              ├── calls::lower_call          (target résolu par sema)
    │              ├── assignment::{assign,compound,inc_dec,addr_of,deref}
    │              ├── control::{lower_diamond,block_expr,null_coalesce}
    │              ├── casts::lower · rtti::type_check
    │              ├── aggregates::{tuple,array,struct,enum_ctor,this,scoped_path}
    │              ├── mem::{field,safe_field,index,struct_init,malloc_array}
    │              ├── allocation::{heap,stack,arena,shared}_alloc
    │              │     └─ dispatch sur HirAllocStrategy stampé (CONV-001, B.1)
    │              ├── refcount::{inc,dec} · transitions::{share_owned,try_unwrap,
    │              │                                       downgrade,upgrade,weak_dec}
    │              ├── range_value::range_binary  [▲ via expr.ty.range_elem() — A.7.1]
    │              ├── strings::string_concat
    │              ├── concurrency::{spawn,await,coro_create,task_is_alive,…}
    │              ├── match_expr::match_expr
    │              └── stubs::{lambda,async_block} => internal_err   [sema doit rejeter]
    │
    └─ prepare_user_module → run_passes(default<O…>) → emit object → lld
```

> **Invariant codegen préservé** : aucun lowerer ne ré-dérive un fait (CONV-001). Tout `match &x.kind` reste confiné au dispatcher (CONV-002), tout `match &ty` restant est du **type-mapping** (fonction totale pure de `HirType`, pas une décision concurrente de sema).

## D.3 — Le walk générique (sema) : la brique anti-duplication

Tout pass d'analyse/transform qui parcourt le HIR suit **un** patron :

```
impl HirVisit (lecture)  /  HirVisitMut (réécriture)  pour MaPasse {
    fn visit_expr(&mut self, e: &HirExpr) {
        // 1. logique SPÉCIFIQUE à la passe sur les familles qui m'intéressent
        if let Some(bin) = e.as_binary() { … }            // famille, pas 5 variantes
        if let Some(lv)  = e.lvalue_write_target() { … }  // helper existant
        // 2. descente DÉLÉGUÉE — jamais réécrite
        walk_hir_expr(self, e);          // (ou child_exprs() pour un contrôle fin)
    }
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let Some(ptr) = s.teardown_ptr() { … }         // 8 variantes Teardown → 1
        walk_hir_stmt(self, s);
    }
}
```

```
   ┌──────────────┐   override 2-3 hooks    ┌────────────────────────┐
   │  MaPasse     │ ─────────────────────►  │ HirVisit (central)     │
   │  (struct =   │                         │ walk_hir_expr/stmt     │
   │   l'état)    │ ◄───── descente ──────  │ = SEULE vérité descente │
   └──────────────┘                         └────────────────────────┘
```

## D.4 — Garantie d'exhaustivité (« jamais d'imprévu »)

Trois filets **superposés** garantissent qu'aucun cas n'échappe au traitement :

```
   NOUVELLE VARIANTE HirExprKind ajoutée
            │
            ├─►  FILET 1 : family() ne compile plus
            │             (match exhaustif SSOT — wildcard interdit)
            │
            ├─►  FILET 2 : le lower_<famille> de sema ne compile plus
            │             ET expr::dispatcher (codegen) ne compile plus
            │             (CONV-003 : dispatchers exhaustifs)
            │
            ├─►  FILET 3 : walk_hir_expr + walk_hir_expr_mut ne compilent plus
            │             (descente exhaustive — A.3)
            │
            └─►  FILET 4 (debug runtime) : assert_analyses_ran si une
                          passe censée stamper ne tourne pas (B.1)

   → Impossible d'ajouter une variante sans être forcé de la classer,
     de l'abaisser (sema + codegen), de la descendre, et de la stamper.
     C'est le "jamais d'imprévu" demandé, garanti par le compilateur.
```

| Cas potentiellement imprévu | Traité par |
|---|---|
| Variante d'expr non gérée en codegen | Dispatcher exhaustif (compile error) |
| Variante non classée en famille | `family()` SSOT (compile error) |
| Variante non descendue par un walk | `walk_hir_expr`/`_mut` exhaustifs (compile error) |
| Passe d'analyse oubliée avant codegen | `assert_analyses_ran` (panic debug) |
| Champ stampé manquant (alloc tier) | `HirAllocStrategy` ≠ défaut vérifié (B.1 renforcé) |
| Double-free introduit par une passe mémoire | Corpus `--test integration` (SIGSEGV visible) |
| Réordonnancement de passe cassant | `tests/invariants.rs` (23) + ordre déclaratif (A.4) |

---

# PARTIE E — Découpage fichiers / dossiers cible

> Cahier des charges : *« chaque thématique splittée correctement, fichiers pas trop longs, bien nommer fichiers/dossiers, ranger en sous-dossiers thématique-action, ne pas tout mettre en vrac »*.
>
> **État réel** : le découpage par **taxonomie du langage** (et non par type Rust) est **déjà appliqué et excellent** (CONV-018). `codegen/hir_codegen/{ops,mem,aggregates,alloc,loops,exceptions,concurrency}/`, `sema/{hir_builder,hir_checks,hir_passes,hir_analyses}/`. Aucun fichier > 450 lignes de production. Les recommandations ci-dessous sont donc **ciblées**, pas une refonte.

## E.1 — Ajouts liés à la couche de familles (PARTIE C)

```
crates/axle_hir/src/expr/
├── mod.rs              [INCHANGÉ — l'enum reste ici]
├── payloads.rs         [INCHANGÉ]
├── predicates.rs       [allégé — les 3 prédicats lourds délèguent à family.rs]
├── family.rs           ▲ NOUVEAU  — ExprFamily + fn family() (SSOT classification)
├── views.rs            ▲ NOUVEAU  — BinaryView, as_binary, single_operand, as_allocation
└── child.rs            ▲ NOUVEAU  — child_exprs() / child_exprs_mut() (itérateurs descente)

crates/axle_hir/src/stmt/
├── mod.rs              [INCHANGÉ]
├── family.rs           ▲ NOUVEAU  — StmtFamily + teardown_ptr() (8 variantes → 1 vue)

crates/axle_hir/src/visitor/
├── visit.rs            [côté & — reste la description maîtresse]
├── visit_mut.rs        [▲ généré par macro depuis visit.rs — A.3]
└── descent_macro.rs    ▲ NOUVEAU  — hir_descent! { … } (génère les 2 walkers)
```

## E.2 — Re-clustering codegen (roadmap §10.2, faible priorité)

```
codegen/src/hir_codegen/
├── lowering_helpers/   ▲ regrouper simd.rs, slot.rs, spill.rs, array_storage.rs,
│                          termination.rs, exit.rs  (aujourd'hui à plat dans hir_codegen/)
├── optimization/
│   ├── annotations/    ▲ scinder optimization/ en {annotations, attrs, metadata}
│   ├── attrs/
│   └── metadata/
└── ctx/
    ├── attr/ → optimization/attrs/    ▲ déplacer (attr/ n'est pas un carrier)
    └── [ne garder que les carriers : EmitState, ModuleCg, ProgramCodegen, EmitFnCtx]
```

## E.3 — Split du seul fichier réellement trop long

```
sema/src/hir_passes/uninit_alloc.rs   (515 l. — seul > 450 prod, roadmap §10.1)
└── uninit_alloc/
    ├── mod.rs                 (orchestration de la passe)
    └── loop_overwrite_match.rs ▲ extraire la boucle de pattern-match
```

## E.4 — Centralisation des constantes hardcodées (cahier des charges)

> *« toutes les choses hardcodées (erreurs, noms d'env, seuils) doivent être dans des constantes centralisées (ex: errors.rs) »*. La base est **déjà très avancée** : `axle_common::abi::*` (symboles ABI), `axle_common::limits::*` (seuils), `error::msg::*` (messages), `labels::*` (labels LLVM). Reliquats listés par la roadmap :

| Constante encore en dur | Destination | Réf |
|---|---|---|
| Seuil memset 32 o (`loops/idiom.rs`) | `axle_common::limits` | §10.6 |
| Taille chunk arène 64 KiB (`runtime/arena.rs`) | constante exportée | §10.6 |
| `ARRAY_CAP_OFFSET` / header tableaux | déjà const, vérifier unicité | §3.2 |

---

# PARTIE F — Catalogue de helpers à créer (anti-duplication)

> Cahier des charges : *« détecter massivement tous les doublons et les remplacer par des helpers bien nommés »* + *« appels chaînés en doublon → helpers aux bons endroits »*.

Helpers **existants** à réutiliser systématiquement (ils sont sous-utilisés) :
`HirExpr::as_int_literal`, `HirExpr::lvalue_write_target`, `HirExpr::is_pure_leaf`, `HirLValue::as_local`, `HirCallTarget::referenceable_function_id`.

Helpers **à créer** (priorité décroissante) :

| Helper | Lieu | Remplace | Sites | Priorité |
|---|---|---|---|---|
| `HirExprKind::family()` | `hir_expr/family.rs` | classification ad-hoc | ~1300 | ★★★ |
| `HirExpr::child_exprs()` / `_mut()` | `hir_expr/child.rs` | ~10 squelettes hand-rolled | 10 fichiers | ★★★ |
| `HirExpr::as_binary()` | `hir_expr/views.rs` | 5 arms binaires répétés | 13 fichiers | ★★★ |
| `HirExpr::single_operand()` | `hir_expr/views.rs` | groupe Deref/AddrOf/Rc/Spawn | ~8 sites | ★★ |
| `HirStmt::teardown_ptr()` | `hir_stmt/family.rs` | 8 arms Teardown identiques | ~5 sites | ★★ |
| `HirType::range_elem()` | `hir_ty` | match inline dans dispatcher (A.7.1) | dispatcher | ★★ |
| `HirExpr::as_allocation()` | `hir_expr/views.rs` | Stack/Heap/Shared HirAllocation | ~6 sites | ★ |
| `numeric_promotion::promote()` | `hir/numeric_promotion.rs` | 3 copies du lattice de promotion | 3 sites | ★ (roadmap §10.6) |
| `ScopeGuard` RAII (push/pop bounds/null) | sema | pops manuels (classe de bug « pop oublié ») | plusieurs | ★ (roadmap §10.6 B2) |
| `BasicMetadataValueEnum` builder | `codegen/optimization/metadata/build.rs` | hand-build répété | plusieurs | ★ (roadmap §10.6) |

**Principe** : chaque helper a **un** `match` exhaustif (sous le lint `deny`), et **tous** les call-sites y délèguent. Une nouvelle variante = une décision, **un** endroit.

---

# PARTIE G — Plan d'exécution par étapes & garde-fous

> Ordonné par **ratio valeur / risque**. Chaque étape est **atomique** (une PR), **iso-comportementale** sauf mention, et **gated** par le même corpus.

## Garde-fous communs à CHAQUE étape (definition of done)

```
[ ] cargo test --workspace          (≈1174 tests, dont les 23 invariants)
[ ] cargo clippy --workspace -- -D warnings
[ ] cargo fmt --check
[ ] for s in tools/check_*.sh; do bash "$s"; done      (27/27)
[ ] cargo test -p axle_cli --test integration          (anti-double-free : exit 0, pas de SIGSEGV)
[ ] tests/samples/{compile_pass,compile_fail} inchangés (CONV-034)
```

## Séquencement recommandé

```
   ÉTAPE   CONTENU                                          RISQUE   ISO-COMPORT.
   ─────   ─────────────────────────────────────────────   ──────   ────────────
   1       family.rs : ExprFamily + family() (SSOT)         FAIBLE   ✅ additif
           stmt/family.rs : StmtFamily + teardown_ptr()
   ─────
   2       views.rs : as_binary / single_operand /          FAIBLE   ✅ additif
           as_allocation  +  HirType::range_elem()
   ─────
   3       child.rs : child_exprs() / child_exprs_mut()     FAIBLE   ✅ additif
   ─────
   4       Migration A.2 : null_propagate, bounds/*,        MOYEN    ✅ iso (mêmes
           auto_vectorize/emit, nonneg  →  HirVisit                  résultats)
           + retrait des entrées d'allowlist injustifiées
   ─────
   5       A.3 : macro hir_descent! ; visit_mut généré ;    MOYEN    ✅ iso
           trivial_leaf_children_mut généré
           (a minima : test d'égalité des sets de variantes)
   ─────
   6       Réécriture des 3 prédicats lourds (A.7.3) via    FAIBLE   ✅ iso
           family() ; A.7.1 (range_elem dans dispatcher)
   ─────
   7       A.6 : étendre check_no_manual_full_hir_walk      FAIBLE   ✅ (CI only)
           (scan hir_builder/ + walks d'expr)
   ─────
   8       A.4 : ordre des passes déclaratif + assert topo  MOYEN    ✅ iso
           (étendre le pattern CheckRegistry aux transforms)
   ─────
   9       A.7.5 (split uninit_alloc) + E.4 (constantes) +  FAIBLE   ✅
           E.2/E.3 re-clustering ; nettoyage commentaires
   ─────
   10      B.1 renforcé : assert_analyses_ran vérifie       FAIBLE   ✅ (debug)
           HirAllocStrategy ≠ défaut par nœud alloc
   ─────
   ★       (OPTIONNEL, gros chantier stagé) C.2 sous-enums  ÉLEVÉ    ✅ iso, par
           — une famille fermée par PR (Literal→Alloc→Rc→…)          famille
```

**Dépendances entre étapes** :

```
   1 ──► 2 ──► 3 ──► 4        (4 a besoin de child_exprs + as_binary)
   1 ──────────────► 6        (6 a besoin de family())
   3 ──────────────► 5        (5 généralise la descente)
   (7, 8, 9, 10 indépendantes — parallélisables après 1-3)
   ★ (C.2) ── ne commencer qu'après 1-6 stabilisées
```

## Ce qui est explicitement HORS périmètre (conformément à la consigne)

- ❌ Aucune nouvelle feature de langage (lambdas, enums-payload, Result<T,E>, virtual dispatch — tous en roadmap, **non touchés**).
- ❌ Aucun déplacement de décision sema→codegen (le contrat reste intact).
- ❌ Pas de big-bang C.2 (sous-enums) sans budget dédié et garde-fous verts à chaque PR.
- ✅ On **conserve** : tous les tests unitaires, tous les `compile_pass` (code Axle qui doit marcher), tous les `compile_fail` (code Axle volontairement cassé attendu `is_failed`).

---

## Annexe — Synthèse « un coup d'œil »

```
   PROBLÈME                          SÉVÉRITÉ   SOLUTION              ÉTAPE
   ───────────────────────────────   ────────   ──────────────────    ─────
   HirExprKind plat (66 variantes)   ★★★ urgent  couche familles C.1   1-2-3
   ~10 descentes réécrites main      ★★★         migration HirVisit    4
   miroirs visit/visit_mut main      ★★          macro hir_descent!    5
   3 prédicats re-énumèrent tout     ★★          via family()          6
   watchdog : angles morts           ★★          scan élargi           7
   ordre passes en commentaires      ★★          ordre déclaratif      8
   uninit_alloc 515 l. + constantes  ★           split + centralise    9
   drift alloc-tier (B.1)            ★★          assert renforcé       10
   ───────────────────────────────   ────────   ──────────────────    ─────
   Mémoire (teardown array, spawn    ★★ OUVERT   roadmap §3.2/§2 —     hors
   throw, const-fold largeur B.4)               barrières + oracles    périmètre
                                                 d'abord                consolidation
```

**Le fil rouge** : tout converge vers *un HIR plus facile à parcourir, analyser et optimiser avant LLVM* — l'objectif final du cahier des charges — en s'appuyant sur l'excellente discipline mécanique déjà en place, sans jamais la compromettre.

*Fin du rapport.*
