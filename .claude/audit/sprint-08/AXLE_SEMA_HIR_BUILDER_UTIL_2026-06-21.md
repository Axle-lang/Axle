# Audit — `axle_sema::hir_builder::util` (utilitaires builder)

**Périmètre** : `crates/axle_sema/src/hir_builder/util/` — `mod.rs` (5 lignes),
`root_binding.rs` (48 lignes). Plus l'analyse croisée de ses deux seuls
consommateurs (`hir_passes::slot_class::mutation_visitor`,
`hir_checks::ownership::mutate`) et de l'abstraction L1 concurrente
`axle_hir::expr::project::PlaceRef`.

**Thématique** : duplication candidate à un helper ; fonction fourre-tout /
wildcard masquant un futur variant ; cohérence avec la projection « place »
canonique du HIR.

**Sévérité dominante** : S3 (dette / convention), avec **un point S2 latent**
(un `_ => None` qui peut faire diverger E0281 d'un cas pointer-like réellement
produisible).

**Risque de régression** : faible. Le module est minuscule, `pub(crate)`,
deux appelants seulement, et les corrections proposées sont iso-sémantiques
(elles ne changent pas le comportement sur les entrées actuellement
acceptées).

---

## Ce qui est SAIN (à ne pas « corriger »)

Pour calibrer et éviter une refactor destructrice :

- `root_binding_of_lvalue` est **exhaustif** sur `HirLValue` (les 6 variants
  `Local / Param / Field / Index / Deref / Error` sont nommés, aucun `_`).
  Un nouveau variant `HirLValue` casserait la compilation — c'est exactement
  ce qu'on veut (esprit CONV-003).
- Aucun `unwrap` / `expect` / `panic!` / `unsafe` / cast de pointeur / GEP /
  alloc / refcount dans le périmètre. **Rien à signaler côté sûreté
  mémoire** : ce module est purement structurel (il lit des ids, n'en
  fabrique pas, ne déréférence rien). La priorité n°1 (mémoire) est propre
  ici.
- `mod.rs` porte une `//!` correcte qui justifie le `pub(crate)`.
- Les deux fonctions `pub(crate)` portent une doc.
- Les deux récursions terminent (descente stricte vers des feuilles
  `Local/Param/Error`, aucune boucle possible sur un HIR fini et acyclique).
- La distinction entre `root_binding_of_lvalue` (util, transparent aux
  indirections) et `root_binding_of_slot_mutation` (mutation_visitor, qui
  s'arrête au premier `is_pointer_like()`) est **voulue et correcte** :
  ce ne sont pas deux copies du même fait, ce sont deux politiques
  différentes (cf. finding 3, qui reste une dette de placement, pas un bug).

---

## Finding 1 — `root_binding_of_expr` ré-implémente à la main la projection « place » canonique du HIR (avec un `_ => None`)

### Le fait

`root_binding.rs:39-48` matche `&expr.kind` à la main sur la famille des
expressions « place » :

```rust
// crates/axle_sema/src/hir_builder/util/root_binding.rs:39
pub(crate) fn root_binding_of_expr(expr: &HirExpr) -> Option<RootBinding> {
    match &expr.kind {
        HirExprKind::Param(id) => Some(RootBinding::Param(id.0)),
        HirExprKind::Local(id) => Some(RootBinding::Local(id.0)),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => root_binding_of_expr(&f.receiver),
        HirExprKind::Index(i) => root_binding_of_expr(&i.receiver),
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => root_binding_of_expr(inner),
        _ => None,                       // <-- avale tout le reste en silence
    }
}
```

Or `axle_hir` (L1) expose **exactement** cette famille comme une vue
exhaustive, dédiée à éviter ce genre de `match &expr.kind` :

```rust
// crates/axle_hir/src/expr/project.rs:28
pub enum PlaceRef<'a> {
    Local, Param, Global, Field, SafeField, Index,
    ScopedPath { .. }, This, TupleAccess { base, index },
}
// project.rs:64 — `HirExpr::as_place()` projette ces 9 variants, le `_ => None`
// y est *le* wildcard contrôlé (cas « non-place »), documenté comme tel.
```

Le module `project.rs` dit littéralement dans sa `//!` : *« Adding a place
variant to HirExprKind forces it to be added here … before the crate
builds »*. `root_binding_of_expr` court-circuite ce garde-fou : il ré-énumère
une partie des variants place et noie le reste (`Global`, `This`,
`ScopedPath`, **`TupleAccess`**) dans un `_ => None`.

### Pourquoi c'est un risque ou un bug

1. **Drift d'exhaustivité.** Si un nouveau variant « place » est ajouté à
   `HirExprKind` (et donc à `PlaceRef`), `project.rs` casse la compilation et
   force une décision ; `root_binding_of_expr` lui le classe silencieusement
   `None`. Les passes ownership (slot_class) et E0281 perdraient alors la
   trace d'un slot sans le moindre signal — exactement la classe de bug que
   `PlaceRef` a été créé pour rendre impossible.
2. **Re-roll d'un squelette de descente déjà centralisé** (esprit
   CONV-001/002 côté sema : ne pas refaire à la main ce qu'une abstraction
   stampée/centralisée fournit).

