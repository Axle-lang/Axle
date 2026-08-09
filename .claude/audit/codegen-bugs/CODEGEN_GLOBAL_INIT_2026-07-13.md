# Codegen bugs — Initialisation des globales / statiques

**Date:** 2026-07-13

**Lens:** Ordre et sûreté de l'initialisation des globales et symboles
module-level : prologue de `main` (registry d'exceptions, SIMD init, hash-seed),
globales de chaînes / c-strings, thread-local de l'arène inline, et le contrat
« aucun initialiseur statique pré-main » (CONV `check_hash_seed_before_use`).
Consolidation seule — aucun code modifié. `file:line` réels ; incertitudes
**(à confirmer)**.

Périmètre lu en entier :
- `crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs` (modifié —
  `ModuleCg`, `string_globals`, `arena_globals`, `cstring_cache`,
  `declare_runtime_fn`)
- `crates/axle_codegen/src/hir_codegen/functions/emit_body.rs` (prologue main)
- `crates/axle_codegen/src/hir_codegen/functions/main_prologue.rs`
- `crates/axle_codegen/src/hir_codegen/expr/leaves/globals.rs`
- `crates/axle_codegen/src/hir_codegen/builtins/hash.rs` (globales seed)

---

## Résumé

Le modèle d'init global d'Axle est délibérément **plat** : pas d'initialiseur
statique C++-style, un seul point d'entrée `main`, et tout ce qui doit tourner
« avant le code utilisateur » est émis en tête du **corps de `main`**
(`emit_body.rs:99-128`), pas dans une section `.init_array`. C'est le socle qui
rend le contrat hash-seed tenable (voir la fiche `CODEGEN_HASH_SEED`).

L'ordre du prologue est cohérent et défendable : `emit_arena_mark_if_used`
(`emit_body.rs`) → puis, sous `f.is_program_entry()` : `emit_simd_init`
(`:108`, gardé sur `uses_simd`) → `emit_class_registry` (`:117`, gardé sur
`uses_exceptions`) → `emit_hash_seed_init` (`:126`, gardé sur `uses_hash_key`).
Aucune dépendance croisée entre ces trois : le registry écrit une table runtime
name→id, l'init SIMD écrit des pointeurs de dispatch, le hash-seed écrit deux
`i64` — indépendants.

Les globales module-level sont toutes en **get-or-create idempotent** avec
`Linkage::Internal` + `const_zero` initializer : `hash_seed_global`
(`hash.rs:113-122`), `string_globals` (Vec lazy, `program_codegen.rs:101`),
`arena_globals` (`program_codegen.rs:112`), `cstring_cache` (dédup par corps de
texte, `program_codegen.rs:124`). La table de fonctions est gelée entre passe 2
et 3 (`freeze`, `program_codegen.rs:151-153`) avec `assert!` write-once — solide.

Les **globales `const`/`let` du langage** ne sont **pas** des globales LLVM du
tout : `globals.rs:17-37` matérialise la constante **inline** au site d'usage
(`HirConstValue::{Int,Float,Bool,Char,Str}`), il n'y a donc aucun ordre d'init à
gérer pour elles — angle mort classique éliminé par construction.

Défauts : deux dépendances d'ordre **implicites** non gardées mécaniquement
(hash-seed ↔ existence de `main` ; init SIMD/registry ↔ absence de `main`) et
une drift FFI de signature latente. Aucun **S1/S2**.

Comptes : **0 S1**, **0 S2**, **3 S3**, **1 S4**.

---

## Findings

### [S3-001] `emit_body.rs` — tout le prologue global est gardé par l'entrée de programme : un programme sans `main` n'initialise rien, mais les globales lazy sont quand même créées et lues
**Problème.** Les trois inits (SIMD, registry, hash-seed) ne sont émises que
dans la fonction nommée exactement `main` (`emit_body.rs:99`,
`abi::fn_name::MAIN`). Or les **usages** des globales correspondantes sont lazy
et indépendants de `main` : `hash_seed_global` (`hash.rs:113`) crée + lit le
global zéro-initialisé à n'importe quel site `hash_key`, `emit_class_registry`
n'est pas requis pour qu'un `throw` natif tourne (il tombe sur
`axle_unhandled_exception`).

**Pourquoi ça compte.** Si une unité compilée n'a pas de `main` (lib, ou entry
renommée), un `hash_key` atteignable créerait le global seed à zéro et le
lirait **sans jamais l'initialiser** → clé = 0 → résistance HashDoS perdue (pas
un crash, une régression de sûreté silencieuse). Idem, un `throw` natif sans
registry résout `class_name → id` sur une table vide. Aujourd'hui Axle compile
des programmes complets avec `main` unique, donc latent. Mais rien ne **garantit
mécaniquement** que `uses_hash_key` implique la présence de `main` : les deux
faits vivent dans des passes différentes. **(à confirmer)** que le pipeline
rejette (ou synthétise) toujours un `main` quand `uses_hash_key`/`uses_exceptions`
sont vrais.

