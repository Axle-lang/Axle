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

L'axe stripping/sections d'Axle est **à moitié câblé** : le linker Unix
demande `--gc-sections` (linker.rs:320) mais l'émission objet ne
positionne **jamais** `function-sections`/`data-sections` — donc le GC
de sections ne peut rien rogner à l'intérieur du seul objet Axle (tout
le code dans un `.text` monolithique). Le strip se limite à
`--strip-debug` : la table de symboles complète (`.symtab`/`.strtab`,
tous les noms manglés) reste dans le binaire de release. Pas d'ICF, pas
de `--as-needed`, `.eh_frame` émis inconditionnellement malgré un
`nounwind` correctement stampé. Côté positif : aucun DWARF n'est émis
(pas de `DIBuilder`), donc « debug-info en release » est un **non-gap**
vérifié, et macOS bénéficie déjà du dead-strip fonction-par-fonction
natif de ld64 — ce qui souligne l'asymétrie Linux.

| Prio | Finding | Cœur |
|---|---|---|
| **P1-hot** | `function-sections`/`data-sections` jamais activés → `--gc-sections` inerte sur l'objet Axle | object.rs:211-220 vs linker.rs:320 |
| **P1-hot** | Table de symboles jamais strippée (`--strip-debug` seul) | linker.rs:321 / 317-318 |
| **P2** | Pas d'ICF (`--icf=safe`) → doublons de generics monomorphisés | linker.rs:303-343 |
| **P2** | Pas de `--as-needed` → 5 `DT_NEEDED` toujours enregistrés | linker.rs:335-339 |
| **P2** | `.eh_frame` async-unwind émis même pour binaires 100 % `nounwind` | object.rs:211-220 ; declare.rs:200-213 |
| **P3** | `internal_linkage_default` défaut `false` → chemins non-CLI sans internalize/DCE | compiler/mod.rs:61 |
| **P3** | Aucun pin de reproductibilité (`--build-id`/timestamps) | linker.rs:303-343 |
| **P3** | Pas de comdat/`linkonce_odr` (atténué : module unique) | object.rs (émission) |

---

## Findings

### [P1-hot] — **crates/axle_codegen/src/binary/object.rs:211-220** (vs binary/linker.rs:320)

**Gap.** Le `TargetMachine` est construit via
`create_target_machine(triple, cpu, features, opt, RelocMode::PIC,
CodeModel::Small)` (object.rs:211-220, et idem
pipeline.rs:98-109 / 160-168). **Aucun appel ne positionne
`FunctionSections`/`DataSections`** — `grep -rni "function.sections|
data.sections|FunctionSections"` sur `crates/axle_codegen/src` renvoie
zéro. Pendant ce temps, le linker Unix passe `-Wl,--gc-sections`
(linker.rs:320). Or `--gc-sections` opère à la granularité **section** :
sans `-ffunction-sections`/`-fdata-sections`, LLVM émet **tout** le code
du module dans un unique `.text` (et les données dans `.data`/`.rodata`
partagés). Le linker ne peut alors GC que des **membres d'archive
entiers** (les `.a` stdlib/runtime, qui en bénéficient déjà), jamais une
fonction morte **à l'intérieur** de l'objet Axle fusionné (user +
bitcode stdlib mergé par `link_extra_bitcodes`, pipeline.rs:122-138).
L'internalize + `globaldce` IR (pipeline.rs:70-82) compensent
**partiellement**, mais uniquement quand du bitcode stdlib a été
fusionné **et** que `internal_linkage_default` est vrai (cf. P3) ; le
code user atteint quand même l'émission en un seul `.text`.

Asymétrie aggravante : le chemin macOS (linker.rs:316-318) utilise
`-Wl,-dead_strip`, et **ld64 fait du dead-strip à la granularité
fonction sans `function-sections`**. Donc macOS récolte déjà le gain que
Linux/ELF rate — la lentille « sections » est platform-skewed.

**Fix.** Activer `function-sections` + `data-sections` à la construction
du `TargetMachine` (idéalement via `TargetOptions`/`TargetMachineOptions`
si exposé par inkwell `(à confirmer)` — inkwell 0.9 n'expose pas
clairement `TargetOptions.FunctionSections`, sinon seam à ajouter). Le
fait reste codegen-side (option d'émission, pas une décision de forme
HIR), donc hors contrat CONV-001. Combiné au `--gc-sections` déjà
présent, le GC redevient fonction-par-fonction sur ELF.

