# Axle — Design d'un système de build incrémental fin

> **Statut.** Design + plan d'implémentation ; le système de queries reste à construire.
> Une **première tranche grossière existe** : `crates/6-tools/axle_cli/src/build_cache.rs`
> (`axle build --incremental`, opt-in) — un cache d'artefact entier adressé par contenu qui
> saute codegen + link quand rien de ce qui détermine la sortie n'a bougé. Son en-tête le
> dit lui-même : « deliberately whole-artefact, not the per-`FunctionId` query system the
> audit targets ». Ce document décrit la granularité fine que cette tranche n'atteint pas.
> **Périmètre.** `axle_cli`, `axle_parser`, `axle_sema`, `axle_codegen`, `axle_hir`, interfaces `axle_runtime` / `axle_stdlib`.
> **Date.** 18 mai 2026. Les citations `fichier.rs:ligne` ont glissé depuis ; les chemins de fichier, eux, sont à jour.
> **Hypothèse forte.** Le compilateur reste mono-binaire (`axle build foo.axle` → `foo.exe`). L'incrémentalité opère **dans** une invocation (workspace LSP qui reste vivant, mode `--watch`) **et entre** invocations (cache disque `target/.axle-db/`).

---

## §0. Préambule

### 0.1 Sources lues

Dans l'ordre de pertinence pour ce design :

- **Architecture/pipeline.**
  - `.claude/docs/overview/{philosophy,pipeline,crate-layout}.md`
  - `.claude/docs/sema/pipeline/{overview,pre-passes,config}.md`
  - `.claude/docs/sema/lowering/{ast-to-hir-contract,lower-ctx,type-resolution,stdlib-class-synthesis,int-eval}.md`
- **Code pipeline.**
  - `crates/6-tools/axle_cli/src/pipeline/{mod,front,emit,workspace}.rs` — orchestrateur (`front::run_analysis_pipeline`, `emit::compile_emit_with_opts`, `workspace::compile_workspace_emit`)
  - `crates/2-sema/axle_sema/src/lib.rs` + `crates/2-sema/axle_sema/src/hir_builder/mod.rs` — entrées `analyze_with_opts` / `analyze_workspace` + `build_with_ctx`, l'orchestration de phases vivant dans `hir_builder/pipeline/orchestrate.rs`
  - `crates/2-sema/axle_sema/src/hir_builder/passes/` (`preregister_ids`, `preregister_signatures`, `lower_decls`)
  - `crates/2-sema/axle_sema/src/hir_analyses/` (`may_throw`, `tail_call`, `purity`, `termination`, `arena_usage`, … et la table `schedule.rs`)
  - `crates/2-sema/axle_sema/src/hir_passes/{pipeline.rs,transforms_schedule/}`
  - `crates/2-sema/axle_sema/src/hir_builder/tables/mod.rs` (`IdTable`, `freeze()`)
  - `crates/2-sema/axle_sema/src/hir_builder/ctx/{lower_ctx,function_ctx,snapshot}.rs`
  - `crates/0-base/axle_hir/src/query/span_index.rs` (`SpanIndex`, consommée par le LSP)
  - `crates/3-codegen/axle_codegen/src/compiler/emit.rs` — `Compiler::compile_hir_to_{ir_str,binary,bitcode,asm,object}`
  - `crates/3-codegen/axle_codegen/src/hir_codegen/{mod,ctx/program_codegen}.rs` — `ProgramCodegen::compile` 3-pass
  - `crates/3-codegen/axle_codegen/src/hir_codegen/functions/{declare,emit_body}.rs`
  - `crates/0-base/axle_hir/src/{lib,ids}.rs` + `program/mod.rs`
  - `crates/1-frontend/axle_parser/src/lib.rs` (entrée `parse`)
  - `crates/6-tools/axle_lsp/src/{analysis,server,document}.rs` — `analyze_once`, `last_good_analysis`
  - `crates/6-tools/axle_lsp/src/stdlib.rs`
- **Audits / roadmap / règles.**
  - `.claude/roadmap/README.md` (intégral, §7 LSP Phase 5 + §10 maintenance)
  - `.claude/roadmap/lsp-roadmap.md`
  - the sprint-02 sema/codegen, hir_builder↔codegen, and perf audits (git history)
  - `.claude/rules/CONVENTIONS.md` (CONV-001…038, contraintes Result/Option, no-unwrap, etc.) et `ARCHITECTURE.md` (R-01…R-09)
- **`Cargo.toml`** workspace (22 membres, plus les deux crates fuzz exclus).
- **Tooling.** `tools/watchdogs/check_layers.sh`, `tools/watchdogs/check_no_debug_format_in_diag.sh`, `tools/watchdogs/check_no_dummy_span.sh`.

### 0.2 État actuel — full rebuild systématique

Le pipeline `axle_cli::pipeline` recompile **tout** à chaque invocation (hors `--incremental`, cf. point 4) :

```
source : &str ──► tokenize_with_source ──► axle_parser::parse ──► axle_sema::analyze_with_opts ──► axle_codegen::Compiler::compile_hir_to_binary ──► lld
                  (full file)               (full Program)         (full HirProgram, 6 phases)    (full LLVM Module, 3 pass)        (full link)
```

La seule incrémentalité à grain fin est absente. Ce qui existe :

1. **`OnceLock` sur `stdlib_metadata()`** dans `axle_cli/src/pipeline/mod.rs` (`static CELL`) — déserialise `STDLIB_METADATA` une fois par processus. Persistant entre les compilations d'un même `axle build --watch` si un tel mode existait ; aujourd'hui le processus quitte après chaque invocation.
2. **`Document::last_good_analysis`** (`axle_lsp/src/document.rs:49`) — garde le dernier `Analysis` réussi pour servir hover/completion pendant que l'utilisateur tape du code invalide. **Ce n'est pas un cache**, c'est un fallback ; chaque keystroke (après le debounce `dispatch.rs::DEBOUNCE_MS` = 150 ms) re-run `analyze_once` complet.
3. **Codegen LLVM bitcode embedded** dans `axle_stdlib` — la stdlib est pré-compilée à build time du compilateur, linkée au user binary via `axle_codegen::binary`. C'est un cache **inter-build du compilateur**, pas inter-build de l'utilisateur.

4. **Cache d'artefact entier** — `axle_cli/src/build_cache.rs`, derrière `axle build
   --incremental` (opt-in, `cli_args.rs:166`). La clé plie la source résolue, le chemin
   d'entrée et de sortie, le genre d'`--emit`, chaque option qui affecte codegen, le
   `STDLIB_SOURCE_FINGERPRINT` et le mtime de l'exécutable compilateur lui-même. Il saute
   codegen + `lld` sur un rebuild no-op, et ne peut que provoquer une reconstruction
   inutile, jamais servir un artefact périmé. C'est du tout-ou-rien : un caractère changé
   dans n'importe quelle fonction rebuild tout.

Pas de cache AST, pas de cache HIR, pas de cache LLVM IR utilisateur, pas de cache
d'analyses — c'est-à-dire aucune granularité en-deçà de l'artefact. Le compilateur reste
*batch* à l'intérieur d'un build.

### 0.3 Mesures de baseline

> **`axle build --timings` existe** (`axle_common::Profiler`) et imprime le coût
> par phase. Le tableau ci-dessous est antérieur : ses chiffres sont **estimés**
> à partir de la taille du code et d'autres compilateurs, jamais mesurés ici.
> **Prendre une vraie lecture avant de dimensionner quoi que ce soit dessus** —
> l'étage 7 en particulier est dimensionné par ce tableau.

Les ordres de grandeur ci-dessous sont estimés à partir de la taille du code
(lignes Rust, complexité des passes) et de la connaissance des compilateurs
Rust/clang similaires :

| Phase | Coût relatif (mono-fichier ~1 kLOC) | Cible incrémentale réaliste |
|---|---:|---:|
| Tokenize | ~1 % | inchangé (file-level cache trivial) |
| Parse | ~5 % | inchangé |
| Sema pre-passes (3 visiteurs) | ~10 % | cache function-level |
| Sema transforms (Phase A+B) | ~5 % | cache function-level |
| Sema checks (5 walkers) | ~10 % | cache function-level |
| Sema analyses (10 passes) | ~10 % | cache function-level pour passes locales, fixpoint mémoïsé pour passes globales (may_throw) |
| Codegen 3-pass | ~25 % | cache LLVM function-level + bitcode |
| **LLVM opt + emit** (`run_passes("default<O…>")` + `write_to_file`) | ~30 % | **gain attendu prioritaire** : éviter de re-lancer LLVM sur les fonctions inchangées |
| **lld** | ~5 % | toujours nécessaire mais court |

**Hypothèses de gain** :

- **Edit trivial** (ajouter une ligne `let x = 1;` dans **une** fonction sur 100) : passer de 100 % du temps à **~5 %** (parse + sema d'une seule fn + codegen + opt d'une seule fn + relink complet).
- **No-op rebuild** (rien n'a changé) : passer à **~1-2 %** (verif fingerprints + relink éventuel — idéalement skip total via fingerprint du binaire final).
- **Edit signature publique** (changement d'API d'une fn appelée par 50 autres) : ~30 % du temps (les 51 fonctions doivent re-passer codegen + LLVM opt).
- **Worst case** (édit du fichier `main.axle` racine ou de la stdlib) : ~100 % — c'est par construction un full rebuild, on ne peut pas mieux.

### 0.4 Note sur la portée "multi-fichier"

`axle_ast::Program` est toujours l'unité d'un fichier — `{ declarations, span, link_libs }`
(`crates/0-base/axle_ast/src/program.rs:6`) — mais le **workspace multi-crate existe
au-dessus** : `axle_project` lit un manifeste `axle.toml`, `axle_cli/src/pipeline/workspace.rs`
compile N `axle_project::CrateUnit` en un seul `HirProgram` via
`axle_sema::analyze_workspace`, chaque crate portant son `CrateId` et son `SourceId` dans
une `SourceMap` unique, et `pipeline/front.rs` fusionne les modules frères d'un même crate
avant l'analyse.

L'incrémentalité **file-level** a donc déjà un sens utilisateur : les unités de cache sont
le module et le crate, pas seulement la cible passée en ligne de commande. Le query system
reste conçu pour les deux — la clef `SourceId` est polymorphique — mais l'« interprétation
forte » n'est plus un préalable à obtenir : elle est là.

---

## §1. Audit de l'incrémentabilité actuelle

### 1.1 Vue d'ensemble par phase

| Phase | Granularité naturelle | Bloquant à l'incrémental | Effort de levée |
|---|---|---|---|
| Lex | file-level | aucun | trivial |
| Parse | file-level | aucun | trivial |
| Pre-pass 1 — `preregister_ids` | **program-level (Vec<Decl>)** | alloue `FunctionId` / `TypeId` séquentiels depuis `program.functions.len()` | refactor IDs |
| Pre-pass 2 — `preregister_signatures` | program-level | dépend de l'IdTable peuplée par pré-pass 1 | dérive du précédent |
| Pre-pass 3 — `lower_decls` | function-level (en théorie) | `LowerCtx` est un god-struct, l'allocation de `HirNodeId` (`node_ids: NodeIdAllocator`) est globale | split de `LowerCtx` (déjà prévu `refactor.md` §10.3) |
| Transforms pre-check (`const_fold`, `escape::promote_stack_allocations`, idiomes) | function-level | mute `HirProgram` directement, mais sans cross-fn dépendance autre que la signature | facile |
| Checks bloquants (`ownership`, `exception_check`, `flow`, `return_type`, `range_check`, `double_await`, `unsupported_features`) | function-level pure-read | aucun écrit après ce stade ; lit la signature des callees pour `exception_check` | facile |
| Transforms post-check (`inline_trivial`, `dce`, `strength_reduce`, `slot_class`, `monotonic_break`, `uninit_alloc`) | function-level (sauf `inline_trivial` qui lit les bodies des callees) | dépendance inter-fonction explicite | tractable |
| Analyses lecture-seule (`may_throw`, `tail_call`, `purity`, `termination`, `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `param_abi_attrs`, `inline_decision`) | mixte : function-local pour 8/10, fixpoint module-level pour `may_throw` et indirectement `tail_call` | fixpoint sur call-graph | mémoïsation fixpoint dédiée |
| Codegen pass 1 — `decl_types` | program-level | itère `hir.types` séquentiellement, alimente `mcg.type_mapper` | facile : type-level caching |
| Codegen pass 2 — `functions::declare` | program-level mais shape function-level | écrit `mcg.functions[fid.0]` indexé par `FunctionId` | l'index pivot doit être stable cross-edit |
| Codegen pass 3 — `functions::emit_body` | **function-level pur** | `emit_body(self, i, f)` est strictement function-local ; lit le module pour les helpers runtime déclarés lazily | **point d'incrémentalité le plus immédiat** |
| LLVM opt (`module.run_passes`) | module-level | passe sur tout le `Module` LLVM en bloc | granularité gérable via per-function bitcode caching (LLVM Module-level merge à la fin) |
| Object emit (`write_to_file`) | module-level | dépend du Module final | inutile de cacher : c'est rapide une fois le Module prêt |
| Link (`lld`) | binaire-level | dépend de l'object + libs runtime/stdlib | toujours rejoué si l'object change |

### 1.2 Passes déjà localement incrémentalisables

Bonne nouvelle, beaucoup plus que je ne le craignais en démarrant l'audit :

1. **La plupart des analyses lecture-seule sont function-local.** La table
   `hir_analyses/schedule.rs` en compte aujourd'hui une cinquantaine de lignes ; les huit
   ci-dessous restent représentatives de la forme :
   - `purity::run` (`hir_analyses/purity.rs`) — walk d'un body, sortie dans `program.purity` keyed par `FunctionId`. Pas de dépendance inter-fonction.
   - `termination::compute` — idem.
   - `arena_usage::compute` — idem.
   - `ctor_init::run` — par-class mais ne lit que la définition de la classe, pas les autres bodies.
   - `loop_shape::run` — function-local.
   - `main_signature::run` — touche uniquement `main`.
   - `param_abi_attrs::run` — function-local par paramètre.
   - `inline_decision::run` — lit le body de la fn, classifie.

   Chacune peut devenir une query `fn analyze_X_of_function(db, fid) -> XInfo` mémoïsée par `(FunctionId, fingerprint_of_body)`.

2. **`tail_call::compute`** est local : marque les `HirNodeId` des sites tail-call dans le body. Function-local.

3. **Checks bloquants sont quasi-function-local** : `ownership`, `flow`, `return_type`, `range_check`, `double_await`, `unsupported_features` n'ont besoin que de la signature des callees, pas de leur body. `exception_check` lit la `throws` clause d'un callee (signature only).

4. **Transforms Phase A** (`const_fold`, `peephole`, `abs_idiom`, `array_idioms`, `strength_reduce`) sont function-local.

5. **`escape::promote_stack_allocations`** est function-local.

6. **`dce`** est function-local.

7. **`slot_class`** est function-local.

8. **`uninit_alloc`, `monotonic_break`** sont function-local.

### 1.3 Passes à effets globaux empêchant l'incrémentalité

Les *vrais* obstacles :

1. **`preregister_ids` + `IdTable`** (`hir_builder/passes/preregister_ids.rs` + `hir_builder/tables/mod.rs`).
   - Alloue `FunctionId(N)` séquentiellement depuis `program.functions.len()`.
   - Si on retire une fonction du fichier source, **tous les `FunctionId` suivants se décalent**.
   - `IdTable` est ensuite `freeze()`-ée — frozen au sens "personne ne peut ajouter une fonction sans réveiller le panic dans `assert_unfrozen`".
   - **Conséquence** : pas de stabilité cross-edit. Une query `compute_hir_function(fid)` ne peut pas réutiliser le résultat précédent si `fid` ne désigne plus la même fonction.

2. **`HirProgram` est un Vec<HirFunction>** indexé par `FunctionId.0`, densité assertée par `HirProgram::assert_well_formed` (`crates/0-base/axle_hir/src/program/invariants.rs`) : `functions[i].id.0 == i`, idem pour `lambdas` et `types`.
   - Même problème de décalage qu'au point 1.
   - Solution standard (rustc, salsa) : **interning content-addressed** via une `DefPath` stable (e.g. `(crate_id, "module::submodule::fn_name")`) + table `DefPath ↔ FunctionId` reconstruite à chaque session.

