# Perf linker — libc/libm statique vs dynamique & staticlib runtime

**Date:** 2026-07-13
**Lens:** liaison statique vs dynamique de libc/libm et du staticlib runtime
(`axle_rt_*`) — démarrage + inlining cross-lib

> Consolidation sprint-12, lentille NEUVE. Lecture seule. Distincte de
> `sprint-11/.../PERF_LINKER_RUNTIME_LINKAGE` (angle « internalisation/inlining
> des symboles runtime ») et de `.../PERF_LINKER_LTO` (angle « runtime opaque
> au plugin LTO ») : ici l'angle est **la nature statique/dynamique de chaque
> lib liée et son impact sur le démarrage (ld.so) et sur l'inlining
> inter-bibliothèques**. Cible : `binary/linker.rs:95-150, 301-351`,
> `binary/lib_lookup.rs`, `runtime/Cargo.toml`, `Cargo.toml` (profils).
> `file:line` réels ; `(à confirmer)` = dépend de la libc système.

---

## Résumé

Le schéma de liaison est **hybride** : les deux staticlibs Axle
(`libaxle_stdlib.a`, `libaxle_runtime.a`) sont liés **statiquement** (résolus
par `find_axle_stdlib`/`find_axle_runtime`, `linker.rs:102-103`, passés comme
inputs objet `linker.rs:331-333`), tandis que **libc/libm/pthread/dl/rt/util
sont dynamiques** (`-lpthread -ldl -lm -lrt -lutil`, `linker.rs:343-347`, sans
`-static`). C'est le bon défaut pour un langage généraliste : le staticlib
runtime évite une `libaxle_runtime.so` à déployer et son indirection PLT, et
libc dynamique évite les écueils du glibc statique (NSS, `dlopen`).

Deux coûts perf en découlent : (a) **démarrage** — ld.so doit mapper et
résoudre libc.so + 4 autres `DT_NEEDED`, tous liés **sans `--as-needed`**
(`linker.rs:343-347`) donc même les inutilisés (`-lutil`, `-lrt` rarement
touchés) deviennent des dépendances dynamiques à charger ; (b) **inlining
cross-lib** — libm dynamique interdit d'inliner `sin`/`cos`/`pow` dans le code
utilisateur (sauf ce que LLVM lowering en intrinsèque, ex. `sqrt`→`sqrtsd`),
et le staticlib runtime, bien que statique, reste **opaque au LTO** (cf. fiche
sprint-11 LTO) donc `__axle_refcount_inc/dec`, `__axle_arena_allocate`,
`len`/concat de string ne s'inlinent jamais dans les boucles chaudes.

Compte : **2 S3 · 2 S4**.

---

## Findings

### [S3] Aucun `--as-needed` — 5 `DT_NEEDED` dont plusieurs jamais référencés
- **Problème** : `-lpthread -ldl -lm -lrt -lutil` sont ajoutés
  **inconditionnellement** (`linker.rs:343-347`), sans `-Wl,--as-needed`. Sur
  glibc moderne, `pthread`/`dl`/`rt` sont largement fusionnés dans libc.so ;
  `-lutil` n'est presque jamais référencé par un programme Axle. Sans
  `--as-needed`, chaque `-l` produit une entrée `DT_NEEDED` **même si aucun
  symbole n'est tiré** → ld.so mappe et versionne des libs mortes au démarrage.
- **Pourquoi** : `--as-needed` demande au linker de n'émettre `DT_NEEDED` que
  pour les libs fournissant un symbole effectivement référencé. Le coût est un
  démarrage plus court (moins de `.so` à `mmap`/relocate) et une section
  dynamique plus petite. Le comment (`linker.rs:336-342`) garde ces `-l`
  explicites « pour musl/static-glibc » — légitime, mais `--as-needed` est
  compatible avec ce besoin (il n'enlève que les libs sans référence).
- **Correction** : encadrer les libs système par `-Wl,--as-needed …
  -Wl,--no-as-needed`, ou globalement `--as-needed`. Zéro régression
  fonctionnelle (une lib réellement utilisée reste liée), gain de démarrage
  mesurable sur un binaire court.
- **Réf** : `linker.rs:336-347`.

### [S3] libm dynamique bloque l'inlining des transcendantes en boucle chaude
- **Problème** : libm étant liée dynamiquement (`-lm`, `linker.rs:345`), un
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
- **Réf** : `linker.rs:345`, `declare.rs:49-58` (`@link_name` → symbole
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
  une cible **musl-static** dédiée (le comment `linker.rs:336-342` la note
  comme non supportée aujourd'hui : per-target crt/lib-list manquant). C'est un
  chantier cible, pas un flag. Documenter comme suivi.
- **Réf** : `linker.rs:293-300, 336-342`.

### [S4] Staticlib runtime statique mais opaque au LTO — inlining hot-path perdu (renvoi)
- **Problème** : `libaxle_runtime.a` est lié statiquement (bon : pas de
  `.so`/PLT runtime) mais reste un `.a` opaque au niveau IR — les kernels
  natifs `#[axle_native]` (refcount, arena, string) ne s'inlinent jamais dans
  le code utilisateur.
- **Pourquoi** : statique ≠ visible au LTO. Le staticlib est lié en **objet
  déjà compilé** par lld, sans plugin bitcode. C'est la fuite perf n°1 déjà
  documentée en profondeur (sprint-11 LTO) — reprise ici seulement pour
  clôturer la lentille « statique/dynamique » : le staticlib gagne l'absence
  d'indirection dynamique, mais pas l'inlining.
- **Correction** : **hors scope** de cette fiche (voir
  `sprint-11/.../PERF_LINKER_LTO`). Ne pas re-trancher ici.
- **Réf** : `runtime/Cargo.toml:8-9` (`staticlib`), fiche sprint-11 LTO.

---

## Synthèse

| Sévérité | Finding | Gain attendu |
|---|---|---|
| S3 | Pas de `--as-needed` — `DT_NEEDED` morts | démarrage (moins de `.so`) |
| S3 | libm dynamique bloque inline transcendantes | hot-loop math (via intrinsèques) |
| S4 | libc dynamique → coût ld.so fixe (musl-static = chantier) | démarrage binaires courts |
| S4 | Staticlib runtime opaque au LTO (renvoi sprint-11) | — (hors scope) |

**Verdict** : le schéma hybride (staticlibs Axle statiques + libc/libm
dynamiques) est le bon défaut et supprime déjà l'indirection dynamique du
runtime. Le gain **actionnable immédiat** est `--as-needed` (démarrage, zéro
risque). L'inlining des transcendantes passe par favoriser les intrinsèques
LLVM plutôt que les appels libm. La liaison entièrement statique (musl) est un
chantier cible, pas un flag, et le glibc statique est à proscrire. L'opacité
LTO du staticlib runtime reste le levier de fond, traité ailleurs.
