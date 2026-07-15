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

- **P3**
  - **[F9]** `strip_dead_globals` reconstruit un target-machine générique à
    chaque compile `-O0` : le ctor est centralisé (`generic_target_machine`)
    mais la machine n'est pas cachée par triple entre compiles.

---

## Findings


### [P3] — **crates/axle_codegen/src/compiler/pipeline.rs (strip_dead_globals)**

**Gap.** Avec stdlib mergé, `strip_dead_globals` reconstruit un
target-machine générique **à chaque compile**, à **tout niveau `-O`** (pas
seulement `-O0` : `prepare_user_module` appelle désormais
`strip_dead_globals` inconditionnellement dès que `stdlib_merged`, pour
que `globaldce` élague le résidu stdlib mort *avant* le pipeline
`default<O…>` plutôt qu'après). Le layout est caché (`lib.rs:155`) mais pas
la machine elle-même ; chaque compile paie un `create_target_machine`
(~ms) supplémentaire. Mineur mais récurrent dans les harnais qui
compilent en boucle (LSP, tests), et désormais plus fréquent qu'à l'origine
de ce finding (tout niveau `-O`, pas seulement `-O0`).

**Fix.** Cacher une machine générique par triple (le ctor est déjà
centralisé dans `generic_target_machine`) pour amortir le coût entre
compiles successives.

**Gain attendu.** Quelques ms par compile en mode batch. **(à confirmer)**.

**Ref.** `pipeline.rs:87-117`, `lib.rs:155-199`.

---

## Synthèse priorisée

| # | Sévérité | Fichier:ligne | Gap (1 ligne) | Fix | Gain |
|---|---|---|---|---|---|
| F9 | P3 | `pipeline.rs:91-117` | target-machine reconstruite par compile `O0` | cacher la machine générique par triple entre compiles | quelques ms/compile (à conf.) |

**Ordre d'attaque restant.** F9 reste mineur — et en fait **bloqué par le
type** : `TargetMachine` est `!Send + !Sync + !Clone`, donc un cache global
ne compile pas et un `unsafe impl Send` sur une machine partagée serait de
l'UB sous le harnais de test parallèle ; seul un `thread_local` serait sûr,
pour amortir un ctor générique bon marché dont le scrape de layout coûteux
est déjà caché (`lib.rs:155`). Non prioritaire. Ce fix reste côté **policy
d'émission codegen** — il ne dérive aucun fait de la forme HIR (CONV-001
respecté).

**Méthode de validation (non exécutée ici).** Chaque fix doit être
mesuré : `axle bench` avant/après, `--emit=asm` + taille de section pour
F2, et comparaison du delta à l'écart-type (un gain dans le bruit n'est
pas un gain). Vérifier que les samples restent verts (CONV-034) : un
sample qui rougit signalerait un bug, pas une optimisation.
