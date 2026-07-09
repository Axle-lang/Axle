# Perf codegen — Pipeline de passes LLVM & cible

**Date:** 2026-06-29
**Lens:** perf

Lentille : configuration du **pipeline de passes LLVM** et du **niveau
module** (PassBuilder / opt-level effectif, target-machine, CPU/features,
code-model, reloc, module flags, datalayout, sections, `-O0` vs passes
HIR, mapping opt-level → set de passes). Périmètre : `compiler/{pipeline,
emit,mod}.rs`, `config.rs`, `target.rs`, avec le contexte d'émission
(`lib.rs::pin_module_layout`, `binary/{object,linker}.rs`) parce que le
target-machine et le linker sont les consommateurs réels de cette config.

Aucune modification de code. Citations `fichier:ligne` réelles ; les
points dont l'impact exact dépend d'un bench ou d'une API inkwell non
vérifiée sont marqués **(à confirmer)**.

---

## Résumé

**Ce qui est déjà bon (à ne pas casser).** Le datalayout est épinglé par
triple (`lib.rs:138`), ce qui évite l'alignement 32-bit par défaut
(i64 `align 4`) qui pessimiserait SLP/load-combine — le commentaire le
documente. Les bitcodes stdlib + runtime sont *foldés dans le module
avant* le pipeline de passes (`pipeline.rs:122` `link_extra_bitcodes`),
donc l'inlining inter-modules / IPO sur le code Axle se fait gratuitement
(équivalent d'un LTO IR pour la partie Axle). Au `-O ≥ 1` le
target-machine host-tuné est construit une fois et partagé entre passes
et émission objet (`emit.rs:63`). Le gating cross-compile du tuning host
(`pipeline.rs:206`) est correct côté correction (évite un SIGILL).

**Le problème dominant est le niveau par défaut.**

> **Résolus (retirés de ce fichier) :**
> - **[F1]** `-O0` lance désormais une mini-pipeline neutre
>   `mem2reg,sroa,simplifycfg` (via une machine générique dans
>   `run_passes`) — les allocas de binding sont promues (vérifié : 0
>   alloca dans `@main` d'un sample, exit inchangé). `instcombine`
>   volontairement exclu (assertion de fixpoint LLVM en pass standalone).
> - **[F4]** `mergefunc` activé à `O2`..`Oz` via
>   `PassBuilderOptions::set_merge_functions` (SSOT `OptLevel::wants_merge_functions`).
> - **[F7]** `-Wl,--icf=safe` + `-Wl,-O2` ajoutés au chemin lld ELF
>   (`--icf=safe` et non `all` : préserve l'identité des pointeurs de fn
>   entre instanciations monomorphisées). ELF-only, non exerçable sur le
>   box Windows — couvert par la jambe Unix de la CI.

- **P2**
  - **[F2] — BLOQUÉ (inkwell).** `function-sections` / `data-sections` non
    activables : le `create_target_machine` d'inkwell 0.9 est un 6-arg
    fixe sans paramètre pour ça, et aucun setter `TargetMachine`. Reste
    ouvert jusqu'à une API (ou un attribut de section par `FunctionValue`).
    `--gc-sections` / `-dead_strip` restent donc partiellement inertes.
  - **[F3]** Cross-compile : aucun chemin `target-cpu` / `target-features`
    → toujours générique même à `-O3`, et aucun passthrough CLI pour
    spécifier le CPU cible.
  - **[F5]** `RelocMode::PIC` câblé partout, sans knob `Static` → coût
    GOT/PLT sur les globales pour des binaires statiques.

- **P3**
  - **[F6]** Émission `-O0` : scheduler isel à `OptimizationLevel::None`.
  - **[F8]** Aucun module flag (`PIC Level` / `PIE Level`) posé dans
    `pin_module_layout`.
  - **[F9]** `strip_dead_globals` reconstruit un target-machine à chaque
    compile `-O0` (le ctor est désormais centralisé dans
    `generic_target_machine`, mais toujours pas caché entre compiles).

---

## Findings


### [P2] — **crates/axle_codegen/src/binary/object.rs:184-227 (et :107-126), linker.rs:316-322**

> **STATUT : BLOQUÉ (inkwell 0.9).** Le `create_target_machine` 6-arg
> n'expose pas de paramètre function/data-sections, et aucun setter
> `TargetMachine` n'existe. Reste ouvert — voir le résumé en tête.

**Gap.** Le linker Unix non-mac passe `-Wl,--gc-sections`
(`linker.rs:320`) et macOS `-Wl,-dead_strip` (`linker.rs:317`). Mais ni
`write_module_to_file` (`object.rs:211` `create_target_machine`) ni le
chemin partagé `module_to_binary_with_machine` (la machine vient de
`pass_target_machine`, `pipeline.rs:160`) **n'activent function-sections /
data-sections**. Par défaut LLVM place toutes les fonctions dans un seul
`.text` (et les données dans `.data`/`.rodata` communs). `--gc-sections`
ne peut éliminer que des *sections entières* non référencées : sans
découpage par fonction, il ne peut pas retirer une fonction morte
individuelle de l'objet émis par Axle. Le `globaldce`/internalize
(`pipeline.rs:70-82`) couvre le mort *au niveau IR Axle*, mais les
symboles non-internalisés et surtout les `.o` des staticlibs C
(`libaxle_runtime.a`, `libaxle_stdlib.a`, `linker.rs:207-208`) ne
bénéficient pas d'un GC par fonction. Le flag `--gc-sections` est donc
en grande partie décoratif sur la contribution LLVM.

**Fix.** Activer function-sections + data-sections sur le target-machine
avant émission objet. inkwell 0.9 / `llvm18-1` n'expose pas de setter
direct `set_function_sections` sur `TargetMachine` **(à confirmer : API
exacte ; sinon passer par `TargetMachineOptions` si exposé, ou un attr
`"function-sections"`/section explicite par fonction au niveau module)**.
À défaut d'API, marquer chaque `FunctionValue` avec sa propre section, ou
poser l'attribut module correspondant. Sans découpage, retirer
`--gc-sections`/`-dead_strip` du linker serait au moins honnête (le flag
suggère un bénéfice inexistant).

**Gain attendu.** Binaire plus petit (suppression effective des fonctions
mortes non-inlinées) et meilleure localité i-cache. Surtout sensible pour
un langage qui monomorphise (cf. F4). **(à confirmer)** : -5 à -20 % de
taille de section `.text` sur programmes important large stdlib.

**Ref.** `object.rs:184-227` (`write_module_to_file`), `:107-126`
(`module_to_binary_with_machine`), `pipeline.rs:160-171`
(`create_target_machine` côté passes), `linker.rs:316-322`.

---

### [P2] — **crates/axle_codegen/src/compiler/pipeline.rs:206-212, emit.rs:151-156, binary/object.rs:203-209**

**Gap.** `host_tuned_cpu_attrs` ne renvoie un CPU/feature que si la cible
effective **est l'hôte** (`pipeline.rs:207`). Toute cross-compile retombe
sur `(None, None)` ; idem pour l'émission objet (`emit.rs:152`
`TargetCpu::Native` seulement si host, sinon `Generic`). Conséquence :
compiler `--target aarch64-unknown-linux-gnu` même en `-O3` émet du code
**baseline générique** pour la cible, sans `-mcpu`/`-mtune`. Il n'existe
aucun chemin pour spécifier explicitement le CPU/features d'une cible
*différente* de l'hôte : `CodegenOptions` ne porte que `target_cpu` /
`target_features` alimentés par `host_tuned_cpu_attrs` (`pipeline.rs:36`),
et il n'y a pas de flag CLI `--target-cpu` / `--target-features` threadé
jusqu'ici. Le gating host-only est correct pour la *sûreté* (évite un
SIGILL, cf. commentaire `pipeline.rs:196-205`), mais il bloque toute
optimisation de cible cross.

