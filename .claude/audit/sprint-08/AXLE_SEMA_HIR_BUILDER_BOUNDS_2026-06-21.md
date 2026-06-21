# Audit sprint-08 — `axle_sema/src/hir_builder/bounds/`

**Thématique** : inférence de bornes statiques pour l'accès indexé `arr[idx]` —
range tracking par local (`IntRange`), scope empilé (`BoundsScope`), propagation
de contraintes depuis les conditions `if`, et finalisation de la
`BoundsCheckPolicy` (Elided / Checked) lue par codegen. Périmètre : `mod.rs`,
`infer.rs`, `propagate.rs`.

**Sévérité dominante** : S3 (le module est globalement sain ; les findings sont
des cas-limites latents et de la dette mineure, pas des trous de sûreté actifs).

**Risque de régression** : FAIBLE. Toutes les corrections proposées sont
iso-sémantiques (durcissement de cas-limites, normalisation d'un état illégal,
documentation). Aucune ne change le verdict Elided/Checked sur du code réaliste.

---

## Préambule — ce qui est SAIN (pour calibrer, et éviter une « correction » destructrice)

Ce module est, dans l'ensemble, d'une qualité défensive remarquable sur l'axe le
plus dangereux (élision de bornes = sûreté mémoire). En particulier :

- **Le sens de l'élision est correct.** `check_index_access`
  (`mod.rs:77-91`) n'émet `Elided` que sur la preuve positive
  `lo >= 0 && hi <= n` (`mod.rs:86`). Tout le reste tombe sur `Checked`
  (le défaut conservateur). Une range inconnue, à un côté, ou un récepteur
  non-array donnent `Checked`. C'est le bon défaut : un faux `Checked` coûte
  une garde superflue, jamais un accès hors-bornes.
- **Tout l'overflow arithmétique signé est gardé** par `checked_*` et dégrade
  vers `unknown()` (= `Checked`) au lieu de wrapper : `IntRange::exact` à
  `i64::MAX` (`mod.rs:112`), Neg à `i64::MIN` (`infer.rs:36-37`), Add/Sub/Mul/Div
  (`infer.rs:78-122`), et surtout le **round-trip du `Shl`** (`infer.rs:188-200`)
  qui détecte la troncature silencieuse de `checked_shl` — un piège subtil traité
  correctement, avec un test dédié (`test_apply_bit_shl_lossy_shift_yields_unknown`).
- **Le `Shr` garde le shift-count-overflow** via `checked_shr` (`infer.rs:211`),
  avec un test pour la range `[64,64)` contradictoire (`shift_by_degenerate_range_does_not_panic`).
- **La variable d'induction `for-of` est déclarée `Const`** (`loops.rs:318`),
  donc non-réassignable dans le corps : la range épinglée par
  `bind_induction_range` ne peut pas devenir périmée par une mutation — la
  cause classique d'élision unsound est ici fermée par construction.
- **Le `var_decl` ne mémorise une range que pour les `Const`** (`var_decl.rs:114`) :
  un mutable n'a jamais de range stale.
- **Les matchs sur `CmpOp` / `ArithOp` / `BitOp` sont exhaustifs**, `NotEq` est
  un bras documenté vide (`propagate.rs:122`) plutôt qu'un `_`. Aucun bras `_`
  masquant un futur variant dans la logique de propagation.
- **Push/pop symétriques** dans `if_stmt.rs` (then : 32/41, else : 47/63), et
  `BoundsScope::pop` protège la frame racine (`mod.rs:149`).
- **Couverture de tests excellente** sur l'arithmétique de range, les overflow,
  et la table de vérité de `check_index_access` (les 8 tests `mod.rs:296-355`).

Les findings ci-dessous sont donc du raffinement, pas du sauvetage.

---

## Finding 1 — `IntRange` peut représenter une range inversée `lo > hi` (état illégal représentable) ; faux positif E0293 possible sur une boucle vide

**Sévérité : S2** (bug logique : faux diagnostic sur du code valide, quoique mort).

### Le fait

`IntRange::from_range` ne pose aucune précondition `lo <= hi` :

```rust
// mod.rs:116
pub(crate) fn from_range(lo: i64, hi: i64) -> Self {
    Self { lo: Some(lo), hi: Some(hi) }
}
```

Le caller `bind_induction_range` (`stmt/loops.rs:205-235`) construit la range
d'une boucle `for i in lo..hi` directement à partir des littéraux, sans vérifier
l'ordre :

