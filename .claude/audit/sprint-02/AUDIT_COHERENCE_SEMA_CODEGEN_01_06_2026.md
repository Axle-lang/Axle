# Audit d'architecture et de cohérence — `axle_sema` / `axle_codegen`

> **RÉCONCILIATION 2026-06-08.** Vérifié contre le code courant :
> - **I-06** (`.ok_or_else(|| internal_err(...))` ×86) → **RÉSOLU** : 0 occurrence aujourd'hui.
> - **I-09** (`let _ =` ×121) → **RÉSOLU** : ~1 occurrence aujourd'hui.
> - Donc **CONV-041 / CONV-042** (et leurs watchdogs `check_no_discarded_result.sh`)
>   sont **caducs** sur l'état actuel — retirés de la charte ci-dessous.
> - **I-07 / I-08 / I-11 → RÉSOLU (2026-06-08).** I-07 : `Bool`/`Char`/`Null` routent
>   désormais vers `expr::leaves::literals::lower_{bool,char,null}` (dispatcher = routeur pur).
>   I-08 : `lower_string_free`/`lower_mutex_destroy`/`lower_stack_dtor` déplacés dans
>   `hir_codegen/stmt/cleanup.rs` (le dispatcher stmt n'émet plus d'IR). I-11 :
>   `check_no_manual_full_hir_walk.sh` + `check_no_raw_ptr_outside_unsafe.sh` ajoutés à la
>   table §11 de `CONVENTIONS.md`, déclarée liste faisant foi ; `CLAUDE.md` pointe dessus
>   au lieu d'un sous-ensemble figé.
> - **Reste ouvert** : I-01..I-05 (3 mécanismes d'ordonnancement de passes → un registre
>   `HirPass` unique, `compute` vs `run`, transforms interleavés, maintenance triple des
>   analyses, `RuntimeCall` non universel) — le gros refactor d'architecture, suivi en
>   `remaining.md` §0.1 + §15. CONV-037..045 restent à insérer dans CONVENTIONS.md avec ce refactor.
> Les entrées RÉSOLU (I-06/I-09) sont marquées caduques dans le catalogue §3.

> **Nature de la mission.** Audit d'architecture et de convergence. Pas une
> chasse aux bugs, pas un refactor opportuniste, aucune feature. L'objectif
> est qu'**une seule** manière canonique survive par préoccupation, et que
> l'architecture qui en découle soit lisible d'un coup d'œil.
>
> **Méthode.** Cartographie d'abord (code réel, pas les intentions), jugement
> ensuite. Les 23 watchdogs `tools/check_*.sh` ont été exécutés ; toute la
> codebase `axle_sema` / `axle_codegen` / `axle_hir` et l'intégralité de
> `.claude/docs` + `.claude/rules` ont été lues avant la moindre conclusion.

---

## 0. Constat préliminaire décisif : le socle mécanique est sain

Avant de diagnostiquer quoi que ce soit, le fait le plus important de tout
l'audit :

```
$ for s in tools/check_*.sh; do bash "$s"; done
PASS  check_file_lengths.sh              PASS  check_no_inline_threshold.sh
PASS  check_layers.sh                    PASS  check_no_kind_match_outside_dispatcher.sh
PASS  check_no_debug_format_in_diag.sh   PASS  check_no_manual_full_hir_walk.sh
PASS  check_no_dummy_span.sh             PASS  check_no_panic_family.sh
PASS  check_no_format_in_diag.sh         PASS  check_no_state_mirror_in_emit_state.sh
PASS  check_no_handwritten_hir_function_literal.sh  PASS  check_no_temporal_marker.sh
PASS  check_no_hir_stmt_walk_wildcard.sh PASS  check_no_typeid_zero.sh
PASS  check_no_hir_visit_in_codegen.sh   PASS  check_no_unwrap.sh
PASS  check_no_hir_walker_in_codegen.sh  PASS  check_static_fn_dispatch.sh
PASS  check_no_inline_abi_symbol.sh      PASS  check_unsupported_in_codegen.sh
PASS  check_no_inline_ll_label.sh
```

**Les 23 watchdogs passent.** Tout ce que la codebase a déjà décidé de
verrouiller mécaniquement (CONV-001 à CONV-036, les règles *hard*) est
respecté. Concrètement :

- la séparation des couches L1→L4 et la règle R-06 « codegen ne dépend que de
  `axle_common` + `axle_hir` » sont propres ;
- la *single source of truth* est tenue pour les symboles ABI
  (`axle_common::abi`), les labels LLVM (`axle_codegen::labels`), les seuils
  (`axle_common::limits`) et les messages de diagnostic ;
- les dispatchers `HirExprKind` / `HirStmtKind` sont **exhaustifs**, sans bras
  `_` ;
- `EmitState` ne ré-introduit aucun miroir d'un fait déjà estampillé sur le
  HIR (CONV-004) ;
- aucun `panic!` / `unwrap()` / `Span::dummy()` / `TypeId(0)` en production.

**Conséquence méthodologique.** Les incohérences que vous soupçonnez n'existent
**pas** dans la couche mécanique. Elles vivent **exclusivement** dans :

1. les règles *soft* (jugement, non grep-ables — celles « enforced by reviewer »
   ou « enforced socially ») ;
2. les zones qu'**aucune** règle ne couvre encore.

C'est une bonne nouvelle : l'écart entre l'état actuel et la cible est petit,
précis, et entièrement traitable par consolidation — sans rien casser des
tests, sans feature.

---

## 1. Synthèse de l'état de cohérence

### 1.1 Ce qui est déjà cohérent — le socle à préserver

| Préoccupation | Manière canonique en place | Verrou |
|---|---|---|
| Parcours d'arbre HIR | 3 traits **non recouvrants** : `HirVisit` (lecture), `HirVisitMut` (mutation en place, longueur fixe), `HirStmtRewrite` (réécriture de liste, peut croître/rétrécir). 43 passes sema les utilisent. | `check_no_manual_full_hir_walk.sh` + exhaustivité compilateur |
| Routage expr/stmt | dispatcher exhaustif unique par catégorie | exhaustivité Rust |
| Symboles ABI / labels / seuils / messages | une seule maison par catégorie | 4 watchdogs |
| Contrat « sema décide, codegen lit » | facts estampillés sur le HIR, lus en codegen | `check_no_hir_*` |
| État codegen | `ProgramCodegen` → `ModuleCg` / `EmitState` (scindé `bindings`/`scopes`/`caches`), table de fonctions *write-once* + `freeze()` | `assert!` + watchdog miroir |
| Diagnostics sema | macro `def_error!` (110 usages) + 26 factories manuelles assumées | reviewer |
| Nommage `lower_*` / `emit_*` | suivi sans exception (0 violation constatée) | *aucun* (social) |

Ce socle est de très bonne facture. **La cible ne le modifie pas ; elle le
complète.**

### 1.2 Où ça diverge — trois axes, un même symptôme

Le symptôme unique : **plusieurs idiomes coexistent pour une même tâche**, et
ils survivent parce qu'aucun watchdog ne les départage. Trois axes :

**Axe A — l'ordonnancement des passes HIR a *trois* mécanismes.** La même tâche
(« exécuter une liste ordonnée de passes sur le `HirProgram` ») est résolue de
trois façons structurellement différentes selon le groupe de passes :

