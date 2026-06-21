# Audit sprint-08 — `axle_sema::hir_analyses::loop_unroll`

**Thématique** : décision de déroulage/vectorisation stampée sur chaque
boucle HIR (`unroll_directive: LoopUnrollDirective`) — combinaison du
hint source `@vectorize` et des détecteurs heuristiques (petit-trip +
boucle interne, lecture indexée non-affine, scatter à stride non
constant).

**Sévérité dominante** : S3 (convention / dette). Aucun S1/S2.

**Risque de régression d'une correction** : FAIBLE. Tout le périmètre
produit un *hint* perfo (`!llvm.loop` metadata) ; la directive est
sémantiquement neutre — quelle qu'elle soit, le binaire calcule la même
chose. Les corrections proposées sont iso-sémantiques par construction.

---

## Calibration préalable — ce qui est SAIN (à ne pas « corriger »)

Cet axe est globalement propre. Pour éviter une refonte destructrice, on
fixe les points solides :

- **Sûreté mémoire** : RAS. Aucun `unsafe`, aucun deref/cast pointeur,
  aucun GEP, aucune alloc/free, aucun refcount dans le périmètre. Les
  détecteurs sont purement lecture-seule sur l'arbre HIR.
- **Pas de déroulage non borné**. `Boost(NonZeroU32::new(8))` mappe vers
  `VectorizeHint::Unroll(8)` → `llvm.loop.unroll.count = 8` (facteur
  fini). Aucun chemin n'émet « full unroll » (`count = 0`). La crainte
  d'un unroll non borné est écartée.
- **Le contrat « sema décide, codegen lit » est respecté**. La directive
  est stampée ici et lue telle quelle par
  `hir_codegen/stmt/dispatcher.rs:93` (ForOf) et
  `hir_codegen/loops/mod.rs:244/256/285` (while/do-while/for) via
  `vectorize_hint_from_directive`. Codegen ne re-dérive rien
  (CONV-001/002 OK).
- **Le seul `.expect("8 is non-zero")` (mod.rs:107) est légitime**
  (CONV-022) : le message *est* l'invariant et le littéral `8` rend le
  panic inatteignable.
- **Exhaustivité des walks manuels** : `nested.rs` et `random_access.rs`
  énumèrent tous les `HirStmtKind` sans bras `_` (un nouveau variant
  casse la compilation — esprit CONV-003/028 respecté côté
  *statements*). Bien joué.
- **La priorité de décision** (source > disable petit-trip > boost
  non-affine > inherit) est cohérente entre le `//!` et le code.

---

## Findings

### 1. Magies `8` (facteur de boost) et `1..=8` (fenêtre petit-trip) hors `axle_common::limits` — S3

**Le fait.**
`small_unroll.rs:23`
```rust
if (1..=8).contains(&n) {
    Some(n as u32)
```
`mod.rs:106-107`
```rust
// 8 is a non-zero literal, so the NonZeroU32 build is infallible.
return LoopUnrollDirective::Boost(NonZeroU32::new(8).expect("8 is non-zero"));
```
Deux seuils numériques de routage perfo sont écrits en dur dans le
détecteur, alors que `axle_common::limits` existe déjà et héberge ses
voisins directs : `INLINE_HINT_STMT_THRESHOLD`, `STACK_ARRAY_MAX_COUNT`,
`AUTOVEC_MIN_TRIP_COUNT = 8`, `MEMCPY_INLINE_MAX_BYTES`…

**Pourquoi c'est un risque.** CONV-007 : « tout seuil de routage que sema
et codegen partagent vit dans `axle_common::limits` ; aucune copie
locale ». Ici le `8` du boost et la borne `8` de la fenêtre petit-trip
sont des paramètres de tuning de la passe ; les laisser en littéraux
crée un canal de dérive (qui ajuste le facteur de déroulage doit le
trouver à un seul endroit). Le `8` du boost est par ailleurs distinct
sémantiquement de `AUTOVEC_MIN_TRIP_COUNT = 8` : la collision de valeur
est fortuite et pourrait faire croire à un lien.

