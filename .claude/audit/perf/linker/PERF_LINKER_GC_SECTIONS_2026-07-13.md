# Perf linker — `--gc-sections` : code/données vivants vs morts

**Date:** 2026-07-13
**Lens:** `--gc-sections` + `-ffunction-sections`/`-fdata-sections` — quel mort
survit au ramassage

> Consolidation sprint-12, lentille NEUVE (GC vivant/mort). Lecture seule.
> Recoupe `sprint-11/.../PERF_LINKER_SECTIONS_STRIP` (qui constatait
> l'émission objet « à moitié câblée ») mais sous un angle distinct : **ce que
> le GC de sections peut et ne peut PAS collecter**. Cible :
> `binary/linker.rs:309-371`, `post_link.rs:84-130`,
> `compiler/pipeline.rs:84-139`, `crates/4-runtime/axle_runtime/build.rs`.
> `file:line` réels ; `(à confirmer)` marqué.

---

## Résumé

`apply_section_partitioning` (`post_link.rs:110-130`) émet manuellement
l'équivalent de `-ffunction-sections` (`.text.<name>` par fonction via
`FunctionValue::set_section` + `labels::ll_text_section`, `post_link.rs:116`)
qu'inkwell 0.9 ne sait pas demander sur la `TargetMachine`
(`post_link.rs:105-106`), et `-Wl,--gc-sections` est passé côté ELF
(`linker.rs:338`). Le GC **fonctionne donc pour le code** : une fonction
Axle/stdlib jamais atteinte voit sa section `.text.<name>` supprimée.

Mais le ramassage reste **aveugle aux données** : `-fdata-sections` est
**délibérément non fait** (hazard de conflit de flags TLS, `post_link.rs:92-99`)
— chaque global mort (constante `.rodata` d'un module stdlib migré, table non
référencée) reste noyé dans un `.data`/`.rodata` partagé que `--gc-sections`
ne peut pas fractionner. Le mort au niveau IR est déjà taillé en amont
(`prune_dead_externals` `compiler/pipeline.rs:108` + `internalize_post_link`
`:116` + `globaldce` `:128`, tous gatés `stdlib_merged` `:84`), donc
`--gc-sections` est un **second filet** ; sa fuite principale est la donnée
read-only inatteignable des `.a` natifs.

Compte : **1 S2 · 2 S3 · 1 S4**.

---

## Findings

### [S2] Aucune data-section → globals morts non collectés par `--gc-sections`
- **Problème** : `apply_section_partitioning` ne touche **que les fonctions**
  (`post_link.rs:92-99, 110-130` ; un test asserte que les globals sont
  intacts, `post_link.rs:209-244`) ; les globals restent dans les sections
  agrégées `.rodata`/`.data`/`.bss`. `--gc-sections` collecte à la granularité
  section : un global mort dans une `.rodata` partagée avec des globals vivants
  **survit intégralement**. Les modules stdlib migrés en `.axle` fusionnés
  apportent des constantes (tables de lookup, littéraux) que le programme
  utilisateur n'atteint jamais.
- **Pourquoi** : nommer `.data.<name>` un global casse le link quand ce global
  est thread-local (`axle_arena_cursor` porte `SHF_TLS`) — le linker fusionne
  dans `.data` avec des flags incompatibles (`0x403` vs `0x3`) et le link
  échoue (`post_link.rs:92-99`). Le hazard est réel ; la donnée non-TLS paie le
  prix de la donnée TLS.
- **Correction** : partitionner sélectivement — `.rodata.<name>` **uniquement**
  pour les globals `is_constant()` **non thread-local** (les constantes
  read-only ne portent jamais `SHF_TLS`), en laissant `.data`/`.bss` et tout
  TLS intacts. Le sous-ensemble read-only est le gros du mort stdlib et il est
  sûr. `(à confirmer : inkwell 0.9 expose `GlobalValue::set_section` +
  `is_constant` — `set_section` est utilisé en `post_link.rs:105`, donc l'API
  existe.)`
- **Réf** : `post_link.rs:80-88, 99-108`, `linker.rs:318`.

### [S3] Désalignement des gates : `--gc-sections` sur tout ELF, sections sur `is_linux` seul
- **Problème** : `-Wl,--gc-sections` part dans la branche `else` (`!is_macos`,
  `linker.rs:315,318,338`), donc aussi sur ELF non-Linux, mais le partitionnement
  `.text` est gaté `is_linux()` (`compiler/pipeline.rs:137`). Sur FreeBSD/autre ELF, le
  GC reçoit un objet mono-`.text` → il ne peut collecter que ce que les `.a`
  natifs (rustc, function-sections par défaut) apportent, jamais le code
  utilisateur mort.
