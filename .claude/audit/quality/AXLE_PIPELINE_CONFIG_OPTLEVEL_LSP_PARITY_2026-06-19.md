# Configuration du pipeline, opt-level & parité LSP

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : maintenabilité + risque de bug LSP silencieux — moyenne.

Les deux constats tiennent tels quels.

---

## 1. L'opt-level est plat au niveau HIR

`TransformsToggle::for_opt_level` fait converger tous les niveaux vers le preset de
`0` : `-O0`, `-O1`, `-O2` et `-O3` exécutent exactement le même ensemble de transforms
HIR, la différenciation étant portée par les passes LLVM côté codegen. C'est cohérent
avec la philosophie revendiquée (« -O0 a déjà les optimisations »), mais la plomberie
donne l'impression inverse : un lecteur voit un `match` sur le niveau et en déduit une
progression qui n'existe pas.

Le geste honnête ne coûte rien : nommer le fait dans la doc de la fonction — elle rend
le preset HIR canonique, la différenciation par niveau appartient à codegen — et
laisser le `match` dire la même chose que le commentaire. Le paramètre reste accepté
pour la compat CLI ; c'est son effet HIR qui doit cesser d'être surinterprété.

## 2. `for_lsp()` est une liste d'exclusion, donc un piège à maintenance

`for_lsp()` part de « tout activé » puis **désactive à la main** les passes qui
réécrivent ou suppriment des expressions (inline_trivial, ctor_inline, dce, peephole,
strength_reduce, auto_vectorize, self_tail_call, licm, cse). Chaque exclusion porte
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
