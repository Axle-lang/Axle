# Perf linker — Sections/symboles/strip

**Date:** 2026-06-29
**Lens:** perf

> Consolidation, lentille PERF « émission objet : sections, symboles,
> stripping ». Aucune feature, aucune édition de code. Cible :
> `crates/axle_codegen/src/binary/object.rs`, `target.rs`,
> `compiler/emit.rs` (+ contexte `binary/linker.rs`, `compiler/pipeline.rs`,
> `hir_codegen/functions/declare.rs`). Refs : `.claude/docs/codegen/binary/{object-emit,target-spec}.md`.
> Chaque finding : Gap → Fix → Gain attendu (taille binaire + vitesse de
> link). `(à confirmer)` marque tout ce qui dépend d'une capacité inkwell
> 0.9 non vérifiée dans l'arbre.

---

## Résumé

L'axe stripping/sections d'Axle est désormais bien câblé, par un mécanisme
différent de celui envisagé : l'émission objet (`create_target_machine`)
ne positionne toujours pas `function-sections`/`data-sections` (inkwell 0.9
n'expose pas ce réglage), mais `post_link::apply_section_partitioning`
tague chaque fonction définie `.text.<name>` en post-traitement du module
(ELF seulement, après `internalize_post_link` + `globaldce`), donnant à
`--gc-sections` (linker.rs) des frontières réelles à trancher — pour les
**fonctions**. Les **data** restent en un seul bloc par choix délibéré (une
globale thread-local sectionnée casserait son flag TLS au merge linker). Le
strip conditionnel, `--as-needed` et désormais `--icf=safe` (ELF) sont posés.
Restent ouverts : `.eh_frame` émis inconditionnellement malgré un
`nounwind` correctement stampé (bloqué par la même absence d'API
`TargetOptions` côté inkwell 0.9), et `internal_linkage_default` à `false`
par défaut pour les chemins non-CLI. Côté positif : aucun DWARF n'est émis
(pas de `DIBuilder`), donc « debug-info en release » est un **non-gap**
vérifié, et macOS bénéficie déjà du dead-strip fonction-par-fonction
natif de ld64 — désormais aligné avec Linux via le post-link.

| Prio | Finding | État |
|---|---|---|
| **P1-hot** | `function-sections` (fonctions) → `--gc-sections` opérant sur l'objet Axle | **Landed** via `post_link::apply_section_partitioning`; data-sections reste un non-gap voulu (TLS) |
| **P2** | ICF Unix (`--icf=safe`) → doublons de generics monomorphisés | **Landed** (`flags::LINKER_ICF_SAFE`) |
| **P2** | `.eh_frame` async-unwind émis même pour binaires 100 % `nounwind` | Genuinely open — bloqué par l'absence d'API `TargetOptions` en inkwell 0.9 |
| **P3** | `internal_linkage_default` défaut `false` → chemins non-CLI sans internalize/DCE | Genuinely open |
| **P3** | Pin de reproductibilité (`--build-id`) | **Landed** (`--build-id=none` unconditionnel) |
| **P3** | Pas de comdat/`linkonce_odr` (atténué : module unique) | Non-gap (déjà noté) |

---

## Findings

### [P1-hot, landed for functions] — **crates/axle_codegen/src/post_link.rs `apply_section_partitioning`** (vs binary/linker.rs `LINKER_GC_SECTIONS`)

**État.** Le `TargetMachine` (object.rs, pipeline.rs) ne positionne
toujours pas `FunctionSections`/`DataSections` — inkwell 0.9 n'expose pas
ce réglage. Le gap est fermé par un mécanisme différent :
`post_link::apply_section_partitioning` tague chaque fonction **définie**
`.text.<name>` en post-traitement du module IR (ELF seulement, gated par
`TargetSpec::is_linux`), exécuté après `internalize_post_link` + `globaldce`
donc seuls les survivants sont sectionnés. `-Wl,--gc-sections`
(`linker.rs`) a désormais des frontières au grain fonction pour retirer une
fonction Axle individuelle non atteinte à l'intérieur de l'objet
user+stdlib fusionné, plus seulement des membres d'archive entiers.

Les **data** restent délibérément en un seul bloc : sectionner une globale
thread-local (`axle_arena_cursor`, `SHF_TLS`) en `.data.<name>` casserait
son flag TLS au merge linker (drapeaux incompatibles `0x403` vs `0x3`) — ce
n'est donc pas un résidu à fermer mais un choix de sûreté documenté.

L'asymétrie macOS (`ld64` fait déjà du dead-strip par fonction sans
function-sections) est résorbée : Linux et macOS obtiennent désormais
tous deux un DCE au grain fonction, par des chemins différents.

