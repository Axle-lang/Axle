# Perf HIR — LICM

**Date:** 2026-06-29
**Lens:** perf

> Audit de consolidation (lecture seule, aucune édition de code). Cible :
> `crates/axle_sema/src/hir_passes/licm/` (`mod.rs`, `invariance.rs`).
> Contexte : `.claude/docs/sema/transforms/licm.md`, passes voisines
> (`cse.rs`, `hir_passes/mod.rs::record_binding_write`),
> prédicats `axle_hir::expr::predicates`.
> Toutes les pistes ci-dessous sont **semantics-preserving** sous les
> gardes indiquées ; les motions **non sûres** sont isolées en
> `## Soundness — hoists à NE PAS faire`.

---

## Résumé

La LICM actuelle est volontairement minimale : elle ne déplace qu'un
**`let x = <arith pure non-trappante>` de premier niveau** d'un corps de
`while` / `for-of`, dont le local est un scalaire by-value jamais
réassigné et dont tous les opérandes sont externes
(`mod.rs:120` `is_candidate`, `invariance.rs:79` `is_hoistable_init`).
Le surface d'arith reconnu est exactement
`Unary | ArithBinary | CmpBinary | BitBinary` sur feuilles
(`predicates.rs:193` `trivial_leaf_children`) — déjà aussi large que CSE.

Les optimisations manquées se situent toutes **au-delà de ce périmètre**,
et chacune vit dans une boucle (donc chaude par construction) :

| Prio | Optimisation manquée | Effort | Risque soundness |
|---|---|---|---|
| **P1** | Hoisting de **sous-expressions** invariantes (pas seulement un `let` entier) | élevé | faible (même que `let`) |
| **P1** | Hoisting des **loads invariants** (`obj.f`, `arr[k]`, `*p`) | moyen | moyen — exige garde anti-aliasing |
| **P1** | **Chaînes** d'invariants (`let a=w*h; let b=a*s`) non réglées en une passe | faible | nul |
| **P2** | Hoisting d'**appels purs non-throwing** invariants | moyen | moyen — gardé par `may_throw`/effets |
| **P2** | `Div`/`Mod` à **diviseur constant** non-nul rejetés en bloc | faible | nul (sous garde constante) |
| **P3** | `do-while` / `for` C-style exclus (`do-while` = hoist *plus* sûr) | faible–moyen | nul (do-while) |
| **P3** | **Condition** de boucle (`while i < n*s`) jamais allégée | moyen | faible |
| **P3** | `Cast` invariant + bloc imbriqué inconditionnel non hoistés | faible | faible |

---

## Findings

### [P1] — **invariance.rs:79 (`is_hoistable_init`) + mod.rs:100 (`pull_invariants`)** — hoisting de sous-expressions invariantes

**Optimisation manquée.** La passe ne déplace qu'un `let` complet de
premier niveau. Une sous-expression invariante *écrite en ligne* dans une
expression plus grande n'est jamais sortie :

```axle
for (i of 0..n) { pixels[i] = (w * h) + i; }   // w*h recalculé n fois
for (i of 0..n) { out[i] = base * scale + i;  } // base*scale recalculé
```

C'est le cœur historique de LICM, et il n'est pas câblé (doc
`licm.md:57-62` « Not wired : invariant *subexpressions* buried inside a
larger term »). `cse.rs` ne couvre PAS ce cas : il ne matérialise qu'une
sous-expression **répétée ≥2×** dans le bloc (`cse.rs:114` filtre
`*c >= 2`), et place son temporaire **dans le corps** de la boucle —
donc recalculé à chaque itération. Une occurrence unique invariante
n'est hoistée par personne.

**Coût.** Très chaud : motif omniprésent dans tout noyau numérique
(rendu, produit scalaire, transforms). Chaque itération paie une
multiplication / un calcul d'adresse qui pourrait être fait une fois.