**Fix.** Introduire une troisième source explicite (priorité :
flag explicite > host-tuné si cible==hôte > générique). Ajouter
`--target-cpu` / `--target-features` côté CLI, les porter dans
`CodegenOptions` et dans le ctor de machine (`pipeline.rs:159-168`,
`object.rs:203-220`). Le gating actuel reste : sans flag explicite ET
cible≠hôte → générique (sûr).

**Gain attendu.** Permet aux builds cross d'exploiter NEON/SVE,
AVX2/AVX-512 etc. de la cible — sinon perdu intégralement à `-O3`.
**(à confirmer par bench sur la cible)**.

**Ref.** `pipeline.rs:36-46` (`CodegenOptions`), `:159-171`
(`pass_target_machine`), `:206-212` (`host_tuned_cpu_attrs`),
`emit.rs:151-156`, `object.rs:203-220`.

---


### [P2] — **crates/axle_codegen/src/compiler/pipeline.rs:106 & :167, binary/object.rs:218, lib.rs:182**

**Gap.** `RelocMode::PIC` est câblé dans **tous** les ctors de
target-machine : `strip_dead_globals` (`pipeline.rs:106`),
`pass_target_machine` (`:167`), `write_module_to_file` (`object.rs:218`)
et `cached_layout_string` (`lib.rs:182`). Aucun knob pour `Static` /
`DynamicNoPic`. Pour un exécutable statique non-PIE, PIC impose une
indirection GOT/PLT sur l'accès aux globales et aux appels externes que
`RelocMode::Static` éliminerait. C'est un compromis perf ↔ sécurité
(ASLR/PIE), mais ici il est implicite et non configurable.

