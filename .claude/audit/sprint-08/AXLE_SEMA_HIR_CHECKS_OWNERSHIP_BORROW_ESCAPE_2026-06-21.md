# Audit — `axle_sema::hir_checks::ownership` (borrow-escape / flow / walk)

**Thématique.** Sûreté mémoire n°1 : ownership / borrow-check flow-sensible,
garantie qu'un paramètre `borrowed` / `mut` (référence de seconde classe) ne
survit pas à l'appel qui le prête. E0513 (borrow-escape) + E0501/E0504/E0506/E0508
(lattice consume / use-after-free / refcount).

**Sévérité dominante.** S1 — un trou laisse une référence empruntée s'échapper
hors de sa fonction sans diagnostic, ce qui produit un *use-after-free* dans le
binaire généré (la référence pointe dans le frame/objet emprunté du caller, qui
meurt à la fin de l'appel).

**Risque de régression des corrections.** Faible. Les corrections principales
sont des *ajouts* de position d'échappement (élargissent la détection E0513) ;
elles n'assouplissent aucune règle. Les samples `compile_pass` existants
n'exercent pas ces formes (vérifié : tous les `compile_fail/ownership/*.axle`
utilisent un `return` explicite), donc rien ne devrait passer du vert au rouge,
hormis du code *réellement non sûr* qui devient à juste titre rejeté.

Périmètre lu intégralement :
`ownership/{mod.rs, borrow_escape.rs, mutate.rs}`,
`ownership/flow/{mod.rs, state.rs, tracker.rs, diagnostics.rs}`,
`ownership/flow/walk/{mod.rs, stmt.rs, expr.rs, branches.rs}`.
Usages croisés vérifiés : `axle_hir::visitor::visit`, `expr/project.rs`
(`PlaceRef` / `as_place`), `hir_builder/stmt/block.rs` (tail-expr → `block.result`),
`hir_builder/function/builder.rs` (corps de fonction lowering),
`hir_builder/pipeline/checks_run.rs` (ordre des passes), les samples
`tests/samples/compile_fail/ownership/`.

---

## Finding 1 — Un `borrowed` peut s'échapper par le retour implicite (tail expression) sans E0513 [S1]

### Le fait

`borrow_escape::check_function` ne traite comme position « retournée » que le
**statement** `Return(Some(e))` :

`crates/axle_sema/src/hir_checks/ownership/borrow_escape.rs:146-147`
```rust
// `return <borrow>` — the borrow outlives the call.
HirStmtKind::Return(Some(e)) => self.flag_if_borrow(e, "returned"),
```

Or le corps d'une fonction est lowered via `block::convert`, qui **soulève
l'expression terminale non ponctuée dans `block.result`** (et non dans un
`Return`) :

`crates/axle_sema/src/hir_builder/stmt/block.rs:27-38`
```rust
let (stmts_in, tail_in) = split_trailing_expr(block);
...
match result {
    Some(r) => HirBlock::with_result(stmts, r, block.span),
    None => HirBlock::new(stmts, block.span),
}
```
et le corps de fonction passe exactement par ce chemin
(`crates/axle_sema/src/hir_builder/function/builder.rs:261` :
`let hir_body = block::convert(ctx, body);`). Le commentaire de `block.rs:9`
documente explicitement la forme `fn f() : i32 { 1 + 1 }` — la tail-expression
de fonction est une forme de surface réelle.

Le visiteur de `borrow_escape` descend via `walk_hir_block`, qui visite
`block.result` *en tant que `visit_expr`* (`axle_hir/src/visitor/visit.rs:101-103`),
**jamais** comme une position de retour. `visit_expr` ne flague que les
`Assign`/`Compound` vers un field/index/deref. Une simple lecture de binding en
tail position n'est donc jamais détectée.

Conséquence : ce programme compile sans E0513 alors que `b` s'échappe :
```axle
fn leak(b : Box) : Box {
    b            // pas de `return` — devient block.result, NON flagué
}
fn main() : i32 {
    let x = new Box(5);
    return leak(x).n;   // référence empruntée renvoyée → dangling potentiel
}
```
Le sample jumeau `tests/samples/compile_fail/ownership/return_borrow.axle`
existe mais utilise `return b;` (statement) — il passe. La variante
tail-expression n'est testée nulle part.

### Pourquoi c'est un risque ou un bug