3. **`mcg.functions: Vec<FunctionValue<'ctx>>` indexé par `FunctionId.0`** (`hir_codegen/ctx/program_codegen.rs`).
   - Même invariant côté LLVM : pousser `FunctionValue` dans l'ordre des `FunctionId`. `freeze()` après pass 2.
   - **Conséquence** : si `FunctionId` change, l'index LLVM change. Une fonction cachée doit être retrouvée par nom symbolique, pas par index.

4. **Allocation globale des `HirNodeId`** (`LowerCtx.node_ids: NodeIdAllocator`, `ctx/lower_ctx.rs`).
   - Compteur monotone partagé entre toutes les fonctions du `Program`.
   - Pour la persistance cross-edit, deux options : (a) ré-allouer à zero à chaque function-level query (alors `HirNodeId` est *local* à une fn), (b) garder un compteur global avec une carte `(FunctionId, local_hir_node_id) → global_hir_node_id`.
   - Option (a) est plus simple et casse moins de choses. Mais : `program.next_node_id` est aussi consommé par `inline_trivial` pour cloner des bodies — l'inliner doit alors basculer sur des IDs **fonction-locaux** ou un compteur séparé par fn de destination.

5. **`StringId` interning au niveau `HirProgram`** (`HirProgram::intern_string`, `program/mod.rs`).
   - `program.strings` est partagé entre toutes les fonctions ; déduplication globale via `string_index`.
   - **Pour l'incrémental** : transformer en interning fonctionnel-pur via content-addressed hash (e.g. `StringId = Hash128(bytes)`), ou maintenir une table de re-mapping cross-session.

6. **`stdlib_handle_classes: HashSet<TypeId>`** (`program/mod.rs`) — peuplé par `stdlib_class` au lowering. Cross-fonction.
   - À cacher au niveau de la table de types, par `StableTypeId`.

7. **Analyses globales** — `may_throw` est un fixpoint sur le call-graph (`hir_analyses/may_throw.rs`) : worklist sur le call-graph inverse, O(N+E). Pour l'incrémental :
   - Conserver la version précédente du résultat.
   - Identifier les fonctions dont le **set de seeds** (`throws T` clause OU direct `throw` OU appels non résolus) a changé.
   - Conserver les fonctions qui ont changé d'appelés.
   - Recalculer la propagation **seulement à partir des seeds modifiés** via le même worklist (qui converge vite si peu de seeds bougent).

8. **`stdlib_meta.bin`** — embedded dans le binaire compilateur. Version stamp du compilateur ⇒ stamp du cache.

### 1.4 Global states à éliminer ou isoler

Recensement exhaustif :

| Global state | Localisation | Stratégie incrémentale |
|---|---|---|
| `IdTable` (name→id) | `hir_builder/tables/mod.rs` | reconstruite à chaque session, dérivée d'une `DefPath` table cachée |
| `LowerCtx.naming.signatures` | `hir_builder/ctx/lower_ctx.rs` | extraite en `compute_function_signature` query mémoïsée |
| `LowerCtx.node_ids` (`NodeIdAllocator`) | idem | ré-allouée par fn ; cf. §1.3.4 |
| `LowerCtx.errors` | idem | extraite : chaque query a son propre `Vec<SemanticError>` ; agrégation à la sortie |
| `LowerCtx.stdlib_meta` | idem | partagé immutable, identifié par hash du blob `stdlib_meta.bin` |
| La table d'interning derrière `HirProgram::intern_string` (`strings` + son index) | `program/mod.rs` | content-addressed (`StringId = u32` qui *est* l'index de la table session) ou hash stable cross-session |
| L'allocateur de `HirNodeId` porté par le programme | `program/mod.rs` | cf. plus haut |
| `program.may_throw` (`HashSet<FunctionId>`) | `program/mod.rs` | bool par fn, mémoïsé en fixpoint |
| Les tables de faits sur `HirProgram` — `purity`, `termination`, `tail_call_sites`, `cold_functions`, `subclass_closure`, `field_slots`, `nonneg_values`, `fn_entry_facts` / `fn_exit_summaries`, … (une cinquantaine aujourd'hui) | `crates/0-base/axle_hir/src/program/mod.rs` | mémoïsables par `FunctionId` (ou par `TypeId` / `HirNodeId` selon la clé) |
| `ProgramCodegen.mcg.functions` | `hir_codegen/ctx/program_codegen.rs` | cf. §1.3.3 — keyed par nom symbolique pour cross-session |
| `ProgramCodegen.mcg.string_globals / cstring_cache / arena_globals` | idem | lazy globals ; reconstructibles à partir des fonctions emit |
| `ProgramCodegen.mcg.thunk_counter` | idem | deterministic si l'ordre d'émission des thunks est stable — il l'est si on trie par `FunctionId.0` |
| `OnceLock CELL` dans `stdlib_metadata()` | `axle_cli/src/pipeline/mod.rs` | **contredit par B-11**, qui demande de l'éliminer pour que `StdlibMetadata` soit un input du `Db` avec son hash comme fingerprint. B-11 est la bonne réponse ; cette ligne est l'ancienne. |

### 1.5 Drift entre le code actuel et un design query-based propre

| Aspect | Aujourd'hui | Query-based propre |
|---|---|---|
| Entrée du pipeline | `&str` + `path: &str` séparés | `SourceId` (référence indirecte vers un blob de bytes dans la DB) |
| `SourceMap` | créée et jetée à chaque appel du pipeline | possédée par la DB ; persistante entre sessions |
| Sema entrée | `analyze_with_opts(&program, opts) -> Result<HirProgram, Vec<SemanticError>>` | décomposable en queries : `parse(SourceId) -> Ast`, `module_signatures(ModId) -> SigTable`, `hir_function(DefPath) -> Result<HirFunction, Vec<SemErr>>`, etc. |
| Analyses | passes successives en gros monolithe `build_with_ctx` | chaque pass devient `analyze_X(DefPath) -> XInfo` |
| Codegen entrée | `compile_hir_to_binary(&hir)` | décomposable en queries : `llvm_function_bitcode(DefPath) -> Vec<u8>` + assemblage final non caché (lld) |
| Stockage | aucune persistance | `axle_db` possède la DB sur disque, lazily-loaded |
| Erreurs | `Vec<SemanticError>` agrégé en une fois, trié à la fin | erreurs cachées **par query** ; agrégation/tri à la sortie du pipeline |
| Stratégie d'invalidation | full rebuild | red/green marking + fingerprint check (à la rustc) |

L'écart est important mais **structurel et linéaire** (pas de refactor algorithmique exotique). C'est essentiellement : (a) introduire un layer de queries au-dessus des passes existantes, (b) déplacer les compteurs globaux vers des compteurs locaux, (c) introduire `StableId` / `DefPath` au-dessus des `*Id` numériques.

### 1.6 Bonnes nouvelles déjà au crédit

- Les analyses sont déjà séparées en passes nommées dans `hir_analyses/`, chacune avec une fn `compute` / `run` claire, et **déclarées en table** (`hir_analyses/schedule.rs` : label, `requires`, point d'entrée, bit `analyses_run` basculé), la table étant exécutée par le scheduler L0 `axle_sema_kernel::pass::Pipeline`. L'ordre est déjà une donnée validée, pas de la prose.
- Le contrat **sema décide, codegen transcrit** garantit que codegen ne re-dérive jamais une analyse — on peut donc cacher `HirFunction` + ses metadata d'analyse, et le LLVM IR sera reproductible.
- Le dispatch HIR est exhaustif (pas de `_ =>`), donc un changement de variant casse à la compilation → on ne risque pas de silently mismatching codegen vs sema cache.
- Errors sortés déterministement (`(span.start, code)`).
- `mcg.frozen` + `IdTable::frozen` codifient déjà l'idée de "phase write-once" — c'est la moitié du chemin vers du red/green marking.
- `hir_analyses/may_throw.rs` est déjà un worklist sur le call-graph inverse, donc *par construction* prêt pour l'incrémentalité fixpoint (il suffit de partir d'un état non-vide).

---

## §2. Architecture cible

### 2.1 Vue d'ensemble

Un nouveau crate **`axle_db`** (L1, pas de dépendance métier) héberge :
- le **query system** (trait `Query`, registre, exécuteur, dépendance-graph),
- le **store de fingerprints** (hash stable des inputs),
- le **cache** (memory + disk),
- la **persistance** (postcard).

Tous les autres crates exposent des **queries** consommées via le `Db`. La logique métier reste dans les crates métiers ; `axle_db` n'a aucune connaissance de `HirFunction`, `Ast`, `LLVM`.

Layering :

```
                                      ┌──────────────┐
axle_cli (L4) ──────────────────────► │              │
axle_lsp (L4) ──────────────────────► │   axle_db    │ (L1 — pure infra query/cache)
                                      │              │
axle_parser  (L2) ────► provides ───► │  trait Query │
axle_sema    (L2) ────► provides ───► │              │
axle_codegen (L3) ────► provides ───► │              │
                                      └──────────────┘
                                             ▲
                                             │  (only axle_common, axle_diagnostics, serde, postcard,
                                             │   parking_lot, ahash — no metier deps)
                                             ▼
                                      ┌──────────────┐
                                      │ axle_common  │
                                      │ axle_diag    │
                                      └──────────────┘
```

Conformité **R-06** : `axle_codegen` continue à ne dépendre que de `axle_common`, `axle_diagnostics`, `axle_hir`, son kernel L0 `axle_codegen_kernel` et `axle_db` (qui est L1).
Conformité **R-01…R-09** : `axle_db` est L1, donc importable de partout.

### 2.2 Dependency graph fin entre unités

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                          Couche INPUTS (sources)                            │
│                                                                             │
│   ┌────────────────┐         ┌─────────────────────┐                       │
│   │ SourceFile(id) │ ◄────── │ CompilerVersionStamp│ ◄── version + git SHA │
│   │   bytes        │         │   (singleton)       │                       │
│   │   path         │         └─────────────────────┘                       │
│   │   mtime        │                                                       │
│   └──────┬─────────┘         ┌─────────────────────┐                       │
│          │                   │ StdlibBlobHash      │ ◄── hash du blob bin   │
│          │                   │   (singleton)       │                       │
│          │                   └─────────────────────┘                       │
│          │                                                                  │
│          │                   ┌─────────────────────┐                       │
│          │                   │ AnalyzeOptionsHash  │ ◄── inline_trivial,    │
│          │                   │   (per-session)     │     simd_caps,         │
│          │                   └─────────────────────┘     is_stdlib_module   │
└──────────┼──────────────────────────────────────────────────────────────────┘
           │
           ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                          Couche FRONT-END                                   │
│                                                                             │
│   ┌────────────────┐                                                        │
│   │ Tokens(SrcId)  │  Query: tokenize(SourceId)                            │
│   └──────┬─────────┘                                                        │
│          │                                                                  │
│          ▼                                                                  │
│   ┌────────────────┐                                                        │
│   │ ModuleAst(MId) │  Query: parse_module(SourceId) — un AST par fichier   │
│   └──────┬─────────┘                                                        │
│          │                                                                  │
│          ▼                                                                  │
│   ┌──────────────────────┐                                                  │
│   │ ModuleDeclIndex(MId) │  Query: index_module_decls(ModuleId)            │
│   │  noms→DefPath        │  — TypeName/FnName → DefPath stable             │
│   └──────┬───────────────┘                                                  │
└──────────┼──────────────────────────────────────────────────────────────────┘
           │
           ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                          Couche MIDDLE-END (sema)                           │
│                                                                             │
│   ┌────────────────────────┐                                                │
│   │ WorkspaceDefMap        │  Query: workspace_def_map()                    │
│   │  (DefPath → ItemId)    │  — agrégat des ModuleDeclIndex                │
│   └─────────┬──────────────┘                                                │
│             │                                                               │
│   ┌─────────▼──────────────┐                                                │
│   │ ItemSignature(DefPath) │  Query: function_signature / type_signature   │
│   └─────────┬──────────────┘                                                │
│             │                                                               │
│   ┌─────────▼──────────────────┐                                            │
│   │ HirItem(DefPath)           │  Query: lower_function / lower_type        │
│   │  — function body lowered   │                                            │
│   │  — type def lowered        │                                            │
│   └─────────┬──────────────────┘                                            │
│             │                                                               │
│             ├──► check_function_ownership(DefPath) ──┐                      │
│             ├──► check_function_flow(DefPath) ───────┤                      │
│             ├──► check_function_exceptions(DefPath) ─┤  6 checks            │
│             ├──► check_function_return_type ────────┤  function-local      │
│             ├──► check_function_range ──────────────┤                      │
│             ├──► check_function_double_await ───────┘                      │
│             │                                                               │
│             ├──► transform_function_pre(DefPath)  ── const_fold, escape,…   │
│             │                                                               │
│             ├──► analyze_function_local(DefPath) ── purity, termination,    │
│             │                                       tail_call, arena_usage, │
│             │                                       ctor_init, loop_shape,  │
│             │                                       param_abi_attrs,        │
│             │                                       inline_decision,        │
│             │                                       main_signature          │
│             │                                                               │
│             ├──► transform_function_post(DefPath) ── inline_trivial(*),    │
│             │                                        dce, strength_reduce,  │
│             │                                        slot_class,…          │
│             │                                                               │
│             ▼                                                               │
│   ┌────────────────────────┐                                                │
│   │ MayThrowSet(workspace) │  Query: may_throw_set() — fixpoint global      │
│   │  Set<DefPath>          │                                                │
│   └────────────┬───────────┘                                                │
│                │                                                            │
│   ┌────────────▼──────────────┐                                             │
│   │ FinalHirFunction(DefPath) │  Query: final_hir_function(path)            │
│   │  body + all stamps        │  — combine HirItem + analyses + transforms  │
│   └────────────┬──────────────┘                                             │
│                │                                                            │
│   ┌────────────▼──────────────┐                                             │
│   │ FinalHirProgram(ws)       │  Query: final_hir_program(workspace)        │
│   │  agrégat de FinalHirFn    │  — assembly view, peu de calcul propre      │
│   └────────────┬──────────────┘                                             │
└────────────────┼─────────────────────────────────────────────────────────────┘
                 │
                 ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                          Couche BACK-END (codegen)                          │
│                                                                             │
│   ┌──────────────────────────┐                                              │
│   │ LlvmTypeLayout(DefPath)  │  Query: type_layout — pour HirTypeDef        │
│   └─────────────┬────────────┘                                              │
│                 │                                                           │
│   ┌─────────────▼───────────────┐                                           │
│   │ LlvmFnSignature(DefPath)    │  Query: declare_function_signature        │
│   └─────────────┬───────────────┘                                           │
│                 │                                                           │
│   ┌─────────────▼───────────────┐                                           │
│   │ LlvmFnBitcode(DefPath)      │  Query: emit_function_bitcode             │
│   │  — bytes LLVM bitcode       │   (sortie persistée sur disque)           │
│   │    de la fonction emit-ée   │                                           │
│   └─────────────┬───────────────┘                                           │
│                 │                                                           │
│   ┌─────────────▼───────────────┐                                           │
│   │ ModuleAssembly(ws,opt)      │  Query: assemble_module                   │
│   │  — link LLVM bitcodes + opt │   (re-run LLVM opt seulement si flag      │
│   │    + emit object            │    `--full-opt` ou opt_level changée)     │
│   └─────────────┬───────────────┘                                           │
│                 │                                                           │
│   ┌─────────────▼───────────────┐                                           │
│   │ FinalBinary(ws,opt,target)  │  Query: link_binary — appel lld           │
│   │  — fichier .exe/.o sur disk │   (toujours run si object change)         │
│   └─────────────────────────────┘                                           │
└─────────────────────────────────────────────────────────────────────────────┘
```

Arêtes typées :

- `parent → child` signifie « calculer `parent` requiert d'abord `child` ».
- Chaque nœud `Q` enregistre, au moment de son exécution, la liste exacte des autres queries qu'il a appelées. C'est le **dependency edge tracking**.

### 2.3 Query system — schéma

```
┌────────────────────────────────────────────────────────────────────────┐
│                          axle_db::QuerySystem                          │
│                                                                        │
│  trait Query {                                                         │
│      type Key:    Hash + Eq + Clone + Serialize + Deserialize;         │
│      type Output: Clone + Serialize + Deserialize;                     │
│      const NAME: &'static str;                                         │
│      fn fingerprint(key: &Self::Key, db: &Db) -> Fingerprint;          │
│      fn compute(key: Self::Key, db: &Db) -> Self::Output;              │
│  }                                                                     │
│                                                                        │
│  struct Db {                                                           │
│      runtime:     QueryRuntime,        // exec stack, dep tracking     │
│      cache:       QueryCache,          // memory + disk                │
│      inputs:      InputStore,          // sources + version stamps     │
│      version:     CompilerVersion,     // stamp courant                │
│  }                                                                     │
│                                                                        │
│  ┌─── Lookup path : db.query::<Q>(key) ─────────────────────────────┐  │
│  │                                                                  │  │
│  │   1. push (Q, key) sur la dep-stack courante                    │  │
│  │   2. cache.get(Q, key) ?                                        │  │
│  │      ├─ HIT (mémoire ou disque, fingerprint inchangé)           │  │
│  │      │    └─ return Output cloné                                │  │
│  │      ├─ MAYBE (entrée trouvée, dépendances à revalider)         │  │
│  │      │    └─ pour chaque dep enregistrée, re-query()            │  │
│  │      │       si toutes les fingerprints des deps redonnent      │  │
│  │      │       la même valeur → output reste valide (green)      │  │
│  │      │       sinon → MISS                                       │  │
│  │      └─ MISS                                                    │  │
│  │           └─ Q::compute(key, db)                                │  │
│  │              (chaque sous-query::query::<R>(rk) capture une dep)│  │
│  │           └─ stocker (Q, key) → (output, fingerprint, deps)     │  │
│  │   3. pop dep-stack                                              │  │
│  │   4. return output                                              │  │
│  │                                                                  │  │
│  └──────────────────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────────────┘
```

### 2.4 Flux : édition → invalidation → re-query

```
   ┌──── Édition utilisateur (édition de foo.axle) ────┐
   │                                                    │
   ▼                                                    │
1. fs watcher détecte un changement (notify crate)      │
2. CLI invoque db.set_input::<SourceFile>(id, new_bytes)│
   └─► axle_db invalide l'input "SourceFile(id)"        │
       ► son fingerprint change                         │
       ► toutes les queries qui dépendaient (directly   │
         or transitivement) de cet input passent en     │
         "MAYBE" dans le cache                          │
3. Query consumer (rebuild) demande final_binary()       │
   └─► Db remonte la chaîne :                            │
       final_binary                                      │
        └─ assemble_module                               │
            └─ pour chaque DefPath :                     │
                  emit_function_bitcode(p)               │
                   └─ final_hir_function(p)              │
                       └─ ...                            │
                           └─ parse_module(SourceId)     │
                               └─ tokenize(SourceId)     │
                                   └─ SourceFile(id) ◄── │ ← invalide
                                                         │
   ► Chaque query MAYBE recalcule son fingerprint sur    │
     ses propres entrées (qui sont des résultats de       │
     queries dépendantes). Si une dep a changé en sortie │
     (et pas seulement en "input fingerprint"), la       │
     query elle-même est invalidée.                     │
   ► Sinon → green : la valeur cachée est retournée tel  │
     quel, même si une transitive dépendance a été       │
     touchée. C'est le red/green marking à la rustc.    │
4. Seules les queries vraiment touchées sont recalculées.│
   Le binaire final est relinké.                         │
```

Cas concret : édit de `fn helper()` dont seul le body change (la signature reste identique).
- `parse_module(src)` → MISS → recalcule l'AST entier (file-level).
- `module_decl_index(src)` → HIT vert : même set de noms et de signatures déclarés (le hash stable du sous-arbre AST de chaque déclaration est inchangé sauf pour `helper`).
- `function_signature(helper)` → HIT vert.
- `function_signature(autres_fns)` → HIT vert.
- `hir_item(helper)` → MISS → re-lowering.
- `hir_item(autres_fns)` → HIT vert.
- `check_function_*(helper)` → MISS.
- `check_function_*(autres_fns)` → HIT vert (sauf ceux qui inlinaient helper, cf. transitive).
- `analyze_function_local(helper)` → MISS.
- `may_throw_set(workspace)` → MAYBE : on examine si la valeur seed pour `helper` a changé (throws clause / direct throw / appels non-résolus). Si oui, on relance le worklist ; si non, HIT.
- `emit_function_bitcode(helper)` → MISS.
- `emit_function_bitcode(autres_fns)` → HIT vert (sauf ceux ayant `inline_trivial(helper)` dans leurs `transform_function_post` deps).
- `assemble_module` → MISS (au moins une fn a changé) → re-run LLVM opt sur le module ré-assemblé.
- `link_binary` → MISS → relink.

### 2.5 Watch mode

```
┌─────────────────────────────────────────────────────────────────────┐
│ axle build --watch src/                                             │
│                                                                     │
│  ┌────────────────────────────────────────────────────────────────┐│
│  │  main_loop {                                                   ││
│  │      let db = Db::open("target/.axle-db/")?;                   ││
│  │      let mut watcher = notify::recommended_watcher(events)?;   ││
│  │      watcher.watch(src_dir, Recursive)?;                       ││
│  │                                                                ││
│  │      let mut debounce = Debouncer::new(200ms);                 ││
│  │                                                                ││
│  │      loop {                                                    ││
│  │          let evt = recv_blocking_or_timeout(events, 200ms);    ││
│  │          if let Some(evt) = evt { debounce.push(evt); }        ││
│  │          if debounce.elapsed() {                               ││
│  │              for changed_path in debounce.drain() {            ││
│  │                  let bytes = fs::read(&changed_path)?;         ││
│  │                  let sid = db.source_id_of(&changed_path)?;    ││
│  │                  db.set_input::<SourceFileQ>(sid, bytes);      ││
│  │              }                                                 ││
│  │              // Demande la cible finale ; le query system fait ││
│  │              // tout le boulot d'invalidation transitive.      ││
│  │              match db.query::<FinalBinaryQ>(target) {          ││
│  │                  Ok(_) => println!("[axle] ✓ {:.2?}", ...),    ││
│  │                  Err(es) => print_errors(&es),                 ││
│  │              }                                                 ││
│  │          }                                                     ││
│  │      }                                                         ││
│  │  }                                                             ││
│  └────────────────────────────────────────────────────────────────┘│
└─────────────────────────────────────────────────────────────────────┘
```

Debounce 200 ms est documenté dans `axle_common::limits::WATCH_DEBOUNCE_MS` (constante introduite dans ce design, voir §8).

### 2.6 Arborescence proposée

Nouveau crate `axle_db` :

```
crates/0-base/axle_db/
├── Cargo.toml                # deps : axle_common, axle_diagnostics, serde,
│                             #        postcard, ahash, parking_lot
├── README.md                 # guide d'ajout de queries (intégral)
└── src/
    ├── lib.rs                # //! Layer: L1 — re-exports
    ├── db.rs                 # struct Db, méthodes publiques (set_input, query)
    ├── query.rs              # trait Query, type Fingerprint
    ├── runtime.rs            # QueryRuntime : exec stack, dep tracking, RAII guards
    ├── cache/
    │   ├── mod.rs
    │   ├── memory.rs         # MemoryCache : DashMap<TypeId, DashMap<KeyHash, CacheEntry>>
    │   ├── disk.rs           # DiskCache : sharded files under target/.axle-db/<query>/<keyhash>
    │   └── entry.rs          # CacheEntry { output_bytes, fingerprint, deps, generation }
    ├── inputs.rs             # InputStore : sources, version stamps, "set_input"
    ├── fingerprint.rs        # type Fingerprint = u128 (ahash-based)
    │                         # helper : SpanIgnoringHasher pour AST/HIR
    ├── version.rs            # CompilerVersion stamp : env!("CARGO_PKG_VERSION") + git SHA
    │                         # + hash de STDLIB_METADATA blob
    ├── error.rs              # type DbError
    └── tests.rs              # tests unitaires : query trivial, dep cycle, dirty invalidation
```

Les autres crates exposent des **groupes de queries** dans un sous-module dédié :

```
crates/1-frontend/axle_parser/src/queries.rs       # TokenizeQ, ParseModuleQ
crates/2-sema/axle_sema/src/queries/
    mod.rs
    decl_index.rs                       # ModuleDeclIndexQ, WorkspaceDefMapQ
    signatures.rs                       # FunctionSignatureQ, TypeSignatureQ
    hir.rs                              # HirItemQ
    checks.rs                           # CheckOwnershipQ, CheckFlowQ, …
    transforms.rs                       # TransformPreQ, TransformPostQ
    analysis_local.rs                   # AnalyzePurityQ, AnalyzeTailCallQ, …
    analysis_global.rs                  # MayThrowSetQ
    final_hir.rs                        # FinalHirFunctionQ, FinalHirProgramQ
crates/3-codegen/axle_codegen/src/queries/
    mod.rs
    types.rs                            # LlvmTypeLayoutQ
    fns.rs                              # LlvmFnSignatureQ, LlvmFnBitcodeQ
    assemble.rs                         # ModuleAssemblyQ
    link.rs                             # FinalBinaryQ
```

Aucun fichier god-file. Une query majeure = un fichier (sous-module si elle est complexe).

### 2.7 Salsa vs maison — choix tranchant et justification

**Recommandation : maison, scope minimal, ~600 lignes.** Justification détaillée en §7.1. Résumé :

- `salsa` 0.x est en maintenance, `salsa-2022` n'est pas stable. La macro `#[salsa::tracked]` impose des contraintes sur la shape des structs (notamment `'db` lifetime omniprésent) qui frottent contre la philosophie *plain data* de `axle_hir`. Adopter salsa = imposer un lifetime `'db` à tout HIR.
- CONV-021 interdit `unwrap` en production. Salsa enchaîne `cycle::recover` à la macro et `expect` à l'intérieur — pas compatible.
- Le scope incrémental d'Axle est borné : ~15 queries majeures totales. La complexité d'une implémentation maison reste **sous-linéaire** par rapport au coût de réviser la conformité de chaque query salsa au layer R-01…R-09.
- L'absence de salsa permet aussi un sérialiseur format-stable trivial sans le tooling salsa-jars (qui n'est pas pensé pour la persistance disque cross-version).

