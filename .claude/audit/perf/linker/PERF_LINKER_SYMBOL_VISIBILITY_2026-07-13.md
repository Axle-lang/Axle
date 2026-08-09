# Perf linker — Visibilité des symboles & internalisation

**Date:** 2026-07-13
**Lens:** visibilité (`-fvisibility=hidden`, internalisation) — export inutile
empêchant l'IPO / le repli

> Consolidation sprint-12, lentille NEUVE. Lecture seule. Cible : le linkage
> stampé côté codegen (`hir_codegen/functions/declare.rs:41-59`), les passes
> post-link (`post_link.rs:25-38`), la config CLI
> (`cli/pipeline/mod.rs:280-286`), et les symboles exportés des `.a` runtime.
> Recoupe partiellement `sprint-11/.../PERF_LINKER_RUNTIME_LINKAGE`
> (internalisation runtime) mais sous l'angle **visibilité/export dans la
> `.dynsym` de l'exécutable PIE et son effet sur ICF/IPO**. `file:line`
> réels ; `(à confirmer)` marqué.

---

## Résumé

Axle fait le bon geste, **deux fois** : (a) à l'émission, `internal_linkage_default`
est activé par le CLI (`cli/pipeline/mod.rs:281 : `.with_internal_linkage_default(true)``)
→ chaque fonction utilisateur est déclarée en `Linkage::Internal`, sauf les
natives et `main` (`declare.rs:41-48`) ; (b) après fusion du bitcode stdlib,
`internalize_post_link` re-démote tout `External` défini (hors `main`) en
`Internal` (`post_link.rs:25-38`). Internal ≈ `static` C : le symbole devient
local, invisible à la `.dynsym`, et **ouvre l'IPO/`globaldce`/ICF** — c'est
l'équivalent fonctionnel de `-fvisibility=hidden`, obtenu par linkage plutôt
que par attribut de visibilité. Les globals suivent (string literals →
`Private`, `string_literal.rs:115` ; hash seed → `Internal`,
`builtins/hash.rs:119` ; thunks/adapters → `Internal`). **Point fort à
préserver.**

Les fuites restantes sont aux symboles qui **restent** `External` : (a) `main`
garde une visibilité par défaut → exporté dans la `.dynsym` du PIE alors que
seul le crt local le référence ; (b) les symboles des `.a` runtime tirés
(`__axle_runtime_*`, `__axle_*` natifs) restent `External` + visibilité par
défaut → exportés dans la `.dynsym` de l'exécutable, gonflant la table
dynamique sans utilité (aucun consommateur externe : c'est un exécutable
final, pas une `.so`).

Compte : **2 S3 · 1 S4 · 1 S4 (point fort)**.

---

## Findings

### [S3] Symboles des `.a` runtime tirés restent exportés dans la `.dynsym` de l'exe
- **Problème** : lld tire les objets `libaxle_runtime.a`/`libaxle_stdlib.a`
  référencés et **conserve leur linkage `External` + visibilité par défaut**
  (l'internalisation Axle n'agit que sur le **module IR utilisateur**,
  `post_link.rs:25-38`, pas sur les `.a` déjà compilés). Résultat :
  `__axle_runtime_*` et les shims natifs `#[no_mangle] pub extern` atterrissent
  dans la `.dynsym` de l'exécutable — table dynamique gonflée, alors qu'un
  exécutable final n'a **aucun** consommateur externe de ces symboles.
- **Pourquoi** : une `.dynsym` plus grosse = plus de travail ld.so au démarrage
  (hash table dynamique, versionnage) et empêche certaines optimisations qui
  supposent un symbole non-exporté. Pour un exécutable, ces symboles peuvent
  être cachés sans risque.
