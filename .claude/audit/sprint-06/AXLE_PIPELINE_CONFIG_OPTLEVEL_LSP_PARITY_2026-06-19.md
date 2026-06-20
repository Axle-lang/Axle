# Configuration du pipeline, opt-level & parité LSP

> **Date** : 19 juin 2026
> **Thématique** : `PipelineConfig` / `TransformsToggle` / `for_lsp()` — cohérence des presets et risque de divergence silencieuse.
> **Sévérité** : maintenabilité + risque de bug LSP silencieux — moyenne.
> **Risque de régression** : faible (réorganisation de presets iso-comportement).

---

## 1. L'opt-level est **plat** au niveau HIR

**Fichier** : `crates/axle_sema/src/hir_passes/pipeline.rs`, `TransformsToggle::for_opt_level`.

```rust
pub(crate) fn for_opt_level(level: u8) -> Self {
    match level {
        0 => Self { /* TOUS les transforms ON */ },
        1..=3 => Self::for_opt_level(0),     // ← identique à 0
        _     => Self::for_opt_level(3),     // ← qui retombe sur 0
    }
}
```

### Constat

`-O0`, `-O1`, `-O2`, `-O3` exécutent **exactement le même** ensemble de transforms HIR. Le commentaire l'assume : « Levels 1–3 currently match level 0 — the build runs the same HIR transforms at every level and leaves the LLVM-IR opt level to codegen. »

C'est **cohérent** avec la philosophie revendiquée (« -O0 a déjà les optimisations »), mais cela a 3 conséquences à expliciter :

1. **Le paramètre `level` est quasi vestigial au niveau HIR.** Toute la plomberie `for_opt_level(level)` ne produit qu'**une** configuration. Un lecteur croit qu'il y a une progression d'optimisation par niveau ; il n'y en a pas.
2. **Pas de mode HIR « debug/rapide ».** Il n'existe aucun preset où les transforms HIR sont désactivés pour une compilation `-O0` plus rapide / plus facile à déboguer (HIR proche de la source). Le seul preset « transforms réduits » est `for_lsp()`.
3. **La récursion `_ => for_opt_level(3) → for_opt_level(0)`** est un détour inutile : `_` et `1..=3` mènent tous à `for_opt_level(0)`. Lisibilité : autant écrire `_ => Self::for_opt_level(0)` une fois, ou un commentaire « tous les niveaux convergent vers le preset HIR unique tant que la différenciation par niveau n'est pas implémentée ».

### Recommandation

**Sans introduire de feature**, clarifier l'intention :
- Soit **assumer explicitement** un preset HIR unique : renommer/documenter `for_opt_level` en notant « retourne le preset HIR canonique ; la différenciation par niveau est portée par codegen (LLVM passes), pas par le HIR ». Simplifier le `match` (un seul bras effectif).
- Soit, si une différenciation HIR est *prévue* (ex. `-O0` sans `licm`/`cse`/`auto_vectorize` pour des builds debug plus rapides), **documenter le plan** — mais ça relèverait d'une feature, donc hors mandat actuel.

→ Recommandation immédiate : **simplifier + documenter** (option 1). Le `level` reste accepté pour compat CLI mais son effet HIR réel est nommé honnêtement.

---

## 2. `for_lsp()` : liste d'opt-out manuelle = hasard de maintenance

**Fichier** : même, `PipelineConfig::for_lsp()`.

```rust
pub(crate) fn for_lsp() -> Self {
    let mut cfg = Self::for_opt_level(0);
    cfg.transforms.inline_trivial = false;
    cfg.transforms.dce = false;
    cfg.transforms.peephole = false;
    cfg.transforms.strength_reduce = false;
    cfg.transforms.auto_vectorize = false;
    cfg.transforms.self_tail_call = false;
    cfg.transforms.licm = false;
    cfg.transforms.cse = false;
    cfg.diagnostics = DiagnosticToggle::ErrorsOnly;
    cfg
}
```

### Le problème : opt-out, pas opt-in

