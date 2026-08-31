# Perf linker — libc/libm statique vs dynamique & staticlib runtime

**Date:** 2026-07-13
**Lens:** liaison statique vs dynamique de libc/libm et du staticlib runtime
(`axle_rt_*`) — démarrage + inlining cross-lib

> Consolidation sprint-12, lentille NEUVE. Lecture seule. Distincte de
> `sprint-11/.../PERF_LINKER_RUNTIME_LINKAGE` (angle « internalisation/inlining
> des symboles runtime ») et de `.../PERF_LINKER_LTO` (angle « runtime opaque
> au plugin LTO ») : ici l'angle est **la nature statique/dynamique de chaque
> lib liée et son impact sur le démarrage (ld.so) et sur l'inlining
> inter-bibliothèques**. Cible : `binary/linker.rs:95-150, 293-371`,
> `binary/lib_lookup.rs`, `crates/4-runtime/axle_runtime/Cargo.toml`,
> `Cargo.toml` (profils).
> `file:line` réels ; `(à confirmer)` = dépend de la libc système.

---

## Résumé

Le schéma de liaison est **hybride** : les deux staticlibs Axle
(`libaxle_stdlib.a`, `libaxle_runtime.a`) sont liés **statiquement** (résolus
par `find_axle_stdlib`/`find_axle_runtime`, `binary/lib_lookup.rs:103,107`,
passés comme inputs objet `linker.rs:352-354`), tandis que
**libc/libm/pthread/dl/rt/util sont dynamiques**
(`-lpthread -ldl -lm -lrt -lutil`, `linker.rs:364-368`, sans
`-static`). C'est le bon défaut pour un langage généraliste : le staticlib
runtime évite une `libaxle_runtime.so` à déployer et son indirection PLT, et
libc dynamique évite les écueils du glibc statique (NSS, `dlopen`).

Le coût de **démarrage** est borné : `-Wl,--as-needed` (`LINKER_AS_NEEDED`,
`binary/linker/flags.rs:59`) est émis **avant** tout `-l` (`linker.rs:334`, avec
sa justification d'ordonnancement `:331-333` et un test de régression d'ordre
`linker.rs:576-615`), donc une lib dont aucun symbole n'est référencé ne produit
pas de `DT_NEEDED`. Reste le coût d'**inlining cross-lib** : libm dynamique
interdit d'inliner `sin`/`cos`/`pow` dans le code utilisateur (sauf ce que le
lowering LLVM matérialise en intrinsèque, ex. `sqrt`→`sqrtsd`).

Compte : **1 S3 · 2 S4**.

---

## Findings

### [S3] libm dynamique bloque l'inlining des transcendantes en boucle chaude
- **Problème** : libm étant liée dynamiquement (`-lm`, `linker.rs:366`), un
  appel `sin`/`cos`/`pow`/`exp` dans une boucle utilisateur reste un appel
  externe via PLT — LLVM ne peut pas l'inliner ni le constant-folder au link.
  Seules les fonctions que le lowering LLVM reconnaît comme intrinsèques
  (`sqrt`→`sqrtsd`, `fabs`, `fma` si `-mfma`) échappent à l'indirection.
- **Pourquoi** : l'inlining/constant-fold d'une routine math exige que son
  corps soit visible dans l'unité optimisée. Une libm statique **avec plugin
  LTO** l'ouvrirait ; une libm statique **sans** LTO permettrait au moins l'ICF
  et le `--gc-sections` de tailler le mort, mais pas l'inlining. La vraie
  bascule perf est un LTO cross-lib, hors scope de cette fiche (voir sprint-11
  LTO).
- **Correction** : à court terme, s'assurer que le maximum de math passe par
  les **intrinsèques LLVM** (stampées en amont, contrat CONV-001) plutôt que
  par des appels `@link_name` vers libm, pour que le lowering les matérialise
  en instructions plutôt qu'en `call`. À moyen terme : offrir un profil
  `-static` + LTO libm `(à confirmer : nécessite libm statique disponible)`.
- **Réf** : `linker.rs:366`, `declare.rs:61-71` (`@link_name` → symbole
  externe), fiche sprint-11 LTO.

