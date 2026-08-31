# Perf linker — Visibilité des symboles & internalisation

**Date:** 2026-07-13
**Lens:** visibilité (`-fvisibility=hidden`, internalisation) — export inutile
empêchant l'IPO / le repli

> Consolidation sprint-12, lentille NEUVE. Lecture seule. Cible : le linkage
> stampé côté codegen (`hir_codegen/functions/declare.rs:54-60`), les passes
> post-link (`post_link.rs:35-68`), la config CLI
> (`crates/6-tools/axle_cli/src/pipeline/mod.rs:172`), et les symboles exportés
> des `.a` runtime.
> Recoupe partiellement `sprint-11/.../PERF_LINKER_RUNTIME_LINKAGE`
> (internalisation runtime) mais sous l'angle **visibilité/export dans la
> `.dynsym` de l'exécutable PIE et son effet sur ICF/IPO**. `file:line`
> réels ; `(à confirmer)` marqué.

---

## Résumé

Axle fait le bon geste, **trois fois**. (a) À l'émission,
`internal_linkage_default` est activé par le CLI
(`axle_cli/src/pipeline/mod.rs:172`) et par le MCP
(`axle_mcp/src/compile/mod.rs:225`) → chaque fonction utilisateur est déclarée en
`Linkage::Internal`, sauf les natives, les `extern "C"` exportées et le point
d'entrée (`declare.rs:54-60`). (b) Après fusion du bitcode stdlib,
`internalize_post_link` re-démote tout `External` défini (hors `main` et hors
`c_export`) en `Internal` (`post_link.rs:35-68`). Internal ≈ `static` C : le
symbole devient local, invisible à la `.dynsym`, et **ouvre
l'IPO/`globaldce`/ICF** — c'est l'équivalent fonctionnel de
`-fvisibility=hidden`, obtenu par linkage plutôt que par attribut de visibilité.
Les globals suivent (string literals → `Private`,
`expr/leaves/string_literal.rs:112` ; hash seed → `Internal`,
`builtins/hash.rs:163` ; thunks/adapters → `Internal`, `expr/fn_value.rs:123`,
`concurrency/thunk.rs:65`). (c) Au link, `-Wl,--exclude-libs,ALL`
(`LINKER_EXCLUDE_LIBS_ALL`, `binary/linker/flags.rs:66`, émis `linker.rs:337`)
tient hors de la `.dynsym` tout symbole venant d'une archive statique. **Points
forts à préserver.**

La fuite restante est le seul symbole qui **reste** `External` et ne vient pas
d'une archive : `main` garde une visibilité par défaut → exporté dans la
`.dynsym` alors que seul le crt local le référence.

Compte : **1 S3 · 1 S4 · 1 S4 (point fort)**.

---

## Findings

### [S3] `main` reste `External` + visibilité défaut → exporté inutilement
- **Problème** : `internalize_post_link` et le linkage d'émission **excluent
  explicitement le point d'entrée** (`post_link.rs:40-42`, `declare.rs:55` via
  `is_program_entry`). `main` demeure donc `External` avec visibilité par défaut
  et s'exporte dans la `.dynsym`. Or seul `crt1.o` local le référence (lien
  direct dans la même invocation), pas un consommateur dynamique.
- **Pourquoi** : `main` doit rester **défini et trouvable par le crt**, mais
  cela n'exige pas une visibilité *default* ni un export `.dynsym` — une
  visibilité `hidden` suffit (le crt le résout par relocation locale, pas via
  la table dynamique).
- **Correction** : garder `main` `External` (nécessaire au crt) mais lui poser
  une visibilité `hidden` (`GlobalValue::set_visibility(Hidden)` — l'API
  inkwell existe, cf. usage `set_section` en `post_link.rs:116`). Micro-gain de
  `.dynsym`, cohérent avec le reste. `--exclude-libs,ALL` (`linker.rs:337`) ne
  couvre pas `main` car il vient de l'objet utilisateur, d'où ce point séparé.
  Aucun `set_visibility` n'existe aujourd'hui dans `crates/3-codegen/`.
