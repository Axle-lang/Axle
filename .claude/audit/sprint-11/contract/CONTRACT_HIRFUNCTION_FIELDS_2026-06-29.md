# Contrat sema↔codegen — Champs HirFunction

**Date:** 2026-06-29
**Lens:** CONTRACT pour les champs d'analyse de `HirFunction`. sema stampe des faits par-fonction (`may_throw`, `uses_arena`, `ctor_inits_all`, `effective_return_type`, `inline_hint`, `fp_mode`, `link_name`) ; codegen les lit pour façonner la déclaration, les attributs, le prologue/épilogue, la politique de retour, et l'inlining. On audite que chaque champ a un conscommateur codegen qui le **lit** (pas une re-dérivation), que les défauts sont sûrs quand une passe ne tourne pas (p.ex. `for_lsp`), et qu'aucun champ n'est silencieusement ignoré. CONSOLIDATION — aucune édition, aucune feature, le contrat de test reste intact.

---

## Résumé

Le contrat « sema decides, codegen reads » tient pour les 7 champs nommés par la lens : chacun a un producteur identifié et au moins un point de lecture côté codegen, et tous les défauts sont conservateurs **par construction** parce que codegen ne s'exécute jamais sur un programme dont `self.errors` n'est pas vide (`run_recovering`, `orchestrate.rs:199-204`), or `run_analyses()` (donc `hir_analyses::run_all`) ne tourne **que** dans cette même branche `errors.is_empty()`. La voie LSP (`for_lsp`) accepte un HIR sans stamps tardifs mais n'appelle jamais codegen (`orchestrate.rs:131-137`) — la sûreté des défauts est donc structurelle, pas accidentelle.

Trois observations méritent attention :

1. **`may_throw` (le champ) n'a AUCUN lecteur codegen.** Le consommateur opérationnel (`callee_may_throw` → `may_throw_for`) lit le `HashSet<FunctionId>` parallèle `HirProgram::may_throw`, jamais le `bool` par-fonction. Le champ « feeds only the HIR debug dump » (aveu explicite dans `may_throw.rs:160-165`). La lens présume que codegen lit le champ : c'est faux — il lit le set. Double représentation, atténuée par un écrivain unique en lockstep. (S3)

2. **`effective_return_type` a deux voies de lecture asymétriques.** `return_policy::effective_return_type` (lu par `declare.rs:21` et `emit_body.rs:140`) **re-dérive** via `promote_main_signature()` quand le champ est au défaut `Unit` ; `exit.rs:235`/`zero_for_promoted_return` lisent le champ brut **sans** fallback. En production les deux voient la valeur stampée (cohérent), mais le fallback est un canal de re-dérivation côté codegen (délègue au promoteur canonique HIR, donc pas une ré-implémentation — frontière CONV-001). (S3/S4)

3. **`ctor_inits_all` n'est jamais lu directement par codegen** — son seul consommateur codegen-pertinent est une autre passe sema (`zero_init`) qui le projette dans `HirProgram::requires_zero_init`. Indirection à deux sauts avec dépendance d'ordre (`zero_init` doit tourner après `ctor_init`, garanti `mod.rs:102-108`). (S4)

Aucun S1/S2 : pas de miscompile ni de trou de mémoire détecté. Les « mirrors » dans `EmitState` (`current_fn_uses_arena`, `current_fp_mode`) sont des scalaires par-fonction (pas des `HashMap` dupliquant un champ `HirLocal`/`HirParameter`), donc hors champ de CONV-004 — conformes.

---

## Matrice de couverture

