# Perf linker — LTO & inlining cross-module

**Date:** 2026-06-29
**Lens:** perf

## Résumé

Audit ciblé sur la fusion bitcode (`extra_bitcodes` → `link_in_module`) et
le chaînage `compiler::{pipeline,emit}` / `bitcode_link.rs`, vue sous l'angle
*LTO / inlining cross-module*. La mécanique IR-merge est correcte et bien
pensée (internalize-after-link + globaldce avant le pipeline `default<O…>`),
mais **un demi du runtime n'entre jamais dans l'ensemble LTO** : seules les
classes `.axle` du runtime/stdlib sont expédiées en bitcode ; les noyaux
Rust `#[axle_native]` (refcount, arena, string, kernels collections) restent
des `.a` opaques liés par lld sans plugin LTO. Pour un langage no-GC bas
niveau, c'est la plus grosse fuite de perf : `__axle_refcount_inc/dec`,
`__axle_arena_allocate`, `len`, concat de string ne s'inlinent jamais dans
les boucles chaudes utilisateur.

Compte : **2 P1-hot · 3 P2 · 3 P3** (dont 1 point fort à préserver).

- **P1** — Les noyaux runtime Rust (refcount/arena/string) sont opaques au LTO : jamais expédiés en bitcode → zéro inlining dans le hot path utilisateur.
- **P1** — Aucun LTO au lien lld (pas de plugin/`-flto`) : le merge IR est le seul canal d'inlining, et il exclut tout le natif Rust (`libaxle_runtime.a` + `libaxle_stdlib.a`).
- **P2** — Pas de `alwaysinline` stampé sur les feuilles stdlib chaudes franchissant la frontière de module.

---

## Findings

### [P1] — **crates/axle_cli/src/pipeline/mod.rs:253-254** (+ `crates/axle_runtime/build.rs:109-125`, `crates/axle_runtime/src/lib.rs:46`)

**Gap.** Le pipeline utilisateur ne fold dans le module LLVM que deux blobs :
`axle_stdlib::STDLIB_BITCODE` et `axle_runtime::RUNTIME_BITCODE`. Or
`RUNTIME_BITCODE` ne contient **que** le bitcode Axle-IR des classes
`axle_runtime/axle/*.axle` (Exception & co. — `emit_bitcode` ne compile que
les HIR issus des `.axle`, build.rs:109-125). Les implémentations réellement
chaudes du runtime — `__axle_refcount_inc/dec`, `__axle_arena_allocate`,
`__axle_string_*`, mutex, etc. — sont écrites en Rust (`#[axle_native]`),
compilées par rustc dans `libaxle_runtime.a` et liées **comme code objet
opaque** par lld (linker.rs:325). Idem pour les shims natifs de la stdlib
(`libaxle_stdlib.a`). Conséquence : quand `default<O3>` tourne sur le module
fusionné (pipeline.rs:62-83 → emit.rs:64-66), chaque
`call @__axle_refcount_inc(...)` vise un `declare` externe. L'inliner ne peut
ni l'inliner dans une boucle, ni **éliminer une paire inc/dec redondante**,
ni replier un `len()` en charge constante, ni propager `!nonnull` à travers.
C'est la fuite LTO #1 pour un langage à comptage de références.

**Fix.** Expédier aussi le natif Rust en bitcode et le folder via
`extra_bitcodes` (le mécanisme existe déjà, mod.rs:98-103) :
- compiler `axle_runtime` / `axle_stdlib` natifs avec `RUSTFLAGS` portant
  `-Cembed-bitcode=yes` (ou `--emit=llvm-bc` dans leur build) et exposer un
  `RUNTIME_NATIVE_BITCODE` / `STDLIB_NATIVE_BITCODE` `include_bytes!`'d, puis
  `.with_extra_bitcode(...)` dans `make_compiler`.
- Côté Axle, marquer les feuilles (refcount inc/dec, arena bump-alloc, `len`)
  `#[inline(always)]` Rust pour qu'elles arrivent `alwaysinline` dans le
  bitcode et soient inlinées post-merge.
Le contrat « sema décide » reste respecté : on ne change pas le codegen, on
élargit l'ensemble de modules que le New Pass Manager voit.

