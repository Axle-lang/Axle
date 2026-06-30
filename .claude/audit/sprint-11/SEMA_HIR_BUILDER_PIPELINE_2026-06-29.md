# Sema — Pipeline & Pass Orchestration Audit

**Date:** 2026-06-29
**Scope:**
- `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs`
- `crates/axle_sema/src/hir_builder/pipeline/checks_run.rs`
- `crates/axle_sema/src/hir_builder/mod.rs`
- `crates/axle_sema/src/hir_builder/passes/mod.rs`
- `crates/axle_sema/src/hir_builder/passes/preregister_ids.rs`
- `crates/axle_sema/src/hir_passes/pipeline.rs`

Context read: `.claude/docs/sema/pipeline/overview.md`, `pre-passes.md`, `config.md`, `.claude/rules/CONVENTIONS.md`.

Audit type: **consolidation** — no features, no code edits proposed beyond surgical fixes / refactors. Test contract (`compile_pass` / `compile_fail` / `pending_features` / `invariants.rs`) preserved.

---

## Résumé

| Sévérité | Compte |
|---|---|
| S1 (crash / mémoire / miscompile / sécurité) | 0 |
| S2 (logic bug / violation d'archi) | 2 |
| S3 (convention / dette / oversized) | 7 |
| S4 (naming / idiome / magic) | 6 |

**Verdict global.** Orchestration saine, fortement documentée, `requires()` + `assert_topological` est une belle défense. **Mais** la défense a un trou réel : une invariante d'ordre déclarée load-bearing (`drop_insertion` AVANT `exception_check`) n'est PAS encodée comme arête `requires`, donc le garde-fou ne la protège pas. C'est le point le plus dangereux du périmètre : aujourd'hui l'ordre est correct, mais un reorder futur passerait l'assert et miscompilerait silencieusement — exactement le scénario que le docstring du fichier prétend empêcher.

Second axe : le flag `inline_trivial == false` est utilisé comme **proxy unique** de tout le preset LSP, à deux endroits, ce qui est un footgun latent de couplage.

---

## Findings

### [S2] L'invariante « drop_insertion AVANT exception_check » n'est pas encodée en `requires` — le garde-fou topologique ne la protège pas

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/checks_run.rs:120-128` (`ExceptionCheck`), contrasté avec le contrat déclaré dans `.claude/docs/sema/pipeline/overview.md:120-121` et le docstring `checks_run.rs:1-13`.

**Problème.** `ExceptionCheck` ne déclare aucune arête `requires()` (il hérite du défaut `&[]`, ligne 75-77). Or la doc (`overview.md:120`) déclare explicitement, comme invariante d'ordre : *« drop_insertion … runs after refcount_balance and before exception_check, so the freshly-inserted decrement / free / dtor statements are counted in throw / exception propagation »*. `assert_topological` (`checks_run.rs:288-301`) ne vérifie qu'une chose : que les `requires` d'un step ont déjà été vus. Comme `ExceptionCheck.requires()` est vide, **un reorder qui place `ExceptionCheck` avant `DropInsertion` passe l'assert sans broncher** (chaîne existante : `DropInsertion → RefcountBalance → Ownership`, rien ne raccroche `ExceptionCheck` après `DropInsertion`).

**Pourquoi (risque).** Le docstring du fichier (lignes 9-13) justifie l'existence du `requires`/`assert_topological` précisément pour « catch an accidental reorder in tests rather than as a silent miscompile in production ». Ici l'invariante la plus sémantiquement chargée du bloc — un destructeur synthétisé (`StackDtor` / `DropOwnedObject`) peut appeler un `drop()` utilisateur qui *throw* — n'est pas couverte. Si un futur edit réordonne, `exception_check` analyserait un HIR *sans* les statements de cleanup insérés, et pourrait **manquer un E0005** (un throw non-attesté traversant un cleanup), laissant passer du code que le modèle d'erreur strict `!`/`?` doit rejeter. Aujourd'hui l'ordre du `registry()` (lignes 246-263) est correct, donc pas de live bug — c'est un trou dans le filet, classé S2 (latent miscompile / arch).

**Correction proposée (no feature).** Ajouter l'arête manquante sur `ExceptionCheck` :
```rust
impl HirCheck for ExceptionCheck {
    // …
    fn requires(&self) -> &'static [CheckId] { &[CheckId::DropInsertion] }
}
```
Cela rend le `assert_topological` réellement gardien de l'invariante documentée. Coût nul (debug-only assert + le test `test_registry_order_is_topological_ok` continue de passer car l'ordre déclaré honore déjà l'arête). **CONV-027 (esprit : write-once / ordre figé vérifié), CONV-034 (préserve les invariants).**

---

### [S2] `inline_trivial == false` sert de proxy unique au preset LSP complet — couplage fragile à deux endroits

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs:93-101` (sélection de config) et `crates/axle_sema/src/hir_passes/pipeline.rs:142-165` (`PipelineConfig::for_lsp`).

**Problème.** Dans `SemaPipeline::build` :
```rust
let cfg = if ctx.inline_trivial {
    PipelineConfig::for_opt_level(0)
} else {
    PipelineConfig::for_lsp()
};
```
Le seul booléen `inline_trivial` décide d'activer **tout** le preset LSP : non seulement l'inliner, mais aussi la désactivation de DCE, peephole, strength_reduce, auto_vectorize, self_tail_call, licm, cse, et le passage à `DiagnosticToggle::ErrorsOnly`. La « LSP-ness » n'est donc pas une donnée explicite : elle est inférée du fait qu'un seul flag soit à `false`. De plus `lower_async` (`orchestrate.rs:390-394`) re-teste `self.ctx.inline_trivial` pour décider de lowerer les coroutines — troisième consommateur du même proxy.

**Pourquoi (risque).** Footgun latent : le jour où un appelant légitime voudra *seulement* désactiver l'inliner (par ex. un test ou un mode debug), il héritera silencieusement de la désactivation de DCE/peephole/… et du skip d'async lowering, produisant un HIR différent de ce qu'il pense demander. C'est une violation de l'orthogonalité des options : un knob (`inline_trivial`) porte la sémantique d'un autre concept (« je suis le chemin LSP read-only »). Documenté (commentaire 93-96 + `config.md:9-13`) mais reste implicite.

**Correction proposée (no feature).** Introduire un champ explicite sur `LowerCtx` (et `AnalyzeOptions`) du type `analysis_mode: AnalysisMode { Codegen, Editor }` (enum, CONV-015), dérivé une seule fois dans `ctx_from_opts` (`mod.rs:237-248`). `build` sélectionne `for_lsp()` sur `matches!(mode, Editor)`, et `lower_async` skippe sur le même critère. `inline_trivial` redevient un simple toggle de transform parmi d'autres. Pas de feature, pas de changement de comportement observable — désambiguïsation du signal. **CONV-015 (enum plutôt que bool sémantique), CONV-001 (un fait = une source).**

---

### [S3] `run_recovering` fait 71 lignes — au-dessus du seuil « phase method < 40 lignes » que le module s'impose

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs:138-209`.

**Problème.** Le docstring du module (ligne 3) affirme *« One method per phase, each under 40 lines »*. Le driver `run_recovering` fait 71 lignes et imbrique deux gardes `if self.errors.is_empty()` plus une demi-douzaine d'étapes inline (returns_owned_string, materialize_temps, strict_error_model, blocking checks, ffi_string_ownership), chacune avec un long commentaire de rationale.

**Pourquoi (risque).** Lisibilité + risque d'erreur lors d'un ajout d'étape : la séquence « programme propre » (lignes 151-204) est un bloc dense où l'ordre est critique (cf. finding S2). Une fonction longue rend plus facile l'insertion d'une étape au mauvais endroit relatif aux deux gates.

**Correction proposée (no feature).** Extraire la séquence post-lowering-propre (lignes 151-205) dans une méthode privée `fn run_on_clean_program(&mut self)` qui contient les deux sous-phases (pré-check / blocking / ffi-string, puis le gate interne pour async + post-check + analyses + asserts). `run_recovering` se réduit alors à : lower, freeze, take_errors, `if empty { self.run_on_clean_program() }`, sort, return. Aucun changement de comportement. **CONV-017 (fonctions < 40 lignes).**

---

### [S3] Le bit `analyses_run.*` est posé séparément de la fonction `compute()` qui fait le travail — drift channel

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs:163-166` (`returns_owned_string`) et `404-407` (`ffi_string_ownership`).

**Problème.** Pattern répété :
```rust
crate::hir_analyses::returns_owned_string::compute(&mut self.ctx.program);
self.ctx.program.analyses_run.returns_owned_string = true;   // posé À LA MAIN, à côté
```
Idem pour `ffi_string_ownership`. Les autres analyses (`run_all`, `orchestrate.rs:422-427`) posent leur bit *à l'intérieur* de `run_all`. Ces deux-là le posent depuis l'orchestrateur, découplé de l'exécution réelle du calcul.

**Pourquoi (risque).** `assert_analyses_ran` (`orchestrate.rs:435`) repose sur ces bits. Si un futur appelant invoque `returns_owned_string::compute(...)` sans poser le bit (ou inversement pose le bit sans appeler compute), l'assert ment. Le couplage travail↔attestation est cassé : c'est exactement le genre de drift que CONV-001/004 cherchent à éliminer (un fait, une source).

**Correction proposée (no feature).** Faire que `compute()` pose lui-même son propre bit `analyses_run` en fin de fonction (comme le font les passes dans `run_all`). L'orchestrateur ne fait alors qu'appeler `compute()`, et l'attestation est inséparable du calcul. **CONV-001 (un fait stampé une fois, par la passe qui le calcule).**

---

### [S3] `build(multi: bool, …)` et `set_base(base: bool)` : booléens positionnels sémantiques avec littéraux `true`/`false` aux call sites

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs:85-92` (signature `build`), call sites `59` (`false`) et `82` (`true`) ; `set_base` ligne `248`, call sites `220`, `229`, `232` (lecture indirecte).

**Problème.** `Self::build(vec![…], false, HashMap::new(), CrateId::ROOT, ctx, prof)` (ligne 56-67) — le `false` nu est indéchiffrable au call site sans aller lire la signature : c'est exactement le cas que CONV-015 proscrit. Idem `Self::build(crates, true, …)` (ligne 82). `set_base(true)` / `set_base(false)` (lignes 229, 232) ont le même défaut.

**Pourquoi (risque).** Inversion d'argument silencieuse : un futur refactor qui réordonne les positionnels de `build` (déjà 6 positionnels — voir S4 ci-dessous) peut intervertir le `bool` avec un autre scalaire sans que le compilateur n'aide.

**Correction proposée (no feature).** Pour `build`, remplacer `multi: bool` par l'enum `BuildShape::{ SingleCrate, Workspace }` (réutilisable avec le `AnalysisMode` du S2 si souhaité). Pour `set_base`, soit un enum `IdView::{ Base, Local }`, soit deux méthodes nommées `enter_base_view()` / `exit_base_view()`. Le champ `multi: bool` (ligne 37) peut rester ou devenir `BuildShape` par cohérence. **CONV-015.**

---

### [S3] `build` a 6 paramètres positionnels — au-delà du seuil CONV-013, candidat à un param-object

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs:85-92`.

**Problème.** `fn build(crates, multi, crate_names, root_bin, ctx, prof)` — 6 positionnels, dont 3 décrivent l'identité workspace (`crates`, `multi`/forme, `crate_names`, `root_bin`) qui voyagent ensemble depuis `new` / `new_workspace`.

**Pourquoi (risque).** CONV-013 plafonne à ~3 positionnels orthogonaux ; au-delà, risque d'inversion (aggravé par le `bool` du finding précédent).

**Correction proposée (no feature).** Grouper l'identité workspace dans un `WorkspaceLayout { crates, shape, crate_names, root_bin }` (CONV-014 `XxxLayout`). `new` et `new_workspace` construisent ce layout ; `build(layout, ctx, prof)` redescend à 3 args. **CONV-013 / CONV-014.**

---

### [S3] `registry()` alloue un `Vec<Box<dyn HirCheck>>` (14 trait objects boxés) à chaque compilation

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/checks_run.rs:246-263`, appelé depuis `run_blocking_checks:273`.

**Problème.** Chaque run de la pipeline alloue 14 `Box` sur le tas pour des adaptateurs sans état (tous des structs ZST : `Ownership`, `Flow`, …). Les `HirCheck` ne portent aucune donnée — l'indirection trait-object + heap est purement structurelle.

**Pourquoi (risque).** Coût négligeable par compilation isolée, mais non nul, et payé même quand un seul fichier est compilé. Plus important : c'est de la complexité (boxing dynamique) là où un dispatch statique suffirait. Pas un bug.

**Correction proposée (no feature, optionnel).** Le pattern « séquence ordonnée + `requires` + `should_run` » est le vrai apport ; il pourrait être conservé sans `Box<dyn>` via un tableau de descripteurs `struct Step { id: CheckId, run: fn(&mut HirProgram, &mut Vec<SemanticError>), requires: &'static [CheckId], should_run: fn(&CheckFlags)->bool }` en `const`/`static`. Élimine 14 allocations/compilation et rend le registre `const`-évaluable. À mettre en balance avec la lisibilité actuelle (les `impl HirCheck` sont très lisibles) — **non prioritaire**, noté pour complétude. **CONV (aucune ; simplification G-4 esprit).**

---

### [S3] Les presets `AnalyzeOptions` réécrivent les 7 champs en littéral complet au lieu de composer / `..Default`

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/mod.rs:140-184` (`for_stdlib`, `with_stdlib`, `for_stdlib_with`).

**Problème.** `for_stdlib` (140-150), `with_stdlib` (155-165) et `for_stdlib_with` (174-184) écrivent chacun les 7 champs explicitement, alors qu'ils ne diffèrent du `Default` que par 2-3 champs. `for_lsp` (193-197), lui, compose correctement (`with_stdlib(meta).with_inline_trivial(false).with_require_main(false)`) — incohérence de style. `for_stdlib_with` est conceptuellement `for_stdlib()` + un `stdlib_meta`.

**Pourquoi (risque).** Même dette que CONV-026 (dans son esprit) : l'ajout d'un futur champ à `AnalyzeOptions` force la mise à jour de 4 sites au lieu d'1 (le `Default`), et un oubli de copie est précisément le « historical failure mode » mentionné en `mod.rs:233-236`.

**Correction proposée (no feature).** Réécrire les presets par composition :
```rust
pub fn for_stdlib() -> Self {
    Self { is_stdlib_module: true, require_main: false, ..Self::default() }
}
pub fn with_stdlib(meta: &'a StdlibMetadata) -> Self {
    Self { stdlib_meta: Some(meta), ..Self::default() }
}
pub fn for_stdlib_with(meta: &'a StdlibMetadata) -> Self {
    Self { stdlib_meta: Some(meta), ..Self::for_stdlib() }
}
```
Réduit la surface de drift à 1 site (`Default`). **CONV-026 (esprit : absorber les champs via `..Default`).**

---

### [S3] Doc drift : `overview.md` annonce « fifteen / twelve read-only » checks ; le code en a 14 (11 read-only + 3 transforms)

**Fichier:ligne:** `.claude/docs/sema/pipeline/overview.md:46` (« 15 HirCheck adapters ») et `:114` (« fifteen HirCheck adapters — twelve read-only checks plus three interleaved »), vs `crates/axle_sema/src/hir_builder/pipeline/checks_run.rs:246-263` (`registry()` = 14 entrées) et le docstring du fichier `:1-3` (« eleven blocking checks plus three interleaved » = 14).

**Problème.** Comptage du `registry()` : 11 checks read-only (Ownership, ExceptionCheck, Flow, ReturnType, RangeCheck, DoubleAwait, AsyncCheck, CloseableCheck, TraitConformance, UnsupportedFeatures, MainPresent) + 3 transforms (RefcountBalance, DropInsertion, ReturnWidening) = **14**. `checks_run.rs` (11+3) est correct ; `overview.md` dit 15/12 — faux d'une unité. (à confirmer : le compte exact « 11 » dépend de TraitConformance qui est bien présent dans le code et dans la liste stage-3 de la doc.)

**Pourquoi (risque).** CONV-035/036 : une doc qui ment est pire qu'absente ; un agent qui lit `overview.md` cherchera un 15ᵉ adaptateur inexistant.

**Correction proposée (no feature).** Corriger `overview.md:46` et `:114` en « fourteen HirCheck adapters — eleven read-only checks plus three interleaved mutating transforms », aligné sur le docstring de `checks_run.rs`. **CONV-035 / CONV-036.**

---

### [S4] `orchestrate.rs` = 440 lignes de production sans module de test inline, frôle le plafond CONV-017

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs` (440 lignes, aucun `#[cfg(test)] mod tests`).

**Problème.** 440/450 lignes de production : marge de 10 lignes avant breach du watchdog `check_file_lengths.sh`. Le fichier mêle le driver, la logique single-crate, et la logique workspace (`lower_all_crates`, `record_exports`, `stamp_crate_symbols`, `set_base`). De plus, zéro test unitaire — l'orchestrateur ne repose que sur l'intégration / les invariants.

**Pourquoi (risque).** Le prochain ajout d'étape breachera le plafond et forcera un split en urgence. Mieux vaut anticiper le découpage.

**Correction proposée (no feature).** Extraire la **mécanique workspace** (`lower_all_crates` multi-branch, `set_base`, `record_exports`, `stamp_crate_symbols`) dans un sibling `pipeline/workspace.rs` (méthodes sur `SemaPipeline` via `impl` séparé, ou fonctions libres prenant `&mut SemaPipeline`). Le driver `orchestrate.rs` ne garde que la séquence de phases. Gain : ~80-100 lignes en moins, séparation single-crate / workspace explicite. **CONV-017 / CONV-018 (split par responsabilité).**

---

### [S4] `preregister_ids.rs` = ~433 lignes de production, frôle aussi le plafond

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/passes/preregister_ids.rs` (production ≈ lignes 1-433 ; `#[cfg(test)] mod tests` à partir de 434).

**Problème.** ~433 lignes de prod sous le cap mais proche, et le fichier mêle deux responsabilités distinctes : (a) `RegisterVisitor` (réservation de slots id, lignes 23-295) et (b) l'évaluation de constantes globales (`eval_global_const`, `eval_const_expr`, `mismatch`, `ty_name`, lignes 297-432).

**Pourquoi (risque).** CONV-018 (1 fichier = 1 responsabilité) : la const-folding de globals n'a pas de cohésion avec la réservation d'ids ; elle est juste appelée depuis `on_variable`. Le fichier porte deux sujets.

**Correction proposée (no feature).** Extraire `eval_global_const` / `eval_const_expr` / `mismatch` / `ty_name` (+ leurs tests) dans `passes/global_const.rs` ; `on_variable` y délègue. Descend `preregister_ids.rs` sous 300 lignes et clarifie la taxonomie. **CONV-017 / CONV-018.**

---

### [S4] Labels de profiling épars en littéraux, sans home central

**Fichier:ligne:** `orchestrate.rs:140,141,151,155,163,172,362,375,415,424` (« register-names », « freeze », « synth-destructors », « crate-symbols », « returns-owned-string », « materialize-temps », « pre-check », « blocking-checks », « post-check », « analyses ») ; `checks_run.rs:40-57` (`CheckId::as_str`) ; `pipeline.rs:201-299` (« const_fold », « peephole », …).

**Problème.** Les clés de timing `timed(prof, "…", …)` sont des littéraux dispersés. Contrairement aux ABI symbols (CONV-005) et LLVM labels (CONV-006), il n'existe pas de règle SSOT pour ces clés — elles ne sont que d'affichage (`--verbose --timings`).

**Pourquoi (risque).** Faible : pas de consommateur par nom, donc pas de drift fonctionnel. Mais si un jour un outil agrège les samples par clé, deux orthographes (« blocking-checks » vs « blocking_checks ») divergeraient. `CheckId::as_str` est déjà un home propre pour les checks ; les phases n'en ont pas.

**Correction proposée (no feature, optionnel).** Centraliser les libellés de phase dans des `const &str` (par ex. un petit module `pipeline::phase_labels`) au même titre que `CheckId::as_str` l'est pour les checks. Non prioritaire (display-only). **CONV-005/006 (esprit SSOT), informationnel.**

---

### [S4] `lower_async` re-teste `inline_trivial` comme proxy LSP — duplication du critère de mode

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs:390-394`.

**Problème.** `if self.ctx.inline_trivial { async_lowering::run(...) }` — même proxy que le finding S2 (« inline_trivial == path codegen »). Le commentaire l'explicite (« Skipped on the LSP path (inline_trivial off …) »), mais le critère est dupliqué (3ᵉ lecture du même flag pour une décision qui n'a rien à voir avec l'inlining).

**Pourquoi (risque).** Couvert par le S2 ; noté ici comme site concret de duplication du critère de mode.

**Correction proposée.** Résolu par le `AnalysisMode` du S2 : `if matches!(self.mode, AnalysisMode::Codegen)`. **CONV-015 / S2.**

---

### [S4] `for_opt_level` : la saturation `_ => for_opt_level(3)` rebondit vers `for_opt_level(0)` — indirection inutile

**Fichier:ligne:** `crates/axle_sema/src/hir_passes/pipeline.rs:86-106`.

**Problème.** `match level { 0 => {…}, 1..=3 => Self::for_opt_level(0), _ => Self::for_opt_level(3) }`. Le bras `_` appelle `for_opt_level(3)` qui retombe sur `1..=3` → `for_opt_level(0)`. Double indirection pour dire « tout niveau ≥1 == niveau 0 aujourd'hui ».

**Pourquoi (risque).** Lisibilité seulement ; comportement correct. Un lecteur doit suivre deux rebonds pour conclure « tout == O0 ».

**Correction proposée (no feature).** `_ => Self::for_opt_level(0)` directement, ou commentaire explicitant que les niveaux convergent tous vers O0 tant que les paliers LLVM ne sont pas branchés. **CONV-029 (intent).**

---

### [S4] `multi: bool` en champ de struct — un enum de mode serait plus parlant

**Fichier:ligne:** `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs:37`.

**Problème.** Le champ `multi: bool` (et ses lectures `if self.multi` aux lignes 154, 235, 240, 249) encode « build workspace vs single-crate ». CONV-015 vise les *arguments* positionnels, mais un champ nommé d'après un enum (`shape: BuildShape`) se lirait mieux aux call sites (`if self.shape.is_workspace()`).

**Pourquoi (risque).** Cosmétique. `multi` est ambigu hors contexte (multi quoi ?).

**Correction proposée (no feature).** Fusionner avec le `BuildShape` proposé en S3 (build 6-params) ; ou renommer `multi` → `is_workspace`. **CONV-015 (esprit) / naming.**

---

## Doublons

| Pattern | Occurrences | Helper proposé | Emplacement |
|---|---|---|---|
| `compute(&mut program); program.analyses_run.X = true;` (travail + attestation découplés) | `orchestrate.rs:163-166`, `404-407` | Faire que chaque `compute()` pose son propre bit en fin de fonction (comme les passes de `run_all`) | dans `hir_analyses::returns_owned_string` / `::ffi_string_ownership` |
| Presets `AnalyzeOptions` réécrivant les 7 champs en entier | `mod.rs:140-150`, `155-165`, `174-184` | Composition `..Self::default()` / `..Self::for_stdlib()` | `mod.rs` (les presets eux-mêmes) |
| Test du proxy `inline_trivial` pour décider du mode LSP/codegen | `orchestrate.rs:97-101`, `390-394` + `pipeline.rs:142` | Champ explicite `AnalysisMode { Codegen, Editor }` dérivé une fois dans `ctx_from_opts` | `LowerCtx` + `AnalyzeOptions` (`mod.rs`) |
| Garde `if self.multi { … }` autour des étapes workspace | `orchestrate.rs:154`, `235`, `240`, `248-251` | Encapsuler dans un `impl SemaPipeline` workspace (sibling `workspace.rs`) où les no-ops single-crate disparaissent | `pipeline/workspace.rs` (nouveau) |

Aucune duplication de **logique métier lourde** détectée dans le périmètre — les doublons sont structurels / de configuration.

---

## Fichiers trop longs / découpage

| Fichier | Lignes prod (≈) | Statut | Découpage proposé |
|---|---|---|---|
| `pipeline/orchestrate.rs` | 440 | **Frôle** le cap (440/450), 0 test | Extraire la mécanique workspace (`lower_all_crates` multi, `set_base`, `record_exports`, `stamp_crate_symbols`) → `pipeline/workspace.rs` (~−90 lignes). Voir S4. |
| `passes/preregister_ids.rs` | ~433 | **Frôle** le cap | Extraire la const-folding de globals (`eval_global_const`, `eval_const_expr`, `mismatch`, `ty_name` + tests) → `passes/global_const.rs` (~−135 lignes). Voir S4. |
| `pipeline/checks_run.rs` | ~302 (366 avec tests) | OK | RAS (saine). |
| `hir_builder/mod.rs` | ~315 (346 avec tests) | OK | RAS. |
| `hir_passes/pipeline.rs` | ~302 (385 avec tests) | OK | RAS. |
| `passes/mod.rs` | ~260 (360 avec tests) | OK | RAS. |

Les deux fichiers « frôlant » sont à découper **préventivement** : tous deux ont une seconde responsabilité naturellement détachable, donc le split améliore la taxonomie (CONV-018) en plus de la marge.

---

## Centralisation / SSOT

**Bon élève (à conserver).**
- `crate_symbol::mangle` via `axle_common::abi` (`orchestrate.rs:331`) — symbole ABI centralisé, conforme CONV-005.
- `CheckId::as_str` (`checks_run.rs:38-58`) — un seul home pour les labels de check.
- `ctx_from_opts` (`mod.rs:237-248`) — point unique de copie des champs de config (le commentaire 233-236 documente que c'est précisément l'anti-drift voulu). À étendre au `AnalysisMode` (S2).

**À améliorer.**
- **Labels de phase** (`timed(prof, "register-names"/"freeze"/…)`, `orchestrate.rs`) — épars, pas de home central contrairement aux checks. Display-only donc S4, mais un module `phase_labels` symétrique à `CheckId::as_str` fermerait la porte au drift d'orthographe. Voir S4.
- **Bits `analyses_run`** posés hors `compute()` (`orchestrate.rs:166,406`) — la SSOT « le calcul atteste lui-même » est rompue pour 2 analyses sur ~22. Voir S3.
- **Proxy de mode** `inline_trivial` — un même fait (« chemin éditeur read-only ») est dérivé à 3 endroits depuis un flag qui devrait être orthogonal. SSOT à instaurer via un enum de mode. Voir S2.

Aucun ABI symbol / LLVM label / threshold numérique inline détecté dans le périmètre (CONV-005/006/007 propres).

---

## Synthèse priorisée

1. **[S2 — à corriger en priorité] `ExceptionCheck` sans `requires(DropInsertion)`** (`checks_run.rs:120-128`). Le filet topologique a un trou sur l'invariante la plus chargée du bloc (un dtor synthétisé peut throw). Fix d'une ligne, coût nul, ferme un futur miscompile silencieux. **Le seul changement que je recommande d'appliquer immédiatement.**

2. **[S2] Désambiguïser le proxy `inline_trivial` → preset LSP** (`orchestrate.rs:93-101,390-394` + `pipeline.rs:142`). Introduire `AnalysisMode { Codegen, Editor }` ; supprime un footgun de couplage à 3 sites. Touche `AnalyzeOptions` / `LowerCtx` — à coordonner avec @architect / @lsp.

3. **[S3] Découper préventivement `orchestrate.rs` (440) et `preregister_ids.rs` (433)** — tous deux frôlent le cap CONV-017 avec une seconde responsabilité détachable (workspace ; const-folding de globals).

4. **[S3] Recoller travail↔attestation des `analyses_run`** (`orchestrate.rs:166,406`) et **composer les presets `AnalyzeOptions`** (`mod.rs:140-184`) — réduire les surfaces de drift à 1 site chacune.

5. **[S3/S4] Hygiène signatures** : enum au lieu de `bool` positionnel (`build`/`set_base`, CONV-015), param-object `WorkspaceLayout` pour `build` 6-args (CONV-013/14).

6. **[S4] Corriger le comptage doc** (`overview.md:46,114` : « fifteen/twelve » → « fourteen/eleven »), CONV-035/036.

**Note architecture (où le HIR-level optim serait plus sûr).** Le mécanisme `requires()` + `assert_topological` de `checks_run.rs` est un excellent modèle : il rend l'ordre des passes vérifiable comme donnée. Si le même formalisme (arêtes de dépendance explicites + assert topologique debug) était appliqué à `hir_passes::pipeline` (les transforms pré/post-check, aujourd'hui ordonnés implicitement par l'ordre des `if t.x {}` dans `run_pre_check`/`run_post_check` avec rationale en commentaire seulement), les invariantes d'ordre des optimisations (`licm` avant `cse` avant `dce`, `array_idioms` avant `uninit_alloc`, `auto_vectorize` avant `slot_class`) seraient vérifiées mécaniquement plutôt que documentées en prose — fermant la même classe de trou que le S2, côté transforms. À considérer comme un futur durcissement (non-feature, pas dans cet audit).