| Champ HirFunction | Producteur (passe sema) | Consommateur codegen (lecture) | Défaut | Sûr si passe absente ? |
|---|---|---|---|---|
| `may_throw: bool` | `may_throw::compute` → `f.may_throw = set.contains(id)` (`may_throw.rs:166-168`) | **AUCUN** — codegen lit le `HashSet` `HirProgram::may_throw` via `callee_may_throw`→`may_throw_for` (`program_codegen.rs:249-251`, `declare.rs:209`, `calls.rs:149`, `heap.rs:251`) | `false` | ✅ (set vide ⇒ `may_throw_for` retombe sur `true` pessimiste, voir queries.rs:74) |
| `uses_arena: bool` | `arena_usage::compute` (`arena_usage.rs:22-30`) | snapshot `current_fn_uses_arena` (`emit_body.rs:81`) lu par `emit_arena_reset_if_used` (`arena_reset.rs:45`) | `false` | ✅ (false ⇒ pas de reset ; over-approx safe) |
| `ctor_inits_all: bool` | `ctor_init::run` (`mod.rs:102`) | **indirect** — lu par sema `zero_init::run` → `HirProgram::requires_zero_init` ; codegen lit la *map* dans `alloc/heap.rs:201` (commentaire :11) | `false` | ✅ (clé absente ⇒ `requires_zero_init` conservateur `true` = memset) |
| `effective_return_type: HirType` | `main_signature::run`→`promote_main_signature` (`main_signature.rs:14-18`) | `return_policy::effective_return_type` (lu `declare.rs:21`, `emit_body.rs:140`) **+ fallback re-dérivant** ; `exit.rs:235`, `zero_for_promoted_return` (champ brut) | clone de `return_type` (via fallback) | ✅ (fallback rebuild local pour fixtures ; prod stampé) |
| `inline_hint: InlineHint` | `inline_decision::run` (`mod.rs:154`) | `Always`→`inline_hint::apply_if_trivial` (`declare.rs:48`) ; `Hint`→`fn_attrs::apply` (`declare.rs:52`) ; `None`→no-op | `None` | ✅ (None ⇒ aucun attribut, LLVM décide) |
| `fp_mode: FpMode` | **aucune passe `run_all`** — fait source (annotation parse-side, non-implémentée ; toujours `Contract` aujourd'hui, function.rs:22-24) | snapshot `current_fp_mode` (`emit_body.rs:65`) lu par `fast_math::apply_*` (`ops/arith.rs:141,320`, `cmp.rs:114`, `ops/mod.rs:178`) | `Contract` | ✅ (Contract = fma-only, pas de relaxation observable) |
| `link_name: Option<String>` | builder AST→HIR (`@link_name`) ; `intrinsic_lowering` le **lit** (producteur de `intrinsic`) | `declare.rs:45` `f.link_name.as_deref().unwrap_or(&f.name)` (nom du symbole LLVM) | `None` | ✅ (None ⇒ mangling standard) |

### Champs d'analyse hors-lens (complétude — même contrat)

| Champ | Producteur | Consommateur codegen | Sûr ? |
|---|---|---|---|
| `returns_owned_string: bool` | `returns_owned_string::compute` (orchestrate.rs:164) | lu par sema (`ffi_string_ownership`, `materialize_temps`), pas codegen direct | ✅ défaut `false` non-owning |
| `tail_expr_returns: bool` | `tail_expr::run` (mod.rs:141, après `main_signature`) | `lower_body` (`emit_body.rs:189`) | ✅ défaut `false` ⇒ fall-through |
| `intrinsic: Option<IntrinsicLowering>` | `intrinsic_lowering::run` (mod.rs:179) | call-lowerer (`ops/float_intrinsic.rs`) | ✅ défaut `None` |
| `async_frame: Option<TypeId>` | `lower_async` (orchestrate.rs:200) | dispatch « body IS a machine » | ✅ défaut `None` |
| `async_owned_string_fields: Vec<u32>` | async lowering | frame destructor codegen | ✅ vide |
| `is_template_body: bool` | `template_body::run` (mod.rs:172) | skip body emission pass 3 | ✅ défaut `false` |
| `carried_body: bool` | `stdlib_class::generic_template` | gate des transforms mutants | ✅ défaut `false`, `#[serde(default)]` |

---

## Findings

### F1 — `HirFunction::may_throw` (le champ bool) n'a aucun consommateur codegen (S3)
`may_throw.rs:160-168` écrit le champ par-fonction **et** le `HashSet` `HirProgram::may_throw` dans la même boucle (écrivain unique), mais le commentaire est explicite : « The `HashSet` is the table every operational consumer reads (codegen's `callee_may_throw` / `call_effects`); the per-function `bool` feeds only the HIR debug dump. » Vérifié par grep : aucun accès `.may_throw` sur un `HirFunction` côté codegen — seules deux mentions, toutes deux en **commentaire** (`declare.rs:197`, `heap.rs:221`). Le consommateur réel est `callee_may_throw` (`program_codegen.rs:249`) → `hir.may_throw_for(fid)` → le set.

La lens pose comme prémisse « codegen reads [`may_throw`] to shape ... attributes » ; opérationnellement c'est le **set** qui est lu, pas le champ. Le champ est un miroir de confort pour le dump HIR. Risque réel faible (un seul écrivain garantit le lockstep), mais c'est un canal de drift latent : tout futur écrivain qui toucherait le set sans le champ (ou inversement) ferait mentir le dump — et un lecteur naïf qui croirait le champ canonique (comme le suggère la doc-comment du champ, function.rs:216-229, qui dit « a reader can use either representation ») se tromperait sur le contrat opérationnel.
**Reco (hors-scope édition) :** soit supprimer le champ et router le dump via `may_throw_for`, soit clarifier la doc-comment du champ pour dire « non lu par codegen ; le set est la SSOT opérationnelle ». Pas de changement de comportement.

### F2 — `effective_return_type` : voie de lecture avec re-dérivation vs voie brute (S3/S4)
`return_policy::effective_return_type` (`return_policy.rs:23-35`) : quand `f.effective_return_type == Unit` ET (`return_type != Unit` OU `name == main`), il `clone()` la fn et appelle `promote_main_signature()` — une **re-dérivation côté codegen**. C'est borderline CONV-001 : le code délègue au promoteur canonique porté par `HirFunction` (pas une ré-implémentation locale de la règle), et la doc défend le motif (« fixtures de test contournent `main_signature::run` »). En production le champ est toujours stampé, donc le fallback est mort.

Asymétrie : `exit.rs:235` et `zero_for_promoted_return` (`exit.rs:228-243`) lisent `f.effective_return_type` **brut**, sans fallback. Si jamais un chemin de prod atteignait codegen avec le champ au défaut `Unit` (impossible aujourd'hui vu F-structurel, mais c'est l'hypothèse qui maintient la cohérence), `declare.rs` promouverait et `exit.rs` non → signature `i32` déclarée mais `ret void` émis = IR malformée. Le garde-fou est entièrement « le champ est toujours stampé en prod ». C'est sain mais fragile à documenter.
**Reco :** noter que les deux voies dépendent de l'invariant « `main_signature::run` a tourné » ; envisager de router `exit.rs` par le même helper `effective_return_type` pour une voie unique.

### F3 — `ctor_inits_all` consommé seulement transitivement (S4)
Aucun lecteur codegen direct du champ ; `zero_init::run` (`mod.rs:107`, après `ctor_init`) le combine dans `HirProgram::requires_zero_init: HashMap<TypeId,bool>`, et c'est cette map que `alloc/heap.rs:201` lit (clé absente ⇒ `true` conservateur = memset émis). C'est l'indirection voulue (un fait per-*type* dérivé d'un fait per-*fonction*), correctement ordonnée. Trou potentiel : la lens demande « chaque champ a un consommateur codegen qui le lit » — ici le consommateur est une passe sema, pas codegen. À documenter comme « consommation indirecte via `zero_init` → `requires_zero_init` », sinon un auditeur conclurait à un champ orphelin.

### F4 — `fp_mode` : champ sans producteur d'analyse actif (S4)
`fp_mode` n'est dans aucune passe de `run_all` — c'est un fait source censé venir des annotations `@fast`/`@strict`, **non implémentées** (function.rs:22-24 : « will drive `Fast`/`Strict` in a follow-up »). Aujourd'hui toute fonction porte `Contract` par défaut, et codegen lit fidèlement le snapshot `current_fp_mode`. Donc le consommateur est correct et le défaut est sûr (`Contract` = fma sans relaxation observable), mais la voie d'écriture est vide : le champ est de facto une constante. Pas un bug ; à surveiller quand les annotations atterriront (le snapshot dans `EmitState` devra alors être validé contre les fonctions inline — cf. F6).

### F5 — `inline_hint` : match éclaté sur deux fichiers sans garde d'exhaustivité (S4)
La projection des 3 variants `InlineHint` est répartie : `Always`→`inline_hint::apply_if_trivial` (`declare.rs:48`), `Hint`→`fn_attrs::apply` (`declare.rs:52`), `None`→implicite. Les deux appels sont bien présents dans `declare`, donc couverture complète aujourd'hui. Mais aucun `match` exhaustif unique ne garde l'ensemble : si un 4e variant était ajouté à `InlineHint`, ni `apply_if_trivial` ni `fn_attrs::apply` ne casseraient la compilation (ce sont des `matches!(...)`, pas des `match` exhaustifs) — le nouveau variant perdrait silencieusement son attribut. Contraste avec la garantie d'exhaustivité des dispatchers HIR (CONV-003). Risque très faible (enum à 3 variants stable).

### F6 — `EmitState` snapshots scalaires : conformes CONV-004 (info, pas un finding)
`current_fn_uses_arena` (`emit_body.rs:81`), `current_fp_mode` (`emit_body.rs:65`), `current_fn_id`, `current_fn_is_program_entry` sont des **scalaires** par-fonction réinitialisés à chaque corps (`EmitState::default()` via `EmitFnCtx`). CONV-004 interdit les `HashMap`/`HashSet` dans `EmitState` qui dupliquent un champ `HirLocal`/`HirParameter` — un `bool`/`enum` snapshot d'un champ `HirFunction` n'est pas visé (le commentaire `emit_body.rs:77-81` le justifie : éviter de déréférencer `cg.hir.functions[i]` à chaque exit). Conforme. À ne pas confondre avec un mirror.

---

## Canaux de drift

| # | Canal | Mécanisme | Gravité | Atténuation actuelle |
|---|---|---|---|---|
| D1 | `may_throw` champ ↔ `HirProgram::may_throw` set | deux représentations du même fait, écrites dans la même boucle | S3 | écrivain unique (`may_throw.rs:166-169`) ; le champ n'est lu nulle part en codegen ⇒ une désync ne miscompile pas, elle ne salit que le dump |
| D2 | `effective_return_type` : `return_policy` (fallback re-dérivant) ↔ `exit.rs` (champ brut) | deux lecteurs, un seul a le fallback | S3 | invariant prod « champ toujours stampé » ; fallback mort hors fixtures |
| D3 | `ctor_inits_all` → `zero_init` → `requires_zero_init` | dérivation à deux sauts inter-passes | S4 | ordre garanti (`mod.rs:102` avant `:107`) ; clé absente ⇒ memset conservateur |
| D4 | `fp_mode` source ↔ snapshot `current_fp_mode` | fait source non-stampé par analyse, copié dans EmitState | S4 | aujourd'hui constante `Contract` ; deviendra réel quand `@fast`/`@strict` atterrissent |
| D5 | défauts conservateurs vs « passe non exécutée » | tous les défauts sûrs supposent que codegen ne tourne jamais sur HIR pré-analyse | (structurel) | `run_analyses` et codegen tous deux gardés par `errors.is_empty()` ; `for_lsp` n'appelle pas codegen. `assert_analyses_ran` (debug) attrape une passe sautée |

---

## Synthèse priorisée

- **S1 (miscompile/mémoire) :** aucun. Les 7 champs ont un consommateur effectif, et les défauts sont sûrs par construction (gate `errors.is_empty()` + `assert_analyses_ran` en debug).
- **S2 (trou de contrat) :** aucun strict. Le plus proche est D2 (asymétrie `effective_return_type`), neutralisé par l'invariant prod « champ stampé » — à promouvoir en doc explicite plutôt qu'en hypothèse implicite.
- **S3 (dette) :**
  - **F1/D1** — `may_throw` champ orphelin côté codegen ; la doc-comment du champ (function.rs:216-229) suggère à tort qu'il est lisible « either representation ». Clarifier ou supprimer le champ.
  - **F2/D2** — unifier les deux voies de lecture `effective_return_type` (router `exit.rs` par le helper `return_policy::effective_return_type`) ou documenter l'invariant partagé.
- **S4 (idiome) :**
  - **F3** — documenter `ctor_inits_all` comme « consommé indirectement via `zero_init`→`requires_zero_init` » (sinon faux positif d'audit « champ non lu »).
  - **F4** — `fp_mode` champ sans écriture active ; revalider le snapshot quand les annotations FP atterriront.
  - **F5** — `InlineHint` projeté par deux `matches!` sans garde d'exhaustivité ; un futur variant perdrait son attribut silencieusement.

**Verdict :** le contrat « sema decides, codegen reads » est respecté pour les champs d'analyse de `HirFunction`. Les frictions sont documentaires/structurelles, pas des bugs : un champ (`may_throw`) doublé par un set qui est la vraie SSOT, une voie de retour avec fallback de fixtures, et deux dérivations indirectes correctement ordonnées. Priorité de consolidation : F1 (clarifier le statut du champ `may_throw`) puis F2 (voie unique pour `effective_return_type`).
