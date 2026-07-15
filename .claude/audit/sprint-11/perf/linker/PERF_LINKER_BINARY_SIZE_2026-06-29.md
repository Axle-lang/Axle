# Perf linker — Taille du binaire

**Date:** 2026-06-29
**Lens:** perf

> Consolidation sprint-11 (lentille TAILLE DU BINAIRE). Aucune feature, aucun
> edit. Citations `fichier:ligne` réelles, hypothèses marquées `(à confirmer)`.
> Croise les findings sections/LTO avec le pipeline d'émission objet + l'embed
> bitcode stdlib/runtime.

---

## Résumé

La chaîne possède déjà une élimination de stdlib mort **au niveau IR** :
`prepare_user_module` fait `prune_dead_externals` + `internalize_post_link`
puis `globaldce` (à chaque niveau `-O`, pas seulement `-O0`)
(`compiler/pipeline.rs`). `internalize_post_link` démote les
**globales** non exportées (skip `External` réel + skip sans initializer) en plus
des fonctions, donc `globaldce` supprime vtables / RTTI / pools de chaînes morts.
Côté linker, `-Wl,--gc-sections` (ELF) / `-Wl,-dead_strip` (Mach-O) sont passés,
et l'objet ELF est désormais sectionné par fonction en post-traitement
(`post_link::apply_section_partitioning`), donnant à `--gc-sections` des
frontières réelles. **Deux des trois axes de fuite sont fermés** ; le troisième
(la staticlib runtime Rust) reste ouvert par nature — c'est une dépendance
d'écosystème, pas un flag :

- **P1 (hot) — genuinely open**
  - **F1** — la staticlib runtime Rust (`libaxle_runtime.a`) embarque std +
    tokio + reqwest → plancher de taille de plusieurs centaines de Ko/Mo dans
    *tout* binaire. Aucun commit ne l'a touché ; nécessite de scinder le
    runtime en `core`/`net`/`async` derrière des features Cargo.
