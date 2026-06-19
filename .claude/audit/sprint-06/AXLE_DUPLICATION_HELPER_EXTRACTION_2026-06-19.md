# Duplication & extraction de helpers / macros — `sema` / `codegen`

> **Date** : 19 juin 2026
> **Thématique** : doublons massifs, boilerplate, chaînes d'appels répétées → factorisation en helpers/macros bien nommés.
> **Sévérité** : dette technique (volume), avec gains directs de **prévention de bugs**.
> **Risque de régression** : faible — refactors iso-sémantiques, mécaniques.

---

## 0. Méthode

On ne factorise que ce qui est (a) répété ≥ 3 fois, (b) sémantiquement identique, (c) extractible sans introduire de couplage entre couches. Chaque proposition nomme **explicitement** le helper et son emplacement (respect des responsabilités).

---

## 1. Boilerplate du `CheckRegistry` (15 `impl HirCheck` quasi identiques)

**Fichier** : `crates/axle_sema/src/hir_builder/pipeline/checks_run.rs`.

### Constat

Le fichier contient **15 structures vides + 15 blocs `impl HirCheck`** suivant tous le même gabarit :

```rust
struct Ownership;
impl HirCheck for Ownership {
    fn id(&self) -> CheckId { CheckId::Ownership }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::ownership::check(p, e);
    }
}
```

Trois variations seulement entre ces 15 blocs :
1. l'identité `CheckId::X` ;
2. la fonction appelée (`checks::ownership::check` / `transforms::refcount_balance::run` / …) — certaines ignorent `e`, une (`drop_insertion`) prend les deux ;
3. les `requires()` (4 blocs sur 15) ;
4. le `should_run()` (1 bloc : `MainPresent`).

À cela s'ajoute le `match` `CheckId::as_str()` (15 bras) qui **recopie** la liste des variantes — exactement le genre de table que la dérive documentaire (rapport 01) exploite.

**Volume** : ~210 lignes de boilarplate pour 15 lignes d'information réelle.

### Proposition — macro déclarative `check!`

Remplacer les 15 structs + impls + le `match as_str` par une **table de données** générée :

```rust
// Pseudo-forme cible — un seul endroit décrit l'ordre, les deps, les flags.
declare_checks! {
    // ident          label                fn-path                            requires            flags
    Ownership          "ownership"          checks::ownership::check                                 ;
    RefcountBalance    "refcount_balance"   transforms::refcount_balance::run  [Ownership]          ; // ⟂
    DropInsertion      "drop_insertion"     transforms::drop_insertion::run    [RefcountBalance]    ; // ⟂
    ExceptionCheck     "exception_check"    checks::exception_check::check                           ;
    Flow               "flow"               checks::flow::check                                      ;
    ReturnType         "return_type"        checks::return_type::check                               ;
    ReturnWidening     "return_widening"    transforms::return_widening::run   [ReturnType]         ; // ⟂
    RangeCheck         "range_check"        checks::range_check::check                               ;
    DoubleAwait        "double_await"       checks::double_await::check                              ;
    AsyncCheck         "async_check"        checks::async_check::check         [DoubleAwait]         ;
    CloseableCheck     "closeable_check"    checks::closeable_check::check                           ;
    AbstractMethods    "abstract_methods"   checks::abstract_methods::check                          ;
    InterfaceConformance "interface_conformance" checks::interface_conformance::check [AbstractMethods] ;
    UnsupportedFeatures "unsupported_features" checks::unsupported_features::check                    ;
    MainPresent        "main_present"       checks::main_present::check        []  require_main_only ;
}
```

La macro génère : l'enum `CheckId`, `as_str`, les adapters, `registry()`, et `assert_topological`. Le call-path `*::run` vs `*::check` (signature `(p, e)` vs `(p)` vs `(p, _e)`) se gère par un petit *wrapper* uniforme dans la macro (toutes les fonctions reçoivent `(p, e)` ; celles qui n'utilisent pas `e` l'ignorent — déjà le cas aujourd'hui).

### Bénéfices

- **−200 lignes**, une seule source de vérité pour l'ordre et les deps.
- Le tableau markdown de la doc (rapport 01 §2.2) devient **dérivable** depuis cette table.
- Impossible d'ajouter un check en oubliant `as_str` (le `match` n'existe plus).
- `requires` et l'ordre restent **données**, donc `assert_topological` continue de valider l'ordre déclaré (le contrat « pas de re-tri » est préservé).

### Garde-fou