**Correction / durcissement (iso-sémantique).** Ajouter dans
`axle_common/src/limits.rs` :
```rust
/// Facteur de déroulage stampé sur une boucle for-of dont le corps
/// contient une lecture indexée non-affine (l'index n'est pas la
/// variable d'induction) : plusieurs charges en vol masquent la
/// latence DRAM. Lu par `hir_analyses::loop_unroll`.
pub const RANDOM_ACCESS_UNROLL_FACTOR: u32 = 8;

/// Borne haute (incluse) de la fenêtre `0..K` considérée « petit-trip »
/// par le détecteur de suppression de déroulage.
pub const SMALL_TRIP_MAX: i64 = 8;
```
puis `(1..=axle_common::limits::SMALL_TRIP_MAX).contains(&n)` et
`NonZeroU32::new(axle_common::limits::RANDOM_ACCESS_UNROLL_FACTOR)`. La
construction `NonZeroU32` redevient faillible en théorie ; conserver
l'`.expect("RANDOM_ACCESS_UNROLL_FACTOR is non-zero")` (toujours
CONV-022-conforme), ou ajouter un `const _: () = assert!(FACTOR > 0);`
de garde dans `limits.rs` à côté des autres assertions de cohérence
(lignes 166-168) pour figer l'invariant à la compilation.

**Sévérité.** S3.

---

### 2. `small_const_zero_to_n` retourne une valeur jamais utilisée — S3

**Le fait.**
`small_unroll.rs:7` la signature est `-> Option<u32>` et calcule
`Some(n as u32)`, mais l'unique appelant `mod.rs:99` ne consomme que la
présence :
```rust
if small_unroll::small_const_zero_to_n(iterable).is_some()
    && nested::contains_heavy_inner_loop(body)
```
La valeur `K` extraite est intégralement jetée.

**Pourquoi c'est un risque.** Dette structurelle : la signature ment sur
l'intention (elle suggère que `K` sert au calibrage du déroulage, ce qui
n'est pas le cas). Un futur lecteur peut croire que le facteur de
déroulage dépend de `K` et bâtir dessus. Le `n as u32` est aussi un
calcul mort.

**Correction (iso-sémantique).** Réduire à un prédicat :
```rust
/// `true` quand `iter` est `0..K` pour un petit littéral `K` (1..=SMALL_TRIP_MAX).
pub(super) fn is_small_const_zero_to_n(iter: &HirExpr) -> bool {
    let HirExprKind::RangeBinary(HirRangeBinary { inclusive: false, lo, hi, .. }) = &iter.kind
    else { return false; };
    matches!(lo.kind, HirExprKind::IntLiteral(0))
        && matches!(hi.kind, HirExprKind::IntLiteral(n) if (1..=SMALL_TRIP_MAX).contains(&n))
}
```
et l'appel devient `small_unroll::is_small_const_zero_to_n(iterable)`.
Comportement identique (le set de boucles classées « disable » est
inchangé). Renommage du fichier/fn cohérent avec son rôle réel
(prédicat, pas extracteur).

**Sévérité.** S3.

---

### 3. Aucun test unitaire sur tout le module `loop_unroll` — S3

**Le fait.** Recherche `loop_unroll` / `small_const_zero_to_n` /
`is_strided_scatter` dans `crates/axle_sema` : aucun `#[cfg(test)] mod`
dans `mod.rs`, `nested.rs`, `random_access.rs`, `small_unroll.rs`,
`strided.rs`. Le seul autre site est l'enregistrement de la passe dans
`hir_analyses/mod.rs`.

**Pourquoi c'est un risque.** CONV-032/033 : chaque unité couvre le
chemin nominal **et** au moins un cas négatif. Cette passe encode une
logique de classification non triviale (priorité source > disable >
boost, distinction induction/non-induction, stride const vs non-const,
fenêtre `1..=8`) entièrement non testée. Une régression silencieuse
(p.ex. inversion de la garde `!stride_is_const` en `strided.rs:57`)
n'émettrait aucune erreur de compilation et ne casserait aucun sample
(les samples ne vérifient pas la metadata `!llvm.loop`), donc passerait
inaperçue.

**Correction (ajout de tests, aucun changement de comportement).**
Ajouter un `#[cfg(test)] mod tests` par fichier détecteur, en
construisant des `HirBlock`/`HirExpr` minimaux :

