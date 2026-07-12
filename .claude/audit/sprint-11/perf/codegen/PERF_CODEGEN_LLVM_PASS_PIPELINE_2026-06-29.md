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

- **P2**
  - **[F2] — BLOQUÉ (inkwell).** `function-sections` / `data-sections` non
    activables : le `create_target_machine` d'inkwell 0.9 est un 6-arg
    fixe sans paramètre pour ça, et aucun setter `TargetMachine`. Reste
    ouvert jusqu'à une API (ou un attribut de section par `FunctionValue`).
    `--gc-sections` / `-dead_strip` restent donc partiellement inertes.

- **P3**
  - **[F9]** `strip_dead_globals` reconstruit un target-machine générique à
    chaque compile `-O0` : le ctor est centralisé (`generic_target_machine`)
    mais la machine n'est pas cachée par triple entre compiles.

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
un langage qui monomorphise. **(à confirmer)** : -5 à -20 % de
taille de section `.text` sur programmes important large stdlib.

**Ref.** `object.rs:184-227` (`write_module_to_file`), `:107-126`
(`module_to_binary_with_machine`), `pipeline.rs:160-171`
(`create_target_machine` côté passes), `linker.rs:316-322`.

---

### [P3] — **crates/axle_codegen/src/compiler/pipeline.rs:91-117 (strip_dead_globals)**

**Gap.** À `O0` avec stdlib mergé, `strip_dead_globals` reconstruit un
target-machine générique **à chaque compile** (`pipeline.rs:95-109`) pour
ne lancer que `globaldce`. Le layout est caché (`lib.rs:155`) mais pas la
machine elle-même ; chaque `axle build -O0` paie un
`create_target_machine` (~ms) supplémentaire. Mineur mais récurrent dans
les harnais qui compilent en boucle (LSP, tests).

**Fix.** Cacher une machine générique par triple (le ctor est déjà
centralisé dans `generic_target_machine`) pour amortir le coût entre
compiles successives.

**Gain attendu.** Quelques ms par compile en mode batch. **(à confirmer)**.

**Ref.** `pipeline.rs:87-117`, `lib.rs:155-199`.

---

## Synthèse priorisée

| # | Sévérité | Fichier:ligne | Gap (1 ligne) | Fix | Gain |
|---|---|---|---|---|---|
| F2 | P2 **BLOQUÉ** | `object.rs` / `linker.rs` | pas de function/data-sections → `--gc-sections` inerte | inkwell 0.9 n'expose pas de setter | -5..-20 % `.text` (à conf.) |
| F9 | P3 | `pipeline.rs:91-117` | target-machine reconstruite par compile `O0` | cacher la machine générique par triple entre compiles | quelques ms/compile (à conf.) |

**Ordre d'attaque restant.** F2 est bloqué côté inkwell (rouvrir si l'API
expose function-sections). F9 reste mineur (caching de la machine
générique entre compiles). Les deux restent côté **policy d'émission
codegen** (quel spec/quelle machine pour quel niveau) — aucun de ces fix
ne dérive un fait de la forme HIR (CONV-001 respecté).

**Méthode de validation (non exécutée ici).** Chaque fix doit être
mesuré : `axle bench` avant/après, `--emit=asm` + taille de section pour
F2, et comparaison du delta à l'écart-type (un gain dans le bruit n'est
pas un gain). Vérifier que les samples restent verts (CONV-034) : un
sample qui rougit signalerait un bug, pas une optimisation.
