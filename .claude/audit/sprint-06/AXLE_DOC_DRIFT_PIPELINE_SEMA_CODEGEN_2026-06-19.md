# Dérive documentaire — pipeline `sema` / `codegen`

> **Date** : 19 juin 2026
> **Thématique** : cohérence documentation interne (`.claude/docs`, doc-comments) ↔ code réel.
> **Sévérité** : maintenabilité — **élevée pour un projet bientôt public**.
> **Risque de régression des corrections** : nul (on ne touche qu'à des commentaires/markdown).

---

## 1. Pourquoi ce rapport est prioritaire pour un projet public

Le projet revendique que sa documentation décrit le *code de production* (cf. `.claude/docs/README.md` : « Files without a marker describe production code »). Or plusieurs documents structurants décrivent une version **antérieure** du pipeline. Pour un contributeur externe, ces docs sont la première carte du territoire : une carte fausse coûte des heures et érode la confiance. Le code, lui, est correct ; c'est la **carte** qui a divergé.

La dérive est d'autant plus traître qu'elle est *plausible* : les chiffres et les listes sont précis, donc crédibles, mais faux.

---

## 2. Constats détaillés

### 2.1 — Diagramme « 6 stages » du pipeline sema incomplet

**Source doc** : `.claude/docs/sema/pipeline/overview.md`, schéma ASCII « 6-stage orchestration ».
**Source code** : `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs`, méthode `SemaPipeline::run()`.

Le `run()` réel insère, **entre** le stage 2 (pré-check transforms) et le stage 3 (blocking checks), trois étapes que le diagramme ne mentionne pas :

```
returns_owned_string::compute        (+ flip analyses_run.returns_owned_string)
materialize_temps::run               (hoist des temporaires owned-string)
... run_blocking_checks ...
ffi_string_ownership::compute        (+ flip analyses_run.ffi_string_ownership)
```

Conséquence : un lecteur du diagramme croit que `materialize_temps` n'existe pas, ou que `ffi_string_ownership` tourne dans le stage 5 (« Analyses ») — alors qu'il tourne **avant** `lower_async`, et le code le commente explicitement comme « MUST run before async lowering ». L'ordre est **load-bearing** (un commentaire de 8 lignes l'explique dans `run()`), donc l'omettre du diagramme cache précisément l'invariant le plus fragile.

> **Correction** : ajouter au diagramme un encart « 2.5 — Pré-checks d'ownership de chaîne » listant `returns_owned_string` → `materialize_temps`, et déplacer `ffi_string_ownership` du stage 5 vers un encart « 3.5 » avec la note « avant `lower_async` ».

---

### 2.2 — Nombre de checks bloquants : doc dit 11–12, le registre en a 15

**Source doc 1** : `.claude/docs/overview/pipeline.md` → « 12 HirCheck adapters run in declared array order ».
**Source doc 2** : `.claude/docs/sema/pipeline/overview.md` → « twelve `HirCheck` adapters — nine read-only checks plus three interleaved mutating transforms ».
**Source code header** : `crates/axle_sema/src/hir_builder/pipeline/checks_run.rs`, doc-module → « The **eleven** blocking checks plus three interleaved mutating transforms ».

**Réalité** — `registry()` dans `checks_run.rs` retourne **15 entrées** :

| # | Adapter | Type |
|---|---------|------|
| 1 | `Ownership` | check |
| 2 | `RefcountBalance` | transform ⟂ |
| 3 | `DropInsertion` | transform ⟂ |
| 4 | `ExceptionCheck` | check |
| 5 | `Flow` | check |
| 6 | `ReturnType` | check |
| 7 | `ReturnWidening` | transform ⟂ |
| 8 | `RangeCheck` | check |
| 9 | `DoubleAwait` | check |
| 10 | `AsyncCheck` | check |
| 11 | `CloseableCheck` | check |
| 12 | `AbstractMethods` | check |
| 13 | `InterfaceConformance` | check |
| 14 | `UnsupportedFeatures` | check |
| 15 | `MainPresent` | check |