C'est exactement le trou que la passe est censée fermer
(`borrow_escape.rs:1-21` : « only `own` and `Shared<T>` may outlive the call »).
Une référence de seconde classe renvoyée pointe dans l'objet/le frame que le
caller a prêté. Selon le tier mémoire de l'argument (stack-promoted, ou objet
détruit en sortie de scope du caller), la valeur renvoyée devient un pointeur
dangling → **use-after-free** dans le binaire, sans aucun diagnostic. C'est la
dérive la plus coûteuse : pas de crash compilateur, pas d'erreur — corruption
silencieuse à l'exécution.

La même lacune touche **toute** forme de tail qui propage un binding emprunté :
`fn leak(b: Box) : Box { b }`, et indirectement
`fn leak(b: Box, c: Box) : Box { cond ? b : c }` (voir Finding 2).

### Correction / durcissement proposé (iso-sémantique)

Traiter `block.result` du **corps de fonction** comme une position d'échappement
« returned », au même titre que `Return(Some(e))`. Comme le visiteur part de
`f.body`, le plus propre est de flaguer le tail du corps avant le walk générique,
dans `check_function` :

```rust
// borrow_escape.rs, dans check_function, après construction du visitor :
if let Some(tail) = &f.body.result {
    visitor.flag_if_borrow(tail, "returned");
}
axle_hir::visitor::walk_hir_block(&mut visitor, &f.body);
```

Subtilité : un tail qui est lui-même un `if`/`match`/`ternary`/`block`
(control-flow en position valeur) propage le borrow via ses branches — voir
Finding 2 pour la version récursive `flag_if_returned` qui couvre les deux.
Cette correction n'élargit la détection qu'aux retours réellement échappants ;
elle ne touche aucun `compile_pass`.

**Sévérité : S1.**

---

## Finding 2 — Un `borrowed` blanchi par un control-flow en position valeur échappe sans E0513 [S2]

### Le fait

`flag_if_borrow` ne reconnaît un binding emprunté que si l'expression *est* une
place directe (`as_place()` → `Param`/`Local`) :

`crates/axle_sema/src/hir_checks/ownership/borrow_escape.rs:113-118`
```rust
fn flag_if_borrow(&mut self, expr: &HirExpr, via: &'static str) {
    if let Some(name) = expr.as_place().and_then(|p| self.borrow_name(p)) {
        self.errors.push(SemanticError::borrow_escapes_owner(name, via, expr.span));
    }
}
```

`as_place()` renvoie `None` pour un `If`/`Ternary`/`Match`/`Block`/`NullCoalesce`
(`axle_hir/src/expr/project.rs:64-83`). Donc :
```axle
fn pick(a : Box, b : Box) : Box {
    return a ? a : b;   // Ternary — as_place() == None → NON flagué
}
```
échappe sans E0513, alors que chacune des branches (`a`, `b`) est un borrow.
Idem pour `return { a }` (Block tail) et `return cond ? a : b`. Le même angle
mort touche l'initialiseur d'alias : `let r = (cond ? a : b);` ne marque pas `r`
comme alias (l'init n'est pas une place), donc un `return r` ultérieur n'est pas
flagué non plus — second chemin vers le même échappement.

### Pourquoi c'est un risque ou un bug

Même classe de danger que le Finding 1 (use-after-free silencieux), mais via un
blanchiment par expression conditionnelle. Le HIR existe déjà avec un helper
dédié à exactement ce cas : `ControlFlowRef::for_each_branch`
(`axle_hir/src/expr/project.rs:164-181`) énumère les sous-expressions qui
deviennent la valeur par un choix runtime — « an escape / arena analysis must
treat each as an escape point » (sa propre doc). La passe ne s'en sert pas.

### Correction / durcissement proposé (iso-sémantique)

Rendre la détection de l'échappement récursive sur les branches, en réutilisant
`as_control_flow()` + `for_each_branch` (déjà conçu pour ça) :

```rust
fn flag_if_returned(&mut self, expr: &HirExpr) {
    if let Some(cf) = expr.as_control_flow() {
        cf.for_each_branch(|sub| self.flag_if_returned(sub));
        return;
    }
    self.flag_if_borrow(expr, "returned");
}
```
appelé depuis le `Return(Some(e))` *et* depuis le tail du corps (Finding 1).
Pour l'alias laundered (`let r = ternary`), appliquer la même récursion côté
`VariableDecl` : si une branche du control-flow est un borrow, marquer le local
comme alias. Strictement additif : ne flague que des branches qui *sont* des
borrows.