- **Réf** : `post_link.rs:40-42`, `declare.rs:54-60`.

### [S4] `internal_linkage_default` gaté sur la config Compiler — divergence possible hors CLI
- **Problème** : l'internalisation à l'émission dépend du knob
  `internal_linkage_default` (`declare.rs:55`), `false` par défaut
  (`compiler/mod.rs:121`), activé par le CLI (`axle_cli/src/pipeline/mod.rs:172`)
  **et** par le MCP (`axle_mcp/src/compile/mod.rs:225`) — et par personne
  d'autre hors tests ; le chemin blob-bitcode le force explicitement à `false`
  (`compiler/emit.rs:155`, justification `:147`). Un futur consommateur de
  `Compiler` qui oublie `.with_internal_linkage_default(true)` émettrait des
  fonctions utilisateur `External` — l'IPO/ICF s'effondrerait silencieusement
  pour ce chemin (seul `internalize_post_link` rattraperait, et **uniquement
  si** le bitcode stdlib est fusionné, `compiler/pipeline.rs:115-116`).
- **Pourquoi** : deux mécanismes d'internalisation (émission + post-link) avec
  des conditions d'activation différentes → matrice de cas où l'un ou l'autre
  ne s'applique pas.
- **Correction** : documenter que tout chemin d'émission binaire final **doit**
  activer le knob, ou faire de `internalize_post_link` le filet inconditionnel
  (il l'est déjà, mais gaté `stdlib_merged`) — décorréler l'internalisation de
  la fusion stdlib pour un exécutable final. Vérifier qu'aucun chemin d'émission
  binaire n'échappe aux deux.
- **Réf** : `declare.rs:54-60`, `compiler/mod.rs:121,251`,
  `compiler/pipeline.rs:84,115-116`, `axle_mcp/src/compile/mod.rs:225`.

### [S4] Double internalisation (émission + post-link) — redondance saine à préserver
- **Problème/observation** : l'émission stampe déjà `Internal`
  (`declare.rs:54-60`) **et** `internalize_post_link` re-démote après fusion
  (`post_link.rs:35-68`). Redondant sur le chemin CLI, mais chacun couvre un cas
  que l'autre ne voit pas : l'émission gère le code utilisateur avant fusion,
  le post-link gère les **corps stdlib pré-monomorphisés** fusionnés depuis le
  bitcode (que `globaldce` ne peut supprimer tant qu'ils sont `External`).
- **Pourquoi** : c'est la clé qui permet à `globaldce` de tailler les
  instanciations stdlib jamais atteintes (HashMap ×N). Retirer l'une des deux
  couches casserait soit l'IPO du code utilisateur, soit la taille du binaire.
- **Correction** : **aucune** — préserver les deux. Point fort de la chaîne :
  la visibilité minimale est obtenue par linkage, sans jamais dépendre d'un
  `-fvisibility=hidden` côté driver.
- **Réf** : `declare.rs:54-60`, `post_link.rs:35-68`.

---

## Synthèse

| Sévérité | Finding | Gain attendu |
|---|---|---|
| S3 | `main` exporté avec visibilité défaut | micro-`.dynsym` (`hidden`) |
| S4 | Internalisation dépendante du knob/fusion stdlib | robustesse IPO hors CLI |
| S4 | Double internalisation émission+post-link | — (préserver) |

**Verdict** : la visibilité des symboles est **le maillon le plus solide** de
la chaîne de link : Axle obtient l'équivalent de `-fvisibility=hidden` par
double internalisation (linkage `Internal` à l'émission + `internalize_post_link`),
ce qui ouvre IPO/`globaldce`/ICF sur tout le code Axle, et `--exclude-libs,ALL`
tient les symboles des archives hors de la `.dynsym`. La seule fuite restante
est `main`, `External` par nécessité (le crt le résout) mais exporté avec une
visibilité *default* dont rien n'a besoin — un `hidden` la nettoie à coût nul.
Ne rien retirer aux deux couches d'internalisation.