---

## §3. Plan algorithmique

### 3.1 Arbre d'appel — édition d'un fichier user

```
db.query::<FinalBinaryQ>(target_spec)
  └── db.query::<ModuleAssemblyQ>(workspace_id, opt_level, target_spec)
        ├── db.query::<LlvmTypeLayoutQ>(def_path)            for each TypeDef in workspace
        │     └── db.query::<TypeSignatureQ>(def_path)
        │            └── db.query::<HirItemQ>(def_path)
        │                   └── db.query::<ModuleAstQ>(src_id)
        │                          └── db.query::<TokenizeQ>(src_id)
        │                                 └── db.input::<SourceFileQ>(src_id)
        │
        ├── db.query::<LlvmFnSignatureQ>(def_path)           for each FunctionDef
        │     └── db.query::<FunctionSignatureQ>(def_path)
        │            └── db.query::<HirItemQ>(def_path)       (signature side)
        │
        └── db.query::<LlvmFnBitcodeQ>(def_path)              for each FunctionDef
              └── db.query::<FinalHirFunctionQ>(def_path)
                    ├── db.query::<HirItemQ>(def_path)
                    ├── db.query::<TransformPreQ>(def_path)
                    │     └── db.query::<HirItemQ>(def_path)
                    ├── db.query::<CheckOwnershipQ>(def_path)
                    │     └── db.query::<TransformPreQ>(def_path)
                    ├── db.query::<CheckFlowQ>(def_path)
                    │     └── db.query::<TransformPreQ>(def_path)
                    ├── db.query::<CheckExceptionQ>(def_path)
                    │     ├── db.query::<TransformPreQ>(def_path)
                    │     └── db.query::<FunctionSignatureQ>(callee)  for each callee
                    ├── db.query::<CheckReturnTypeQ>(def_path)
                    ├── db.query::<CheckRangeQ>(def_path)
                    ├── db.query::<CheckDoubleAwaitQ>(def_path)
                    ├── db.query::<CheckUnsupportedQ>(def_path)
                    ├── db.query::<TransformPostQ>(def_path)
                    │     ├── db.query::<TransformPreQ>(def_path)
                    │     ├── inline_trivial: db.query::<HirItemQ>(callee)
                    │     │                   db.query::<AnalyzeInlineDecisionQ>(callee)
                    │     │   ← seules deps qui violent function-locality
                    │     └── (dce, strength_reduce, slot_class purement locales)
                    ├── db.query::<AnalyzePurityQ>(def_path)
                    │     └── db.query::<TransformPostQ>(def_path)
                    ├── db.query::<AnalyzeTerminationQ>(def_path)
                    ├── db.query::<AnalyzeTailCallQ>(def_path)
                    ├── db.query::<AnalyzeArenaUsageQ>(def_path)
                    ├── db.query::<AnalyzeLoopShapeQ>(def_path)
                    ├── db.query::<AnalyzeParamAbiAttrsQ>(def_path)
                    ├── db.query::<AnalyzeInlineDecisionQ>(def_path)
                    ├── db.query::<AnalyzeMainSignatureQ>(def_path)
                    ├── (ctor_init: pour les classes, query séparée par TypeDef)
                    └── db.query::<MayThrowSetQ>(workspace_id)
                          ├── db.query::<MayThrowSeedQ>(def_path)   for each fn
                          │     └── db.query::<HirItemQ>(def_path)
                          └── db.query::<CallGraphQ>(workspace_id)
                                └── db.query::<HirItemQ>(def_path)  for each fn
```

### 3.2 Queries clés — fiche par query

Pour chaque query majeure : `R` = clé, `Pre` = preconditions / deps, `Post` = ce qui est calculé, **Fingerprint inputs** = ce qui détermine si le cache est valide, **Cache key** = clé de hash de stockage, **Dépendances enregistrées** = les queries auxquelles cette query peut faire appel via le runtime (et qui se traduit en arêtes du dep-graph).

#### 3.2.1 `TokenizeQ`

- **R** : `SourceId` (newtype `u32`, mais content-addressed via `InputStore`).
- **Pre** : `InputStore::source(src_id)` doit retourner Some(bytes).
- **Post** : `Result<Vec<SpannedToken>, Vec<LexError>>`.
- **Fingerprint inputs** : `hash(bytes)` (déjà fourni par `InputStore`).
- **Cache key** : `("tokenize", src_id)`.
- **Dépendances enregistrées** : `SourceFile(src_id)`.

#### 3.2.2 `ParseModuleQ`