### Correction / durcissement proposé (iso-sémantique)

Réécrire `root_binding_of_expr` au-dessus de `expr.as_place()`, en matchant
`PlaceRef` **sans wildcard** sur le pan place, le seul `None` restant étant le
cas non-place :

```rust
pub(crate) fn root_binding_of_expr(expr: &HirExpr) -> Option<RootBinding> {
    // Indirections hors-famille « place » que l'on traverse quand même :
    if let HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) = &expr.kind {
        return root_binding_of_expr(inner);
    }
    match expr.as_place()? {
        PlaceRef::Local(id) => Some(RootBinding::Local(id.0)),
        PlaceRef::Param(id) => Some(RootBinding::Param(id.0)),
        PlaceRef::Field(f) | PlaceRef::SafeField(f) => root_binding_of_expr(&f.receiver),
        PlaceRef::Index(i) => root_binding_of_expr(&i.receiver),
        PlaceRef::TupleAccess { base, .. } => root_binding_of_expr(base), // cf. finding 2
        PlaceRef::Global(_) | PlaceRef::This | PlaceRef::ScopedPath { .. } => None,
    }
}
```

`Global / This / ScopedPath → None` reproduit **à l'octet près** le
comportement actuel (ils tombaient déjà dans `_ => None`). La seule décision
nouvellement *forcée* est `TupleAccess` (cf. finding 2). Si on veut rester
strictement à comportement identique, mettre `PlaceRef::TupleAccess { .. } =>
None` — mais alors le faire **explicitement**, pour que le futur variant
casse le build.

`Deref` / `AddrOf` ne sont pas des `PlaceRef` (ce sont des opérations
mémoire), d'où le pré-test ; c'est cohérent avec le fait que `as_place()` ne
les expose pas.

**Sévérité : S3** (dette structurelle ; pas de bug observable aujourd'hui sur
les variants existants).

---

## Finding 2 — `TupleAccess` comme receveur d'un lvalue pointer-like : E0281 peut manquer la mutation (faux positif latent)

### Le fait

Le `_ => None` de `root_binding_of_expr` englobe `HirExprKind::TupleAccess`.
Question : un `TupleAccess` peut-il apparaître comme **receveur d'un lvalue
d'écriture** ? Le constructeur de lvalue field accepte tout receveur dont le
type est `is_pointer_like()` **ou** qui a une racine adressable :

```rust
// crates/axle_sema/src/hir_builder/expr/access_grp/lvalue.rs:76
if !receiver.ty.is_pointer_like() && !has_addressable_root(&receiver) {
    ctx.err(SemanticError::cannot_mutate_temporary_field(span));
    return HirLValue::Error;
}
```

`has_addressable_root` ne reconnaît **pas** `TupleAccess` (`_ => false`,
`lvalue.rs:163`). Donc `t.0.x = v` est rejeté… **sauf si `t.0` est
lui-même pointer-like** (p. ex. un tuple `(HeapOwned<Point>, i32)` et l'on
écrit `t.0.x = v`). Dans ce cas la branche `is_pointer_like()` passe, on
fabrique `HirLValue::Field { receiver: <TupleAccess base=t>, .. }`, et
ensuite :

- côté **E0281** (`hir_checks/ownership/mutate.rs:40`) :
  `root_binding_of_lvalue` → descend dans le receveur via
  `root_binding_of_expr(<TupleAccess>)` → **`None`**. Si `t` est un
  paramètre `mut<…>`, sa mutation à travers `t.0.x = v` **n'est pas
  comptabilisée** → E0281 « mut param jamais muté » peut être émis à tort.
- côté **slot_class** (`mutation_visitor.rs:55`) : `root_binding_of_slot_mutation`
  renvoie déjà `None` quand le receveur est pointer-like, donc **pas** de
  divergence là (comportement déjà conservateur et correct).

### Pourquoi c'est un risque ou un bug