**Sévérité : S2** (S1 sur le fond mémoire, rétrogradé car la forme directe est
déjà couverte ; ici c'est le blanchiment par branche qui manque).

---

## Finding 3 — Le retour d'un champ référence d'un borrow (`return p.next`, `return &p.f`) n'est pas modélisé [S3]

### Le fait

`borrow_name` exclut volontairement tout ce qui n'est pas un binding nu :

`crates/axle_sema/src/hir_checks/ownership/borrow_escape.rs:99-109`
```rust
// A value read out of the borrow (`p.field`, `p.method()`, `p as T`) is
// NOT a binding — copying a value out of a borrow is always legal.
fn borrow_name(&self, place: PlaceRef) -> Option<&str> {
    match place {
        PlaceRef::Param(id) => self.borrow_params.get(&id.0)...,
        PlaceRef::Local(id) => self.borrow_locals.get(&id.0)...,
        _ => None,
    }
}
```

Le raisonnement « copier une valeur hors d'un borrow est toujours légal » est
correct pour une valeur scalaire, et correct pour un champ qui est lui-même une
**référence heap indépendante** (`p.next : Node*` pointe sur un objet du tas qui
survit à l'appel). Il devient faux pour `&p.field` (`AddrOf` d'un champ du
borrow) : cela produit un pointeur *dans* l'objet emprunté, qui dangle à la fin
de l'appel. `AddrOf` n'est traité dans aucune position d'échappement.

### Pourquoi c'est un risque ou un bug

Échappement potentiel d'un pointeur intérieur au borrow. Le risque réel est
atténué par le fait que `&expr` produisant un `ptr<T>` est *unsafe*-gated en
surface Axle (cf. `check_no_raw_ptr_outside_unsafe.sh`), donc l'utilisateur a
déjà franchi une barrière `unsafe` explicite. C'est pour cela que je le classe
S3 et non S1 : c'est un trou de modèle, pas un échappement déclenchable depuis
du code sûr.

### Correction / durcissement proposé (iso-sémantique)

Option minimale, iso-sémantique : documenter explicitement dans le `//!` de
`borrow_escape.rs` que la prise d'adresse intérieure (`&p.field`) est hors
périmètre car couverte par la barrière `unsafe`, afin que le lecteur ne croie
pas la garantie totale. Option durcissante (si l'on veut fermer le cas même sous
`unsafe`) : ajouter une position d'échappement pour `AddrOf(inner)` quand
`inner.as_place()` est un `Field`/`Index`/`TupleAccess` dont le receveur remonte
à un borrow param. À faire seulement si l'on accepte une nouvelle E0513 possible
sur du code `unsafe` existant.

**Sévérité : S3.**

---

## Finding 4 — L'alias de borrow n'est pas effacé en sortie de branche (sur-approximation, mais pas iso côté faux positifs) [S3]

### Le fait

`borrow_locals` croît au fil du walk en *ordre source*, et un alias établi dans
une branche n'est jamais retiré à la sortie de cette branche :

`crates/axle_sema/src/hir_checks/ownership/borrow_escape.rs:138-145, 172-186`
```rust
HirStmtKind::VariableDecl(decl) => {
    if let Some(init) = &decl.init {
        if let Some(name) = init.as_place().and_then(|p| self.borrow_name(p)) {
            self.borrow_locals.insert(decl.local.0, name);   // jamais retiré
        }
    }
}
```
Le visiteur étant flow-insensible (un simple `HirVisit` à plat, pas le lattice
du module `flow`), un `let r = b;` dans une branche `if` laisse `r` marqué borrow
pour tout le reste du corps. Cela ne crée pas de trou de sûreté (c'est
conservateur : on flague *plus*), mais un `r` re-déclaré dans une autre portée
avec le même `LocalId` — impossible aujourd'hui car les `LocalId` sont uniques
par fonction — serait mal interprété. Avec l'unicité actuelle des `LocalId`, le
risque est nul ; je le signale comme dette de robustesse.

### Pourquoi c'est un risque ou un bug

Aucun bug de sûreté à l'état actuel (LocalId uniques ⇒ pas de collision de
portée). C'est une fragilité : la correction est posée sur un invariant non
local (« les LocalId ne sont jamais réutilisés entre portées »). Si un jour une
passe réutilise des slots, l'analyse devient incorrecte sans alerte.

### Correction / durcissement proposé (iso-sémantique)