- **R** : `SourceId`.
- **Pre** : `TokenizeQ(src_id)` réussit.
- **Post** : `Result<axle_ast::Program, Vec<ParseError>>`.
- **Fingerprint inputs** : `hash(tokens)` (les tokens contiennent les Spans, qu'on ignore via un hasher dédié — cf. §3.5).
- **Cache key** : `("parse_module", src_id)`.
- **Dépendances enregistrées** : `TokenizeQ(src_id)`.

#### 3.2.3 `ModuleDeclIndexQ`

- **R** : `SourceId` (équivalent à `ModuleId` dans le single-file world).
- **Pre** : `ParseModuleQ(src_id)` réussit.
- **Post** : `ModuleDeclIndex { types: Vec<(DefPath, TypeDeclShape)>, functions: Vec<(DefPath, FunctionDeclShape)>, globals: Vec<(DefPath, GlobalShape)> }` où `*Shape` est un hash léger (nom + visibilité + arité) suffisant pour les lookups cross-fonction.
- **Fingerprint inputs** : hash de chaque `Declaration` du `Program`, **excluant les bodies** des fonctions (on ne veut pas invalider le decl-index quand seul un body change).
- **Cache key** : `("module_decl_index", src_id)`.
- **Dépendances enregistrées** : `ParseModuleQ(src_id)`.

Cette query est cruciale : elle isole "ce qui est *exposé*" par le module ("la surface") de "ce qui est *implémenté*" (les bodies). Un changement de body laisse le decl-index identique → toutes les queries cross-fonction qui ne dépendent que de la signature sont préservées.

#### 3.2.4 `WorkspaceDefMapQ`

- **R** : `WorkspaceId` (single-file ⇒ trivial ; multi-file ⇒ liste des `SourceId`).
- **Pre** : `ModuleDeclIndexQ` pour chaque `SourceId` du workspace.
- **Post** : `WorkspaceDefMap { def_path_to_item: HashMap<DefPath, ItemId>, errors: Vec<E0003_duplicate> }`.
- **Fingerprint inputs** : hash agrégé des decl-indexes (l'ordre des sources est canonisé).
- **Cache key** : `("workspace_def_map", ws_id)`.
- **Dépendances** : toutes les `ModuleDeclIndexQ`.

#### 3.2.5 `FunctionSignatureQ`

- **R** : `DefPath` (string-like stable, e.g. `"main"`, `"helper"`, `"Foo::bar"`).
- **Pre** : `WorkspaceDefMapQ` (pour résoudre les types nommés dans la signature) + `ParseModuleQ` du module contenant.
- **Post** : `Result<FunctionSignature, Vec<SemErr>>` où `FunctionSignature = { params: Vec<(String, HirType)>, return_type: HirType, throws: Vec<HirType>, ownership_kind, ... }`.
- **Fingerprint inputs** : hash du sous-arbre AST de la déclaration de fn (sans le body).
- **Cache key** : `("function_signature", def_path)`.
- **Dépendances enregistrées** : `WorkspaceDefMapQ`, `ParseModuleQ` (mais granularité fine, cf. note).

> **Note importante.** Pour que `FunctionSignatureQ(helper)` ne soit pas invalidée à chaque édit dans le module, il faut que la dep enregistrée soit **plus fine** que `ParseModuleQ(src_id)`. Une solution : exposer une query intermédiaire `function_ast_node(def_path) -> &FunctionDecl` mémoïsée par `(def_path, body_hash + sig_hash)` ; la signature dépend alors de `sig_hash` seulement.

#### 3.2.6 `HirItemQ` (cœur du système)

- **R** : `DefPath`.
- **Pre** : `WorkspaceDefMapQ` + `FunctionSignatureQ` pour les callees (résolution de types nommés) + `ParseModuleQ` du module.
- **Post** : `Result<HirItem, Vec<SemErr>>` où `HirItem` = soit une `HirFunction` (avec body lowered) soit un `HirTypeDef`.
- **Fingerprint inputs** : hash du sous-arbre AST de l'item (body + signature) + hash de `WorkspaceDefMapQ` output (clés visibles) + hash de `AnalyzeOptionsHash` (notamment `is_stdlib_module`).
- **Cache key** : `("hir_item", def_path)`.
- **Dépendances enregistrées** : `WorkspaceDefMapQ`, `FunctionSignatureQ(callee)` pour chaque callee, `ParseModuleQ`.

#### 3.2.7 Checks (6 queries, toutes function-local)

- **R** : `DefPath`.
- **Pre** : `HirItemQ(def_path)` + pour `CheckExceptionQ` seulement : `FunctionSignatureQ(callee)` pour chaque callee.
- **Post** : `Vec<SemanticError>` (peut être vide).
- **Fingerprint inputs** : hash de `HirItemQ.output` (le HIR de l'item).
- **Cache key** : `("check_X", def_path)`.

#### 3.2.8 `TransformPreQ`

- **R** : `DefPath`.
- **Pre** : `HirItemQ(def_path)`.
- **Post** : `HirFunction` (transformed) — la fn après `const_fold + peephole + abs_idiom + array_idioms + escape::promote_stack_allocations`.
- **Fingerprint inputs** : hash du HIR initial + hash de `TransformsToggle` extrait de `AnalyzeOptions`.
- **Cache key** : `("transform_pre", def_path)`.

#### 3.2.9 Analyses locales (8 queries)

- **R** : `DefPath`.
- **Pre** : `TransformPostQ(def_path)` (sauf `param_abi_attrs` qui n'a besoin que de la signature ; sauf `inline_decision` qui peut tourner avant `TransformPostQ`).
- **Post** : type spécifique de chaque analyse (`PurityInfo`, `TerminationInfo`, `bool` pour `inline_decision`, etc.).
- **Fingerprint inputs** : hash de `TransformPostQ.output`.
- **Cache key** : `("analyze_X", def_path)`.

> **Ordering pré-/post-check.** Le contrat documenté (`.claude/docs/sema/pipeline/overview.md`) impose que `inline_trivial` tourne après les checks bloquants. Dans le query system, l'ordering n'est plus imposé par une orchestration ; il est imposé par la **dep-chaîne** : `TransformPostQ(p) → depends on → CheckOwnershipQ(p), CheckFlowQ(p), …`. Si l'utilisateur demande directement `LlvmFnBitcodeQ(p)`, le runtime calculera `FinalHirFunctionQ → TransformPostQ → CheckOwnershipQ → TransformPreQ → HirItemQ`, dans ce sens. L'ordering est donc *garanti par la structure du dep-graph*, pas par un orchestrator.

#### 3.2.10 `MayThrowSetQ` (fixpoint global)

- **R** : `WorkspaceId`.
- **Pre** : `MayThrowSeedQ(p)` pour chaque `p` du workspace + `CallGraphQ(ws)`.
- **Post** : `MayThrowSet { fns: HashSet<DefPath> }`.
- **Fingerprint inputs** : hash agrégé des seeds + hash du call-graph.
- **Cache key** : `("may_throw_set", ws_id)`.
- **Dépendances enregistrées** : toutes les `MayThrowSeedQ`, `CallGraphQ`.

Voir §3.4 pour l'algo d'incrémentalité fixpoint.

#### 3.2.11 `FinalHirFunctionQ`

- **R** : `DefPath`.
- **Pre** : `TransformPostQ(p)` + toutes les analyses locales + `MayThrowSetQ(ws)`.
- **Post** : `FinalHirFunction = { body: HirFunction, may_throw: bool, purity: PurityInfo, ... }` — un assemblage immutable consommé par codegen.
- **Fingerprint inputs** : hash des outputs deps.
- **Cache key** : `("final_hir_function", def_path)`.

#### 3.2.12 `LlvmFnBitcodeQ`

- **R** : `DefPath`.
- **Pre** : `FinalHirFunctionQ(p)` + `LlvmFnSignatureQ(callee)` pour chaque callee + `LlvmTypeLayoutQ(td)` pour chaque type touché.
- **Post** : `Result<Vec<u8>, Vec<CodegenError>>` (LLVM bitcode bytes de la fonction émise dans un mini-module isolé).
- **Fingerprint inputs** : hash de `FinalHirFunctionQ.output` + hash des `LlvmFnSignatureQ` deps + hash de `LlvmTypeLayoutQ` deps + hash de `CompilerVersion`.
- **Cache key** : `("llvm_fn_bitcode", def_path, compiler_version)`.

> **Note codegen.** Aujourd'hui `emit_body` mute le `mcg.module` global. Pour incrémentalité function-level, on doit isoler l'émission d'une fonction dans un **module LLVM temporaire** dédié, puis sérialiser en bitcode. Au moment d'assembler, on `link` les bitcodes dans un module unique via `inkwell`/`llvm::Linker`. Détails dans §4.

#### 3.2.13 `ModuleAssemblyQ`

- **R** : `(WorkspaceId, OptLevel, TargetSpec)`.
- **Pre** : `LlvmFnBitcodeQ(p)` pour chaque fn + LLVM-opt sur le module ré-assemblé.
- **Post** : `Result<Vec<u8>, Vec<CodegenError>>` (object file bytes).
- **Fingerprint inputs** : hash agrégé des bitcodes + opt_level + target.
- **Cache key** : `("module_assembly", ws_id, opt_level, target)`.

#### 3.2.14 `FinalBinaryQ`

- **R** : `(WorkspaceId, OptLevel, TargetSpec, OutputPath)`.
- **Pre** : `ModuleAssemblyQ`.
- **Post** : `Result<(), Vec<CodegenError>>` (side-effect : binaire écrit sur disque).
- **Fingerprint inputs** : hash de l'object + hash des libs runtime/stdlib.
- **Cache key** : `("final_binary", ws_id, opt_level, target, output_path)`.

### 3.3 Algorithme d'invalidation — red/green marking + hash-based

Hybride rustc-style. Détail :

1. **Inputs ont une fingerprint** stockée dans `InputStore`. Quand `db.set_input::<SourceFileQ>(src_id, bytes)` est appelé, l'`InputStore` calcule `Fingerprint = ahash128(bytes)` et le stocke. La **génération globale** du Db est incrémentée.

2. **Chaque entrée du cache** stocke :
   - `output_bytes` (sérialisé)
   - `result_fingerprint = ahash128(output_bytes)` — utilisé par les **dépendants** pour décider si leur propre cache reste valide
   - `deps: Vec<DepEdge>` où `DepEdge = (query_name, key_hash, result_fingerprint_at_call_time)`
   - `generation: u64` — la génération à laquelle cette entrée a été dernièrement validée (verte)

3. **Lookup `query::<Q>(key)`** :
   - Si `entry.generation == db.current_generation` → return cached (déjà vérifié dans ce tick).
   - Sinon, vérifier chaque `DepEdge` :
     - Si la dep est un input (`SourceFile`, `CompilerVersion`, `AnalyzeOptions`), comparer son fingerprint actuel à celui stocké dans l'edge. Différent → l'entrée est **rouge**, recalculer.
     - Si la dep est une autre query, faire un lookup récursif : `dep_value_fingerprint = db.query::<DepQ>(dep_key).map(fingerprint)`. Si égal au fingerprint stocké dans l'edge → cette dep est **verte** ; sinon **rouge** → recalculer.
   - Si toutes les deps sont vertes : `entry.generation = db.current_generation` et return cached (early-exit même si une dep transitive a été recalculée — c'est le principe rustc).
   - Sinon : `Q::compute(key, db)` exécute, le nouveau résultat est stocké, **et son `result_fingerprint` est comparé à l'ancien**. Si égal → **la query est verte malgré le recalcul** : les queries dépendantes restent vertes (early-cut).

C'est exactement le **truncated re-execution** de rustc : on peut recalculer beaucoup, mais si l'output est identique, on n'invalide pas les dépendants.

### 3.4 Cycles et fixpoints

#### 3.4.1 Cycles

Le query system **n'autorise pas les cycles** par défaut. Détection : `QueryRuntime` maintient une `exec_stack: Vec<(query_name, key_hash)>` ; à chaque `query::<Q>(key)`, on vérifie l'absence de doublons. Sur cycle → `DbError::Cycle { path: Vec<...> }` (pas de panic).

Le pipeline Axle a-t-il des cycles légitimes ? À ma lecture, non :
- `HirItemQ` dépend de `WorkspaceDefMapQ` (signatures only) et `FunctionSignatureQ(callee)` qui ne dépend pas du body du caller.
- `MayThrowSetQ` est un fixpoint résolu **à l'intérieur d'une query** (worklist algorithm) — pas un cycle au niveau du dep-graph.

#### 3.4.2 Fixpoints (analyses globales)

Le cas `may_throw` :

```
MayThrowSetQ(ws) :
    1. seeds = ∪ { MayThrowSeedQ(p) for p in ws.functions }
       // MayThrowSeedQ(p) est function-local et mémoïsé !
       // Il retourne true si la fn a une `throws T` clause, un direct `throw`,
       // ou un appel à un target non résolu (native, lambda, import, builtin).
    2. call_graph = CallGraphQ(ws)
       // mémoïsé : un edge u→v pour chaque appel statique de u vers v
    3. result = seeds.clone()  // tainted set
    4. worklist = VecDeque::from_iter(seeds)
    5. while let Some(p) = worklist.pop_front() :
          for caller in call_graph.callers_of(p) :
              if result.insert(caller).is_new :
                  worklist.push_back(caller)
    6. return result
```

Incrémentalité :

- Si **seeds** + **call_graph** sont inchangés (toutes deps vertes), le résultat est cached, return immédiat.
- Si une seed change (ex. `helper` n'a plus de `throw`) : `MayThrowSeedQ(helper)` rouge → `MayThrowSetQ` rouge → recalcul **complet** du fixpoint. Coût O(N+E). Acceptable car O(N) reste sous-linéaire en éditions.

**Optimisation possible (étape 6 du plan d'impl)** : stocker non seulement le résultat agrégé, mais aussi un *incremental delta* — ce qui permet, sur changement d'une seule seed, de relancer le worklist uniquement à partir de cette seed. Mais : la complexité du worklist initial est déjà O(N+E), et l'incrémentalité ne gagne qu'au facteur constant. À considérer si bench le justifie. Pour la première itération, **full recompute du fixpoint** est suffisant.

### 3.5 Fingerprinting — hash stable ignorant les Spans

Trois familles :

1. **`InputFingerprint`** sur bytes bruts : `ahash128(bytes)`. Cheap, ~3 GB/s sur x86-64.

2. **`StructuralFingerprint`** sur AST/HIR : on dérive un trait `StableHash` qui ignore explicitement les champs `Span`, `SourceId`, et certaines metadata. Implémentation via macro `#[derive(StableHash)]` similaire à `Hash`, mais avec `#[stable_hash(skip)]` sur les champs à ignorer.

   ```rust
   // axle_ast/src/expression.rs
   #[derive(Debug, Clone, StableHash)]
   pub struct Expression {
       pub kind: ExpressionKind,
       #[stable_hash(skip)]
       pub span: Span,
       #[stable_hash(skip)]
       pub id: NodeId,
   }
   ```

   `Span` et `NodeId` sont skip car (a) `Span` change avec n'importe quel reformat, (b) `NodeId` est alloué de façon non-déterministe par le parser (compteur monotone).

3. **`OutputFingerprint`** sur les outputs sérialisés : `ahash128(serialized_bytes)`. Trivial.

Helper centralisé dans `axle_db/src/fingerprint.rs` :

```rust
pub fn fingerprint_of<T: StableHash>(v: &T) -> Fingerprint {
    let mut h = StableHasher::new();
    v.stable_hash(&mut h);
    Fingerprint(h.finish_u128())
}
```

### 3.6 Gestion d'erreurs incrémentale

Principe : **chaque query cache ses erreurs comme partie de son output**. Pas de "side-bin" global d'erreurs.

- `HirItemQ` retourne `Result<HirFunction, Vec<SemErr>>` ; cached comme tel.
- Si une fn a une erreur de typage : l'erreur est dans le cache. Tant que la fn n'est pas re-éditée, on retourne l'erreur cached sans recalcul.
- Edition d'une autre fn → cette fn-là est re-évaluée ; la fn cassée reste cassée en cache.
- À l'agrégation finale (`compile_emit_with_opts`), on collecte les erreurs de toutes les queries appelées et on trie par `(span.start, code)` (préservation du tri actuel).

Avantage : l'erreur ne re-pollue pas le rebuild. Le compilateur sort *vite* sur edit qui ne touche pas la fn cassée.

**Edge case** : une erreur peut être *cross-fn* (ex. `E0014 Type not found` si un type cessait d'exister). Ces erreurs sont dans `WorkspaceDefMapQ` (déjà queried) ou dans `HirItemQ` qui dépend de `FunctionSignatureQ(callee)` → si la signature du callee a changé, `HirItemQ(caller)` est invalidée correctement par le red/green marking. Donc rien à faire de spécial : le dep-graph fait l'invalidation.

### 3.7 Cas pathologiques

| Cas | Réponse |
|---|---|
| **Renommer un fichier** | Côté CLI/watch : on observe un événement `Rename(old, new)`. Côté `Db` : `set_input::<SourceFileQ>(new_src_id, bytes); remove_input(old_src_id)`. Le `WorkspaceDefMapQ` est invalidée → re-calculée. Toutes les queries dépendant de l'ancien `SourceFileQ` (qui était un input) deviennent rouges. Le rebuild fonctionne par construction. |
| **Suppression d'un fichier** | `remove_input(src_id)`. Si une fonction du workspace appelait une fonction supprimée → erreur `E0014` lors de la résolution → cached dans `HirItemQ(caller)`. Rebuild produit la même erreur. |
| **Ajout d'un fichier** | `set_input::<SourceFileQ>(new_src_id, bytes)` + `Db::add_source_to_workspace(ws, src_id)`. `WorkspaceDefMapQ` invalidée. Les queries existantes ne dépendant pas de ce fichier restent vertes — celles qui appellent une fn nouvellement déclarée bénéficient automatiquement (résolution `Named { "x" }` → trouve la nouvelle déclaration via `WorkspaceDefMapQ` re-calculée). |
| **Changement de `AnalyzeOptions`** | `AnalyzeOptions` est exposée comme un **input du Db**. Toute query qui le lit enregistre la dep. Changement → invalidation transitive correcte. Important : `is_stdlib_module` et `inline_trivial` doivent y figurer ; `simd_capabilities` aussi (impacte la résolution de `@vectorize`). |
| **Changement du compilateur** | `CompilerVersion` est un input. Sa valeur = `env!("CARGO_PKG_VERSION") + git_sha_at_build_time + hash(STDLIB_METADATA) + hash(RUNTIME_METADATA)`. Tout changement de l'un de ces facteurs invalide **toutes** les queries (chaque query a la dep `CompilerVersion` enregistrée). Cf. §3.8 pour le mécanisme d'élimination du cache au démarrage. |
| **Changement de `target`** (cross-compile) | Le `target` n'affecte que `LlvmFnBitcodeQ`, `ModuleAssemblyQ`, `FinalBinaryQ` (clés `(*, *, target)`). Les queries sema sont indépendantes — sauf `simd_capabilities` qui dépend du target (cf. ci-dessus). Les sema queries sont donc invalidées seulement si `simd_capabilities` change. |
| **Build sans cache (`AXLE_DB_DISABLED=1`)** | Le `Db` est instancié en mode passthrough : chaque `query::<Q>(key)` appelle directement `Q::compute(key, db)`, aucun cache lookup, aucune persistance. Garantit la reproductibilité CI déterministe : un build full-rebuild produit byte-pour-byte le même output. Cf. §6.2 invariants. |
| **Cache corrompu** | Au démarrage, `Db::open(path)` valide la signature du fichier d'en-tête (`CACHE_MAGIC` + version). Mismatch → discard silencieux et démarre vide. Pas de panic — l'utilisateur peut continuer à compiler. Log warning sur stderr. |
| **Disk full pendant écriture** | `Db::flush()` propage l'`io::Error` comme `DbError::Persistence(io::Error)`. Le CLI affiche un warning ("incremental cache not persisted: <msg>") mais le build courant succède (les caches in-memory restent valides pour la session). |
| **Lancement concurrent (deux `axle build` simultanés)** | Fichier de lock `target/.axle-db/.lock` pris à `Db::open`. Si un autre process le tient, on opt-out automatiquement en mode passthrough (full rebuild) avec un warning. Pas de blocage : on n'attend pas. |

### 3.8 Version stamp et purge du cache

```
CompilerVersion = ahash128(concat(
    env!("CARGO_PKG_VERSION"),
    git_sha,             // injecté à build time via build.rs
    STDLIB_METADATA,     // les bytes embeddés
    RUNTIME_METADATA,    // idem
    OPTIONS_SCHEMA_VERSION, // bump manuel si on change la shape de AnalyzeOptions
))
```

À `Db::open(path)`, le header sur disque encode la `CompilerVersion` qui a écrit le cache. Mismatch → discard. C'est cheap : un seul check au démarrage avant tout lookup.

### 3.9 Sérialisation cross-process

Format retenu : **`postcard`** (cf. §7.2 pour comparatif). Caractéristiques :
- compact (varints, pas de schéma duplicate),
- pas de réflexion runtime,
- compatible no_std (utile si on package axle_db dans des contextes contraints),
- format **stable** entre versions de la même crate, **pas stable** entre `serde` major version.

Notre garde-fou : le `CompilerVersion` stamp ; tout changement de la `serde` major bump aussi le `CARGO_PKG_VERSION` de `axle_db` via cargo, qui fait partie du stamp.

Sérialisation par entrée :

```
[cache_entry_v1] {
    output_kind: u8,           // tag de discrimination
    output_bytes: Vec<u8>,     // postcard::to_allocvec(output)
    result_fingerprint: u128,
    deps: Vec<DepEdge>,
    last_validated_generation: u64,
}
```

Le `output_kind` permet à axle_db d'identifier la query par son `NAME` constant. Postcard lui-même est self-delimiting via les varints — un format-malform produit `DeserializeError`, traité comme cache miss, pas un crash.

Sérialisation **lazy** : on ne charge depuis disque que les entrées effectivement queryées. Pas de scan de tout le `target/.axle-db/` au démarrage.

---

## §4. Blockers identifiés

Liste exhaustive des refactors **prérequis** à introduire avant d'enclencher le query system. Chaque blocker = un ticket distinct. **Aucune implémentation ici** ; juste le scope, la complexité, les dépendances.

### B-01 — Stabilité des `FunctionId` / `TypeId` cross-edit

- **Description.** Aujourd'hui `FunctionId(N)` est alloué à `program.functions.len() == N` au moment du push. Sur édit qui supprime / ajoute une fn dans le source, tous les IDs suivants se décalent.
- **Refactor proposé.** Introduire `DefPath` (newtype `String` ou `SmolStr`) comme l'identifiant **stable cross-edit**. `DefPath = "module::sub::item_name"` ou pour les méthodes `"ClassName::method_name"`. Maintenir une `IdResolver { def_path_to_function_id: HashMap<DefPath, FunctionId>, def_path_to_type_id: HashMap<DefPath, TypeId> }` reconstruite à chaque session à partir des queries de decl-index. Le `FunctionId.0` reste un index *intra-session* dans le `Vec<HirFunction>`, mais cessé d'être l'identifiant *de cache* — la cache key est `DefPath`.
- **Scope.** `axle_hir/src/ids.rs` (ajout de `DefPath`), `axle_sema/src/hir_builder/tables/mod.rs` (`IdTable` reconstruite plutôt que statique), `axle_sema/src/hir_builder/passes/preregister_ids.rs` (route via `DefPath`).
- **Complexité.** M (1-5 jours).
- **Dépendances.** Aucune. Préalable indépendant.

### B-02 — Split de `LowerCtx` (god-struct, 23 champs `pub`)

- **Description.** `LowerCtx` mélange per-program / per-function / per-expression state. Le query system veut des frontières strictes : la query *fonction* opère sur un `FunctionCtx<'p>` qui ne touche pas le state d'autres fonctions.
- **Refactor proposé.** Tel que prévu dans `.claude/roadmap/refactor.md` §10.3 : `ProgramCtx` + `ExprCtx<'f>`, avec hiérarchie de borrow. La moitié par-fonction est déjà extraite — `LowerCtx.fn_ctx: FunctionCtx` — donc le reste du split est le partage program / expression.
- **Scope.** `axle_sema/src/hir_builder/ctx/{lower_ctx,function_ctx,snapshot}.rs` + tous les callsites (passes, transforms, checks).
- **Complexité.** L (1-2 semaines).
- **Dépendances.** Préalable indépendant. Peut être fait en parallèle de B-01.

### B-03 — `HirNodeId` allocation function-local

- **Description.** Aujourd'hui l'allocateur `LowerCtx.node_ids` est global sur le `Program`. Pour la mémoïsation par fn, chaque `lower_function(p)` doit ouvrir un compteur depuis 0 et stocker le HIR avec des IDs *locaux* à la fn. L'agrégation au niveau `FinalHirProgramQ` re-mappe vers un ID global (ou simplement étend les IDs en `(FunctionId, LocalHirNodeId)` pour les usages cross-fn comme `tail_call_sites` qui vit sur `HirProgram`).
- **Refactor proposé.** Introduire `HirNodeId = (FunctionId, u32)` au lieu de `HirNodeId(u32)`, **ou** garder `u32` mais ne plus l'utiliser comme clé inter-fn — toutes les maps `HashMap<HirNodeId, *>` sur `HirProgram` deviennent `HashMap<(FunctionId, u32), *>`. Préférence : compact, garder `HirNodeId(u32)` mais réinitialiser le counter à 0 par fn (et toujours indexer les maps cross-fn par `(FunctionId, HirNodeId)`).
- **Scope.** `axle_hir/src/ids.rs`, `axle_hir/src/program/mod.rs` (la douzaine de tables keyées par `HirNodeId` : `cold_if_arms`, `tail_call_sites`, `inlined_ctor_sites`, `div_guard_safe`, `loop_invariant_divisors`, `nonneg_values`, `assume_suppressed`, `discharged_faults`, `call_interface_facts`, `call_site_unwind_cleanups`, …), `axle_sema/src/hir_builder/ctx/snapshot.rs`, `inline_trivial`.
- **Complexité.** M (1-5 jours).
- **Dépendances.** Préalable indépendant.

### B-04 — `StringId` content-addressed

- **Description.** Aujourd'hui `program.intern_string(s)` retourne un `StringId(N)` séquentiel. Pour cacher par fn et reconstituer le programme, deux fonctions qui internalisent la même string doivent recevoir le même ID — sinon le re-assemblage final ré-internalise tout et casse l'idempotence.
- **Refactor proposé.** `StringId = u32` reste, mais la table d'interning **vit sur le `Db`** plutôt que sur `HirProgram`. Une query `intern_string(bytes) -> StringId` mémoïsée par `bytes` (donc content-addressed). Le `HirProgram` final reconstruit sa table à partir des queries.
- **Alternative plus simple.** Garder `program.strings` mais le rebuild prend en entrée la liste des strings de toutes les `LlvmFnBitcodeQ` outputs et déduplique. Less invasive.
- **Scope.** `axle_hir/src/program/mod.rs` (`intern_string`, `strings` et son index).
- **Complexité.** S (≤ 1 jour) pour l'alternative.
- **Dépendances.** Préalable indépendant.

### B-05 — Codegen function-isolated emission

- **Description.** Aujourd'hui `emit_body(self, i, f)` mute `mcg.module` global. Pour cacher le bitcode par fn, on doit isoler l'émission : un mini-`Module` LLVM par fonction.
- **Refactor proposé.** Restructurer `ProgramCodegen::compile` : pass 1 (decl_types) et pass 2 (declare functions) restent globales (elles sont rapides) ; pass 3 (emit_body) émet **dans un sous-module LLVM frais par fonction**, sérialise en bitcode, persiste. Une dernière étape "assemble" link les bitcodes en un seul `Module` via `inkwell::Module::link_in_module`.
- **Hint LLVM/inkwell.** Le pattern "thinLTO" de Clang/LLVM fait exactement ça. `llvm::Linker` est exposé via `inkwell::module::Module::link_in_module` (inkwell 0.9+).
- **Caveat.** Les globals (string literals, arena thread-locals, cstring cache, etc.) doivent être partagés. Solution : pré-déclarer dans un *header module* avant l'émission des fns, et chaque fn `link_in_module`-ée le re-importe.
- **Scope.** `axle_codegen/src/hir_codegen/{mod, ctx/program_codegen, functions/{declare,emit_body}}.rs`.
- **Complexité.** L (1-2 semaines). C'est le plus invasif.
- **Dépendances.** Idéalement B-01 done avant (sinon le mapping des global FunctionId au sous-module est instable).

### B-06 — `stdlib_handle_classes` content-addressed

- **Description.** `program.stdlib_handle_classes: HashSet<TypeId>` est mué par `stdlib_class::register_class` à plusieurs sites. Pour incrémental, le set doit être dérivable par query depuis la définition de chaque classe stdlib.
- **Refactor proposé.** Au lieu d'un set global, exposer une query `is_stdlib_handle_class(type_def_path) -> bool` mémoïsée par signature de la classe (présence du champ `handle: i64` notamment). Le set global est dérivé à l'assemblage.
- **Scope.** `axle_hir/src/program/mod.rs`, `axle_sema/src/hir_builder/stdlib_class/`.
- **Complexité.** S.
- **Dépendances.** Aucune.

### B-07 — `AnalyzeOptions` réifiée comme input

- **Description.** Aujourd'hui `AnalyzeOptions` est passé par valeur à `analyze_with_opts`. Pour le query system, il doit être un *input* du `Db`, identifié par un hash, pour participer aux fingerprints.
- **Refactor proposé.** `AnalyzeOptions` implémente `StableHash`. `Db::set_input::<AnalyzeOptionsQ>(opts)`. Toute query qui lit `opts` (la majorité) enregistre la dep.
- **Scope.** `axle_sema/src/hir_builder/mod.rs` (struct + builders).
- **Complexité.** S.
- **Dépendances.** Aucune.

### B-08 — `SourceMap` partagée et mutable

- **Description.** `SourceMap::new()` est créée et jetée à chaque appel dans `pipeline.rs`. Pour multi-fichier, elle doit persister.
- **Refactor proposé.** `Db` possède une `SourceMap` partagée. `set_input::<SourceFileQ>(path, bytes)` enregistre le mapping `SourceId ↔ PathBuf` une fois. Les spans HIR cachés référencent stable `SourceId`.
- **Scope.** `axle_diagnostics/src/source_map.rs` (rendre `Default` ou opérable via add/remove), `axle_cli/src/pipeline/`.
- **Complexité.** S.
- **Dépendances.** Aucune.

### B-09 — `mcg.functions` keyed par symbol (not index)

- **Description.** Aujourd'hui `mcg.functions: Vec<FunctionValue>` indexé par `FunctionId.0`. Si on cache `LlvmFnBitcodeQ(def_path)` et qu'on assemble plus tard, les indices doivent être reconstruits.
- **Refactor proposé.** Garder le `Vec` interne à `ProgramCodegen` mais ajouter un index `HashMap<DefPath, FunctionValue>` géré au moment de l'assemblage. Les call sites de codegen lookent par `DefPath` (via `IdResolver`), pas par `FunctionId.0`.
- **Scope.** `axle_codegen/src/hir_codegen/ctx/program_codegen.rs`.
- **Complexité.** M.
- **Dépendances.** B-01 (DefPath).

### B-10 — Multi-fichier — LEVÉ

Le workspace multi-crate existe : `axle_project` (manifeste `axle.toml`),
`axle_cli/src/pipeline/workspace.rs` (`compile_workspace_emit` / `check_workspace`),
`axle_sema::analyze_workspace` (N `CrateUnit` → un `HirProgram`), `CrateId` sur chaque
`HirFunction`, une `SourceMap` unique portant un `SourceId` par crate, et la fusion des
modules frères d'un crate dans `pipeline/front.rs`. Ce qui reste à faire côté query system
est de **prendre le module et le crate comme unités de cache** — pas de les inventer.

### B-11 — Eliminer `OnceLock` global de `stdlib_metadata()`

- **Description.** Le `OnceLock<StdlibMetadata> CELL` en `pipeline.rs:62` est un singleton process-wide. Pour le query system, le `StdlibMetadata` doit être un input du `Db` (avec son hash comme fingerprint), pas un singleton.
- **Refactor proposé.** Le `Db` possède le `StdlibMetadata` chargé depuis `STDLIB_METADATA` au démarrage. Plus de `OnceLock`. C'est compatible avec le watch mode (rechargement seulement si le binaire compilateur change, ce qui n'arrive jamais dans une session watch).
- **Scope.** `axle_cli/src/pipeline/`.
- **Complexité.** S.
- **Dépendances.** Aucune.

### B-12 — Sources de fingerprint stable pour AST/HIR

- **Description.** Hash stable des structs AST/HIR sans les Spans. Cf. §3.5.
- **Refactor proposé.** Ajouter `StableHash` derive macro (nouveau crate `axle_stable_hash_macros` ou intégré à `axle_db`). Annoter les structs AST + HIR avec `#[derive(StableHash)]` + `#[stable_hash(skip)]` sur Spans et NodeIds.
- **Scope.** Touche ~50 structs dans `axle_ast/`, `axle_hir/`. Mécanique, mais touche beaucoup de fichiers.
- **Complexité.** M (le coût n'est pas la logique mais le sweep).
- **Dépendances.** Aucune.

### Récap blockers — table d'ordering

| Étape impl | Blockers PRÉ-REQUIS | Optionnels mais souhaitables |
|---|---|---|
| 0 (axle_db scaffold) | — | B-12 (peut être ajouté en // pendant l'écriture) |
| 1 (TokenizeQ + ParseModuleQ) | B-08 (SourceMap), B-11 (stdlib), B-12 | — |
| 2 (`HirItemQ` file-level) | B-07 (AnalyzeOptions) | B-02 (LowerCtx split, sinon contournable via une wrapper API) |
| 3 (function-level HIR) | B-01 (DefPath), B-02 (LowerCtx split), B-03 (HirNodeId function-local) | B-04 (StringId) |
| 4 (`LlvmFnBitcodeQ`) | B-01, B-05 (function-isolated emission), B-09 (mcg keyed by symbol) | B-04, B-06 |
| 5 (analyses locales) | étape 3 complète | — |
| 6 (analyses globales / fixpoint) | étape 5 complète | — |
| 7 (codegen function-level cache effectif) | étape 4 complète + lien bitcode validé | — |
| 8 (cache disque) | — (le memory cache fonctionne sans disque) | — |
| 9 (watch mode) | étape 8 utile mais pas strict | — |
| 10 (LSP integration) | étape 9 inutile (LSP n'a pas besoin de watch CLI) ; étapes 0-7 suffisent | — |


---

## §5. Plan d'implémentation ordonné

Chaque étape est un livrable autonome — code mergeable, tests verts, smoke test passe. **Avant** chaque étape, lever les blockers PRÉ-REQUIS (cf. tableau §4).

Chaque étape ci-dessous précise : **livrable**, **smoke test bash**, **critère de succès quantitatif**.

### Étape 0 — Scaffold `axle_db`

**Livrable.**
- Nouveau crate `crates/0-base/axle_db/` (cf. arborescence §2.6).
- `trait Query`, `struct Db`, `struct Fingerprint(u128)`, `CompilerVersion`.
- `MemoryCache` (DashMap-based), pas de disque encore.
- `set_input::<I>(value)` + `query::<Q>(key)`.
- README expliquant comment ajouter une query (cf. §6.3).
- Smoke tests internes : `tests/trivial_query.rs`, `tests/dep_tracking.rs`, `tests/red_green.rs`, `tests/cycle_detection.rs`.

**Smoke test bash.**

```bash
cd crates/axle_db
cargo test --lib
cargo test --test trivial_query
cargo clippy -- -D warnings
```

**Critère de succès.**
- Tests verts.
- Pas de panic possible dans le code production (`unwrap` / `expect` interdits hors tests — CONV-021/022, gardés par les règles `axle_internal_lint` `no-unwrap` et `no-panic-family`).
- Crate compile en moins de 5s à froid.
- Une query trivial type `square(x) -> x*x` se mémoïse correctement (vérifié dans `trivial_query.rs`).
- Une `cycle_detection.rs` renvoie `DbError::Cycle` sans panic.

### Étape 1 — Query `parse_file` (file-level)

**Blockers requis.** B-08, B-11, B-12 (parse-seulement, donc StableHash suffit sur tokens).

**Livrable.**
- `axle_parser/src/queries.rs` : `TokenizeQ`, `ParseModuleQ`.
- `axle_cli/src/pipeline/` : nouveau path `run_pipeline_via_db(db, source_id) -> Result<HirProgram, ()>` qui appelle `db.query::<ParseModuleQ>(src_id)` au lieu de tokenize+parse manuels. Pour cette étape, **on bascule juste les deux premières phases dans le Db** ; sema et codegen restent appelés directement.
- Env var `AXLE_DB_DISABLED=1` court-circuite le `Db` (mode passthrough).

**Smoke test bash.**

```bash
cd crates/6-tools/axle_cli
cargo test --test integration

# Idempotence : 2 builds successifs doivent être byte-identiques
cargo run -- build tests/samples/compile_pass/control_flow/try_catch_basic.axle -o /tmp/a.exe
cargo run -- build tests/samples/compile_pass/control_flow/try_catch_basic.axle -o /tmp/b.exe
cmp /tmp/a.exe /tmp/b.exe   # diff → fail

# Timing : 2e build via watch mode (à venir étape 9) doit être plus rapide
# Pour l'étape 1, mesurer manuellement le coût parse-seul :
hyperfine --warmup 2 --runs 10 \
  'cargo run --release -- build tests/samples/compile_pass/numerics/mandelbrot.axle -o /tmp/m.exe'
```

**Critère de succès.**
- Tous les tests existants passent (1174 baseline workspace).
- `AXLE_DB_DISABLED=1` reproduit byte-pour-byte le mode actuel.
- Le coût parse ne régresse pas (>= 0% changement).

### Étape 2 — Query `build_module_hir` (file-level)

**Blockers requis.** B-07 (AnalyzeOptions input), B-08, B-11.

**Livrable.**
- `axle_sema/src/queries/mod.rs` : `BuildModuleHirQ` qui fait *tout* le pipeline sema en une seule query (sans décomposition fonction-level pour l'instant).
- Output : `Result<HirProgram, Vec<SemanticError>>`.
- Fingerprint : hash de `ParseModuleQ.output` + `AnalyzeOptionsHash`.
- `axle_cli/src/pipeline/` : bascule `run_analysis_pipeline` sur `db.query::<BuildModuleHirQ>`.

**Smoke test.**

```bash
# Build first time (cold cache)
time cargo run --release -- build /tmp/big_test.axle -o /tmp/o1.exe

# Build again, no change (warm cache, expecting fast)
time cargo run --release -- build /tmp/big_test.axle -o /tmp/o2.exe

# Idempotence
cmp /tmp/o1.exe /tmp/o2.exe
```

**Critère de succès.**
- Build no-op (deuxième invocation, source non modifiée) : sema + parse skip via cache → temps total dominé par codegen + lld. **Attendu : 30-40 % de speedup** sur un fichier de 1 kLOC.
- Tous les tests existants verts.
- Cache disk pas encore impliqué (memory-only).

### Étape 3 — Refactor IDs cross-fichier

**Blockers requis.** B-01 (DefPath), B-02 (LowerCtx split), B-03 (HirNodeId function-local), B-04 (StringId).

**Livrable.**
- `axle_hir/src/ids.rs` : `DefPath` newtype + `FunctionId`/`TypeId` documentés comme intra-session.
- `axle_sema/src/hir_builder/tables/mod.rs` : `IdTable` se construit depuis une query `WorkspaceDefMapQ` plutôt qu'en walk imperative.
- `LowerCtx` splitté en `ProgramCtx + FunctionCtx<'p>`.
- `HirNodeId` réinitialisé à 0 par fn.
- Toutes les maps `HirProgram::{may_throw, purity, …}` continuent à utiliser `FunctionId` pour l'ergonomie interne, mais avec un *résolveur* `def_path → FunctionId` au moment d'assembler.

**Smoke test.**

```bash
cargo test --workspace
tools/watchdogs/check_layers.sh
cargo clippy --workspace -- -D warnings
```

**Critère de succès.**
- 1174 tests + 9 invariants cross-pass verts.
- Aucun changement observable côté CLI (build mono-fichier identique).
- Pas de régression de perf > 5 %.

### Étape 4 — Query `lower_function_to_hir` (function-level)

**Blockers requis.** étape 3.

**Livrable.**
- `axle_sema/src/queries/hir.rs` : `HirItemQ(def_path)`.
- `axle_sema/src/queries/signatures.rs` : `FunctionSignatureQ(def_path)`, `TypeSignatureQ(def_path)`.
- `axle_sema/src/queries/decl_index.rs` : `ModuleDeclIndexQ`, `WorkspaceDefMapQ`.
- L'orchestration `build_with_ctx` est décomposée : `BuildModuleHirQ` ne reste utile que comme query d'assemblage final (peut être supprimée si on préfère consommer `FinalHirProgramQ`).

**Smoke test.**

```bash
# Test critique : invalidation fine
echo "// edit one fn" >> tests/samples/compile_pass/numerics/mandelbrot.axle
time cargo run --release -- build tests/samples/compile_pass/numerics/mandelbrot.axle -o /tmp/o.exe
# Re-run : doit être ~30 % plus rapide grâce au cache function-level
time cargo run --release -- build tests/samples/compile_pass/numerics/mandelbrot.axle -o /tmp/o.exe
```

**Critère de succès.**
- Edit d'une fn sur 10 → sema temps réduit de ~80 %.
- Tests verts.

### Étape 5 — Queries analyses sema function-local

**Blockers requis.** étape 4.

**Livrable.** Une query par analyse :
- `AnalyzePurityQ`, `AnalyzeTerminationQ`, `AnalyzeTailCallQ`, `AnalyzeArenaUsageQ`, `AnalyzeLoopShapeQ`, `AnalyzeCtorInitQ`, `AnalyzeInlineDecisionQ`, `AnalyzeMainSignatureQ`, `AnalyzeParamAbiAttrsQ`.
- Toutes mémoïsées par `DefPath`.
- `TransformPreQ`, `TransformPostQ` (queries de transforms).
- 6 checks queries (`CheckOwnershipQ`, `CheckFlowQ`, etc.).
- `FinalHirFunctionQ` qui agrège.

**Smoke test.**

```bash
# Edit purement d'un body local : seule la fn editée doit re-passer sema
cargo run --release -- build foo.axle --timings -v
# observe in stderr :
# [axle] parse  : 0.5ms
# [axle] sema   : 1.2ms   (vs ~80ms en full)
```

**Critère de succès.**
- 95 % des analyses skippent leur compute sur un edit local.

### Étape 6 — Queries analyses globales (fixpoint)

**Blockers requis.** étape 5.

**Livrable.**
- `MayThrowSeedQ` (function-local).
- `CallGraphQ` (workspace-level).
- `MayThrowSetQ` (fixpoint mémoïsé, full recompute si seeds OU call-graph changent ; cf. §3.4.2).

**Smoke test.**

```bash
# Edit qui ajoute un `throw` dans une fn appelée par 5 autres
# → may_throw doit propager incrémentalement
```

**Critère de succès.**
- `MayThrowSetQ` re-compute uniquement si seeds OU call-graph changent.
- Tests verts.

### Étape 7 — Query `lower_function_to_llvm` (function-level)

**Blockers requis.** étape 6, B-05 (function-isolated emission), B-09 (mcg keyed by symbol).

**Livrable.**
- `axle_codegen/src/queries/fns.rs` : `LlvmFnSignatureQ`, `LlvmFnBitcodeQ`.
- `axle_codegen/src/queries/types.rs` : `LlvmTypeLayoutQ`.
- `axle_codegen/src/queries/assemble.rs` : `ModuleAssemblyQ` qui `link_in_module` les bitcodes.
- `axle_codegen/src/queries/link.rs` : `FinalBinaryQ` qui appelle lld.

**Smoke test.**

```bash
# Edit local — LLVM ne doit re-passer que sur la fn modifiée
time cargo run --release -- build big.axle -o /tmp/o.exe
echo "// trivial change" >> big.axle  # change body of one fn
time cargo run --release -- build big.axle -o /tmp/o.exe
# Expected : 2nd build dominated by lld, not by LLVM opt
```

**Critère de succès.**
- Build incrémental sur 1 fn modifiée sur 100 : temps total ≤ 10 % du full rebuild.
- Le binaire produit est byte-identique à un full rebuild (déterminisme).

### Étape 8 — Persistance cache disque

**Blockers requis.** Étapes 1-7 fournissant tous les outputs sérialisables.

**Livrable.**
- `axle_db/src/cache/disk.rs` : `DiskCache` shardé sous `target/.axle-db/<query_name>/<key_hash_hex_prefix_2>/<key_hash_hex>.bin`.
- `Db::open(path)` charge l'index.
- `Db::flush()` sérialise l'état (best-effort, ne fait pas échouer le build).
- Lock fichier `.axle-db/.lock`.
- Eviction : pas de LRU dans cette première itération (cf. §7.4) ; juste un check de **taille totale** ; au-delà de `MAX_CACHE_SIZE_BYTES` (default 2 GB), on supprime les fichiers les plus anciens par `mtime` au démarrage. Documenté comme à itérer.

**Smoke test.**

```bash
# Cold build, kill, cold-restart
rm -rf target/.axle-db/
cargo run --release -- build big.axle -o /tmp/o.exe
# Cache disque écrit
ls target/.axle-db/
cargo run --release -- build big.axle -o /tmp/o.exe   # cross-process cache hit
```

**Critère de succès.**
- Cross-process cache hit : 2e invocation sur même fichier inchangé doit prendre quasiment le coût d'un `cmp` (deserialize + assemble).
- `rm -rf target/.axle-db/` redonne un cold build complet, byte-identique.

### Étape 9 — Watch mode CLI

**Blockers requis.** étape 8 (idéale mais pas strict).

**Livrable.**
- `axle build --watch <path>` : démarre le watcher via `notify` crate.
- Re-builds sur événement, débounce 200 ms.
- Le `Db` reste en mémoire entre rebuilds — pas de coût `Db::open`.

**Dépendance nouvelle.** Ajouter `notify = "6"` à `Cargo.toml` workspace.

**Smoke test.**

```bash
# Lancer en background
cargo run --release -- build --watch foo.axle &
PID=$!

# Modifier le source
echo "// touch" >> foo.axle
# Vérifier que le rebuild a triggered dans les 500 ms

kill $PID
```

**Critère de succès.**
- Latence édit → binaire reconstitué < 500 ms pour fichier 1 kLOC après le premier build.

### Étape 10 — Intégration LSP

**Blockers requis.** étapes 0-7. Étape 8 utile mais pas strict (LSP n'a pas besoin de persister entre sessions).

**Livrable.**
- `axle_lsp/src/analysis.rs` : remplacer `analyze_once` par un `Db` partagé live qui répond à `did_change` via `set_input` + `query::<FinalHirProgramQ>`.
- Le `last_good_analysis` fallback peut être retiré : le `Db` cache déjà le dernier état vert.
- Réutilise le **même crate `axle_db`** que le CLI : zéro drift LSP↔compilateur (gain stratégique majeur).

**Smoke test.**

```bash
# Lancer axle_lsp et envoyer didChange en boucle ; vérifier que la latence
# de chaque réponse diminue après le premier full analyze.
cargo test -p axle_lsp --test incremental_responsiveness
```

**Critère de succès.**
- Latence response < 50 ms sur didChange typique (édit single-line) après warmup.
- Plus aucun appel à `analyze_once` complet sur la chemin chaud.

---

## §6. Invariants

### 6.1 Propriétés que le query system DOIT préserver

#### I-1 : Déterminisme strict

- `Q::compute(key, db)` est une fonction pure des inputs (déclarés via dep tracking).
- **Pas d'I/O** dans `compute` autre que via le `Db` (qui le tracke).
- **Pas de RNG** sans seed déclaré comme input.
- **Pas de `now()`** sans seed déclaré comme input.
- **Pas de `HashMap` non-déterministe** dans les outputs : utiliser `BTreeMap` pour les outputs ordonnés observables (ou trier explicitement).

Conséquence : `axle build` avec `AXLE_DB_DISABLED=1` doit produire **byte-pour-byte** le même output qu'avec cache. Test CI à ajouter (voir §6.4).

#### I-2 : Idempotence

- `db.query::<Q>(k)` appelé deux fois consécutivement renvoie la même valeur.
- Pas d'état mutant caché dans la query (pas de `static mut`, pas de `OnceLock` métier — sauf input registry du Db, et constants).

#### I-3 : Soundness (correctness incrémentale)

**Définition.** Un build incrémental produit le même binaire qu'un full rebuild from-scratch sur les mêmes sources.

Conditions :

a. Toute information lue par une query doit être déclarée comme dépendance (via le runtime dep tracker).
b. Aucune mutation cross-query : `Q::compute` ne mute pas les outputs d'autres queries.
c. Le `Fingerprint` d'un output est complet : deux outputs sémantiquement identiques produisent le même hash, et deux outputs différents en produisent toujours un différent (avec haute probabilité — ahash128 collision ≈ 2⁻⁶⁴ par paire).

Vérification : test CI qui compare full-rebuild vs incremental sur 100 scénarios edit-rebuild aléatoires.

#### I-4 : Pas de panic en prod

Hérité de CONV-021/023. Toutes les `compute` retournent `Result<T, E>` ou `Output` (où `Output` est soit le valeur attendu soit une `Vec<Error>` cachée). Aucun `unwrap`/`expect` dans `axle_db` ni dans les queries (sauf tests).

#### I-5 : Backward compat

`axle build` sans la flag `--watch` et sans `AXLE_DB_DISABLED` doit toujours fonctionner. Le query system est un **détail d'implémentation** dans cette invocation. Si le cache disque est absent / corrompu / inaccessible → fallback silencieux sur cold rebuild.

`AXLE_DB_DISABLED=1` désactive complètement le cache. Préservé pour reproductibilité CI déterministe.

#### I-6 : Version stamp obligatoire

Tout cache sérialisé contient le `CompilerVersion`. Mismatch au load → discard. **Une mise à jour mineure du compilateur invalide la totalité du cache utilisateur**. C'est conservateur mais sound.

### 6.2 Règles pour ajouter une nouvelle pass

À documenter dans `axle_db/README.md`. Squelette :

```rust
// 1. Définir la clé et l'output.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MyPassKey(pub DefPath);

#[derive(Clone, Serialize, Deserialize)]
pub struct MyPassOutput {
    pub something: Vec<u32>,
    // serait dérivé StableHash si imbriqué dans un autre cache
}

// 2. Définir la struct query unit.
pub struct MyPassQ;

impl Query for MyPassQ {
    type Key = MyPassKey;
    type Output = MyPassOutput;
    const NAME: &'static str = "my_pass";

    fn fingerprint(key: &Self::Key, db: &Db) -> Fingerprint {
        // Hash des inputs structurels (queries appelées).
        // Le runtime gère ça via les DepEdges enregistrés au precedent
        // compute. On peut souvent retourner Fingerprint::ZERO ici car
        // le mécanisme red/green s'occupe du reste (cf. §3.3).
        Fingerprint::ZERO
    }

    fn compute(key: Self::Key, db: &Db) -> Self::Output {
        // 1. Demander toutes les deps via db.query::<…>.
        //    CHAQUE appel est tracké automatiquement.
        let hir = db.query::<HirItemQ>(HirItemKey(key.0.clone()));

        // 2. Calculer la sortie.
        let something = compute_something(&hir);

        // 3. Retourner.
        MyPassOutput { something }
    }
}

// 3. Enregistrer dans le registre des queries (dans lib.rs du crate
//    contenant la query, ou dans un init au démarrage du Db).
//    Le mécanisme exact dépend de l'impl finale du Db ; voir §8 annexe.
```

**Règles dures.**

- Pas de panic. Si la query peut échouer (typing error, etc.), `Output` doit être un `Result<…, Vec<Error>>`.
- Pas de mutation : `compute` prend `db: &Db`, pas `&mut Db`.
- Pas de boucle infinie : si une query peut diverger (e.g. mauvaise terminaison), wrapper dans un `compute_with_timeout` avec un budget hard.
- Pas de pseudo-randomness sans seed déclaré.
- Tout fingerprint doit dériver de queries enregistrées comme deps. Une query qui lit `std::env::var("FOO")` sans la déclarer comme input du `Db` viole l'invariant — **interdit**.
- Si la query a un coût non-trivial, ajouter un benchmark dans `axle_bench/`.

### 6.3 Documentation à produire

- `crates/0-base/axle_db/README.md` — guide d'ajout de query (cf. ci-dessus).
- `.claude/docs/incremental/` (nouveau) avec sous-pages :
  - `overview.md` — vue d'ensemble.
  - `dep-graph.md` — schéma + glossaire.
  - `red-green.md` — algo d'invalidation.
  - `fingerprinting.md` — règles `StableHash`.
  - `troubleshooting.md` — "le build incrémental me donne un résultat différent du full rebuild, comment debug" (`AXLE_DB_DISABLED=1` + diff).
- `crates/2-sema/axle_sema/queries/README.md` — liste des queries sema.
- `crates/3-codegen/axle_codegen/queries/README.md` — liste des queries codegen.

### 6.4 Tests CI à ajouter

- `tests/incremental/determinism.rs` — pour chaque sample, compile avec `AXLE_DB_DISABLED=1` puis sans, `cmp` les binaires.
- `tests/incremental/soundness.rs` — sur N edits aléatoires, le binaire incrémental matche le binaire from-scratch.
- `tests/incremental/perf.rs` — guard perf : sur edit trivial d'une fn sur 100, le rebuild prend < 15 % du full rebuild.

---

## §7. Décisions techniques à valider

### 7.1 Salsa vs implémentation maison

**Comparatif détaillé.**

| Critère | salsa 0.x (mainstream) | salsa-2022 | Maison |
|---|---|---|---|
| Status | Maintenance | Pas stable, jamais 1.0 | À écrire (~600 LoC estimées) |
| Macro complexity | `#[salsa::query_group]` impose un trait, `#[salsa::tracked]` impose un lifetime `'db` qui se propage à tous les outputs | Idem, plus invasif | Aucune macro requise — trait `Query` standard |
| Conformité `no panic` (CONV-021/023) | Salsa appelle `expect` en interne sur le storage. Cycle recovery via `cycle_fn`. Pas drop-in compatible avec notre règle. | Idem | Direct |
| Layering R-01…R-09 | Une dep `axle_*` → `salsa` doit être ajoutée à workspace. salsa pull tokio (non, en fait juste `parking_lot` et `dashmap` qu'on a déjà). Acceptable. | Idem | `parking_lot` et `dashmap` sont déjà des deps workspace ; `postcard` et `ahash` seraient à ajouter |
| Sérialisation cross-process | Pas de support natif. Salsa stocke en mémoire ; il faut écrire son propre sérialiseur sur les outputs. | Idem | Trivial via postcard sur chaque `Output` (existante via `Serialize`) |
| Format-stable cross-version | N/A : la lib stocke en mémoire | N/A | Garantie par CompilerVersion stamp + postcard's stability |
| Dep tracking | Auto via macro `tracked` | Idem | Auto via thread-local exec stack (similaire mécanisme) |
| Red/green marking | Oui, intégré | Oui, intégré | À implémenter (~150 LoC) |
| Cycle detection | Oui, avec recovery fns | Idem | À implémenter (~30 LoC, panic-free) |
| Parallelization | Non par défaut (single-threaded snapshot) ; en cours d'évolution | Vise oui via "parallel salsa" | Easy : exec stack thread-local, cache `DashMap` |
| Tooling debug | `salsa::debug` modeste | Idem | À ajouter (introspection via `db.dump_deps`) |
| Surface API à apprendre pour l'équipe | Élevée (macros + jars + ingredients) | Plus élevée | Faible (trait + 2 méthodes) |
| Risque de breakage upstream | Modéré (mainstream pause) | Élevé (préversion) | Aucun |

**Verdict.** **Maison**, scope volontairement minimal. La complexité du système est largement dans la *structuration des queries métier* (les ~20 queries à définir), pas dans le runtime. Réimplémenter le runtime nous coûte ~600 LoC ; consommer salsa nous coûte une boucle ouverte sur l'évolution salsa + un lifetime `'db` polluant + adaptations potentielles pour la persistance.

Cas où on **reviendrait à salsa** : si on découvrait que le runtime maison stagne sur des bugs de dep tracking, ou si on voulait scale vers une parallélisation pré-emptive complexe. Pour le scope actuel (Axle ~50 kLoC source utilisateur prévu, parallélisation deferred), maison est le bon choix.

### 7.2 Format de sérialisation cache disque

**Choix : `postcard`.** Justification :

| Critère | `bincode` 1.x | `bincode` 2.x | `postcard` | `rkyv` | `serde_cbor` |
|---|---|---|---|---|---|
| Compact | Oui | Oui | Oui (varints) | Très oui (zero-copy) | Moyen |
| Format stable | Cassé entre 1 et 2 | À voir | Stable engagé | Format-specific schema | Stable |
| Compatible `serde` | Oui | Oui | Oui | Non (rkyv-specific derives) | Oui |
| no_std | Pas vraiment | À voir | Oui | Oui | Limité |
| Zero-copy read | Non | Non | Non | Oui (gain majeur sur HirProgram) | Non |
| Schema robustness | Faible — un champ ajouté casse | Idem | Faible — éviter `#[serde(default)]` n'est pas une protection durable | Robuste via schema | Robuste (CBOR self-described) |
| Déjà dans workspace | Oui (`bincode = "1.3"`) | Non | Non — à ajouter | Non | Non |

`bincode 1.3` est **déjà** dans le workspace, utilisé pour `stdlib_meta.bin`. **Tentation initiale** : juste réutiliser. **Pourquoi je le rejette** : (1) `bincode 1` est essentiellement abandonné ; bincode 2 a une API différente. (2) Le format `bincode 1.3` n'est pas stable cross-version garantie. (3) Le `CompilerVersion` stamp nous protège déjà du breaking ; on peut donc choisir le meilleur format sur les autres critères.

`rkyv` serait tentant pour le zero-copy read sur `HirProgram` mais introduit une cascade de derives spécifiques qui pollueraient tous les structs de `axle_hir`. Trop invasif pour un gain non-prouvé sur la première version. **À reconsidérer en étape 8 ou plus tard** si profiling montre que la deserialization domine.

`postcard` :
- Stable format, engagement upstream.
- Compact (varints sur les indices, ce qui est massif pour nos `Vec<HirNodeId>`).
- Zero dep transitive nouvelle ailleurs qu'à `serde`.
- Compatible no_std (utile si on package `axle_db` pour des contextes contraints à l'avenir).

**Décision** : ajouter `postcard = "1"` au workspace, retire `bincode = "1.3"` à terme (étape 1 garde encore bincode pour `stdlib_meta.bin`, migration différée).

### 7.3 Granularité minimale par couche

| Couche | Granularité minimale | Granularité idéale |
|---|---|---|
| Tokenize | file | file |
| Parse | file | file |
| HIR / sema lowering | file (étape 2) | function-level (étape 4) |
| Sema analyses locales | function | function |
| Sema analyses globales (may_throw) | workspace (fixpoint) | workspace incremental (étape 6) |
| LLVM declare types | program | type-level (suffisant : très peu coûteux) |
| LLVM declare functions | program | function-level (~ trivial) |
| LLVM emit body | **function-level** | function-level |
| LLVM opt pipeline | module-level | module-level (pas d'incrémentalité ici, on absorbe le coût en relink) |
| Object emit | module-level | module-level |
| Link | binary-level | binary-level |

**Règle d'arbitrage.** Si la granularité fine coûte > 10× en complexité pour < 5 % de gain, on prend la granularité plus large (cf. contrainte du ticket). Conséquence concrète :

- LLVM opt **n'est pas** incrémentalisée pass-par-pass. C'est trop d'instrumentation pour un gain probable < 5 %. On absorbe le coût.
- Les types LLVM ne sont pas incrémentalisés agressivement — ils sont rapides à déclarer.

### 7.4 Politique de cache

**Sur disque :**
- **Sans LRU** dans la première version. Eviction simple : si la somme des tailles dépasse `MAX_CACHE_SIZE_BYTES` (default 2 GB), supprimer les fichiers les plus anciens (`mtime`) au démarrage jusqu'à ramener sous le seuil. Quick + acceptable pour V1.
- **Time-based eviction** : pas dans V1. À considérer V2 (e.g. après 30 jours sans touch).
- **Configurable via env var `AXLE_DB_MAX_BYTES`**.

**En mémoire :**
- `DashMap` non bornée pendant la session.
- Pour `axle build` one-shot, c'est sans effet (process exit après).
- Pour `axle build --watch` ou LSP : si l'usage mémoire devient un problème observé, ajouter un cap (`MAX_MEM_ENTRIES` = 10 000 par défaut) avec LRU intra-session. Pas prioritaire.

**Eviction par bump de `CompilerVersion`** : automatique au démarrage, cf. §3.8.

### 7.5 Stratégie de parallélisation (préparation, pas implémentation)

Le `Db` est `Send + Sync` (caches `DashMap`, exec stack thread-local). Les queries pures peuvent en théorie tourner en parallèle. **On ne lance pas la parallélisation dans ce ticket** mais on préserve le terrain :

- Pas de `RefCell` dans `axle_db`.
- Toutes les `Output` sont `Send + Sync` (les `HirProgram`/`HirFunction` le sont déjà).
- Tout `LowerCtx` per-fn (issu de B-02) est thread-isolé par construction.

Un futur ticket parallèlisation pourra introduire un `Rayon` pool sur les leaf queries (typiquement `LlvmFnBitcodeQ` sur les ~100 fonctions d'un programme).

---

## §8. Annexes

### 8.1 Exemples de signatures de queries (Rust pseudo-code)

```rust
// crates/0-base/axle_db/src/query.rs

use std::hash::Hash;
use serde::{Serialize, de::DeserializeOwned};

/// Fingerprint stable d'une valeur. 128 bits ahash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fingerprint(pub u128);

impl Fingerprint {
    pub const ZERO: Self = Fingerprint(0);
}

/// Une query mémoïzable.
pub trait Query: 'static {
    type Key:    Hash + Eq + Clone + Serialize + DeserializeOwned + Send + Sync;
    type Output: Clone + Serialize + DeserializeOwned + Send + Sync;
    const NAME: &'static str;

    /// Calcule la valeur. Les appels à `db.query::<…>` enregistrent les
    /// dépendances ; les appels à `db.input::<…>` enregistrent les inputs.
    fn compute(key: Self::Key, db: &Db) -> Self::Output;

    /// Fingerprint de l'output. Utilisé par les dépendants pour décider
    /// si leur propre cache reste valide. Default = hash de Output sérialisé.
    fn output_fingerprint(out: &Self::Output) -> Fingerprint {
        let bytes = postcard::to_allocvec(out).unwrap_or_default();
        Fingerprint(ahash::RandomState::with_seeds(0, 0, 0, 0).hash_one(&bytes) as u128)
    }
}

/// Une dépendance enregistrée pendant un compute.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DepEdge {
    pub query_name: &'static str,
    pub key_hash:   u64,          // hash de Key
    pub fingerprint_at_call: Fingerprint, // ce que la dep retournait
}

/// Entrée stockée dans le cache.
#[derive(Clone, Serialize, Deserialize)]
pub struct CacheEntry<O> {
    pub output: O,
    pub fingerprint: Fingerprint,
    pub deps: Vec<DepEdge>,
    pub last_validated_gen: u64,
}
```

```rust
// Exemple : ParseModuleQ
use axle_ast::Program;
use axle_parser::ParseError;

#[derive(Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseModuleKey(pub SourceId);

pub struct ParseModuleQ;

impl Query for ParseModuleQ {
    type Key = ParseModuleKey;
    type Output = Result<Program, Vec<ParseError>>;
    const NAME: &'static str = "parse_module";

    fn compute(key: Self::Key, db: &Db) -> Self::Output {
        let tokens = db.query::<TokenizeQ>(TokenizeKey(key.0))?;
        // Avec `?`, l'opérateur extrait le Vec<LexError> et c'est l'output.
        axle_parser::parse(tokens)
    }
}
```

```rust
// Exemple : LlvmFnBitcodeQ
use axle_codegen::error::CodegenError;

#[derive(Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlvmFnBitcodeKey {
    pub def_path: DefPath,
    pub opt_level: OptLevel,
    pub target: TargetSpec,
}

pub struct LlvmFnBitcodeQ;

impl Query for LlvmFnBitcodeQ {
    type Key = LlvmFnBitcodeKey;
    type Output = Result<Vec<u8>, Vec<CodegenError>>;
    const NAME: &'static str = "llvm_fn_bitcode";

    fn compute(key: Self::Key, db: &Db) -> Self::Output {
        let final_hir = db.query::<FinalHirFunctionQ>(
            FinalHirFunctionKey(key.def_path.clone())
        )?;
        // Émet dans un mini-module LLVM isolé.
        emit_function_to_isolated_bitcode(&final_hir, key.opt_level, &key.target)
    }
}
```

### 8.2 Structures de données du query system

```rust
// crates/0-base/axle_db/src/db.rs

use std::any::TypeId;
use dashmap::DashMap;
use parking_lot::RwLock;

pub struct Db {
    /// Inputs reified : sources, version stamp, analyze options.
    inputs: InputStore,

    /// Cache mémoire : TypeId(Q) -> { key_hash -> CacheEntry }.
    /// Le `Box<dyn Any>` stocke un `CacheEntry<Q::Output>` typé.
    memory_cache: DashMap<TypeId, DashMap<u64, Box<dyn AnyCacheEntry>>>,

    /// Cache disque (optionnel).
    disk_cache: Option<DiskCache>,

    /// Génération courante : incrémentée à chaque set_input.
    current_generation: RwLock<u64>,

    /// Runtime per-thread : pile d'exec, dep collection.
    runtime: ThreadLocal<RefCell<QueryRuntime>>,

    /// Version du compilateur (stamp).
    compiler_version: Fingerprint,
}

/// Per-thread runtime state.
pub(crate) struct QueryRuntime {
    pub exec_stack: Vec<(TypeId, u64)>,   // detection de cycle
    pub current_deps: Vec<Vec<DepEdge>>,  // dep en cours d'enregistrement
}
```

```rust
// crates/0-base/axle_db/src/inputs.rs

pub struct InputStore {
    sources: RwLock<HashMap<SourceId, (PathBuf, Vec<u8>, Fingerprint)>>,
    analyze_options: RwLock<(AnalyzeOptions<'static>, Fingerprint)>,
    stdlib_meta: RwLock<(Arc<StdlibMetadata>, Fingerprint)>,
}

impl InputStore {
    pub fn set_source(&self, sid: SourceId, path: PathBuf, bytes: Vec<u8>) {
        let fp = fingerprint_of_bytes(&bytes);
        let mut w = self.sources.write();
        w.insert(sid, (path, bytes, fp));
    }
    // ...
}
```

```rust
// crates/0-base/axle_db/src/cache/disk.rs

pub struct DiskCache {
    root: PathBuf,
    _lock: FileLock,
}

impl DiskCache {
    pub fn open(root: PathBuf) -> Result<Self, DbError> {
        std::fs::create_dir_all(&root).map_err(DbError::from)?;
        let lock = FileLock::try_acquire(&root.join(".lock"))?;
        Ok(Self { root, _lock: lock })
    }

    pub fn load_entry<Q: Query>(&self, key_hash: u64) -> Option<CacheEntry<Q::Output>> {
        let path = self.entry_path::<Q>(key_hash);
        let bytes = std::fs::read(&path).ok()?;
        postcard::from_bytes(&bytes).ok()
    }

    pub fn store_entry<Q: Query>(&self, key_hash: u64, entry: &CacheEntry<Q::Output>)
        -> Result<(), DbError>
    {
        let path = self.entry_path::<Q>(key_hash);
        if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
        let bytes = postcard::to_allocvec(entry)?;
        std::fs::write(&path, &bytes)?;
        Ok(())
    }

    fn entry_path<Q: Query>(&self, key_hash: u64) -> PathBuf {
        let hex = format!("{:016x}", key_hash);
        self.root
            .join(Q::NAME)
            .join(&hex[..2])
            .join(format!("{}.bin", hex))
    }
}
```

### 8.3 Constantes centralisées

À ajouter dans `axle_common/src/limits.rs` (ou nouveau module `incremental.rs`) :

```rust
// crates/0-base/axle_common/src/limits/incremental.rs

/// Plafond de la taille totale du cache disque, en octets. Au démarrage,
/// si la somme des fichiers du cache dépasse, eviction par mtime ascendant.
/// Configurable via env var `AXLE_DB_MAX_BYTES`. Default 2 GB.
pub const MAX_CACHE_SIZE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Debounce du watch mode entre deux fs events successifs sur le même path.
pub const WATCH_DEBOUNCE_MS: u64 = 200;

/// Plafond du nombre d'entrées mémoire par query. 0 = illimité.
/// Activé seulement en mode LSP / watch long-running.
pub const MAX_MEM_ENTRIES_PER_QUERY: usize = 10_000;

/// Magic number en tête de chaque cache entry. Bump si la structure
/// `CacheEntry<O>` change.
pub const CACHE_MAGIC: [u8; 4] = *b"AxDB";

/// Bump à chaque changement de la shape `AnalyzeOptions` ou des inputs
/// canoniques. Fait partie du `CompilerVersion`.
pub const OPTIONS_SCHEMA_VERSION: u32 = 1;

/// Bump à chaque breaking change du schéma `CacheEntry<O>` ou de l'encoding
/// des outputs. Fait partie du `CompilerVersion`.
pub const CACHE_FORMAT_VERSION: u32 = 1;
```

### 8.4 Benchmarks proposés

Tous dans `crates/6-tools/axle_bench/benches/incremental/`. Chaque bench mesure **wallclock** sur 10 runs (hyperfine-style), avec un état initial bien défini.

| Bench | Scénario | Baseline | Cible |
|---|---|---|---|
| `bench_cold_build` | Premier build, cache vide | full rebuild | ≈ same (overhead < 3 %) |
| `bench_noop_rebuild` | Rebuild sans modif source | full rebuild | < 5 % du baseline |
| `bench_edit_one_body` | Rebuild après ajout d'un `let x = 1;` dans une fn (100-fn program) | full rebuild | < 15 % |
| `bench_edit_one_signature` | Rebuild après changement d'arity (50 callsites affectés) | full rebuild | < 35 % |
| `bench_add_function` | Rebuild après ajout d'une fn isolée | full rebuild | < 12 % |
| `bench_rename_local_var` | Édition cosmétique no-op sémantique | full rebuild | < 8 % |
| `bench_remove_function` | Rebuild après suppression d'une fn non-référencée | full rebuild | < 12 % |
| `bench_change_AnalyzeOptions` | Désactiver un transform via `TransformsToggle::try_disable` (le chemin qu'`axle_matrix` emprunte) | full rebuild | ≈ same (full invalidation OK) |
| `bench_lsp_didChange_latency` | LSP re-analyze après 1 keystroke | full `analyze_once` | < 50 ms / < 20 % full |
| `bench_compiler_version_bump` | Simuler upgrade compilateur | full rebuild | ≈ same (cache purgé) |

Seuils chiffrés à valider après mesures réelles. La cible "<15 % full" pour `bench_edit_one_body` est ambitieuse mais réaliste si le codegen function-isolated marche bien (le coût restant = LLVM opt sur le module assemblé + lld).

### 8.5 Conventions de naming

**Queries.** `<verb>_<noun>_at_<grain>` où :

| Verb | Sémantique |
|---|---|
| `compute_` | retourne un fait calculé |
| `analyze_` | retourne le résultat d'une analyse (read-only sur input) |
| `lower_` | construit du HIR depuis un autre |
| `emit_` | construit du LLVM depuis du HIR |
| `parse_`, `tokenize_` | front-end |
| `check_` | retourne `Vec<Error>` |
| `transform_` | retourne un input rewritten |
| `link_`, `assemble_` | étapes d'assemblage |

Suffixes communs : `_local`, `_at_workspace`, `_for_function`, `_for_type`.

Exemples :
- `parse_module` (file-level)
- `lower_function_to_hir` (function-level)
- `analyze_function_purity` (function-local)
- `analyze_workspace_may_throw` (fixpoint global)
- `check_function_ownership`
- `emit_function_bitcode`
- `assemble_workspace_module`
- `link_workspace_binary`

**Structs Key/Output.**

- `XxxKey` pour la clé : `ParseModuleKey`, `HirItemKey`.
- `XxxOutput` pour les outputs complexes : `HirItemOutput`.
- `XxxQ` pour le ZST query unit : `ParseModuleQ`.

**StableHash.**

- Tout `pub struct`/`pub enum` traversé par une query a `#[derive(StableHash)]`.
- Tout champ `Span`, `SourceId`, `NodeId`, `HirNodeId` (en l'attente de B-03) reçoit `#[stable_hash(skip)]`.
- Documenté dans `.claude/docs/incremental/fingerprinting.md`.

### 8.6 Carte récapitulative — qui change quoi

```
                        ┌───────────────────────────────────────────────┐
                        │           ÉTAT DU CODE — IMPACT VIVRE         │
                        └───────────────────────────────────────────────┘

Crate                  Files modifiés (estim.)   Nouveau code     Notes
────────────────────── ───────────────────────  ─────────────── ───────────────────────
axle_db                — (nouveau crate)         ~600 LoC         core query runtime
axle_common            +1 module (limits/inc.)   ~30 LoC          constantes incrementales
axle_diagnostics       +0 ou +1 (SourceMap API)  ~20 LoC          add/remove source
axle_ast               ~30 fichiers              0 LoC nouveau    derives StableHash uniquement
axle_hir               ~25 fichiers              ~50 LoC          DefPath, derives StableHash, ids.rs
axle_parser            +1 module (queries.rs)    ~80 LoC          TokenizeQ + ParseModuleQ wrappers
axle_sema              +1 dossier (queries/)     ~600 LoC         15+ queries, refactor ctx, IdTable
axle_codegen           +1 dossier (queries/)     ~400 LoC         function-isolated emission +
                                                                  link_in_module assembly
axle_cli               pipeline.rs réécrit       ~150 LoC modif.  + watch mode (~100 LoC)
axle_lsp               analysis.rs simplifié     ~50 LoC modif.   Db partagé live

Total ajouté          ~2 100 LoC                 dont ~50% queries triviales (forwards)
```

### 8.7 Risques résiduels

| Risque | Probabilité | Impact | Mitigation |
|---|---|---|---|
| Bug subtil de dep tracking → résultats incorrects mais silencieux | M | Élevé | `tests/incremental/soundness.rs` aléatoire sur N edits ; `AXLE_DB_DISABLED=1` comme oracle |
| Coût de sérialisation domine sur les petites queries | M | Faible-Moyen | Mesurer en étape 8. Si problème, ne pas persister sur disque les outputs < N bytes |
| `inkwell::Module::link_in_module` (étape 7) ne supporte pas certains attributs LLVM critiques | M | Élevé | Tester tôt — étape 7 doit avoir un POC end-to-end avant de continuer aux étapes 8+ |
| Le pattern function-isolated bitcode invalide certains TBAA cross-fn | F | Moyen | Tester avec `--emit=llvm` sur les samples vectorisés ; le contrat sema↔codegen ne devrait pas dépendre de cette continuité |
| `notify` crate flaky sur Windows (cf. SETUP-WINDOWS.md) | M | Faible | Fallback polling 1s sur Windows si `notify` fail |
| Lock concurrent : deux build simultanés sur le même project | Bas | Bas | Mode passthrough auto avec warning (cf. §3.7) |
| Cache atteint la taille max → eviction agressive cassant le hit-rate | Bas | Moyen | Pluggable eviction policy en étape 8 |
| Long conversations LSP → fuites mémoire dans le Db | M | Moyen | Activer `MAX_MEM_ENTRIES_PER_QUERY` en mode LSP. Tester avec un session-stress |

### 8.8 Mapping "avant / après"

| Avant (aujourd'hui) | Après (query-based) |
|---|---|
| `axle_cli::pipeline` (`emit::compile_emit_with_opts` / `workspace::compile_workspace_emit`) | `db.query::<FinalBinaryQ>(target)` ; sources injectées via `db.set_input::<SourceFileQ>` |
| `tokenize_with_source(source, source_id)` | `db.query::<TokenizeQ>(TokenizeKey(src_id))` |
| `axle_parser::parse(tokens)` | `db.query::<ParseModuleQ>(ParseModuleKey(src_id))` |
| `axle_sema::analyze_with_opts(&program, opts)` | `db.set_input::<AnalyzeOptionsQ>(opts); db.query::<FinalHirProgramQ>(ws_id)` |
| `SemaPipeline::run_recovering` (`hir_builder/pipeline/orchestrate.rs`), l'orchestrateur de phases | dep-graph des queries (l'ordre est porté par la chaîne de deps) |
| `passes::preregister_ids` / `_signatures` / `lower_decls` | `ModuleDeclIndexQ` + `WorkspaceDefMapQ` + `FunctionSignatureQ` + `HirItemQ` |
| `hir_passes::transforms_schedule::run_pre_check` | `TransformPreQ` mémoïsé par fn |
| `hir_checks::ownership` (etc.) | `CheckOwnershipQ` mémoïsé par fn |
| `hir_passes::transforms_schedule::run_post_check` | `TransformPostQ` mémoïsé par fn |
| `hir_analyses::may_throw::compute(&mut program)` | `MayThrowSetQ(ws_id)` |
| `hir_analyses::purity::run` (etc.) | `AnalyzePurityQ(def_path)` |
| `axle_codegen::Compiler::compile_hir_to_binary(&hir, &out)` | `db.query::<FinalBinaryQ>(key)` |
| `ProgramCodegen::compile` 3-pass | `LlvmTypeLayoutQ` + `LlvmFnSignatureQ` + `LlvmFnBitcodeQ` + `ModuleAssemblyQ` |
| `LSP::analyze_once(source, path)` | `db.set_input::<SourceFileQ>(src_id, bytes); db.query::<FinalHirProgramQ>` |
| `LSP::last_good_analysis` fallback | retiré (cache du Db tient le dernier état vert) |
| `OnceLock CELL` pour stdlib_metadata | `db.input::<StdlibMetadataQ>()` |
| `SourceMap::new()` créée/jetée à chaque appel | `db.source_map` partagée |

### 8.9 Glossaire

| Terme | Définition |
|---|---|
| **Query** | Fonction pure mémoïsée `Q::compute(Key, &Db) -> Output`. |
| **Db** | Container portant le cache, les inputs, le runtime per-thread. |
| **Input** | Donnée canonique posée par l'extérieur (source bytes, options) via `db.set_input`. Pas calculée. |
| **DepEdge** | Une arête `(query, key, fingerprint_at_call)` enregistrée pendant un compute. |
| **Fingerprint** | Hash 128 bits ahash d'un output ou d'un input. |
| **Generation** | Compteur monotone bumpé à chaque `set_input`. Sert de quick-check "déjà revalidé ce tick ?". |
| **Red/Green** | Algorithme rustc : une entrée est verte si ses deps n'ont pas changé en valeur (même output_fingerprint), rouge sinon. Précision : recompute possible avec output identique → entrée verte sans propagation. |
| **DefPath** | Identifiant stable cross-edit d'un item HIR (`"module::name"`). |
| **StableHash** | Trait dérivé qui ignore explicitement Span et NodeId pour produire un hash cross-build invariant. |
| **CompilerVersion** | Fingerprint global = `version + git_sha + stdlib_blob_hash + runtime_blob_hash + schema_versions`. Stamp de tout cache disque. |
| **Workspace** | Ensemble de modules compilés ensemble. Mono-fichier = workspace à un module. |

---

## Conclusion

Le compilateur Axle est, **par chance** structurellement, déjà très proche d'un design query-friendly :

- Les analyses sont déjà factorisées en passes nommées et **ordonnées par une table** (`hir_analyses/schedule.rs`, exécutée par `axle_sema_kernel::pass::Pipeline`).
- Le contrat sema↔codegen est strict (« sema décide, codegen transcrit »), donc cacher du HIR enrichi donne du LLVM IR déterministe.
- Les dispatch HIR sont exhaustifs : un changement de variant casse à la compile, évitant les drifts silencieux entre sema cache et codegen.
- Les errors sortent déjà déterministiquement.

Les **blockers réels** restants sont **9 sur 12** (B-10 est levé — le workspace multi-crate existe ; B-12 est du confort ; B-11 est trivial). Les plus invasifs : B-02 (split LowerCtx) et B-05 (codegen function-isolated emission). Le reste est mécanique.

La **stratégie ordonnée** propose 10 étapes, chacune **mergeable et testable indépendamment**, qui découplent la valeur livrée (déjà 30-40 % de speedup à l'étape 2 sur file-level) du risque (le gros code-shuffle codegen est en étape 7).

**Recommandation finale** : commencer par B-01 + B-12 + B-08 en parallèle (3 PRs courts mécaniques), puis enchaîner étape 0 → 1 → 2 pour livrer un premier gain visible utilisateur sous 2-3 semaines de travail focused. Les étapes 3-7 démultiplient ensuite l'ampleur du gain. Étape 10 (LSP) consolide stratégiquement le partage du runtime entre CLI et LSP — c'est *le* gain architectural à long terme (zéro drift LSP↔compilateur, le LSP devient un caller du même `Db` que le CLI).