- **Pourquoi** : même cause racine que le finding ICF jumeau — deux gates
  divergents pour un mécanisme qui doit être atomique (flag + sections vont
  ensemble).
- **Correction** : élargir `apply_section_partitioning` à `is_unix() &&
  !is_macos()`, ou restreindre le flag à `is_linux()`. Le partitionnement des
  fonctions est ELF-générique et sûr.
- **Réf** : `compiler/pipeline.rs:137`, `linker.rs:315,338`.

### [S3] Runtime/stdlib natifs Rust : dépend du défaut rustc, non vérifié en toolchain
- **Problème** : le mort du runtime `.axle` est déjà taillé au niveau IR
  (bitcode fusionné → internalize → globaldce, `compiler/pipeline.rs:108-128`),
  mais les
  **noyaux natifs Rust** (`#[axle_native]`, refcount/arena/string) sont liés en
  `.a` opaques. Leur collecte par `--gc-sections` dépend de rustc émettant
  function-sections/data-sections pour ces crates.
- **Pourquoi** : rustc active function-sections par défaut sur la plupart des
  cibles `(à confirmer pour la cible exacte + le profil de build du staticlib)`
  ; si un jour un flag `-C` le désactivait, le mort natif redeviendrait
  non-collectable sans signal.
- **Correction** : figer explicitement `-C function-sections=yes` (et
  `data-sections`) dans `.cargo/config.toml` ou les `RUSTFLAGS` du build des
  crates `axle_runtime`/`axle_stdlib`, pour ne pas dépendre d'un défaut
  implicite. Sinon, documenter la dépendance dans le doc codegen. Aucun des
  deux n'est posé aujourd'hui : `.cargo/config.toml` ne porte que l'alias et
  les rustflags `x86_64-pc-windows-msvc`, et les profils du `Cargo.toml` racine
  ne règlent que `lto` / `codegen-units` / `opt-level`.
- **Réf** : `.cargo/config.toml`, `Cargo.toml` (profils),
  `crates/4-runtime/axle_runtime/build.rs` (émet le bitcode, pas les natifs),
  `crates/4-runtime/axle_runtime/Cargo.toml:8-9`
  (`crate-type = ["staticlib","rlib"]`).

### [S4] Pas de diagnostic `--print-gc-sections` pour auditer le mort réellement collecté
- **Problème** : aucune option d'observabilité. On ne peut pas, en lecture,
  quantifier combien de sections `--gc-sections` supprime réellement vs
  combien survivent (le S2 données).
- **Pourquoi** : le GC est silencieux ; sans `-Wl,--print-gc-sections` la
  mesure de l'efficacité repose sur des diffs de taille de binaire à l'aveugle.
- **Correction** : exposer un sentinel env (comme `AXLE_DEBUG_INFO`,
  `binary/linker/flags.rs:24`, lu `linker.rs:216` et `:341`) qui ajoute
  `-Wl,--print-gc-sections` pour l'audit perf, sans changer le build par défaut.
  Les seules variables d'environnement que l'étage binaire lit aujourd'hui sont
  `AXLE_DEBUG_INFO` et, côté résolution d'archives, `AXLE_STDLIB` /
  `AXLE_RUNTIME` / `AXLE_LIB_DIR` (`binary/lib_lookup.rs:30-31`).
- **Réf** : `linker.rs:216-218, 340-341` (précédent de sentinel env).

---

## Synthèse

| Sévérité | Finding | Gain attendu |
|---|---|---|
| S2 | Data-sections absente → globals morts stdlib survivent | taille binaire (rodata mort) |
| S3 | Gate `--gc-sections`/sections désaligné hors Linux | GC effectif sur tout ELF |
| S3 | Function-sections natif Rust non figé explicitement | robustesse (pas de régression silencieuse) |
| S4 | Aucun `--print-gc-sections` pour mesurer | observabilité perf |

**Verdict** : le GC de **code** est fonctionnel — le partitionnement `.text`
donne à `--gc-sections` la granularité qu'il lui faut. La fuite résiduelle
réelle est la **donnée read-only morte**, non collectée faute de data-sections — bloquée par un hazard TLS
qu'un partitionnement sélectif `.rodata.<name>` pour les globals constants
non-TLS lèverait sans risque. C'est le seul finding à corps (S2) ; le reste
est alignement de gates et observabilité.
