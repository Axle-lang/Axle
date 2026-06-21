# Audit — `axle_sema::hir_passes::array_idioms`

**Thématique** : reconnaissance d'idiomes tableau (`for i { dst[i] = lit }` → `ArrayFill`/memset ;
`for i { dst[i] = src[i] }` → `ArrayCopy`/memcpy), stampe pour codegen. Recherche prioritaire :
reconnaissance trop agressive (faux positif memset/memcpy), trou d'aliasing (UB `@llvm.memcpy`),
mauvaise interaction avec les passes voisines (`uninit_alloc`, `auto_vectorize`).

**Périmètre** :
`crates/axle_sema/src/hir_passes/array_idioms/mod.rs` (365 l.) +
`crates/axle_sema/src/hir_passes/array_idioms/alias.rs` (253 l.).
Lecture croisée : `axle_hir::array_fill` (prédicat byte-replicable), `axle_codegen::hir_codegen::loops::idiom`
(émission memset/memcpy), `aggregates::array::repeat` (routage `HirAllocStrategy` + `uninit_ok`),
`hir_passes::uninit_alloc` (flip `uninit_ok`), `hir_passes::pipeline` (ordre des passes),
`hir_builder::ctx::snapshot` (allocation des `LocalId`).

**Sévérité dominante** : S2 (une interaction de passes qui annule une optimisation et un trou de
robustesse latent ; aucune corruption mémoire confirmée). La sûreté mémoire du cœur memset/memcpy
est solide.

---

## Verdict de sûreté mémoire (l'axe n°1)

J'ai cherché agressivement un faux positif memset/memcpy et un trou d'aliasing. **Le cœur est sain** ;
je le documente explicitement pour éviter une « correction » destructrice :

- **Fill (memset)** : la RHS doit passer `array_fill::extract_fill_byte`, qui n'accepte QUE des
  littéraux purs (`Int/Bool/Char/Null/Float`). Aucune expression à effet de bord ne peut donc être
  « repliée » en un memset qui perdrait N évaluations. Le calcul du byte (tuilage + masque sur la
  taille de stockage) est exact et identique côté codegen (SSOT dans `axle_hir::array_fill`).
  `arr[i] = 256` sur `i8`, `arr[i] = -1` sur `i32`, `arr[i] = 0.0` sur `f32` : tous iso-sémantiques.
- **Copy (memcpy)** : la preuve de non-recouvrement (`AliasMap`) est **conservatrice par
  construction**. Toute origine non prouvée fraîche-et-distincte (`Unknown`, paramètre, champ,
  réassignée) renvoie `false` → la boucle élément-par-élément est conservée. Le `LocalId` étant
  alloué de façon monotone par fonction (`alloc_local_id`, jamais réutilisé même en cas de
  shadowing — vérifié dans `ctx/snapshot.rs`), la clé `u32` de la map est sans collision de portée.
- **Garde-fou en profondeur** : codegen re-vérifie le même-buffer-SSA (`is_same_buffer`) et clampe un
  range inversé (`clamp_count_nonneg`) que sema ne garde pas — défense en profondeur correcte.

Les findings ci-dessous portent donc sur les **interactions de passes**, la **robustesse latente**,
la **dette de tests** et la **clarté**, pas sur une corruption avérée.

---

## Finding 1 — `array_idioms` (pré-check) ré-écrit la boucle de remplissage AVANT `uninit_alloc` (post-check), qui ne la reconnaît plus → calloc redondant non éliminé

### Le fait

`pipeline.rs` ordonne les passes ainsi :

```
run_pre_check  : const_fold, peephole, abs_idiom, array_idioms,  escape_promote
run_post_check : inline_trivial, …, dce, uninit_alloc, monotonic_break, auto_vectorize, slot_class
```
(`crates/axle_sema/src/hir_passes/pipeline.rs:215` puis `:281`)

`uninit_alloc` cherche le couple `decl(ArrayRepeat{value:0}) ; ForOf(...)` et exige littéralement un
`HirStmtKind::ForOf` au rang `i+1` :

