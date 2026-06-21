# Audit ciblé — `axle_sema/src/hir_analyses/index_signedness/`

**Thématique** : analyse `known_nonneg` / `idx_signedness` / `RangeSignedness` —
le fait stampé que le GEP de `axle_codegen` lit pour choisir `zext` vs `sext`
(et le compare `ULT`/`SLT` de la boucle range). Recherche prioritaire : un
**faux positif `nonneg`** menant à un `zext` d'un index réellement négatif →
GEP non signé → accès hors-bornes silencieux.

**Sévérité dominante** : S2 (un faux positif `nonneg` est exploitable en
sûreté mémoire dans une fenêtre étroite, là où codegen n'émet ni garde ni
preuve de borne).

**Risque de régression des corrections proposées** : faible. La correction
centrale est strictement *durcissante* (démotion supplémentaire de locaux
écrits via un lvalue imbriqué) — elle ne peut que faire passer un index de
`KnownNonNeg`/`zext` à `Signed`/`sext`, ce qui produit la même valeur 64 bits
pour tout index réellement ≥ 0 et reste correct pour un index négatif. Aucun
sample `compile_pass`/`compile_fail` n'en dépend (preuve : aucun test ne
couvre le comportement de cette passe, cf. finding #4).

Périmètre lu intégralement :
`mod.rs`, `nonneg.rs`, `stamp.rs`. Consommateurs croisés inspectés :
`axle_codegen/.../mem/index/gep.rs`, `.../loops/range.rs`,
`axle_sema/.../hir_builder/bounds/mod.rs`,
`axle_hir/.../expr/signedness.rs`, `axle_hir/.../expr/call_target.rs`
(`HirLValue`), `axle_hir/.../visitor/visit_mut.rs`,
`axle_hir/.../program/binding.rs`.

---

## Finding #1 — Faux positif `nonneg` : les écritures cachées dans un *target* lvalue (`arr[i = -1] = …`, `arr[i++] = …`) ne démotent pas le local

### Le fait

Le collecteur `NonNegCollector` (pass 1) marque `written` un local **uniquement**
quand il est la cible directe (`as_local()`) d'un `Assign`/`Compound`/`IncDec`,
ou la cible d'un `&local`. Il **ne descend jamais dans le lvalue cible** d'une
affectation — il ne visite que la *valeur* du RHS :

`crates/axle_sema/src/hir_analyses/index_signedness/nonneg.rs:130-156`
```rust
HirExprKind::Assign(a) => {
    if let Some(id) = a.target.as_local() {   // None dès que target = Index/Field/Deref
        self.written.insert(id);
    }
    self.collect_expr(&a.value);              // visite la VALEUR, jamais le TARGET
}
HirExprKind::Compound(c) => {
    if let Some(id) = c.target.as_local() { self.written.insert(id); }
    self.collect_expr(&c.value);
}
HirExprKind::IncDec(d) => {
    if let Some(id) = d.target.as_local() { self.written.insert(id); }
    // pas de collect du target
}
```

Or `HirLValue::Index { receiver, idx, .. }`, `Field { receiver, .. }` et
`Deref(inner)` portent des **sous-expressions** (`call_target.rs:81-106`), et
ces sous-expressions peuvent contenir une écriture. L'assignation est une
expression infixe en Axle (`parser/src/expressions/infix.rs:24`,
`parse_infix_assignment`), donc `arr[i = -1]` / `arr[i++]` / `*(p[j--])` sont
syntaxiquement productibles et atteignent le HIR sous la forme
`Assign { target: Index { idx: Assign(i, -1) }, value }`.

Chaîne d'exploitation (conceptuelle) :
```axle
let i = 0;          // seedé nonneg (IntLiteral 0)   nonneg.rs:43
arr[i = -1] = 5;    // target = Index{ idx: Assign(i, -1) } — i jamais marqué written
buf[i];             // stamp KnownNonNeg → codegen zext(i) = 0xFFFF_FFFF → OOB
```

À comparer avec la passe de *stamp* (pass 2) qui, elle, descend correctement
dans le target via le walker canonique
(`stamp.rs:43-53` → `walk_hir_lvalue_mut`, `visit_mut.rs:340-343` visite
`receiver` ET `idx`). **Les deux moitiés de la même passe ont une couverture de
descente asymétrique** : pass 2 voit l'index dans le target, pass 1 n'y voit pas
l'écriture.

### Pourquoi c'est un risque / un bug