**Gain attendu.** Élevé sur tout code refcount/alloc-intensif :
suppression des paires inc/dec dans les boucles (LICM + DCE une fois le corps
visible), inlining du bump-allocator (`arena_allocate` devient un add+cmp),
repli des bornes/len. Ordre de grandeur attendu : −15 à −40 % sur des boucles
serrées manipulant des objets `HeapShared`/arène. C'est l'avantage structurel
« plus d'info que C++ » de overview.md:96-98 qui ne se concrétise pas
aujourd'hui faute de corps visible.

**Ref.** `.claude/docs/codegen/optimization/overview.md` §"Why attach so much" ; `CLAUDE.md` (axle_runtime = arena/refcount/mutex/FFI staticlib).

---

### [P1] — **crates/axle_codegen/src/binary/linker.rs:313-343**

**Gap.** L'invocation lld ne demande **aucun LTO** : `configure_unix_linker`
passe `-fuse-ld=lld`, `--gc-sections`, `--strip-debug` et les libs ; pas de
`-flto`, pas de `-Wl,--lto-O3`, pas de plugin gold/LLVM. Le côté Windows
(`configure_windows_linker`, linker.rs:205-236) idem. Donc même si
`libaxle_runtime.a` / `libaxle_stdlib.a` embarquaient du bitcode (cf. P1
précédent), lld ne l'optimiserait pas avec l'objet utilisateur, car ce dernier
est émis **entièrement codegen'd** (`FileType::Object`, object-emit.md:62-63)
avant le lien. Le seul canal d'inlining cross-module est donc le merge IR
`link_in_module` — qui, on l'a vu, exclut tout le natif Rust. Il n'existe
aucune optimisation entre le code utilisateur et les staticlibs Rust.

**Fix.** Deux voies, par ordre de coût croissant :
1. **(recommandé, chirurgical)** rester au niveau IR-merge et y intégrer le
   natif (finding P1 ci-dessus). Aucune dépendance plugin, aucun changement de
   `FileType`.
2. **(lourd)** LTO au lien : émettre la TU utilisateur en bitcode
   (`-Cembed-bitcode`/objet-bitcode) + lier avec `-flto -Wl,--lto-O3` et le
   plugin LLVM, runtime/stdlib compilés `-Clinker-plugin-lto`. Donne le LTO
   complet (y compris devirtualisation cross-`.a`) mais ajoute une dépendance
   plugin sur tous les triples et alourdit le lien.

**Gain attendu.** La voie (1) capture l'essentiel du gain runtime sans surcoût
de lien. La voie (2) ajoute marginalement (devirt vtable cross-module, ICP)
mais explose le temps de lien — réservée à un futur `-Ofull`.

**Ref.** `.claude/docs/codegen/binary/object-emit.md` ; `binary/linker.md`.

---

### [P2] — **crates/axle_codegen/src/post_link.rs:25-38** (+ `optimization/attrs/inline_hint.rs`)

**Gap.** `internalize_post_link` démote tout sauf `main` en `Internal`, ce qui
laisse l'inliner de `default<O3>` libre d'inliner+supprimer les corps stdlib.
Bon point. Mais l'inlining reste piloté par le **modèle de coût** de LLVM :
une feuille stdlib chaude mais non triviale (probing de HashMap, append de
StringBuilder, accesseur `Option.isSome`) peut franchir le seuil et **ne pas
être inlinée** même quand elle est appelée dans une boucle utilisateur. Rien
ne stampe `alwaysinline` sur ces feuilles côté sema pour forcer la décision
post-merge — le mécanisme `InlineHint` existe pourtant
(`attrs/inline_hint.rs`, overview.md:18) et serait le canal CONV-001 correct
(fait stampé en sema, lu par codegen). (à confirmer : si sema stampe déjà des
hints sur des corps stdlib via `inline_decision`.)

**Fix.** Étendre l'analyse sema d'inlining pour stamper
`inline_hint=AlwaysInline` sur les fonctions stdlib feuilles « petites et
chaudes » (taille ≤ seuil `axle_common::limits`, sans boucle), de sorte que le
merge IR les inline systématiquement dans le hot path. Pur fait sema, lu par
`attrs/inline_hint.rs`.

**Gain attendu.** Moyen et ciblé : élimine les appels résiduels dans les
boucles collection-/string-lourdes que le modèle de coût refuse aujourd'hui.

**Ref.** `.claude/docs/codegen/optimization/overview.md` (attrs/inline_hint) ; CONV-001.

---

### [P2] — **crates/axle_codegen/src/bitcode_link.rs:70,98** (+ `compiler/emit.rs:99`)