**Ref.** `post_link.rs::apply_section_partitioning`, `linker.rs`
(`LINKER_GC_SECTIONS`), `compiler/pipeline.rs` (site d'appel, gated ELF,
après internalize/globaldce, jamais sur les blobs `stdlib.bc`/`runtime.bc`).

---

### [P2, landed] — **crates/axle_codegen/src/binary/linker.rs `LINKER_ICF_SAFE`** (configure_unix_linker)

**État.** `-Wl,--icf=safe` est posé sur le chemin Unix
(`flags::LINKER_ICF_SAFE`). `safe` (et non `all`) est le choix retenu :
Axle monomorphise les generics, donc deux instanciations peuvent produire
un corps bit-à-bit identique dont le programme compare les pointeurs de
fonction — `safe` ne fusionne que les corps dont lld prouve qu'ils ne sont
jamais comparés par adresse, `all` aurait risqué de casser cette identité.
Synergique avec P1 : le grain fonction posé par `apply_section_partitioning`
rend l'ICF pleinement effectif.

**Ref.** `linker.rs` (`LINKER_ICF_SAFE` dans `configure_unix_linker`),
`binary/linker/flags.rs`.

---

### [P2] — **crates/axle_codegen/src/binary/object.rs:211-220** (+ declare.rs:200-213)