`idx_signedness = KnownNonNeg` fait émettre `zext` au lieu de `sext`
(`gep.rs:74-98`). Pour un index réellement négatif, `zext` produit une valeur
i64 énorme. La seule garde qui rattrape ce cas est le trap `icmp uge`
(`gep.rs:248-277`), émis **uniquement** quand `BoundsCheckPolicy::Checked`
(`gep.rs:156`). La fenêtre dangereuse est donc un récepteur où codegen
n'émet ni trap ni preuve : un wrapper-pointeur (`HeapOwned<T>` …) indexé pour
lequel `const_len` est `None` et `is_dynamic_array()` est faux — aucun
`emit_bounds_trap` n'est alors produit même sous `Checked` (`gep.rs:156-166`).
Dans cette fenêtre, le `zext` d'un index négatif est un **GEP hors-bornes
silencieux** (lecture/écriture mémoire arbitraire) — exactement le « pas de
merde mémoire » à proscrire. C'est une violation directe du contrat
« sema décide » : la décision `nonneg` est prise sur une vue *incomplète* des
écritures.

Reachabilité : étroite (il faut une écriture nichée dans un sous-index de LHS
+ un récepteur non gardé), mais la conséquence est S1 si atteinte ; je classe
S2 car l'amorçage exige une forme de code peu commune et la couverture de trap
de codegen masque la majorité des cas.

### Correction / durcissement proposé (iso-sémantique)

Faire descendre le collecteur dans les sous-expressions du *target* lvalue,
exactement comme le walker canonique le fait pour le stamp. Ajouter un helper
`collect_lvalue` et l'appeler depuis les trois bras de mutation, en gardant le
marquage `written` existant :