| Groupe | Fichier | Mécanisme | Robustesse |
|---|---|---|---|
| Checks bloquants | `hir_builder/pipeline/checks_run.rs` | trait `HirCheck` + registre `Vec<Box<dyn>>` + `requires()` + `assert_topological` (debug) | **forte** (déclaratif, ordre vérifié) |
| Transforms | `hir_passes/pipeline.rs` | struct de booléens `TransformsToggle` + deux fn `run_pre_check`/`run_post_check` enchaînant des `if t.flag { … }` | faible (ordre implicite, aucune arête, aucun assert) |
| Analyses | `hir_analyses/mod.rs::run_all` | fonction écrite à la main, paires `pass::compute(p); p.analyses_run.x = true;` | la plus faible (flip manuel × 17, édition de 3 fichiers par ajout) |

Le pire : un même *type* de chose — une passe qui réécrit le HIR — est
ordonnancé tantôt par le mécanisme A (la plupart des transforms), tantôt par le
mécanisme B (`refcount_balance`, `drop_insertion`, `return_widening` vivent dans
le `CheckRegistry`). Le critère de répartition (« est-ce interleavé avec les
checks ? ») n'est pas une frontière de responsabilité, c'est un accident
d'historique d'implémentation.

**Pourquoi c'est un risque en production.** Votre objectif déclaré est que
« l'optimisation du HIR avant LLVM soit simple ». Or ajouter une analyse exige
aujourd'hui d'éditer **trois** endroits qui doivent rester synchronisés à la
main (`run_all`, le struct `axle_hir::program::AnalysesRun`, et l'assertion
`assert_analyses_ran` — 17 champs, 17 flips, 17 `assert!`). Un flip oublié ou
recopié sur la mauvaise ligne est exactement la classe de bug que le mécanisme B
rend impossible. Trois mécanismes = trois profils de sûreté = trois endroits où
un mainteneur doit ré-apprendre « comment on ajoute une passe ici ».

