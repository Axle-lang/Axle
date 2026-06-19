# Correction d'architecture — `sema` / `codegen`

> **Date** : 19 juin 2026
> **Nature** : livrable structurel. Décrit l'architecture **cible** (iso-feature) après application des rapports 01–06, avec schémas ASCII, flèches, légendes.
> **Contrainte** : aucune feature, aucun changement de comportement observable. Les frontières L1–L4 et les invariants existants sont **préservés**, pas réinventés.

---

## Légende commune

```
  ┌─────┐   bloc / module                 ──▶   flux de données / dépend de
  │     │                                  ⟂    transform mutant interleavé dans un bloc de checks
  └─────┘                                  ◆     source d'autorité (single source of truth)
  [Lx]      couche d'architecture (L1..L4) ✓     invariant gardé par le compilateur / CI / test
  «read»    accès en lecture seule         ✗→✓   passe d'« implicite » à « gardé »
```

---

## 1. Vue macro — pipeline inchangé, responsabilités clarifiées

L'architecture macro est **saine** et reste identique. On ne la corrige pas, on l'**ancre**.

```
        .axle source
            │
            ▼
   [L2] axle_lexer ───▶ Vec<SpannedToken>
            │
            ▼
   [L2] axle_parser ──▶ Program (AST)            [L1] axle_ast
            │
            ▼
   ┌──────────────────────────────────────────────────────────┐
   │ [L2] axle_sema : &Program ──▶ HirProgram                  │
   │   « sema décide »  (typing, ownership, escape,            │
   │    exceptions, transforms HIR, analyses read-only)        │
   └──────────────────────────────────────────────────────────┘
            │  HirProgram  ([L1] axle_hir : nœuds + visitors + indices)
            ▼
   ┌──────────────────────────────────────────────────────────┐
   │ [L3] axle_codegen : &HirProgram ──▶ objet ──▶ exécutable  │
   │   « codegen transcrit »  (3 passes : déclarer types →     │
   │    déclarer fns → émettre corps ; lecture des facts sema) │
   └──────────────────────────────────────────────────────────┘
            │
            ▼  lld  +  libaxle_runtime.a + libaxle_stdlib.a
        exécutable natif

Invariants de couche (✓ gardés par tools/check_layers.sh) :
  • axle_codegen ne dépend QUE de axle_common + axle_hir            ✓ R-06
  • sema ne référence jamais codegen (et inversement)               ✓ R-01
  • dispatchers HirExprKind/HirStmtKind exhaustifs (pas de `_`)     ✓
```

**Contrat directeur (inchangé, à graver)** : *sema décide, codegen transcrit.* Toute extraction de « fact » sur le HIR appartient à **sema** ; codegen lit les facts stampés, ne les recalcule jamais. (Le watchdog `check_no_hir_walker_in_codegen.sh` garde déjà cette frontière.)

---

## 2. Sema — pipeline interne : avant / après

### 2.1 État actuel (responsabilités OK, mais sources d'autorité dispersées)

