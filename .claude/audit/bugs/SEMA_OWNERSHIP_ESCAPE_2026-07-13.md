# Bugs — Ownership & escape analysis (sema)

**Date:** 2026-07-13
**Lens:** Sweep crash/UAF sur les passes escape/ownership de `axle_sema`
(`hir_passes/escape/`). Focale : promotion tier (stack/arena) qui laisse
échapper un pointeur — démotions manquées, laundering d'alias, asymétrie
de peeling entre les trois classifieurs (`mark_if_heap` /
`OriginMap::resolve` / `reassign_source`). Un heap `HeapAlloc`
faussement `StackAlloc`isé dont le pointeur survit à la frame = use-after-free
silencieux (miscompile mémoire, aucun diagnostic).

Périmètre lu : `hir_passes/escape/{collector/,origin,mod,promoter,owned_stack}`,
`axle_hir_facts/src/ownership/retention.rs`. Aucune modification de code. Les
points non tranchables sans exécuter le pipeline sont marqués
**(à confirmer)**.

Ces passes sont fortement blindées (les `match` exhaustifs `visit_stmt` /
`visit_expr` du collector cassent le build sur un nouveau variant, cf. le
commentaire « compile-time guard against recurrence of the use-after-return
blind spot »). Les trouvailles portent donc sur des **asymétries entre
classifieurs** et des **gardes textuelles vs flow-sensitive**, pas sur des
panics survivants (aucun `.unwrap()`/`panic!`/`Span::dummy()` hors tests).

---

## Résumé

Trois helpers décident indépendamment « ce read/store transporte-t-il un
pointeur heap qui peut fuir ? » :

| Helper | Rôle | Peel `Field`/`Index` → receiver ? |
|---|---|---|
| `collector::mark_if_heap` | position d'escape (return/throw/arg/…) | **oui** (via `peel_escape_receiver`) |
| `origin::OriginMap::resolve` | origine d'un `let`-init | **oui** (origin.rs:135-136) |
| `collector::reassign_source` | RHS d'une réaffectation `q = rhs` | **non** (collector/mod.rs:206-215) |

Cette divergence est la trouvaille la plus sérieuse (F1) : une
réaffectation `q = container.child` n'est **pas** vue comme faisant fuir
le conteneur, alors que le `let q = container.child` équivalent l'est.

---

## Findings

### F1 — [S2] `reassign_source` ne peel pas `Field`/`Index` → conteneur non marqué escaping (UAF latent)

`crates/2-sema/axle_sema/src/hir_passes/escape/collector/mod.rs:206-215`

```rust
fn reassign_source(rhs: &HirExpr) -> Option<ReassignSource> {
    match &rhs.kind {
        HirExprKind::HeapAlloc(_) => Some(ReassignSource::Origin(rhs.id)),
        HirExprKind::Closure(_)   => Some(ReassignSource::Origin(rhs.id)),
        HirExprKind::Cast(c)      => reassign_source(&c.expr),
        HirExprKind::AddrOf(inner)=> reassign_source(inner),
        HirExprKind::Block(b)     => b.result.as_deref().and_then(reassign_source),
        HirExprKind::Local(id)    => Some(ReassignSource::Alias(id.0)),
        _ => None,          // ← Field / SafeField / Index tombent ici
    }
}
```

**Problème** : `mark_if_heap` (collector/mod.rs:75-81) et `OriginMap::resolve` (origin.rs:135-136)
peelent tous deux un `Field`/`SafeField`/`Index` vers le receiver
conteneur, exactement pour empêcher qu'un pointeur enfant sorti d'un
conteneur promu ne dangle. `reassign_source` ne le fait pas : une
réaffectation dont le RHS est `container.child` / `arr[i]` retourne `None`
et n'est jamais enregistrée dans `reassigns`. Le fixpoint `seal` (seal.rs:69)
ne propage donc pas l'escape de `q` vers le conteneur.

**Pourquoi c'est grave** : le motif
`let q = new T(); q = container.child; return q;`
laundering un pointeur enfant possédé par `container` à travers une locale
réaffectable puis le fait fuir. `return q` marque le slot de `q` et son
`let`-origine (`new T()`), mais **pas** l'alloc de `container` — qui peut
alors être stack/arena-promu (`StackPromoter` / `promote_arena_allocations`)
et voir son enfant libéré au scope-exit pendant que le pointeur retourné
pointe encore dedans → use-after-free, la classe exacte de bug que le
module dit verrouiller (`peel_escape_receiver`, mod.rs:83-92).

**Correction** : dans `reassign_source`, peler `Field`/`SafeField`/`Index`
vers le receiver et retourner un `ReassignSource::Alias`/`Origin` calculé
sur ce receiver (symétrie avec `mark_if_heap` et `OriginMap::resolve`), ou
— plus conservateur — enregistrer une réaffectation à RHS-projection comme
escape inconditionnel du receiver.