```rust
// uninit_alloc/detect.rs:52
pub(super) fn for_loop_writes_all(stmt: &HirStmt, local: LocalId, count: i64) -> bool {
    let HirStmtKind::ForOf(for_of) = &stmt.kind else {
        return false;   // ← un ArrayFill/ArrayCopy n'est PAS un ForOf
    };
```

Or, pour un remplissage **non-nul** :

```axle
let arr : i32[N] = i32[N];          // ArrayRepeat{value:0}  (uninit_ok=false)
for (i of 0..N) { arr[i] = 1; }     // remplissage exhaustif
```

`array_idioms` (pré-check) convertit la boucle en `ArrayFill{value:1, fill_byte:1}`
(`mod.rs:200-211`). Le peephole `is_dead_zero_fill_after_calloc` ne la supprime PAS (valeur ≠ 0).
Quand `uninit_alloc` s'exécute ensuite, le statement au rang `i+1` est désormais un `ArrayFill`, plus
un `ForOf` → `for_loop_writes_all` renvoie `false` → `uninit_ok` reste `false`.

Conséquence : codegen `array_repeat` voit `uninit_ok=false` et **calloc-zéro-remplit tout le buffer**
(`aggregates/array/repeat.rs:52-58`), PUIS l'`ArrayFill` émet un `memset(1)` sur le même buffer
(`loops/idiom.rs:73`). Le buffer est traversé deux fois : un `memset(0)` complet inutile suivi d'un
`memset(1)`.

### Pourquoi c'est un risque / bug

Régression de performance silencieuse exactement sur le motif que `uninit_alloc` existe pour
optimiser (« 40 Mo de bande passante » selon son propre `//!`). Avant l'introduction d'`array_idioms`,
ce motif aurait flippé `uninit_ok` (skip du calloc). L'ordre actuel fait que la canonicalisation
amont (`array_idioms`) **mange** la fenêtre d'optimisation aval (`uninit_alloc`). Ce n'est pas une
faute de correction (le résultat est juste, le buffer finit rempli de 1), mais c'est un pessimum
mesurable sur les noyaux numériques (alloue + double traversée).

### Correction / durcissement proposé (iso-sémantique)

Faire reconnaître par `array_idioms` que le buffer fraîchement zéro-alloué (`ArrayRepeat{value:0}`)
immédiatement suivi d'un `ArrayFill` **exhaustif** (range couvrant `0..count`) n'a pas besoin du
calloc : flipper `uninit_ok=true` sur le decl quand on émet l'`ArrayFill` qui suit. Concrètement,
étendre la passe post-`for-of` de `mod.rs` d'un troisième peephole `flip_uninit_before_full_fill`
qui, pour un couple `decl(ArrayRepeat{0, uninit_ok:false}) ; ArrayFill{dst=local}` adjacent dont le
range de l'`ArrayFill` égale littéralement le `count` du `ArrayRepeat`, met `uninit_ok=true`. Cela
reproduit exactement la décision qu'`uninit_alloc` aurait prise sur la boucle d'origine et reste
iso-sémantique (le memset du fill réécrit l'intégralité du buffer). À défaut, documenter le pessimum
dans `remaining.md` et le `//!` d'`uninit_alloc`. **Sévérité : S2.**

---

## Finding 2 — `is_zero_initialised_alloc` couplé implicitement à l'invariant codegen « `uninit_ok=false` ⇒ buffer zéroté » ; le couplage n'est ni vérifié ni documenté au point de suppression

### Le fait

Le peephole supprime un `ArrayFill{value:0}` quand le decl précédent est un `ArrayRepeat{value:0}` :

```rust
// array_idioms/mod.rs:129
fn is_zero_initialised_alloc(init: &HirExpr) -> bool {
    match &init.kind {
        HirExprKind::ArrayRepeat { value, .. } => is_zero_byte_literal_any(value),
        _ => false,
    }
}
```

La suppression est correcte **uniquement parce que** codegen garantit qu'un `ArrayRepeat` avec
`uninit_ok=false` zérote toujours le buffer — quel que soit le `HirAllocStrategy` :
`StackAlloca`/`LibcCalloc`/`HugeCalloc`/`LibcMalloc`/`HugeAlloc` remplissent tous à zéro
(`aggregates/array/repeat.rs:40-67`). Le SEUL chemin codegen qui laisse le buffer non initialisé est
`if uninit_ok { malloc sans fill }` (`repeat.rs:35-38`).

Au moment où `array_idioms` (pré-check) inspecte le decl, `uninit_ok` vaut encore `false`
(`uninit_alloc` tourne en post-check), donc la suppression est sûre **aujourd'hui**. Mais
`is_zero_initialised_alloc` ne lit jamais le champ `uninit_ok` qu'elle déstructure pourtant via
`{ value, .. }`. La sûreté repose entièrement sur l'ordre des passes — un invariant non local, non
exprimé dans le code.

### Pourquoi c'est un risque / bug

Bug **latent** : si un jour `uninit_alloc` (ou tout autre passe flippant `uninit_ok`) est déplacé
avant `array_idioms`, ou si `array_idioms` est ré-exécuté après lui, ce peephole supprimera un
`ArrayFill{0}` devant un `ArrayRepeat{value:0, uninit_ok:true}` → buffer **non initialisé** exposé à
l'utilisateur (lecture de mémoire heap brute, fuite d'information / non-déterminisme). C'est
exactement le scénario « single false positive exposes uninitialised memory » que le `//!`
d'`uninit_alloc` redoute, ici déplacé d'un cran. La protection actuelle est purement ordinale.