- **Correction** : passer `-Wl,--exclude-libs,ALL` (cache de la `.dynsym` tout
  symbole provenant d'une archive statique) au chemin Unix
  (`configure_unix_linker`, `linker.rs:301-351`). Effet : `.dynsym` réduite aux
  seuls symboles réellement importés (libc/libm) ; zéro régression (aucun
  symbole runtime n'a besoin d'être exporté d'un exécutable). `(à confirmer :
  compatibilité `--exclude-libs` avec lld — supporté.)`
- **Réf** : `linker.rs:301-351`, `post_link.rs:25-38`,
  `runtime/build.rs:190-198` (mangling `__axle_runtime_*`).

### [S3] `main` reste `External` + visibilité défaut → exporté inutilement
- **Problème** : `internalize_post_link` et le linkage d'émission **excluent
  explicitement `main`** (`post_link.rs:30-32`, `declare.rs:43`). `main`
  demeure donc `External` avec visibilité par défaut et s'exporte dans la
  `.dynsym` du PIE. Or seul `crt1.o` local le référence (lien direct dans la
  même invocation), pas un consommateur dynamique.
- **Pourquoi** : `main` doit rester **défini et trouvable par le crt**, mais
  cela n'exige pas une visibilité *default* ni un export `.dynsym` — une
  visibilité `hidden` suffit (le crt le résout par relocation locale, pas via
  la table dynamique).
- **Correction** : garder `main` `External` (nécessaire au crt) mais lui poser
  une visibilité `hidden` (`GlobalValue::set_visibility(Hidden)` — l'API
  inkwell existe, cf. usage `set_section` en `post_link.rs:105`). Micro-gain de
  `.dynsym`, cohérent avec le reste. `--exclude-libs,ALL` (finding précédent)
  ne couvre pas `main` car il vient de l'objet utilisateur, d'où ce point
  séparé.
- **Réf** : `post_link.rs:30-32`, `declare.rs:41-48`.

### [S4] `internal_linkage_default` gaté sur la config Compiler — divergence possible hors CLI
- **Problème** : l'internalisation à l'émission dépend du knob
  `internal_linkage_default` (`declare.rs:41`), `false` par défaut
  (`compiler/mod.rs:77`), activé par le CLI (`pipeline/mod.rs:281`) **et** par
  le MCP (`mcp/src/compile/mod.rs:190`). Un futur consommateur de `Compiler`
  qui oublie `.with_internal_linkage_default(true)` émettrait des fonctions
  utilisateur `External` — l'IPO/ICF s'effondrerait silencieusement pour ce
  chemin (seul `internalize_post_link` rattraperait, et **uniquement si** le
  bitcode stdlib est fusionné, `pipeline.rs:80`).
- **Pourquoi** : deux mécanismes d'internalisation (émission + post-link) avec
  des conditions d'activation différentes → matrice de cas où l'un ou l'autre
  ne s'applique pas.
- **Correction** : documenter que tout chemin d'émission binaire final **doit**
  activer le knob, ou faire de `internalize_post_link` le filet inconditionnel
  (il l'est déjà, mais gaté `stdlib_merged`) — décorréler l'internalisation de
  la fusion stdlib pour un exécutable final. Vérifier qu'aucun chemin d'émission
  binaire n'échappe aux deux.
- **Réf** : `declare.rs:41-48`, `compiler/mod.rs:77,154-155`,
  `pipeline.rs:80-81`, `mcp/src/compile/mod.rs:190`.

### [S4] Double internalisation (émission + post-link) — redondance saine à préserver
- **Problème/observation** : l'émission stampe déjà `Internal`
  (`declare.rs:45`) **et** `internalize_post_link` re-démote après fusion
  (`post_link.rs:36`). Redondant sur le chemin CLI, mais chacun couvre un cas
  que l'autre ne voit pas : l'émission gère le code utilisateur avant fusion,
  le post-link gère les **corps stdlib pré-monomorphisés** fusionnés depuis le
  bitcode (que `globaldce` ne peut supprimer tant qu'ils sont `External`,
  `post_link.rs:8-14`).
- **Pourquoi** : c'est la clé qui permet à `globaldce` de tailler les
  instanciations stdlib jamais atteintes (HashMap ×N). Retirer l'une des deux
  couches casserait soit l'IPO du code utilisateur, soit la taille du binaire.
- **Correction** : **aucune** — préserver les deux. Point fort de la chaîne :
  la visibilité minimale est obtenue par linkage, sans jamais dépendre d'un
  `-fvisibility=hidden` côté driver.
- **Réf** : `declare.rs:41-48`, `post_link.rs:8-38`.

---

## Synthèse

| Sévérité | Finding | Gain attendu |
|---|---|---|
| S3 | Symboles `.a` runtime exportés dans `.dynsym` de l'exe | `.dynsym` réduite, démarrage (`--exclude-libs,ALL`) |
| S3 | `main` exporté avec visibilité défaut | micro-`.dynsym` (`hidden`) |
| S4 | Internalisation dépendante du knob/fusion stdlib | robustesse IPO hors CLI |
| S4 | Double internalisation émission+post-link | — (préserver) |

**Verdict** : la visibilité des symboles est **le maillon le plus solide** de
la chaîne de link : Axle obtient l'équivalent de `-fvisibility=hidden` par
double internalisation (linkage `Internal` à l'émission + `internalize_post_link`),
ce qui ouvre IPO/`globaldce`/ICF sur tout le code Axle. Les fuites sont
uniquement les symboles qui **restent** `External` par nécessité (`main`) ou
par origine externe (`.a` runtime) et s'exportent inutilement dans la
`.dynsym` d'un exécutable qui n'a aucun consommateur — `-Wl,--exclude-libs,ALL`
+ `hidden` sur `main` les nettoient à coût nul. Ne rien retirer aux deux
couches d'internalisation.