**Réf** : CONV-001 (fait mémoire décidé en sema) ; miroir de la famille
« reassign escape » déjà traitée pour `HeapAlloc`/`Local` en
collector/walk.rs:235-247 et collector/mod.rs:131-150.

Reachability : atteinte. `fn leak() : Child { let q : Child = new Child(1);
let c : Container = new Container(); q = c.child; return q; }` lowere en
`let c : Container* = stack Container(); local#1.field#0 = stack Child(7);
local#0 = local#1.field#0; return local#0;`, et l'IR rend `ret ptr` sur cette
alloca après son `llvm.lifetime.end`. La même fonction écrite
`let q : Child = c.child;` garde le conteneur en `new Container()`.

### F2 — [S3] `owned_stack::Scan` ne compte que les stores `Assign`, pas `Compound`

`crates/2-sema/axle_sema/src/hir_passes/escape/owned_stack.rs:165-185`

**Problème** : le gate atomique « chaque champ owned-heap est écrit
**exactement une fois** » (l.110-120) repose sur `Scan::visit_expr`, qui
ne matche que `HirExprKind::Assign` sur un `HirLValue::Field{receiver:Local}`.
Un store via `HirExprKind::Compound` (ou via un receiver non-`Local` qui
alias tout de même la locale) n'incrémente pas `count`. Un champ écrit une
fois en `Assign` puis une seconde fois par un chemin non compté reste à
`count == 1`, passe le gate, et l'enfant est promu `StackAlloc` — alors que
`field_reclaim` `libc::free` l'ancienne valeur avant l'écrasement : un free
d'un pointeur stack corrompt la frame.

**Pourquoi c'est (probablement) inatteignable aujourd'hui** : un champ
owned-heap est un pointeur de classe, sur lequel les opérateurs composés ne
s'appliquent pas, et un conteneur inline stack-promu n'est pas aliasable
(l'aliasing le ferait escaper). Le gate est donc sound **par un invariant
non-local** — exactement le type de garde que ce module documente comme
fragile.

**Correction** : soit compter aussi `HirExprKind::Compound` (défense
symétrique), soit ajouter un `debug_assert!`/note verrouillant l'invariant
« pas de compound sur champ owned-heap » à l'endroit du gate.

**Réf** : owned_stack.rs:32-40 (« The atomic gate ») ; note mémoire
`owned-child-tier-follows-container`.

### F3 — [S4] Le contrat exhaustif du collector protège `HirStmtKind`/`HirExprKind` mais pas les sous-champs de `HirLValue`

`crates/2-sema/axle_sema/src/hir_passes/escape/collector/walk.rs:219-234`

**Problème** : le tri « write through non-local storage escapes » teste
`!matches!(a.target, HirLValue::Local | Param | Error)`. Un nouveau variant
de `HirLValue` (au-delà de Local/Param/Field/Index/Deref/Error) tomberait
dans la branche « escape » par défaut — ce qui est le côté **sûr** (over-
escape = fuite au pire, jamais un dangle). C'est donc une dette de
robustesse, pas un bug : contrairement aux `match` de `visit_stmt`/`visit_expr`,
l'ajout d'un `HirLValue` ne casse pas le build ici. À noter pour que
l'ajout d'un lvalue adressant une **locale** (donc scoped, à router vers
`record_local_reassign`) ne soit pas silencieusement traité comme escape.

**Correction** : remplacer le `matches!` négatif par un `match` exhaustif
sur `HirLValue` (même discipline CONV-003/028 que les walkers voisins).

**Réf** : CONV-028 (exhaustivité des walkers).

---

## Synthèse

| # | Sév. | Fichier:ligne | Nature |
|---|---|---|---|
| F1 | S2 | collector/mod.rs:206-215 | asymétrie de peeling → conteneur non-escaping → pointeur retourné vers une alloca morte |
| F2 | S3 | owned_stack.rs:165-185 | gate single-write aveugle à `Compound` (invariant non-local) |
| F3 | S4 | collector/walk.rs:219-234 | `matches!` sur `HirLValue` non exhaustif (dette robustesse) |

**Verdict : NEEDS WORK.** Aucun crash immédiat ni panic survivant ; les
passes sont blindées côté `HirExprKind`/`HirStmtKind`. Le point dur est F1 :
une troisième porte de laundering (`reassign_source`) qui n'applique pas le
peeling `Field`/`Index` des deux autres classifieurs — à corriger par
symétrie avant d'étendre l'usage des conteneurs inline stack-promus.
Reachability de F1 : atteinte (voir F1) ; celle de F2 **(à confirmer)**.