**Fix.** Exposer le mode de relocation (et le code-model) comme knob
dérivé de la cible/des flags, défaut `PIC` conservé pour la sécurité ;
permettre `Static` pour des builds « release perf » statiques. Garder une
seule source (un helper `reloc_mode(&self)` sur `Compiler`) plutôt que 4
littéraux dispersés — c'est aussi un point SSOT (les 4 sites doivent
rester cohérents).

**Gain attendu.** Suppression de l'indirection GOT/PLT sur globales/appels
pour binaires statiques. **(à confirmer)** : marginal sur code
compute-bound, sensible sur code à beaucoup d'accès globaux / appels
externes.

**Ref.** `pipeline.rs:98-109` & `:160-171`, `object.rs:211-220`,
`lib.rs:175-193`.

---

### [P3] — **crates/axle_codegen/src/compiler/emit.rs:72-80, config.rs:58-69**

**Gap.** À `O0`, l'émission objet passe `self.opt_level.to_inkwell()`
= `OptimizationLevel::None` (`config.rs:60`) au target-machine
(`emit.rs:77`). Le scheduler de sélection d'instructions / ordonnancement
tourne donc au minimum, en plus de l'absence de passes IR (F1). Même sans
réintroduire de passes IR, monter le tier *codegen* à `Less` à `O0`
donnerait un meilleur isel/scheduling à coût compile faible.

**Fix.** Découpler le tier codegen du flag « passes IR activées » :
`to_inkwell()` pourrait renvoyer `Less` pour `O0` (au lieu de `None`),
le `None` restant réservé au build bitcode reproductible si nécessaire.
À traiter conjointement avec F1.

**Gain attendu.** Léger, secondaire vis-à-vis de F1. **(à confirmer)**.

**Ref.** `emit.rs:64-81`, `config.rs:54-69`.

---


### [P3] — **crates/axle_codegen/src/lib.rs:138-150 (pin_module_layout)**

**Gap.** `pin_module_layout` pose triple + datalayout mais **aucun module
flag**. Notamment `"PIC Level"` / `"PIE Level"` ne sont pas posés alors
que `RelocMode::PIC` est utilisé à la création machine — une incohérence
flag-module ↔ reloc-mode peut pousser le backend vers un adressage
conservateur, et l'absence de `"PIE Level"` laisse le choix PIE au
linker sans cohérence amont. Impact perf indirect.