```rust
fn collect_lvalue(&mut self, lv: &HirLValue) {
    match lv {
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        HirLValue::Field { receiver, .. } => self.collect_expr(receiver),
        HirLValue::Index { receiver, idx, .. } => {
            self.collect_expr(receiver);
            self.collect_expr(idx);
        }
        HirLValue::Deref(inner) => self.collect_expr(inner),
    }
}
```
puis dans `collect_expr` :
```rust
HirExprKind::Assign(a) => {
    if let Some(id) = a.target.as_local() { self.written.insert(id); }
    self.collect_lvalue(&a.target);   // <— ajouté : voit les écritures nichées
    self.collect_expr(&a.value);
}
// idem pour Compound (collect_lvalue + collect_value) et IncDec (collect_lvalue)
```
Ceci est strictement durcissant (ne fait qu'ajouter des démotions) et
ré-utilise la même topologie de descente que `walk_hir_lvalue_mut`, supprimant
l'asymétrie entre les deux moitiés. C'est `match HirLValue` (pas
`match HirExprKind`) → hors champ CONV-002.

**Sévérité : S2.**

---

## Finding #2 — `HirLocal::known_nonneg` est écrit mais jamais lu ; deux commentaires de codegen décrivent une lecture qui n'existe pas

### Le fait

`mod.rs:38-39` calcule et écrit `local.known_nonneg` pour chaque local :
```rust
for local in f.locals.iter_mut() {
    local.known_nonneg = nonneg_set.contains(&local.id);
}
```
Grep exhaustif de `\.known_nonneg` sur tout le workspace : la seule **lecture**
est l'écriture ci-dessus ; tous les autres sites sont soit l'initialisation à
`false` (`binding.rs:161` et constructions par défaut), soit des **commentaires**.
Aucun code de production ne lit ce champ. La décision `nonneg` réellement
consommée par codegen passe par `IndexSignedness` (sur l'index) et
`RangeSignedness` (sur la range) — pas par le booléen par-local.

Pire, deux commentaires de `axle_codegen/.../loops/range.rs` affirment le
contraire :
```text
range.rs:91-92  // … the induction's nonneg flag is on `HirLocal::known_nonneg`. Codegen reads both.
range.rs:144-146 // The induction's nonneg-ness is stamped on `HirLocal.known_nonneg` … codegen reads that field …
```
Or le code juste à côté lit `range.signedness` (`RangeSignedness`,
`range.rs:93`), **pas** `known_nonneg`. Le commentaire ment sur la source du
fait.

### Pourquoi c'est un risque / un bug

1. Champ HIR mort : il est sérialisé dans `HirLocal` (donc dans le blob
   `stdlib_meta.bin`) et recalculé à chaque passe pour rien — coût + surface
   d'état illégal (un futur lecteur peut le croire fiable alors qu'il n'est
   validé par aucun test, cf. finding #1).
2. Commentaire faux = pire qu'absent (CONV-029 : « INTENT et WHY » ; ici le WHY
   énoncé est inexact). Un mainteneur qui « durcit la lecture de `known_nonneg` »
   travaillerait sur un champ non lu.

### Correction / durcissement proposé (iso-sémantique)

Deux options, au choix selon l'intention long terme :

- **(A) Supprimer le champ mort** : retirer `known_nonneg` de `HirLocal`
  (`binding.rs:139`), la boucle d'écriture `mod.rs:38-40`, et corriger les deux
  commentaires de `range.rs` pour pointer la vraie source (`range.signedness`).
  Attention : un champ sérialisable retiré impose de régénérer `stdlib_meta.bin`
  (tripwire connu) — à faire dans le même commit.
- **(B) Garder le champ mais corriger les commentaires** si une lecture future
  est planifiée (p.ex. un futur consommateur du flag par-local). Dans ce cas,
  remplacer le texte de `range.rs:91-92` / `144-146` par une description
  intemporelle de la vérité actuelle : « le witness lu ici est
  `RangeSignedness::BothNonNeg`, stampé par `index_signedness` ».

Recommandation : (A) — un champ HIR non lu est exactement le genre d'état
illégal-représentable que la constitution combat (« sema décide » suppose que
chaque champ stampé est *lu*). Iso-sémantique : aucune lecture ne disparaît.

**Sévérité : S3.**

---

## Finding #3 — La description du module promet « ALL its initialisers + assigns » mais la preuve ne couvre pas les `assign` à valeur littérale ≥ 0

### Le fait

`mod.rs:11-13` :
```text
//! A local is `known_nonneg` when ALL its initialisers + assigns
//! produce a non-negative value.
```
Le code, lui, ne raisonne **jamais** sur la valeur d'une affectation : toute
`Assign`/`Compound`/`IncDec` *démote* inconditionnellement
(`nonneg.rs:132-148`). Un `let i = 0; i = 3;` (3 littéral ≥ 0) sort donc du set
alors que le commentaire suggère qu'il devrait y rester. Le commentaire décrit
un modèle plus précis que l'implémentation.

### Pourquoi c'est un risque / un bug

Pas de bug de sûreté (le sur-conservatisme va dans le sens sûr : démoter de
trop ne produit jamais d'OOB, seulement un `sext` redondant). Mais c'est une
divergence doc↔code (CONV-035/036 : la doc d'aire doit dire la vérité). Le
sous-commentaire qui suit (`mod.rs:16-19`, « any write demotes the local ») dit,
lui, la vérité — la phrase d'introduction la contredit.

### Correction / durcissement proposé (iso-sémantique)

Reformuler `mod.rs:11-13` pour refléter l'approximation réelle, sans toucher au
code :
```text
//! A local is `known_nonneg` when its declaration init is a literal
//! ≥ 0 (or it is a for-of induction over `lo..hi`, `lo` literal ≥ 0)
//! AND no later write (`Assign`/`Compound`/`IncDec`/`&local`) touches
//! it — any write demotes the local (single-pass, value-flow-blind).
```
Pur changement de prose, zéro impact comportemental.

**Sévérité : S4.**

---

## Finding #4 — Lacune de tests : aucune couverture unitaire du comportement de la passe (seedage, démotion, stamping)

### Le fait

`nonneg.rs`, `stamp.rs` et `mod.rs` ne contiennent **aucun** module
`#[cfg(test)]`. La seule trace dans `tests/` est un test de *gating*
(`tests/pipeline_gating.rs:28-29` : « index_signedness must run ») qui vérifie
que le bit est levé, pas ce que la passe calcule. Aucun test ne vérifie :
- qu'un `let i = 0` puis usage `arr[i]` produit `KnownNonNeg` ;
- qu'une écriture `i = -1` démote (et que `arr[i]` retombe à `Signed`) ;
- qu'un `&i` démote ;
- que `RangeSignedness::BothNonNeg` n'est posé que si **les deux** bornes sont
  littérales ≥ 0 ;
- le cas d'erreur / conservatif (param, local non seedé → `Signed`).

### Pourquoi c'est un risque / un bug

CONV-032/033 : chaque unité doit couvrir le chemin nominal **et** au moins un
cas négatif. Une passe dont la sortie est *safety-critical* (elle pilote
`zext`/`sext` du GEP) sans test de régression est exactement le genre de surface
où un faux positif (finding #1) peut être réintroduit sans rien casser de
visible. C'est aussi ce qui rend la correction du finding #1 « sans risque de
régression » — il n'y a rien à régresser, ce qui est en soi le problème.

### Correction / durcissement proposé (iso-sémantique)

Ajouter un module `#[cfg(test)]` (dans `nonneg.rs` pour `compute_nonneg_locals`
et dans `stamp.rs` pour `classify_idx` / `idx_is_nonneg`), nommé
`test_<unit>_<scenario>_<expected>` :
- `test_compute_nonneg_literal_init_seeds_local`
- `test_compute_nonneg_later_assign_demotes_local`
- `test_compute_nonneg_addrof_demotes_local`
- `test_compute_nonneg_forof_literal_lo_seeds_induction`
- `test_compute_nonneg_assign_in_lvalue_index_demotes` (lock du finding #1)
- `test_classify_idx_param_is_signed` (cas conservatif)
- `test_stamp_range_both_literal_nonneg` / `…_mixed_signed`.

Ajout pur de tests : aucun impact sémantique.

**Sévérité : S3.**

---

## Axes audités jugés SAINS (pour éviter une « correction » destructrice)

- **Sûreté du seedage for-of** : seeder l'induction `id` sur `lo` littéral ≥ 0
  est correct quelle que soit la direction de la range — l'induction reste dans
  `[lo, hi)` ⊆ `[lo, ∞)`, donc ≥ 0 ; une range descendante/vide n'exécute aucun
  accès (`nonneg.rs:49-56`). **Ne pas durcir.**
- **Démotion globale (non flow-sensitive)** : `retain(|id| !written.contains(id))`
  (`nonneg.rs:18-21`) démote partout dès qu'il y a une écriture *quelque part* —
  conservatif et sûr (un faux *négatif* ne coûte qu'un `sext` redondant). Le
  seul trou est l'invisibilité des écritures nichées (finding #1), pas le modèle
  global lui-même.
- **Cohérence `IndexSignedness` expr ↔ lvalue** : la même passe stampe les deux
  faces (`stamp.rs:28-53`) via le walker canonique, donc `a[i]` et `a[i] = …`
  obtiennent le même verdict. Sain.
- **Défauts conservateurs** : `IndexSignedness::Signed` / `BoundsCheckPolicy::Checked`
  / `RangeSignedness::MixedSigned` par défaut (`signedness.rs:7-48`, verrouillés
  par tests). Un nœud non stampé retombe sur le witness sûr (`sext`/garde/signé).
  Sain et déjà testé.
- **Élision de borne vs faux positif `nonneg`** : `Elided` n'est rendu que pour
  un tableau statique avec preuve `0 ≤ idx < N` (`bounds/mod.rs:61-91`). Cette
  preuve impose `lo ≥ 0`, donc sous `Elided` la valeur est *réellement* ≥ 0 et
  `zext == sext` : un faux positif `nonneg` y est inoffensif. La fenêtre
  dangereuse (finding #1) est ailleurs (récepteur non gardé). Aucune action sur
  l'interaction `Elided`.
- **Pas de `unwrap`/`expect`/`panic`/`unreachable`** dans le périmètre
  (CONV-021/023) ; **pas de `Span::dummy()`** hors tests ; **pas de
  `match &x.kind` hors dispatcher** ailleurs que dans le collecteur, qui est un
  walker HIR de sema légitime (CONV-002 ne vise que codegen). Tailles de
  fichiers très en deçà de 450 lignes. **Rien à corriger sur ces axes.**
- **Exhaustivité des matches** : `collect_stmt` / `collect_expr`
  (`nonneg.rs`) énumèrent tous les variants sans bras `_` — un nouveau
  `HirStmtKind`/`HirExprKind` casse la compilation (CONV-003 respecté). Sain.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque de régression du fix |
|---|---------|---------------|----------|------------------------------|
| 1 | Faux positif `nonneg` : écritures nichées dans un *target* lvalue (`arr[i=-1]=…`, `arr[i++]=…`) non démotées → `zext` d'index négatif → GEP OOB dans la fenêtre non gardée | `nonneg.rs:130-156` (cf. `visit_mut.rs:340-343`) | **S2** | Faible (purement durcissant) |
| 2 | `HirLocal::known_nonneg` écrit mais jamais lu ; commentaires `range.rs` décrivent une lecture inexistante | `mod.rs:38-39`, `binding.rs:139`, `range.rs:91-92,144-146` | **S3** | Faible (suppression de champ mort + régén `stdlib_meta.bin`) |
| 4 | Aucun test unitaire du comportement de la passe (seedage / démotion / stamping) | `nonneg.rs`, `stamp.rs` (pas de `#[cfg(test)]`) | **S3** | Nul (ajout de tests) |
| 3 | Doc module : « ALL initialisers + assigns » contredit l'implémentation (toute écriture démote) | `mod.rs:11-13` vs `nonneg.rs:132-148` | **S4** | Nul (prose) |

**Recommandation d'ordre** : #1 (corriger le faux positif + son test de lock,
finding #4 partiel) → #2 (nettoyer le champ mort + commentaires faux) → #3
(prose). Le tout iso-sémantique : aucune sortie observable du compilateur ne
change pour un programme correct ; la seule différence est qu'un index
réellement négatif nichant son écriture dans un LHS perd son `zext` erroné.