C'est un **faux positif de diagnostic latent** (S2 logique) : un paramètre
réellement muté via un élément de tuple pointer-like serait signalé comme
non-muté. Le cas est étroit (tuple à élément pointer-like + `mut<…>` param +
écriture de champ à travers l'élément) mais **représentable dans le langage**,
pas théorique : `is_pointer_like()` couvre `HeapOwned / Borrow / Shared / …`,
et les tuples peuvent porter ces types.

### Correction / durcissement proposé (iso-sémantique vis-à-vis des cas
acceptés aujourd'hui)

Traiter `TupleAccess` comme une projection transparente vers sa base, comme
`Field`/`Index` (un élément de tuple vit dans le slot du tuple) :

```rust
PlaceRef::TupleAccess { base, .. } => root_binding_of_expr(base),
```

Cela ne change rien aux chemins déjà couverts (où `TupleAccess` ne pouvait
être qu'un `None`) et corrige le cas pointer-like en attribuant la mutation
au slot racine du tuple — sémantiquement correct (la racine adressée est bien
`t`). Aucun sample existant ne dépend du comportement « manqué » (sinon un
faux E0281 serait déjà visible), donc compile_pass/compile_fail restent verts.

> Note de prudence : si le contrat d'E0281 est volontairement « ne suit pas
> les indirections via tuple », alors documenter ce choix dans la `//!` et
> garder `TupleAccess => None` **explicite** (pas via `_`). L'important est de
> sortir du wildcard, finding 1.

**Sévérité : S2** (bug logique latent de diagnostic ; conditionnel à un cas
étroit mais produisible).

---

## Finding 3 — `root_binding_of_slot_mutation` est un cousin de `root_binding_of_lvalue` mal placé (politique « stop-at-indirection » dispersée)

### Le fait

Deux fonctions « trace un lvalue jusqu'à son slot racine » coexistent à deux
endroits, partageant 80 % de leur structure :

```rust
// util/root_binding.rs:23 — transparent aux indirections
pub(crate) fn root_binding_of_lvalue(lv: &HirLValue) -> Option<RootBinding> {
    HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. }
        => root_binding_of_expr(receiver),
    HirLValue::Deref(inner) => root_binding_of_expr(inner),
    ...
}

// hir_passes/slot_class/mutation_visitor.rs:51 — s'arrête au pointer-like
fn root_binding_of_slot_mutation(lv: &HirLValue) -> Option<RootBinding> {
    HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
        if receiver.ty.is_pointer_like() { None } else { root_binding_of_expr(receiver) }
    }
    HirLValue::Deref(_) => None,
    ...
}
```

La différence est **une politique** : suit-on l'indirection pointer-like
(E0281 : oui, on veut la racine ; slot_class : non, l'écriture passe par le
pointeur, le slot ne change pas).

### Pourquoi c'est un risque ou un bug

- **Duplication structurelle** : deux `match` quasi identiques sur
  `HirLValue`, donc deux endroits à maintenir en phase si un variant
  `HirLValue` apparaît. `root_binding_of_slot_mutation` est lui aussi
  exhaustif (bien), mais rien ne garantit mécaniquement que les deux restent
  cohérents.
- **Dispersion de responsabilité** : les deux appartiennent à la même
  famille (« lvalue → root binding »), mais l'une vit dans `util/`, l'autre
  est enfouie dans un visiteur de passe.

### Correction / durcissement proposé (iso-sémantique)

Héberger les deux dans `util/root_binding.rs`, paramétrées par une politique
explicite (enum, pas de `bool` — CONV-015), l'état restant porté par
l'appelant :

```rust
/// Faut-il traverser une indirection pointer-like (`Field`/`Index` sur un
/// receveur `HeapOwned`/`Borrow`/…, `Deref`) pour atteindre la racine ?
pub(crate) enum ThroughIndirection { Follow, StopAtPointer }

pub(crate) fn root_binding_of_lvalue(
    lv: &HirLValue,
    mode: ThroughIndirection,
) -> Option<RootBinding> { ... }
```

`E0281` passe `Follow` (comportement actuel de `root_binding_of_lvalue`),
`slot_class` passe `StopAtPointer` (comportement actuel de
`root_binding_of_slot_mutation`). Un seul `match` exhaustif sur `HirLValue`,
une seule source de vérité pour la descente. `mutation_visitor.rs` perd sa
fonction privée et importe la variante paramétrée.

C'est un refactor **de jugement** (CONV-010/011/018) : à faire seulement si
l'équipe préfère la centralisation au coût d'un paramètre supplémentaire. Le
gain est l'unification de la descente `HirLValue` au même endroit que la
descente `HirExpr`.

**Sévérité : S3** (dette / placement de responsabilité ; aucun changement de
comportement).

---

## Finding 4 — La `//!` de `root_binding.rs` cite des variants HIR par leur nom (risque de péremption douce)

### Le fait

```rust
// root_binding.rs:1-8
//! Field / Index / Deref / AddrOf are walked transparently;
//! pure-value expressions (`IntLiteral`, `Call`, …) bottom out as `None`.
```

La doc énumère les variants traversés. C'est utile, mais c'est une liste qui
devra être tenue à jour à la main (elle ne mentionne déjà pas le sort de
`TupleAccess`, cf. finding 2, ni `Global`/`ScopedPath`/`This`).

### Pourquoi c'est un risque

CONV-035/036 (doc en phase avec le code) : une `//!` qui énumère des variants
se désynchronise dès qu'un variant place est ajouté. Ce n'est pas un marqueur
temporel (pas de violation CONV-031), juste une liste fragile.

### Correction proposée (iso-sémantique, doc only)

Reformuler en intention plutôt qu'en énumération, et renvoyer à
`PlaceRef` comme source de vérité de la famille (surtout si finding 1 est
appliqué) :

> *« Traverse les projections place (`as_place`) jusqu'au binding
> `Local`/`Param` racine ; les indirections mémoire `Deref`/`AddrOf` sont
> traversées de même. Toute expression hors-place ou sans racine de slot
> (`Global`, `ScopedPath`, `This`, littéraux, `Call`, …) renvoie `None`. »*

**Sévérité : S4** (info / doc).

---

## Findings NON trouvés (axes couverts, calibrage honnête)

- **Sûreté mémoire / pointeurs** : aucun `unsafe`, deref, cast, GEP, alloc,
  refcount dans le périmètre. RAS.
- **Fichiers > 450 lignes** : non (48 + 5). RAS.
- **`unwrap`/`expect`/`panic!`/`todo!`** : aucun dans le périmètre. RAS.
  (NB hors-périmètre : `access.rs:365` contient un `panic!("expected
  TupleAccess node")` — à router vers l'audit `expr/access_grp`, pas ici.)
- **Constantes / labels / symboles ABI hardcodés** : aucun (pas de string, de
  seuil, de symbole). RAS — CONV-005..009 sans objet.
- **Violations de couche** : `util` (L2) lit `axle_hir` (L1) uniquement. La
  proposition du finding 1 reste L2→L1 (utilise `as_place`/`PlaceRef` de L1).
  RAS.
- **`Default::default()` / littéraux HIR à la main** : sans objet ici.

## Lacunes de tests (CONV-032/033)

`root_binding.rs` n'a **aucun** `#[cfg(test)] mod tests`. Les deux fonctions
sont testées seulement indirectement, via les samples des passes. À ajouter
(happy path + cas qui renvoie `None`) :

- `test_root_binding_of_lvalue_local_returns_local`
- `test_root_binding_of_lvalue_field_on_local_returns_local` (chaîne
  Field→Local)
- `test_root_binding_of_lvalue_index_on_param_returns_param`
- `test_root_binding_of_lvalue_deref_traces_through_inner`
- `test_root_binding_of_lvalue_error_returns_none` (cas d'erreur)
- `test_root_binding_of_expr_call_receiver_returns_none` (valeur pure)
- `test_root_binding_of_expr_addrof_traces_through_inner`
- **`test_root_binding_of_expr_tuple_access_*`** — verrouille la décision du
  finding 2 quel que soit le choix retenu (`None` documenté **ou** descente
  vers la base).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque régression | Action |
|---|---------|---------------|----------|-------------------|--------|
| 2 | `TupleAccess` pointer-like → E0281 manque la mutation (faux positif latent) | `root_binding.rs:46` (`_ => None`) + `lvalue.rs:76` | **S2** | faible | descendre vers `base` (ou documenter `None` explicite) |
| 1 | `root_binding_of_expr` re-roll la projection place au lieu d'`as_place`/`PlaceRef` ; `_ => None` masque un futur variant | `root_binding.rs:39-48` vs `axle_hir/src/expr/project.rs:64` | S3 | faible | réécrire sur `as_place()`, match `PlaceRef` sans wildcard |
| 3 | `root_binding_of_slot_mutation` = cousin mal placé ; politique stop-at-indirection dispersée | `mutation_visitor.rs:51` vs `root_binding.rs:23` | S3 | faible (refactor de jugement) | unifier dans `util/` via enum `ThroughIndirection` |
| 4 | `//!` énumère des variants HIR (liste fragile, incomplète sur `TupleAccess`) | `root_binding.rs:1-8` | S4 | nul | reformuler en intention, renvoyer à `PlaceRef` |
| — | Aucun test unitaire local des deux fonctions | `root_binding.rs` (tout) | S3 | nul | ajouter 8 tests (happy + None + TupleAccess) |

**Recommandation d'ordre** : traiter d'abord finding 1 (passer sur
`PlaceRef`) — il rend finding 2 explicite et non-régressable, ferme le drift
d'exhaustivité, et la suite (finding 3 unification, finding 4 doc, tests)
s'enchaîne naturellement.