```
SemaPipeline::run()  [hir_builder/pipeline/orchestrate.rs]
  │
  ├─ 0. synthèse stdlib        synthesis::{prelude, imports, user_class_bases}
  ├─ 1. pré-passes             preregister_ids/signatures/field_layouts
  │                            lower_declarations · freeze · synth_dtor
  ├─ 2. pré-check transforms   const_fold ▶ peephole/abs/array ▶ escape(stack▶arena)
  ├─ 2.5 owned-string prep     returns_owned_string ▶ materialize_temps      ← absent des docs (R01)
  ├─ 3. blocking checks        registry() : 15 adapters  [checks_run.rs]
  │       ownership · refcount_balance⟂ · drop_insertion⟂ · exception · flow
  │       · return_type · return_widening⟂ · range · double_await · async
  │       · closeable · abstract_methods · interface_conformance
  │       · unsupported · main_present
  ├─ 3.5 ffi_string_ownership                                               ← avant async (R01)
  ├─ 4. async lowering         (si !erreurs && !LSP)
  ├─ 4. post-check transforms  inline_trivial ▶ self_tail_call ▶ strength ▶ licm ▶ cse
  │                            ▶ dce ▶ uninit_alloc ▶ monotonic_break ▶ vectorize ▶ slot_class
  ├─ 5. analyses (run_all)     21 analyses, chacune suivie d'un flip manuel analyses_run.X
  └─ 6. invariants debug       assert_well_formed · assert_analyses_ran · validate_references

Sources d'autorité actuelles :
  ◆ ordre des checks    → registry()           (donnée ✓)
  ◆ ordre des analyses  → run_all()            (code, mais flip manuel ✗)
  ✗ recompute : TypeIndices ×3, build_lookup_tables ×2
  ✗ doc pipeline ≠ run() réel (étapes 2.5 / 3.5 / analyses manquantes)
```

### 2.2 État cible (iso-comportement, sources d'autorité resserrées)

```
SemaPipeline::run()
  │
  ├─ 0. synthèse stdlib          (inchangé)
  ├─ 1. pré-passes               … freeze · synth_dtor
  │        └────────────────────────────────────────────────┐
  │   ◆ compute_shared_indices()  ← NOUVEAU point unique      │  [rapports 02§3, 04§1]
  │     SharedIndices {                                       │
  │        destructors: HashSet<TypeId>,                      │  (calculé APRÈS synth_dtor,
  │        callee_ownership: CalleeOwnershipMap,              │   lecture seule ensuite)
  │        method_fids: MethodFidMap,                         │
  │        class_bases / class_by_name (si besoin checks)     │
  │     }                                                     │
  │        └────────────────────────────────────────────────┘
  ├─ 2. pré-check transforms     const_fold ▶ … ▶ escape  «read SharedIndices»
  ├─ 2.5 owned-string prep       returns_owned_string ▶ materialize_temps   ✓ documenté
  ├─ 3. blocking checks          run_blocking_checks()  «read SharedIndices»
  │        ◆ declare_checks! { … }  ← macro : génère enum+as_str+adapters+registry+topo
  │           drop_insertion / exception_check «read SharedIndices.destructors»
  ├─ 3.5 ffi_string_ownership    ✓ documenté « avant async »
  ├─ 4. async + post-check       (inchangé)
  ├─ 5. analyses (run_all)       ◆ macro analysis!(bit, label, run) ← flip intégré (R02§2)
  │        zero_init «read SharedIndices»
  └─ 6. invariants debug         (inchangé) + asserts mémoire ciblés (R05)

Gains :
  ✓ TypeIndices/lookup tables : 1 calcul partagé (au lieu de 3+2)
  ✓ flip analyses_run impossible à oublier (macro)
  ✓ ordre checks/analyses = donnée → doc dérivable (R01 §3)
  ✓ frontières de phase 2.5 / 3.5 explicitées
```

**Note de responsabilité** : `SharedIndices` est **possédé** par `axle_hir` (la *structure* vit avec le type, comme `TypeIndices` aujourd'hui) mais son **cycle de vie** (calcul après `synth_dtor`, lecture seule jusqu'à la fin) est piloté par `SemaPipeline`. C'est la bonne répartition : la donnée appartient à la couche domaine, l'orchestration à la couche analyse.

---

## 3. Organisation des dossiers sema — cible

L'organisation actuelle est déjà thématique et profonde. Corrections **mineures** (pas de grand remaniement) :