**Gap.** Codegen stampe correctement `nounwind` sur toute fn non
throwing : `apply_nounwind_if_pure` (declare.rs:200-213) lit le fait
sema `program.may_throw` (via `cg.callee_may_throw(f.id)`) et pose
`nounwind` quand la fn est absente du set — conforme au contrat (lecture
d'un champ stampé, CONV-001). **Mais** le `TargetMachine` est créé avec
les options par défaut, où les **tables d'unwind asynchrones** sont
actives (équivalent `-fasynchronous-unwind-tables`). LLVM émet alors
`.eh_frame` (+`.eh_frame_hdr`) — sections `SHF_ALLOC`, donc **non
retirées par `--strip-debug`** — pour **toutes** les fonctions, même un
programme entièrement `nounwind`. Le travail sema/codegen d'élision
d'unwind est donc neutralisé au niveau de l'objet : le binaire porte une
CFI complète inutile.

**Fix.** Pour un binaire dont **toutes** les fns portent `nounwind`
(ou en l'absence de tout `try`/`catch`/`!` dans l'unité), désactiver les
tables d'unwind asynchrones via `TargetOptions`
(`-fno-asynchronous-unwind-tables` équivalent) `(à confirmer : non
exposé par inkwell 0.9 → nécessite une seam d'options de
TargetMachine)`. Le déclencheur est un fait déjà connu de sema
(`may_throw` vide), donc la décision peut rester pilotée par un champ
stampé, le codegen ne fait que paramétrer l'émission.

**Gain attendu.** Taille binaire : retrait de `.eh_frame`/`.eh_frame_hdr`
pour les binaires sans unwinding (cas courant des programmes Axle sans
`!`). Démarrage : `.eh_frame_hdr` non chargé. Cohérence : le `nounwind`
stampé produit enfin un effet observable sur l'objet.

**Ref.** declare.rs:180-213 (doc de `apply_nounwind_if_pure`) ;
object-emit.md ne couvre pas les tables d'unwind.

---

### [P3] — **crates/axle_codegen/src/compiler/mod.rs:61** (défaut) vs axle_cli/src/pipeline/mod.rs:252

**Gap.** `internal_linkage_default` vaut **`false`** par défaut
(compiler/mod.rs:61) ; seul le CLI le bascule à `true`
(pipeline/mod.rs:252). Conséquence : tout chemin d'émission **non-CLI**
— `module_to_binary` ad-hoc (object.rs:55-70), tests, replays
`ir_to_binary`, futurs embedders — déclare **chaque fn user en
`External`** (declare.rs:28-35). Des symboles externes :
(1) ne peuvent pas être DCE-és par `globaldce`/internalize ; (2)
gonflent la `.symtab` ; (3) empêchent l'inlining inter-procédural
agressif (visibilité externe = peut être appelé d'ailleurs). Le gate
`stdlib_merged` (pipeline.rs:70) couple en plus l'internalize à la
présence de bitcode stdlib, donc un module sans merge ne strippe jamais
ses globals morts à `-O0` (pipeline.rs:80-82).

**Fix.** Soit aligner le défaut sur le comportement « binaire final »
(internalize tout sauf `main`/exports), soit documenter explicitement
que tout chemin produisant un exécutable autonome **doit** poser
`with_internal_linkage_default(true)` (comme le CLI). Décision de
linkage, donc codegen-side ; pas un conflit CONV-001.

**Gain attendu.** Taille binaire + DCE : sur les chemins non-CLI, active
le retrait des fns user mortes et la réduction de symtab. Sur le CLI
(déjà `true`), aucun changement — c'est un durcissement de défaut.

**Ref.** declare.rs:28-46 (sélection de linkage) ; pipeline.rs:63-83
(internalize/globaldce gated sur `stdlib_merged`).

---

### [P3, landed] — **crates/axle_codegen/src/binary/linker.rs `LINKER_BUILD_ID_NONE`**

**État.** `-Wl,--build-id=none` est posé inconditionnellement sur le
chemin ELF (`flags::LINKER_BUILD_ID_NONE`), supprimant la section
`.note.gnu.build-id` horodatée/aléatoire — cohérent avec l'objectif de
reproductibilité bit-à-bit `TargetCpu::Generic` (object.rs:28-40).

**Ref.** `linker.rs` (`LINKER_BUILD_ID_NONE`), object.rs:28-40.

---

### [P3] — **crates/axle_codegen/src/binary/object.rs** (émission, contexte)

**Gap (atténué).** Pas de regroupement comdat / `linkonce_odr` des
définitions dupliquées. En pratique **atténué** : Axle fusionne tout en
**un seul module** avant émission (`link_extra_bitcodes`,
pipeline.rs:122-138), donc la déduplication des doublons (generics,
helpers stdlib) se fait au niveau IR (`link_in_module` +
`globaldce`/internalize), pas au niveau comdat inter-objets. Le besoin
classique de comdat (dédup cross-TU) n'existe pas ici puisqu'il n'y a
qu'une TU. Le résidu de duplication **intra-module** (deux fns au code
machine identique) relève de l'ICF [P2], pas du comdat.

**Fix.** Aucun changement comdat requis tant que le modèle « un module,
un objet » tient. À ré-évaluer uniquement si Axle passe à une émission
multi-objets/incrémentale (où le comdat redeviendrait pertinent pour la
dédup cross-objet).

**Gain attendu.** Nul aujourd'hui (architecture mono-module). Noté pour
fermer la check-list « comdat/dedup » de la lentille.

**Ref.** pipeline.rs:54-85 (`prepare_user_module`, modèle mono-module).

---

## Synthèse priorisée

1. **[P1-hot, landed]** Function-grain sections via
   `post_link::apply_section_partitioning`, not a `TargetMachine` option —
   `--gc-sections` (linker.rs) is now operant on ELF for functions.
   Data-sections stays a deliberate non-gap (TLS hazard).

2. **[P2, landed]** ICF `--icf=safe` côté Unix/lld
   (`flags::LINKER_ICF_SAFE`), synergique avec P1. Le chemin Windows pose
   déjà `/OPT:ICF`.

3. **[P2, genuinely open] Désactiver les tables d'unwind asynchrones** pour
   les binaires 100 % `nounwind` (object.rs + fait `may_throw` déjà stampé,
   declare.rs `apply_nounwind_if_pure`) → retrait `.eh_frame`/`.eh_frame_hdr`.
   Toujours bloqué : inkwell 0.9 n'expose pas de seam `TargetOptions`
   équivalente à `-fno-asynchronous-unwind-tables`. Le fait sema
   (`may_throw` vide) existe déjà ; seul le canal d'émission manque.

4. **[P3, landed]** `--build-id=none` posé inconditionnellement
   (`flags::LINKER_BUILD_ID_NONE`). **[P3, genuinely open]** durcir le
   défaut `internal_linkage_default` (`compiler/mod.rs`, toujours `false`)
   pour les chemins non-CLI. **[P3]** comdat = non-gap (architecture
   mono-module), inchangé.

**Non-gaps vérifiés (à ne pas re-signaler).** Aucun DWARF émis par
codegen (pas de `DIBuilder`) → « debug-info en release » faux positif.
`nounwind` correctement dérivé du fait sema `may_throw` (CONV-001
respecté). macOS et désormais Linux (via le post-link) font tous deux du
dead-strip fonction-niveau. CPU `Generic` par défaut = reproductibilité
voulue (non lié à la lentille sections/strip).

**Ce qui reste réellement ouvert.** Deux items : (a) les tables d'unwind
asynchrones (`.eh_frame`), bloquées par l'absence d'une seam d'options
`TargetMachine` en inkwell 0.9 ; (b) le défaut `internal_linkage_default`
pour les chemins d'émission non-CLI, une décision de policy simple mais
non encore tranchée. Tout le reste de cette fiche est landed ou non-gap.