### Correction / durcissement proposé (iso-sémantique)

Rendre l'invariant explicite et auto-protecteur : faire lire `uninit_ok` par
`is_zero_initialised_alloc` et ne reconnaître l'alloc zéro-initialisée que lorsque `!uninit_ok` :

```rust
HirExprKind::ArrayRepeat { value, uninit_ok, .. } =>
    !*uninit_ok && is_zero_byte_literal_any(value),
```

Aujourd'hui `uninit_ok` est toujours `false` à ce point, donc le comportement est **strictement
identique** (iso-sémantique), mais le peephole devient correct indépendamment de l'ordre des passes.
Ajouter une phrase au `//!` du module liant explicitement la suppression à la garantie
codegen « `uninit_ok=false` ⇒ buffer zéroté ». **Sévérité : S2.**

---

## Finding 3 — Absence totale de tests unitaires sur le ré-écriveur (`mod.rs`) ; seul `alias.rs` est couvert

### Le fait

`alias.rs` possède un module `#[cfg(test)]` solide (fresh/rebind/réassignée). En revanche `mod.rs` —
qui porte la décision de ré-écriture la plus sensible (faux positif memset/memcpy) — **n'a aucun
test**. Aucune couverture unitaire pour :

- `try_rewrite_for_of` : forme fill acceptée / rejetée (RHS non-littérale, RHS `arr[i]=i`, body
  multi-statements, body avec tail-expr, range destructuré, receveur non pointer-like).
- `is_dead_zero_fill_after_calloc` : suppression du double zéro-remplissage, et non-suppression
  quand l'init est un `MallocArray` (non zéroté), quand la valeur du fill ≠ 0, quand le local diffère.
- `pick_bulk_mode` : Inline vs RuntimeIntrinsic aux bornes (`total==0`, `total>MEMCPY_INLINE_MAX_BYTES`,
  range inversé `hi<lo`, range inclusif, élément composite à `storage_byte_size==None`).
- `receivers_provably_distinct` : intégration fill/copy de bout en bout.

Aucun sample dédié non plus (`grep ArrayFill/ArrayCopy/memset` dans `tests/samples` et
`crates/axle_sema/tests` : néant ; seul `tests/bench` les exerce indirectement).

### Pourquoi c'est un risque / bug