**Où corriger.** Étendre `pull_invariants` (mod.rs:100) pour, au lieu de
seulement partitionner des statements entiers, **descendre dans les
expressions des statements gardés** et extraire chaque maximal-invariant
sous-arbre pur dans un `let _licm = <subtree>` du pré-header, en
remplaçant l'occurrence par une lecture du temporaire. La mécanique
existe déjà presque clé-en-main dans `cse.rs` :
`Cse::fresh_local` (cse.rs:205), `make_decl` (cse.rs:220),
`replace_keys` / `emit_decls` (cse.rs:138-201), plus `next_local_id`
(hir_passes/mod.rs:74). Réutiliser cette machinerie en l'alimentant avec
le test d'invariance (`operands_all_external`, invariance.rs:101) au lieu
du test « répété ≥2× ».

**Gain attendu.** Élevé. Sur un kernel `out[i] = a*b*c + i` avec `a,b,c`
invariants : 2 mul/itération économisées → réduction directe du chemin
chaud (à confirmer par `axle bench`).

**Ref.** mod.rs:100 ; invariance.rs:79 ; cse.rs:138-216 ; licm.md:57-62.

---

### [P1] — **invariance.rs:79 (`is_hoistable_init`) — rejet de Field/Index/Deref** — loads invariants non hoistés

**Optimisation manquée.** `is_hoistable_init` repose sur
`trivial_leaf_children` (predicates.rs:193), dont la whitelist exclut
`Field`, `SafeField`, `Index`, `Deref`, `TupleAccess`, `Cast`
(predicates.rs:212-261 → `None`). Donc un load invariant n'est jamais
sorti :

```axle
for (i of 0..n) { sum += obj.scale * data[i]; }  // obj.scale rechargé n fois
for (i of 0..n) { acc += *p + arr[k]; }           // *p et arr[k] (k invariant) rechargés
```

**Coût.** Très chaud et très fréquent : un load mémoire (cache hit ~4
cycles, miss ≫) répété par itération alors que l'adresse et la valeur
sont invariantes. Catégorie « invariant load » classique de LICM.

**Où corriger.** Deux briques déjà présentes :
1. `axle_hir::expr::predicates::is_read_only_expr` (predicates.rs:106)
   accepte **déjà** `Field/SafeField/Index/Deref/TupleAccess/Cast` sur
   opérandes read-only — c'est exactement le prédicat « cet init ne fait
   que lire la mémoire ». LICM peut l'utiliser comme surface élargie
   (au lieu de `is_pure_arith_leaf`) pour la *candidature* d'un load.
2. Une **garde anti-aliasing** : le hoist d'un load n'est sûr que si la
   boucle n'écrit pas la mémoire lue. `record_binding_write`
   (hir_passes/mod.rs:39-63) ignore *par conception* les écritures *à
   travers* un binding (`obj.f = …`, `arr[i] = …`, `*p = …`) — donc
   `LoopDeps.mutated_locals` ne les voit pas. Sous-approximation sûre et
   peu coûteuse : n'autoriser le hoist d'un load **que si le corps ne
   contient aucun store de place** (`HirLValue::Field/Index/Deref` en
   cible) **ni aucun appel** (un appel peut muter via pointeur). Cette
   info est calculable en une passe sur `collect`.

**Gain attendu.** Élevé sur les boucles lisant des champs invariants
d'objets (`obj.scale`, `cfg.size`) — extrêmement courant. À mesurer.

**Ref.** predicates.rs:106 (`is_read_only_expr`), :193 (whitelist
restreinte) ; hir_passes/mod.rs:39 ; licm.md:62 (« Invariance through
pointer writes (no alias analysis) »). **Voir aussi la garde en
`## Soundness`.**

---

### [P1] — **mod.rs:100 (`pull_invariants`) + invariance.rs:30 (`collect`)** — chaînes d'invariants non réglées en une passe

**Optimisation manquée.** `pull_invariants` partitionne les statements
**en une seule passe séquentielle**. Un local déclaré dans le corps est
mis dans `body_decls` (invariance.rs:44-45) et bloque tout init le lisant
(`ExternalCheck`, invariance.rs:112-127 → `ok = false`). Donc une chaîne :