**Correction.** Ajouter une garde à l'entrée de `compile` : si
`hir.uses_hash_key` (resp. `uses_exceptions`) est vrai mais qu'aucune
`HirFunction` nommée `MAIN` n'existe, renvoyer une `CodegenError` interne
explicite plutôt que d'émettre un binaire à seed nul. Ou stamper l'existence de
`main` comme invariant sema vérifié.

**Réf.** `emit_body.rs:99-128` ; usages lazy `hash.rs:113-122`,
`main_prologue.rs:48-82`.

---

> **Mise à jour (vérifié 2026-08-09)** : les deux constats ci-dessous tiennent, mais
> leur orthographe a changé — le garde est `f.is_program_entry()` (une propriété, plus
> un nom), et les drapeaux se lisent par la porte `read::program::needs_*`. **Un tiers du
> S3-002 est fermé** : le faux-négatif sur `uses_hash_key` est désormais gardé par
> `tools/watchdogs/check_hash_seed_before_use.sh`, parce qu'il s'est produit. Les deux
> autres drapeaux (`uses_simd`, `uses_exceptions`) n'ont pas d'équivalent.

### [S3-002] `emit_body.rs` — les gardes de prologue lisent des drapeaux sema ; un faux-négatif ⇒ init omise, global lu à zéro
**Problème.** Chaque init du prologue est conditionnée à un flag booléen stampé
par sema (`uses_simd`, `uses_exceptions`, `uses_hash_key`). Ces flags sont la
seule chose qui relie « une init a été émise » à « des sites la consomment ».

**Pourquoi ça compte.** C'est exactement le canal de drift CONV-001 appliqué à
l'init : si un site codegen émet un `hash_key` (via
`HirCallTarget::Builtin(HASH_KEY)`) sur un chemin que la passe sema
`uses_hash_key` n'a pas vu (p.ex. un builtin synthétisé tardivement, ou un
chemin de monomorphisation ajouté après la passe qui pose le flag), alors
`emit_hash_seed_init` est sauté mais `hash_seed_global` est créé + lu → seed nul.
Le flag et l'émission doivent être posés par la **même** passe / au **même**
moment. Le commentaire `hash.rs:222-228` assume que `uses_hash_key` est
« flipped at every HASH_KEY emission » côté sema — à vérifier que rien en
codegen ne peut créer un site `hash_key` que sema n'aurait pas compté.

**Correction.** Verrouiller l'invariant par un test : compiler un programme
minimal qui force chaque flag, vérifier que le global correspondant est bien
écrit dans le prologue (pas seulement créé). Le watchdog `check_hash_seed_before_use.sh`
gèle l'ordre mais pas la **présence** de l'init face au flag.

**Réf.** `emit_body.rs:107,116,125` ; contrat `hash.rs:222-228`.

---

### [S3-003] program_codegen.rs:333-350 — `declare_runtime_fn` garde la cohérence de signature **intra-module**, pas vs la vraie signature C du runtime
**Problème.** `declare_runtime_fn` (`:338-345`) refuse un 2ᵉ site qui redemande
le même symbole avec un `fn_ty` différent (drift intra-module bien gardé, avec
test `test_declare_runtime_fn_divergent_signature_is_rejected`). Mais si un
symbole n'a qu'**un seul** site d'appel et que le `fn_ty` construit à la main
diverge de la vraie signature Rust `extern "C"`, rien ne l'attrape à la
compilation.