**Gap.** `merge_bitcodes` et `link_with_stdlib` appellent `run_passes` sur le
module fusionné, et `compile_hir_to_bitcode` aussi (emit.rs:99). Mais les
deux build scripts (`axle_stdlib/build.rs:237,252`,
`axle_runtime/build.rs:116,122`) construisent via `Compiler::new(...)` qui
**défaut à O0** (mod.rs:60) → `run_passes` court-circuite (pipeline.rs:180).
Donc `stdlib.bc` / `runtime.bc` sont émis **non optimisés**, et la totalité
(~400 KB+ d'IR stdlib, cf. overview.md:91) est ré-optimisée *fat-LTO* à
**chaque** compile utilisateur `-O≥1`. C'est correct pour la perf runtime
(l'inliner voit les sites d'appel utilisateur), mais c'est une taxe
compile-time récurrente, et les `run_passes` au build sont du code mort
(commentaire bitcode_link.rs:66-71 trompeur : « cross-module inlining fire »
ne tire jamais à O0).

**Fix.** Pré-optimiser le bitcode **par module** au build stdlib/runtime
(`Compiler::new(...).with_opt_level(O2)` pour `compile_hir_to_bitcode`), ce
qui simplifie une fois pour toutes les corps tout en gardant les feuilles
`alwaysinline` inlinables côté utilisateur. Réduit l'IR à ré-optimiser à
chaque compile sans sacrifier l'inlining (le `default<O…>` utilisateur
re-tourne de toute façon). Corriger le commentaire « no-op at -O0 ».