La macro doit **conserver** l'ordre du tableau comme ordre d'exécution (le projet insiste : pas de re-tri topologique à l'exécution). La macro itère le tableau dans l'ordre source — invariant respecté.

---

## 2. Repli du flip `analyses_run.X = true` dans la macro `analysis!`

**Fichier** : `crates/axle_sema/src/hir_analyses/mod.rs::run_all`.

### Constat

Le pattern suivant est répété **~21 fois** :

```rust
analysis!("may_throw", may_throw::compute(program));
program.analyses_run.may_throw = true;
```

La macro `analysis!` existe déjà mais ne fait que *chronométrer* ; le flip du bit est écrit à la main juste après, à chaque fois. Deux risques :
1. **Oubli silencieux** : ajouter une analyse sans le flip → `assert_analyses_ran()` ne pète qu'en debug, et seulement si on a pensé à ajouter le bit à `AnalysesRun`.
2. **Désynchronisation** : le nom du literal (`"may_throw"`) et le champ (`analyses_run.may_throw`) sont saisis deux fois.

### Proposition — fusionner le flip dans la macro

```rust
macro_rules! analysis {
    ($bit:ident, $label:literal, $run:expr) => {{
        timed(prof, $label, 2, || $run);
        program.analyses_run.$bit = true;
    }};
}
// usage
analysis!(may_throw, "may_throw", may_throw::compute(program));
```

(Le `$bit:ident` est le nom du champ de `AnalysesRun`. Comme la macro est locale à `run_all`, elle capture `program` et `prof` de l'environnement — déjà le cas pour `prof`.)

### Bénéfices

- **Un oubli de flip devient impossible** : on ne peut pas appeler `analysis!` sans nommer le bit.
- Le label et le bit restent côte à côte (lisibilité), mais la mécanique du flip n'est plus copiée 21 fois.
- Couplé au test « ordre = chaîne attendue » (rapport 01 §3), `run_all` devient la **source d'autorité** unique de la liste d'analyses.

### Cas particuliers à préserver

- Les deux analyses flippées **hors** `run_all` (`returns_owned_string` et `ffi_string_ownership` dans `orchestrate.rs`) doivent garder leur flip explicite — elles tournent dans une autre phase. Documenter ce fait par un commentaire à côté de chaque (déjà à moitié fait).

---

## 3. `build_lookup_tables(program)` calculé deux fois

**Fichiers** :
- `crates/axle_sema/src/hir_passes/escape/mod.rs:135` (dans la promotion stack/arena).
- `crates/axle_sema/src/hir_passes/drop_insertion/mod.rs:141`.

### Constat

`build_lookup_tables` produit `(CalleeOwnershipMap, MethodFidMap)` — une projection O(F + Σméthodes) de `program.functions` (ownership des params) et `program.types` (tables de méthodes). Ces deux tables **ne dépendent que de signatures** (params, méthodes), que `escape` (qui ne réécrit que `HeapAlloc → StackAlloc/ArenaAlloc`) ne modifie pas. Pourtant elles sont reconstruites une 2ᵉ fois dans `drop_insertion`.

### Proposition

Deux options, par ordre de préférence :

**(A) Calcul unique en amont, threadé via le programme.** Étendre une structure d'index partagée (cf. rapport 04 sur `TypeIndices`) pour porter `CalleeOwnershipMap` + `MethodFidMap`, calculée une fois juste après `freeze()` et passée aux deux passes. C'est l'option « source unique ».

**(B) A minima**, factoriser la *définition* dans un module neutre (`hir_passes/lookup.rs`) et documenter que les deux appels sont volontairement distincts si une raison de fraîcheur existe — mais d'après l'analyse, aucune raison ne l'impose, donc (A) est correct.

### Garde-fou

Vérifier qu'aucune passe entre `escape` (pré-check) et `drop_insertion` (bloc de checks) n'ajoute/retire un paramètre `own/borrow` ou une méthode. D'après le pipeline, seules tournent entre les deux : `const_fold`, `peephole`, `abs_idiom`, `array_idioms`, puis `ownership::check`, `refcount_balance` — aucune ne touche aux signatures. (Si jamais c'était le cas, l'option B avec recalcul ciblé serait plus sûre.)

---

## 4. Désambiguïsation répétée de la paire `(else_block, else_if)`

> Détail complet dans le **rapport 03** (modèle de données). Résumé ici car c'est aussi de la *duplication* : la séquence `else_block.is_some() || else_if.is_some()` et les `match (&else_block, &else_if)` apparaissent dans **36 occurrences sur 24 fichiers** de sema+codegen.

À court terme, si la refonte du modèle (rapport 03) est différée, **au minimum** extraire un helper :

```rust
// dans axle_hir, à côté de HirIfStmt
impl HirIfStmt {
    /// `true` si un bras else existe (block ou else-if).
    pub fn has_else(&self) -> bool { self.else_block.is_some() || self.else_if.is_some() }
    /// Itère le bras else sous une forme unifiée.
    pub fn else_branch(&self) -> Option<HirElseRef<'_>> { /* … */ }
}
```

Cela retire la logique booléenne dupliquée de 24 fichiers consommateurs vers **un seul** point dans `axle_hir`. (La vraie cible reste le rapport 03.)

---

## 5. Le couple `HirExprKind::If(c) | HirExprKind::Ternary(c)`

> Également détaillé dans le **rapport 03**. Aspect duplication : le motif `HirExprKind::If(c) | HirExprKind::Ternary(c) =>` apparaît dans **8 sites** (ownership flow, double_await, index_signedness, loop_unroll, pretty, codegen dispatcher…). Chaque nouveau consommateur de `HirExprKind` doit penser à écrire *les deux* variantes. Un consommateur qui n'en gère qu'une introduit un bug silencieux.

Tant que la fusion (rapport 03) n'est pas faite, le risque est porté par chaque `match`. C'est l'argument le plus fort pour la fusion.

---

## 6. `HashMap<TypeId, ()>` au lieu d'un `HashSet`

**Fichier** : `crates/axle_sema/src/hir_passes/drop_insertion/mod.rs` (lignes ~131, 177, 298).

```rust
let destructors: HashMap<TypeId, ()> = TypeIndices::compute(program)
    .destructors.iter().map(|(&t, _)| (t, ())).collect();
```

Une `HashMap<_, ()>` est un `HashSet` déguisé. Trois occurrences (le champ dans `ProgramTables`, le param, la construction).

> **Correction** : `HashSet<TypeId>`. Les sites de lecture passent de `destructors.contains_key(&t)` à `destructors.contains(&t)`. Trivial, plus lisible, et signale l'intention (appartenance, pas association).

---

## 7. Fonctions à trop d'arguments (`#[allow(clippy::too_many_arguments)]`)

**Sites** :
- `axle_sema/.../passes/preregister_signatures.rs:53`
- `axle_sema/.../expr/dispatch/calls/free_function.rs:292`
- `axle_codegen/.../loops/range.rs:219` (`emit_range_compare`, 8 args)

### Constat

`emit_range_compare(cg, i_value, elem_ty, hi_expr, inclusive, body_bb, exit_bb, both_bounds_nonneg)` : 7 des 8 arguments décrivent **la forme d'une boucle range**. C'est un *Data Clump* : ces champs voyagent ensemble.

### Proposition

Introduire un petit struct de forme, nommé sémantiquement, dans le module concerné :

```rust
// axle_codegen/src/hir_codegen/loops/range.rs
struct RangeHeader<'ctx, 'a> {
    i_value: BasicValueEnum<'ctx>,
    elem_ty: &'a HirType,
    hi_expr: &'a HirExpr,
    inclusive: bool,
    body_bb: BasicBlock<'ctx>,
    exit_bb: BasicBlock<'ctx>,
    both_bounds_nonneg: bool,
}
```

`emit_range_compare(cg, &header)` → 2 arguments, `#[allow(too_many_arguments)]` supprimé. Même traitement pour les deux autres sites (regrouper les params de signature dans un `SignatureLowerCtx`, par ex.).

C'est exactement la consigne « certaines notions méritent une class pour que les états soient dans le self / appels chaînés ».

---

## 8. Tableau de synthèse

| # | Doublon | Occurrences | Helper/macro cible | Emplacement | Lignes économisées (estim.) |
|---|---------|-------------|--------------------|-------------|------------------------------|
| 1 | `impl HirCheck` + `as_str` | 15 + 1 | macro `declare_checks!` | `checks_run.rs` | ~200 |
| 2 | flip `analyses_run.X` | 21 | macro `analysis!(bit, …)` | `hir_analyses/mod.rs` | ~21 |
| 3 | `build_lookup_tables` | 2 | index partagé | `hir_passes/lookup.rs` (+ pipeline) | calcul ×2 → ×1 |
| 4 | `(else_block, else_if)` bool | 36 | `HirIfStmt::has_else/else_branch` | `axle_hir` | dispersion → 1 |
| 5 | `If(c) \| Ternary(c)` | 8 | fusion variante (rapport 03) | `axle_hir` | risque éliminé |
| 6 | `HashMap<TypeId, ()>` | 3 | `HashSet<TypeId>` | `drop_insertion/mod.rs` | lisibilité |
| 7 | `too_many_arguments` | 3 | struct de forme | local à chaque module | 3 `#[allow]` retirés |

---

## 9. Ordre d'exécution conseillé

1. **#6** (trivial, isolé) — échauffement.
2. **#2** (macro `analysis!`) — gain prévention de bug immédiat, périmètre 1 fichier.
3. **#1** (macro `declare_checks!`) — plus gros gain de lignes, périmètre 1 fichier.
4. **#7** (structs de forme) — local, mécanique.
5. **#3** (index partagé) — coordonner avec rapport 04.
6. **#4 / #5** — coordonner avec rapport 03 (refonte modèle).