`for_lsp()` part de « tout ON » puis **désactive à la main** 8 passes qui réécrivent/suppriment des expressions (et casseraient l'index de spans du LSP : hover, goto-def, signature-help). C'est une **liste d'exclusion manuelle**.

**Hasard de maintenance** : le jour où quelqu'un ajoute une nouvelle passe qui réécrit des expressions (mettons `fold_branches`) et **oublie** d'ajouter `cfg.transforms.fold_branches = false` dans `for_lsp()`, alors :
- la compilation passe,
- les tests CLI passent,
- mais **le LSP casse silencieusement** : hover/goto sur les expressions réécrites renvoient `None`, sans aucune erreur.

C'est exactement la même classe de bug que « oublier le flip `analyses_run` » (rapport 02 §2) ou « oublier d'exclure une passe span-affectante ». Un opt-out manuel est un piège.

### Recommandation : inverser en opt-in, ou rendre la propriété déclarative

**Option A (préférée) — déclarer la propriété par passe.** Chaque transform porte un attribut « préserve-t-il les spans source ? » :

```rust
struct TransformSpec { flag_name: …, preserves_source_spans: bool }
```

`for_lsp()` ne devient plus une liste à maintenir : il active **seulement** les passes `preserves_source_spans == true` (const_fold sur littéraux purs, escape_promote, slot_class, uninit_alloc, monotonic_break — celles que `for_lsp` laisse aujourd'hui ON). Ajouter une passe span-destructive **sans** la déclarer la laisse **OFF par défaut en LSP** → fail-safe (au pire une optim manque en LSP, jamais un hover cassé).

**Option B (minimale) — test de garde.** Un test qui compile un fixture en mode LSP et vérifie que l'index de spans couvre toutes les positions source d'un programme témoin (let unused, call, param). Si une nouvelle passe casse les spans, le test pète. Moins propre que A mais sans refonte.

### Cohérence du double signal `inline_trivial`

`for_lsp()` flippe `inline_trivial = false` **et** le commentaire dit que c'est aussi piloté par `AnalyzeOptions::with_inline_trivial(false)` / `ctx.inline_trivial`. Il y a **deux** sources pour le même signal (le `cfg` ici, et `ctx.inline_trivial` lu dans `orchestrate::build`). Vérifier qu'elles ne peuvent pas diverger (ex. `ctx.inline_trivial = true` mais `cfg.transforms.inline_trivial = false`). Le `build()` de `SemaPipeline` choisit `for_lsp()` **quand** `!ctx.inline_trivial` — donc cohérent par construction, mais ce couplage implicite mérite un commentaire unique « source de vérité = `ctx.inline_trivial`, `cfg` en est dérivé ».

---

## 3. `DiagnosticToggle` : `ErrorsOnly` en LSP — vérifier la complétude

`for_lsp()` met `diagnostics = ErrorsOnly` (pas de warnings en hover). C'est un choix UX défendable. Vérifier que **tous** les sites d'émission de warning consultent bien ce toggle (sinon un warning fuiterait en LSP). Un `grep` des sites de warning vs lecture de `DiagnosticToggle` confirmerait l'exhaustivité. (Non vérifié exhaustivement ici — à faire.)

---

## 4. Synthèse

| # | Constat | Risque | Action | Priorité |
|---|---------|--------|--------|----------|
| 1 | opt-level plat au HIR | confusion lecteur | simplifier + documenter le preset unique | moyenne |
| 2 | `for_lsp()` = opt-out manuel | **LSP cassé silencieusement** à l'ajout d'une passe | rendre opt-in déclaratif (`preserves_source_spans`) | **haute** |
| 2b | double source `inline_trivial` | divergence possible | commentaire « source de vérité » | basse |
| 3 | `ErrorsOnly` complet ? | warning fuit en LSP | audit des sites de warning | moyenne |

**Cœur du rapport** : le point 2. Transformer la liste d'exclusion `for_lsp()` en propriété déclarative par passe élimine une classe entière de bug LSP silencieux et applique exactement la consigne « nos modifications doivent aider à prévenir les bugs ».