**Fix.** Poser les module flags adéquats (`PIC Level=2`, `PIE Level`
selon politique) dans `pin_module_layout`, en parallèle du datalayout.
**(à confirmer : magnitude réelle ; surtout cohérence/correction
d'addressing)**.

**Gain attendu.** Marginal, surtout cohérence backend. **(à confirmer)**.

**Ref.** `lib.rs:128-199`.

---

### [P3] — **crates/axle_codegen/src/compiler/pipeline.rs:91-117 (strip_dead_globals)**

**Gap.** À `O0` avec stdlib mergé, `strip_dead_globals` reconstruit un
target-machine générique **à chaque compile** (`pipeline.rs:95-109`) pour
ne lancer que `globaldce`. Le layout est caché (`lib.rs:155`) mais pas la
machine elle-même ; chaque `axle build -O0` paie un
`create_target_machine` (~ms) supplémentaire. Mineur mais récurrent dans
les harnais qui compilent en boucle (LSP, tests).

**Fix.** Soit cacher une machine générique par triple, soit (mieux, lié à
F1) si une mini-pipeline `O0` est introduite, `globaldce` y est intégré et
ce chemin séparé disparaît.

**Gain attendu.** Quelques ms par compile en mode batch. **(à confirmer)**.

**Ref.** `pipeline.rs:87-117`, `lib.rs:155-199`.

---

## Synthèse priorisée

| # | Sévérité | Fichier:ligne | Gap (1 ligne) | Fix | Gain |
|---|---|---|---|---|---|
| F2 | P2 **BLOQUÉ** | `object.rs` / `linker.rs` | pas de function/data-sections → `--gc-sections` inerte | inkwell 0.9 n'expose pas de setter | -5..-20 % `.text` (à conf.) |
| F3 | P2 | `pipeline.rs:206` / `emit.rs:151` / `object.rs:203` | cross-compile toujours générique, pas de `--target-cpu` | source CPU/features explicite + flag CLI | NEON/AVX cible (à conf.) |
| F5 | P2 | `pipeline.rs:106,167` / `object.rs:218` / `lib.rs:182` | `RelocMode::PIC` câblé, pas de `Static` | knob reloc (helper SSOT), défaut PIC | -indirection GOT/PLT (à conf.) |
| F6 | P3 | `emit.rs:77` / `config.rs:60` | scheduler isel `None` à `O0` | `to_inkwell()`→`Less` à `O0` | léger (à conf.) |
| F8 | P3 | `lib.rs:138-150` | aucun module flag (`PIC/PIE Level`) | poser les flags dans `pin_module_layout` | cohérence addressing (à conf.) |
| F9 | P3 | `pipeline.rs:91-117` | target-machine reconstruite par compile `O0` | cacher la machine générique entre compiles | quelques ms/compile (à conf.) |

> **Résolus (retirés).** F1 (mini-pipeline `O0`), F4 (`mergefunc` à O2+),
> F7 (`--icf=safe` + `-Wl,-O2` lld ELF) — voir le résumé en tête.

**Ordre d'attaque restant.** F2 est bloqué côté inkwell (rouvrir si l'API
expose function-sections). F3 et F5 sont des knobs de cible à exposer
proprement (CLI + SSOT). F6/F9 restent mineurs. Tout reste côté **policy
d'émission codegen** (quel spec/quelle machine pour quel niveau) — aucun
de ces fix ne dérive un fait de la forme HIR (CONV-001 respecté).

**Méthode de validation (non exécutée ici).** Chaque fix doit être
mesuré : `axle bench` avant/après, `--emit=llvm -O…` pour confirmer la
promotion mem2reg (F1) / la fusion (F4), `--emit=asm` + taille de section
pour F2/F7, et comparaison du delta à l'écart-type (un gain dans le bruit
n'est pas un gain). Vérifier que les samples restent verts (CONV-034) :
mem2reg/instcombine/simplifycfg/mergefunc/ICF sont sémantiquement neutres,
un sample qui rougit signalerait un bug, pas une optimisation.