→ **12 checks + 3 transforms = 15**. Les trois documents donnent trois chiffres différents (« 12 adapters », « eleven checks », « twelve adapters … nine read-only »), **tous faux**, et **aucun** ne mentionne `AsyncCheck`, `AbstractMethods`, `InterfaceConformance` dans son énumération.

C'est une triple incohérence : entre docs, entre doc et code, et **interne au header du fichier source lui-même**.

> **Correction** :
> - `checks_run.rs` header : « The **twelve** blocking checks plus three interleaved mutating transforms ».
> - `pipeline.md` : « **15** HirCheck adapters (12 checks + 3 transforms) ».
> - `sema/pipeline/overview.md` : compléter le bloc ASCII du stage 3 avec `async_check`, `abstract_methods`, `interface_conformance` (avec leur `requires` : `async_check` après `double_await`, `interface_conformance` après `abstract_methods`).
> - **Bonus structurel** (voir rapport 02) : si on remplace les 15 `impl HirCheck` par une macro déclarative, on peut générer ce tableau à partir de la donnée, supprimant la source même de la dérive.

---

### 2.3 — Liste des analyses (stage 5) : 4 analyses absentes de la doc, 1 mal placée

**Source doc** : `.claude/docs/sema/pipeline/overview.md`, stage 5 « Analyses (hir_analyses/run_all) ».
**Source code** : `crates/axle_sema/src/hir_analyses/mod.rs::run_all`.

Liste documentée (stage 5) :
`may_throw · tail_call · call_effects · purity · termination · arena_usage · ffi_string_ownership · ctor_init · loop_shape · alloc_routing · loop_arena_scope · loop_unroll · index_signedness · main_signature · param_abi_attrs · load_abi_attrs · inline_decision · subclass_closure`

Liste réelle exécutée par `run_all`, dans l'ordre :
`may_throw · tail_call · call_effects · purity · termination · `**`cold_fn`**` · arena_usage · ctor_init · `**`zero_init`**` · loop_shape · alloc_routing · loop_arena_scope · loop_unroll · index_signedness · main_signature · `**`tail_expr`**` · param_abi_attrs · load_abi_attrs · inline_decision · subclass_closure · `**`interface_vtables`**

Écarts :
- **Manquantes dans la doc** : `cold_fn`, `zero_init`, `tail_expr`, `interface_vtables` (4 analyses non documentées).
- **Mal placée** : `ffi_string_ownership` est listée dans le stage 5 alors qu'elle s'exécute en réalité **avant `lower_async`** (cf. §2.1) ; `run_all` ne l'exécute pas (un commentaire dans `run_all` le dit : « Per-fn FFI-string ownership runs earlier, BEFORE async lowering »).

> **Correction** : régénérer la liste du stage 5 *à partir de la source d'autorité*, qui devrait être `run_all` lui-même. Voir rapport 02 §sur le repli du flip `analyses_run` dans la macro `analysis!` : une fois la macro en place, on peut écrire un test ou un `build.rs`/doc-test qui imprime l'ordre exact, rendant la liste markdown dérivée et non recopiée à la main.

---

### 2.4 — Commentaire périmé dans le dispatcher de statements codegen

**Source** : `crates/axle_codegen/src/hir_codegen/stmt/dispatcher.rs`, bloc de commentaire au-dessus des bras `TryCatch` / `Synchronized` / `Defer`.

Le commentaire affirme :

> « Statements whose runtime implementation is pending fail loudly with `CodegenError::Unsupported` — silently walking their bodies would produce binaries that appear to "compile" but don't honour the source semantics (a `try { … } catch { … }` that never catches, a `defer free(ptr)` that runs eagerly). »