Iso-sémantique aujourd'hui : ajouter une assertion / commentaire `//!` figeant
l'invariant « `borrow_escape` suppose des `LocalId` uniques par fonction (pas de
réutilisation de slot inter-portée), c'est ce qui rend le suivi d'alias plat
correct ». Pas de changement de comportement. Une refonte flow-sensible serait
hors périmètre (changement de comportement).

**Sévérité : S3.**

---

## Finding 5 — `escape_via(Index)` / `escape_via(Deref)` flague aussi des stores qui restent dans le frame (faux positif possible) [S4]

### Le fait

`crates/axle_sema/src/hir_checks/ownership/borrow_escape.rs:124-131`
```rust
fn escape_via(target: &HirLValue) -> Option<&'static str> {
    match target {
        HirLValue::Field { .. } => Some("stored in a field"),
        HirLValue::Index { .. } => Some("stored in an array element"),
        HirLValue::Deref(_) => Some("stored through a pointer"),
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => None,
    }
}
```
`arr[i] = b` est flagué inconditionnellement. Si `arr` est un tableau **stack-local**
qui meurt à la fin de la fonction, y stocker un borrow ne le fait pas survivre à
l'appel — c'est légal, mais E0513 est émise quand même. Idem pour `*p = b` si `p`
pointe sur du stack-local.

### Pourquoi c'est un risque ou un bug

Faux positif uniquement (rejette du code sûr) — jamais un trou de sûreté. C'est
le bon côté de l'erreur pour un compilateur défensif, et distinguer
stack-local vs heap demanderait une info de tier que sema stampe ailleurs. À
documenter, pas forcément à corriger.

### Correction / durcissement proposé (iso-sémantique)

Aucune correction comportementale recommandée (la rendre plus précise
*assouplirait* la règle = changement de comportement, hors contrainte). Ajouter
une ligne au `//!` : « le store dans un tableau / via pointeur est rejeté
conservativement, sans distinction du tier mémoire de la destination ; un store
dans un tableau strictement stack-local est sûr mais reste rejeté ».

**Sévérité : S4.**

---

## Finding 6 — Lacunes de tests sur le périmètre borrow-escape [S3]

### Le fait

`borrow_escape.rs` n'a **aucun** test unitaire inline (`#[cfg(test)]` absent du
fichier). La couverture repose entièrement sur les samples
`compile_fail/ownership/*.axle`, qui n'exercent que la forme `return` explicite,
le `let`-alias et le store en field/compound. Ne sont testés nulle part :

- le retour implicite par tail-expression (Finding 1) ;
- le blanchiment par `ternary`/`match`/block tail (Finding 2) ;
- `escape_via(Index)` (`arr[i] = b`) et `escape_via(Deref)` (`*p = b`) — les deux
  bras n'ont aucun sample dédié (seul `store_borrow_in_field.axle` couvre Field) ;
- le cas *clean* d'un `borrowed i32` (primitif) renvoyé, qui doit rester vert
  (`is_escapable_ref` → false) — non testé, donc une régression de
  `is_escapable_ref` passerait inaperçue ;
- `return this` (chaînage builder) qui doit rester vert — couvert par
  `return_this_chaining.axle`, OK, mais pas en test unitaire.

### Pourquoi c'est un risque ou un bug

CONV-032/033 : chaque unité doit couvrir happy path + au moins un cas d'erreur.
Ici l'unité de sûreté la plus critique du périmètre (E0513) n'a aucun test
unitaire et des branches entières (`Index`, `Deref`, tail-return) sans aucun
sample. Une régression silencieuse rouvrirait le trou de use-after-free.

### Correction / durcissement proposé (iso-sémantique)

Ajouter un module `#[cfg(test)]` dans `borrow_escape.rs` (sur le modèle de
`flow/mod.rs`) avec, a minima :
`test_return_field_of_borrow_is_clean`,
`test_return_borrowed_primitive_is_clean`,
`test_store_borrow_in_array_element_emits_e0513`,
`test_store_borrow_through_pointer_emits_e0513`.
Et les samples `compile_fail/ownership/{return_borrow_tail.axle,
return_borrow_ternary.axle, store_borrow_in_array.axle,
store_borrow_through_pointer.axle}` (ces deux derniers verts *après* Findings 1/2
implémentés). Ajout pur ; aucun comportement existant modifié.

**Sévérité : S3.**

---

## Ce qui est SAIN (calibrage anti-correction destructrice)

Pour éviter toute « correction » sur du code correct, voici ce que j'ai vérifié
et qui est juste :

