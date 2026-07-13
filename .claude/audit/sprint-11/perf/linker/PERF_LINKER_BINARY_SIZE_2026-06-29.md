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
puis `globaldce` (manuel à `-O0`, via `default<O…>` à `-O≥1`)
(`compiler/pipeline.rs:54-85`). `internalize_post_link` démote maintenant les
**globales** non exportées (skip `External` réel + skip sans initializer) en plus
des fonctions, donc `globaldce` supprime vtables / RTTI / pools de chaînes morts.
Côté linker, `-Wl,--gc-sections` (ELF) / `-Wl,-dead_strip` (Mach-O) sont passés
(`binary/linker.rs:316-322`). **Le contrat anti-bloat fuit encore sur deux
axes** : (a) l'objet émis par inkwell n'est **pas**
`function-sections`/`data-sections`, donc `--gc-sections` est quasi inopérant sur
le code Axle (un seul `.text`) ; (b) la **staticlib runtime Rust** traîne `std` +
`tokio` + `reqwest` dans chaque binaire, même un hello-world.

- **P1 (hot)**
  - **F1** — la staticlib runtime Rust (`libaxle_runtime.a`) embarque std +
    tokio + reqwest → plancher de taille de plusieurs centaines de Ko/Mo dans
    *tout* binaire.
- **P2**
  - **F3** — pas de `function_sections`/`data_sections` sur la `TargetMachine`
    inkwell → `--gc-sections`/`-dead_strip` quasi no-op sur le code Axle.
  - **F4** — pas d'ICF Unix (`--icf=all`) → instanciations monomorphisées
    identiques (HashMap ×12) + thunks vtable identiques non fusionnés (Windows
    `/OPT:ICF` déjà posé).
  - **F6** — `stdlib.bc` compilé à `-O0` dans `build.rs` → blob non optimisé
    embarqué (taille du *compilateur*) et IR plus lourd folded à chaque build
    user `-O0`.
- **P3**
  - **F7** — `link_with_stdlib` (bitcode_link.rs) saute internalize/prune/dce ;
    doc affirme « ready for the final object-file emit » → piège de bloat latent.
  - **F8** — `CodeModel::Small` + `RelocMode::PIC` figés (pas de `-no-pie` /
    static) → surcoût GOT/PLT pour des binaires entièrement statiques.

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

### [P2] — **crates/axle_codegen/src/binary/object.rs:211-220** (et `compiler/pipeline.rs:160-169`, `lib.rs:177-185`)

