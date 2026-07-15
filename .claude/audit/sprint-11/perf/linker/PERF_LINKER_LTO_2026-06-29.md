# Perf linker — LTO & inlining cross-module

**Date:** 2026-06-29
**Lens:** perf

## Résumé

Audit ciblé sur la fusion bitcode (`extra_bitcodes` → `link_in_module`) et
le chaînage `compiler::{pipeline,emit}` / `bitcode_link.rs`, vue sous l'angle
*LTO / inlining cross-module*. La mécanique IR-merge est correcte et bien
pensée (internalize-after-link + globaldce avant le pipeline `default<O…>`).

Le noyau chaud du runtime Rust `#[axle_native]` **entre désormais dans
l'ensemble inliné**, par un canal différent (et plus léger) que le
bitcode-merge complet envisagé ci-dessous : `axle_refcount_increment`/`_decrement`
sont un `atomicrmw` inline émis directement par codegen (aucun appel runtime
sur le chemin chaud), le bump-alloc arène a un chemin rapide inline
(`hir_codegen/alloc/arena_inline.rs`), et `axle_shared_free`/
`axle_shared_downgrade`/`axle_weak_upgrade`/`axle_string_free`/
`axle_string_byte_len` sont chacun single-sourcés en Rust autonome, compilés
deux fois par `axle_runtime/build.rs` (symbole staticlib + IR textuel
autonome), nommés + collectés dans `axle_runtime::RUNTIME_NATIVE_IR`, et
foldés par `axle_codegen` dans le module utilisateur en `available_externally`
via **un seul** appel `Compiler::with_native_ir_leaves(...)` →
`axle_codegen_kernel::NativeIrRegistry::fold_into` — donc inlinés à `-O ≥ 1`
exactement comme le proposait le finding P1 ci-dessous, sans le coût d'un
plugin LTO au lien. `axle_weak_decrement` reste volontairement hors de ce
canal (voir le doc de module `axle_runtime::mem::shared_obj` : co-localisé
avec `axle_shared_free`, son corps devient identique bit-à-bit une fois les
assertions de debug retirées, et le pass `mergefunc` de `-O ≥ 2` essaierait
alors un `GlobalAlias` invalide entre deux définitions `available_externally`).
`axle_mutex_lock`/`_unlock` restent de vrais appels runtime hors-ligne (appels
OS bloquants réels, pas des candidats à l'inlining). Seul le **vrai LTO au
lien** (plugin lld `-flto`, P1 ci-dessous) reste non tenté — et à faible
valeur ajoutée : le canal IR-merge/native-IR-leaf couvre déjà l'essentiel du
gain runtime identifié par cet audit, sans la dépendance plugin ni le
surcoût de lien.

Compte : **1 P1-hot (landed) · 1 P1-hot (non tenté, faible valeur) · 3 P2 · 3 P3** (dont 1 point fort à préserver).

- **P1, landed (canal IR-merge/native-IR-leaf, pas de plugin LTO)** — Les noyaux runtime Rust chauds (refcount/arena/shared-weak/string) inlinent désormais dans le hot path utilisateur : refcount/arena en IR inline direct, le reste via `NativeIrRegistry`/`available_externally`.
- **P1, non tenté, faible valeur** — Aucun vrai LTO au lien lld (pas de plugin/`-flto`) : resterait à capturer la devirtualisation cross-`.a` / l'ICP, un gain marginal maintenant que le canal IR-merge couvre les hot leaves identifiées.
- **P2** — Pas de `alwaysinline` stampé sur les feuilles stdlib chaudes franchissant la frontière de module.

---

## Findings

### [P1, landed — canal native-IR-leaf, pas le bitcode-merge envisagé] — **crates/axle_runtime/src/mem/{shared_obj,refcount}.rs**, **`ffi/marshal/{string_free,string_len}.rs`**, **`axle_runtime/build.rs`**, **`axle_codegen_kernel::native_ir`**, **`axle_codegen::compiler::{mod,pipeline}`**, **`axle_cli/src/pipeline/mod.rs`**

**État.** Le pipeline utilisateur fold bien deux blobs bitcode verbatim
(`axle_stdlib::STDLIB_BITCODE`, `axle_runtime::RUNTIME_BITCODE` — uniquement
les classes `.axle`, comme décrit ci-dessous), mais le noyau Rust natif chaud
n'est plus opaque pour autant : `axle_refcount_increment`/`_decrement` sont
un `atomicrmw` inline émis directement par `hir_codegen/alloc/refcount.rs`
(aucun appel runtime sur le chemin chaud, ni bitcode ni native-IR nécessaire —
la décision est prise au niveau HIR), et `axle_arena_allocate`'s bump-pointer
fast path est inline via `hir_codegen/alloc/arena_inline.rs::emit_fast_path`
(seul le chemin froid de refill/OOM appelle le runtime).

Pour les feuilles qui restent de vrais appels runtime — `axle_shared_free`,
`axle_shared_downgrade`, `axle_weak_upgrade`, `axle_string_free`,
`axle_string_byte_len` — un canal *différent* du bitcode-merge proposé plus
bas atteint le même objectif sans plugin/`RUSTFLAGS` : chacune est
single-sourcée dans `axle_runtime` comme un corps Rust autonome (aucune
dépendance hors libc/l'allocateur Rust), compilée **deux fois** par
`axle_runtime/build.rs` — une fois dans le symbole staticlib ordinaire, une
fois de façon autonome en IR LLVM textuel (`rustc --emit=llvm-ir -O -C
panic=abort` pour la cible hôte). `build.rs` génère l'array
`axle_runtime::RUNTIME_NATIVE_IR: &[(&str, &[u8])]` (un `(nom,
include_bytes!(...))` par entrée de sa liste `NATIVE_IR_LEAVES` — déclarer
une feuille est une modification d'une ligne, sans second `include_bytes!` à
écrire à la main). `Compiler::with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)`
enregistre le lot en un seul appel sur `axle_codegen_kernel::NativeIrRegistry`,
et `import_native_ir` (`compiler/pipeline.rs`) fold le tout dans le module
utilisateur en **`available_externally`** (attrs `target-cpu`/`target-features`
retirées) à `-O ≥ 1` sur une cible hôte — donc `default<O…>` inline chaque
feuille à son site d'appel, éliminant exactement le `call @__axle_shared_free(...)`
vers un `declare` externe que ce finding décrivait.

`axle_weak_decrement` est l'unique exception, volontaire : co-localisé avec
`axle_shared_free` dans la même feuille, son corps (assertions de debug
retirées) devient identique bit-à-bit, et le pass `mergefunc` de `-O ≥ 2`
essaierait alors un `GlobalAlias` invalide entre deux définitions
`available_externally` — rejeté par le vérificateur LLVM (« Alias must point
to a definition »). Il reste un appel staticlib ordinaire, correct mais non
inliné ; voir le doc de module `axle_runtime::mem::shared_obj`.
`axle_mutex_lock`/`_unlock` restent aussi hors-ligne (vrais appels OS
bloquants, pas des candidats à l'inlining).

**Vérifié.** `crates/axle_cli/tests/integration/native_ir_inline.rs` compte
les `call @<leaf>(` dans l'IR émise à `-O0` (présents) vs `-O3` (absents pour
`axle_string_byte_len`/`axle_shared_free`/`axle_shared_downgrade`/
`axle_weak_upgrade`, strictement réduits pour `axle_string_free`, inchangés
pour `axle_weak_decrement` — l'exception documentée, gardée sous test pour
qu'un retrait futur de la garde casse ici plutôt que par un crash du
vérificateur LLVM chez un utilisateur).

**Ref.** `.claude/docs/codegen/optimization/overview.md` §"Inlining native
runtime hot leaves" ; `axle_runtime::mem::shared_obj` (module doc) ;
`axle_codegen_kernel::native_ir` ; `crates/axle_cli/tests/integration/native_ir_inline.rs`.

---

### [P1, non tenté, faible valeur] — **crates/axle_codegen/src/binary/linker.rs:313-343** — vrai LTO au lien lld

**Gap.** L'invocation lld ne demande **aucun LTO** : `configure_unix_linker`
passe `-fuse-ld=lld`, `--gc-sections`, `--strip-debug` et les libs ; pas de
`-flto`, pas de `-Wl,--lto-O3`, pas de plugin gold/LLVM. Le côté Windows
(`configure_windows_linker`, linker.rs:205-236) idem. Ceci reste vrai : aucun
LTO au sens strict (plugin LLVM au lien, devirtualisation cross-`.a`, ICP)
n'est en place.

**Cadrage à jour.** Ce n'est plus la fuite de perf principale qu'un LTO complet
résoudrait : le finding précédent (native-IR-leaf) a déjà fermé l'essentiel du
gap identifié par cette fiche — refcount/arena/`Shared`/`Weak`/string hot
leaves inlinent au call site sans plugin. Un vrai LTO lld capturerait un
résidu marginal (devirtualisation cross-`.a` pour un éventuel futur code
polymorphe côté runtime, ICP) au prix d'une dépendance plugin sur tous les
triples et d'un lien plus lourd. Non tenté, et à faible valeur ajoutée tant
que ce résidu reste hypothétique.

**Ref.** `.claude/docs/codegen/binary/object-emit.md` ; `binary/linker.md`.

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
| 1 | **P1-hot, landed** | `axle_runtime::mem::{shared_obj,refcount}` + `axle_codegen_kernel::native_ir` + `axle_codegen::compiler::{mod,pipeline}` | Refcount inc/dec inline `atomicrmw`, arena bump-alloc inline, `Shared`/`Weak` free/downgrade/upgrade + string free/length fold `available_externally` via `NativeIrRegistry` (`axle_weak_decrement` the one documented exception) | Élevé — landed, verified by `native_ir_inline.rs` |
| 2 | P1, non tenté, faible valeur | `axle_codegen/.../binary/linker.rs:313-343` | Aucun vrai LTO au lien lld (plugin/`-flto`) ; le canal native-IR-leaf (#1) couvre déjà les hot leaves identifiées par cette fiche | Résiduel marginal (devirt cross-`.a`, ICP) |
| 3 | P2 | `axle_codegen/.../post_link.rs:25` + `attrs/inline_hint.rs` | Feuilles stdlib chaudes non forcées `alwaysinline` post-merge | Moyen ciblé |
| 4 | P2 | `axle_codegen/.../bitcode_link.rs:70,98` | stdlib/runtime.bc émis O0, ré-opt fat à chaque compile ; `run_passes` au build = mort | Compile-time |
| 5 | P2 | `axle_codegen/.../compiler/pipeline.rs:36,206` | Bitcode folé sans attrs `target-features` host (à confirmer fallback machine) | Faible/conditionnel |
| 6 | P3 | `axle_codegen/.../compiler/pipeline.rs:62-85` | **Point fort** : ordre internalize-after-link correct — à verrouiller | Préservation |
| 7 | P3 | `axle_codegen/.../compiler/pipeline.rs:175` | Fat-LTO (pas ThinLTO) — optimal runtime, coût compile-time | N/A runtime |
| 8 | P3 | `axle_codegen/.../compiler/emit.rs:42-83` | TU mono, pas de CGU — neutre/positif runtime | N/A runtime |

**Recommandation centrale.** Faire entrer le noyau Rust chaud
(refcount/arena/`Shared`/`Weak`/string) dans l'ensemble inliné (#1) était le
levier décisif de cette fiche — **c'est fait**, par le canal native-IR-leaf
(`available_externally`, gated `-O ≥ 1`) plutôt que par le bitcode-merge
complet envisagé initialement : plus chirurgical (aucun `RUSTFLAGS`/plugin),
il débloque exactement le même gain — l'avantage « plus d'info que C++ » de
la doc d'optimisation se concrétise désormais pour ces cinq feuilles, plus
l'inline direct refcount/arena qui n'a jamais eu besoin de ce canal. #2 (vrai
LTO au lien) reste non tenté mais à faible valeur maintenant que #1 a fermé
l'essentiel ; #3/#5 restent du ciblé/conditionnel, #4 du compile-time.
Préserver impérativement #6.