```
axle_sema/src/
├── hir_builder/                « AST ──▶ HIR » (lowering)
│   ├── pipeline/
│   │   ├── orchestrate.rs      ◆ run() — seul à connaître l'ordre des phases
│   │   ├── checks_run.rs       ◆ declare_checks! (macro)            ← R02§1
│   │   └── shared_indices.rs   ◆ compute_shared_indices()  NOUVEAU  ← R04
│   ├── passes/                 preregister_* · lower_declarations
│   ├── expr/ stmt/ types/ …    (inchangé — bien découpé)
│   └── int_eval/
│       ├── mod.rs              + invariant « no unsigned scalar » énoncé  ← R05§1
│       └── limits.rs           signed_range_of EXHAUSTIF (force décision) ← R05§1
├── hir_checks/                 « checks bloquants » (read-only + 3 ⟂)
├── hir_passes/                 « transforms HIR »
│   ├── lookup.rs               build_lookup_tables (déf unique)    ← R02§3
│   ├── escape/                 + doc dépendance ownership          ← R05§2
│   └── drop_insertion/         + assert unicité-free (debug)       ← R05§3
│                               + HashSet<TypeId> (au lieu de Map<_,()>) ← R02§6
├── hir_analyses/
│   └── mod.rs                  ◆ run_all + macro analysis!(bit,…)  ← R02§2
├── error/                      (inchangé — déjà thématisé par msg/*)
└── pretty/                     (inchangé)
```

---

## 4. Codegen — state carriers : architecture (déjà excellente)

L'architecture des « carriers » codegen est un **point fort** à préserver tel quel. On la documente comme cible de référence.

```
ProgramCodegen<'ctx,'hir>                « état programme-wide »
  ├── mcg : ModuleCg<'ctx>               « ressources LLVM mutées pendant l'émission »
  │     ├── module · builder · type_mapper
  │     ├── functions : Vec<FunctionValue>      ✓ frozen entre pass 2 et pass 3
  │     └── string_globals (lazy) · thunk counter
  ├── context · hir · indices · stdlib_meta     « read-mostly »  (indices = TypeIndices, OK ici)
  └── state : EmitState                  « éphémère, par fonction »
        ├── bindings  (locals / params / local_index)
        ├── scopes    (loop_stack · defer_stack · cleanup_stack · finally_stack · owned_ffi_strings)
        │              └─ piles LIFO ── garde-fous à uniformiser  ← R05§4
        └── caches    (local_load · arith · gep · cast)
              ✓ check_no_state_mirror_in_emit_state.sh interdit de remiroiter des champs HirLocal

Borrow-checker = garde de phase :
  pass 2 (declare) écrit functions ; pass 3 (emit) lit ── freeze interdit la mutation tardive ✓
```

**Aucune refonte recommandée ici.** Seule action : uniformiser les garde-fous des piles LIFO de `scopes` (rapport 05 §4), à l'image du `DEFER_WITHOUT_FRAME` déjà exemplaire.

---

## 5. Codegen — dispatch (à préserver, exemplaire)

```
expr/dispatcher.rs   match &expr.kind  (exhaustif, aucun `_`)        ✓
   │   If(c) | Ternary(c) ──▶ control::lower_diamond   ← 2 bras identiques
   │                                                     fusion → 1 bras  (R03§2)
stmt/dispatcher.rs   match &stmt.kind  (exhaustif)                    ✓
   │   TryCatch/Synchronized/Defer  IMPLÉMENTÉS  ← commentaire à corriger (R01§2.4)
   │   TryResources/NestedItem::Type ──▶ internal_err (gatés par sema, défense en profondeur) ✓
exceptions/dispatch.rs · ctx/cleanup/dispatch.rs   (sous-dispatchers thématiques)  ✓
```

Légende du gain R03§2 : après fusion `If`/`Ternary` → `Conditional`, le dispatcher passe de 2 bras dupliqués à 1, et les **8** sites `If(c) | Ternary(c)` ailleurs deviennent 1 bras chacun.

---

## 6. Carte « problème ──▶ rapport ──▶ zone du code »

