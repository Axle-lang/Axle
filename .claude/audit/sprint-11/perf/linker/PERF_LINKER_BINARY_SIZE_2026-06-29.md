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
frontières réelles. **Les trois axes de fuite sont désormais fermés** — le
troisième (F1) était mal cadré : `libaxle_runtime.a` (le runtime) ne dépend ni
de `tokio` ni de `reqwest` (`crates/axle_runtime/Cargo.toml` : `libc`,
`parking_lot`, `axle_stdlib_macros`, `axle_common` — rien d'autre) ; c'est
`libaxle_stdlib.a` qui porte `reqwest`+`hyper`+`rustls` derrière la feature
Cargo optionnelle `net` (`default = ["net"]`). Mesuré (cette passe) :
`hello.axle` lié contre la variante `axle_stdlib` avec `net` et contre la
variante `--no-default-features` (sans `net`) produit un binaire **identique
octet pour octet** (`sha256sum` égal, `size` égal) — `--gc-sections` élimine
déjà tout le code reqwest/hyper/rustls mort avant même l'émission finale. Le
plancher de taille redouté par F1 n'existe pas pour le binaire final ;
`libaxle_stdlib.a` (l'archive elle-même, ~41.5 Mo avec `net` contre ~30.4 Mo
sans) et le temps de build d'`axle_stdlib` sont le seul coût réel — un
tradeoff de distribution du toolchain, pas un bug de link :

- **P1 (hot) — mesuré, non-gap pour le binaire final**
  - **F1** — corrigé de cadrage : `libaxle_stdlib.a` (pas `libaxle_runtime.a`)
    porte `reqwest`/`hyper`/`rustls` derrière `net` (défaut activé) ; mesure
    directe (`hello.axle` avec/sans `net`) montre un binaire final
    **identique**, `--gc-sections` prunant déjà tout le code mort. Le seul
    coût réel est l'archive `.a` sur disque / le temps de build stdlib
    (~27 % plus gros avec `net`) — `axle_lsp` opte déjà pour
    `--no-default-features`. Pas d'action requise côté taille du binaire
    livré ; envisager un split lazy uniquement si l'archive/le temps de build
    devient lui-même le point de douleur.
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

### [P1, mesuré — non-gap pour le binaire final] — **crates/axle_stdlib/Cargo.toml** (`net` feature), **crates/axle_codegen/src/binary/linker.rs:320-324**

**Cadrage corrigé.** Ce finding visait à l'origine `libaxle_runtime.a`, mais
`crates/axle_runtime/Cargo.toml` ne liste ni `reqwest` ni `tokio` — ses seules
dépendances sont `libc`, `parking_lot`, `axle_stdlib_macros`, `axle_common`.
Le commentaire `linker.rs:220` (« Pulled in by Rust std + transitive deps
(reqwest, tokio, …) ») documente en réalité pourquoi le chemin **Windows**
lie toujours certains import libs système (`WS2_32`, `BCRYPT`, …) — une
défense pour le cas où le binaire référence effectivement des symboles réseau,
pas une preuve que le runtime les tire. C'est `libaxle_stdlib.a` qui porte
`reqwest`+`hyper`+`rustls`+`h2`, derrière la feature Cargo optionnelle `net`
(`crates/axle_stdlib/Cargo.toml`, `default = ["net"]`).

**Mesure (cette passe).** Deux variantes buildées : `libaxle_stdlib.a` avec
`net` (défaut) et avec `--no-default-features` (sans `net`). L'archive
elle-même diffère notablement (~41.5 Mo vs ~30.4 Mo, soit ~27 % de moins sans
`net`). Mais `tests/samples/compile_pass/hello.axle` lié contre chacune des
deux variantes (même `axle` CLI, même flags, seul `AXLE_LIB_DIR` change)
produit un binaire **identique bit à bit** (`sha256sum` égal, tailles `size`
identiques). `--gc-sections` (déjà posé, `linker.rs`) élimine la totalité du
code reqwest/hyper/rustls quand rien ne le référence, exactement comme prévu
par le mécanisme de sections décrit dans cette même fiche (F3) — il n'y a
donc pas de plancher de taille imposé par `net` sur le binaire final d'un
programme qui ne l'utilise pas.

**Ce qui reste réel.** L'archive `.a` sur disque et le temps de build
d'`axle_stdlib` (~70 s de compile release rien que pour
reqwest+hyper+rustls+h2, selon le commentaire de `Cargo.toml`) — un coût de
distribution du toolchain / CI, pas un coût par-binaire-utilisateur.
`axle_lsp` s'en dégage déjà (`default-features = false`, `axle_lsp/Cargo.toml`)
puisqu'il ne compile jamais d'exécutable utilisateur, seulement
`STDLIB_METADATA`.

**Fix.** Aucun requis côté taille du binaire livré — c'est un non-gap une
fois mesuré. Un split lazy (deux `.a` prébuildés, sélection à la volée selon
que le projet référence des symboles réseau) resterait envisageable
uniquement si l'archive `.a` / le temps de build `axle_stdlib` devenait
lui-même le point de douleur (image d'installation du toolchain, latence CI) —
un chantier @architect distinct de la perf du binaire compilé, à ne rouvrir
que sur cette base.

**Réduction attendue.** Aucune sur le binaire final (déjà optimal via
`--gc-sections`) ; potentiellement ~27 % sur l'archive `.a` / le temps de
build stdlib si le split lazy est un jour justifié.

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
| F1 | **Mesuré — non-gap pour le binaire final** | `axle_stdlib`'s optional `net` feature (reqwest+hyper+rustls), not `axle_runtime` (no tokio/reqwest dependency at all) | Aucune côté binaire livré (`hello.axle` identique bit à bit avec/sans `net`, `--gc-sections` fait le travail) ; l'archive `.a`/temps de build stdlib restent ~27 % plus gros avec `net` — un split lazy resterait envisageable si *ce* coût devient le point de douleur |
| F3 | **Landed** (fonctions, via `post_link`) | — | data-sections reste un non-gap voulu (TLS) |
| F4 | **Landed** (`-Wl,--icf=safe`) | — | none |
| F6 | **Genuinely open** | `stdlib.bc`/`runtime.bc` toujours compilés à `-O0` dans `build.rs` | builder les blobs à `Os` — aucun commit ne l'a touché |
| F7 | **Résolu** | doc corrigée | none |
| F8 | **Landed** pour l'exe finale ELF/Linux | — | blobs bitcode restent `PIC` par construction |

**Ce qui reste réellement ouvert.** F6 (`stdlib.bc`/`runtime.bc` à `-O0`) est
désormais le seul item non traité par cette passe — un changement d'une
ligne dans `axle_stdlib/build.rs`
(`Compiler::new(..).with_opt_level(OptLevel::Os)`) qui reste à faire. F1 est
clos par la mesure : ni un chantier de restructuration runtime, ni une action
requise sur le binaire livré.

**Croisement sections/LTO.** Les globales non exportées sont internalisées
puis DCE'd par `globaldce` ; l'objet Axle est désormais sectionné par fonction
(F3 landed), donc `--gc-sections` opère au même grain que sur la staticlib
Rust (rustc émet du function-sections par défaut) — l'asymétrie précédente
est résorbée. Cette symétrie de grain est précisément ce qui ferme F1 à la
mesure : le résidu reqwest/hyper/rustls non référencé par un `hello.axle` est
élagué comme tout autre code mort, staticlib Rust ou objet Axle. Le résidu de
taille réel restant est désormais concentré sur F6 (`stdlib.bc` non
optimisé), pas sur une fuite runtime ni sur le sectionnement de l'objet Axle.
