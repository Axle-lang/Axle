# Configuration du pipeline, opt-level & parité LSP

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : maintenabilité + risque de bug LSP silencieux — moyenne.

Le second constat tient tel quel ; le premier est fermé côté plomberie.

---

## 1. L'opt-level est plat au-dessus du plancher — dit, désormais

Il n'y a plus de `match` sur le niveau à surinterpréter : la porte est un `bool`,
`TransformsToggle::for_optional(enabled)`
(`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs:216-222`), et le fait est
nommé dans la doc d'`all()` (`pipeline.rs:169-173`) — « there is no per-level
gradation above the floor ». La plomberie ne ment plus.

Précision que ce rapport n'avait pas : les niveaux ne convergent pas tous sur le
preset de `0`. Il y a **deux** presets — `floor()` (`pipeline.rs:203-212`, les
seules transforms `PassTier::Lower`, dérivé de `Transform::tier`) et `all()`
(`:174-201`). `-O0` retombe sur `floor()`, `-O1..-O3` sur `all()` ; la
différenciation *au-dessus* du plancher appartient à codegen. Câblage :
`axle_cli/src/pipeline/workspace.rs:188`
(`.with_optional_passes(opts.opt_level.enables_hir_transforms())`), consommé
`hir_builder/pipeline/orchestrate.rs:110,114`.

Reste un site de doc à corriger : `hir_passes/inline_trivial/mod.rs:25` cite
encore `TransformsToggle::for_opt_level`, fonction supprimée, et le modèle plat
retiré.

## 2. `for_lsp()` est une liste d'exclusion, donc un piège à maintenance

`PipelineConfig::for_lsp()` (`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs:282`)
part de `for_optional(true)` puis **désactive à la main** les passes qui réécrivent
ou suppriment des expressions. Elles sont douze aujourd'hui, plus un drapeau de
config — `inline_trivial`, `ctor_inline`, `factory_inline`, `dce`, `peephole`,
`strength_reduce`, `auto_vectorize`, `self_tail_call`, `licm`,
`const_propagate_let`, `cse`, `safe_field_narrow`, `gather_prefetch` : trois de
plus que quand ce rapport a été écrit, chacune ayant dû être retenue ici à la
main. Le piège prédit a donc joué trois fois. Chaque exclusion porte
aujourd'hui un bon commentaire expliquant ce que l'index de spans perdrait — le
problème n'est pas la qualité de la liste, c'est sa nature.

Le jour où une passe qui réécrit des expressions est ajoutée sans être ajoutée **ici**,
la compilation passe, les tests CLI passent, et le LSP casse en silence : hover et
go-to-def renvoient `None` sur les expressions réécrites, sans la moindre erreur. Un
opt-out manuel fait porter la sûreté par la mémoire de celui qui ajoute la passe.

Deux remèdes, par ordre de solidité :

- **Déclaratif** : chaque transform déclare s'il préserve les spans source, et
  `for_lsp()` n'active que ceux qui le font. Une passe ajoutée sans le déclarer est
  **OFF en LSP par défaut** — au pire une optimisation manque dans l'éditeur, jamais un
  hover cassé. Le défaut tombe du bon côté.
- **Test de garde** : compiler un fixture en mode LSP et vérifier que l'index de spans
  couvre toutes les positions source d'un programme témoin. Moins propre, mais sans
  refonte, et ça transforme la casse silencieuse en test rouge.

Note connexe : `inline_trivial` a deux sources (`cfg.transforms.inline_trivial` et
`ctx.inline_trivial`, ce dernier lu par `orchestrate::build` pour choisir `for_lsp()`).
Elles sont cohérentes par construction — `build()` choisit `for_lsp()` quand
`!ctx.inline_trivial` — mais ce couplage mérite une ligne nommant la source de vérité,
sinon le prochain lecteur devra le re-déduire.