- `small_unroll` : `0..4` → `Some/true` ; `0..9` → `None/false` ;
  `1..4` (lo≠0) → `None` ; `0..=4` (inclusive) → `None` ; borne
  `0..8` (limite haute incluse) → `true`, `0..0`/`0..1` aux bords.
- `nested` : corps avec `ForLoop`/`While`/`ForOf`/`DoWhile` imbriqué
  → `true` ; boucle imbriquée seulement dans un `TryCatch`/`Defer`
  → `false` (verrouille la non-descente documentée) ; boucle dans un
  bras `else_if` d'un `If` → `true`.
- `random_access` : `arr[v]` avec `v ≠ induction` → `true` ;
  `arr[induction]` seul → `false` ; lecture indexée via un littéral
  (`arr[3]`) → `false`.
- `strided` : `arr[i]=c; i=i+s;` (s local) → `true` ;
  `i=i+1` (const) → `false` ; un seul statement → `false` ; trois
  statements dont un `Other` → `false`.
- `decide_*` (mod.rs) : présence d'un `vectorize_hint` source l'emporte
  sur toute heuristique (cas négatif des détecteurs).

**Sévérité.** S3.

---

### 4. `random_access::walk_expr_children` sous-détecte les lectures indexées via un bras `_ => {}` — S4

**Le fait.**
`random_access.rs:141-212`, le descenteur d'expressions se termine sur
`_ => {}` (ligne 210), et `collect_expr` retombe dessus via
`_ => walk_expr_children(...)` (ligne 137). Plusieurs variantes de
`HirExprKind` susceptibles de contenir un `Index` ne sont jamais
descendues :
`StructInit` (champs), `MallocArray` / `ArenaAlloc` / `HeapAlloc` /
`SharedAlloc` / `StackAlloc` (expressions de count/init),
`EnumCtor { payload }`, `TupleAccess { base }`, `TupleInit` (couvert),
appels de méthode imbriqués hors `Call`.

**Pourquoi c'est un risque.** À la différence des walks de *statements*
(findings positifs en calibration), ce walk d'*expressions* est ouvert :
un nouveau `HirExprKind` portant un `Index` est silencieusement ignoré
(esprit CONV-003 non tenu côté expr). Conséquence strictement perfo : le
détecteur *rate* des accès aléatoires et n'émet pas le boost — jamais de
boost erroné, donc pas de bug de correction. C'est une lacune
d'heuristique, pas un bug sémantique, d'où S4.

**Correction (iso-sémantique, optionnelle).** Deux options :
1. Compléter `walk_expr_children` avec les variantes porteuses
   (`StructInit.fields`, `EnumCtor.payload`, `TupleAccess.base`,
   `*Alloc`/`MallocArray` count/value) — augmente la couverture du
   détecteur sans changer la sémantique du binaire.
2. À défaut, documenter explicitement dans le `//!` du fichier que le
   détecteur est volontairement conservateur (sous-détection acceptée),
   pour que le `_ => {}` soit un choix assumé et non un oubli.

Préférer (1) si l'on veut que le hint perfo couvre les accès indexés
nichés dans une init de struct/alloc ; sinon (2) suffit à lever
l'ambiguïté.

**Sévérité.** S4.

---

### 5. Doc module et commentaires mentionnent un « for-in » inexistant — S4

**Le fait.** `mod.rs` parle de « for-in » au `//!` (lignes 1, 9, 11) et
au doc de `decide_for_with_induction` (ligne 86 : « Decision for
`for-of` / `for-in` »). Or il n'existe aucun `HirStmtKind::ForIn` ni
`HirForInStmt` dans `axle_hir` (grep `ForIn` dans
`axle_hir/src/stmt` : zéro). Le `match` de `visit_stmt` ne traite que
`ForOf`. (Note : `range.rs:281` côté codegen mentionne aussi
`HirForInStmt`, même inexactitude, hors périmètre.)

**Pourquoi c'est un risque.** CONV-036 : « la recherche par aire doit
renvoyer la vérité ; les références pointent vers des cibles
existantes ». Un agent lisant ce module croira à une construction `for-in`
distincte à stamper, qui n'existe pas. Doc qui ment > doc absente
(CONV-035).

