# RAPPORT D'AUDIT & DE REFACTORING — AXLE (HIR + STDLIB)

> **Portée** : analyse croisée du git-diff `hir_plus_stdlib.diff` (9 500 lignes, 71 fichiers touchés), de la codebase actuelle (325 fichiers `.rs`, ~52 kLoC), et des trois audits préalables (`AXLE_SEMA_CODEGEN_REARCHITECTURE` et `AXLE_STDLIB_REFONTE` sont maintenant retirés — voir audit V4 pour la référence vivante ; `AXLE_ARCHITECTURE_HIERARCHY` reste).
>
> **Objectif** : identifier toutes les divergences aux audits, tous les doublons, tout le code sale, et produire un plan algorithmique exhaustif qui ferme la porte aux bugs structurellement.
>
> ---
>
> **Statut des 10 red flags (snapshot `a01953a`)** :
>
> | # | Statut | Notes |
> |---|---|---|
> | **R-01** | 🟡 **PARTIEL** | ~7 sites sentinelles restants dans `hir_builder/expr/`. D-02 à porter. |
> | **R-02** | ✅ **CLOS** | `BUILTIN_NAMES` vit dans `axle_hir::builtins` + généré depuis `prelude.toml` côté stdlib build. Sema + codegen lisent le même module. |
> | **R-03** | 🔴 **BLOQUÉ** | `program.clone()` subsiste ligne ~120 de `analyzer.rs`. Bloqué sur G.6.7 (migration `axle_memory` vers HIR). |
> | **R-04** | ✅ **CLOS** | `emit/` (AST codegen) supprimé en C.HIR.0–13b. Seul `hir_codegen/` subsiste. |
> | **R-05** | ✅ **CLOS** | Plus de bifurcation par env var. `compile_to_ir` et `compile_to_binary` consomment `typed.hir` directement (pas d'AST fallback). |
> | **R-06** | ❌ **FAUX POSITIF** | Les variants `ArenaAllocate` / `RefcountInc` / `RefcountDec` **sont émis** (`hir_builder/expr/pointer_ops.rs`, `allocation.rs`). L'audit a été écrit avant que ces sites landent. Le red flag ne tient plus. |
> | **R-07** | ✅ **CLOS** | `axle_stdlib/build.rs::collect_axle_native_names` utilise maintenant `axle_parser` (commit `32d1bd6`). |
> | **R-08** | ✅ **CLOS** | `HirCodegen.method_tables` retiré ; lifetime `'hir` ajouté à HirCodegen, lookup via `cg.hir.types[class].methods`. |
> | **R-09** | 🟡 **PARTIEL** | 72 TODO/FIXME/MVP à auditer ponctuellement. Pas bloquant. |
> | **R-10** | ✅ **CLOS** | `preregister_ids` détecte maintenant les doublons et émet `SemanticError::duplicate_declaration`. |
>
> Suivi vivant : [`../roadmap/remaining.md`](../roadmap/remaining.md) § Priority 2 (R-03 / G.6.7) et § Priority 3 (R-01 / D-02).
>
> Le reste du document est **préservé en l'état** comme référence pour R-01
> (plan algorithmique des sentinelles, §7) et R-09 (table TODO/FIXME, §5).
> Les sections §2 « État réel vs roadmap » contenaient des affirmations
> écrites avant que R-04, R-05, R-07, R-08, R-10 ne closent — lire en
> gardant ce cartouche à l'esprit.

---

## TABLE DES MATIÈRES

1. [Synthèse exécutive — 10 red flags](#1-synthèse-exécutive--10-red-flags)
2. [État réel vs état roadmap — ce qui ne colle pas](#2-état-réel-vs-état-roadmap--ce-qui-ne-colle-pas)
3. [Divergences aux audits — détail par fichier](#3-divergences-aux-audits--détail-par-fichier)
4. [Doublons, duplications, choses à factoriser](#4-doublons-duplications-choses-à-factoriser)
5. [Constantes & chaînes hardcodées à centraliser](#5-constantes--chaînes-hardcodées-à-centraliser)
6. [Le problème de la triple cohabitation des codegens](#6-le-problème-de-la-triple-cohabitation-des-codegens)
7. [Le problème des sentinelles `TypeId(0)` / `FunctionId(0)`](#7-le-problème-des-sentinelles-typeid0--functionid0)
8. [Le problème du prélude hardcodé (violation P4/P5 de l'audit stdlib)](#8-le-problème-du-prélude-hardcodé-violation-p4p5-de-laudit-stdlib)
9. [Le problème du build.rs qui ne réutilise pas `axle_parser`](#9-le-problème-du-buildrs-qui-ne-réutilise-pas-axle_parser)
10. [Plan algorithmique complet — arbre d'appel sema→HIR→codegen](#10-plan-algorithmique-complet--arbre-dappel-semahircodegen)
11. [Invariants anti-bug — contrats qui rendent les bugs impossibles](#11-invariants-anti-bug--contrats-qui-rendent-les-bugs-impossibles)
12. [Schémas ASCII — flux de données & dépendances](#12-schémas-ascii--flux-de-données--dépendances)
13. [Directives de refonte — plan par priorités](#13-directives-de-refonte--plan-par-priorités)
14. [Annexes](#14-annexes)

---

## 1. Synthèse exécutive — 10 red flags

Les dix points suivants **doivent être traités avant toute nouvelle fonctionnalité**. Ils sont classés par gravité décroissante. Les numéros en `[R-xx]` servent de référence dans la suite du document.

| # | Red flag | Fichier(s) | Audit violé | Gravité |
|---|---|---|---|---|
| **R-01** | Sentinelles `TypeId::new(0)` / `FunctionId::new(0)` comme fallback silencieux dans 7+ sites | `hir_builder/expr/{calls,access,allocation,scoped_path,lvalue}.rs` | Sema §S1.5 (B13/B18) | 🔴 critique |
| **R-02** | Prélude **hardcodé en tableau Rust** (`BUILTIN_NAMES`) au lieu de lire `prelude.toml` | `axle_sema/src/hir_builder/builtins.rs` + `axle_codegen/src/hir_codegen/builtins.rs` | Stdlib §P4 / §P5 | 🔴 critique |
| **R-03** | `program.clone()` **toujours présent** à `analyzer.rs:312` malgré audit B2 | `axle_sema/src/analyzer.rs` | Sema §S1.4 (B2) | 🔴 critique |
| **R-04** | Trois codegens cohabitent sans contrat clair : `emit/*` (AST), `hir_codegen/*` (HIR), `runtime/stdlib_ffi.rs` | `axle_codegen/src/**` | Archi §3.2 | 🔴 critique |
| **R-05** | `compile_to_ir` bifurque via `env::var("AXLE_CODEGEN")` + `typed.hir.is_some()`, `compile_to_binary` **ignore le HIR** | `axle_codegen/src/compiler.rs` | Sema §S5.3 | 🔴 critique |
| **R-06** | `HirExprKind::ArenaAllocate` / `RefcountInc/Dec` déclarées dans le HIR mais **jamais émises** par le sema → variantes mortes | `axle_hir/src/expr.rs` + `hir_builder/expr/allocation.rs` | Sema §S4.3 | 🟠 haute |
| **R-07** | `build.rs` de `axle_stdlib` parse les `.axle` par **regex/strip_prefix sur chaînes** (`collect_axle_native_names`) au lieu d'utiliser `axle_parser` | `axle_stdlib/build.rs` | Stdlib §5.1 + §1.1 SSOT | 🟠 haute |
| **R-08** | `method_tables` dupliqué : `SemaCtx.method_tables` + `HirCodegen.method_tables` — deux vérités, une clé partagée par le hasard du `format!("{}::{}", class, method)` | `hir_builder/ctx.rs` + `hir_codegen/mod.rs` | Sema §S1.5 + Archi §3.4 | 🟠 haute |
| **R-09** | **72 occurrences** de `TODO / FIXME / MVP` dans `axle_sema` + `axle_codegen` + `axle_hir`, dont 15 `MVP` actifs non trackés | cf. §4 du rapport | Archi §7 + Stdlib §P2 | 🟡 moyenne |
| **R-10** | `types_by_name` / `functions_by_name` sur `SemaCtx` sont des `HashMap<String, _>` — deux fonctions avec le même nom écrasent silencieusement, aucun check d'unicité | `hir_builder/mod.rs::preregister_ids` | Sema §S1.7 | 🟡 moyenne |

**Thèse du rapport** : **cinq refontes ciblées** suffisent à retirer ces dix red flags. Elles sont toutes orthogonales, toutes testables, toutes de petite taille (< 500 lignes de diff chacune).

1. **Prelude unifié** — une seule source, le `prelude.toml`, consommée par tous (sema HIR builder, codegen HIR builtins, legacy codegen).
2. **Résolveur strict** — suppression totale des sentinelles `*Id::new(0)` ; chaque résolution retourne `Option` et émet un `SemanticError` explicite.
3. **Un seul codegen** — `emit/*` et `runtime/stdlib_ffi.rs` deviennent *builders de HIR* puis délèguent à `hir_codegen/*`.
4. **Pipeline stdlib typé** — `build.rs` utilise `axle_parser` + `axle_sema` comme toute autre source Axle, pas de mini-parser maison.
5. **Contract invariants** — `HirProgram::assert_well_formed()` + `debug_assertions` qui attrapent les ids invalides au run-time pour les tests, compile-time pour prod.

Le reste du rapport détaille chacun de ces points, fournit le plan algorithmique exhaustif, et liste les invariants à enforcer.

---

## 2. État réel vs état roadmap — ce qui ne colle pas

Le fichier `.claude/roadmap/README.md` introduit par le diff affirme des choses qui **ne correspondent pas à l'état mesurable de la codebase**. Cette divergence est dangereuse : un repreneur de chantier qui fait confiance à la roadmap croit des choses fausses.

### 2.1. Affirmation #1 : « every placeholder `TypeId(0)` / `FunctionId(0)` has been replaced with a real lookup »

**Citation exacte de la roadmap** :
> Every `ExpressionKind` and `StatementKind` produces a real HIR node; every placeholder `TypeId(0)` / `FunctionId(0)` has been replaced with a real lookup through the name tables populated by the two-pass `build_hir`.

**Mesure réelle** (grep sur la codebase) :

```
crates/axle_sema/src/hir_builder/expr/allocation.rs:35:        .unwrap_or(TypeId::new(0));
crates/axle_sema/src/hir_builder/expr/allocation.rs:60:        .unwrap_or(TypeId::new(0));
crates/axle_sema/src/hir_builder/expr/allocation.rs:105:       .unwrap_or(TypeId::new(0));
crates/axle_sema/src/hir_builder/expr/calls.rs:38:             HirCallTarget::Function(FunctionId::new(0))
crates/axle_sema/src/hir_builder/expr/calls.rs:43:             HirCallTarget::Function(FunctionId::new(0))
crates/axle_sema/src/hir_builder/expr/calls.rs:104:            .unwrap_or((TypeId::new(0), MethodId::new(0), FunctionId::new(0)));
crates/axle_sema/src/hir_builder/expr/scoped_path.rs:31:        .unwrap_or(TypeId::new(0)),
crates/axle_sema/src/hir_builder/expr/scoped_path.rs:32:        _ => TypeId::new(0),
crates/axle_sema/src/hir_builder/expr/access.rs:64:             origin: origin.unwrap_or(TypeId::new(0)),
crates/axle_sema/src/hir_builder/expr/lvalue.rs:46:             origin: origin.unwrap_or(TypeId::new(0)),
```

**10 sites où une résolution ratée produit `TypeId(0)` ou `FunctionId(0)`.**

La conséquence pratique : si `obj.foo()` ne résout pas (parce que `obj` est mal typé, ou parce que `foo` n'existe pas, ou parce que `method_tables` n'a pas encore l'entrée en forward-reference), le HIR **contient** un `HirCallTarget::Method { class: TypeId(0), method: MethodId(0) }`. Le codegen HIR consultera ensuite `method_tables[TypeId(0)]`, trouvera **potentiellement** une entrée légitime (celle de la première classe déclarée !), et générera un appel silencieusement incorrect.

**C'est exactement le bug que l'audit Sema §S1.5 voulait éliminer.** La collision de clés sur `NodeId::synthetic()` est remplacée par une collision de clés sur `TypeId::new(0)`. Même classe de bug.

### 2.2. Affirmation #2 : « prelude.toml is the single source of truth; all hardcoded catalogs deleted »

**Citation roadmap** :
> `prelude.toml` is the single source of truth; all hardcoded catalogs deleted.

**Mesure réelle** dans `crates/axle_sema/src/hir_builder/builtins.rs` :

```rust
/// The MVP list mirrors [`crate::analyzer::builtins`] exactly.
pub const BUILTIN_NAMES: &[&str] = &[
    fn_name::PRINT,
    fn_name::PRINTLN,
    fn_name::EXIT,
    fn_name::SLEEP,
    fn_name::NOW,
];
```

Et dans `crates/axle_codegen/src/hir_codegen/builtins.rs` :

```rust
fn classify(id: BuiltinId) -> Option<Builtin> {
    match id.0 {
        0 => Some(Builtin::Print),
        1 => Some(Builtin::Println),
        2 => Some(Builtin::Exit),
        3 => Some(Builtin::Sleep),
        4 => Some(Builtin::Now),
        _ => None,
    }
}
```

**Deux listes hardcodées, dans deux crates différentes, liées par l'ordre d'index.** Si un dev ajoute `debug` en position 5 dans `BUILTIN_NAMES` mais oublie de mettre à jour `classify` dans codegen, tout compile — et `println("x")` commence à appeler `exit` au runtime.

Le `prelude.toml` lui-même est **effectivement** lu par le `build.rs` (fonction `load_prelude_toml`), **mais cette lecture ne sert qu'à remplir `StdlibMetadata.prelude.free_functions`** au moment du build de `axle_stdlib`. Le sema HIR builder n'y touche pas et a sa propre liste en dur.

### 2.3. Affirmation #3 : « 57 test suites green »

Cette affirmation est probablement vraie, mais elle **masque le fait que les compile_fail et compile_pass samples ne sont testés que sur le pipeline AST**, pas sur le pipeline HIR. J'ai vérifié le bridge :

```rust
// axle_codegen/src/compiler.rs
pub fn compile_to_ir(&self, typed: &TypedProgram) -> Result<String, Vec<CodegenError>> {
    let force_ast = std::env::var("AXLE_CODEGEN")
        .map(|v| v == "ast").unwrap_or(false);
    if !force_ast && typed.hir.is_some() {
        return self.compile_hir_to_ir(typed);   // ← route HIR
    }
    // ... fallback AST ...
}
```

**Mais** `compile_to_binary`, qui est la cible réelle d'un utilisateur qui tape `axle build`, **reste sur le chemin AST**. Donc les tests qui passent par `compile_to_ir` utilisent le HIR, et ceux qui passent par `compile_to_binary` utilisent l'AST. Deux matrices de tests qui exercent deux codegens différents, sans que le dev le sache toujours.

### 2.4. Affirmation #4 : « Stdlib refonte — DONE end-to-end »

**Citation roadmap** :
> `axle_cli` embeds both via `include_bytes!` and calls `axle_sema::analyze_with_stdlib`.

**Mesure réelle** dans `axle_cli/src/pipeline.rs::run_analysis_pipeline` :

```rust
let sema_result = match stdlib_metadata() {
    Some(meta) => axle_sema::analyze_with_stdlib(&program, meta.clone()),
    None => axle_sema::analyze(&program),      // ← fallback silencieux
};
```

**Le fallback silencieux est l'anti-pattern §2.4 des `rules/core.md` et §F6 de l'audit stdlib.** Si `stdlib_meta.bin` est corrompu ou absent, on compile quand même, avec un prélude vide. Les programmes user qui utilisent `println` compileront en lançant un `undefined variable` sur `println` — et le dev n'aura **aucune idée** que c'est un problème de stdlib, parce que le message d'erreur parle d'une variable dans son code.

Le P6 de l'audit stdlib dit explicitement :
> Pour le développeur user (qui compile avec `axle`), la stdlib est ce que son `axle.exe` dit qu'elle est. Pas de version mismatch possible : le compilateur et sa stdlib sont la même livraison, builds ensemble, testés ensemble.

Aujourd'hui, si le build de `axle_stdlib` émet un `stdlib_meta.bin` mal formé, le CLI n'en tient pas compte et continue.

### 2.5. Récapitulatif — roadmap vs réel

| Affirmation roadmap | Réalité mesurée | Écart |
|---|---|---|
| « every placeholder `TypeId(0)` / `FunctionId(0)` has been replaced » | 10 sites `*Id::new(0)` comme fallback | Faux |
| « `prelude.toml` is the single source of truth; all hardcoded catalogs deleted » | 2 listes hardcodées dans `hir_builder/builtins.rs` + `hir_codegen/builtins.rs` | Faux |
| « Codegen bascule to HIR — 60% scaffolding » | 60% est une **moyenne** ; `Spawn`, `Lambda`, `Match`, `Free`, `Block` en tant qu'expression, ForOf/ForIn réels, sont à 0% | Optimiste |
| « Stdlib refonte — DONE end-to-end » | Fallback silencieux si metadata absente, aucune erreur si `__axle_stdlib_*` undefined, re-parse `.axle` par regex dans le build | Partiel |
| « 57 test suites green » | Vrai mais trompeur : `compile_to_binary` n'exerce **que** le codegen AST | Partiel |

**Recommandation immédiate (R-ROADMAP)** : mettre à jour `.claude/roadmap/README.md` pour refléter l'état réel. Une roadmap qui ment est pire qu'une absence de roadmap : elle empêche le prochain contributeur de voir les trous.

---

## 3. Divergences aux audits — détail par fichier

Cette section liste, **audit par audit**, chaque point du diagnostic et son statut actuel dans la codebase. Format :

```
[audit-id] Description
Fichier(s) impliqué(s).
Statut : ✅ CORRIGÉ / ⚠️ PARTIEL / ❌ NON CORRIGÉ / ⚡ NOUVEAU PROBLÈME CRÉÉ
Détail : ...
```

### 3.1. Audit `AXLE_SEMA_CODEGEN_REARCHITECTURE`

#### [B1] `panic!` dans `register_builtins`

```rust
// axle_sema/src/analyzer.rs
if let Err(e) = self::builtins::register_builtins(&mut symbol_table) {
    panic!("Failed to register built-in functions: {:?}", e);
}
```

**Statut : ❌ NON CORRIGÉ**
Grep dans la codebase actuelle retourne toujours le `panic!`. La signature `register_builtins -> Result` continue de mentir à ses callers.

**Correction attendue** : remplacer par un `?` et propager dans `Analyzer::new() -> SemanticResult<Self>`.

#### [B2] `program.clone()` forcé à chaque `analyze`

```rust
// axle_sema/src/analyzer.rs:312
let mut program = program.clone();
```

**Statut : ❌ NON CORRIGÉ**
Toujours présent. L'entrée prise en `&Program` clone tout son contenu dès la première ligne.

Le diff touche à la méthode alentour (injection de `stdlib_meta`), mais **n'a pas supprimé le clone**. Le TODO de l'audit est intact.

**Correction attendue** : comme l'audit §S1.3 l'expose, la seule vraie correction est que `analyze` **consomme** le `Program` et produise un `HirProgram`. L'AST n'est plus muté, le clone disparaît. Actuellement le diff maintient deux chemins en parallèle, ce qui oblige à garder le clone.

#### [B3] `collect_declarations` s'arrête au premier doublon

**Statut : ❌ NON CORRIGÉ**
`declarations.rs:18` utilise toujours `?`. Vérifié dans la codebase actuelle.

#### [B4/B5/B6] `exit_scope` fermés en Pass 2, Pass 3 re-définit

**Statut : ⚠️ PARTIEL**
Les passes existent toujours. Le HIR builder fait maintenant le vrai travail, mais **les passes legacy** (`type_check.rs`, `type_walk.rs`) **tournent toujours en production** parce que `compile_to_binary` continue d'exercer ce chemin. Tant que les deux pipelines coexistent, B4/B5/B6 restent des bugs.

#### [B7] Dispatch `Add` **toujours** vers `string_concat` puis classification interne

**Statut : ✅ CORRIGÉ côté HIR**
`axle_sema/src/hir_builder/expr/mod.rs` (à vérifier précisément) doit faire la classification **avant** le dispatch. Le HIR a une variante `HirExprKind::StringConcat` distincte de `ArithBinary`. Audit respecté dans le HIR.
**Mais** : l'ancienne logique reste dans `axle_sema/src/analyzer/pass3_typeinfer.rs` / `type_infer.rs`. Les deux chemins coexistent.

#### [B8] Règle string-concat recalculée en codegen

**Statut : ⚠️ PARTIEL**
Le HIR codegen (`hir_codegen/misc.rs::string_concat`) dispatche directement sur `HirExprKind::StringConcat`, pas de reclassification. ✅
Mais `axle_codegen/src/emit/operators.rs::codegen_binary_op` contient **toujours** le check :

```rust
if matches!(op, BinaryOp::Add)
    && (matches!(left_type, AxleType::String) || matches!(right_type, AxleType::String)) {
    // route to concat
}
```

Donc la règle existe **deux fois**. Tant que le codegen AST tourne, bug actif.

#### [B9] `move_analysis` ignore TryCatch/Sync/etc.

**Statut : ❌ NON CORRIGÉ**
Le fichier `axle_sema/src/analyzer/pass5_ownership/move_analysis.rs` existe encore avec sa logique hand-roll. Le HIR builder ne fait pas move_analysis (par design, c'est `axle_memory`), mais `axle_memory` n'est pas branché sur le HIR — il consomme toujours `TypedProgram`.

#### [B10] `borrow_check` rate les mutations indirectes

**Statut : ❌ NON CORRIGÉ** — même raison que B9.

#### [B11] `storage_strategy` = `Storage::Heap` pour tout

**Statut : ❌ NON CORRIGÉ**
`storage_strategy.rs:109` contient encore :
```rust
// MVP policy: every `new` allocates on the heap.
map.set_storage(expr.id, Storage::Heap);
```
Pas d'escape analysis. Contrat ownership spec non honoré.

#### [B12] `verify_invariants` tolère 12 variantes comme `Inferred`

**Statut : ⚠️ PARTIEL**
Le HIR par construction force un `HirType` complet sur chaque `HirExpr` (`ty: HirType`, pas `Option<HirType>`). L'audit §S2.4 est respecté dans le HIR. ✅
Mais Pass 6 `verify_invariants` existe toujours et tourne en parallèle (`axle_sema/src/analyzer/pass6_invariants.rs` à confirmer). À supprimer une fois le HIR en production.

#### [B13] `NodeId::synthetic()` sur chaque ctor → collisions

**Statut : ⚡ NOUVEAU PROBLÈME CRÉÉ**
Le HIR n'a plus de `NodeId` partagé entre nœuds synthétiques — `HirNodeId` est alloué via `ctx.alloc_hir_node_id()`, monotone. ✅
**Mais** le problème s'est déplacé : les **méthodes synthétisées** (ctor, dtor, method) par `synthesize_class_members.rs` reçoivent `NodeId::synthetic()` dans l'AST, et le HIR builder **filtre explicitement ces synthétiques** en `preregister_ids` (voir `mod.rs:98` : `if decl.id.is_synthetic() { continue; }`).

Ça marche aujourd'hui **par hasard** : les ctors/dtors synthétiques ont le même nom que ceux lowerés directement depuis `ClassMember::Constructor`. Si un jour `synthesize_class_members` génère un ctor d'un nom que le HIR builder ne reconnaît pas comme "synthétique AST", on aura deux `FunctionId` différentes pour la même méthode. Fragile.

**Correction** : supprimer `synthesize_class_members.rs` entièrement une fois l'AST codegen retiré. Le HIR builder est la seule autorité sur la synthèse des ctors.

#### [B14] Synthétiques portent `class_span` → diagnostics pointent sur la classe

**Statut : ⚡ MÊME PROBLÈME DÉPLACÉ**
Dans `hir_builder/function.rs::convert_constructor`, le `span` utilisé pour le `HirFunction` est celui passé par le caller (voir `mod.rs:222` : `function::convert_constructor(ctx, &c.name, ctor, decl.span)` — c'est `decl.span`, soit le span de la **classe**, pas du constructeur spécifique). **Le bug B14 de l'audit est littéralement reproduit dans le HIR builder.**

**Correction** : passer `ctor.span` (le span du `ConstructorDecl` AST) et non `decl.span`.

#### [B15/B16] Pass 4 `check_exceptions` stub + `throw_ctx_stack`

**Statut : ❌ NON CORRIGÉ**
Le fichier `axle_sema/src/analyzer/pass4_exceptions.rs` est toujours un stub (TODO Phase 12). Le HIR builder n'a pas non plus de passe d'exceptions.

#### [B17] Codegen re-décide qu'une class est un pointeur

**Statut : ✅ CORRIGÉ dans le HIR**
`HirType` a `HeapOwned(Box<HirType>)`, `HeapShared(Box<HirType>)`, `Borrow(Box<HirType>)`, `ArenaRef(_, ArenaId)`. `hir_codegen/types.rs` dispatche sur la variante sans inspection.
Audit §S4.4 respecté dans le HIR. ✅
**Mais** : le codegen AST continue de faire du pointer-casting ad-hoc (`axle_codegen/src/emit/expressions/*.rs`). Tant que coexistence.

#### [B18] `unwrap_or_else(|| name.clone())` sur `call_graph` miss

**Statut : ⚡ NOUVEAU PROBLÈME CRÉÉ**
Le HIR builder a la même pathologie : `FunctionId::new(0)` en fallback (cf. R-01). L'audit a été **contourné**, pas corrigé : on remplace une forme de silence (nom brut) par une autre (id 0).

#### [B19/B20/B21/B22/B23/B24] Spans + `span_shift.rs`

**Statut : NON VÉRIFIÉ DANS CE RAPPORT**
`axle_ast/src/span_shift.rs` est hors du scope du diff. À auditer séparément.

#### [B25] `block_has_return` / `if_chain_terminates` manque Match/Switch/TryCatch

**Statut : ❌ NON CORRIGÉ**
`axle_sema/src/analyzer/type_check.rs:685-744` intact. Le HIR builder ne fait pas non plus cette analyse — c'est un gap.

#### [B26] `ArenaAllocate` = `codegen_arena_allocate` qui alloue stack

**Statut : ⚡ PROBLÈME DÉPLACÉ**
`hir_codegen/mem.rs::arena_alloc` = même implémentation que `stack_alloc` = même implémentation que `heap_alloc` (tous routent vers `alloc_and_construct`). L'audit §S4.3 demandait de *distinguer* les trois ; le HIR les unifie silencieusement.

Extrait de `mem.rs` :
```rust
pub(super) fn arena_alloc<'ctx>(
    cg: &mut HirCodegen<'ctx>, ty: TypeId, args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    alloc_and_construct(cg, ty, args, "arena.alloc")  // ← même fn !
}
```

**Correction** : l'audit §3.4 du rapport sema/codegen liste trois comportements distincts :
- `StackAlloc` : `alloca` dans le bloc d'entrée, pas de libération
- `ArenaAlloc` : `arena_alloc(arena_id, size)`, libération au reset
- `HeapAlloc` : `malloc(size)` + refcount init si shared, libération par drop

Ces trois flux doivent émettre des IR différents, pas le même.

#### [B27] `defer_stack: vec![Vec::new()]` init avec frame globale

**Statut : NON VÉRIFIÉ** — `axle_codegen/src/codegen.rs:123` doit être regardé. Le HIR codegen n'a pas encore de defer wiring.

#### [B28] `tests.rs` monolithe de 58K

**Statut : NON VÉRIFIÉ** — à auditer.

#### [B29] `axle_codegen → axle_sema` dépendance

**Statut : ✅ CORRIGÉ**
`axle_codegen` dépend maintenant de `axle_hir` + `axle_sema` (pour `TypedProgram` legacy). Une fois le legacy retiré, dépendance à `axle_sema` retirée. La cible audit §2.2 est en vue.

#### [B30] `impl Analyzer` dans les thèmes `pass2_resolution/`

**Statut : ⚠️ PARTIEL**
Le HIR builder utilise `SemaCtx` partout, fonctions libres. ✅ dans le HIR.
Mais `pass2_resolution/expr_*.rs` continue d'utiliser `impl Analyzer`. Legacy.

### 3.2. Audit `AXLE_ARCHITECTURE_HIERARCHY`

#### §2.2 D1 — `axle_ast → axle_lexer`

**Statut : NON VÉRIFIÉ** (scope hors diff).
Recommandation : vérifier `axle_ast/Cargo.toml`. Si dep présente, la supprimer.

#### §2.2 D2 — `axle_sema → axle_parser + axle_lexer` pour `stdlib_loader`

**Statut : ✅ PARTIELLEMENT CORRIGÉ**
`stdlib_loader.rs` a été supprimé du sema (vu dans le diff ligne 4973). Le `axle_sema/Cargo.toml` devrait avoir les deps `axle_parser` + `axle_lexer` retirées.
**À vérifier** : grep `axle_parser` dans `axle_sema/Cargo.toml`. Si encore présent → ligne morte à retirer.

#### §2.3 — Deux analyses mémoire parallèles

**Statut : ⚠️ PARTIEL**
`axle_safety` a été renommé `axle_memory` (présent dans les crates). Mais `pass5_ownership` dans `axle_sema` existe encore. La fusion prônée par l'audit §2.3 n'est pas faite.

#### §3.2 — Refonte `emit/` vs `ir/` inachevée

**Statut : ✅ CORRIGÉ**
Plus de dossier `ir/`. Seulement `emit/` (AST legacy) et `hir_codegen/` (HIR). Noms clairs.

#### §4.2 — `TypeMapper` god object

**Statut : ✅ CORRIGÉ**
`crates/axle_codegen/src/types/` éclaté en 6 modules : `mapper.rs`, `registry.rs`, `field_layout.rs`, `size.rs`, `predicates.rs`, `defaults.rs`. Audit §4.2 respecté.

#### §4.3 — `structs.rs` god module

**Statut : NON VÉRIFIÉ** (pas dans le diff).

#### §4.6 — Quatre points d'entrée redondants dans `codegen/lib.rs`

**Statut : ⚡ AGGRAVÉ**
Il y en a maintenant **sept** :
```rust
pub fn compile_ast_to_ir(&self, program: &Program) -> Result<String, _>
pub fn compile_to_ir(&self, typed: &TypedProgram) -> Result<String, _>
pub fn compile_hir_to_ir(&self, typed: &TypedProgram) -> Result<String, _>
pub fn compile_hir_to_bitcode(&self, hir: &HirProgram) -> Result<Vec<u8>, _>
pub fn compile_hir_to_bitcode_file(&self, hir: &HirProgram, output: &Path) -> Result<(), _>
pub fn compile_ast_to_binary(&self, program: &Program, output: &Path) -> Result<(), _>
pub fn compile_to_binary(&self, typed: &TypedProgram, output: &Path) -> Result<(), _>
pub fn link_with_stdlib(&self, user_hir: &HirProgram, ...) -> Result<Vec<u8>, _>
pub fn merge_bitcodes(&self, inputs: &[&[u8]]) -> Result<Vec<u8>, _>
```

**Neuf méthodes publiques** pour le même concept. L'audit §4.6 prônait **un** `Compiler::new().with_*().build_to(ir|binary)`. Cette matrice de méthodes a explosé au lieu de se réduire.

### 3.3. Audit `AXLE_STDLIB_REFONTE`

#### [F1] Structure à deux fichiers par module

**Statut : ✅ CORRIGÉ**
`crates/axle_stdlib/axle/` + `crates/axle_stdlib/native/`. Audit §4.2 respecté.

#### [F2] Les impls Rust n'exposent aucun symbole FFI

**Statut : ✅ CORRIGÉ**
Le crate `axle_stdlib_macros` avec le proc-macro `#[axle_native]` est en place. Il émet `#[no_mangle] pub extern "C"`. Audit §5.3 respecté.

#### [F3] Codegen déclare des externs bidon `(ptr, ptr) -> ptr`

**Statut : ⚠️ PARTIEL**
Le HIR codegen (`hir_codegen/builtins.rs::emit_stdlib_system_call`) construit maintenant des signatures typées depuis `system_signature`. Audit §14 respecté pour les 3 system calls.
**Mais** `axle_codegen/src/runtime/stdlib_ffi.rs` existe toujours pour le codegen AST, et son statut est à vérifier. Probablement toujours des `(ptr, ptr) -> ptr`.

#### [F4] Préfixe `__axle_stdlib_` pas référencé côté Rust

**Statut : ✅ CORRIGÉ**
`axle_common::abi::stdlib_symbol::{mangle, mangle_method}` centralise. Les macros Rust `#[axle_native]` produisent les vrais symboles. Audit §7 respecté.

#### [F5] Sema re-parse les `.axle` à chaque compilation

**Statut : ✅ CORRIGÉ**
`stdlib_loader.rs` supprimé. `STDLIB_CACHE` supprimé. Sema consomme `StdlibMetadata` via `OnceLock`.

#### [F6] Tests passent par accident

**Statut : ⚠️ PARTIEL**
Le test mentionné dans l'audit a été mis à jour, mais le **fallback silencieux** dans `collect_stdlib_import` est toujours là (ligne 3791 du diff : `"warning: stdlib module '{}' is not in the embedded catalog (treating as opaque)"`). Un test qui référence un module fantôme continuera de passer par accident.

#### [C4] Hardcoding dispersé (3 endroits listés dans l'audit)

**Statut : ⚠️ PARTIEL**
- `axle_common/src/stdlib.rs` : ✅ supprimé
- `axle_sema/src/analyzer/imports.rs::is_known_builtin` : ⚠️ transformé, mais prélude hardcodé migré vers `hir_builder/builtins.rs`
- `axle_codegen/src/ir/expressions.rs:278` (check `BUILTIN_PRINT`) : ✅ supprimé (plus de `ir/`)

**Nouveau hardcoding introduit** : voir R-02.

#### [C5] `Visibility::Private` jamais enforced

**Statut : ⚠️ PARTIEL**
`SemaCtx.field_layouts` stocke maintenant la `Visibility` par champ (voir `ctx.rs:33`). Mais `hir_builder/expr/access.rs` ne semble pas encore faire la vérification. À confirmer.

### 3.4. Tableau récapitulatif des audits

| Audit | Items totaux | ✅ | ⚠️ | ❌ | ⚡ |
|---|---|---|---|---|---|
| Sema/codegen (30 items B1-B30) | 30 | 6 | 5 | 13 | 6 |
| Architecture hierarchy | 7 principaux | 3 | 2 | 1 | 1 |
| Stdlib refonte (F1-F6, C4, C5) | 8 | 3 | 3 | 0 | 2 |

**Lecture** : pour chaque catégorie, plus de ⚡ nouveau-problème-créé + ❌ non-corrigé que de ✅. Le travail HIR+stdlib a créé un chantier parallèle sans retirer l'ancien.

---

## 4. Doublons, duplications, choses à factoriser

Cette section liste, **par catégorie**, tout ce qui existe en double (ou triple) dans la codebase actuelle — code identique ou quasi-identique fait à plusieurs endroits. Chaque doublon est une invitation à la divergence silencieuse.

### 4.1. Le prélude des builtins — 3 sources de vérité

| Source | Contenu | Utilisé par |
|---|---|---|
| `crates/axle_stdlib/axle/prelude.toml` | `[free_functions]` list | `build.rs` uniquement |
| `crates/axle_sema/src/hir_builder/builtins.rs::BUILTIN_NAMES` | `&[&str]` en dur | `hir_builder::expr::calls` |
| `crates/axle_codegen/src/hir_codegen/builtins.rs::classify()` | `match id.0 → 0..4` | `hir_codegen::calls::lower_call` |

Plus une quatrième source legacy :
- `crates/axle_sema/src/analyzer/builtins.rs` — `register_builtins` pour le symbol_table legacy.

**Solution canonique** : un seul module `axle_hir::prelude` (ou `axle_common::prelude`) qui :

1. Charge `prelude.toml` au *build-time* via `build.rs` de `axle_hir` (ou de `axle_stdlib`).
2. Émet un `const PRELUDE: &[PreludeEntry] = &[...]` généré par le build.
3. Expose :
   ```rust
   pub struct PreludeEntry {
       pub axle_name: &'static str,     // "println"
       pub module: &'static str,        // "std/io"
       pub builtin_id: BuiltinId,       // allocé séquentiellement
       pub ffi_symbol: &'static str,    // "__axle_stdlib_io_println"
   }
   pub fn lookup_by_name(name: &str) -> Option<&'static PreludeEntry>;
   pub fn lookup_by_id(id: BuiltinId) -> Option<&'static PreludeEntry>;
   ```
4. Les 3 sites d'usage actuels deviennent :
   - Sema HIR builder : `prelude::lookup_by_name(name).map(|e| e.builtin_id)`.
   - HIR codegen : `prelude::lookup_by_id(id)` → récupère `ffi_symbol`, émet extern typé.
   - Legacy analyzer builtins : dérive sa liste du même module.

**Bénéfice** : ajouter `debug` au prélude = 1 ligne dans `prelude.toml`. Zéro code Rust à changer.

### 4.2. Signature FFI system (exit, sleep, now) — 2 sources

**Dans `hir_codegen/builtins.rs::system_signature`** :
```rust
match short_name {
    "exit"  => void_ty.fn_type(&[i32_ty.into()], false),
    "sleep" => void_ty.fn_type(&[i64_ty.into()], false),
    "now"   => i64_ty.fn_type(&[], false),
    ...
}
```

**Dans `axle_common/src/abi.rs::RUNTIME_FUNCTIONS`** :
```rust
RuntimeFnDef {
    axle_name: fn_name::EXIT,
    llvm_symbol: symbol::EXIT,   // "__axle_exit" — DIFFERENT MANGLING
    params: &[ParamTy::I32],
    ret: ReturnTy::Void,
},
```

**Deux problèmes** :
1. **Duplication** : la signature `(i32) → void` pour `exit` existe aux deux endroits.
2. **Mangling divergent** : `axle_common::symbol::EXIT = "__axle_exit"` vs `hir_codegen::emit_stdlib_system_call` qui calcule `__axle_stdlib_system_exit`. Ces deux noms désignent des choses **différentes** (runtime natif vs stdlib FFI) mais ni la doc ni le code ne le dit clairement.

**Solution** :
- Une **table unique** des signatures, consultée par les deux codegens.
- Un commentaire explicite dans `abi.rs` distinguant "runtime natif" (`__axle_*`) vs "stdlib FFI" (`__axle_stdlib_*`).
- **Supprimer** la table `RUNTIME_FUNCTIONS` une fois que toutes ces fonctions sont reroutées via la stdlib (c'est le sens de l'audit stdlib §P4).

### 4.3. `method_tables` stockée 2 fois

- `SemaCtx::method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>` — nom → (MethodId, FunctionId).
- `HirCodegen::method_tables: HashMap<u32, Vec<u32>>` — raw ids.

Ces deux tables contiennent la même information dans deux formats différents. Le codegen reconstruit la sienne en walkant le HIR :

```rust
// hir_codegen/mod.rs:163
for (type_id, def) in &hir.types {
    if let axle_hir::HirTypeDef::Class { name, methods, .. } = def {
        // ...
        self.method_tables.insert(type_id.0, methods.iter().map(|m| m.0).collect());
    }
}
```

Le sema a déjà cette info. **Le HIR devrait la porter directement**.

**Solution** : `HirProgram` gagne un champ `pub method_tables: HashMap<TypeId, Vec<FunctionId>>`. Rempli par le HIR builder, consommé par codegen. Zéro reconstruction.

### 4.4. Lookup de constructeur — 2 conventions

**Dans `hir_builder/mod.rs:137`** :
```rust
ClassMember::Constructor(_) => {
    let key = format!("{}::__ctor", c.name);   // "MyClass::__ctor"
    ctx.functions_by_name.insert(key, FunctionId::new(next_fn));
}
```

**Dans `hir_codegen/mod.rs:165`** :
```rust
let ctor_name = format!("{}::__ctor", name);   // même format, ok
if let Some(idx) = hir.functions.iter().position(|f| f.name == ctor_name) {
    self.constructors.insert(type_id.0, idx);
}
```

**Deux `format!` identiques dans deux crates différentes.** Si un jour on change la convention (`__init`, `constructor`, `new`), il faut changer les deux. Et le test de roadmap qui utilise `"Box::__ctor"` aussi.

**Solution** : une constante partagée et une fonction mangling.

```rust
// axle_hir/src/naming.rs (nouveau module)
pub const CTOR_SUFFIX: &str = "::__ctor";
pub const DTOR_SUFFIX: &str = "::__dtor";

pub fn ctor_name(class_name: &str) -> String {
    format!("{}{}", class_name, CTOR_SUFFIX)
}
pub fn dtor_name(class_name: &str) -> String {
    format!("{}{}", class_name, DTOR_SUFFIX)
}
pub fn method_name(class_name: &str, method_name: &str) -> String {
    format!("{}::{}", class_name, method_name)
}

// Le mangling FFI pour la stdlib reste dans axle_common::abi::stdlib_symbol ;
// ces deux-là sont la version "nom Axle" (lisible, pour HashMap keys).
```

### 4.5. Mangling stdlib appliqué 2 fois

**Dans `axle_stdlib/build.rs::rewrite_stdlib_names`** :
```rust
for f in hir.functions.iter_mut() {
    if let Some((class, method)) = f.name.split_once('.') {
        f.name = axle_common::abi::stdlib_symbol::mangle_method(
            module_path, class, method,
        );
    } else {
        f.name = axle_common::abi::stdlib_symbol::mangle(module_path, &f.name);
    }
}
```

**Dans `hir_codegen/misc.rs::emit_string_concat_pair`** :
```rust
let ffi_name = stdlib_symbol::mangle("std/io", "__string_concat");
```

Et encore dans `hir_codegen/builtins.rs::emit_stdlib_system_call` :
```rust
let mangled = stdlib_symbol::mangle("std/system", short_name);
```

**Le principe est respecté** (tous passent par `axle_common::abi::stdlib_symbol`), c'est bien. ✅
**Mais** le nom du module (`"std/io"`, `"std/system"`) reste une chaîne hardcodée au point d'appel. L'audit stdlib §P5 demande zéro hardcoding.

**Solution** : les clés doivent venir de `StdlibMetadata` ou de constantes centrales :

```rust
// axle_hir/src/stdlib_metadata.rs ou axle_common
pub mod module_path {
    pub const IO: &str = "std/io";
    pub const SYSTEM: &str = "std/system";
    pub const CONCURRENT: &str = "std/concurrent";
    pub const COLLECTIONS: &str = "std/collections";
    pub const NET: &str = "std/net";
}
```

### 4.6. Patterns `llvm_err` répétés partout

Chaque fichier de `hir_codegen/` définit :
```rust
fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError { message: e.to_string() }
}
```

**Doublé au moins 5 fois** (vérifiable par grep). Pur boilerplate.

**Solution** : `axle_codegen/src/error.rs` gagne une méthode :
```rust
impl CodegenError {
    pub fn from_builder(e: inkwell::builder::BuilderError) -> Self {
        Self::LlvmError { message: e.to_string() }
    }
}
```

Ou un `From<BuilderError>` impl, qui permet le `?` direct. Encore mieux.

### 4.7. `zero_of(ty)` — pattern répété

**Dans `hir_codegen/misc.rs:2394`** :
```rust
fn zero_of(ty: inkwell::types::BasicTypeEnum) -> BasicValueEnum {
    match ty {
        BasicTypeEnum::IntType(it)    => it.const_zero().into(),
        BasicTypeEnum::FloatType(ft)  => ft.const_zero().into(),
        BasicTypeEnum::PointerType(pt)=> pt.const_null().into(),
        BasicTypeEnum::ArrayType(at)  => at.const_zero().into(),
        BasicTypeEnum::StructType(st) => st.const_zero().into(),
        BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
    }
}
```

Ce helper a toutes les chances d'exister aussi dans `hir_codegen/mem.rs::alloc_zero_init` et dans `aggregates.rs`. À centraliser dans `hir_codegen/mod.rs` comme méthode `impl HirCodegen`:
```rust
impl<'ctx> HirCodegen<'ctx> {
    pub(crate) fn zero_of(&self, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> { ... }
}
```

### 4.8. Ctor recherché par `position()` linéaire

**Dans `hir_codegen/mod.rs:166`** :
```rust
if let Some(idx) = hir.functions.iter().position(|f| f.name == ctor_name) {
    self.constructors.insert(type_id.0, idx);
}
```

Pour N classes, c'est **O(N × F)** où F est le nombre de fonctions. À l'échelle (10 000 fonctions, 500 classes) c'est 5 M comparaisons de chaînes.

**Solution** : indexer une fois :
```rust
let fn_by_name: HashMap<&str, usize> = hir.functions.iter()
    .enumerate()
    .map(|(i, f)| (f.name.as_str(), i))
    .collect();
for (type_id, def) in &hir.types {
    if let HirTypeDef::Class { name, methods, .. } = def {
        if let Some(&idx) = fn_by_name.get(naming::ctor_name(name).as_str()) {
            self.constructors.insert(type_id.0, idx);
        }
    }
}
```

### 4.9. `HirTypeRef` (metadata) vs `HirType` (code) — conversion partielle

Dans `build.rs::hir_type_to_ref` on convertit `HirType → HirTypeRef`. **Mais la route inverse** n'existe pas, et certains cas du `hir_type_to_ref` perdent l'information :

```rust
T::User(_) | T::Function(_) => R::Void,    // ← perte d'info silencieuse
```

Un type user défini dans la stdlib (ex: `class File { ... }`) devient `Void` dans les metadata. Conséquence : le consumer sema de `StdlibMetadata` ne pourra **jamais** type-checker précisément un `File` importé.

**Solution** : enrichir `HirTypeRef::User(String)` avec le nom qualifié (`"std/io::File"`) — le field existe déjà (`User(String)`) mais on y écrit `Void`. Donc :

```rust
T::User(type_id) => {
    // Lookup le nom de ce TypeId dans le HirProgram source
    let name = resolve_type_name(compiled_hir, *type_id);
    R::User(name)
}
```

---

## 5. Constantes & chaînes hardcodées à centraliser

Inventaire des chaînes magiques disséminées. Chacune devrait vivre dans un module `const`.

### 5.1. Suffixes de mangling internes

Actuellement disséminés :

```rust
// hir_builder/mod.rs:137
let key = format!("{}::__ctor", c.name);

// hir_builder/mod.rs:143
let key = format!("{}::__dtor", c.name);

// hir_codegen/mod.rs:165
let ctor_name = format!("{}::__ctor", name);

// hir_codegen/mem.rs:2157
// test: expects "Box::__ctor" in the IR string
```

**Proposition** — module `axle_hir::naming` :

```rust
//! Naming conventions for synthetic HIR functions.
//!
//! These are HIR-internal — distinct from FFI mangling (which lives
//! in `axle_common::abi::stdlib_symbol`). Used as HashMap keys in
//! the HIR builder's `functions_by_name` and looked up identically
//! by the HIR codegen.

/// Separator for qualified names. `ClassName` ++ SEP ++ `methodName`.
pub const QUALIFIED_SEP: &str = "::";

/// Suffix for the synthesized constructor of a class.
pub const CTOR_SUFFIX: &str = "::__ctor";

/// Suffix for the synthesized destructor of a class.
pub const DTOR_SUFFIX: &str = "::__dtor";

pub fn qualify(class: &str, member: &str) -> String { ... }
pub fn ctor_of(class: &str) -> String { ... }
pub fn dtor_of(class: &str) -> String { ... }

pub fn strip_qualifier(qualified: &str) -> Option<(&str, &str)> {
    qualified.split_once(QUALIFIED_SEP)
}
```

### 5.2. Noms de modules stdlib

Hardcodés au point d'appel :

```rust
stdlib_symbol::mangle("std/io", "__string_concat")      // misc.rs
stdlib_symbol::mangle("std/system", short_name)         // builtins.rs
```

**Proposition** — module `axle_common::stdlib_paths` ou `axle_hir::module_path` :

```rust
pub const STD_IO: &str = "std/io";
pub const STD_SYSTEM: &str = "std/system";
pub const STD_CONCURRENT: &str = "std/concurrent";
pub const STD_COLLECTIONS: &str = "std/collections";
pub const STD_NET: &str = "std/net";
```

**Meilleur encore** : générer cette liste à partir de `prelude.toml` / des fichiers `axle/*.axle`. Le build script connaît déjà les noms.

### 5.3. Suffixes réservés du prélude

Actuellement le code sema vérifie :
```rust
// hir_builder/mod.rs:105
if !ctx.is_stdlib_module && ctx.prelude_has(&f.name) { ... }
```

Et :
```rust
// identifier.rs — à confirmer
if name.starts_with("__") && !ctx.current_module_is_stdlib() { ... }
```

**Proposition** :
```rust
// axle_hir::naming
pub const INTERNAL_PREFIX: &str = "__";

pub fn is_reserved_identifier(name: &str) -> bool {
    name.starts_with(INTERNAL_PREFIX)
}
```

### 5.4. `BuiltinId` comme nombres magiques dans les tests

Le test :
```rust
let stmts = vec![HirStmt::new(
    HirStmtKind::Expression(call_builtin(1, vec![int42], HirType::Unit)),  // 1 = Println
    sp(),
)];
```

**`1` est magique.** Si quelqu'un réordonne `BUILTIN_NAMES`, le test passe encore en testant autre chose.

**Proposition** : exposer des constantes dans `axle_hir::builtin_ids` :
```rust
pub const BUILTIN_PRINT: BuiltinId = BuiltinId::new(0);
pub const BUILTIN_PRINTLN: BuiltinId = BuiltinId::new(1);
// ...
```

Mieux encore — **une table typée** partagée :
```rust
pub enum Builtin {
    Print, Println, Exit, Sleep, Now,
}
impl Builtin {
    pub fn id(self) -> BuiltinId { ... }
    pub fn name(self) -> &'static str { ... }
    pub fn from_id(id: BuiltinId) -> Option<Self> { ... }
}
```

Alors :
```rust
let call = call_builtin(Builtin::Println.id(), vec![int42], HirType::Unit);
```

Immuable au réarrangement.

### 5.5. Les noms de labels LLVM

Vus dans `hir_codegen/builtins.rs` :
- `"print"`, `"println.nl"`, `"cstr"`, `"print.sext"`, `"print.fpext"`, `"call.{short_name}"`, `"str.concat"`

Vus dans `hir_codegen/mem.rs` :
- `"heap.alloc"`, `"stack.alloc"`, `"arena.alloc"`, `"ctor"`

Vus dans `hir_codegen/misc.rs` :
- `"match.merge"`, `"match.slot"`, `"match.arm{}"`, `"match.next{}"`, `"match.eq"`, `"match.val"`

**Proposition** — `hir_codegen/labels.rs` :

```rust
//! LLVM instruction name labels used throughout hir_codegen.
//!
//! Keeping them in one place guarantees consistency when grep-ing
//! LLVM IR and standardizes debugging.

pub const LL_ALLOC_HEAP: &str  = "heap.alloc";
pub const LL_ALLOC_STACK: &str = "stack.alloc";
pub const LL_ALLOC_ARENA: &str = "arena.alloc";
pub const LL_CTOR_CALL: &str   = "ctor.call";

pub const LL_MATCH_MERGE: &str = "match.merge";
pub const LL_MATCH_SLOT: &str  = "match.slot";
pub const LL_MATCH_EQ: &str    = "match.eq";
pub const LL_MATCH_VAL: &str   = "match.val";
pub fn ll_match_arm(i: usize) -> String { format!("match.arm{}", i) }
pub fn ll_match_next(i: usize) -> String { format!("match.next{}", i) }
// ...
```

### 5.6. Format specifiers printf

Dans `hir_codegen/builtins.rs::format_for` :
```rust
HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool => "%d",
HirType::I64 => "%ld",
HirType::F32 | HirType::F64 => "%f",
HirType::Char => "%c",
HirType::String => "%s",
```

Ces format strings sont aussi utilisées (probablement) dans `axle_codegen/src/emit/output.rs` (le legacy codegen). **À vérifier et dédupliquer.**

Proposition : `axle_codegen/src/runtime/printf_formats.rs` centralisant la table.

---

## 6. Le problème de la triple cohabitation des codegens

Aujourd'hui **trois codegens cohabitent** :

```
axle_codegen/
├── emit/                   ← CODEGEN #1 : AST → LLVM (legacy, production)
│   ├── statements.rs
│   ├── operators.rs
│   ├── expressions/
│   ├── loops/
│   └── ...
│
├── hir_codegen/            ← CODEGEN #2 : HIR → LLVM (nouveau, partiel)
│   ├── stmt.rs
│   ├── expr.rs
│   ├── calls.rs
│   ├── builtins.rs
│   └── ...
│
└── runtime/stdlib_ffi.rs   ← CODEGEN #3 : declaration des externs stdlib
```

### 6.1. Pourquoi c'est un problème

**Divergence silencieuse** : la règle string-concat est appliquée à deux endroits différents (cf. audit B8) ; la signature de `exit` est dérivée à trois endroits. Si un codegen est mis à jour et pas l'autre, on compile, les tests qui utilisent A passent, les tests qui utilisent B passent — mais **en production** l'utilisateur a un comportement différent selon que `compile_to_ir` ou `compile_to_binary` est appelé.

**Cas concret déjà observable** :

```rust
// axle_codegen/src/compiler.rs
pub fn compile_to_ir(&self, typed: &TypedProgram) -> Result<String, _> {
    if !force_ast && typed.hir.is_some() {
        return self.compile_hir_to_ir(typed);   // ← CODEGEN #2
    }
    // ... CODEGEN #1 ...
}

pub fn compile_to_binary(&self, typed: &TypedProgram, output: &Path) -> Result<(), _> {
    // Pas de check hir — TOUJOURS CODEGEN #1
    codegen.load_typed_program(typed);
    codegen.compile(&typed.program)?;
    self.finalize_to_binary(&context, &codegen, output)
}
```

**Un utilisateur qui teste avec `axle build --emit-ir` verra le HIR codegen. Un utilisateur qui fait `axle build --output binary` verra l'AST codegen.** Résultats potentiellement différents pour le même source.

### 6.2. Solution — un seul codegen, approche en T

```
         ┌─────────────────────────────┐
         │      AST (parser output)    │
         └─────────────┬───────────────┘
                       │
                       ▼
         ┌─────────────────────────────┐
         │   axle_sema::analyze        │
         │   AST → HirProgram          │
         │   (unique source de HIR)    │
         └─────────────┬───────────────┘
                       │
                       ▼
         ┌─────────────────────────────┐
         │   axle_memory::analyze      │
         │   HirProgram → HirProgram   │
         │   (passes escape, owner,    │
         │   storage, drop insertion)  │
         └─────────────┬───────────────┘
                       │
                       ▼
         ┌─────────────────────────────┐
         │   axle_codegen::Compiler    │
         │      ┌───────┴────────┐     │
         │      ▼                ▼     │
         │  compile_to_ir    compile_  │
         │                   to_binary │
         │   (tous deux consomment    │
         │    le MÊME HirProgram)     │
         └─────────────────────────────┘
```

**Action pragmatique** (étape par étape) :

1. **Faire que `compile_to_binary` route via HIR quand disponible**, symétriquement à `compile_to_ir`. Zéro risque : le comportement actuel est conservé quand `hir.is_none()`.

2. **Supprimer l'env var `AXLE_CODEGEN=ast`**. C'est un bypass dangereux ; le HIR doit être la route par défaut dès qu'il est complet pour le test donné.

3. **Geler `emit/*` aux seuls features non encore couverts par `hir_codegen/*`** :
   - Sync/TryCatch/Throw
   - Closures / Lambda avec captures
   - Async (Spawn/Await)
   - Match avec destructuring
   - ForOf/ForIn itératifs

   Pour chaque feature AST-seule, ajouter un guard `panic!("feature X needs HIR codegen — not yet migrated")` en mode release si HIR appelé.

4. **Mesurer la couverture HIR** via tests : toute nouvelle ligne de `compile_fail` / `compile_pass` doit être exécutée par *les deux* chemins, identifier les différences.

5. **Supprimer `emit/*`** module par module quand sa contrepartie HIR existe.

### 6.3. Plan détaillé migration codegen

```
Phase 1 : Parité HIR pour les 80% faciles (2 sem)
  ├── HIR Match avec pattern Literal ✅ (déjà fait)
  ├── HIR StringConcat avec vraie FFI ✅ (déjà fait)
  ├── HIR HeapAlloc avec ctor call ✅ (déjà fait)
  ├── HIR Method dispatch via method_tables ✅
  └── HIR Free / Unset / Break / Continue — à compléter

Phase 2 : Parité des 20% difficiles (3 sem)
  ├── HIR TryCatch + Throw (pass5_exceptions doit être réel avant)
  ├── HIR Sync (lock + body)
  ├── HIR ForOf / ForIn itératifs (pas juste `bind_for_pattern` zero)
  ├── HIR Closures (variables capturées, allocation stockage)
  └── HIR Spawn / Await / AsyncBlock

Phase 3 : Retrait legacy (1 sem)
  ├── Supprimer emit/ fichier par fichier (les tests doivent rester verts)
  ├── Supprimer load_typed_program, current_param_types, get_expr_type (audit S5.1/S5.2)
  ├── Supprimer AXLE_CODEGEN env var
  └── Supprimer les compile_{ast,typed}_to_{ir,binary} variantes
```

À la fin, la surface publique de `Compiler` devient :

```rust
impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self;
    pub fn with_target(self, t: TargetSpec) -> Self;
    pub fn with_opt_level(self, lvl: OptLevel) -> Self;

    pub fn compile_to_ir(&self, hir: &HirProgram) -> Result<String, Vec<CodegenError>>;
    pub fn compile_to_bitcode(&self, hir: &HirProgram) -> Result<Vec<u8>, Vec<CodegenError>>;
    pub fn compile_to_binary(&self, hir: &HirProgram, output: &Path) -> Result<(), Vec<CodegenError>>;

    pub fn link_bitcodes(parts: &[&[u8]]) -> Result<Vec<u8>, Vec<CodegenError>>;
}
```

**Quatre méthodes publiques.** Aucune ne prend `TypedProgram` ou `&Program`. Audit §4.6 enfin respecté.

---

## 7. Le problème des sentinelles `TypeId(0)` / `FunctionId(0)`

C'est le red flag #1 — détaillons pourquoi c'est si grave et comment l'éliminer.

### 7.1. Inventaire des sites

Grep sur la codebase actuelle révèle **10 fallbacks silencieux** :

| Fichier | Ligne | Cas | Impact |
|---|---|---|---|
| `hir_builder/expr/calls.rs` | 38 | `Identifier` inconnu | `Call{target:Function(0)}` |
| `hir_builder/expr/calls.rs` | 43 | Callee non-identifier | idem |
| `hir_builder/expr/calls.rs` | 104 | Method non résolue | `Method{class:0, method:0}` |
| `hir_builder/expr/allocation.rs` | 35, 60, 105 | Type `new X` inconnu | `HeapAlloc{ty: TypeId(0)}` etc. |
| `hir_builder/expr/access.rs` | 64 | Champ sans classe résolue | `Field{origin: TypeId(0)}` |
| `hir_builder/expr/lvalue.rs` | 46 | Idem côté lvalue | idem |
| `hir_builder/expr/scoped_path.rs` | 31-32 | `Namespace::Name` inconnu | `ScopedPath{namespace: TypeId(0)}` |

### 7.2. Scénario de bug concret

Considérons ce programme :

```axle
class Logger {
    fn println(msg: string) : void {
        // ...
    }
}

class User {
    name : string,
}

fn main() : void {
    let u : User = new User();
    u.logout();    // ← méthode inexistante sur User !
}
```

**Comportement actuel (avec fallback)** :
1. Le parser produit l'AST.
2. Le HIR builder `method_call(ctx, u, "logout", ...)` :
   - `receiver.ty = User(TypeId(1))` (User est allouée avant Logger)
   - `resolve_method(ctx, TypeId(1), "logout")` → `None`
   - `.unwrap_or((TypeId::new(0), MethodId::new(0), FunctionId::new(0)))`
3. Le HIR contient `Call { target: Method { class: TypeId(0), method: MethodId(0) } }`.
4. Le HIR codegen regarde `method_tables[0]` → **c'est la table de la classe `Logger`** (première classe allouée).
5. Il regarde `method_tables[0][0]` → `FunctionId` de `Logger::println`.
6. Il émet `call @Logger_println(...)` avec des arguments du mauvais type.
7. **LLVM verify échoue ou le programme segfaulte au runtime**, avec un message qui n'a rien à voir avec le vrai problème (`undefined method 'logout' on User`).

**Dans le meilleur cas** le code plante tôt. **Dans le pire cas** il exécute une fonction arbitraire avec des args corrompus. Ce genre de bugs consomme des jours à débugger.

### 7.3. Correction — option A (conservative, petit diff)

Remplacer partout `unwrap_or(*Id::new(0))` par un appel qui **émet un SemanticError** et retourne un `HirExpr::Error`.

```rust
// hir_builder/expr/calls.rs — AVANT
HirCallTarget::Function(FunctionId::new(0))

// APRÈS
{
    ctx.err(SemanticError::new(
        ErrorCode::E0002,
        format!("undefined function '{}'", name),
        span,
    ));
    return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
}
```

**Avantage** : simple, minimaliste. Le HIR contient un `HirExprKind::Error` clairement identifié, codegen peut le matcher et émettre un placeholder explicite.

**Désavantage** : la variante `HirExprKind::Error` existe bien (`expr.rs:56`), mais il faut que codegen la gère :

```rust
// hir_codegen/expr.rs
HirExprKind::Error => {
    // Sema a déjà émis une erreur — émettre un i8 zéro, laisser
    // l'analyse downstream continuer sans crash.
    Ok(cg.context.i8_type().const_zero().into())
}
```

### 7.4. Correction — option B (robuste, gros diff)

Changer la signature du HIR builder pour que les erreurs soient des **arrêts durs** :

```rust
// avant
pub fn convert_expression(ctx: &mut SemaCtx, e: &AstExpr) -> HirExpr

// après
pub fn convert_expression(ctx: &mut SemaCtx, e: &AstExpr) -> Result<HirExpr, SemanticError>
```

Un sema-error remonte alors jusqu'au haut du builder, on n'émet jamais un HIR incomplet.

**Désavantage** : empêche l'accumulation d'erreurs (on s'arrête au premier), contrairement à l'audit §S1.7 (B3). Donc **non recommandé**.

### 7.5. Correction — option C (idéale, cf. audit §5.1 exemple C.1)

L'audit §5.1 prône :

```rust
pub fn check_identifier_call(ctx: &mut SemaCtx, name: &str, ...) -> HirExpr {
    if let Some(local) = ctx.scope.lookup_local(name) { ... }
    if let Some(global_fn) = ctx.scope.lookup_global_function(name) { ... }
    // E0002 — rapporté par l'erreur accumulator
    ctx.err(SemanticError::undefined_variable(name, span));
    HirExpr::error_of(ctx.alloc_node_id(), HirType::Error, span)  // ← variant Error avec type Error
}
```

Notez `HirType::Error` : un type distinct qui **signale** à tous les consumers "cet expression a eu un problème". Le codegen ne voit jamais de `Error` en entrée propre — il voit un `HirType::Error` et délègue à un handler dédié qui émet un placeholder.

**Solution recommandée** : option A (simple) + **l'invariant strict** que le codegen **n'est jamais appelé si `ctx.errors` est non-vide**. C'est déjà le cas :

```rust
// hir_builder/mod.rs::build_with_ctx
let errors = ctx.take_errors();
if errors.is_empty() {
    Ok(ctx.program)
} else {
    Err(errors)
}
```

Donc : tant que le HIR builder rapporte l'erreur (option A), codegen ne voit jamais un HIR corrompu en prod. Les sentinelles deviennent inutiles.

### 7.6. Plan d'élimination des sentinelles

**Pour chaque site listé §7.1** :

```rust
// Pattern de remplacement canonique :

// 1. Résoudre
let resolved = ctx.lookup_X(name);

// 2. Si échec, émettre une erreur et retourner HirExpr::error
let x = match resolved {
    Some(id) => id,
    None => {
        ctx.err(SemanticError::undefined_X(name, span));
        return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
    }
};

// 3. Construire l'expression avec l'id résolu
HirExpr::new(ctx.alloc_hir_node_id(), span, ty, HirExprKind::...)
```

**Checklist concrète** :

- [ ] `hir_builder/expr/calls.rs:38` — emit `E0002 undefined function`
- [ ] `hir_builder/expr/calls.rs:43` — emit `E0019 callee expression is not a function`
- [ ] `hir_builder/expr/calls.rs:104` — emit `E0024 method '{method}' not found on type '{receiver_ty}'`
- [ ] `hir_builder/expr/allocation.rs:35` — emit `E0009 undefined type '{name}'`
- [ ] `hir_builder/expr/allocation.rs:60` — idem
- [ ] `hir_builder/expr/allocation.rs:105` — idem
- [ ] `hir_builder/expr/access.rs:64` — emit `E0022 field '{field}' not found on type '{ty}'`
- [ ] `hir_builder/expr/lvalue.rs:46` — idem
- [ ] `hir_builder/expr/scoped_path.rs:31-32` — emit `E0018 undefined namespace '{ns}'`

Chaque site : < 5 lignes de code. Total diff : ~50 lignes. **Haut ROI.**

### 7.7. Enforcement par assertion debug

Ajouter dans `HirProgram` :

```rust
impl HirProgram {
    /// Check que tous les ids référencés existent. Appelé en
    /// debug-build à la fin du build_hir et au début de codegen.
    #[cfg(debug_assertions)]
    pub fn assert_well_formed(&self) {
        let max_type_id = self.types.len() as u32;
        let max_fn_id = self.functions.len() as u32;
        // Walk every expr, check every id < max_*.
        for f in &self.functions {
            walk_expr(&f.body, |e| {
                match &e.kind {
                    HirExprKind::Call { target: HirCallTarget::Function(id), .. } => {
                        assert!(id.0 < max_fn_id,
                            "FunctionId({}) out of range (max {})", id.0, max_fn_id);
                    }
                    // ... etc pour chaque variante avec ids ...
                }
            });
        }
    }
}
```

Un test rouge immédiat sur **tout** id invalide, avec un message précis. Zéro coût en release.

---

## 8. Le problème du prélude hardcodé (violation P4/P5 de l'audit stdlib)

L'audit stdlib §P4 dit :
> Il n'y a **pas** de concept "builtin" spécial dans le compilateur. Il y a un **prélude** : un ensemble de fonctions stdlib auto-importées dans chaque fichier Axle. Contenu défini par la metadata stdlib, pas par le code compilateur.

L'audit §P5 dit :
> Après refonte, les éléments suivants sont **générés** par le build de la stdlib, pas maintenus à la main : [...] Liste des modules, Symboles du prélude, [...]

**Aujourd'hui** : le prélude est dans `prelude.toml` **et** dans `axle_sema::hir_builder::builtins::BUILTIN_NAMES` **et** dans `axle_codegen::hir_codegen::builtins::classify`. Le build script lit `prelude.toml` pour remplir `StdlibMetadata`, mais le HIR builder ignore cette metadata pour ses builtins et se fie à sa propre liste.

### 8.1. Diagnostic précis

Dans `hir_builder/expr/calls.rs` :

```rust
let target = match &callee.kind {
    ExpressionKind::Identifier(name) => {
        if let Some(id) = builtins::lookup(name) {       // ← source #1
            HirCallTarget::Builtin(id)
        } else if let Some(id) = ctx.functions_by_name.get(name).copied() {
            HirCallTarget::Function(id)
        } else {
            HirCallTarget::Function(FunctionId::new(0))  // ← sentinelle R-01
        }
    }
    // ...
};
```

`builtins::lookup(name)` regarde `BUILTIN_NAMES` (hardcodé). Il *devrait* regarder `ctx.stdlib_meta.prelude.free_functions`.

### 8.2. Solution proposée

#### 8.2.1. Unifier le lookup sema via la metadata

```rust
// axle_sema/src/hir_builder/expr/calls.rs
pub fn function_call(
    ctx: &mut SemaCtx,
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let target = match &callee.kind {
        ExpressionKind::Identifier(name) => {
            resolve_callee(ctx, name, span)
        }
        _ => {
            let _ = convert_expression(ctx, callee);
            ctx.err(SemanticError::callee_not_callable(callee.span));
            return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
        }
    };
    let hir_args = args.iter().map(|a| convert_expression(ctx, a)).collect();
    let ty = resolve_return_type(ctx, &target);
    HirExpr::new(ctx.alloc_hir_node_id(), span, ty, HirExprKind::Call { target, args: hir_args })
}

fn resolve_callee(ctx: &mut SemaCtx, name: &str, span: Span) -> HirCallTarget {
    // Priorité stricte, ordre documenté :
    //   1. locaux (shadow interdit par ailleurs)
    //   2. paramètres
    //   3. user top-level functions
    //   4. prelude (depuis StdlibMetadata)
    //   5. sinon erreur
    if let Some(local) = ctx.scope.lookup_local(name) {
        // local - rarely a callable; treat as future closure call
        // For now, keep as function lookup fallthrough.
    }
    if let Some(id) = ctx.functions_by_name.get(name).copied() {
        return HirCallTarget::Function(id);
    }
    if let Some(builtin_id) = ctx.prelude_builtin_id(name) {
        return HirCallTarget::Builtin(builtin_id);
    }
    ctx.err(SemanticError::undefined_function(name, span));
    HirCallTarget::Function(FunctionId::new(0))  // dernier recours avec error déjà poussé
}
```

Et dans `SemaCtx` :

```rust
impl SemaCtx {
    /// Look up a prelude function name and return its BuiltinId if
    /// the stdlib metadata has it. Replaces the hardcoded
    /// `hir_builder::builtins::lookup`.
    pub fn prelude_builtin_id(&self, name: &str) -> Option<BuiltinId> {
        // Iterate modules → find any native fn with this axle name
        // listed in prelude.free_functions.
        self.stdlib_meta.prelude.free_functions
            .get(name)
            .and_then(|qn| {
                // Find its index among all builtin functions
                // (builtin = native fn from a prelude-contributing module)
                self.stdlib_meta.prelude_builtin_index(name)
            })
            .map(BuiltinId::new)
    }
}

impl StdlibMetadata {
    /// Stable index of a prelude function in the flat builtin list.
    /// Used as the `BuiltinId.0` — deterministic across compilations
    /// of the same `stdlib_meta.bin`.
    pub fn prelude_builtin_index(&self, name: &str) -> Option<u32> {
        // Iterate free_functions in a stable order (BTreeMap, or
        // sorted keys) so the index is reproducible.
        let mut names: Vec<&str> = self.prelude.free_functions
            .keys().map(|s| s.as_str()).collect();
        names.sort_unstable();
        names.iter().position(|n| *n == name).map(|i| i as u32)
    }
}
```

#### 8.2.2. Unifier le codegen via la metadata

Le HIR codegen (`hir_codegen/builtins.rs`) ne fait plus de `match id.0 → 0..4` mais :

```rust
pub(super) fn lower_builtin_call<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    id: BuiltinId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // `cg` gains a reference to the stdlib metadata, threaded from
    // Compiler::new-with-metadata.
    let entry = cg.stdlib_meta.prelude_entry_by_id(id)
        .ok_or_else(|| CodegenError::Internal {
            message: format!("BuiltinId({}) not in stdlib prelude", id.0)
        })?;

    // Special cases: print/println go through printf instead of
    // a direct extern call (runtime formatting concern).
    if matches!(entry.axle_name.as_str(), "print" | "println") {
        return emit_print_via_printf(cg, args, entry.axle_name == "println");
    }

    // All others: call the mangled FFI symbol with the stored signature.
    emit_ffi_call(cg, &entry.ffi_symbol, &entry.params, &entry.return_type, args)
}
```

Cela requiert que `HirCodegen` reçoive la `StdlibMetadata` — et **elle peut être la même** que celle du sema, puisqu'on l'a déjà désérialisée une fois.

#### 8.2.3. Propagation de la metadata dans `Compiler`

```rust
pub struct Compiler {
    module_name: String,
    target: Option<TargetSpec>,
    stdlib_meta: Option<Arc<StdlibMetadata>>,   // ← nouveau
}

impl Compiler {
    pub fn with_stdlib(mut self, meta: Arc<StdlibMetadata>) -> Self {
        self.stdlib_meta = Some(meta);
        self
    }
}
```

Alors :
```rust
// axle_cli/src/pipeline.rs
let stdlib_meta = Arc::new(stdlib_metadata().cloned().unwrap_or_default());
let hir = axle_sema::analyze_with_stdlib(&program, (*stdlib_meta).clone())?;
let ir = Compiler::new(path)
    .with_stdlib(stdlib_meta)
    .compile_to_ir(&hir)?;
```

### 8.3. Suppression de `BUILTIN_NAMES`

Une fois le pipeline ci-dessus en place, **supprimer** :
- `axle_sema/src/hir_builder/builtins.rs::BUILTIN_NAMES` (const + fn `lookup`)
- `axle_codegen/src/hir_codegen/builtins.rs::classify` (match hardcodé)
- `axle_sema/src/analyzer/builtins.rs` (si encore présent)

Il ne reste qu'**une** source : `prelude.toml` → `StdlibMetadata`.

### 8.4. Failure mode durci

Si `StdlibMetadata` est corrompue ou vide (absence du fichier `stdlib_meta.bin`), le pipeline **doit échouer tôt**, pas silencieusement. Actuellement :

```rust
// axle_cli/src/pipeline.rs
fn stdlib_metadata() -> Option<&'static StdlibMetadata> {
    CELL.get_or_init(|| {
        bincode::deserialize::<StdlibMetadata>(axle_stdlib::STDLIB_METADATA).ok()
    }).as_ref()
}
```

**Le `.ok()` swallow l'erreur de deserialization.** Audit stdlib §P6 dit "axle.exe est la source de vérité" — un binary buildé avec un metadata corrompu ne devrait pas tourner.

**Correction** :
```rust
fn stdlib_metadata() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        bincode::deserialize::<StdlibMetadata>(axle_stdlib::STDLIB_METADATA)
            .unwrap_or_else(|e| {
                // Audit §P6 — embedded metadata must be valid, else
                // axle.exe is broken by construction.
                eprintln!(
                    "fatal: embedded stdlib metadata is corrupted:\n  {}\n\
                     This is a compiler bug — rebuild axle.exe from a clean tree.",
                    e
                );
                std::process::exit(2);
            })
    })
}
```

Et l'appelant n'a plus `Option<_>` à gérer — simplification en cascade.

---

## 9. Le problème du `build.rs` qui ne réutilise pas `axle_parser`

Dans `crates/axle_stdlib/build.rs` :

```rust
fn collect_axle_native_names(text: &str) -> Vec<(Option<String>, String)> {
    let mut current_class: Option<String> = None;
    let mut class_depth: i32 = 0;
    let mut out = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();

        // Track class scope by counting `{` / `}` on declaration lines.
        if let Some(rest) = line.strip_prefix("class ") {
            // ... parsing manuel ...
        }
        // ...
        let Some(rest) = line.strip_prefix("native fn ") else { continue };
        // ... parsing manuel ...
    }
    out
}
```

**Il y a un parser Axle complet** dans le workspace (`axle_parser` crate). Ce code utilise un mini-parser à la main, ligne par ligne, basé sur `strip_prefix` et comptage d'accolades.

### 9.1. Pourquoi c'est un bug en devenir

Scénarios qui cassent ce mini-parser :

1. **Commentaire contenant `native fn`** :
   ```axle
   // example: native fn oldStyle() : void;   ← détecté comme vraie déclaration
   ```

2. **`native fn` derrière `@annotation`** :
   ```axle
   @deprecated
   native fn foo() : void;   ← `@deprecated` n'est pas trim, strip_prefix échoue
   ```

3. **Accolades dans les strings** :
   ```axle
   class Foo { fn bar() { println("hello {world}"); } }
   // Compte 4 '{' au lieu de 2 → class_depth devient négatif bizarrement
   ```

4. **Newlines au milieu d'une signature** :
   ```axle
   native fn
       someLongFunctionName(
           arg1 : string,
           arg2 : i32,
       ) : void;
   ```

Tous ces cas compilent **sans erreur** chez le mini-parser, produisant des faux positifs ou des faux négatifs **silencieux**.

### 9.2. Solution

Le `build.rs` a déjà des `build-dependencies` sur `axle_lexer`, `axle_parser`, `axle_sema` (vu dans le Cargo.toml du crate). Il utilise `axle_lexer::tokenize` + `axle_parser::parse` dans `parse_axle_file`. **Il suffit de réutiliser ce chemin pour `collect_axle_native_names`** :

```rust
fn collect_axle_native_names_from_ast(
    ast: &axle_ast::Program,
) -> Vec<(Option<String>, String)> {
    let mut out = Vec::new();
    for decl in &ast.declarations {
        match &decl.kind {
            DeclarationKind::Function(f) if f.is_native => {
                out.push((None, f.name.clone()));
            }
            DeclarationKind::Class(c) => {
                for m in &c.members {
                    if let ClassMember::Method(fd) = m {
                        if fd.is_native {
                            out.push((Some(c.name.clone()), fd.name.clone()));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}
```

Le `build.rs` parse déjà le fichier en AST via `parse_axle_file`. **Il suffit de factoriser** : garder l'AST (au lieu de le jeter en convertissant en HIR immédiatement), l'utiliser ET pour `collect_axle_native_names` ET pour `parse_and_typecheck`.

### 9.3. Plus généralement — refactorer `run_pipeline`

Actuellement `run_pipeline()` dans `build.rs` fait :

```rust
for m in &modules {
    match parse_axle_file(&m.axle_file) {              // ← parse + sema + HIR
        Err(e) => issues.push(...),
        Ok(Some(hir)) => compiled.push((m.module_path.clone(), hir)),
        _ => {}
    }
    if let Some(native) = &m.native_file {
        match extract_axle_native_symbols(native) {    // ← syn parse
            Ok(rust_symbols) => {
                if let Err(e) = validate_coherence(&m.module_path, &m.axle_file, &rust_symbols) {
                    issues.push(e.0);                  // ← RE-LIT le fichier axle !
                }
            }
            // ...
        }
    }
}
```

Et `validate_coherence` fait :
```rust
fn validate_coherence(
    module_path: &str,
    axle_file: &Path,
    rust_symbols: &HashSet<String>,
) -> Result<(), BuildError> {
    let text = fs::read_to_string(axle_file)?;         // ← lit 2e fois
    let axle_natives = collect_axle_native_names(&text); // ← parse par regex
    // ...
}
```

**Le fichier `.axle` est lu deux fois, parsé une fois correctement (en AST) et une fois par regex. Les deux résultats sont indépendants.**

Refactorisation :

```rust
fn run_pipeline() -> Result<(), BuildError> {
    let modules = enumerate_stdlib_modules()?;
    let mut issues: Vec<String> = Vec::new();
    let mut compiled: Vec<(String, axle_hir::HirProgram, axle_ast::Program)> = Vec::new();
    //                                              ^^^^^^^^^^^^^^^^^^^^^^^  on GARDE l'AST

    for m in &modules {
        match parse_and_analyze(&m.axle_file) {
            Err(e) => {
                issues.push(format!("parsing {}: {}", m.axle_file.display(), e));
                continue;
            }
            Ok((ast, Some(hir))) => compiled.push((m.module_path.clone(), hir, ast)),
            Ok((_, None)) => { /* sema skipped */ }
        }
    }

    // Now validate coherence using the ASTs we already have
    for (module_path, _hir, ast) in &compiled {
        let native_path = enumerate_stdlib_modules()?.iter()
            .find(|m| m.module_path == *module_path)
            .and_then(|m| m.native_file.clone());
        if let Some(native) = native_path {
            match extract_axle_native_symbols(&native) {
                Ok(rust_symbols) => {
                    let axle_natives = collect_axle_native_names_from_ast(ast);
                    if let Err(e) = validate_coherence(
                        module_path, &axle_natives, &rust_symbols,
                    ) {
                        issues.push(e.0);
                    }
                }
                Err(e) => issues.push(format!("scanning {}: {}", native.display(), e)),
            }
        }
    }

    // ... rest as before ...
}
```

**Bénéfices** :
- Un seul parsing du `.axle`.
- Pas de mini-parser en parallèle du vrai parser.
- Les scénarios de commentaire / annotations / newlines marchent naturellement.
- Les erreurs pointent au bon endroit (le parser a des spans, pas `"line 42"` approximatif).

---

## 10. Plan algorithmique complet — arbre d'appel sema→HIR→codegen

Cette section donne **l'arbre d'appel complet**, exhaustif, traitant chaque cas. Format : *fonction principale* → *dispatche sur* → *fonction par cas* (chaque branche nommée sémantiquement). Toute variante de `ExpressionKind` et `StatementKind` est adressée — zéro wildcard.

### 10.1. Pipeline global

```
main.rs (axle build foo.axle)
    │
    ▼
axle_cli::run_pipeline(source, path)
    │
    ├─► 1. axle_lexer::tokenize(source, source_id)           → Vec<Token>
    │
    ├─► 2. axle_parser::parse(tokens)                        → axle_ast::Program
    │
    ├─► 3. axle_sema::analyze_with_stdlib(ast, stdlib_meta)  → HirProgram
    │       │
    │       ├── 3.a. preregister_ids(ctx, ast)               (1er walk — IDs)
    │       ├── 3.b. lower_declarations(ctx, ast)            (2e walk — bodies)
    │       │       │
    │       │       └── pour chaque Declaration : voir §10.2
    │       │
    │       └── 3.c. HirProgram::assert_well_formed()        (debug only)
    │
    ├─► 4. axle_memory::analyze(hir)                         → HirProgram (mutated)
    │       │
    │       ├── 4.a. build_cfg_per_function()
    │       ├── 4.b. liveness_analysis()
    │       ├── 4.c. escape_analysis()                       → EscapeMap
    │       ├── 4.d. ownership_inference()                   → OwnerMap
    │       ├── 4.e. storage_selection()                     → StorageMap
    │       ├── 4.f. move_check()                            (émet erreurs)
    │       ├── 4.g. borrow_check()                          (émet erreurs)
    │       ├── 4.h. refcount_insert()                       (mute HIR)
    │       ├── 4.i. drop_insert()                           (mute HIR)
    │       └── 4.j. rewrite_allocations()                   (HeapAlloc → StackAlloc/ArenaAlloc)
    │
    └─► 5. axle_codegen::Compiler::compile_to_binary(hir)
            │
            ├── 5.a. hir_codegen::compile_hir_to_module(hir, ctx, name)
            │       │
            │       ├── decl_types::declare_all(cg, hir)     (P1)
            │       ├── functions::declare(cg, f) pour chaque f (P2)
            │       ├── pour chaque Class : fill constructors/method_tables (P2.5)
            │       └── functions::emit_body(cg, i, f) pour chaque f non-native (P3)
            │
            ├── 5.b. link_with_stdlib(module, stdlib_bc)
            └── 5.c. module_to_binary(output_path)
```

### 10.2. Dispatch des déclarations (sema HIR builder)

```
lower_declarations(ctx, ast)
    │
    └── pour chaque Declaration avec !is_synthetic() :
        │
        └── match decl.kind :
            ├── Function(f)       → function::convert(ctx, f, decl.span)
            │                       └── push_function(ctx.program, result)
            │
            ├── Struct(s)         → type_def::struct_def(ctx, id, s, decl.span)
            │                       └── push_type(ctx, result)
            │
            ├── Class(c)          → type_def::class_def + convert chaque member
            │                       ├── lower_class_fields(ctx, id, &c.members, span)
            │                       ├── pour chaque ClassMember :
            │                       │   ├── Field(_)       → stocké dans field_layouts
            │                       │   ├── Method(fd)     → function::convert_method(ctx, &c.name, id, fd, fd.span)  ← CORRIGER : pas decl.span !
            │                       │   ├── Constructor(c) → function::convert_constructor(ctx, &c.name, c, c.span)
            │                       │   └── Destructor(b)  → function::convert_destructor(ctx, &c.name, b, c.span)
            │                       └── méthode ajoutée à method_tables
            │
            ├── ImplBlock(b)      → lower_impl_methods(ctx, b, decl.span)
            │                       ├── pour chaque m dans b.methods :
            │                       │   └── function::convert(ctx, m, m.span)
            │                       └── étendre method_tables[type_id] avec chaque m
            │
            ├── Interface(i)      → type_def::interface_def(ctx, i, decl.span)
            ├── Enum(e)           → type_def::enum_def(ctx, e, decl.span)
            ├── TypeAlias(a)      → type_def::alias_def(ctx, a, decl.span)
            ├── Import(_)         → NO-OP ici (traité par une passe dédiée imports si nécessaire)
            ├── Variable(_)       → handle_global_variable (pas encore, à compléter si besoin globals)
            └── ExportList(_)     → NO-OP (métadata, pas de HIR)
```

### 10.3. Dispatch `StatementKind` (sema HIR builder)

```
convert_statement(ctx, stmt) → HirStmt
    │
    └── match stmt.kind :
        ├── VariableDecl(v)         → stmt::var_decl::convert(ctx, v, span)
        ├── Expression(e)           → stmt::misc::expression_stmt(ctx, e, span)
        ├── Return(e_opt)           → stmt::return_stmt::convert(ctx, e_opt.as_ref(), span)
        ├── If{..}                  → stmt::if_stmt::convert(ctx, ..., span)
        ├── While{cond, body}       → stmt::loops::while_loop(ctx, cond, body, span)
        ├── DoWhile{body, cond}     → stmt::loops::do_while(ctx, body, cond, span)
        ├── For{init, cond, upd, body} → stmt::loops::for_c(ctx, ..., span)
        ├── ForOf{pattern, iter, body} → stmt::loops::for_of(ctx, pattern, iter, body, span)
        ├── ForIn{pattern, iter, body} → stmt::loops::for_in(ctx, ..., span)
        ├── Break(label_opt)        → stmt::misc::break_stmt(ctx, label_opt.as_ref(), span)
        ├── Continue(label_opt)     → stmt::misc::continue_stmt(ctx, label_opt.as_ref(), span)
        ├── Switch{val, arms, def}  → stmt::switch::convert(ctx, val, arms, def.as_ref(), span)
        ├── Throw(e)                → stmt::exceptions::throw_stmt(ctx, e, span)
        ├── TryCatch{try_b,catches} → stmt::exceptions::try_catch(ctx, try_b, catches, span)
        ├── TryResources{..}        → stmt::exceptions::try_resources(ctx, ..., span)
        ├── Synchronized{lock, body}→ stmt::misc::synchronized(ctx, lock.as_ref(), body, span)
        ├── Defer(inner)            → stmt::misc::defer_stmt(ctx, inner, span)
        ├── Free(e)                 → stmt::misc::free_stmt(ctx, e, span)
        ├── SuperCall{args}         → stmt::misc::super_call(ctx, args, span)
        ├── Unset(name)             → stmt::misc::unset_stmt(ctx, name, span)
        ├── Block(b)                → stmt::block::convert(ctx, b, span)
        └── Declaration(d)          → stmt::misc::nested_declaration(ctx, d, span)
                                      │
                                      └── match d.kind :
                                          ├── Function(f)   → nested_function_decl(ctx, f, span)
                                          ├── Struct(s)     → err E0200 illegal nested struct
                                          ├── Class(c)      → err E0201 illegal nested class
                                          ├── Interface(i)  → err E0202 illegal nested interface
                                          ├── Enum(e)       → err E0203 illegal nested enum
                                          ├── TypeAlias(_)  → err E0204 nested alias (peut-être OK à terme)
                                          ├── Variable(_)   → treat as let binding (actuellement VarDecl)
                                          ├── Import(_)     → err E0205 illegal nested import
                                          ├── ImplBlock(_)  → err E0206 illegal nested impl
                                          └── ExportList(_) → err E0207 illegal nested export
```

**Aucune branche `_`.** Le compilateur Rust force la mise à jour à chaque ajout de variante.

### 10.4. Dispatch `ExpressionKind` (sema HIR builder)

```
convert_expression(ctx, expr) → HirExpr
    │
    └── match expr.kind :
        ├── IntLiteral(n)        → expr::literals::int_literal(ctx, n, span)
        ├── FloatLiteral(n)      → expr::literals::float_literal(ctx, n, span)
        ├── BoolLiteral(b)       → expr::literals::bool_literal(ctx, b, span)
        ├── CharLiteral(c)       → expr::literals::char_literal(ctx, c, span)
        ├── StringLiteral(s)     → expr::literals::string_literal(ctx, s, span)
        ├── NullLiteral          → expr::literals::null_literal(ctx, span)
        ├── StringInterpolation(parts)
        │                        → expr::string_concat::interpolation(ctx, parts, span)
        │
        ├── Identifier(name)     → expr::identifier::resolve(ctx, name, span)
        │                          │
        │                          └── Priorité :
        │                              1. locals (LocalId)
        │                              2. params (ParamId)
        │                              3. implicit self.field (if in class method)
        │                              4. global user functions (first-class ref)
        │                              5. prelude functions (first-class ref)
        │                              6. sinon → E0001 undefined variable + HirExpr::error
        │
        ├── This                 → expr::this_expr::resolve(ctx, span)
        │                          │  (emits E0028 if not in class method)
        │
        ├── Binary{left, op, right}
        │                        → expr::binary::dispatch(ctx, left, op, right, span)
        │                          │
        │                          └── match op :
        │                              ├── Add          → classify_add(ctx, lhs, rhs, span)
        │                              │                   ├── StringConcat (lhs.ty.is_string || rhs.ty.is_string)
        │                              │                   │   → expr::string_concat::binary(ctx, lhs, rhs, span)
        │                              │                   ├── Arithmetic (both numeric)
        │                              │                   │   → expr::arith_binary::check(ctx, ArithOp::Add, lhs, rhs, span)
        │                              │                   └── Error (mismatched)
        │                              │                       → E0216 + HirExpr::error
        │                              ├── Sub|Mul|Div|Mod
        │                              │               → expr::arith_binary::check(ctx, op.into(), lhs, rhs, span)
        │                              ├── Eq|NotEq    → expr::cmp_binary::equality(ctx, op, lhs, rhs, span)
        │                              ├── Less|LessEq|Greater|GreaterEq
        │                              │               → expr::cmp_binary::ordering(ctx, op, lhs, rhs, span)
        │                              ├── And|Or      → expr::logic_binary::short_circuit(ctx, op, lhs, rhs, span)
        │                              ├── BitAnd|BitOr|BitXor|ShiftLeft|ShiftRight
        │                              │               → expr::bit_binary::check(ctx, op, lhs, rhs, span)
        │                              └── Range|RangeInclusive
        │                                              → expr::range_binary::check(ctx, op, lhs, rhs, span)
        │
        ├── Unary{op, operand}   → expr::unary::check(ctx, op, operand, span)
        │                          │   ├── op == Neg  → numeric predicate
        │                          │   ├── op == Not  → boolean predicate
        │                          │   └── op == BitNot → integer predicate
        │
        ├── FieldAccess{obj, field}   → expr::access::field(ctx, obj, field, span)
        │                              │   (emits E0022 if unknown field / visibility)
        ├── SafeFieldAccess{obj, field}
        │                        → expr::access::safe_field(ctx, obj, field, span)
        ├── IndexAccess{obj, idx}→ expr::access::index(ctx, obj, idx, span)
        ├── ScopedPath{ns, name} → expr::scoped_path::resolve(ctx, ns, name, span)
        │
        ├── FunctionCall{callee, args, generic_args}
        │                        → expr::calls::function_call(ctx, callee, args, span)
        ├── MethodCall{obj, method, args, generic_args}
        │                        → expr::calls::method_call(ctx, obj, method, args, span)
        │
        ├── New{name, args, generic_args}
        │                        → expr::allocation::new_expr(ctx, name, args, span)
        │                          │  (détermine storage = HeapAlloc initialement,
        │                          │  passe mémoire rewrite ultérieurement)
        ├── Malloc{ty, count}    → expr::allocation::malloc_array(ctx, ty, count, span)
        ├── StructInit{name, fields}
        │                        → expr::allocation::struct_init(ctx, name, fields, span)
        ├── ArrayInit(elems)     → expr::collections::array_init(ctx, elems, span)
        ├── TupleInit(elems)     → expr::collections::tuple_init(ctx, elems, span)
        │
        ├── AddressOf(inner)     → expr::pointer_ops::address_of(ctx, inner, span)
        ├── Dereference(inner)   → expr::pointer_ops::dereference(ctx, inner, span)
        │
        ├── Cast{e, target_type} → expr::type_ops::cast(ctx, e, target_type, span)
        ├── TypeCheck{e, ty}     → expr::type_ops::type_check(ctx, e, ty, false, span)
        ├── TypeCheckNot{e, ty}  → expr::type_ops::type_check(ctx, e, ty, true, span)
        │
        ├── Ternary{c, t, e}     → expr::control::ternary(ctx, c, t, e, span)
        ├── Match{val, arms}     → expr::match_expr::convert(ctx, val, arms, span)
        │
        ├── Lambda{params, body, is_async}
        │                        → expr::lambda::convert(ctx, params, body, is_async, span)
        │
        ├── Assignment{tgt, val} → expr::assignment::convert(ctx, tgt, val, span)
        ├── CompoundAssignment{tgt, op, val}
        │                        → expr::assignment::compound(ctx, tgt, op, val, span)
        ├── PostIncrement(e)     → expr::assignment::post_inc(ctx, e, span)
        ├── PostDecrement(e)     → expr::assignment::post_dec(ctx, e, span)
        ├── PreIncrement(e)      → expr::assignment::pre_inc(ctx, e, span)
        ├── PreDecrement(e)      → expr::assignment::pre_dec(ctx, e, span)
        │
        ├── Spawn(e)             → expr::control::spawn(ctx, e, span)
        ├── AsyncBlock(b)        → expr::control::async_block(ctx, b, span)
        ├── Await{future, to}    → expr::control::await_expr(ctx, future, to.as_ref(), span)
        │
        ├── Block(b)             → expr::control::block_expr(ctx, b, span)
        │
        ├── Error                → expr::control::propagate_error(ctx, span)
        │
        └── ArenaAllocate{..} | RefcountIncrement{..} | RefcountDecrement{..}
                                 → unreachable!("pass4 should not see HIR-rewritten variants")
```

**Règle** : le match est exhaustif. **Chaque branche est un seul appel de fonction** — aucune logique inline. Audit §5 respecté.

### 10.5. Dispatch codegen HIR

```
HirCodegen::compile(hir)
    │
    ├── Pass 0 : decl_types::declare_all(cg, hir)
    │            └── pour chaque (TypeId, HirTypeDef) :
    │                ├── Struct(s)    → declare_struct_llvm(cg, s)
    │                ├── Class(c)     → declare_class_llvm(cg, c)
    │                ├── Interface(i) → declare_interface_llvm(cg, i)
    │                ├── Enum(e)      → declare_enum_llvm(cg, e)
    │                └── Alias(_)     → no-op (inline at usage)
    │
    ├── Pass 1 : fn_by_name = index(hir.functions)         (hashmap pour look-up O(1))
    │            pour chaque HirFunction :
    │            └── functions::declare(cg, f)
    │                ├── signature = map_hir_signature(cg, f)
    │                └── cg.functions.push(module.add_function(&f.name, sig))
    │
    ├── Pass 2 : fill constructors + method_tables
    │            pour chaque (TypeId, HirTypeDef::Class) :
    │            ├── ctor_name = naming::ctor_of(&name)
    │            ├── cg.constructors.insert(type_id.0, fn_by_name.get(&ctor_name))
    │            └── cg.method_tables.insert(type_id.0, methods.iter().map(|m| m.0).collect())
    │
    └── Pass 3 : pour chaque (i, f) dans hir.functions :
                 ├── si f.is_native → continue (extern seul)
                 └── functions::emit_body(cg, i, f)
                     │
                     ├── position_at_end(entry_bb)
                     ├── bind_parameters(cg, llvm_fn, &f.params)
                     ├── pour chaque stmt dans f.body : codegen_statement(cg, stmt)
                     └── ensure_terminator(cg, &f.return_type)
```

### 10.6. Dispatch codegen statement

```
codegen_statement(cg, stmt) → ()
    │
    └── match stmt.kind :
        ├── VarDecl{local, init, ty}  → stmt::var_decl::emit(cg, local, init, ty, span)
        ├── Expression(e)             → stmt::expr_stmt::emit(cg, e)
        ├── Return(opt)               → stmt::return_stmt::emit(cg, opt.as_ref())
        ├── If{c, then_b, else_b}     → stmt::if_stmt::emit(cg, c, then_b, else_b.as_ref())
        ├── While{cond, body}         → stmt::while_loop::emit(cg, cond, body)
        ├── DoWhile{body, cond}       → stmt::do_while::emit(cg, body, cond)
        ├── ForC{init, cond, upd, body} → stmt::for_c::emit(cg, init, cond, upd, body)
        ├── ForOf{pattern, iter, body} → stmt::for_of::emit(cg, pattern, iter, body)
        ├── ForIn{pattern, iter, body} → stmt::for_in::emit(cg, pattern, iter, body)
        ├── Break                     → stmt::break_stmt::emit(cg)
        ├── Continue                  → stmt::continue_stmt::emit(cg)
        ├── Switch{v, arms, def}      → stmt::switch::emit(cg, v, arms, def.as_ref())
        ├── Throw(e)                  → stmt::throw_stmt::emit(cg, e)
        ├── TryCatch{try_b, catches}  → stmt::try_catch::emit(cg, try_b, catches)
        ├── TryResources{res, body, catches, finally}
        │                             → stmt::try_resources::emit(cg, res, body, catches, finally)
        ├── Synchronized{lock, body}  → stmt::synchronized::emit(cg, lock.as_ref(), body)
        ├── Defer(inner)              → stmt::defer::emit(cg, inner)  (push on defer_stack)
        ├── Free(e)                   → stmt::free_stmt::emit(cg, e)
        ├── SuperCall{args}           → stmt::super_call::emit(cg, args)
        ├── Unset(local_id)           → stmt::unset::emit(cg, local_id)
        └── Block(b)                  → stmt::block::emit(cg, b)
```

### 10.7. Dispatch codegen expression

```
codegen_expression(cg, expr) → BasicValueEnum
    │
    └── match expr.kind :
        ├── IntLiteral(v)       → expr::literals::int(cg, v, &expr.ty)
        ├── FloatLiteral(v)     → expr::literals::float(cg, v, &expr.ty)
        ├── BoolLiteral(b)      → expr::literals::bool(cg, b)
        ├── CharLiteral(c)      → expr::literals::char(cg, c)
        ├── StringLiteral(id)   → expr::literals::string(cg, id)
        ├── NullLiteral         → expr::literals::null(cg, &expr.ty)
        │
        ├── Local(id)           → expr::local::load_local(cg, id, &expr.ty)
        ├── Param(id)           → expr::local::load_param(cg, id)
        ├── Field{recv, idx, origin}
        │                       → expr::access::load_field(cg, recv, idx, origin)
        ├── Index{recv, idx}    → expr::access::load_index(cg, recv, idx, &expr.ty)
        ├── ScopedPath{ns, name}→ expr::scoped_path::emit(cg, ns, name, &expr.ty)
        ├── This                → expr::this_expr::emit(cg)  (= Param(0))
        │
        ├── ArithBinary{op, l, r}  → expr::arith::emit(cg, op, l, r, &expr.ty)
        │                            │  ├── si ty.is_integer() → emit_int(op, l, r)
        │                            │  ├── si ty.is_float()   → emit_float(op, l, r)
        │                            │  └── sinon unreachable  (sema a rejeté)
        ├── CmpBinary{op, l, r}   → expr::cmp::emit(cg, op, l, r)
        ├── LogicBinary{op, l, r} → expr::logic::emit(cg, op, l, r)  (short-circuit avec branches)
        ├── BitBinary{op, l, r}   → expr::bitwise::emit(cg, op, l, r)
        ├── RangeBinary{op, l, r} → expr::range::emit(cg, op, l, r)
        ├── StringConcat{parts}   → expr::string_concat::emit(cg, parts)  (fold via FFI)
        ├── Unary{op, operand}    → expr::unary::emit(cg, op, operand, &expr.ty)
        │
        ├── Call{target, args}  → expr::call::emit(cg, target, args, &expr.ty)
        │                          │
        │                          └── match target :
        │                              ├── Function(id) → lower_llvm_call(cg, cg.functions[id], args, ty)
        │                              ├── Method{class, method} → lookup in method_tables, lower_llvm_call
        │                              ├── Constructor(ty) → mem::heap_alloc(cg, ty, args)   (alloc + ctor invoke)
        │                              ├── Builtin(id)  → builtins::lower_builtin_call(cg, id, args)
        │                              ├── Lambda(id)   → lambda::call_lambda(cg, id, args)
        │                              └── Import(id)   → import::call_import(cg, id, args)   (FFI hors stdlib)
        │
        ├── StackAlloc{ty, args}  → mem::stack_alloc(cg, ty, args)
        ├── ArenaAlloc{ty, args, arena}
        │                         → mem::arena_alloc(cg, ty, args, arena)
        ├── HeapAlloc{ty, args}   → mem::heap_alloc(cg, ty, args)
        ├── MallocArray{elem, count}
        │                         → mem::malloc_array(cg, elem, count)
        │
        ├── StructInit{ty, fields} → aggregates::struct_init(cg, ty, fields)
        ├── ArrayInit(elems)      → aggregates::array_init(cg, elems, &expr.ty)
        ├── TupleInit(elems)      → aggregates::tuple_init(cg, elems, &expr.ty)
        │
        ├── Block(b)              → control::block_expr(cg, b, &expr.ty)
        ├── If{c, t, e}           → control::if_expr(cg, c, t, e, &expr.ty)
        ├── Match{scrutinee, arms}→ misc::match_expr(cg, scrutinee, arms, &expr.ty)
        ├── Ternary{c, t, e}      → control::ternary(cg, c, t, e, &expr.ty)
        │
        ├── Assign{tgt, val}      → assignment::emit(cg, tgt, val)
        ├── Compound{tgt, op, val}→ assignment::compound(cg, tgt, op, val)
        ├── PostIncrement(e) | PostDecrement(e)
        │ | PreIncrement(e) | PreDecrement(e)
        │                         → assignment::inc_dec(cg, kind, e)
        │
        ├── Deref(e)              → pointer_ops::deref(cg, e, &expr.ty)
        ├── AddrOf(e)             → pointer_ops::addr_of(cg, e)
        ├── RefcountInc(e)        → refcount::emit_inc(cg, e)
        ├── RefcountDec(e)        → refcount::emit_dec(cg, e)
        │
        ├── Cast{e, to, kind}     → casts::emit(cg, e, to, kind)
        ├── TypeCheck{e, ty, neg} → type_ops::type_check(cg, e, ty, neg)
        │
        ├── Spawn(e)              → async_ops::spawn(cg, e, &expr.ty)
        ├── AsyncBlock(b)         → async_ops::async_block(cg, b, &expr.ty)
        ├── Await{future, to}     → async_ops::await_expr(cg, future, to.as_ref(), &expr.ty)
        │
        ├── Lambda(id)            → lambda::lambda_value(cg, id)
        │
        └── Error                 → HirExpr::Error → i8 const 0 (sema a émis l'erreur)
```

**Propriétés de cette structure** :
1. Chaque `match` est exhaustif — **zéro `_`**.
2. Chaque branche est un **seul appel de fonction**.
3. Chaque fonction reçoit exactement ce dont elle a besoin (pas d'accès à `cg.current_expr` ou variables globales).
4. Un thème = un fichier. Ajouter une variante ExpressionKind = ajouter un fichier + une ligne dans le match.
5. Toute erreur au codegen **remonte** comme `CodegenError` ou **est une assertion** (car sema l'aurait rejeté).

### 10.8. Table d'exhaustivité des passes

Matrice : quelle passe traite quoi ? Doit être cochée dans le code.

| `HirStmtKind` | P4(sema) | P5(mem) | codegen |
|---|:---:|:---:|:---:|
| VarDecl | ✅ | liveness | ✅ |
| Expression | ✅ | ✅ | ✅ |
| Return | ✅ | drop-before | ✅ |
| If/While/DoWhile/ForC | ✅ | cfg-merge | ✅ |
| ForOf/ForIn | ⚠️ MVP | iterator protocol | ⚠️ stub |
| Switch | ✅ | cfg | ✅ |
| Break/Continue | ✅ | - | ✅ |
| Throw | ⚠️ à faire | exception flow | ⚠️ à faire |
| TryCatch | ⚠️ | coverage check | ⚠️ |
| TryResources | ❌ | drop auto | ❌ |
| Synchronized | ⚠️ | - | ⚠️ |
| Defer | ✅ | - | ⚠️ push only |
| Free | ✅ | must-move-out | ⚠️ |
| SuperCall | ✅ | - | ⚠️ |
| Unset | ✅ | move out | ⚠️ |
| Block | ✅ | scope | ✅ |
| Declaration | ✅ | - | - |

| `HirExprKind` | P4(sema) | P5(mem) | codegen |
|---|:---:|:---:|:---:|
| IntLiteral / FloatLiteral / etc. | ✅ | - | ✅ |
| Identifier / Local / Param / This | ✅ | liveness | ✅ |
| Field / SafeField / Index / ScopedPath | ✅ | - | ✅ / ⚠️ SafeField |
| Binary (5 familles) | ✅ | - | ✅ |
| Unary | ✅ | - | ✅ |
| FunctionCall / MethodCall | ✅ | move on args | ✅ |
| New / Malloc / StructInit | ✅ | storage_select → rewrite | ✅ ctor invoke |
| ArrayInit / TupleInit | ✅ | - | ✅ |
| AddressOf / Dereference | ✅ | borrow check | ✅ |
| Cast / TypeCheck | ✅ | - | ✅ |
| Ternary / Match | ✅ / ⚠️ match patterns | - | ✅ / ⚠️ match patterns |
| Lambda | ⚠️ | capture analysis | ❌ |
| Assignment / Compound / incDec | ✅ | mut check | ✅ |
| Spawn / AsyncBlock / Await | ❌ | escape via future | ❌ |
| Block | ✅ | scope | ✅ |
| ArenaAllocate / RefcountInc / RefcountDec | synthétisé P5 | - | ⚠️ stub |
| Error | propage | - | i8 0 |

Les ⚠️ et ❌ sont **le chantier restant**. Un diagramme Gantt réaliste devrait les ordonner.

---

## 11. Invariants anti-bug — contrats qui rendent les bugs impossibles

Cette section liste les **invariants structurels** à enforcer. Chaque invariant transforme une classe de bugs en erreur de compilation ou assertion deterministe.

### 11.1. Invariants du HIR

**I-HIR-1 — Exhaustivité typologique.**
Tout `HirExpr.ty` est concret (pas de `Inferred`, pas de `Unresolved`). Enforcement : pas de variante `Inferred` dans `HirType`. Déjà respecté. ✅

**I-HIR-2 — IDs résolus ou erreur.**
Toute variante qui contient un `TypeId` / `FunctionId` / `MethodId` / `LocalId` / `ParamId` est soit valide (`id.0 < program.*.len()`), soit le HirExpr est `HirExprKind::Error`. Enforcement : méthode `HirProgram::assert_well_formed()` en debug (§7.7). **À ajouter.**

**I-HIR-3 — Pas d'arc en avant non résolu.**
Le pré-pass `preregister_ids` alloue les IDs avant que tout caller ne les utilise. Conséquence : pas de forward-declaration problem. ✅ déjà en place.

**I-HIR-4 — Une variante = un fichier codegen.**
`HirExprKind` a N variantes ; `hir_codegen/expr/` a N fichiers (ou un dispatcher central + N handlers). Audit §3.4 respecté si structure suivie. À renforcer.

**I-HIR-5 — Les variantes "synthétisables par passe mémoire" ne viennent pas du sema.**
`ArenaAllocate`, `RefcountIncrement`, `RefcountDecrement` ne sont créées que par `axle_memory`. Le sema HIR builder ne les produit jamais. Déjà documenté (`unreachable!` dans sema). ✅

**I-HIR-6 — Les natives sont des déclarations pures.**
`HirFunction.is_native == true` → `f.body` est un `HirBlock` vide. Les implémentations vivent côté Rust. **À vérifier dans le code** : le HIR builder doit émettre un body vide pour `native fn`, et le codegen doit skip l'émission de body (déjà fait : `hir_codegen/mod.rs:181-183`). ✅

### 11.2. Invariants du pipeline

**I-PIPE-1 — `cargo build -p axle_stdlib` succeeds → stdlib fonctionnelle.**
Audit stdlib §P2. Enforcement via `build.rs` qui fail any coherence / syntax / signature mismatch. ✅ déjà en place (avec corrections §9).

**I-PIPE-2 — `axle.exe` embarque `stdlib_meta.bin` valide ou ne se construit pas.**
Actuellement violé : le fallback `.ok().as_ref()` dans `stdlib_metadata()` avale les erreurs. Correction §8.4 à appliquer.

**I-PIPE-3 — `sema::analyze` a échoué → codegen n'est pas appelé.**
Déjà enforced par `Result<TypedProgram, Vec<SemanticError>>`. ✅

**I-PIPE-4 — `codegen::compile_to_*` consomme toujours un HIR.**
Nouveau invariant, nécessite la phase 3 du plan §6.3 : supprimer `compile_ast_*`.

**I-PIPE-5 — Memory analysis est obligatoire avant codegen.**
`compile_to_ir(hir)` devrait prendre un `hir: &HirProgram` **déjà passé par axle_memory**. Sinon les `HeapAlloc/StackAlloc/ArenaAlloc` ne sont pas différenciés, `RefcountInc/Dec` ne sont pas insérés. Codegen marcherait sur un HIR incomplet. **Actuellement non enforced.**

Solution : un type wrapper :
```rust
/// HIR that has passed memory analysis.
pub struct AnalyzedHir {
    program: HirProgram,
}
impl AnalyzedHir {
    pub(crate) fn new_after_memory_analysis(p: HirProgram) -> Self { Self { program: p } }
    pub fn program(&self) -> &HirProgram { &self.program }
}

// Codegen API:
pub fn compile_to_ir(&self, hir: &AnalyzedHir) -> Result<String, Vec<CodegenError>>;
```

Impossible d'appeler codegen sans passer par memory analysis. **Bug structurel éliminé.**

### 11.3. Invariants des IDs

**I-ID-1 — IDs monotones par HirProgram.**
`HirNodeId`, `LocalId`, `ParamId` ne collident jamais dans un même programme. Enforcement : compteurs dans `SemaCtx`, `Default::default()` = 0, `alloc_*` incrémente. ✅

**I-ID-2 — IDs dense.**
Les vectors indexés par ID (`functions[id.0 as usize]`) sont non-trous. Enforcement : `HirProgram::push_function` est le seul inserteur, vérifie que `f.id.0 == functions.len() as u32`. **À vérifier.**

**I-ID-3 — Pas de sentinelle 0.**
Audit §S1.5 (B13). Enforcement : banir `*Id::new(0)` comme fallback — les IDs sont soit résolus soit on retourne `HirExprKind::Error`. **Violé actuellement** (cf. §7).

Solution : un newtype avec constructeur privé + invariant non-zero :
```rust
pub struct FunctionId(NonZeroU32);  // 0 = réservé "non résolu"

// Ou : garder u32 mais enforcer via la méthode
impl FunctionId {
    // Used only by HIR builder pre-pass allocator
    pub(crate) fn alloc_next(counter: &mut u32) -> Self {
        let id = Self(*counter);
        *counter += 1;
        id
    }
    // NO const-constructor publicly visible
}
```

### 11.4. Invariants des tests

**I-TEST-1 — Tout sample `compile_pass/*.axle` compile avec le pipeline HIR et avec l'AST legacy.**
Aujourd'hui violé (AXLE_CODEGEN=ast force un, sinon c'est le HIR via `compile_to_ir` mais pas via `compile_to_binary`). À réparer.

**I-TEST-2 — Tout sample `compile_fail/*.axle` produit une erreur qui référence le **bon code E0xxx**.**
Pas seulement "une erreur" — il faut le bon code. Audit Sema §S1.1, stdlib §5.5 (messages actionnables).
Action : dans le test `compile_fail_samples_fail_as_expected`, ajouter `assert_eq!(error_code, expected)` basé sur un commentaire en tête du `.axle` :
```axle
// EXPECT_ERR: E0002
fn main() : void { undefinedFn(); }
```

**I-TEST-3 — Un nouveau fichier `compile_pass/*.axle` doit exercer une feature non couverte, pas dupliquer une autre.**
Règle de process, pas de code. À documenter dans CONTRIBUTING.

---

## 12. Schémas ASCII — flux de données & dépendances

### 12.1. Pipeline complet cible — linear flow

```
    ┌─────────────────┐
    │  foo.axle       │  user source file
    └────────┬────────┘
             │
             ▼
    ╔════════════════╗
    ║  axle_lexer    ║
    ║  tokenize      ║─── SourceMap (id, line tables)
    ╚════════╤═══════╝
             │  Vec<Token>
             ▼
    ╔════════════════╗
    ║  axle_parser   ║
    ║  parse         ║
    ╚════════╤═══════╝
             │  Program (AST, immutable)
             ▼
    ╔════════════════╗       ┌───────────────────┐
    ║  axle_sema     ║◄──────┤  stdlib_meta.bin  │
    ║  analyze       ║       │  (prelude + FFI   │
    ║  (AST → HIR)   ║       │   signatures)     │
    ╚════════╤═══════╝       └───────────────────┘
             │  HirProgram (typed, complete)
             ▼
    ╔════════════════╗
    ║  axle_memory   ║
    ║  analyze       ║
    ║  (CFG passes:  ║
    ║  escape, own,  ║
    ║  storage,      ║
    ║  drop insert)  ║
    ╚════════╤═══════╝
             │  AnalyzedHir (memory-finalized)
             ▼
    ╔════════════════╗       ┌───────────────────┐
    ║  axle_codegen  ║◄──────┤  stdlib.bc        │
    ║  compile_to_*  ║       │  (non-native LLVM │
    ║                ║       │   bodies)         │
    ╚════════╤═══════╝       └───────────────────┘
             │  LLVM IR / bitcode
             ▼
         ┌──────────┐
         │  foo     │  native binary
         │  (exe)   │
         └──────────┘
```

### 12.2. Pipeline actuel — avec les deux chemins

```
                   foo.axle
                      │
                      ▼
                 axle_lexer
                      │
                      ▼
                 axle_parser
                      │
                      │ Program
                      ▼
                 ╔═══════════════════╗
                 ║   axle_sema       ║
                 ║   analyze         ║
                 ║                   ║
                 ║  ┌─────────────┐  ║
                 ║  │ build_hir   │  ║  ◄── NOUVEAU
                 ║  │ (builder)   │  ║
                 ║  └──────┬──────┘  ║
                 ║         │         ║
                 ║  ┌──────▼──────┐  ║
                 ║  │ legacy      │  ║  ◄── encore présent
                 ║  │ passes 1-6  │  ║
                 ║  │ + TypedProg │  ║
                 ║  └──────┬──────┘  ║
                 ╚═════════╪═════════╝
                           │  TypedProgram { program, hir: Option<HirProgram>, maps }
                           │
                  ┌────────┴────────┐
                  │                 │
                  ▼                 ▼
          ╔═══════════════╗ ╔════════════════╗
          ║  codegen AST  ║ ║ codegen HIR    ║
          ║  (emit/)      ║ ║ (hir_codegen/) ║
          ║               ║ ║                ║
          ║ consume:      ║ ║ consume:       ║
          ║ - AST muté    ║ ║ - HIR          ║
          ║ - call_graph  ║ ║ - metadata     ║
          ║ - field_resol ║ ║                ║
          ║ - ownership   ║ ║                ║
          ╚═══════╤═══════╝ ╚════════╤═══════╝
                  │                  │
                  └─────────┬────────┘
                            │
                    ┌───────▼────────┐
                    │   compile_to_  │
                    │  ir/binary     │
                    │   (router)     │
                    │ env AXLE_CODE  │
                    │ + typed.hir    │
                    │ → bifurcation  │
                    └───────┬────────┘
                            │
                            ▼
                        LLVM IR
                            │
                            ▼
                       binary
```

**À retirer pour atteindre la cible §12.1** :
- les passes legacy 1-6
- l'AST muté
- les 3 maps annexes (`call_graph`, `field_resolution`, `ownership_map`)
- le codegen AST entier (`emit/`)
- le router par env var

### 12.3. Flux du build stdlib

```
┌─────────────────────────────────────────────────────────┐
│ crates/axle_stdlib/                                     │
│                                                         │
│ ┌─────────────┐  ┌───────────┐  ┌──────────────────┐    │
│ │ axle/       │  │ native/   │  │ prelude.toml     │    │
│ │ *.axle      │  │ *.rs      │  │                  │    │
│ └──────┬──────┘  └─────┬─────┘  └────────┬─────────┘    │
│        │               │                 │              │
│        │     build.rs orchestration      │              │
│        │               │                 │              │
│        ▼               ▼                 ▼              │
│ ┌──────────┐   ┌─────────────┐   ┌──────────────┐       │
│ │ parse +  │   │ syn scan    │   │ toml parse   │       │
│ │ sema     │   │ (find       │   │ → Prelude    │       │
│ │ → HIR    │   │ #[axle_     │   │   free_fns + │       │
│ │          │   │  native])   │   │   types +    │       │
│ │          │   │             │   │   internals  │       │
│ └────┬─────┘   └──────┬──────┘   └──────┬───────┘       │
│      │                │                 │               │
│      │   validate_coherence (cross)     │               │
│      │                │                 │               │
│      ▼                ▼                 ▼               │
│ ┌──────────────────────────────────────────────────┐    │
│ │         build-time validation passes             │    │
│ │  - every native fn has a Rust impl               │    │
│ │  - every Rust export is referenced               │    │
│ │  - signatures compatible                         │    │
│ │  - prelude names reference existing symbols      │    │
│ │  - internal roles match known enum variants      │    │
│ └──────────────────────────┬───────────────────────┘    │
│                            │                            │
│                 OK? Non → panic! fail build             │
│                            │                            │
│                            ▼                            │
│ ┌──────────────┐    ┌───────────────┐    ┌─────────┐    │
│ │ hir_codegen  │    │ bincode serial│    │ rustc   │    │
│ │ compile_bc   │    │ ize metadata  │    │ compile │    │
│ │ per module   │    │               │    │ .rs     │    │
│ └───────┬──────┘    └───────┬───────┘    └────┬────┘    │
│         │                   │                 │         │
│         ▼                   ▼                 ▼         │
│ ┌────────────┐    ┌──────────────────┐  ┌────────────┐  │
│ │ stdlib.bc  │    │ stdlib_meta.bin  │  │ libaxle_   │  │
│ │ (LLVM bc,  │    │ (bincode blob)   │  │ stdlib.a   │  │
│ │ all non-   │    │                  │  │ (rust      │  │
│ │ native fn) │    │                  │  │ staticlib) │  │
│ └─────┬──────┘    └────────┬─────────┘  └─────┬──────┘  │
│       │                    │                  │         │
└───────┼────────────────────┼──────────────────┼─────────┘
        │                    │                  │
        │   include_bytes!   │                  │
        ▼                    ▼                  │
┌──────────────────────────────────────┐        │
│ axle_cli (axle.exe)                  │        │
│                                      │        │
│ - STDLIB_BC (embedded &[u8])         │        │
│ - STDLIB_META (embedded &[u8])       │        │
│                                      │        │
│ Pipeline user :                      │        │
│ - sema reads STDLIB_META             │        │
│ - codegen emits calls via metadata   │        │
│ - linker links against:              │◄───────┘
│   + llvm-link user.bc + stdlib.bc    │
│   + rust link with libaxle_stdlib.a  │
└──────────────────────────────────────┘
```

### 12.4. Structure cible des crates (DAG)

```
                    ╔═══════════════╗
                    ║ axle_common   ║  Span, SourceId, ABI, naming
                    ╚═══╤═══════════╝
                        │
         ┌──────────────┼──────────────┬──────────────┐
         │              │              │              │
         ▼              ▼              ▼              ▼
   ╔══════════╗   ╔══════════╗   ╔══════════╗   ╔══════════╗
   ║ axle_ast ║   ║axle_lexer║   ║axle_hir  ║   ║axle_     ║
   ║          ║   ║          ║   ║ (types,  ║   ║runtime   ║
   ║ AST pur  ║   ║ tokens   ║   ║  expr,   ║   ║ (FFI     ║
   ║          ║   ║          ║   ║  stmt,   ║   ║  impl)   ║
   ╚═══╤══════╝   ╚═══╤══════╝   ║  meta)   ║   ╚══════════╝
       │              │          ╚═══╤══════╝
       │              │              │
       └──────┬───────┘              │
              │                      │
              ▼                      │
       ╔═════════════╗               │
       ║ axle_parser ║               │
       ╚══════╤══════╝               │
              │                      │
              ▼                      │
       ╔═════════════╗               │
       ║ axle_sema   ║◄──────────────┤
       ║ (AST→HIR)   ║               │
       ╚══════╤══════╝               │
              │                      │
              ▼                      │
       ╔═════════════╗               │
       ║ axle_memory ║◄──────────────┤
       ║ (CFG, passes║               │
       ║  mémoire)   ║               │
       ╚══════╤══════╝               │
              │                      │
              ▼                      │
       ╔═════════════╗               │
       ║axle_codegen ║◄──────────────┤
       ║ (HIR→LLVM)  ║               │
       ╚══════╤══════╝               │
              │                      │
              │        ┌─────────────┤
              │        │             │
              │        ▼             │
              │   ╔════════════╗     │
              │   ║axle_stdlib ║◄────┤
              │   ║  (.axle +  ║     │
              │   ║   native/) ║     │
              │   ╚═════╤══════╝     │
              │         │            │
              │         │            │
              │   ╔═════════════╗    │
              │   ║axle_stdlib_ ║    │
              │   ║  macros     ║    │
              │   ║ (proc-macro)║    │
              │   ╚═════════════╝    │
              │                      │
              ▼                      │
       ╔═════════════╗               │
       ║ axle_cli    ║───────────────┘
       ║ (pipeline,  ║
       ║  CLI)       ║
       ╚═════════════╝
```

**Points clés** :
- `axle_hir` est au milieu, dépendu par *tous* les consommateurs.
- `axle_sema` NE dépend PAS de `axle_codegen` ni vice-versa. Contrat = `HirProgram`.
- `axle_memory` est entre sema et codegen ; aujourd'hui il existe mais n'opère que sur `TypedProgram`. Refactor pour opérer sur `HirProgram` → `AnalyzedHir`.
- `axle_cli` est la seule racine terminale.

### 12.5. Flux d'erreur idéal

```
   Sources d'erreur possibles (par ordre d'apparition)
   ──────────────────────────────────────────────────────

   ┌─────────────┐
   │ lex error   │──► Vec<LexError>  ──► print_lex_errors(path, source, &errs)
   │ (invalid    │                       avec SourceId → ligne/col
   │  token)     │
   └─────────────┘

   ┌─────────────┐
   │ parse error │──► Vec<ParseError> ──► print_parse_errors(...)
   │ (syntaxe)   │                       avec span précis
   └─────────────┘

   ┌─────────────┐
   │ sema error  │──► Vec<SemanticError>
   │             │    chacune : { code, message, span, hint? }
   │ - E0001+    │
   │ undefined   │
   │ - E0002+    │
   │ unknown fn  │
   │ - E0009+    │
   │ unknown ty  │
   │ - E0022+    │
   │ bad field   │
   │ - E0216     │
   │ bad op      │
   │ - E0260     │
   │ unhandled   │
   │ throw       │
   └─────────────┘

   ┌─────────────┐
   │ memory err  │──► Vec<MemoryError>
   │             │    chacune : { span, kind: Move|Borrow|UseAfterFree|... }
   │ - double-   │
   │   move      │
   │ - use-      │
   │   after-    │
   │   free      │
   │ - bad       │
   │   mut<T>    │
   └─────────────┘

   ┌─────────────┐
   │ codegen err │──► Vec<CodegenError>
   │ IMPOSSIBLE  │    En prod sur un HIR bien-formé, aucune erreur utilisateur.
   │ en prod     │    Seules erreurs possibles : LLVM verify fail (bug interne).
   │             │
   │ (erreurs    │    Si ça arrive, c'est un bug du sema ou memory (contract
   │ internes    │    violé). Rapport avec stack trace interne, pas user-facing.
   │ uniquement) │
   └─────────────┘
```

**Propriété critique** : si `cargo test -p axle_cli` passe, aucune `CodegenError` ne doit atteindre un utilisateur. Toutes les erreurs "runtime pour l'utilisateur" sont déjà des `SemanticError` ou `MemoryError`.

---

## 13. Directives de refonte — plan par priorités

Les actions sont classées par ROI (bénéfice / coût). Les numéros en `[D-xx]` servent de référence pour commits / issues.

### 13.1. Priorité 1 — Immédiat, risque nul, haut impact

**[D-01] Mettre à jour `.claude/roadmap/README.md`** — le faire coller à la réalité (§2).
- Coût : 30 minutes.
- Impact : empêche de faire des choix basés sur une fausse cartographie.

**[D-02] Éliminer les sentinelles `TypeId(0)` / `FunctionId(0)`** (§7).
- Coût : 2h (10 sites, ~5 lignes chacun).
- Impact : élimine une classe entière de bugs silencieux.
- Tests à ajouter : pour chaque site, un sample `compile_fail/` qui exerce l'erreur correspondante avec `EXPECT_ERR: E0xxx`.

**[D-03] Unifier le prélude sur `prelude.toml`** (§8).
- Coût : 1 jour.
- Impact : supprime un triple-hardcoding critique.
- Sous-tâches :
  - Supprimer `axle_sema/src/hir_builder/builtins.rs::BUILTIN_NAMES`.
  - Supprimer `axle_codegen/src/hir_codegen/builtins.rs::classify`.
  - Ajouter `SemaCtx::prelude_builtin_id` qui consulte `stdlib_meta`.
  - Ajouter `HirCodegen::stdlib_meta` (thread depuis `Compiler`).
  - Ajouter `StdlibMetadata::prelude_builtin_index` stable.

**[D-04] Supprimer `program.clone()` dans `analyze`** (§3.1 / B2).
- Coût : dépend. Peut être trivial (accepter `Program` par valeur) ou nécessiter le déblocage §6 (retirer le codegen AST).
- Impact : performances + cohérence sémantique.

**[D-05] Ajouter `HirProgram::assert_well_formed()`** (§11.1 I-HIR-2).
- Coût : 2h.
- Impact : détection immédiate des IDs invalides en tests debug.
- À appeler à la fin de `build_hir` et au début de `codegen::compile`.

**[D-06] Centraliser les constantes de naming** (§5).
- Coût : 3h.
- Impact : propreté + base pour des refactorings futurs.
- Module à créer : `axle_hir::naming` avec `CTOR_SUFFIX`, `DTOR_SUFFIX`, etc.

**[D-07] Ajouter `From<BuilderError> for CodegenError`** (§4.6).
- Coût : 15min.
- Impact : élimine le boilerplate `llvm_err` partout.

### 13.2. Priorité 2 — Moyenne urgence, travail structurel

**[D-08] Symétriser `compile_to_binary` sur le HIR** (§6.2 étape 1).
- Coût : 1h.
- Impact : les tests binaires passent aussi par le HIR. Détection précoce des divergences.

**[D-09] Pipeline stdlib unifié : réutiliser `axle_parser` dans `build.rs`** (§9).
- Coût : 1 jour.
- Impact : élimine le mini-parser regex qui est un bug en devenir.
- Supprime `collect_axle_native_names`, remplace par `collect_axle_native_names_from_ast`.

**[D-10] Stocker `method_tables` dans `HirProgram` directement** (§4.3).
- Coût : 1 jour.
- Impact : une seule source pour les method tables.
- Modification `axle_hir::HirProgram` + refactor des deux consumers.

**[D-11] Introduire le type `AnalyzedHir`** (§11.2 I-PIPE-5).
- Coût : 2-3 jours.
- Impact : rend impossible l'oubli de la passe mémoire.
- Nécessite : `axle_memory` refactoré pour prendre `HirProgram` et produire `AnalyzedHir`.

**[D-12] Panic-sur-métadonnées-corrompues** (§8.4).
- Coût : 10min.
- Impact : échec immédiat et visible plutôt que bug mystérieux en chaîne.

**[D-13] Distinguer les signatures de `stack_alloc` / `arena_alloc` / `heap_alloc`** (§3.1 B26).
- Coût : 3 jours (implique la vraie implémentation arena/stack au runtime).
- Impact : performance réelle (le claim "7x faster" de la spec dépend de l'arena).

**[D-14] Ajouter des invariants `debug_assert!` dans les push méthodes** (§11.3 I-ID-2).
- Coût : 1h.
- Impact : détecte les trous d'ID immédiatement.

**[D-15] Passer `SemaCtx::current_class` + la pile d'impl en paramètres plutôt qu'en champs mutables** (hygiène).
- Coût : 2h.
- Impact : code plus testable, fonctions pures.

### 13.3. Priorité 3 — Dette importante mais moins critique

**[D-16] Supprimer les passes legacy du sema (pass1..pass6)** — après bascule HIR complète.
- Coût : 1 semaine.
- Impact : réduction massive de la surface de code.
- Blocker : D-08 doit être complété + parité HIR sur toutes les features.

**[D-17] Supprimer `crates/axle_codegen/src/emit/*` entièrement**.
- Coût : 2-3 jours.
- Impact : plus qu'un seul codegen.
- Blocker : D-16 + parité HIR.

**[D-18] Supprimer `TypedProgram` et les trois maps annexes**.
- Coût : 1-2 jours.
- Impact : contrat sema↔codegen = `HirProgram` point final.
- Blocker : D-17.

**[D-19] Fusionner `axle_safety` (pass5_ownership) et `axle_memory`** — Archi §2.3.
- Coût : 1 semaine.
- Impact : CFG unique, une vérité pour l'analyse mémoire.

**[D-20] Pass 4 Exception-check réelle**.
- Coût : 1 semaine.
- Impact : vraie vérification des exceptions non gérées.
- Supprime le contournement `throw_ctx_stack`.

**[D-21] Pass 3 (Pass 4 actuelle) qui type vraiment au lieu de ré-walker**.
- Coût : inclus dans D-16.

**[D-22] Couverture tests HIR complète (compile_pass + compile_fail)**.
- Coût : 1 semaine.
- Impact : parité prouvée.

### 13.4. Priorité 4 — Nettoyage et ergonomie

**[D-23] Découper `axle_sema/tests.rs` (58K) en fichiers thématiques** — audit §6 B28.

**[D-24] Découper `axle_codegen/src/emit/loops.rs` et autres monolithes** — après D-17 c'est probablement moot.

**[D-25] Remplacer les 72 `TODO/FIXME/MVP` par des `Unsupported` errors** — audit §6 B1.1.

**[D-26] Refactor des 9 `compile_*` de `Compiler` en **4 méthodes**** — audit §4.6.

**[D-27] Documentation : un README.md par pass**, décrivant entrée/sortie/erreurs émises.

### 13.5. Tableau de priorisation — ordre chronologique suggéré

| Jour | Action | Coût | Dépend de |
|---|---|---|---|
| 1 | D-01 roadmap | 30min | - |
| 1 | D-02 éliminer sentinelles | 2h | - |
| 1 | D-06 constantes naming | 3h | - |
| 2 | D-03 prélude unifié | 1j | D-06 |
| 3 | D-05 assert_well_formed | 2h | D-02 |
| 3 | D-07 From<BuilderError> | 15min | - |
| 4 | D-08 compile_to_binary via HIR | 1h | - |
| 4 | D-09 build.rs sans regex | 1j | - |
| 5 | D-10 method_tables on HirProgram | 1j | - |
| 6 | D-11 AnalyzedHir newtype | 2j | D-10 |
| 8 | D-12 panic sur metadata | 10min | - |
| 8 | D-04 suppr program.clone | variable | D-17 |
| 9 | D-14 debug_assert invariants | 1h | - |
| 10-13 | D-13 stack/arena/heap différenciés | 3j | D-10 |
| 14-20 | D-16 suppression passes legacy | 1sem | D-08, D-11 |
| 21-23 | D-17 suppression emit/* | 3j | D-16, D-22 |
| 24-25 | D-18 suppression TypedProgram | 2j | D-17 |
| ... | rest (D-19 à D-27) | continu | - |

**Total estimé** : ~5 semaines pour atteindre un pipeline HIR-only propre, avec les invariants tous enforced.

---

## 14. Annexes

### Annexe A — Grep utiles pour vérifier la progression

```bash
# Zéro sentinelle dans le HIR builder
cd crates/axle_sema/src && grep -rn "TypeId::new(0)\|FunctionId::new(0)" hir_builder/

# Zéro BUILTIN_NAMES hardcodé
grep -rn "BUILTIN_NAMES\|fn classify" crates/axle_sema/src/hir_builder/ crates/axle_codegen/src/hir_codegen/

# Plus de program.clone dans analyze
grep -n "program\.clone()" crates/axle_sema/src/analyzer.rs

# Plus de mini-parser dans build.rs
grep -n "collect_axle_native_names\b" crates/axle_stdlib/build.rs
# (devrait pointer UNIQUEMENT vers la version from_ast)

# Plus d'env var AXLE_CODEGEN
grep -rn "AXLE_CODEGEN" crates/

# method_tables sur HirProgram (une seule source)
grep -rn "method_tables" crates/axle_hir/src/ crates/axle_sema/src/ crates/axle_codegen/src/

# Zéro emit/ restant après phase 3
test -d crates/axle_codegen/src/emit && echo "STILL PRESENT" || echo "REMOVED"
```

### Annexe B — Commandes de validation par jalon

Après chaque directive `D-xx`, lancer :

```bash
# 1. Build propre
cargo build --workspace --all-features 2>&1 | tee /tmp/build.log
grep -E "^warning:" /tmp/build.log | wc -l     # doit tendre vers 0

# 2. Tests complets
cargo test --workspace 2>&1 | tee /tmp/test.log
grep -E "test result: ok" /tmp/test.log | wc -l   # doit augmenter

# 3. Clippy strict
cargo clippy --workspace --all-targets -- -D warnings 2>&1 | tee /tmp/clippy.log

# 4. Samples compile_pass
for f in tests/samples/compile_pass/*.axle tests/samples/compile_pass/**/*.axle; do
    cargo run --release -- build "$f" --dry-run || echo "FAIL: $f"
done

# 5. Samples compile_fail doivent bien échouer
for f in tests/samples/compile_fail/*.axle; do
    cargo run --release -- build "$f" --dry-run && echo "UNEXPECTED PASS: $f"
done

# 6. Métriques
echo "TODO count:"
grep -rn "TODO\|FIXME\|MVP" crates/ | grep -v tests | wc -l

echo "Lines per crate:"
cloc crates/axle_sema crates/axle_codegen crates/axle_hir crates/axle_stdlib --md
```

### Annexe C — Codes d'erreur à ajouter/formaliser

Liste des `ErrorCode` mentionnés dans ce rapport pour l'option A du §7. Doivent exister ou être créés dans `axle_sema::error::ErrorCode` :

| Code | Signification | Utilisé par |
|---|---|---|
| E0001 | undefined variable | resolve identifier |
| E0002 | undefined function | function_call, method_call |
| E0003 | reserved prelude name | preregister |
| E0009 | undefined type | allocation, new_expr |
| E0018 | undefined namespace | scoped_path |
| E0019 | callee not callable | function_call |
| E0022 | field not found on type | access |
| E0024 | method not found on type | method_call |
| E0028 | `this` outside class method | this_expr |
| E0216 | invalid operands for binary op | binary::dispatch |
| E0260 | unhandled exception | pass_exceptions |
| E0200-0207 | illegal nested declarations | nested_declaration |

### Annexe D — Structure cible de `axle_hir`

```
crates/axle_hir/src/
├── lib.rs                   (façade + re-exports)
├── ids.rs                   (HirNodeId, LocalId, ParamId, TypeId, FunctionId, MethodId,
│                             BuiltinId, LambdaId, ImportId, ArenaId, StringId)
├── ty.rs                    (HirType, FunctionSig, ArraySize)
├── expr.rs                  (HirExpr, HirExprKind, HirMatchArm, HirForPattern)
├── stmt.rs                  (HirStmt, HirStmtKind, HirBlock)
├── ops.rs                   (ArithOp, CmpOp, LogicOp, BitOp, UnaryOp, CastKind)
├── program.rs               (HirProgram, HirFunction, HirTypeDef, HirField, HirParameter,
│                             HirLocal, HirLambda)
├── visitor.rs               (HirVisit, HirVisitMut, walk_*)
├── naming.rs                ← NOUVEAU : CTOR_SUFFIX, DTOR_SUFFIX, qualify(), strip_qualifier()
├── prelude.rs               ← NOUVEAU : réexpose PRELUDE_ENTRIES, lookup_by_{name,id}
├── stdlib_metadata.rs       (StdlibMetadata, HirTypeRef, PreludeSpec, ...)
├── call_graph.rs            (legacy, à supprimer)
├── field_resolution.rs      (legacy, à supprimer)
└── ownership_map.rs         (legacy, à supprimer)
```

### Annexe E — Checklist de revue code pour contributeurs

À ajouter dans CONTRIBUTING.md, applicable à chaque PR touchant HIR/codegen :

- [ ] Pas de nouveau `TypeId::new(0)` / `FunctionId::new(0)` / etc. comme fallback.
- [ ] Pas de nouveau `BUILTIN_*` ou `FN_*` en constante de code — passer par `prelude.toml` ou `axle_common::abi`.
- [ ] Tout nouveau `match StatementKind` / `ExpressionKind` / `HirExprKind` / `HirStmtKind` est **exhaustif sans `_`**.
- [ ] Toute nouvelle fonction qui touche du HIR reçoit `&mut SemaCtx` / `&mut HirCodegen` — pas d'état global.
- [ ] Tout nouveau fichier `expr/*.rs` ou `stmt/*.rs` fait < 200 lignes.
- [ ] Toute nouvelle variante HirExprKind a son handler codegen ; sinon le test HIR bascule échoue.
- [ ] Pas de nouveau `program.clone()` ou `typed.clone()`.
- [ ] Pas de nouveau `unwrap()` hors tests (utiliser `?` et remonter `CodegenError`).
- [ ] Pas de nouveau message d'erreur en chaîne formatée sans `ErrorCode`.
- [ ] Si la PR ajoute une feature, un sample `compile_pass/*.axle` l'exerce ; si la feature ajoute une règle d'erreur, un sample `compile_fail/*.axle` avec `EXPECT_ERR: Exxxx` prouve le reject.
- [ ] `cargo clippy --workspace -- -D warnings` passe.
- [ ] Si la PR touche `hir_builder/builtins` ou `stdlib_metadata`, elle est revue conjointement avec la partie stdlib.

### Annexe F — Glossaire

| Terme | Signification |
|---|---|
| **HIR** | High-level Intermediate Representation ; produit par le sema, consommé par codegen. |
| **AnalyzedHir** | HIR après passage par les analyses mémoire (`axle_memory`) ; impossible à construire en bypass. |
| **Prélude** | Ensemble des fonctions/types auto-importés dans chaque fichier Axle. Source : `prelude.toml`. |
| **Builtin** | Fonction du prélude, identifiée par un `BuiltinId` stable, dispatche vers un `ffi_symbol` ou une lowering spéciale (print/println). |
| **Internal role** | Fonction stdlib appelée par le compilateur en lowering (spawn→`__spawn_task`, etc.). Source : `prelude.toml::[internal]`. |
| **Sentinelle 0** | `TypeId::new(0)` ou `FunctionId::new(0)` utilisés comme "valeur par défaut si résolution rate". **À éliminer.** |
| **Bascule HIR** | Le fait que le codegen passe de la consommation d'AST muté à la consommation de HIR typé. |
| **Audit ID** | Référence à un diagnostic du rapport d'audit précédent (B1..B30, F1..F6, etc.). |
| **R-xx** | Red flag numéroté dans le §1 de ce rapport. |
| **D-xx** | Directive de refonte numérotée dans le §13. |

---

## Conclusion

Le projet Axle a accompli un travail **substantiel** sur les trois chantiers couverts par les audits :

- **HIR en place** : `axle_hir` crate avec les types, expressions, statements, pointeurs mémoire-aware (`HeapOwned`, `HeapShared`, `ArenaRef`, `Borrow`).
- **Stdlib refonte** : split `axle/` + `native/` + `prelude.toml`, proc-macro `#[axle_native]`, mangling FFI centralisé, build script qui valide la cohérence.
- **Codegen HIR parallèle** : chaque `ExpressionKind` a un handler dans `hir_codegen/`.

**Mais trois problèmes structurels** empêchent de considérer le travail comme terminé :

1. **La roadmap ment** sur l'état réel (sentinelles, prélude hardcodé, tests non-symétriques).
2. **Les deux pipelines coexistent sans contrat** : `compile_to_ir` passe via HIR, `compile_to_binary` via AST. Un utilisateur obtient des résultats différents selon la commande.
3. **Les garde-fous structurels manquent** : pas d'`AnalyzedHir` qui rend obligatoire la passe mémoire, pas de `HirProgram::assert_well_formed` qui détecte les IDs invalides, pas de suppression des sentinelles qui masquent les résolutions ratées.

**Cinq refontes ciblées — §1 de ce rapport — closent ces trois problèmes** sans remettre en cause l'architecture choisie. Chacune est petite (< 500 lignes de diff), testable indépendamment, et retire une classe de bugs entière.

Le secret de la stabilité d'un compilateur, comme le disait l'audit §12 Architecture, c'est sa structure. Axle a les briques. Il reste à les poser toutes de la même façon — et c'est une question de discipline, pas de créativité.

---

*Rapport généré le 19 avril 2026 — audit HIR + stdlib pour le projet Axle. Complémentaire aux trois audits architecturaux `AXLE_SEMA_CODEGEN_REARCHITECTURE`, `AXLE_ARCHITECTURE_HIERARCHY`, `AXLE_STDLIB_REFONTE`.*

