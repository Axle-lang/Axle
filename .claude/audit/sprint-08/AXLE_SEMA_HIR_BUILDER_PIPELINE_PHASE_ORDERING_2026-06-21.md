# Audit sprint-08 — `axle_sema::hir_builder::pipeline` : ordre des phases & gardes d'erreur

**Thématique** : orchestration de la pipeline AST→HIR (`orchestrate.rs`, `checks_run.rs`, `mod.rs`) — ordre des phases, gardes `errors.is_empty()` avant les passes tardives, passes read-only inconditionnelles, recherche d'une phase tournant sur HIR invalide.

**Sévérité dominante** : S2 (un défaut latent de symboles cross-crate sur le chemin workspace ; le reste est S3/S4).

**Risque de régression des corrections proposées** : faible. La correction S2 (#1) est byte-for-byte identique sur le chemin mono-crate (tous les `crate_id == ROOT`) ; elle ne change que le chemin workspace, non couvert par les samples actuels. Les autres corrections sont des durcissements de clarté/test sans effet observable.

**Périmètre lu intégralement** :
`crates/axle_sema/src/hir_builder/pipeline/{orchestrate.rs, checks_run.rs, mod.rs}`, plus, pour vérifier les invariants croisés : `hir_passes/pipeline.rs`, `hir_analyses/mod.rs`, `hir_analyses/ffi_string_ownership.rs`, `hir_analyses/returns_owned_string.rs`, `hir_builder/synth_dtor.rs`, `hir_builder/mod.rs` (entrées `build_*_with_opts`), `hir_builder/ctx/lower_ctx.rs`, `axle_hir/program/{function.rs, type_def.rs, invariants.rs}`, `axle_codegen/.../functions/declare.rs`.

---

## Verdict global sur la question posée

> « Cherche une phase qui tourne sur HIR invalide. »

La pipeline **est correctement gardée** sur ce point. La double-garde fonctionne :

1. `run_pre_check` / `returns_owned_string` / `materialize_temps` / `run_blocking_checks` / `run_ffi_string_ownership` ne tournent **que si `lower_all_crates` n'a laissé aucune erreur** (`orchestrate.rs:135`).
2. `lower_async` / `run_post_check` / `run_analyses` / `assert_invariants` ne tournent **que si les blocking-checks n'ont laissé aucune erreur** (`orchestrate.rs:181`), c.-à-d. jamais sur un HIR qu'un check a rejeté.

Les deux passes qui s'exécutent **inconditionnellement après** les blocking-checks (donc potentiellement sur HIR rejeté) — `run_ffi_string_ownership` et, en amont, `returns_owned_string` — sont des walks **read-only / structurels** qui passent par `HirVisit` et ne déréférencent jamais un id brut dans un tableau (`ffi_string_ownership.rs:44-51` : match sur `HirExprKind::Local` via le visiteur, aucun `functions[id]` / `locals[id]`). Le commentaire `orchestrate.rs:169-173` est donc exact : c'est sûr sur HIR rejeté. **Aucune phase de transformation/analyse stampante ne tourne sur HIR invalide.** Ce point est SAIN — ne pas « corriger » en déplaçant ces passes.

Petite imprécision documentaire à noter (cf. #4) : `run_ffi_string_ownership` justifie son exécution inconditionnelle par « so the `assert_analyses_ran` invariant holds even on the error path » (`orchestrate.rs:370-371`), or `assert_analyses_ran` ne tourne que dans `assert_invariants`, lui-même derrière la garde interne — jamais sur le chemin d'erreur. La justification réelle est l'ordre vis-à-vis de `lower_async`, pas l'assert.

---

## Findings

### 1. Les destructeurs synthétisés échappent au crate-mangling → collision de symboles en build workspace — S2

**Le fait.**
Sur le chemin workspace, l'ordre dans `run()` est :

```rust
// orchestrate.rs:129-137
timed(prof, "freeze", 1, || self.freeze());
if self.multi {
    timed(prof, "crate-symbols", 1, || self.stamp_crate_symbols()); // (A)
}
self.errors = self.ctx.take_errors();
if self.errors.is_empty() {
    timed(prof, "synth-destructors", 1, || {
        self.synthesize_destructors()                                // (B)
    });
```

`stamp_crate_symbols` (A) tourne **avant** `synthesize_destructors` (B). Or `synth_dtor::run` crée chaque destructeur avec `..Default::default()` :

```rust
// synth_dtor.rs:162-184
let f = HirFunction {
    name: axle_hir::naming::dtor_of(&plan.class_name), // "ClassName::__dtor"
    kind: HirFunctionKind::Destructor { .. },
    params: vec![ .. ],
    return_type: HirType::Unit,
    body,
    span: plan.span,
    ..Default::default()      // crate_id = CrateId::ROOT(0), link_name = None
};
program.push_function(f);
```

`HirFunction::default()` fixe `crate_id = CrateId::ROOT` (`axle_hir/program/function.rs:137-139`) et `link_name = None`. Et `stamp_crate_symbols` ne mangle que ce qui n'est ni natif, ni déjà `link_name`, ni du crate racine :

```rust
// orchestrate.rs:300-309
for f in &mut self.ctx.program.functions {
    if f.crate_id == self.root_bin || f.is_native || f.link_name.is_some() {
        continue;
    }
    if let Some(name) = self.crate_names.get(&f.crate_id) {
        f.link_name = Some(axle_common::abi::crate_symbol::mangle(name, &f.name));
    }
}
```

Conséquence : un destructeur synthétisé pour une classe **définie dans un crate dépendance** est créé avec `crate_id = ROOT` et `link_name = None`, et de toute façon il naît après que `stamp_crate_symbols` a déjà tourné. Le symbole LLVM final est `f.link_name.unwrap_or(&f.name)` (`axle_codegen/.../functions/declare.rs:44`), donc `"ClassName::__dtor"` **sans préfixe de crate**.

Le design supporte explicitement deux crates déclarant le même nom (`orchestrate.rs:194-199` ; `function.rs:133-136`). Deux crates dépendances déclarant chacun une classe homonyme possédant un champ heap (`T[]` / `Shared<U>`) et **sans destructeur explicite** produisent donc deux fonctions de même symbole `Foo::__dtor` → **collision au link** (ou, pire, fusion silencieuse vers un seul dtor qui libère la mauvaise disposition de champs si les deux `Foo` diffèrent).

Asymétrie aggravante : un destructeur **explicite** d'une classe de crate dépendance, lui, passe bien par `stamp_crate_symbols` (il existe avant (A) et porte le `crate_id` de son crate) et reçoit donc un symbole manglé. Seuls les **synthétisés** échappent au mangling — incohérence nette entre les deux chemins de destruction.

**Pourquoi c'est un bug.**
C'est un défaut de sûreté de lien en build multi-crate : soit le `lld` échoue (« duplicate symbol »), soit l'éditeur de liens garde une seule définition et tout objet de l'autre crate est détruit par un dtor étranger — libération de champs à de mauvais offsets (double-free / corruption heap). C'est exactement la classe de drift « sema décide / codegen transcrit » : le `crate_id` est l'unique fait porté pour distinguer les symboles, et il est faux sur les nœuds synthétisés. Latent aujourd'hui (les samples n'ont pas deux crates dépendances homonymes à champs heap), mais structurellement présent.

**Correction / durcissement proposé (iso-sémantique).**
Le destructeur synthétisé doit hériter du `crate_id` de **sa** classe, puis être manglé comme les autres. Deux pas :

1. Dans `synth_dtor`, stamper le vrai `crate_id` sur le dtor. `HirTypeDef::Class` ne porte pas de `crate_id` (`type_def.rs:32-72`), mais une méthode de la classe en porte un : récupérer `crate_id` via `program.functions[methods[0].0].crate_id` (ou via le constructeur de la classe). Le faire entrer dans `DtorPlan` (qui ne porte aujourd'hui que `class_id/name/span/owned`, `synth_dtor.rs:108-113`) au moment où le plan est collecté sous l'emprunt partagé.
2. Réordonner `run()` pour que `synthesize_destructors` précède `stamp_crate_symbols`, afin que le mangle s'applique aussi aux dtors fraîchement poussés :

```rust
self.errors = self.ctx.take_errors();
if self.errors.is_empty() {
    timed(prof, "synth-destructors", 1, || self.synthesize_destructors());
    if self.multi {
        timed(prof, "crate-symbols", 1, || self.stamp_crate_symbols());
    }
    ...
```

(Garder `freeze` avant : les dtors prennent des `FunctionId = len` frais, aucun id existant ne bouge — `synth_dtor.rs:14`.)

Iso-sémantique sur le mono-crate : tous les `crate_id` valent `ROOT == root_bin`, donc `stamp_crate_symbols` `continue` sur chaque dtor exactement comme aujourd'hui ; et déplacer un bloc gardé par `if self.multi` ne touche pas le chemin mono. À long terme, porter `crate_id` directement sur `HirTypeDef::Class` rendrait l'état correct par construction (hors périmètre de ce dossier — à signaler à @architect).

Cas-limite à couvrir dans le fix : une classe à champ heap **sans aucune méthode** n'offre pas de `crate_id` à lire via une méthode ; prévoir un repli (constructeur, ou le crate du premier symbole de type). À documenter explicitement.

**Sévérité : S2** (miscompile / échec de lien latent, chemin workspace ; sûreté heap si fusion silencieuse).

---

### 2. `build_workspace_with_opts` ne propage pas `strict_error_model` — divergence des deux entrées — S3

**Le fait.**
L'entrée mono-crate copie `strict_error_model` dans le `LowerCtx` :

```rust
// hir_builder/mod.rs:241-245 (build_hir_with_opts)
ctx.is_stdlib_module   = opts.is_stdlib_module;
ctx.inline_trivial     = opts.inline_trivial;
ctx.simd_capabilities  = opts.simd_capabilities;
ctx.require_main       = opts.require_main;
ctx.strict_error_model = opts.strict_error_model;   // ← présent
```

L'entrée workspace copie les quatre premiers mais **omet** `strict_error_model` :

```rust
// hir_builder/mod.rs:277-280 (build_workspace_with_opts)
ctx.is_stdlib_module  = opts.is_stdlib_module;
ctx.inline_trivial    = opts.inline_trivial;
ctx.simd_capabilities = opts.simd_capabilities;
ctx.require_main      = opts.require_main;
// strict_error_model : NON copié → reste à false (lower_ctx.rs:139)
```

La pipeline lit ce champ en `orchestrate.rs:162-163` :
`program.strict_error_model = ctx.strict_error_model || !ctx.is_stdlib_module;`

**Pourquoi c'est un risque.**
Pour un build workspace **normal** (non-stdlib), `false || !false == true` : le modèle strict s'active quand même, identique au mono-crate — d'où l'absence de bug visible aujourd'hui. Mais l'opt-in explicite `strict_error_model = true` (utilisé par des tests focalisés, cf. le commentaire `orchestrate.rs:160-161`) est **silencieusement perdu** sur le chemin workspace ; et un éventuel workspace stdlib verrait `false || !true == false` là où le mono aurait pu être forcé à `true`. C'est une divergence de comportement entre deux portes d'entrée qui devraient être interchangeables, donc une bombe à retardement quand un test/feature s'appuiera sur l'opt-in en multi-crate.

**Correction proposée (iso-sémantique sur les chemins actuels).**
Ajouter la ligne manquante dans `build_workspace_with_opts`, juste après `ctx.require_main = opts.require_main;` :

```rust
ctx.strict_error_model = opts.strict_error_model;
```

Aucun changement observable sur les builds existants (la valeur effective reste `true` pour le cas courant) ; la divergence latente disparaît. Note : ce site est dans `hir_builder/mod.rs`, adjacent au périmètre, mais c'est l'alimentation directe du champ que la pipeline consomme — à corriger dans le même geste.

**Sévérité : S3** (dette/divergence d'API ; pas de symptôme sur les samples actuels).

---

### 3. Garde redondante (morte) dans `lower_async` — S4

**Le fait.**

```rust
// orchestrate.rs:181-186  (site d'appel, déjà sous garde)
if self.errors.is_empty() {
    self.lower_async();
    ...

// orchestrate.rs:361-365  (corps)
fn lower_async(&mut self) {
    if self.errors.is_empty() && self.ctx.inline_trivial {
        transforms::async_lowering::run(&mut self.ctx.program);
    }
}
```

`lower_async` n'est appelée qu'à la ligne 182, déjà à l'intérieur du `if self.errors.is_empty()` de la ligne 181, et rien entre 181 et 182 ne pousse d'erreur. Le sous-test `self.errors.is_empty()` de la ligne 362 est donc **toujours vrai** à ce point — branche morte.

**Pourquoi c'est (mineur) un risque.**
La double garde laisse croire que `lower_async` est sûre à appeler hors du gate, ce qui n'est pas vrai du reste de la séquence (`run_post_check`/`run_analyses` n'ont pas cette ceinture). Une garde morte invite un futur lecteur à déplacer l'appel « puisque c'est défensif » et à casser l'invariant. Le seul prédicat réellement signifiant ici est `self.ctx.inline_trivial` (saut sur le chemin LSP).

**Correction proposée (iso-sémantique).**
Réduire au seul prédicat utile et documenter que la garde d'erreur est portée par l'appelant :

```rust
/// ... Skipped on the LSP path (`inline_trivial` off). The empty-errors
/// precondition is guaranteed by the caller's inner gate.
fn lower_async(&mut self) {
    if self.ctx.inline_trivial {
        transforms::async_lowering::run(&mut self.ctx.program);
    }
}
```

Comportement strictement identique (le booléen retiré est invariablement vrai).

**Sévérité : S4** (clarté / anti-piège).

---

### 4. Commentaire trompeur sur la justification de `run_ffi_string_ownership` — S4

**Le fait.**
`orchestrate.rs:369-371` :

> *« Runs unconditionally (a read-only walk …) so the `assert_analyses_ran` invariant holds even on the error path. »*

Or `assert_analyses_ran` n'est invoqué que par `assert_invariants` (`orchestrate.rs:399-406`), lui-même placé **derrière** la garde interne `if self.errors.is_empty()` (ligne 181). Sur le chemin d'erreur, `assert_invariants` ne tourne jamais ; l'assert n'a donc pas besoin que le bit soit posé « on the error path ». La vraie raison de l'inconditionnalité est l'ordonnancement vis-à-vis de `lower_async` (le flag doit être posé sur les bodies naturels, avant la réécriture coroutine — bien expliqué lignes 167-173), pas la satisfaction de l'assert.

**Pourquoi c'est un risque.**
Commentaire intentionnel erroné (CONV-029 : la raison du « pourquoi » est l'info non-récupérable ; ici elle est fausse). Un mainteneur pourrait « optimiser » en rendant la passe conditionnelle en croyant ne casser qu'un assert de debug, alors qu'il casserait la sémantique async. Même remarque pour `returns_owned_string` (le bit est posé 148, mais l'assert ne le vérifie que sous gate).

**Correction proposée (iso-sémantique).**
Reformuler la raison : *« Runs before `lower_async` (and thus unconditionally relative to the post-check gate) because the matcher needs the natural `let x = <native call>` body shape that coroutine lowering rewrites away; the flag must be stamped on those natural bodies. »* Aucune modification de code.

**Sévérité : S4** (commentaire / CONV-029).

---

### 5. Aucun test unitaire dans `pipeline/` — `assert_topological`, `should_run` et les gates non couverts directement — S3

**Le fait.**
`pipeline/` ne contient aucun `#[test]` ni `#[cfg(test)] mod`. Les invariants qui font la valeur de ce module ne sont vérifiés qu'indirectement, via des runs sema end-to-end :

- `assert_topological` (`checks_run.rs:307-320`) ne s'exécute qu'en debug, au fil d'une analyse réelle ; aucun test ne pin l'ordre déclaré ni les arêtes `requires` (p.ex. RefcountBalance après Ownership, DropInsertion après RefcountBalance, ReturnWidening après ReturnType).
- `MainPresent::should_run` (`checks_run.rs:255-259`) — la matrice `(require_main, is_stdlib_module)` (4 cas) n'est testée nulle part en isolation ; or c'est exactement le genre de prédicat booléen-x-booléen où une inversion passe inaperçue (CONV-015 le rappelle pour les flags).
- La double-garde `errors.is_empty()` de `run()` (les deux niveaux) n'a pas de test ciblé prouvant qu'un échec de lowering coupe bien le pré-check, et qu'un échec de blocking-check coupe bien post-check/analyses.

CONV-032/033 exigent happy-path **et** au moins un cas d'erreur par unité testable.

**Pourquoi c'est un risque.**
L'ordre des phases est le cœur de correction de tout le compilateur (un dtor inséré avant termination, un widening avant return-type, etc. = miscompile silencieux). S'appuyer uniquement sur un `assert!` debug atteint au hasard d'un run e2e laisse passer une régression d'ordre dans un build release, ou si le chemin e2e concerné disparaît.

**Correction proposée.**
Ajouter un `#[cfg(test)] mod tests` dans `checks_run.rs` :

1. `test_registry_order_is_topological_ok` — appelle `assert_topological(&registry())` explicitement (force la vérification hors d'un run sema).
2. `test_main_present_should_run_matrix` — table des 4 combinaisons `(require_main, is_stdlib_module)` → résultat attendu de `MainPresent::should_run`.
3. Un test négatif construisant un `registry()` réordonné fautif et vérifiant que `assert_topological` panique (sous `#[should_panic]`).

Et, côté `orchestrate`, au moins un test de gate via l'API publique : un programme dont le lowering échoue ne doit avoir lancé aucune passe stampante (vérifiable indirectement par l'absence d'effet, ou via un programme dont un blocking-check échoue → `analyses_run.may_throw == false`).

**Sévérité : S3** (lacune de test sur l'invariant le plus structurant du module).

---

## Axes audités jugés SAINS (pour éviter une correction destructrice)

- **Sûreté mémoire / pointeurs** : aucun `unsafe`, aucun cast de pointeur, aucun GEP, aucune alloc/free dans le périmètre. Les passes inconditionnelles sont des walks `HirVisit` read-only sans indexation par id brut. RAS.
- **`unwrap`/`expect`/`panic` masquant une erreur** : aucun dans `orchestrate.rs`/`checks_run.rs`/`mod.rs`. Les seuls `assert!` sont l'`assert_topological` debug (légitime, harness d'invariant — CONV-023 l'autorise) et les `assert_*` debug de `assert_invariants`.
- **Match avec bras `_` masquant un futur variant** : `type_decl_name` (`orchestrate.rs:412-420`) et `record_exports` (`262-288`) ont un `_ => {}` / `_ => None`, mais ils filtrent volontairement des `DeclarationKind` non-typés/non-exportables au sein d'un AST déjà figé — ce n'est pas un dispatcher HIR au sens CONV-002/003 ; acceptable. `CheckId::as_str` est exhaustif (15 variantes, aucun `_`). RAS.
- **Tailles de fichier** : `orchestrate.rs` 429 l., `checks_run.rs` 321 l. — sous le plafond 450 de CONV-017. RAS.
- **Doc de module `//!`** : présente et précise sur les trois fichiers. Surface `pub(crate)` documentée. RAS (hors l'imprécision #4).
- **SSOT** : le mangle passe par `axle_common::abi::crate_symbol::mangle` ; les labels de pass `--verbose` sont des `&'static str` centralisés dans `CheckId::as_str`. Aucun symbole ABI ni seuil hardcodé. RAS.
- **`Default::default()`** : `synth_dtor` et la pipeline utilisent bien `..Default::default()` pour les champs d'analyse (CONV-026 respecté). C'est d'ailleurs ce qui, combiné à l'ordre, produit le finding #1 — mais le `..Default::default()` lui-même est correct ; c'est le `crate_id` qu'il faut stamper en plus, pas abandonner le default.
- **« Phase sur HIR invalide »** : recherche aboutie, négative pour les passes stampantes. Voir le verdict global.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression du fix | Effort |
|---|---------|---------------|----------|-------------------|--------|
| 1 | Dtors synthétisés non manglés (crate_id ROOT + après `stamp_crate_symbols`) → collision/double-free symboles workspace | `orchestrate.rs:129-137,300-309` ; `synth_dtor.rs:162-184` | **S2** | Faible (iso mono-crate) | Moyen |
| 2 | `build_workspace_with_opts` n'alimente pas `strict_error_model` → opt-in perdu en multi-crate | `hir_builder/mod.rs:277-280` vs `:241-245` | **S3** | Nul (iso cas courant) | Trivial |
| 3 | Garde redondante morte `self.errors.is_empty()` dans `lower_async` | `orchestrate.rs:361-365` | **S4** | Nul | Trivial |
| 4 | Justification erronée du caractère inconditionnel de `run_ffi_string_ownership` (assert hors chemin d'erreur) | `orchestrate.rs:369-371` | **S4** | Nul (commentaire) | Trivial |
| 5 | Zéro test unitaire dans `pipeline/` (`assert_topological`, `should_run`, gates) | `checks_run.rs` (tout), `orchestrate.rs` (gates) | **S3** | Nul (ajout de tests) | Moyen |

**À traiter en priorité** : #1 (sûreté de lien/heap latente en workspace), puis #2 (divergence d'entrées triviale à fermer), puis #5 (verrouiller l'ordre par test), enfin #3/#4 (clarté).