```axle
for (i of 0..n) {
    let a = w * h;       // invariant → hoisté
    let b = a * scale;   // a ∈ body_decls → operands_all_external = false → PAS hoisté
}
```

`b` resterait dans la boucle alors qu'après hoisting de `a`, il devient
lui-même invariant. La doc mentionne le règlement bottom-up pour les
boucles **imbriquées** (mod.rs:29-34), mais **pas** pour une chaîne dans
le *même* corps.

**Coût.** Chaud et fréquent : tout calcul invariant multi-étapes
(`let dx = x2-x1; let len2 = dx*dx; …`).

**Où corriger.** Dans `pull_invariants` (mod.rs:100), traiter les
statements **dans l'ordre programme** et, à chaque `let` hoisté, **retirer
son local de `deps.body_decls`** (le promouvoir « externe ») avant
d'examiner les statements suivants. Comme un `let` précède toujours ses
usages, un seul balayage top-down capte toute la chaîne — pas de point
fixe nécessaire. Alternative plus lourde : itérer `pull_invariants`
jusqu'à stabilité.

**Gain attendu.** Modéré à élevé selon la profondeur de chaîne ; coût
d'implémentation faible et soundness **nulle** (chaque maillon reste
gardé par les mêmes tests). Bon rapport effort/gain.

**Ref.** mod.rs:100-116 ; invariance.rs:30-58, :112-127.

---

### [P2] — **invariance.rs:79 (`is_hoistable_init`) — rejet de Call** — appels purs invariants non hoistés

**Optimisation manquée.** Tout `Call` est rejeté (predicates.rs:223 →
`None`). Un appel **pur (readnone/readonly), non-throwing**, à arguments
invariants n'est pas sorti :

```axle
for (i of 0..n) { out[i] = sqrt(r) * data[i]; }   // sqrt(r) recalculé n fois
for (i of 0..n) { use(len) where let len = s.length(); } // length() pur recalculé
```

**Coût.** Élevé quand l'appel est cher (math transcendantale) ou en
chemin chaud serré.

**Où corriger.** Le fait est **déjà stampé** par sema (« sema decides ») :
`axle_hir::analysis` expose `PurityInfo` / `MemoryEffect`, `HirCallExpr`
porte `CallEffect` (expr re-exports `CallEffect`), et `HirFunction` porte
`may_throw` (program.rs, listé CONV-026). LICM doit **lire** ces champs :
candidat ssa `effect == ReadNone/ReadOnly && !may_throw && args externes`.
Aucune re-dérivation (respecte CONV-001). Combiner avec la garde
anti-aliasing du finding load (un readonly call reste sensible aux stores
de la boucle).

**Gain attendu.** Élevé ponctuellement (appels math en boucle), faible en
moyenne. Prioriser après subexpr/loads.

**Ref.** invariance.rs:79 ; predicates.rs:223 ; `axle_hir::analysis`
(`PurityInfo`, `MemoryEffect`), `CallEffect` ; **`## Soundness`** (throw).

---

### [P2] — **invariance.rs:85 (`contains_div_mod`)** — `Div`/`Mod` à diviseur constant non-nul rejetés en bloc

**Optimisation manquée.** `is_hoistable_init` exclut **toute** division /
modulo (invariance.rs:82 `!contains_div_mod`). Or `let q = total / 8` ou
`let r = x % 256`, diviseur **littéral non-nul**, est **non-trappant** et
parfaitement hoistable :

```axle
for (i of 0..n) { out[i] = total / k + i; }  // k littéral ≠ 0 → div invariante hoistable
```

La division entière est l'op scalaire la plus chère (~20-40 cycles).

**Coût.** Chaud quand présent ; moins fréquent que mul mais coût unitaire
très élevé.