CONV-033 (happy path + au moins un cas d'erreur par unité). La logique de ré-écriture est précisément
celle où un faux positif est catastrophique (memcpy UB / memset trop large). Sans test, une
régression de gate (p.ex. quelqu'un assouplit `is_pointer_like` ou `single_index_assign`) passe
inaperçue. Les findings 1 et 2 ci-dessus n'auraient pas non plus de filet.

### Correction / durcissement proposé (iso-sémantique)

Ajouter un `#[cfg(test)] mod tests` à `mod.rs` couvrant les cas listés, en suivant le style de
`alias.rs` (constructeurs `HirExpr`/`HirStmt` locaux, `Span::new`). Au minimum : (a) fill nominal
flippe en `ArrayFill` ; (b) RHS non-littérale ne flippe pas ; (c) copy entre deux allocs fraîches
flippe en `ArrayCopy`, copy entre `let b=a` ne flippe pas ; (d) `pick_bulk_mode` aux quatre bornes.
Pas de changement de comportement, pur ajout de filet. **Sévérité : S3.**

---

## Finding 4 — `pick_bulk_mode` retourne `RuntimeIntrinsic` pour `total == 0`, masquant un range vide derrière le chemin runtime alors qu'il est statiquement connu

### Le fait

```rust
// array_idioms/mod.rs:351
if total == 0 || total > MEMCPY_INLINE_MAX_BYTES {
    return ArrayBulkMode::RuntimeIntrinsic;
}
```

Un range littéral `0..0` (count statique 0, donc `total==0`) est routé vers `RuntimeIntrinsic`. Côté
codegen, `compute_byte_extent` n'a pas de const-fold pour `count_const > 0` faux et retombe sur le
chemin dynamique + `clamp_count_nonneg` (`loops/idiom.rs:225`), émettant un `build_memcpy` de longueur
0 calculée à l'exécution (avec un `select` de clamp inutile).

### Pourquoi c'est un risque / bug

Pas de faute de correction (memcpy de 0 octet est un no-op), mais du code IR mort généré pour un fait
que sema connaît statiquement (la copie est vide). C'est précisément le genre de fait que le contrat
« sema décide » voudrait stamper proprement plutôt que laisser codegen produire un clamp dynamique sur
une constante. Mineur, mais c'est une micro-incohérence dans une passe dont le rôle est justement de
pré-mâcher la décision.

### Correction / durcissement proposé (iso-sémantique)

Soit ajouter un variant `ArrayBulkMode::Empty` (no-op, codegen n'émet rien — équivalent observable à
un memcpy 0 octet), soit, plus simple et iso-sémantique : laisser `RuntimeIntrinsic` mais documenter
dans le `///` de `pick_bulk_mode` que le cas `total==0` est délibérément délégué au no-op runtime. La
première option supprime de l'IR mort ; la seconde ne fait que clarifier. Vu la contrainte « aucun
changement de comportement observable », privilégier la **documentation** (option 2). **Sévérité : S4.**

---

## Finding 5 — Le champ `HirArrayFillStmt.value` duplique l'information de `fill_byte` ; codegen ne lit jamais `value`

### Le fait

`array_idioms` stampe `ArrayFill { …, value: (*assign.value).clone(), fill_byte }` (`mod.rs:206-207`).
Côté émission, `loops/idiom.rs` ne lit QUE `af.fill_byte` (`grep af.value` dans `idiom.rs` : aucun
match). Le champ `value` n'est consommé que par (a) le peephole `is_dead_zero_fill_after_calloc`
(`mod.rs:122`, via `is_zero_byte_literal`) et (b) le dump HIR `--emit=hir` (`pretty/hir_dump/stmt.rs:173`).

### Pourquoi c'est un risque / bug

Deux représentations de la même décision (le byte de remplissage) coexistent : le champ scalaire
`fill_byte: u8` (la vérité émise) et l'expression `value: HirExpr` (clone, source du byte). Un état
partiellement redondant est un canal de dérive potentiel — si un jour quelqu'un mute `value` sans
recalculer `fill_byte` (ou l'inverse), les deux divergent et le dump ment / le peephole se trompe.
C'est de la dette de modèle de données, pas un bug actif (le peephole n'a besoin que de « est-ce
zéro ? », ce qu'il pourrait dériver de `fill_byte == 0` + zéro-replicabilité).

### Correction / durcissement proposé (iso-sémantique)

Évaluer si `value` peut être retiré au profit de `fill_byte` seul :
le peephole `is_dead_zero_fill_after_calloc` peut tester `fill.fill_byte == 0` (un fill zéro a
nécessairement `fill_byte==0`) au lieu de re-décoder `value` ; le dump HIR peut afficher `fill_byte`.
Si le retrait casse l'affichage source-fidèle du dump (un `0xFF` lisible plutôt qu'un byte brut), le
garder mais ajouter au `//!` que `value` est la forme d'affichage et `fill_byte` la vérité émise, pour
documenter que `fill_byte` prime. Pur nettoyage de modèle, à faire avec prudence (le dump est testé
indirectement). **Sévérité : S4.**

---

## Points sains vérifiés (à NE PAS « corriger »)

- **Récursion bottom-up correcte** : `visit_block` appelle `walk_hir_block_mut` (descente) puis
  ré-écrit le niveau courant ; un idiome imbriqué se collapse avant que le parent ne l'examine.
  Aucune double-visite, aucun statement sauté.
- **`AliasMap` construite une fois par corps, jamais rebâtie** : valide car les ré-écritures ne créent
  ni ne suppriment de `let` à alloc fraîche, donc les relations d'aliasing restent vraies.
- **`checked_sub`/`checked_mul`/`saturating_add` dans `pick_bulk_mode`** : tous les débordements i64/u64
  sont gardés ; un range pathologique retombe proprement sur `RuntimeIntrinsic`.
- **Statique `T[N]` (Array) et `ptr` brut rejetés** : `is_pointer_like()` renvoie `false` pour
  `Array`/`Ptr`, donc le receveur statique ne passe jamais le gate fill/copy — choix conservateur
  cohérent.
- **Aucun `unwrap`/`expect`/`panic`/`unsafe` dans le périmètre** (CONV-021/023/030 respectés) ; style
  `let-else`/`Option` propre.
- **SSOT respecté** : seuil via `axle_common::limits::MEMCPY_INLINE_MAX_BYTES` (CONV-007) ; prédicat
  byte partagé via `axle_hir::array_fill` (CONV-001, anti-dérive sema↔codegen) ; aucun message inline.
- **`//!` de module présents et exacts** sur `mod.rs` et `alias.rs` (CONV-030) ; aucun marqueur
  temporel/process (CONV-031).
- **Tailles de fichiers** : `mod.rs` 365 l., `alias.rs` 253 l. — sous le plafond de 450 (CONV-017).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité |
|---|---------|---------------|-----|----------|
| 1 | `array_idioms` (pré-check) avale la fenêtre d'`uninit_alloc` (post-check) → calloc + double traversée sur un fill exhaustif | `array_idioms/mod.rs:200` × `pipeline.rs:215`/`:281` × `uninit_alloc/detect.rs:52` | interaction de passes / perf | S2 |
| 2 | `is_zero_initialised_alloc` ne lit pas `uninit_ok` ; sûreté du peephole repose uniquement sur l'ordre des passes (bug latent : mémoire non-init exposée si l'ordre change) | `array_idioms/mod.rs:129` × `repeat.rs:35` | robustesse latente / sûreté mémoire conditionnelle | S2 |
| 3 | Zéro test unitaire sur le ré-écriveur `mod.rs` (la décision la plus sensible) | `array_idioms/mod.rs` (tout) | dette de tests (CONV-033) | S3 |
| 4 | `pick_bulk_mode` route `total==0` vers le runtime → clamp dynamique + IR mort sur une copie statiquement vide | `array_idioms/mod.rs:351` | sema-décide / micro-opti | S4 |
| 5 | `HirArrayFillStmt.value` duplique `fill_byte` (codegen ne lit jamais `value`) | `array_idioms/mod.rs:206` × `loops/idiom.rs` | modèle de données / dette | S4 |

**Sévérité dominante : S2.** Aucun S1 : le cœur memset/memcpy et la preuve d'aliasing sont sûrs et
conservateurs. Les deux S2 sont une optimisation annulée (Finding 1) et un couplage de sûreté non
explicité (Finding 2) — tous deux corrigeables de façon strictement iso-sémantique.