- **P2 — mostly landed**
  - **F3** — `function_sections` landed pour les **fonctions** via
    `post_link::apply_section_partitioning` (pas via la `TargetMachine`
    inkwell, qui n'expose toujours pas ce réglage) ; `data_sections` reste
    un non-gap voulu (une globale thread-local sectionnée casserait son
    flag TLS).
  - **F4** — ICF Unix landed (`-Wl,--icf=safe`, pas `--icf=all` — préserve
    l'identité de pointeur de fonction sous monomorphisation).
  - **F6** — genuinely open : `stdlib.bc`/`runtime.bc` restent compilés à
    `-O0` dans `build.rs` (aucun commit ne les bascule à `Os`).
- **P3**
  - **F7** — résolu : le doc-comment de `bitcode_link.rs` décrit
    correctement `link_with_stdlib` comme un helper test-only qui diverge
    délibérément de `prepare_user_module` (plus de « ready for the final
    object-file emit » trompeur).
  - **F8** — landed pour l'exécutable final ELF/Linux : `RelocMode::Static`
    + `-no-pie` via `Compiler::with_final_exe`/`reloc_mode()` ; les blobs
    bitcode restent `PIC` par construction (`Compiler::blob_compiler`).

---

## Findings

### [P1] — **crates/axle_codegen/src/binary/linker.rs:222,207-208,323-324**

**Source de bloat.** La staticlib runtime est une staticlib **Rust** : le
commentaire `// Pulled in by Rust std + transitive deps (reqwest, tokio, …).`
(`linker.rs:222`) confirme que le runtime tire `std` + l'écosystème async/HTTP.
Elle est liée inconditionnellement dans chaque binaire
(`configure_unix_linker` `linker.rs:323-324`, `configure_windows_linker`
`linker.rs:207-208`), runtime + stdlib natifs compris. Même un `hello world`
sans réseau paie ce plancher : tokio (reactor, scheduler), reqwest (TLS,
HTTP), et tout le runtime Rust (panic/unwind, fmt, alloc) traversent l'archive.
L'`--gc-sections` (`linker.rs:320`) limite les dégâts car rustc compile par
défaut en `function-sections` (chaque fn = sa section, donc l'éditeur de liens
peut élaguer les fns non atteintes), mais ce qui est *atteint* depuis l'init
du runtime (et tokio/reqwest si une seule API stdlib les référence) reste
collé. C'est de loin le premier contributeur de taille (à confirmer : mesurer
`size hello` vs un binaire sans appel net/async ; ordre attendu : centaines de
Ko à plusieurs Mo).

**Fix.** Découper le runtime en `core` (arène/refcount/exception/FFI minimal,
toujours lié) et modules optionnels `net`/`async`/`http` derrière des features
Cargo, tirés uniquement quand le binaire référence ces symboles (cf. mémoire
*stdlib native→Axle migration* : ce qui doit rester natif). Le strip complet
(`--strip-all` en release) est déjà posé ; l'ICF Unix (F4) réduirait encore le
résidu Rust. Vérifier aussi que la staticlib runtime est buildée en `release` +
`-C strip` (sinon symboles + debug Rust embarqués).

**Réduction attendue.** Élevée — la suppression du chemin tokio/reqwest pour
les binaires qui ne l'utilisent pas peut diviser par 2-10× la taille d'un
petit binaire (à confirmer par mesure).

**ref.** `linker.rs:222,207-208,323-324` ; mémoire `stdlib-native-to-axle-migration`.

---

### [P2, landed pour les fonctions] — **crates/axle_codegen/src/post_link.rs `apply_section_partitioning`** (et `object.rs`, `linker.rs` `LINKER_GC_SECTIONS`)

**État.** Les trois sites `create_target_machine` n'activent toujours pas
`function-sections`/`data-sections` (l'API inkwell 0.9 n'expose pas ces
`TargetOptions`) — mais le gap est fermé par un mécanisme différent :
`post_link::apply_section_partitioning` tague chaque fonction **définie**
`.text.<name>` en post-traitement du module IR (ELF, gated par
`TargetSpec::is_linux`, après `internalize_post_link` + `globaldce` donc
seuls les survivants sont sectionnés). `-Wl,--gc-sections`
a désormais des frontières au grain fonction sur l'objet Axle, y compris le
résidu stdlib/runtime folded non couvert par `globaldce` seul.

Les **data** restent en un seul bloc par choix délibéré : une globale
thread-local (`axle_arena_cursor`, `SHF_TLS`) sectionnée en `.data.<name>`
casserait son flag TLS au merge linker. Ce n'est pas un résidu à fermer.

**ref.** `post_link.rs::apply_section_partitioning` ; `object.rs` ;
`linker.rs` (`LINKER_GC_SECTIONS`).

---

### [P2, landed] — **crates/axle_codegen/src/binary/linker.rs `LINKER_ICF_SAFE`** (Unix ICF)

**État.** `-Wl,--icf=safe` est posé sur le chemin Unix
(`flags::LINKER_ICF_SAFE`), fusionnant les instanciations monomorphisées
identiques (le commentaire de `internalize_post_link` cite « HashMap × 12
instantiations ») et les thunks vtable identiques. `safe` (et non `all`)
est le choix retenu : il préserve l'identité de pointeur de fonction que
`all` risquerait de casser. Le chemin Windows pose déjà `/OPT:REF,ICF`.

**ref.** `linker.rs` (`LINKER_ICF_SAFE`) ; `post_link.rs`.

---

### [P2] — **crates/axle_stdlib/build.rs:224-231** (+ `crates/axle_codegen/src/compiler/emit.rs:89-101`)

**Source de bloat.** `stdlib.bc` est produit via `Compiler::new(module_path)`
sans `with_opt_level` (`build.rs:224`), puis `merge_bitcodes`
(`build.rs:229-231`) lui aussi sur un `Compiler::new` par défaut. Or
`Compiler::new` initialise `opt_level: OptLevel::O0` (`compiler/mod.rs:60`) et
`compile_hir_to_bitcode` n'exécute `run_passes` qu'au niveau configuré
(`emit.rs:99` ; no-op à `-O0` via `enables_passes` `config.rs:41-43`). Le
`stdlib.bc` embarqué (`axle_stdlib/src/lib.rs:48`, `include_bytes!`) est donc
**IR non optimisé** : (a) il gonfle la taille du *binaire compilateur* lui-même,
(b) à chaque build utilisateur `-O0`, c'est cet IR brut qui est folded puis émis
(seul `globaldce` le dégraisse, pas d'inlining/DCE intra-fonction).

**Fix.** Compiler `stdlib.bc`/`runtime.bc` à `Os` dans les `build.rs`
(`Compiler::new(..).with_opt_level(OptLevel::Os)`), pour embarquer un IR déjà
nettoyé. Ne change pas la sémantique (le blob reste relocatable, bodies
`External` requis pour la résolution post-link — `mod.rs:36-38`).

**Réduction attendue.** Faible sur le binaire user (`globaldce` masque une part)
mais réelle sur la taille du *compilateur* et sur les builds user `-O0`.

**ref.** `build.rs:224-231` ; `emit.rs:89-101` ; `lib.rs:48` ; `config.rs:41-43`.

---

### [P3, résolu] — **crates/axle_codegen/src/bitcode_link.rs**

**État.** Le doc-comment de tête décrit désormais correctement l'état
réel : `link_with_stdlib` et `merge_bitcodes` sont explicitement présentés
comme des helpers de build stdlib / test-only, qui divergent
**délibérément** de `prepare_user_module` (pas de layout pin, pas de
prune/internalize — parce que le blob stdlib doit garder tout corps
`External` pour la résolution post-link côté utilisateur). Plus de
formulation trompeuse (« ready for the final object-file emit »). La voie
de production reste `with_extra_bitcode` + `prepare_user_module`.

**ref.** `bitcode_link.rs` (module doc).

---

### [P3, landed] — **`Compiler::reloc_mode()` / `with_final_exe`**

**État.** `RelocMode::Static` + `-no-pie` sont posés pour une exécutable
finale ELF/Linux (`Compiler::with_final_exe(true)`, le chemin CLI
`axle build`/`axle run`) — supprimant le surcoût GOT/PLT pour ce cas.
`RelocMode::PIC` reste le défaut pour tout le reste : macOS, Windows, les
artefacts relogeables (`--emit=object|asm`), et les blobs bitcode
stdlib/runtime (`Compiler::blob_compiler` le pin inconditionnellement,
même si le `Compiler` source était `with_final_exe(true)`).
`CodeModel::Small` reste inchangé (déjà le bon choix).

**ref.** `compiler/mod.rs::reloc_mode`, `compiler/emit.rs::blob_compiler`,
`binary/linker.rs` (`LINKER_NO_PIE`).

---

## Synthèse priorisée

| # | État | Source de bloat | Action restante |
|---|---|---|---|
| F1 | **Genuinely open** | staticlib runtime Rust tire std+tokio+reqwest dans tout binaire | scinder runtime core/net/async derrière features Cargo ; aucun commit ne l'a touché |
| F3 | **Landed** (fonctions, via `post_link`) | — | data-sections reste un non-gap voulu (TLS) |
| F4 | **Landed** (`-Wl,--icf=safe`) | — | none |
| F6 | **Genuinely open** | `stdlib.bc`/`runtime.bc` toujours compilés à `-O0` dans `build.rs` | builder les blobs à `Os` — aucun commit ne l'a touché |
| F7 | **Résolu** | doc corrigée | none |
| F8 | **Landed** pour l'exe finale ELF/Linux | — | blobs bitcode restent `PIC` par construction |

**Ce qui reste réellement ouvert.** F1 (staticlib runtime Rust) et F6
(`stdlib.bc`/`runtime.bc` à `-O0`) sont les deux seuls items non traités par
cette passe — le premier est un chantier de restructuration du runtime
(features Cargo, hors du scope purement linker/codegen), le second un
changement d'une ligne dans `axle_stdlib/build.rs`
(`Compiler::new(..).with_opt_level(OptLevel::Os)`) qui reste à faire.

**Croisement sections/LTO.** Les globales non exportées sont internalisées
puis DCE'd par `globaldce` ; l'objet Axle est désormais sectionné par fonction
(F3 landed), donc `--gc-sections` opère au même grain que sur la staticlib
Rust (rustc émet du function-sections par défaut) — l'asymétrie précédente
est résorbée. Pas de LTO inter-archive : la staticlib Rust (F1) reste opaque
au pipeline IR, seul `--gc-sections` la dégraisse. Le pipeline
`default<Os>`/`default<Oz>` (`config.rs:85-86`) couvre l'optimisation de
taille intra-module mais ne touche pas le code de l'archive runtime (F1) —
le résidu de taille réel est désormais concentré sur F1 (runtime Rust) et F6
(`stdlib.bc` non optimisé), pas sur le sectionnement de l'objet Axle.