- **Ordre des passes.** `ownership::check` tourne *avant* `drop_insertion`
  (`pipeline/checks_run.rs:92` vs `:115`). Le visiteur borrow-escape voit donc le
  HIR écrit par l'utilisateur, jamais les `Free`/`DropOwnedObject` synthétiques —
  correct.
- **Lattice `meet` (`state.rs:80-132`).** Exhaustif, priorité `Dropped` >
  `MaybeConsumed` > `Consumed`, fallback conservateur `LiveBorrow` (surface une
  E0504 plutôt qu'un panic) avec `debug_assert!` sur la seule paire
  construction-reachable. Pas d'état illégal représentable laissé ouvert.
- **`key_of` (`diagnostics.rs:112-120`).** Exhaustif sur `PlaceRef` ; un nouveau
  variant casse la compilation. Pas de `_` masquant.
- **Walkers `walk/{stmt,expr}.rs`.** Matches exhaustifs sans `_` fourre-tout sur
  `HirStmtKind` / `HirExprKind` (CONV-003 respecté) ; chaque variant « pure leaf »
  est un choix délibéré documenté.
- **Fixpoint de boucle (`branches.rs:48-95`).** Cap dur 8 itérations,
  sûr à la saturation (widening, jamais de faux positif, jamais d'abandon de
  programme légal), dédup `(code, span)` correcte. Pas de spin possible.
- **`forget_local_keys` + `collect_block_locals`.** Bien câblés pour
  `if`/`try`/`synchronized`/`for`, avec le cas spécial correct des
  `TryResources` (locals liés par `HirResourceDecl`, pas par `VariableDecl`,
  donc seedés à la main — `stmt.rs:156-158`).
- **`defer` (`tracker.rs:33`, `walk/mod.rs:24-55`).** Frame LIFO drainé sur l'état
  post-scope, récursion bornée par la profondeur de nesting des `defer` — modèle
  cohérent avec l'ordre de tir runtime. Le `.pop().unwrap_or_default()` ne masque
  pas d'erreur (un pop sans push est sémantiquement vide).
- **Exemption `self` + primitifs (`borrow_escape.rs:52, 72-84`).** Correcte :
  `return this` pour le chaînage est sain (le caller possède le receveur), et
  `is_escapable_ref` exclut bien les types passés par valeur.
- **`mutate.rs` (E0281).** Correct, `root_binding_of_lvalue` remonte la racine,
  filtre Param-only ; aucun trou de sûreté (c'est une lint de style, pas mémoire).
- **Aucun `unwrap`/`panic`/`unsafe` masquant une erreur** dans le périmètre
  (le seul `.pop().unwrap_or_default()` est légitime). Aucun `Span::dummy()`,
  aucun marqueur temporel, doc `//!` présente partout.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Type | Régression |
|---|---------|---------------|----------|------|------------|
| 1 | Borrow échappe par tail-return implicite (`block.result` non traité comme « returned ») | `borrow_escape.rs:146-147` + `hir_builder/stmt/block.rs:27-38` | **S1** | Trou de sûreté mémoire (UAF silencieux) | Faible (additif) |
| 2 | Borrow blanchi par `ternary`/`match`/block tail (`as_place()` = None) | `borrow_escape.rs:113-118` ; helper dispo `expr/project.rs:164-181` | **S2** | Trou de sûreté (UAF via branche) | Faible (additif) |
| 3 | `return &p.field` (AddrOf intérieur) non modélisé | `borrow_escape.rs:99-109` | **S3** | Trou de modèle (mitigé par barrière `unsafe`) | Nulle (doc) ou opt-in |
| 4 | Alias de borrow jamais effacé en sortie de branche | `borrow_escape.rs:138-145` | **S3** | Fragilité (repose sur unicité LocalId) | Nulle (doc/assert) |
| 5 | `Index`/`Deref` flagués même pour des stores in-frame | `borrow_escape.rs:124-131` | **S4** | Faux positif conservateur | Nulle (doc) |
| 6 | Aucun test unitaire E0513 ; branches `Index`/`Deref`/tail sans sample | `borrow_escape.rs` (pas de `#[cfg(test)]`) | **S3** | Dette de test (CONV-032/033) | Nulle (additif) |

**Action prioritaire unique :** Finding 1 (puis 2 dans la même correction via
`flag_if_returned` récursif). C'est le seul échappement déclenchable depuis du
code Axle **sûr**, et il aboutit à un use-after-free non diagnostiqué.