**Correction (iso-sémantique, doc seule).** Remplacer toutes les
occurrences « for-of/for-in » par « for-of » dans le `//!` et le doc de
`decide_for_with_induction`. Aucun code touché.

**Sévérité.** S4.

---

### 6. Borne haute `(2..=3)` du détecteur de scatter effectivement morte — S4

**Le fait.**
`strided.rs:19-21`
```rust
let total = body.stmts.len() + body.result.is_some() as usize;
if !(2..=3).contains(&total) {
    return false;
}
```
Une correspondance valide exige exactement un `IndexedStoreOfConst` et
un `IndexBumpByLocal` (deux statements ; tout doublon ou tout `Other`
fait échouer `absorb`). Avec `total == 3`, le troisième statement ne peut
être qu'un `Other` (puisque store et bump sont déjà consommés et
re-déclenchent `return false`), donc `is_strided_scatter` renvoie
toujours `false`. La branche `total == 3` ne peut jamais réussir : la
borne haute est inerte.

**Pourquoi c'est un risque.** Pas de bug, mais code trompeur : la borne
`..=3` suggère qu'un corps à 3 statements peut matcher, ce qui est faux.
Un futur contributeur pourrait ajouter une 3ᵉ forme de statement
« tolérée » en croyant la fenêtre déjà prévue pour ça.

**Correction (iso-sémantique).** Resserrer à `total == 2`, ou — si
l'intention est de tolérer un statement neutre supplémentaire (ex. une
`VariableDecl` sans effet) — l'implémenter explicitement dans `absorb`
(accepter un unique `StmtClass::Neutral`). Sans cette intention, écrire
`if total != 2 { return false; }` documente la vérité et supprime la
borne morte. Comportement de matching strictement identique.

**Sévérité.** S4.

---

### 7. Asymétrie de traitement des `ForLoop` (détecteurs non exécutés) — S4 (info)

**Le fait.** `mod.rs:46-53` : pour un `for` C-style, seul
`fl.vectorize_hint` est propagé ; ni le scatter ni le random-access ne
tournent (commentaire ligne 47-48). `decide_no_induction` (while/do-while)
lance le scatter ; `decide_for_with_induction` (for-of) lance
petit-trip + random-access. Le `for` C-style est le seul à n'avoir aucun
détecteur.

**Pourquoi c'est noté.** Ce n'est pas un bug (le `for` C-style porte
souvent un index explicite ; le random-access y serait bruité, et le
scatter cible plutôt while/for-of). Mais l'asymétrie est implicite : le
scatter pourrait s'appliquer à un `for` C-style à corps
`arr[i]=c; i=i+s;` exactement comme à un `while`. Si un gain perfo est
constaté, brancher `decide_no_induction` (ou au moins le scatter) sur le
chemin `ForLoop` serait cohérent. À considérer comme amélioration perfo
future, pas comme correction.

**Sévérité.** S4 (info).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Type | Risque régression |
|---|---|---|---|---|---|
| 1 | Magies `8` / `1..=8` hors `axle_common::limits` (CONV-007) | `small_unroll.rs:23`, `mod.rs:106` | S3 | Convention / dette | Faible |
| 2 | `small_const_zero_to_n` : valeur de retour jamais utilisée | `small_unroll.rs:7`, `mod.rs:99` | S3 | Dette structurelle | Faible |
| 3 | Zéro test unitaire sur tout le module (CONV-032/033) | tout `loop_unroll/` | S3 | Lacune de test | Nulle (ajout) |
| 4 | `walk_expr_children` `_ => {}` sous-détecte les `Index` nichés | `random_access.rs:137,210` | S4 | Heuristique incomplète | Faible |
| 5 | Doc « for-in » inexistant (CONV-035/036) | `mod.rs:1,9,11,86` | S4 | Doc trompeuse | Nulle (doc) |
| 6 | Borne `(2..=3)` du scatter effectivement morte | `strided.rs:20` | S4 | Code trompeur | Faible |
| 7 | `ForLoop` : aucun détecteur (asymétrie) | `mod.rs:46-53` | S4 | Info / perfo | n/a |

**Aucun S1 / S2.** Sûreté mémoire et contrat sema/codegen : conformes.
Le facteur de déroulage est borné. Les corrections prioritaires (1, 2, 3)
sont des consolidations pures sans impact observable.