**Où corriger.** Remplacer le rejet en bloc par une détection de
**div/mod trappante** : autoriser `Div`/`Mod` ssa le diviseur est un
`IntLiteral` v avec `v ∉ {0, -1}` (le seul diviseur non-nul pouvant
trapper en signé est `-1`, via `INT_MIN / -1`). Implémenter dans
`contains_div_mod` (invariance.rs:85) : ne retourner `true` que pour une
div/mod dont le `rhs` n'est pas un littéral sûr. La valeur du littéral est
accessible via `HirExpr::as_int_literal` (predicates.rs:16).

**Gain attendu.** Élevé sur boucles à `/`/`%` constant invariant ;
soundness **nulle** sous la garde littérale. Effort faible.

**Ref.** invariance.rs:82-95 ; predicates.rs:16 (`as_int_literal`) ;
licm.md:48-50 (rationale div/mod actuelle).

---

### [P3] — **mod.rs:79-95 (`hoist`) ; module doc mod.rs:36-41** — `do-while` et `for` C-style non couverts

**Optimisation manquée.** `hoist` ne matche que `While` et `ForOf` ;
`HirStmtKind::ForLoop` (C-style) et `HirDoWhileStmt` tombent dans
`other => out.push(...)` (mod.rs:93). Le `do-while` est un cas où le hoist
est **strictement plus sûr** : le corps s'exécute au moins une fois, donc
la crainte « boucle zéro-trip » disparaît entièrement.

**Coût.** Dépend de la fréquence de ces formes (Axle privilégie `for-of` ;
à confirmer leur usage réel). Faible globalement.