**Pourquoi ça compte.** Les globales/inits du prologue passent par là :
`emit_hash_seed_init` construit `nextI64` comme `i64 ()` (`hash.rs:149-152`) et
`hashStringSeeded` comme `i64 (ptr, i64, i64)` (`hash.rs:230-240`) à la main. Si
la signature côté stdlib change (arité, largeur), le `fn_ty` codegen drift
silencieusement → mismatch ABI à l'exécution (corruption de pile / mauvaise
valeur de seed). C'est inhérent au FFI, mais l'init de seed est un chemin
sensible (sécurité). Le `build.rs` du stdlib panique sur divergence de mangling
mais pas sur divergence de **forme** de signature côté codegen. **(à confirmer)**
qu'un test end-to-end lie la signature codegen de `nextI64`/`hashStringSeeded`
au symbole Rust réel.

**Correction.** Router ces signatures via une SSOT partagée (une table de
`FunctionType` runtime décrite une fois, cf. l'esprit de
`runtime_attrs`/`AbiResolver`) plutôt que reconstruite à la main dans `hash.rs`,
pour qu'un changement de forme casse la compilation en un point.

**Réf.** `hash.rs:149-152,230-240` ; garde intra-module `program_codegen.rs:338-345`.

---

### [S4-001] globals.rs:17-37 — bon pattern (const inline), signalé pour l'inventaire : aucune globale LLVM émise pour les `const`/`let` du langage
**Problème.** Aucun (item positif). `load_global` matérialise la valeur
constante **au site d'usage** ; il n'existe pas de storage module-level ni de
`load` pour une globale de langage. `HirConstValue::Str` réutilise le chemin
string-literal interné.

**Pourquoi ça compte.** Élimine par construction toute question d'ordre
d'initialisation des globales utilisateur (pas de « global A lit global B avant
son init »). Le seul risque résiduel serait un `id` hors borne, déjà géré :
`globals.get(id).ok_or_else(|| internal_err(msg::GLOBAL_ID_OUT_OF_RANGE))`
(`:21-25`) — pas de `.unwrap()`, conforme CONV-021.

**Correction.** Aucune.

**Réf.** `globals.rs:17-37`.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | emit_body.rs:99-128 | prologue gardé par `name == main` ; sans `main` les globales lazy sont créées + lues sans init (seed nul) | garde `uses_hash_key ⇒ main existe` en tête de `compile` |
| S3-002 | 🟡 S3 | emit_body.rs:107-126 | init conditionnée à un flag sema ; faux-négatif ⇒ global lu à zéro | test verrouillant « flag ⇒ global écrit » |
| S3-003 | 🟡 S3 | hash.rs:149-152,230-240 | `fn_ty` runtime construit à la main ; drift vs signature C réelle non attrapé (1 seul site) | SSOT des `FunctionType` runtime |
| S4-001 | 🔵 S4 | globals.rs:17-37 | (positif) const inline, zéro globale de langage, `id` borné sans unwrap | RAS |

**Verdict de la passe : APPROVED (aucun bloquant).** L'architecture d'init est
saine : modèle plat sans initialiseur statique, prologue de `main` ordonné et
indépendant entre ses trois étapes, globales en get-or-create idempotent, table
de fonctions gelée write-once, et zéro globale LLVM pour les `const` du langage
(matérialisés inline). Les trois S3 sont des **dépendances d'ordre implicites**
(hash-seed/registry ↔ existence de `main` ; init ↔ flag sema ; signature runtime
↔ stdlib) qui ne mordent pas aujourd'hui mais ne sont pas verrouillées
mécaniquement. À confirmer en priorité : (a) que `uses_hash_key`/`uses_exceptions`
impliquent toujours un `main` émis, (b) que le flag sema et l'émission du site
`hash_key` sont posés par la même passe.