**Axe B — le point d'entrée d'une passe a *cinq* orthographes.** Pour le même
rôle (la fonction qu'on appelle pour lancer une passe) :

```
check               → tous les checks (cohérent en interne)
run                 → la plupart des transforms + 11 analyses
compute             → 6 analyses (may_throw, tail_call, purity, termination,
                                   arena_usage, ffi_string_ownership, loop_arena_scope)
fold_program        → const_fold
promote_stack_...   → escape
```

Signatures identiques (`fn(program: &mut HirProgram)`), noms arbitrairement
différents. `run` vs `compute` au sein du **même** groupe d'analyses, sans
aucune règle qui les distingue, est le cas d'école de « N variantes pour le même
besoin ».

**Axe C — les helpers canoniques ne sont pas universels.** Le builder
`RuntimeCall` (31 sites) existe précisément pour factoriser « déclarer-ou-trouver
le symbole runtime, puis l'appeler ». Pourtant plusieurs appels runtime
continuent de dérouler le geste manuel `declare_runtime_fn(sym, ty)` +
`builder.build_call(...)` + `call_site_basic` + `ok_or_else` (allocateurs de
tableau `calloc`/`malloc`/`huge_*`, `spawn`/`thunk` `raw_alloc`/`raw_free`,
arena slow-path). L'ancien pattern survit *à côté* du nouveau. Et la chaîne
`.ok_or_else(|| internal_err(...))` apparaît **86 fois** en codegen.

Ces trois axes, plus quelques points mineurs (littéraux inlinés dans le
dispatcher, helpers d'émission logés dans le dispatcher stmt, `let _ =` ×121
sans garde-fou, et la convention `lower_/emit_` sans watchdog), constituent la
**totalité** des incohérences. Le reste du document les tranche.

---

## 2. La charte — les normes du projet (cœur du livrable)

### 2.0 Principe fondateur : **amender** `CONVENTIONS.md`, ne pas la dupliquer

> **N0 — Il existe déjà une source unique de vérité ; on ne crée pas la
> deuxième.**

`/.claude/rules/CONVENTIONS.md` est *déjà* la constitution du projet (CONV-001 …
CONV-036), bien construite et intégralement appliquée. Produire ici une charte
parallèle et indépendante serait commettre, à l'échelle de la gouvernance,
exactement l'incohérence que cet audit combat : deux documents normatifs
concurrents.

**Décision tranchée.** Les normes ci-dessous (N1 … N9) sont rédigées comme des
**amendements** à `CONVENTIONS.md`, à insérer sous les identifiants stables
**CONV-037 … CONV-045**, chacune avec son watchdog dès qu'elle est grep-able. La
charte « source unique » reste `CONVENTIONS.md` augmenté ; ce rapport en est le
texte d'amendement, pas un concurrent.

Chaque norme suit le format de la constitution existante : **Règle / Pourquoi /
✅ / ❌ / Enforcement.**

---

### 2.1 — N1 (CONV-037) : un **seul** ordonnanceur de passes HIR

**Règle.** Toute passe HIR — check, transform *ou* analyse — est ordonnancée par
**un** mécanisme unique : un trait `HirPass` et un registre déclaratif, sur le
modèle exact de l'actuel `CheckRegistry`. Le trait porte `id()`, `phase()`,
`run(&mut PassRun)`, `requires() -> &[PassId]`, `should_run(flags)`. Le driver
exécute le registre **dans l'ordre déclaré**, vérifie en debug que cet ordre est
une linéarisation valide des `requires()`, et — pour les passes de type
*analyse* — **flippe automatiquement** le bit `analyses_run` correspondant à
partir de `id()`. Les anciens `TransformsToggle`/`run_pre_check`/`run_post_check`
et `run_all` sont supprimés (pas mis en sommeil : supprimés).

**Pourquoi.** Trois mécanismes pour une seule tâche, c'est trois grammaires à
apprendre, trois profils de sûreté, et la maintenance en triple exemplaire du
couple analyse↔bit↔assert. Unifier sur le mécanisme le plus robuste (le seul des
trois qui vérifie son ordre et ne peut pas « oublier une étape ») rend l'ajout
d'une passe — donc l'optimisation du HIR, votre objectif — **trivial et
sûr** : on écrit un struct, on l'insère à sa place dans le registre, le reste
est mécanique. C'est l'inverse exact des 3 fichiers à éditer à la main
aujourd'hui pour une analyse.

**Forme canonique.**

```rust
pub(crate) enum PassPhase { PreCheck, Check, PostCheck, Analysis }

pub(crate) trait HirPass {
    fn id(&self) -> PassId;
    fn phase(&self) -> PassPhase;
    fn run(&self, run: &mut PassRun<'_>);          // PassRun = { program, errors, flags }
    fn requires(&self) -> &'static [PassId] { &[] }
    fn should_run(&self, _f: &PassFlags) -> bool { true }
}
```

- Le découpage **pre-check / check / post-check / analysis** devient une donnée
  (`phase()`), plus une frontière de *fichier*. La raison d'ordre (« l'inliner
  doit suivre les walkers de sûreté ») est encodée par les `requires()` +
  l'ordre du registre, exactement comme `RefcountBalance.requires() ==
  [Ownership]` aujourd'hui.
- Les transforms interleavés (`refcount_balance`, `drop_insertion`,
  `return_widening`) ne sont plus un cas spécial : ce sont des passes de phase
  `Check` posées entre deux checks, avec leurs `requires()`. Plus de « certains
  transforms vivent dans le check-registry et d'autres non ».
- Le bit `analyses_run` est posé par le driver : `if pass.phase() == Analysis {
  run.program.mark_ran(pass.id()) }`. Le triple `run_all`/struct/assert disparaît
  au profit d'**un** mapping `PassId → bit`. (Le struct `AnalysesRun` peut rester
  pour le typage, mais il n'est plus flippé à la main.)

**✅** `hir_builder/pipeline/checks_run.rs` est déjà la cible : on la généralise
en `pipeline/passes.rs` et on y migre transforms et analyses.
**❌** un nouveau pass ajouté via un `bool` dans un struct de toggles, ou via une
paire `pass::compute(p); p.analyses_run.x = true;`.

**Enforcement.** Nouveau watchdog `check_single_pass_registry.sh` : interdit en
`axle_sema` (a) toute déclaration de `*Toggle` portant des champs `bool` de
passe, (b) toute écriture `program.analyses_run.<x> = true` hors du driver de
registre. + reviewer pour la qualité des `requires()`.

---

### 2.2 — N2 (CONV-038) : un **seul** nom de point d'entrée de passe

**Règle.** Le point d'entrée d'une passe s'appelle **`run`**, point. Le driver
de registre appelle `pass.run(run_ctx)`. Les noms `compute`, `fold_program`,
`promote_stack_allocations`, `check` (en tant que nom de fonction libre de passe)
sont proscrits comme *entrée* de passe : ils deviennent au mieux des helpers
internes privés. Les checks gardent la sémantique « pousse des erreurs », mais
leur entrée s'appelle aussi `run` une fois adaptés au trait `HirPass`.

**Pourquoi.** Cinq orthographes pour un rôle unique, c'est cinq fois où le
lecteur doit deviner « est-ce l'entrée de cette passe ? ». Un nom unique rend le
registre lisible comme une table (`Box::new(Purity)`, `Box::new(ConstFold)`, …)
et supprime la question.

**✅** `purity::run`, `const_fold::run`, `escape::run` (l'enchaînement
arena→stack devient un détail interne de `escape::run`).
**❌** `may_throw::compute`, `const_fold::fold_program`.

**Enforcement.** reviewer (le watchdog N1 garantit déjà que toute passe transite
par le trait, dont la méthode s'appelle `run`). Renommage purement mécanique,
sans impact sémantique.

---

### 2.3 — N3 (CONV-039) : **tout** appel à un symbole runtime passe par `RuntimeCall`

**Règle.** Émettre un appel à un symbole de l'ABI runtime/stdlib (`__axle_*`)
se fait **exclusivement** via le builder `RuntimeCall`. L'appel brut
`cg.mcg.builder.build_call(...)` est réservé à deux cas, et deux seulement : (1)
une fonction **utilisateur** résolue via la table `FunctionId → FunctionValue`,
(2) une **intrinsèque LLVM** (`@llvm.*`). Le couple manuel
`declare_runtime_fn(sym, ty)` + `build_call` est proscrit hors de
`RuntimeCall::build`.

**Cause racine à corriger d'abord.** Si les sites d'allocation de tableau
contournent le builder, c'est pour une raison précise et unique :
`RuntimeCall::build` **jette le `CallSiteValue`**, donc on ne peut pas y attacher
les métadonnées `align` / `dereferenceable` que ces sites exigent. La résolution
n'est donc pas « utilisez le builder » en l'air, c'est : **étendre `RuntimeCall`
pour exposer le site d'appel**, puis y router tous les appels runtime.

**Forme canonique de l'extension.**

```rust
impl RuntimeCall {
    /// Émet l'appel et rend le CallSiteValue, pour attacher des métadonnées.
    fn build_site(self, label: &str) -> Result<CallSiteValue<'ctx>, CodegenError>;
    /// Sucre : émet + applique un visiteur de métadonnées + extrait la valeur.
    fn build_with(self, label: &str,
                  meta: impl FnOnce(CallSiteValue<'ctx>)) -> Result<BasicValueEnum<'ctx>, CodegenError>;
}
```

Les sites `aggregates/array/alloc.rs` (calloc/huge_calloc/malloc/huge_alloc),
`concurrency/{spawn,thunk}.rs` (raw_alloc/raw_free/spawn) et
`alloc/arena_inline.rs` (arena_slow) deviennent alors des
`RuntimeCall::new(cg, symbol::HUGE_ALLOC, …).arg_int(size).build_with(label,
|site| { attach_alloc_align(...); attach_dereferenceable(...); })?`.

**✅** les 31 sites actuels + les ~6 sites manuels ramenés au builder.
**❌** `let f = cg.declare_runtime_fn(symbol::MALLOC, ty); let site =
cg.mcg.builder.build_call(f, …)?;` pour un symbole runtime.

**Enforcement.** Nouveau watchdog `check_runtime_call_via_builder.sh` : signale
tout `build_call` dont le callee provient d'un `declare_runtime_fn` (heuristique
grep : `declare_runtime_fn` et `build_call` à courte distance dans le même
fichier hors `call_builder.rs`).

---

### 2.4 — N4 (CONV-040) : les dispatchers sont des **routeurs purs**

**Règle.** Un dispatcher (`expr/dispatcher.rs`, `stmt/dispatcher.rs`) **route**
chaque variante vers un lowerer en module frère et **n'émet aucune IR lui-même**.
Deux corollaires :

1. **Tous** les littéraux feuilles routent vers `expr::leaves::literals::*`.
   Aujourd'hui `IntLiteral`/`FloatLiteral`/`StringLiteral` délèguent, mais
   `BoolLiteral`/`CharLiteral`/`NullLiteral` sont inlinés dans le corps du
   `match` — incohérent. On ajoute `lower_bool` / `lower_char` / `lower_null`
   dans `leaves::literals` et le dispatcher route les cinq.
2. Les trois helpers d'émission logés dans `stmt/dispatcher.rs`
   (`lower_string_free`, `lower_mutex_destroy`, `lower_stack_dtor`) migrent vers
   un module frère `stmt/cleanup.rs` ; le dispatcher stmt redevient un pur
   routeur, aligné sur le dispatcher expr (dont le `//!` affirme déjà « emits no
   IR »).

**Pourquoi.** Le dispatcher est la table de routage que tout lecteur ouvre en
premier pour comprendre « où est lowerée telle forme ». Dès qu'il émet de l'IR,
il cesse d'être une table et devient un lowerer parmi d'autres, et la promesse
de son `//!` ment. L'asymétrie expr-pur / stmt-impur est un piège pour le
prochain mainteneur.

**✅** `HirExprKind::BoolLiteral(b) => leaves::literals::lower_bool(cg, *b)`.
**❌** `HirExprKind::BoolLiteral(b) => Ok(cg.context.bool_type().const_int(*b as
u64, false).into())` dans le dispatcher.

**Enforcement.** reviewer (taille des bras de `match` du dispatcher : un bras
qui n'est pas un simple appel `module::fn(cg, …)` est suspect). Peelable plus
tard en watchdog « bras de dispatcher = appel unique ».

---

### 2.5 — N5 (CONV-041) : extraire la valeur d'un appel via **un** helper unique

**Règle.** Le motif « j'ai un `CallSiteValue`, j'en veux la `BasicValueEnum` ou
une erreur interne » a **un** point d'entrée. `RuntimeCall::build_basic` le porte
déjà pour les appels runtime ; pour tout autre site, on expose une méthode
d'extension unique `CallSiteExt::basic_value(self, &str) -> Result<…,
CodegenError>` (le `&str` nomme le site, repris dans le diagnostic interne). Les
86 occurrences de `.ok_or_else(|| internal_err(msg::…))` collées derrière
`call_site_basic(site)` convergent vers cet appel.

**Pourquoi.** 86 recopies de la même chaîne, c'est 86 endroits où la
formulation du message peut diverger et 86 endroits à éditer si la stratégie
d'erreur change. Le helper est le point unique — exactement la logique qui a déjà
produit `build_basic`, généralisée.

**✅** `let ptr = site.basic_value("malloc")?.into_pointer_value();`
**❌** `let ptr = call_site_basic(site).ok_or_else(|| internal_err(msg::X))?…`
répété site après site.

**Enforcement.** reviewer + `track_hardcoded_strings.sh` (informatif) suit la
décrue des `internal_err` au fil de la migration.

---

### 2.6 — N6 (CONV-042) : aucun rejet silencieux (`let _ =`)

**Règle.** `let _ = expr;` est interdit en production dans `axle_sema` /
`axle_codegen` dans **deux** cas distincts, traités différemment :

- **`let _ = <…>.build_call(...)` / tout `let _ =` sur un `Result`** : le
  `Result` doit être propagé par `?` ou, si l'échec est réellement impossible,
  consommé par `.expect("<invariant>")` (le message *est* l'invariant, comme
  CONV-022). Jeter le `BuilderError` silencieusement contredit la posture
  « production-grade defensive » de tout le reste du compilateur.
- **`let _ = <variable>;` (binding mort)** : la variable est supprimée, pas
  silencée. Les sites `let _ = callee_sym;`, `let _ = (v, other);`,
  `let _ = is_zero_fill;`, `let _ = HeapPtrSlot::Local(0);` sont du code mort à
  retirer (le premier trahit même un symbole calculé pour `RuntimeCall` puis
  abandonné — il disparaît avec la migration N3).

**Pourquoi.** La checklist pré-commit dit déjà « No silent errors (`let _ =`) »,
mais aucun watchdog ne l'applique — d'où 121 occurrences en sema+codegen. Une
norme sans garde-fou *est* un canal de dérive ; ici elle a déjà dérivé.

**✅** `cg.mcg.builder.build_call(f, &args, label)?;`
**❌** `let _ = cg.mcg.builder.build_call(f, &args, "");`

**Enforcement.** Nouveau watchdog `check_no_discarded_result.sh` : signale
`let _ = ` suivi d'un appel `.build` ou se terminant par `)?`-able (grep ciblé,
allowlist explicite et justifiée pour les rares effets de bord LLVM réellement
infaillibles, ex. `set_fast_math_flags`).

---

### 2.7 — N7 (CONV-043) : la convention `lower_*` / `emit_*` est **verrouillée**

**Règle.** La règle déjà documentée dans `hir_codegen/mod.rs` devient mécanique :
`lower_*` retourne une valeur LLVM threadée ; `emit_*` retourne `Result<(), …>` /
`()`. L'exception unique (handlers de `HirStmtKind` nommés `lower_<stmt>` bien
que `-> ()`, par cohérence de dispatcher) reste documentée et allowlistée.

**Pourquoi.** La convention est **déjà respectée** (0 violation constatée sur 59
`lower_*` + 66 `emit_*`) — mais son `//!` dit « enforced socially (no CI
watchdog) ». Une norme correcte et suivie qui ne tient que par la vigilance
humaine est une dette : elle dérivera au premier contributeur pressé. Convergence
= verrouiller ce qui est déjà bon, pas seulement réparer ce qui est cassé.