```rust
// loops.rs:224-234
let hi_excl = if rb.inclusive { /* hi+1, checked */ } else { *hi };
ctx.fn_ctx.bounds_scope.bind_local(*id, IntRange::from_range(*lo, hi_excl));
```

Pour une range **inversée / vide** comme `for i in 5..2 { arr[i] }`, on épingle
`IntRange { lo: Some(5), hi: Some(2) }`. Dans `check_index_access`, avec un petit
tableau (`i32[4]`), l'arm de borne supérieure (`mod.rs:82`) teste
`hi > n || lo >= n` → `2 > 4` faux, `5 >= 4` **vrai** → émet
`SemanticError::index_out_of_bounds(5, 2, 4)`, donc **un E0293 sur une boucle
dont le corps ne s'exécute jamais** (range vide). Le message lui-même est
absurde pour le lecteur : « range [5..2[ exceeds array length 4 ».

Symétriquement, avec un tableau assez grand (`i32[6]`) la même range inversée
satisfait l'arm d'élision (`mod.rs:86` : `5 >= 0 && 2 <= 6`) → `Elided`. Ici
c'est **inoffensif au runtime** (corps mort, jamais exécuté), mais c'est une
élision décidée sur une range qui viole son propre invariant documenté
(« `[lo, hi[` », `mod.rs:94`).

### Pourquoi c'est un risque ou un bug

1. **Faux positif compilateur** : `for i in 5..2 { arr[i] }` est du code Axle
   légal (boucle à zéro itération) qui devrait compiler, et qui se fait rejeter
   par E0293 sur certains tailles de tableau. Un faux `compile_fail` viole le
   contrat « provably bad accesses only » énoncé en tête de `check_index_access`
   (`mod.rs:35-39`).
2. **État illégal représentable** : la doc de `IntRange` (`mod.rs:94-103`)
   affirme `[lo, hi[`, ce que tout consommateur suppose. Une range inversée est
   un état que le type autorise mais que la sémantique interdit — exactement le
   genre de modèle de données à rendre non-représentable.

### Correction / durcissement proposé (iso-sémantique)

Normaliser une range vide/inversée vers une range **vide canonique non-inférable**
au point de construction, pour qu'aucune preuve (ni positive ni négative) n'en
soit tirée. La voie la plus propre et la plus locale : dans `bind_induction_range`,
ne pas épingler quand `lo >= hi_excl` (boucle vide → corps mort, aucune contrainte
utile) :

```rust
// loops.rs, avant le bind
if *lo >= hi_excl {
    return; // range vide : corps mort, aucune borne à propager
}
ctx.fn_ctx.bounds_scope.bind_local(*id, IntRange::from_range(*lo, hi_excl));
```

Cela supprime le faux E0293 et l'élision-sur-range-inversée d'un seul coup, sans
toucher au comportement runtime (le corps reste mort). Iso-sémantique pour toute
range non-vide.

Optionnellement (durcissement défense-en-profondeur du *type*, séparable), faire
de `from_range` un constructeur total qui collapse l'inversion vers une range
vide reconnaissable, OU ajouter un `debug_assert!(lo <= hi)` documentant
l'invariant pour les autres callers (`apply_arith`/`apply_bit` le préservent
déjà, cf. préambule). À ne pas faire en `assert!` de prod (CONV-023).

---

## Finding 2 — `propagate_from_condition` ne purge pas une range pré-existante quand la condition la contredit

**Sévérité : S3** (dette de précision ; pas un trou de sûreté — le sens reste
conservateur, mais une combinaison de contraintes peut produire une range vide
non détectée).

### Le fait

`apply_cmp` ne fait que **resserrer** une borne via `constrain_hi` / `constrain_lo`
(`propagate.rs:91-124`), qui prennent un `min`/`max` avec la valeur existante :

```rust
// mod.rs:175
r.hi = Some(r.hi.map(|e| e.min(hi)).unwrap_or(hi));
// mod.rs:194
r.lo = Some(r.lo.map(|e| e.max(lo)).unwrap_or(lo));
```

Rien ne vérifie, après resserrement, que la range reste cohérente (`lo < hi`).
Un enchaînement `if (i >= 10) { if (i < 5) { arr[i] } }` produit
`lo = max(?, 10) = 10`, `hi = min(?, 5) = 5` → range `[10, 5[` (vide,
contradictoire). Le corps interne est mort (inatteignable), mais comme au
Finding 1, `check_index_access` peut alors soit cracher un E0293 trompeur, soit
élider sur une range inversée.

### Pourquoi c'est un risque ou un bug

C'est la même classe de bug que le Finding 1, mais atteinte par *propagation*
plutôt que par construction directe. Le corps est toujours du code mort (donc
pas de UB au runtime), mais le verdict (E0293 vs Elided) dépend de la taille du
tableau et de l'ordre des contraintes — comportement imprévisible et non testé.

### Correction / durcissement proposé (iso-sémantique)

Une fois le Finding 1 corrigé au point de consommation, la robustesse se gagne
mieux **dans `check_index_access`** que dans chaque caller : traiter une range
épinglée incohérente (`lo >= hi`) comme « inconnue » (corps mort → ne rien
prouver), juste avant le `match` de `mod.rs:77` :

```rust
let r = infer::infer_range(idx, scope);
// Une range vide (lo >= hi) provient d'un corps mort (contraintes
// contradictoires) : ne rien prouver ni infirmer.
let r = match (r.lo, r.hi) {
    (Some(lo), Some(hi)) if lo >= hi => IntRange::unknown(),
    _ => r,
};
```

Ce garde unique couvre Finding 1 ET Finding 2 (toute provenance d'une range vide :
induction inversée, propagation contradictoire, arithmétique). Résultat
iso-sémantique : sur une range valide non-vide rien ne change ; sur une range
vide, on passe à `Checked` sans erreur (le code mort compile, la garde runtime
est de toute façon jamais exécutée). C'est la correction la plus économe et la
plus défensive ; je la recommande **à la place** de patcher chaque caller.

---

## Finding 3 — cast `u64 -> i64` non gardé sur la longueur statique du tableau

**Sévérité : S4** (latent purement théorique ; aucune incidence sur du code
réaliste, et la direction d'erreur est sûre).

### Le fait

`static_len` est un `u64` (`ArraySize::Static(n)`, `mod.rs:64`), mais les
comparaisons le re-castent en `i64` :

```rust
// mod.rs:82
(Some(lo), Some(hi), Some(n)) if hi > n as i64 || lo >= n as i64 => { ... }
// mod.rs:86
(Some(lo), Some(hi), Some(n)) if lo >= 0 && hi <= n as i64 => Elided,
```

Pour `n > i64::MAX` (≈ 9.2×10¹⁸ éléments), `n as i64` devient négatif et les
comparaisons deviennent dénuées de sens.

### Pourquoi c'est un risque ou un bug

Théoriquement, un `n` géant casté négatif ferait échouer l'arm 86
(`hi <= négatif` → faux) → tombe sur `Checked` : **la direction reste sûre**
(jamais d'élision indue). L'arm 82 pourrait émettre un E0293 spurieux, mais une
range `idx` aussi grande n'existe pas en pratique. Un `Array<T, n>` avec
`n > i64::MAX` ne peut de toute façon pas être alloué (la taille en octets
déborde bien avant). C'est donc un finding d'hygiène, pas un bug exploitable.

### Correction / durcissement proposé (iso-sémantique)

Comparer dans le domaine non-signé après avoir établi `lo >= 0` / `hi >= 0`
(déjà garanti dans l'arm d'élision), ou centraliser la conversion en un helper
nommé qui sature explicitement :

```rust
// hi et lo sont déjà connus >= 0 dans l'arm d'élision ; comparer en u64
(Some(lo), Some(hi), Some(n)) if lo >= 0 && (hi as u64) <= n => Elided,
```

Aucune incidence sur les tailles réalistes ; supprime juste le cast ambigu.
À traiter comme nettoyage opportuniste, pas comme priorité.

---

## Finding 4 — `Span::dummy()` dans les fixtures de test (conforme), mais `check_index_access` n'a aucun test pour la range inversée

**Sévérité : S3** (lacune de tests sur précisément le cas-limite des Findings 1/2).

### Le fait

Les tests de `mod.rs` (`296-355`) couvrent : littéral in-range, induction
in-range, local inconnu, littéral OOB, littéral négatif, dynamic-array,
non-array. **Aucun** ne couvre une range épinglée avec `lo >= hi` (inversée /
vide), qui est justement le cas où le verdict est aujourd'hui dépendant de la
taille du tableau (Findings 1/2). De même, `infer.rs` et `propagate.rs` n'ont
pas de test prouvant qu'une contrainte contradictoire (`i >= 10 && i < 5`)
n'aboutit pas à une élision.

### Pourquoi c'est un risque ou un bug

La règle CONV-033 exige happy-path + au moins un cas d'erreur par unité. Le
comportement sur range vide n'est ni spécifié ni verrouillé par un test ; toute
régression future passerait inaperçue.

### Correction / durcissement proposé (iso-sémantique)

Après application du garde du Finding 2, ajouter (CONV-032) :

- `test_check_index_access_empty_range_is_checked_without_error` : bind
  `IntRange::from_range(5, 2)` sur le local, récepteur `i32[6]`, attend
  `(Checked, 0)` — verrouille la non-élision et l'absence de faux E0293.
- `test_propagate_contradictory_constraints_yields_empty_range` :
  `i >= 10` puis `i < 5` sur le même scope, assert que la range résultante est
  vide / non-prouvante.
- `bind_induction_range` : un test d'unité directement sur le helper avec une
  range littérale inversée, asserter qu'aucune range n'est épinglée.

---

## Finding 5 — Cohérence documentaire mineure : la doc de `check_index_access` mentionne « slot E0295 retired » (marqueur d'évolution)

**Sévérité : S4** (style / CONV-031 borderline).

### Le fait

```rust
// mod.rs:38-39
/// ... so the "needs an `if` guard" diagnostic is deferred (slot E0295
/// retired).
```

« slot E0295 retired » est une narration de l'évolution du code (un code d'erreur
a existé puis a été retiré). CONV-031 bannit la narration historique (« no longer »,
« previously », « retired ») au profit d'une description intemporelle de l'état
courant.

### Pourquoi c'est un risque ou un bug

Ce n'est pas un bug fonctionnel, mais la convention exige des commentaires
décrivant l'état présent comme définitif. « retired » n'a de sens que pour qui
connaît l'avant. Le watchdog `check_no_temporal_marker.sh` ne l'attrape pas
forcément (« retired » n'est pas dans sa liste de marqueurs process), d'où le
besoin du `@reviewer`.

### Correction / durcissement proposé (iso-sémantique)

Reformuler en état courant :

```rust
/// ... so the "needs an `if` guard" diagnostic is intentionally not
/// emitted: an unprovable index is accepted and left for the runtime
/// guard (BoundsCheckPolicy::Checked).
```

Pareillement, les commentaires « until Phase 2b » (`mod.rs:45`, `89`) et
« forward-compat marker for 2b » (`mod.rs:337`) sont des marqueurs temporels de
process à déplacer vers `.claude/roadmap/remaining.md` plutôt que d'être figés
dans le code (CONV-031). Décrire l'état présent : « codegen guards a static-length
receiver and emits a bare GEP for a dynamic receiver. »

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Sûreté mémoire ? | Correction iso-sém. |
|---|---------|---------------|----------|------------------|---------------------|
| 1 | Range inversée `lo > hi` représentable → faux E0293 / élision sur range vide (boucle `for i in 5..2`) | `mod.rs:116`, `loops.rs:224-234` | **S2** | Non (corps mort) | Skip bind si `lo >= hi_excl` |
| 2 | Contraintes contradictoires (`i>=10 && i<5`) → range vide non détectée | `propagate.rs:91-124`, `mod.rs:175,194` | **S3** | Non (corps mort) | Garde unique `lo >= hi → unknown()` dans `check_index_access` (couvre aussi #1) |
| 3 | Cast `u64 -> i64` non gardé sur `static_len` | `mod.rs:82,86` | **S4** | Non (direction sûre) | Comparer en `u64` (lo/hi déjà ≥ 0) |
| 4 | Aucun test pour range vide / contradictoire | `mod.rs:296-355`, `infer.rs`, `propagate.rs` | **S3** | — | 3 tests (CONV-032/033) |
| 5 | « slot E0295 retired » + « Phase 2b » : marqueurs temporels | `mod.rs:38-39,45,89,337` | **S4** | — | Reformuler en état présent (CONV-031) |

**Recommandation d'ordre** : appliquer le garde du Finding 2 (le plus rentable :
ferme #1 et #2 en un point), puis les tests du Finding 4, puis le nettoyage
documentaire (#5) et le cast (#3) en passe d'hygiène. Aucun de ces changements
ne modifie le verdict Elided/Checked sur du code réaliste — la sûreté mémoire de
l'élision n'est, à ma lecture, jamais compromise par le code actuel ; les
findings concernent des cas-limites de code mort et de la dette de précision/tests.
