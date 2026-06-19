# Recomputation & complexité algorithmique — `sema` / `codegen`

> **Date** : 19 juin 2026
> **Thématique** : structures dérivées recalculées plusieurs fois, scans linéaires latents, frontières de phase qui empêchent le partage.
> **Sévérité** : performance + stabilité (un recalcul = une occasion d'incohérence entre copies).
> **Risque de régression** : faible à moyen (le partage doit respecter la fraîcheur des données).

---

## 1. `TypeIndices::compute` recalculé 3× en sema + 1× en codegen

**Source** : `crates/axle_hir/src/indices.rs` (la structure), appels en production :

| Appelant | Fichier | Phase |
|----------|---------|-------|
| `drop_insertion::run` | `axle_sema/.../hir_passes/drop_insertion/mod.rs:131` | bloc de checks (stage 3) |
| `exception_check::check` | `axle_sema/.../hir_checks/exception_check.rs:50` | bloc de checks (stage 3) |
| `zero_init::run` | `axle_sema/.../hir_analyses/zero_init.rs:30` | analyses (stage 5) |
| `ProgramCodegen` | `axle_codegen/.../ctx/program_codegen.rs:373` | codegen |

### Coût

La doc de `TypeIndices` annonce `O(T + F)`. En réalité, le **fallback ctor/dtor par nom** est plus coûteux :

```rust
// indices.rs — pour chaque classe SANS HirFunctionKind::Constructor :
for (class_id, def) in &program.types {
    if let HirTypeDef::Class { name, .. } = def {
        if !indices.constructors.contains_key(class_id) {
            let qualified_ctor = ctor_of(name);
            // SCAN LINÉAIRE de TOUTES les fonctions, par classe :
            if let Some(ctor_fn) = program.functions.iter().find(|f| f.name == qualified_ctor) { … }
        }
        // idem pour le dtor → 2ᵉ scan linéaire
    }
}
```

Pour `C` classes tombant dans le fallback nominal, c'est **O(C × F)**. Dans le cas général (classes avec `Constructor`-kind), le fallback est sauté ; mais le worst-case existe et se déclenche silencieusement selon comment les ctors ont été enregistrés.

### Constat de fond

Trois passes sema recalculent **la même** projection sur un programme qui, entre `drop_insertion` (stage 3) et `zero_init` (stage 5), ne change **pas** sa table de types ni de fonctions (les passes intermédiaires réécrivent des *corps*, pas des signatures de classe). Le 3ᵉ recalcul (codegen) est légitime (autre crate, autre `HirProgram` immuable), mais les **3 recalculs sema** sont partageables.

### Proposition

**(A) Index sema partagé, calculé une fois après `freeze()`.** Introduire dans le pipeline une étape `compute_shared_indices()` juste après `synthesize_destructors()` (donc après que les dtors synthétiques aient des `FunctionId`), produisant un `SharedIndices` portant :
- la map `destructors: HashSet<TypeId>` (utilisée par drop_insertion, cf. rapport 02 §6),
- `CalleeOwnershipMap` + `MethodFidMap` (cf. §2 ci-dessous),
- éventuellement `class_bases` / `class_by_name` si les checks en ont besoin.

Passée par `&SharedIndices` aux passes consommatrices. **Attention à la fraîcheur** : si `synth_dtor` ajoute des dtors *après* le calcul, l'index doit être calculé *après* `synth_dtor`. Le pipeline a justement `synthesize_destructors` avant `run_pre_check`, donc placer le calcul là est correct.

**(B) Renforcer `TypeIndices::compute` lui-même** : remplacer le double-scan nominal par une **pré-indexation des fonctions par nom** (`HashMap<&str, FunctionId>`) construite en un passage, puis lookup O(1). Cela supprime le O(C × F) **même** pour les appelants qui continuent d'appeler `compute` (codegen). À faire indépendamment de (A) car ça profite à tous.

> Recommandation : faire **(B) tout de suite** (gain isolé, zéro coordination), puis **(A)** dans la foulée de la refonte d'index du rapport 02 §3.

---

## 2. `build_lookup_tables` calculé 2× (escape + drop_insertion)

Déjà couvert au **rapport 02 §3**. Rappelé ici car c'est le même thème : `(CalleeOwnershipMap, MethodFidMap)` reconstruit dans deux passes alors qu'il ne dépend que de signatures stables entre les deux. → fusionner dans `SharedIndices` (option A ci-dessus).

---

## 3. Frontière de phase : `ffi_string_ownership` recalculé / mal placé

**Observation** : `ffi_string_ownership::compute` tourne **avant** `lower_async` (correct, documenté dans le code), mais la liste d'analyses du stage 5 le mentionne quand même (cf. rapport 01 §2.3). Ce n'est pas un *re*calcul ici (il ne tourne qu'une fois), mais la confusion documentaire fait croire à un doublon. Aucune action algorithmique — juste corriger la doc (rapport 01). Mentionné pour ne pas le compter à tort comme recompute.

---

## 4. Scans linéaires `functions.iter().find` / `types.iter().find`

**Mesure** : seulement **3 occurrences** en production sema+codegen (hors le fallback de `TypeIndices` traité au §1) :

| Fichier | Contexte | Verdict |
|---------|----------|---------|
| `hir_builder/stdlib_class/free_function.rs:130` | résolution d'une fonction stdlib par nom | acceptable (1 fois, init stdlib) |
| `hir_checks/closeable_check.rs:73` | `find_map` sur les types | acceptable (1 fois par check) |
| `pretty/mod.rs:111` | rendu (`--emit=hir`) | acceptable (hors chemin chaud) |

**Verdict** : le projet est **discipliné** ici. Aucun scan linéaire dans un chemin chaud (les boucles d'émission utilisent `TypeIndices` pour de l'O(1)). Le seul scan latent vraiment quadratique est le fallback de `TypeIndices` (§1), corrigé par (B).

---

## 5. Allocations/clones répétés (`.clone()`)

**Mesure** : `381` `.clone()` en production sema, `29` en codegen.

Le chiffre sema est élevé mais **attendu** pour un compilateur qui matérialise du HIR ; la plupart sont des `ty.clone()` (clonage de `HirType`, petit) ou des clones de sous-arbres lors de réécritures (inline_trivial, async_lowering — clones structurellement nécessaires). **Pas d'action globale recommandée** : un audit ligne-à-ligne dépasserait le ratio coût/bénéfice et risquerait des régressions.

**Action ciblée recommandée** : profiler (`axle build --verbose`, qui chronométre déjà chaque passe) sur un gros fichier `.axle` pour identifier *les* passes dominantes, puis ne traiter les clones que là. Ne pas micro-optimiser à l'aveugle.

---

## 6. Tableau de synthèse

| # | Item | Coût actuel | Cible | Coordination |
|---|------|-------------|-------|--------------|
| 1B | fallback ctor/dtor de `TypeIndices` | O(C × F) | O(C + F) via index nom→fid | aucune (isolé) |
| 1A | `TypeIndices` recalculé 3× sema | 3 × O(T+F) | 1× `SharedIndices` | rapport 02 §3 |
| 2 | `build_lookup_tables` ×2 | 2 × O(F+M) | 1× `SharedIndices` | rapport 02 §3 |
| 4 | scans `iter().find` | 3, hors chemin chaud | inchangé (OK) | — |
| 5 | `.clone()` | 381 sema | profiler d'abord | — |

---

## 7. Effet sur l'objectif « faciliter l'optimisation HIR avant LLVM »

Un `SharedIndices` unique calculé après `freeze()` donne à **toutes** les passes d'optimisation HIR un accès O(1) cohérent aux relations type↔ctor↔dtor↔méthodes, sans que chaque passe ne reconstruise sa propre vue. Cela :

1. **réduit le risque d'incohérence** (deux passes qui calculent « différemment » la même chose) ;
2. **abaisse le coût marginal d'ajouter une passe d'optimisation HIR** (elle consomme l'index au lieu de le rebâtir) ;
3. clarifie la **responsabilité** : `axle_hir` possède la structure d'index, le pipeline sema possède son cycle de vie (calcul après freeze, lecture seule ensuite).

C'est l'infrastructure qui rend les futures optimisations HIR « bon marché » à écrire — sans ajouter de feature.