… puis **les bras juste en dessous implémentent réellement** `TryCatch` (`exceptions::lower_try_catch`), `Synchronized` (`synchronized::lower_synchronized`) et `Defer` (push sur la `defer_stack`). Le commentaire décrit donc un état du monde où ces constructs étaient des stubs, qui n'est plus vrai. Seuls `TryResources` et `NestedItem::Type` restent des `internal_err` (rejetés en amont par sema E0703/E0705).

> **Correction** : réécrire le commentaire pour distinguer (a) les constructs **implémentés** (`TryCatch`, `Synchronized`, `Defer`) et (b) les constructs **gatés par sema** qui ne devraient jamais atteindre ce dispatcher (`TryResources` → E0703, `NestedItem::Type` → E0705) et qui retournent un `internal_err` de défense en profondeur.

---

### 2.5 — Référence à un `HirStmtKind::Unset` inexistant

**Source doc** : `.claude/docs/codegen/pipeline/overview.md` → « plus a few stmts like `TryResources` / `Unset` / `NestedItem` ».
**Source code** : `crates/axle_codegen/src/hir_codegen/stmt/dispatcher.rs` (dispatcher exhaustif) — **aucun** bras `Unset`.

Le dispatcher de statements étant exhaustif sans bras `_`, l'absence de bras `Unset` prouve que `HirStmtKind::Unset` n'existe **plus** dans `axle_hir` (sinon la compilation casserait). La doc référence une variante supprimée.

> **Correction** : retirer `Unset` de la phrase. Vérifier au passage qu'aucun autre doc ne référence cette variante (`grep -rn 'Unset' .claude/docs`).

---

## 3. Cause racine & remède systémique

Toutes ces dérives ont la **même cause** : des **listes/compteurs recopiés à la main** dans le markdown et les doc-comments, qui ne sont pas régénérés quand on ajoute un check ou une analyse. Le projet a déjà la bonne intuition ailleurs (les watchdogs CI dérivent des règles depuis le code) ; il manque l'équivalent pour la *documentation de pipeline*.

**Remède recommandé (sans feature, outillage interne)** :

1. Faire de `registry()` (`checks_run.rs`) et de `run_all()` (`hir_analyses/mod.rs`) les **seules sources d'autorité** de l'ordre des phases.
2. Ajouter un test `#[test]` (ou un doc-test) qui sérialise l'ordre des checks et des analyses en une chaîne stable, et compare à une chaîne attendue *commitée*. Quand on ajoute une phase, le test casse → on met à jour la chaîne attendue **et** le markdown dans le même commit (ou un script `tools/regen_pipeline_doc.sh` régénère la section markdown).
3. Marquer les sections markdown auto-générées par des balises `<!-- BEGIN pipeline-order -->` / `<!-- END -->` pour qu'un script puisse les remplacer sans toucher au reste.

Ce remède transforme « doc qui dérive silencieusement » en « doc dont la dérive casse un test » — cohérent avec la philosophie du reste du projet.

---

## 4. Checklist de correction

- [ ] `sema/pipeline/overview.md` : ajouter encart 2.5 (`returns_owned_string`, `materialize_temps`) et 3.5 (`ffi_string_ownership` avant `lower_async`).
- [ ] `sema/pipeline/overview.md` : compléter stage 3 (15 adapters dont async/abstract/interface) et stage 5 (4 analyses manquantes, retirer `ffi_string_ownership`).
- [ ] `overview/pipeline.md` : « 12 » → « 15 HirCheck adapters ».
- [ ] `checks_run.rs` : header « eleven » → « twelve », énumérer les 3 checks oubliés.
- [ ] `codegen/stmt/dispatcher.rs` : réécrire le commentaire « pending » (try/synchronized/defer désormais implémentés).
- [ ] `codegen/pipeline/overview.md` : retirer `Unset`.
- [ ] Mettre en place le test « ordre de pipeline = chaîne attendue » + balises markdown auto-générables.