**Source de bloat.** Aucun des trois sites `create_target_machine`
(`object.rs:211-220`, `pipeline.rs:98-106`, `pipeline.rs:160-169`) n'active
`function-sections`/`data-sections` (l'API inkwell `create_target_machine`
n'expose pas ces `TargetOptions` — à confirmer pour inkwell 0.9). L'objet émis
pour le module utilisateur (qui contient *aussi* le bitcode stdlib/runtime
folded ayant survécu à `globaldce`) place donc **tout le code dans un seul
`.text`** et toutes les const dans un seul `.rodata`. Pour un exécutable, le
GC-root est `main` ∈ `.text` : `-Wl,--gc-sections` (`linker.rs:320`) /
`-Wl,-dead_strip` (`linker.rs:317`) **ne peuvent rien élaguer** sur le code
Axle — la granularité est la section entière, pas la fonction. L'élimination du
code Axle repose donc *intégralement* sur `globaldce` au niveau IR (qui, lui,
rate les globales, cf. F2). Asymétrie nette avec la staticlib Rust (F1) qui,
elle, est `function-sectioned` et profite pleinement de `--gc-sections`.

**Fix.** Émettre l'objet Axle en sections par fonction/donnée pour aligner la
granularité GC sur celle de la staticlib Rust. À défaut d'API inkwell : soit
poser l'attribut de section par fonction au lowering, soit router l'objet final
via un `llc`/passe positionnant `function-sections` (à confirmer faisabilité
sans casser le contrat « codegen lit »). Couplé à F2, rend `--gc-sections`
réellement effectif sur tout le code émis.

**Réduction attendue.** Moyenne — débloque l'élagage linker sur le résidu
stdlib/runtime folded non couvert par `globaldce`, surtout à `-O0`.

**ref.** `object.rs:211-220` ; `pipeline.rs:160-169` ; `linker.rs:316-322` ;
croise F2.

---

### [P2] — **crates/axle_codegen/src/binary/linker.rs:316-322** (Unix ICF)

**Source de bloat.** Aucun *Identical Code Folding* côté Unix/lld. Le commentaire
de `internalize_post_link` mentionne « HashMap × 12 instantiations »
(`post_link.rs:10-11`) : la monomorphisation produit des corps **identiques**
(ou des thunks vtable identiques) pour des instanciations distinctes. Sans ICF,
chaque copie occupe sa place. L'invocation Unix ne passe que `--gc-sections`,
jamais `--icf=all`/`--icf=safe`. Le chemin Windows pose déjà `/OPT:REF,ICF`.

**Fix.** Ajouter `-Wl,--icf=all` (ELF, lld) — ou `--icf=safe` si du code compare
des adresses de fonctions ; `-dead_strip` fait déjà du merge de littéraux côté
Mach-O. ICF fusionne les instanciations monomorphisées identiques et les thunks
de vtables.

**Réduction attendue.** Moyenne sur les programmes génériques-lourds (multiples
instanciations de `HashMap`/collections) ; faible sur le code scalaire.

**ref.** `linker.rs:316-322` ; `post_link.rs:10-11`.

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

### [P3] — **crates/axle_codegen/src/bitcode_link.rs:10-13,23-32,45-72**

**Source de bloat (latent).** `link_with_stdlib` linke le bitcode stdlib dans
le module user **sans** `prune_dead_externals`, `internalize_post_link`, ni
`globaldce` (assumé `bitcode_link.rs:23-32`). La doc de tête le présente
pourtant comme « The result is a single bitcode blob ready for the final
object-file emit » (`bitcode_link.rs:10-13`), contredisant le bloc 23-32 qui le
classe « stdlib-build helpers, not a final user binary ». La voie de production
réelle passe par `with_extra_bitcode` + `prepare_user_module`
(`axle_cli/.../pipeline/mod.rs:250-254`), donc `link_with_stdlib` est
test-only ; mais tout futur appelant qui suivrait la doc embarquerait **le
stdlib entier** (toutes globales + fonctions, External, non DCE'd).

**Fix.** Corriger la doc (CONV-031/035 : décrire l'état réel — voie de test, non
destinée au binaire final) ou router `link_with_stdlib` à travers les mêmes
passes de nettoyage que `prepare_user_module`.

**Réduction attendue.** Nulle aujourd'hui (chemin non productif) ; prévention
d'une régression de bloat ×N.

**ref.** `bitcode_link.rs:10-13,23-32,45-72` ; `pipeline/mod.rs:250-254`.

---

### [P3] — **crates/axle_codegen/src/binary/object.rs:217** (+ `pipeline.rs:166`, `lib.rs:183`)

**Source de bloat.** `RelocMode::PIC` est figé partout (`object.rs:217`,
`pipeline.rs:104,167`, `lib.rs:184`). Pour un exécutable entièrement statique
non-PIE, le PIC impose GOT/PLT et des relocations supplémentaires, gonflant
légèrement `.text`/`.got`/`.plt`. `CodeModel::Small` est en revanche le bon
choix (le plus compact). Le choix PIC est correct par défaut (ASLR, exigé Mach-O
`object.rs` doc-comment du module-emit), mais il n'est pas configurable.

**Fix (optionnel).** Permettre `RelocMode::Static` + `-no-pie` pour une cible
explicitement statique/embarquée (gate CLI), tout en gardant PIC par défaut. À
confirmer : gain réel modeste, à mesurer ; ne pas casser Mach-O (qui exige PIC).

**Réduction attendue.** Faible.

**ref.** `object.rs:217` ; `pipeline.rs:166` ; `lib.rs:183`.

---

## Synthèse priorisée

| # | P | Fichier:ligne | Source de bloat | Fix | Réduction |
|---|---|---|---|---|---|
| F1 | P1 | `linker.rs:222,207-208,323-324` | staticlib runtime Rust tire std+tokio+reqwest dans tout binaire | scinder runtime core/net/async derrière features ; release+strip | Élevée |
| F3 | P2 | `object.rs:211-220`, `pipeline.rs:160-169` | pas de function/data-sections → `--gc-sections` no-op sur code Axle | émettre par-fn/données sections | Moyenne |
| F4 | P2 | `linker.rs:316-322` | pas d'ICF Unix → instanciations/thunks identiques dupliqués (Windows `/OPT:ICF` posé) | `--icf=all` | Moyenne |
| F6 | P2 | `build.rs:224-231`, `emit.rs:89-101` | `stdlib.bc`/`runtime.bc` compilés à `-O0` | builder les blobs à `Os` | Faible |
| F7 | P3 | `bitcode_link.rs:10-13,23-32` | `link_with_stdlib` sans DCE + doc trompeuse | corriger doc / router via nettoyage | Préventif |
| F8 | P3 | `object.rs:217`, `pipeline.rs:166` | PIC figé → surcoût GOT/PLT pour statique | option `Static`/`-no-pie` (gardé PIC défaut) | Faible |

**Croisement sections/LTO.** Les globales non exportées sont désormais
internalisées puis DCE'd par `globaldce` ; le résidu se joue sur F3 (objet non
sectionné → `--gc-sections` no-op sur le code Axle). Pas de LTO inter-archive :
la staticlib Rust (F1) est opaque au pipeline IR — seul `--gc-sections` la
dégraisse (efficace car rustc émet du function-sections), d'où l'asymétrie avec
le code Axle non sectionné (F3). Le pipeline `default<Os>`/`default<Oz>`
(`config.rs:85-86`) couvre l'optimisation de taille intra-module mais ne touche
pas le code de l'archive runtime (F1).