```
                          ┌───────────────────────── axle_hir [L1] ─────────────────────────┐
                          │  HirType (no unsigned)  HirExprKind{If,Ternary}  HirIfStmt        │
                          │        ▲ R05§1 invariant     ▲ R03§2 fusion        ▲ R03§1 enum    │
                          │  TypeIndices  ◀── R04§1B exhaustif fallback                         │
                          │  SharedIndices (nouveau, possédé ici) ◀── R04§1A / R02§3            │
                          └───────────────────────────────────────────────────────────────────┘
                                   ▲ «read»                         ▲ «read»
        ┌────────────────── axle_sema [L2] ──────────────────┐      │
        │ orchestrate.run() : phases 2.5/3.5 ◀── R01 doc      │      │
        │ checks_run : declare_checks! ◀── R02§1              │      │
        │ run_all : analysis!(bit) ◀── R02§2                  │      │
        │ escape : doc dépendance ◀── R05§2                   │      │
        │ drop_insertion : HashSet + assert ◀── R02§6 / R05§3 │      │
        │ int_eval : invariant énoncé ◀── R05§1               │      │
        └─────────────────────────────────────────────────────┘      │
                                                                       │
        ┌────────────────── axle_codegen [L3] ────────────────┐        │
        │ EmitState scopes : garde-fous LIFO ◀── R05§4         │────────┘
        │ stmt/dispatcher commentaire ◀── R01§2.4              │
        │ loops/range.rs : struct de forme ◀── R02§7           │
        │ dead helpers : suppression ◀── R06§1                 │
        └──────────────────────────────────────────────────────┘
```

---

## 7. Principes de responsabilité réaffirmés (checklist cible)

| Responsabilité | Propriétaire correct | Vérifié par |
|----------------|----------------------|-------------|
| Extraction de facts sur le HIR | `axle_sema` (analyses) | `check_no_hir_walker_in_codegen.sh` ✓ |
| Structures d'index sur le HIR | `axle_hir` (la *struct*) | — (à étendre à `SharedIndices`) |
| Cycle de vie des index sema | `SemaPipeline` (calcul après freeze) | nouveau commentaire de phase |
| Ordre des phases | `orchestrate.run()` seul | nouveau test « ordre = chaîne » (R01§3) |
| Ordre des checks | `declare_checks!` (donnée) | `assert_topological` ✓ |
| Ordre des analyses | `run_all` (donnée) | `assert_analyses_ran` ✓ |
| Messages d'erreur | `error::msg::*` (sema), `error::msg::*` (codegen) | `check_no_*_in_diag.sh` ✓ |
| Labels LLVM / symboles ABI | `axle_codegen::labels` / `axle_common::abi` | watchdogs dédiés ✓ |
| Émission de cleanups mémoire | codegen `EmitState.scopes` | garde-fous LIFO (R05§4) |

---

## 8. Ce que cette architecture cible apporte à « optimiser le HIR avant LLVM »

1. **`SharedIndices`** : toute nouvelle passe d'optimisation HIR consomme un index O(1) cohérent au lieu de rebâtir le sien → coût marginal d'ajout d'une passe ≈ écrire la passe, rien d'autre.
2. **HIR sans états illégaux** (`Conditional`, `HirElse`) : les passes de réécriture (licm, cse, monotonic_break, async_lowering) partent d'un substrat non ambigu, donc plus simples et plus sûres à étendre.
3. **Frontières de phase explicites** (2.5 / 3.5 documentées, ordre = donnée testée) : on sait exactement *où* insérer une future optimisation HIR sans casser un invariant d'ordre.
4. **Invariants gardés par le compilateur** (`signed_range_of` exhaustif, `OriginMap` exhaustif, dispatchers exhaustifs) : ajouter une variante HIR force le traitement de tous les sites → l'optimiseur HIR ne peut pas « oublier » un cas.

Aucune de ces propriétés n'est une feature ; ce sont des **propriétés d'infrastructure** qui rendent l'optimisation future bon marché et sûre — exactement le mandat.