**✅** `fn lower_call(...) -> Result<BasicValueEnum, …>`, `fn emit_cleanup(...) ->
Result<(), …>`.
**❌** `fn emit_foo(...) -> BasicValueEnum`.

**Enforcement.** Nouveau watchdog `check_lower_emit_naming.sh` : tout
`fn emit_* … -> <non-unit, non-Result<()>>` échoue ; tout `fn lower_* … -> ()`
hors allowlist dispatcher échoue.

---

### 2.8 — N8 (CONV-044) : l'asymétrie d'erreurs sema/codegen est **assumée**

**Règle.** Deux idiomes d'erreur coexistent **par décision**, pas par accident,
et la frontière est nette :

- **Sema** : la factory `SemanticError::foo(args, span)` produit l'erreur
  *complète* (code `Exxxx` + message + span + hint/labels liés). Justifié :
  ~40 codes numériques, diagnostics utilisateur à span obligatoire. La macro
  `def_error!` est l'outil par défaut ; le hand-written n'est légitime que pour
  un message dynamique (`impl Into<String>`), un `pretty_type` runtime ou un
  `.with_label`.
- **Codegen** : le template `msg::foo(args)` produit *seulement* la `String` ; la
  variante (`internal_err` / `unsupported` / `emit_err` / `llvm_err`) est choisie
  au site. Justifié : 5-6 variantes seulement, span toujours `None`, erreurs
  majoritairement « invariant interne » ou « feature non lowerée ».

**Pourquoi l'énoncer.** Cette asymétrie est déjà bénie par CONV-008, mais nulle
part elle n'est présentée comme un *choix* avec sa raison. Un lecteur qui passe
de sema à codegen voit deux patterns et soupçonne une incohérence. La norme la
documente comme délibérée pour qu'elle se lise comme une décision.

**Enforcement.** `check_no_format_in_diag.sh` + `check_no_debug_format_in_diag.sh`
(déjà en place) garantissent l'invariant commun : aucun message multi-ligne
inline, jamais. Aucun nouveau watchdog ; on rend explicite ce qui était implicite.

> *Note ciblée codegen :* le seul message multi-ligne « en dur » est le `#[error]`
> de la variante `RuntimeLibNotFound`. C'est un attribut `thiserror` (Display),
> pas un site de diagnostic — donc hors champ des watchdogs et **conforme**. On
> le laisse tel quel ; le signaler ici évite qu'un futur audit le re-lève à tort.

---

### 2.9 — N9 (CONV-045) : **une seule** liste de watchdogs (gouvernance)

**Règle.** La liste des watchdogs et leur mapping CONV vivent à **un** endroit
faisant autorité : la table §11 de `CONVENTIONS.md`. Les autres mentions
(`CLAUDE.md`, `overview/pipeline.md`) **référencent** cette table ou la
reproduisent intégralement, jamais un sous-ensemble.

**Pourquoi.** L'audit a trouvé la dérive jusque dans les docs de gouvernance —
celles censées être la source de vérité :