**Gain attendu.** Taille binaire : retrait des fonctions/données mortes
non atteignables dans l'objet user+stdlib mergé — gain significatif pour
les programmes touchant une fraction d'un gros module (typique). Vitesse
de link : `--gc-sections` actif réduit la table de relocations finale.
Aligne Linux sur le comportement macOS actuel.

**Ref.** object-emit.md §"Reloc / code model" ne mentionne ni
function-sections ni l'interaction avec `--gc-sections`.

---

### [P1-hot] — **crates/axle_codegen/src/binary/linker.rs:321** (et 317-318 macOS)

**Gap.** Le seul stripping de release est `-Wl,--strip-debug`
(linker.rs:321) sur Unix non-macOS, et `-Wl,-S` sur macOS
(linker.rs:318). `--strip-debug`/`-S` retirent les sections `.debug_*`
mais **conservent la table de symboles** (`.symtab`/`.strtab`) : tous
les noms manglés Axle (`__axle_stdlib_*`, fns user internalisées ou non)
restent dans le binaire produit. Aucun `--strip-all`/`-s` (Unix) ni
`-x` (strip des symboles locaux, macOS) n'est jamais passé — `grep
"strip-all|strip_all"` = zéro. Le binaire de release embarque donc une
`.symtab` complète sans valeur d'exécution.

Nuance importante : codegen **n'émet aucun DWARF** (`grep DIBuilder|
create_debug_info|llvm.dbg` = zéro sur `crates/axle_codegen/src`). Donc
`--strip-debug` ne défend que contre les `.debug_*` provenant des
staticlibs `libaxle_runtime.a`/stdlib, pas contre une DI émise par
Axle. Le vrai poids résiduel évitable est la **table de symboles**, pas
le debug.

**Fix.** Pour un build de release sans demande de profilage, passer
`-Wl,--strip-all` (Unix) / `-Wl,-x` ou `strip -x` (macOS) **gated** sur
l'absence de `AXLE_DEBUG_INFO` (le même sentinel honoré par
`axle profile`, linker.rs:218) — car `axle profile` (blondie) **a besoin
des symboles** pour résoudre les stacks. Donc : strip-all par défaut,
strip-debug seul quand `AXLE_DEBUG_INFO` est posé.

**Gain attendu.** Taille binaire : suppression de `.symtab`/`.strtab`
(de l'ordre de dizaines à centaines de Ko selon le nombre de fns et la
longueur des noms manglés). Démarrage : table de symboles plus petite à
mapper. Aucun impact perf d'exécution (symboles non utilisés au
runtime), pure réduction de poids.

**Ref.** object-emit.md ne couvre pas le stripping ; linker.rs:216-220
documente déjà le sentinel `AXLE_DEBUG_INFO` (réutilisable comme gate).

---

### [P2] — **crates/axle_codegen/src/binary/linker.rs:303-343** (configure_unix_linker)

**Gap.** Aucun `--icf` (Identical Code Folding) n'est passé à lld
(`grep "icf"` = zéro). lld sait replier les fonctions au code identique
(`--icf=all`/`--icf=safe`). Axle monomorphise les generics (un module
unique, IR fusionné) : deux instanciations qui lowerent vers le même
code machine produisent aujourd'hui **deux copies** dans le binaire.
ICF les dédupliquerait.

**Fix.** Passer `-Wl,--icf=safe` sur le chemin Unix (lld). `safe`
respecte la « significativité d'adresse » (ne replie pas deux fns dont
l'identité de pointeur est observable) — ce qui suppose que LLVM émette
la section `.llvm_addrsig` `(à confirmer : non vérifié dans l'arbre,
dépend de `TargetOptions`/émission addrsig)`. À défaut d'addrsig,
`--icf=all` est plus agressif mais peut casser l'égalité de pointeurs de
fonctions — à n'envisager que si Axle ne dépend pas de cette identité.

**Gain attendu.** Taille binaire : réduction proportionnelle au taux de
duplication des generics monomorphisés (notable sur code generic-lourd).
Synergie avec [P1] function-sections (ICF opère mieux quand chaque fn
est isolable).

**Ref.** linker.md (chemin lld) ; aucune mention d'ICF dans les docs.

---

### [P2] — **crates/axle_codegen/src/binary/linker.rs:335-339**

**Gap.** Le chemin Unix lie **inconditionnellement**
`-lpthread -ldl -lm -lrt -lutil` (linker.rs:335-339), sans
`-Wl,--as-needed`. Chaque `-l` non résolu par un symbole réellement
référencé devient malgré tout une entrée `DT_NEEDED` dans l'exécutable
ELF → coût de chargement (résolution dynamique au démarrage) et
dépendances runtime superflues pour un binaire qui n'utilise, p.ex., ni
threads ni `util`.

**Fix.** Insérer `-Wl,--as-needed` **avant** la liste des `-l`
(et éventuellement `-Wl,--no-as-needed` après si une lib doit rester
forcée). Le linker n'enregistre alors un `DT_NEEDED` que pour les libs
satisfaisant effectivement un symbole.

**Gain attendu.** Démarrage : moins d'objets partagés à mapper/relocate
au load. Taille : marginale (entrées dynamiques). Robustesse : limite
l'écueil musl déjà documenté en commentaire (linker.rs:328-334) où
`-lrt`/`-lutil` n'existent pas séparément.

**Ref.** linker.rs:328-334 (commentaire musl sur ces mêmes libs).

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

### [P3] — **crates/axle_codegen/src/binary/linker.rs:303-343**

**Gap.** Aucune option de reproductibilité/déterminisme côté link :
ni `-Wl,--build-id=none` (évite une section `.note.gnu.build-id`
horodatée/aléatoire), ni neutralisation d'éventuels timestamps. Mineur
en taille, mais une `.note.gnu.build-id` non maîtrisée brouille la
reproductibilité bit-à-bit visée par `TargetCpu::Generic` (object.rs:
28-40, doc « same bytes on any x86-64 host »).

**Fix.** Passer `-Wl,--build-id=none` (ou une valeur fixe) sur le chemin
Unix quand la reproductibilité prime (build CI, bitcode stdlib).

**Gain attendu.** Taille : négligeable (note section). Reproductibilité :
cohérence avec l'objectif `Generic` déjà affiché. Priorité basse.

**Ref.** object.rs:28-40 (contrat de reproductibilité `Generic`).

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

1. **[P1-hot] Activer `function-sections`/`data-sections`**
   (object.rs:211-220). C'est le **maillon manquant** qui rend le
   `--gc-sections` déjà présent (linker.rs:320) réellement opérant sur
   ELF — sinon le dead-strip fonction-par-fonction n'existe que sur
   macOS (`-dead_strip`, ld64). Plus gros levier taille+link, faible
   surface de code. Dépend d'une seam `TargetOptions` `(à confirmer)`.

2. **[P1-hot] Stripper la table de symboles** en release
   (linker.rs:321), gated sur `AXLE_DEBUG_INFO` (déjà honoré
   linker.rs:218) pour préserver `axle profile`. Retrait direct de
   `.symtab`/`.strtab`. Aucun DWARF Axle à craindre (non-gap vérifié).

3. **[P2] ICF `--icf=safe`** (linker.rs:335-339) pour dédupliquer les
   generics monomorphisés — synergique avec [P1]. Vérifier l'émission
   `.llvm_addrsig` `(à confirmer)`.

4. **[P2] `-Wl,--as-needed`** avant les 5 `-l` inconditionnels
   (linker.rs:335-339) → moins de `DT_NEEDED`, démarrage allégé.

5. **[P2] Désactiver les tables d'unwind asynchrones** pour les binaires
   100 % `nounwind` (object.rs:211-220 + fait `may_throw` déjà stampé,
   declare.rs:200-213) → retrait `.eh_frame`/`.eh_frame_hdr`. Donne enfin
   un effet objet au `nounwind` correctement stampé.

6. **[P3]** Durcir le défaut `internal_linkage_default` (mod.rs:61) pour
   les chemins non-CLI ; **[P3]** `--build-id=none` pour la
   reproductibilité ; **[P3]** comdat = non-gap (architecture
   mono-module).

**Non-gaps vérifiés (à ne pas re-signaler).** Aucun DWARF émis par
codegen (pas de `DIBuilder`) → « debug-info en release » faux positif.
`nounwind` correctement dérivé du fait sema `may_throw` (CONV-001
respecté). macOS fait déjà du dead-strip fonction-niveau natif. CPU
`Generic` par défaut = reproductibilité voulue (non lié à la lentille
sections/strip).

**Méthode.** Aucune mesure `axle bench` exécutée (consolidation lecture
seule, autre session active) : les gains sont qualifiés en
taille-binaire/vitesse-de-link attendues, à confirmer par un
`size`/`bloaty` avant/après une fois les seams posées.