**Où corriger.** Ajouter un bras `HirStmtKind::DoWhile(_)` dans `hoist`
(mod.rs:81) — réutilise `pull_invariants` tel quel (pas de pattern
d'induction). Le `ForLoop` C-style exige d'abord de **replier `init` /
increment dans le dep-set** (mod.rs:36-39 explique l'exclusion) :
étendre `invariance::collect` pour visiter ces slots hors `body.stmts`.

**Gain attendu.** Faible–moyen ; do-while = quasi gratuit et sûr.

**Ref.** mod.rs:79-95, :36-41 ; `HirDoWhileStmt` / `HirForLoopStmt`
(axle_hir stmt re-exports).

---

### [P3] — **mod.rs:82 (`While` arm)** — condition de boucle non allégée

**Optimisation manquée.** Seuls les statements du *corps* sont examinés ;
une sous-expression invariante dans la **condition** (`while i < n*scale`)
est ré-évaluée à chaque test. Recouvre [P1 subexpr] mais sur le champ
`condition` plutôt que `body.stmts`.

**Coût.** Modéré : un calcul par itération + test.

**Où corriger.** Après le hoisting de sous-expressions (finding P1
subexpr), faire passer le même extracteur sur `w.condition`
(mod.rs:82-86) et `fo.iterable` (mod.rs:87-91) — extraire les
sous-arbres invariants vers le pré-header.

**Gain attendu.** Faible–moyen ; dépend du finding P1 subexpr d'abord.

**Ref.** mod.rs:82-91.

---

### [P3] — **predicates.rs:212 (whitelist) — `Cast` et bloc inconditionnel** — petites pertes résiduelles

**Optimisation manquée.** (a) `Cast` invariant (`let f = x as f64`,
`(a*b) as i64`) rejeté (predicates.rs:250 → `None`) — pur non-trappant
pour les casts numériques. (b) Un `let` invariant dans un **bloc imbriqué
inconditionnel** (`for i { { let x = a*b; } }`) n'est pas remonté (seul le
top-level du corps est balayé, mod.rs:107).

**Coût.** Faible (cast bon marché ; bloc nu rare).

**Où corriger.** (a) Ajouter `Cast` à la surface hoistable via
`is_read_only_expr` (déjà accepté, predicates.rs:129) plutôt que via
`trivial_leaf_children`. (b) Aplatir/descendre dans un `HirBlock`
inconditionnel au sein de `pull_invariants`.

**Gain attendu.** Faible ; à traiter en lot avec [P1 loads]
(`is_read_only_expr` couvre déjà `Cast`).

**Ref.** predicates.rs:129, :250 ; mod.rs:107.

---

## Soundness — hoists à NE PAS faire (gardes obligatoires)

Les motions suivantes sont **non sûres** sans la garde indiquée ; les
laisser interdites est correct, les autoriser sans garde casserait le
contrat de tests.

1. **Div/Mod à diviseur non-constant ou ∈ {0,-1}** — hoister une division
   potentiellement trappante avant une boucle zéro-trip ou un `break`
   initial **déplace le trap**. N'autoriser que diviseur littéral
   `∉ {0,-1}` (cf. [P2 div/mod]). Garder le rejet sinon.

2. **Loads (`Field`/`Index`/`Deref`) sans preuve anti-aliasing** —
   hoister `obj.f` quand la boucle écrit `obj.f` (ou via un pointeur
   aliasant) lirait une valeur **périmée**. `record_binding_write`
   (hir_passes/mod.rs:52-56) **ignore** les stores de place : ils ne sont
   PAS dans `mutated_locals`. Garde sûre : n'autoriser le hoist de load
   que si le corps ne contient **aucun** store `HirLValue::{Field,Index,
   Deref}` **ni aucun appel** (cf. [P1 loads]).

3. **Appels may-throw ou à effets** — hoister un appel qui peut throw ou
   muter déplace/duplique un effet observable et peut faire remonter un
   throw devant un guard. Gate `!may_throw && effect ∈ {ReadNone,
   ReadOnly}` (cf. [P2 calls]) + garde anti-aliasing du point 2.

4. **(à confirmer) Arithmétique à overflow trappant** — la passe actuelle
   hoiste `Add/Sub/Mul` purs en supposant qu'ils sont **non-trappants**
   (mod.rs:22-28). Si Axle émet un **trap d'overflow runtime** sur ces ops
   (le guide perf mentionne des `branch_weights` de garde overflow), alors
   hoister un `a*b` devant une boucle possiblement zéro-trip ou un `return`
   initial **déplace le trap** — soit une *unsoundness latente du code
   actuel*, pas seulement une opt manquée. À vérifier : si
   `ArithBinary` wrappe (sémantique LLVM `nsw` sans trap runtime), aucun
   problème ; sinon, la garde « non-trappant » devrait exclure les
   formes potentiellement débordantes au même titre que div/mod.
   **À confirmer** (lire `axle_codegen` émission arith + politique
   overflow).

---

## Synthèse priorisée

1. **[P1] Sous-expressions invariantes** (mod.rs:100, invariance.rs:79) —
   le vrai cœur LICM manquant ; réutiliser la machinerie `cse.rs`
   (fresh_local/make_decl/replace) pilotée par `operands_all_external`.
   Gain le plus large ; effort élevé.

2. **[P1] Loads invariants** (predicates.rs:106 `is_read_only_expr` déjà
   prêt + garde « aucun store de place / appel dans le corps ») — gain
   élevé, fréquent ; **strictement gardé** (Soundness §2).

3. **[P1] Chaînes d'invariants** (mod.rs:100 — retirer un local hoisté de
   `body_decls` avant les statements suivants) — effort faible, soundness
   nulle, gain réel. **Quick win prioritaire.**

4. **[P2] `Div`/`Mod` diviseur littéral non-nul** (invariance.rs:85) —
   quick win sûr, fort coût unitaire évité.

5. **[P2] Appels purs non-throwing** (lire `CallEffect`/`may_throw`,
   CONV-001) — gardé Soundness §3.

6. **[P3]** do-while (hoist plus sûr), condition de boucle, `Cast`,
   bloc imbriqué inconditionnel, `for` C-style.

7. **Vérifier en priorité** la nature trappante de l'arithmétique
   (Soundness §4) : conditionne la légalité des hoists *existants*, pas
   seulement des extensions.