- `check_no_manual_full_hir_walk.sh` **existe, tourne et passe**, est cité dans
  `pipeline.md`, mais **manque** dans la table §11 de `CONVENTIONS.md` (la
  « single source of truth » de l'enforcement) ;
- `CLAUDE.md` n'énumère qu'**un sous-ensemble** des watchdogs (8 entrées de la
  §11 absentes de sa section workflow).

Trois listes qui devraient coïncider et ne coïncident pas : c'est précisément
l'incohérence visée par CONV-036 (« area search must yield the truth »),
appliquée aux docs.

**✅** `CLAUDE.md` dit « la liste faisant foi est la table §11 de CONVENTIONS.md »
et n'en duplique aucun extrait partiel.
**❌** trois énumérations divergentes de watchdogs dans trois fichiers.

**Enforcement.** reviewer + un test de doc léger : `check_no_manual_full_hir_walk.sh`
doit apparaître dans la table §11 (grep). Étendre l'esprit d'`assert_analyses_ran` :
un test qui vérifie que `ls tools/check_*.sh` ⊆ table §11.

---

### Récapitulatif de la charte (amendements à insérer dans `CONVENTIONS.md`)

| Id | Norme | Mode | Garde-fou |
|---|---|---|---|
| CONV-037 | Ordonnanceur de passes unique (`HirPass` + registre) | hard | `check_single_pass_registry.sh` (nouveau) |
| CONV-038 | Point d'entrée de passe nommé `run` | soft | reviewer (+ CONV-037) |
| CONV-039 | Tout appel runtime via `RuntimeCall` | hard | `check_runtime_call_via_builder.sh` (nouveau) |
| CONV-040 | Dispatchers = routeurs purs (littéraux + helpers déplacés) | soft | reviewer |
| ~~CONV-041~~ | ~~Extraction de valeur d'appel via helper unique~~ | — | **CADUC** (0 occurrence) |
| ~~CONV-042~~ | ~~Aucun `let _ =`~~ | — | **CADUC** (~1 occurrence) |
| CONV-043 | `lower_*` / `emit_*` verrouillée | hard | `check_lower_emit_naming.sh` (nouveau) |
| CONV-044 | Asymétrie d'erreurs sema/codegen assumée | soft | watchdogs format existants |
| CONV-045 | Liste de watchdogs unique (§11 fait foi) | soft | reviewer + test de doc |

---

## 3. Catalogue des incohérences

Chaque entrée : ce qui est constaté → la norme violée → **l'unique** résolution
retenue (aucune alternative laissée ouverte).

### I-01 — Trois mécanismes d'ordonnancement de passes
- **Constat.** `checks_run.rs` (trait + registre + assert topo), `hir_passes/pipeline.rs` (toggle bool + chaîne de `if`), `hir_analyses/mod.rs::run_all` (flip manuel × 17).
- **Viole.** CONV-037 (N1).
- **Résolution.** Généraliser `CheckRegistry` en `pipeline/passes.rs` portant le trait `HirPass` (phases `PreCheck`/`Check`/`PostCheck`/`Analysis`). Y migrer les transforms et les analyses. Supprimer `TransformsToggle`, `run_pre_check`, `run_post_check`, `run_all`. Le bit `analyses_run` est posé par le driver depuis `id()`.

### I-02 — `run` vs `compute` (et `fold_program`, `promote_stack_allocations`)
- **Constat.** 11 analyses `run`, 6 analyses `compute`, `const_fold::fold_program`, `escape::promote_stack_allocations` ; signatures identiques.
- **Viole.** CONV-038 (N2).
- **Résolution.** Renommer toute entrée de passe en `run`. `compute`/`fold_program`/`promote_stack_allocations` deviennent privés (helpers internes) ou disparaissent ; le registre n'appelle que `pass.run()`.

### I-03 — Transforms ordonnancés par deux mécanismes
- **Constat.** `refcount_balance`, `drop_insertion`, `return_widening` sont des transforms mais vivent dans le `CheckRegistry` ; les autres dans `hir_passes/pipeline.rs`.
- **Viole.** CONV-037 (N1).
- **Résolution.** Absorbé par I-01 : tous deviennent des `HirPass`. Les trois interleavés portent `phase() == Check` et leurs `requires()` (`RefcountBalance.requires() == [Ownership]`, etc.) ; les autres portent `PreCheck`/`PostCheck`.

### I-04 — Maintenance en triple des analyses
- **Constat.** Ajouter une analyse = éditer `run_all` + `AnalysesRun` (17 champs) + `assert_analyses_ran` (17 `assert!`).
- **Viole.** CONV-037 (N1).
- **Résolution.** Absorbé par I-01 : un seul mapping `PassId → bit`, flip automatique par le driver. Le struct `AnalysesRun` survit pour le typage mais n'est plus écrit à la main.

### I-05 — `RuntimeCall` non universel
- **Constat.** ~6 sites runtime (calloc/malloc/huge_*, raw_alloc/raw_free/spawn, arena_slow) déroulent `declare_runtime_fn` + `build_call` manuels.
- **Viole.** CONV-039 (N3).
- **Résolution.** Étendre `RuntimeCall` avec `build_site` / `build_with` exposant le `CallSiteValue` (cause racine : le builder jette le site, donc impossible d'y attacher `align`/`dereferenceable`). Router les ~6 sites par le builder. `build_call` brut réservé aux fonctions utilisateur et intrinsèques LLVM.

### I-06 — `.ok_or_else(|| internal_err(...))` × 86 — **CADUC (2026-06-08)**
- **Constat (à l'époque).** 86 recopies de l'extraction « valeur d'appel ou erreur interne ».
- **État courant.** 0 occurrence. Résolu (helper d'extraction déjà généralisé). CONV-041 caduc.

### I-07 — Littéraux hétérogènes dans le dispatcher expr
- **Constat.** `Int`/`Float`/`String` délèguent à `leaves::*` ; `Bool`/`Char`/`Null` inlinés dans le `match`.
- **Viole.** CONV-040 (N4).
- **Résolution.** Ajouter `lower_bool`/`lower_char`/`lower_null` dans `expr::leaves::literals` ; le dispatcher route les cinq.

### I-08 — Le dispatcher stmt émet de l'IR
- **Constat.** `lower_string_free`, `lower_mutex_destroy`, `lower_stack_dtor` définis inline dans `stmt/dispatcher.rs`.
- **Viole.** CONV-040 (N4), CONV-018 (1 fichier = 1 responsabilité).
- **Résolution.** Déplacer vers `stmt/cleanup.rs` ; le dispatcher stmt route seulement, comme le dispatcher expr.

### I-09 — `let _ =` × 121 sans garde-fou — **CADUC (2026-06-08)**
- **Constat (à l'époque).** Rejets de `Result` + bindings morts.
- **État courant.** ~1 occurrence. Résolu. CONV-042 et `check_no_discarded_result.sh` caducs.

### I-10 — `lower_/emit_` « enforced socially »
- **Constat.** Convention correcte, suivie, mais sans watchdog (son propre `//!` le dit).
- **Viole.** CONV-043 (N7).
- **Résolution.** Ajouter `check_lower_emit_naming.sh` ; allowlister l'exception dispatcher documentée.

### I-11 — Trois listes de watchdogs divergentes (docs)
- **Constat.** `check_no_manual_full_hir_walk.sh` absent de la table §11 ; `CLAUDE.md` n'en liste qu'un sous-ensemble.
- **Viole.** CONV-045 (N9), CONV-036.
- **Résolution.** Table §11 de `CONVENTIONS.md` = liste faisant foi (y ajouter `check_no_manual_full_hir_walk.sh`). `CLAUDE.md` et `pipeline.md` la référencent au lieu d'en dupliquer un extrait.

### I-12 — Asymétrie d'erreurs sema/codegen non explicitée
- **Constat.** Factory-complète (sema) vs template+helper (codegen) ; bénie par CONV-008 mais jamais présentée comme un choix.
- **Viole.** rien (intentionnel) — mais nuit à la *lisibilité* de la cohérence.
- **Résolution.** Documenter l'asymétrie comme délibérée (CONV-044), avec sa raison (cardinalité des variantes, span/hint). Aucun changement de code.

> **Note sur la simplification syntaxique** (`match {}` inutiles, `if`-assignations
> lourdes). Le projet exécute `cargo clippy --workspace --all-targets -- -D
> warnings` en CI (`.github/workflows/ci.yml`). Les simplifications *mécaniques*
> (`clippy::single_match`, `match_like_matches_macro`, `needless_return`, …) sont
> donc déjà couvertes et ne constituent pas un foyer d'incohérence. Les seules
> simplifications restantes sont *sémantiques* (clippy ne les voit pas) : elles
> sont précisément I-07 (littéraux inlinés) et I-09 (bindings morts). Aucune norme
> supplémentaire n'est requise au-delà de N4 et N6.

---

## 4. Architecture cible

### 4.1 Flux global (frontières inchangées, pipeline de passes clarifié)

```
 .axle
   │
   ▼
┌──────────────┐  Vec<SpannedToken>  ┌───────────────┐  Program (AST)  ┌───────────────┐
│ L2 axle_lexer│ ──────────────────► │ L2 axle_parser │ ──────────────► │  L2 axle_sema │
└──────────────┘                     └───────────────┘                 │  AST → HIR    │
                                                                        └──────┬────────┘
                                                                               │ HirProgram
                                                                               │ (facts estampillés)
                                                                               ▼
                                                                        ┌───────────────┐
                                                                        │ L3 axle_codegen│
                                                                        │  HIR → LLVM IR │
                                                                        └──────┬────────┘
                                                                               │ .o
                                                                               ▼
                                                                  lld + libaxle_runtime.a
                                                                       + libaxle_stdlib.a
                                                                               │
                                                                               ▼
                                                                          exécutable

  Frontière dure : axle_codegen ne dépend QUE de axle_common + axle_hir (R-06).
  Sema décide (estampille) ; codegen lit. AUCUNE flèche codegen → sema.
```

### 4.2 Le pipeline de passes sema — **cible unifiée** (cœur du changement N1)

```
analyze_with_opts(&Program, AnalyzeOptions)
        │
        ▼
SemaPipeline::run()                              ── orchestrateur de phases (inchangé)
        │
        ├─ synthesize()            prelude / imports / bases
        ├─ register_names()        preregister_ids → preregister_signatures
        ├─ lower_bodies()          lower_declarations
        ├─ freeze()                ids.freeze() + next_node_id
        │
        │   errors.is_empty() ? ───────────────── non ──► sort_errors ; Err
        │           │ oui
        ▼           ▼
   synthesize_destructors()
        │
        ▼
┌───────────────────────────────────────────────────────────────────────┐
│  PassPipeline::run(&mut program, &mut errors, &flags)                   │  ◄── UN SEUL moteur
│  (généralisation de l'actuel CheckRegistry)                             │
│                                                                         │
│  registry: Vec<Box<dyn HirPass>>   exécuté dans l'ordre déclaré         │
│  debug: assert_topological(requires())   +   mark_ran(id) si Analysis   │
│                                                                         │
│  ── phase PreCheck ──────────────────────────────────────────────────  │
│     ConstFold → Peephole(+AbsIdiom +ArrayIdioms) → EscapePromote        │
│  ── phase Check (⟂ = transform interleavé, porté par requires()) ─────  │
│     Ownership                                                           │
│     RefcountBalance ⟂   (requires Ownership)                            │
│     DropInsertion   ⟂   (requires RefcountBalance)                      │
│     ExceptionCheck → Flow → ReturnType                                  │
│     ReturnWidening  ⟂   (requires ReturnType)                           │
│     RangeCheck → DoubleAwait → CloseableCheck → UnsupportedFeatures     │
│     MainPresent         (should_run: require_main && !is_stdlib)        │
│  ── phase PostCheck ─────────────────────────────────────────────────  │
│     InlineTrivial → StrengthReduce → DCE → UninitAlloc                  │
│     → MonotonicBreak → AutoVectorize → SlotClass                        │
│  ── phase Analysis (bit analyses_run posé par le driver) ────────────  │
│     MayThrow · TailCall · Purity · Termination · ArenaUsage             │
│     · FfiStringOwnership · CtorInit · LoopShape · AllocRouting          │
│     · LoopArenaScope · LoopUnroll · IndexSignedness · MainSignature     │
│     · ParamAbiAttrs · LoadAbiAttrs · InlineDecision · SubclassClosure   │
└───────────────────────────────────────────────────────────────────────┘
        │
        ▼
   assert_invariants()   (debug: well_formed + analyses_ran + validate_refs)
        │
        ▼
   Ok(program)   ──►   axle_codegen
```

Différence avec l'existant : les trois boîtes séparées (`CheckRegistry`,
`hir_passes::pipeline`, `run_all`) **fusionnent en une**. La phase devient une
*donnée* (`phase()`), les contraintes d'ordre restent encodées par `requires()`,
et l'ajout d'une passe = un struct + une ligne dans le `Vec`.

### 4.3 Le pipeline codegen — 3 passes (inchangé, rappelé pour le contexte)

```
Compiler::compile_hir_to_binary(&HirProgram)
        │
        ▼
ProgramCodegen { context, mcg:ModuleCg, hir, indices, stdlib_meta, state:EmitState }
        │
        ├─ pass 1  decl_types::declare_all(cg, hir)          structs LLVM
        ├─ pass 2  pour f: functions::declare(cg, f)         signatures   ─┐ write-once
        │          mcg.freeze()                                            │ FunctionId.0
        ├─ pass 3  pour (i,f): functions::emit_body(cg,i,f)  corps        ─┘ gelé
        │                 │
        │                 ▼
        │           stmt::dispatcher::lower_block
        │                 │  (routeur pur — N4)
        │                 ├─► stmt::dispatcher::lower → {if_stmt, loops, exceptions,
        │                 │                              var_decl, cleanup, …}
        │                 └─► expr::dispatcher::lower → {ops, mem, aggregates, alloc,
        │                                                leaves::literals, calls, casts,…}
        │                                                     │
        │                                                     └─ appels runtime ► RuntimeCall (N3)
        ▼
   module → (passes LLVM si -O≥1) → TargetMachine::write_to_file → lld → binaire
```

### 4.4 Frontières de modules (responsabilités, après convergence)

```
axle_hir (L1)   : types HIR + 3 traits de parcours (HirVisit / HirVisitMut /
                  HirStmtRewrite) + naming + stdlib_metadata + AnalysesRun.
                  ──► fournit le vocabulaire ; ne décide rien.

axle_sema (L2)  : AST → HIR, puis PassPipeline (UN moteur, 4 phases).
   hir_builder/    construction + orchestrateur de phases (SemaPipeline)
   hir_builder/pipeline/passes.rs   ◄── LE registre unique (ex-checks_run)
   hir_checks/     passes de phase Check (diagnostics bloquants)
   hir_passes/     passes de phase PreCheck / PostCheck / (Check interleavé)
   hir_analyses/   passes de phase Analysis (estampillage de facts)
   error/          SemanticError + def_error! (factory complète)
   ──► DÉCIDE et estampille. Pur (aucune I/O, aucun exit).

axle_codegen (L3): HIR → LLVM IR → binaire.
   hir_codegen/{expr,stmt}/dispatcher.rs   routeurs purs (N4)
   hir_codegen/runtime/call_builder.rs     RuntimeCall = SEUL chemin runtime (N3)
   error/          CodegenError + msg/* (template + helper)
   ──► LIT les facts ; ne re-dérive rien (CONV-001).
```

---

## 5. Plan algorithmique complet (arbre d'appel, cible)

Arbre d'appel après convergence — chaque cas traité, aucun chemin laissé à
l'imprévu. Les `[NOUVEAU]` marquent le code introduit par la charte ; tout le
reste existe déjà.

```
axle_cli::pipeline::run
└─ axle_sema::analyze_with_opts(&Program, AnalyzeOptions)
   └─ hir_builder::build_hir_with_opts
      └─ build_with_ctx → SemaPipeline::new(ast, ctx).run()
         ├─ synthesize()
         │  ├─ synthesis::synthesize_prelude
         │  ├─ synthesis::synthesize_imports
         │  └─ synthesis::synthesize_user_class_bases
         ├─ register_names()
         │  ├─ passes::preregister_ids
         │  └─ passes::preregister_signatures
         ├─ lower_bodies() → passes::lower_declarations
         ├─ freeze()       → ctx.naming.ids.freeze() ; program.next_node_id = …
         ├─ [si errors vides]
         │  ├─ synth_dtor::run(program)
         │  └─ PassPipeline::run(program, errors, flags)              [NOUVEAU moteur unique]
         │     │  for pass in registry (ordre déclaré) :
         │     │     if pass.should_run(flags) { pass.run(&mut PassRun{program,errors,flags}) }
         │     │     #[debug] if pass.phase()==Analysis { program.mark_ran(pass.id()) }
         │     │
         │     ├─ PreCheck  : ConstFold.run · Peephole.run · EscapePromote.run
         │     ├─ Check     : Ownership.run
         │     │              RefcountBalance.run   (requires [Ownership])
         │     │              DropInsertion.run      (requires [RefcountBalance])
         │     │              ExceptionCheck.run · Flow.run · ReturnType.run
         │     │              ReturnWidening.run     (requires [ReturnType])
         │     │              RangeCheck.run · DoubleAwait.run · CloseableCheck.run
         │     │              UnsupportedFeatures.run · MainPresent.run
         │     ├─ PostCheck : InlineTrivial.run · StrengthReduce.run · DCE.run
         │     │              UninitAlloc.run · MonotonicBreak.run · AutoVectorize.run
         │     │              SlotClass.run
         │     └─ Analysis  : MayThrow.run … SubclassClosure.run (17, chacune run())
         │  └─ assert_invariants()  [debug]
         │     ├─ program.assert_well_formed()
         │     ├─ program.assert_analyses_ran()
         │     └─ program.validate_references()
         └─ retour : Ok(program) | sort_errors → Err(errors)

axle_codegen::Compiler::compile_hir_to_binary(&HirProgram)
└─ prepare_user_module → ProgramCodegen::compile(hir)
   ├─ decl_types::declare_all(cg, hir)            [pass 1]
   ├─ for f in hir.functions: functions::declare(cg, f) ; mcg.freeze()  [pass 2]
   └─ for (i,f) in hir.functions: functions::emit_body(cg, i, f)        [pass 3]
      └─ stmt::dispatcher::lower_block(cg, body)
         └─ stmt::dispatcher::lower(cg, stmt)            // routeur pur (N4)
            ├─ Return/Expression/VariableDecl/If/While/DoWhile/Break/Continue/Block
            ├─ ForLoop/ForOf/ForIn  → loops::*
            ├─ Throw/TryCatch/Synchronized → exceptions::* / synchronized::*
            ├─ Free/FreeArray/StringFree/MutexDestroy/StackDtor → stmt::cleanup::*  [N4: déplacés]
            ├─ Defer → push defer_stack ; SuperCall → super_call::*
            ├─ ArrayFill/ArrayCopy → loops::*
            ├─ NestedItem(Function) → no-op ; NestedItem(Type) → internal_err
            ├─ TryResources/Unset → internal_err (rejetés par sema en amont : E0703/E0704)
            └─ Error → internal_err
         └─ expr::dispatcher::lower(cg, expr)            // routeur pur (N4)
            ├─ littéraux : Int/Float/Bool/Char/Null/String → leaves::literals::lower_*  [N4: tous délégués]
            ├─ Local/Param/Global → leaves::locals / Global→unsupported
            ├─ ArithBinary/CmpBinary/BitBinary/Unary/LogicBinary → ops::* / logic::*
            ├─ Call → calls::lower_call
            │   ├─ cible utilisateur → build_call (FunctionValue résolu)   [autorisé N3]
            │   └─ cible runtime/stdlib → RuntimeCall::new(...).build*()    [N3]
            ├─ Assign/Compound/IncDec/AddrOf/Deref → assignment::*
            ├─ Ternary/If/Block/NullCoalesce → control::*
            ├─ Cast → casts::lower ; Tuple*/Array*/This/ScopedPath → aggregates::*
            ├─ Field/SafeField/Index/StructInit → mem::*
            ├─ HeapAlloc/StackAlloc/ArenaAlloc/SharedAlloc/MallocArray → allocation::* / mem::*
            │     └─ chaque appel allocateur runtime → RuntimeCall (calloc/malloc/huge_*)  [N3]
            ├─ Refcount{Inc,Dec}/ShareOwned/TryUnwrapShared → refcount::* / transitions::*
            ├─ RangeBinary → range_value::* ; StringConcat → strings::*
            ├─ Spawn/AsyncBlock/Await → concurrency::* / stubs::*
            ├─ TypeCheck → rtti::* ; Match → match_expr::* ; Lambda → stubs::*
            └─ Error → internal_err

        Extraction de valeur d'appel partout : site.basic_value("<site>")   [N5, helper unique]
```

**Exhaustivité.** Chaque bras `internal_err`/`unsupported` correspond à une
forme que sema rejette en amont (E07xx) ou à un invariant. Aucun `_ =>`. Ajouter
une variante HIR casse la compilation des deux dispatchers jusqu'à traitement —
propriété déjà acquise, **préservée**.

---

## 6. Plan de convergence (ordonné, sans jamais bifurquer)

Règle d'or : à aucune étape on ne crée une nouvelle façon de faire *en parallèle*
de l'ancienne sans résorber celle-ci dans la même étape. Après **chaque** étape :
`cargo test --workspace` + tous les `tools/check_*.sh` verts. Le contrat de tests
(`tests/samples/{compile_pass,compile_fail,pending_features}` +
`invariants.rs` + les `result.is_failed` du code Axle volontairement défectueux)
reste invariant — toutes les opérations ci-dessous préservent l'IR émis et les
diagnostics.

**Étape 0 — Geler la cible (gouvernance).**
Insérer CONV-037 … CONV-045 dans `CONVENTIONS.md`. Aligner la table §11 (ajouter
`check_no_manual_full_hir_walk.sh`). Faire pointer `CLAUDE.md` et `pipeline.md`
vers la table §11 (I-11). *Aucun code touché* — on grave la cible avant de
bouger.

**Étape 1 — Verrouiller ce qui est déjà bon (watchdogs purs, zéro risque).**
Ajouter `check_lower_emit_naming.sh` (I-10) et `check_no_discarded_result.sh`
(I-09, d'abord en mode *rapport* non bloquant). Ces watchdogs codifient
l'existant ; `lower_emit` passe immédiatement, `discarded_result` révèle les 121
sites — résorbés à l'étape 6.

**Étape 2 — Le moteur unique de passes (N1), sans migrer encore les passes.**
Généraliser `checks_run.rs` → `pipeline/passes.rs` : trait `HirPass` avec
`phase()`, `PassRun`, `mark_ran`. Le `CheckRegistry` actuel devient le premier
client (phase `Check`), à comportement **identique** (mêmes structs, même ordre,
même `assert_topological`). C'est un renommage/élargissement, pas une bifurcation :
l'ancien mécanisme A et l'ancien `run_all` existent encore mais ne sont pas
dupliqués — ils seront *consommés* aux étapes 3 et 4.

**Étape 3 — Migrer les analyses vers le moteur (résorbe I-01/I-02/I-04, volet
analyses).** Chaque analyse devient un `HirPass{ phase: Analysis }` dont l'entrée
est renommée `run` (les 6 `compute` → `run`). Le driver pose `mark_ran(id())`.
Supprimer `run_all` **dans la même étape** où la dernière analyse est migrée. Le
struct `AnalysesRun` + `assert_analyses_ran` restent (typage + invariant debug)
mais ne sont plus écrits à la main. À la fin de l'étape : plus aucune ligne
`program.analyses_run.x = true` hors du driver.

**Étape 4 — Migrer les transforms vers le moteur (résorbe I-01/I-02/I-03, volet
transforms).** Chaque transform de `hir_passes/pipeline.rs` devient un
`HirPass{ phase: PreCheck | PostCheck }` nommé `run` (renommer
`const_fold::fold_program → run`, `escape::promote_stack_allocations → run` avec
l'enchaînement arena en interne). Les trois transforms déjà dans le registre
(`refcount_balance`, `drop_insertion`, `return_widening`) restent en phase
`Check`. Supprimer `TransformsToggle`, `PipelineConfig.transforms`,
`run_pre_check`, `run_post_check` **dans la même étape**. Les toggles LSP/opt-level
deviennent un `should_run(flags)` (ex. `DCE.should_run` lit `flags.lsp == false`),
préservant exactement le comportement `for_lsp()` / `for_opt_level(0)`.

**Étape 5 — Universaliser `RuntimeCall` (résorbe I-05).** D'abord étendre
`RuntimeCall` avec `build_site`/`build_with` (cause racine : exposer le
`CallSiteValue`). Puis migrer site par site les ~6 appels runtime manuels
(`aggregates/array/alloc.rs`, `concurrency/{spawn,thunk}.rs`,
`alloc/arena_inline.rs`) vers le builder, chacun avec ses métadonnées via
`build_with`. Activer le watchdog `check_runtime_call_via_builder.sh` une fois le
dernier site migré. IR émis byte-pour-byte identique (mêmes symboles, mêmes
attributs).

**Étape 6 — Helper d'extraction + purge des rejets silencieux (résorbe I-06/I-09).**
Introduire `CallSiteExt::basic_value(&str)` ; remplacer les 86
`.ok_or_else(|| internal_err(...))`. Traiter les 121 `let _ =` : `Result` →
`?`/`.expect`, bindings morts supprimés (dont `let _ = callee_sym;`, déjà nettoyé
par l'étape 5). Basculer `check_no_discarded_result.sh` de *rapport* à *bloquant*.

**Étape 7 — Purifier les dispatchers (résorbe I-07/I-08).** Ajouter
`leaves::literals::{lower_bool,lower_char,lower_null}` et router les cinq
littéraux ; déplacer les trois helpers cleanup du dispatcher stmt vers
`stmt/cleanup.rs`. Le dispatcher stmt rejoint le contrat « emits no IR » du
dispatcher expr.

**Invariant de fin de parcours.** À l'issue de l'étape 7 :

- **un** moteur d'ordonnancement (`PassPipeline`), **une** phase comme donnée,
  **un** nom d'entrée (`run`) ;
- **un** chemin d'appel runtime (`RuntimeCall`), **un** helper d'extraction ;
- dispatchers purs des deux côtés ;
- watchdogs portés de 23 à 27, couvrant désormais N1/N3/N6/N7 ;
- table §11 de `CONVENTIONS.md` = unique liste de watchdogs faisant foi.

Aucune étape n'introduit de feature, aucune ne touche la sémantique mémoire/
pointeurs, et chacune laisse `cargo test --workspace` vert. La codebase converge
vers **une** architecture et **un** jeu de normes, sans demi-mesure ni option
laissée ouverte.

---

## Annexe A — Périmètre lu et chiffres clés

- **Crates audités en priorité** : `axle_sema` (41 048 lignes), `axle_codegen`
  (25 887 lignes), `axle_hir` (8 431 lignes, pivot du pipeline).
- **Docs lues intégralement** : `.claude/docs/` (overview, sema, codegen,
  memory, errors), `.claude/rules/CONVENTIONS.md`, `CLAUDE.md`.
- **Watchdogs exécutés** : 23/23 verts.
- **Comptages cités** : 3 mécanismes d'ordonnancement ; 5 noms d'entrée de passe ;
  17 analyses (× bit `analyses_run` flippé à la main) ; 31 sites `RuntimeCall`
  vs ~6 appels runtime manuels ; 86 `.ok_or_else(|| internal_err(...))` ;
  121 `let _ =` ; 59 `lower_*` + 66 `emit_*` (0 violation de la convention) ;
  43 passes sema sur les traits de parcours HIR.

## Annexe B — Ce que l'audit n'a *pas* trouvé (et qui aurait pu inquiéter)

- Aucune fuite de décision de forme dans codegen au-delà des deux `match &…ty`
  des dispatchers (lecture d'un type produit par sema — légitime).
- Aucun parcours d'arbre HIR « maison » qui doublerait `axle_hir::visitor`
  (verrouillé par `check_no_manual_full_hir_walk.sh`).
- Aucun symbole ABI / label / seuil / message en dur hors de sa maison.
- Aucun `panic!` / `unwrap` / `Span::dummy` / `TypeId(0)` en production.

Autrement dit : l'architecture *ne part pas* dans toutes les directions. Elle a
trois points de divergence nets, tous dans la couche soft, tous résorbables par
consolidation — c'est un problème de **finition de cohérence**, pas de
refondation.