**Gain attendu.** Pas de gain runtime direct (l'opt utilisateur domine) ;
gain compile-time per-build, surtout en boucle de dev / harness de test qui
recompilent souvent. Marginal sur le binaire final.

**Ref.** `.claude/docs/codegen/optimization/overview.md` §"pass pipeline per opt level".

---

### [P2] — **crates/axle_codegen/src/compiler/pipeline.rs:36,206-212** (asymétrie target-features sur bitcode folé)

**Gap.** `compile_module` stampe les attrs per-fn `target-cpu`/`target-features`
host **uniquement sur les fonctions utilisateur** qu'il génère (pipeline.rs:36).
Le bitcode stdlib/runtime parsé dans `link_extra_bitcodes` (pipeline.rs:122-138)
a été émis générique (build O0, attrs vides) : ses fonctions n'ont **aucun**
attr `target-features`. Une fonction stdlib chaude qui **survit à l'inlining**
(trop grosse, ex. opération bulk de collection) est alors codegen'd pour le CPU
générique même en `-O3 --target host`, ratant AVX2/SSE4. (à confirmer : LLVM
fait normalement retomber les fonctions sans attr sur le feature-set de la
`TargetMachine` partagée — auquel cas le risque réel se limite à un éventuel
blocage d'inlining quand les feature-sets diffèrent, plus qu'à une perte de
vectorisation.)

**Fix.** Après `link_extra_bitcodes`, dans `prepare_user_module`, stamper la
paire host `target-cpu`/`target-features` sur toute fonction *définie* qui en
est dépourvue (cohérence avec les fonctions utilisateur), gardé sur
`effective_target() == host` comme `host_tuned_cpu_attrs` (pipeline.rs:206).

**Gain attendu.** Faible à moyen, conditionnel : ne mord que sur les feuilles
stdlib non inlinées dans du code vectorisable (collections numériques). À
confirmer par mesure avant d'investir.

**Ref.** `.claude/docs/codegen/optimization/overview.md` §"target-cpu/target-features".

---

### [P3] — **crates/axle_codegen/src/compiler/pipeline.rs:62-85** (point fort à préserver)

**Gap.** Aucun — c'est une **force** à documenter pour ne pas la régresser.
L'ordre `compile_module` → `pin_module_layout` → `link_extra_bitcodes` →
`prune_dead_externals` → `internalize_post_link` → (`globaldce` à O0) →
`run_passes(default<O…>)` est l'enchaînement canonique « internalize-after-link
pour activer DCE + inlining ». Faire le merge **avant** l'opt, et internaliser
**avant** le pipeline, est précisément ce qui permet à l'inliner d'inliner les
corps stdlib puis à globaldce de supprimer les originaux. Beaucoup de chaînes
maison se trompent ici (opt avant merge → rien à inliner).

**Fix.** Ne rien changer ; verrouiller par un test/invariant que `run_passes`
reste le dernier maillon et que `internalize_post_link` reste **avant**.

**Gain attendu.** Préservation de l'acquis ; tout réordonnancement coûterait
l'inlining cross-module entier.

**Ref.** `.claude/docs/codegen/optimization/overview.md` §"One exception at -O0".

---

### [P3] — **crates/axle_codegen/src/compiler/pipeline.rs:175-190** (fat-LTO vs ThinLTO)

**Gap.** Le merge est *fat* : `link_in_module` de tous les blobs puis un seul
`default<O3>` sur le module monolithique. ThinLTO n'est pas employé. Pour la
**perf runtime**, fat est le bon choix (inlining maximal) ; ThinLTO réduirait
le temps de compile au prix d'inlining cross-module. À l'échelle actuelle
(stdlib ~400 KB), le surcoût compile-time du fat est tolérable.

**Fix.** Aucun à court terme. Si la stdlib grossit fortement, envisager un
mode ThinLTO derrière un flag `-Ofast-build` ; garder fat par défaut.

**Gain attendu.** N/A runtime (fat est optimal) ; pertinence compile-time
seulement à grande échelle.

**Ref.** `.claude/docs/codegen/optimization/overview.md`.

---

### [P3] — **crates/axle_codegen/src/compiler/emit.rs:42-83** (TU utilisateur monolithique, pas de CGU parallèles)

**Gap.** Le module utilisateur est compilé en une seule unité, opt + emit en
une passe (emit.rs:60-82). Aucune partition en codegen-units pour paralléliser
le backend. Sans impact sur la perf du binaire (un seul CGU = meilleur
inlining intra-module), mais c'est un facteur compile-time pour de gros
programmes utilisateur. Noté pour complétude — neutre/positif côté runtime.

**Fix.** Aucun pour la perf runtime. Une partition CGU n'aurait de sens que
pour le temps de compile, et dégraderait l'inlining — à éviter sous cette
lentille.

**Gain attendu.** N/A runtime.

**Ref.** `.claude/docs/codegen/binary/object-emit.md`.

---

## Synthèse priorisée

| # | Prio | Fichier:ligne | Gap | Gain |
|---|------|---------------|-----|------|
| 1 | **P1-hot** | `axle_cli/.../pipeline/mod.rs:253-254` + `axle_runtime/build.rs:109` | Noyaux runtime Rust (refcount/arena/string) jamais en bitcode → opaques au LTO | Élevé (−15..40 % boucles refcount/alloc) |
| 2 | **P1-hot** | `axle_codegen/.../binary/linker.rs:313-343` | Aucun LTO au lien lld ; IR-merge seul canal, exclut le natif Rust | Élevé (débloque le fix #1) |
| 3 | P2 | `axle_codegen/.../post_link.rs:25` + `attrs/inline_hint.rs` | Feuilles stdlib chaudes non forcées `alwaysinline` post-merge | Moyen ciblé |
| 4 | P2 | `axle_codegen/.../bitcode_link.rs:70,98` | stdlib/runtime.bc émis O0, ré-opt fat à chaque compile ; `run_passes` au build = mort | Compile-time |
| 5 | P2 | `axle_codegen/.../compiler/pipeline.rs:36,206` | Bitcode folé sans attrs `target-features` host (à confirmer fallback machine) | Faible/conditionnel |
| 6 | P3 | `axle_codegen/.../compiler/pipeline.rs:62-85` | **Point fort** : ordre internalize-after-link correct — à verrouiller | Préservation |
| 7 | P3 | `axle_codegen/.../compiler/pipeline.rs:175` | Fat-LTO (pas ThinLTO) — optimal runtime, coût compile-time | N/A runtime |
| 8 | P3 | `axle_codegen/.../compiler/emit.rs:42-83` | TU mono, pas de CGU — neutre/positif runtime | N/A runtime |

**Recommandation centrale.** Faire entrer le natif Rust (refcount/arena/
string/kernels collections) dans l'ensemble de bitcode folé (#1) est le levier
décisif et le plus chirurgical : il réutilise le canal `extra_bitcodes`
existant, ne touche pas au codegen, et débloque l'inlining + l'élimination des
paires refcount inc/dec dans les hot paths — l'avantage « plus d'info que C++ »
promis par la doc d'optimisation mais aujourd'hui non concrétisé parce que les
corps runtime sont invisibles à l'optimiseur. Les fix #2/#3 amplifient #1 ;
#4/#5 sont du compile-time ou du conditionnel. Préserver impérativement #6.