### [S4] libc dynamique → coût de démarrage ld.so fixe, non éliminé pour les binaires courts
- **Problème** : chaque binaire Axle dépend de libc.so ; ld.so doit le
  `mmap`/relocate/résoudre au démarrage. Pour un outil CLI court-l-lived, ce
  coût fixe (~ms) domine le temps utile.
- **Pourquoi** : un exécutable **entièrement statique** (`-static`, musl)
  supprime ld.so → démarrage quasi-instantané. Mais le glibc statique est
  déconseillé (NSS/`getaddrinfo`/`dlopen` cassés), et le chemin actuel assume
  glibc + crt injectés par le driver (`linker.rs:293-300`) — un `-static`
  glibc n'est pas sûr.
- **Correction** : ne **pas** forcer `-static` sur glibc. Le levier propre est
  une cible **musl-static** dédiée (le comment `linker.rs:357-363` la note
  comme non supportée aujourd'hui : per-target crt/lib-list manquant). C'est un
  chantier cible, pas un flag. Documenter comme suivi.
- **Réf** : `linker.rs:293-300, 357-363`.

### [S4] Staticlib runtime opaque au LTO — sauf les feuilles importées en IR (renvoi)
- **Problème** : `libaxle_runtime.a` est lié statiquement (bon : pas de
  `.so`/PLT runtime) et reste un `.a` opaque au niveau IR **pour tout ce qui
  n'est pas déclaré feuille**. La brèche existe : `Compiler::import_native_ir`
  (`compiler/pipeline.rs:217`, appelé `:90`) importe l'IR de feuilles nommées en
  `available_externally` via `axle_codegen_kernel::native_ir`, ce qui les rend
  inlinables. Source de vérité de la liste :
  `axle_runtime/build.rs:30` (`NATIVE_IR_LEAVES`) et `:63` (`LINKONCE_IR_LEAVES`)
  — `axle_shared_alloc`, `axle_shared_free`, `axle_shared_dealloc`,
  `axle_shared_downgrade`, `axle_weak_upgrade`, `axle_string_free`,
  `axle_string_byte_len`, `axle_string_byte_at`, plus le `linkonce_odr`
  `axle_sdiv_magic`. **Ni l'arène ni le concat de string n'y sont**, et l'import
  est gaté `-O ≥ 1` **et** cible hôte exacte (`pipeline.rs:230-233`) : un build
  `-O0` ou croisé appelle toujours à travers l'archive opaque.
- **Pourquoi** : statique ≠ visible au LTO. Hors des feuilles importées, le
  staticlib est lié en **objet déjà compilé** par lld, sans plugin bitcode : le
  staticlib gagne l'absence d'indirection dynamique, mais pas l'inlining.
- **Correction** : **hors scope** de cette fiche (voir
  `sprint-11/.../PERF_LINKER_LTO`). Ne pas re-trancher ici.
- **Réf** : `crates/4-runtime/axle_runtime/Cargo.toml:8-9` (`staticlib`),
  `compiler/pipeline.rs:217-233`, `axle_runtime/build.rs:30,63`.

---

## Synthèse

| Sévérité | Finding | Gain attendu |
|---|---|---|
| S3 | libm dynamique bloque inline transcendantes | hot-loop math (via intrinsèques) |
| S4 | libc dynamique → coût ld.so fixe (musl-static = chantier) | démarrage binaires courts |
| S4 | Staticlib runtime opaque au LTO hors feuilles importées (renvoi sprint-11) | — (hors scope) |

**Verdict** : le schéma hybride (staticlibs Axle statiques + libc/libm
dynamiques) est le bon défaut et supprime déjà l'indirection dynamique du
runtime ; `--as-needed` borne en plus les `DT_NEEDED` au strictement référencé.
L'inlining des transcendantes passe par favoriser les intrinsèques LLVM plutôt
que les appels libm. La liaison entièrement statique (musl) est un chantier
cible, pas un flag, et le glibc statique est à proscrire. L'opacité LTO du
staticlib runtime reste le levier de fond hors des feuilles nommées dans
`NATIVE_IR_LEAVES`, traité ailleurs.
