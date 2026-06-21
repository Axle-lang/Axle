# Audit consolidation — `axle_sema::hir_passes::escape` (+ `escape/arena`)

**Thématique** : sûreté mémoire de la promotion pile/arène — collecte d'échappement, classification ownership des arguments, formes conditionnelles-par-valeur (`Block`/`If`/`Ternary`/`Match`/`NullCoalesce` via `as_control_flow` / `for_each_branch`), recherche d'une forme oubliée → promotion erronée = UAF.

**Sévérité dominante** : S1 (deux trous d'échappement réels conduisant à un use-after-free du binaire produit ; pas de diagnostic).

**Risque de régression de la correction proposée** : faible. Les deux durcissements n'élargissent que l'ensemble « garde sur le tas » (conservatif) — ils ne peuvent pas re-promouvoir ce qui ne l'était pas, donc ils ne peuvent pas casser un `compile_pass` valide ni rougir un invariant. Iso-sémantique : aucun nouveau comportement observable autre que « moins de promotions, jamais plus ».

---

## Périmètre lu intégralement

- `escape/mod.rs` (entrée `promote_stack_allocations`, tables de lookup, `resolve_call_fid`, `callee_retains_arg`)
- `escape/collector.rs` (`EscapeCollector`, pass pile)
- `escape/origin.rs` (`OriginMap`, alias `let`-init)
- `escape/promoter.rs` (`StackPromoter`)
- `escape/arena/mod.rs`, `escape/arena/escape.rs` (`FrameWalker`), `escape/arena/promote.rs` (`ArenaPromoter`)
- `escape/tests.rs`
- Code croisé : `axle_hir::expr::project` (`as_control_flow` / `ControlFlowRef::for_each_branch`), `axle_hir::expr::family`, `axle_common::lang` (`OwnershipKind::retains_argument`), `async_lowering/{mod,frame}.rs`, `aggregates/enum_ctor.rs`, `stmt/drop_enum.rs`, `pipeline/orchestrate.rs` (ordre des passes).

L'axe « forme conditionnelle-par-valeur oubliée » a été instruit en priorité : `ControlFlowRef::for_each_branch` couvre exactement les cinq variantes `ControlFlow` (`Block` traité au niveau bloc, `If`/`Ternary` → deux branches, `Match` → corps d'arme, `??` → deux opérandes). Le `match self` y est exhaustif (pas de `_`), le `family.rs` est garde-fou par `wildcard_enum_match_arm = "deny"`. **Cet axe est SAIN** : aucune forme conditionnelle-par-valeur n'est oubliée par les deux walkers. Les deux trous trouvés ci-dessous sont ailleurs — un argument d'appel async (forme `Call`, pas `ControlFlow`) et un payload d'`EnumCtor` (forme `Aggregate`, pas `ControlFlow`).

---

## Findings

### F1 — UAF : un argument tas passé `borrow`/`mut` à une fonction `async` est promu pile/arène alors qu'il est déplacé dans le frame coroutine (qui survit à l'appel) — S1

**Le fait.**
`callee_retains_arg` ne garde un argument sur le tas que si le paramètre du callee est `Owned` :

`escape/mod.rs:113`
```rust
pub(super) fn callee_retains_arg(fid: Option<u32>, i: usize, callee_ownership: &CalleeOwnershipMap) -> bool {
    let Some(fid) = fid else { return true; };
    let Some(params) = callee_ownership.get(fid as usize) else { return true; };
    params.get(i).map(|k| k.retains_argument()).unwrap_or(true)
}
```
`axle_common/src/lang.rs:50`
```rust
pub fn retains_argument(self) -> bool { matches!(self, OwnershipKind::Owned) }
```
avec le commentaire (lang.rs:43) : *« `Borrowed` and `Mutable` are guaranteed to release the reference before the callee returns »*.

Or, l'ordre des passes (`pipeline/orchestrate.rs:333` `run_pre_check` → `escape`, puis `:361` `lower_async`) place la promotion d'échappement **avant** l'abaissement async. Au moment de l'analyse, un appel à une fonction `async` est encore un `HirExprKind::Call(Function(async_fid))`. Plus tard, `async_lowering/mod.rs:135-140` réécrit l'appel en `CoroCreate { args }` en **reprenant verbatim** `call.args`, et `async_lowering/frame.rs:69-76` les déplace dans le **frame coroutine alloué sur le tas** (`HeapOwned<frame_type>`, mod.rs:100) — frame qui survit à chaque suspension, donc au retour synchrone du site d'appel.

Le défaut d'ownership par défaut étant `Borrowed` (`lang.rs:31-33`), une `async fn fetch(p: Point) { … }` appelée par `let f = fetch(new Point(…));` voit son argument `new Point(...)` classé non-échappant par `callee_retains_arg` → `StackPromoter` (escape/promoter.rs) le réécrit en `StackAlloc`, ou l'`ArenaPromoter` en `ArenaAlloc`. Le pointeur (un `HeapOwned<class>` est un pointeur — cf. `enum_ctor.rs:99` `build_store(f_ptr, *v)` où `*v` est le pointeur d'objet) est alors copié dans le champ du frame tas. Quand le `await f` est conduit plus tard (après le pop du frame appelant ou la réinitialisation de l'arène), le frame lit un pointeur **pendant** → use-after-free, sans diagnostic.

La garde existante `if function.is_async { continue; }` (escape/mod.rs:149) et `if f.is_async || f.is_native` (escape/arena/mod.rs:79) protègent le **corps du callee async** ; elles ne protègent pas le **site d'appel côté caller**, qui est ici le siège du bug.

**Pourquoi c'est un risque.** L'invariant fondateur de `retains_argument` (« un emprunt est relâché avant le retour ») est vrai pour un callee synchrone mais **faux** pour un callee async : ses paramètres sont matérialisés dans un frame persistant indépendamment de la convention d'appel déclarée. Chaque `new T()` passé par défaut (`borrow`) à une `async fn` prenant un paramètre objet est un UAF latent. C'est la pire classe de drift (corruption mémoire silencieuse), et elle est atteignable par du code Axle idiomatique (paramètre objet sans mot-clé d'ownership).

**Correction / durcissement proposé (iso-sémantique).** Pour un callee `async`, tout argument doit être traité comme retenu, quelle que soit l'ownership déclarée — exactement comme le `None` (callee inconnu) l'est déjà. Étendre les tables de lookup d'un bit « callee est async » et le consulter dans `callee_retains_arg` :

```rust
// escape/mod.rs — build_lookup_tables: snapshot aussi l'asyncness, indexé par FunctionId.0
let callee_is_async: Vec<bool> = program.functions.iter().map(|f| f.is_async).collect();

// callee_retains_arg : un async retient TOUT argument (frame coroutine persistant).
let Some(fid) = fid else { return true; };
if callee_is_async.get(fid as usize).copied().unwrap_or(true) {
    return true;
}
let Some(params) = callee_ownership.get(fid as usize) else { return true; };
params.get(i).map(|k| k.retains_argument()).unwrap_or(true)
```
(threadé via le même triplet de tables passé à `collect_escaped_block` / `collect_frame_escape`). C'est strictement plus conservatif (élargit la garde tas), donc iso-sémantique observable : les binaires existants ne contenaient aucun cas correct reposant sur la promotion d'un tel argument — la promotion y était déjà la source du bug. Le commentaire de `retains_argument` doit être corrigé pour mentionner l'exception async (CONV-031 : état intemporel — ne pas écrire « historiquement »).

**Test manquant à ajouter** (`escape/tests.rs`) : `test_call_arg_to_async_borrowed_param_stays_heap_alloc` — construire un callee `is_async: true` avec un paramètre `Borrowed`, passer un `heap_node` en argument, vérifier qu'il reste `HeapAlloc` après `promote_stack_allocations`. Symétriquement côté arène (`escape/arena/mod.rs` tests).

**Sévérité : S1.**

---

### F2 — UAF : un payload objet d'`EnumCtor` est promu en arène par le `FrameWalker` (qui n'a aucun bras `EnumCtor`), alors que le `StackPromoter` le garde sur le tas — asymétrie entre les deux passes — S1

**Le fait.**
Le collecteur **pile** traite explicitement `EnumCtor` (escape/collector.rs:230) :
```rust
HirExprKind::EnumCtor { payload, .. } => {
    for arg in payload { self.mark_if_heap(arg); }
}
```
avec le commentaire (collector.rs:228) : *« A payload moved into an enum is owned by the enum value … A stack-promoted operand would make that free corrupt the frame, so it must stay heap-resident. »* — donc le pass pile garde ces payloads en `HeapAlloc`.

Le walker **arène** (`FrameWalker::visit_expr`, escape/arena/escape.rs:276-369) traite `StructInit`, `ArrayInit`, `TupleInit`, `ArrayRepeat`, `Call`, `*Alloc`, `Assign`/`Compound`, `Spawn`, `RefcountInc/Dec`, `ShareOwned` — **mais pas `EnumCtor`** : il tombe dans le `_ => {}` (escape.rs:368). Conséquences pour un payload `HeapAlloc` d'enum :
1. il n'est jamais marqué `direct` frame-escape ;
2. il n'est jamais enregistré comme dépendance conteneur (`add_alloc_dep` / `held_by_*`) du nœud enum.

Donc, sauf si le payload échappe par un autre chemin, l'`ArenaPromoter` (escape/arena/promote.rs:30-71) le réécrit en `ArenaAlloc`.

Le payload objet est stocké **par pointeur** dans le stockage inline de l'enum : `aggregates/enum_ctor.rs:92-100` fait `build_store(f_ptr, *v)` où `*v` est la valeur abaissée — pour un `HeapOwned<class>`, c'est le pointeur d'objet, pas une copie par valeur de la structure. Et `EnumCtor` retourné directement échappe sans atteindre le payload : sur `return EnumCtor{…}`, `FrameWalker::mark_frame` → `collect_alloc_ids` (escape.rs:69-86) ne pèle que `Cast`/`AddrOf`/`Local`→origine ; un `EnumCtor` n'y matche pas → le payload n'est pas inséré dans `direct`.

Résultat : `enum Opt { Some(Node), None }` avec `return Opt::Some(new Node(…));` — le `new Node(...)` reste `HeapAlloc` après le pass pile (correct), puis est promu `ArenaAlloc` par le pass arène (incorrect), et l'enum retourné transporte un pointeur dans l'arène réinitialisée à la sortie de fonction → UAF chez l'appelant.

**Pourquoi c'est un risque.** Asymétrie pure entre deux passes censées partager la même classification d'échappement (le commentaire arène/escape.rs:271 affirme d'ailleurs « Same single `for_each_conditional_branch` classifier the stack pass uses, so the two never diverge » — vrai pour les formes ControlFlow, faux pour `EnumCtor`). Un fait (« le payload d'enum est détenu par pointeur et survit avec la valeur enum ») connu du pass pile est perdu par le pass arène. Atteignable par du code Axle courant (enum à payload objet retourné/stocké).

Note : si la valeur enum ne frame-échappe PAS (purement scope-locale), la promotion arène du payload serait en fait sûre (le `DropEnumPayload`, `stmt/drop_enum.rs`, ne libère que les champs `string` via `STRING_FREE`, jamais les pointeurs objet ; et l'arène par-frame couvre la durée de vie). Le bug n'apparaît que quand l'enum frame-échappe — mais c'est précisément le cas que le `FrameWalker` doit attraper et n'attrape pas.

**Correction / durcissement proposé (iso-sémantique).** Ajouter à `FrameWalker::visit_expr` (escape/arena/escape.rs) un bras `EnumCtor` strictement parallèle à `StructInit`, rattachant chaque payload au conteneur enum quand on est dans un `alloc_stack`, sinon le marquant frame-escape :
```rust
HirExprKind::EnumCtor { payload, .. } => {
    if let Some(&parent) = self.alloc_stack.last() {
        for p in payload { self.add_alloc_dep(parent, p); }
    } else {
        for p in payload { self.mark_frame(p); }
    }
}
```
Et corriger `collect_alloc_ids` n'est pas requis : le bras ci-dessus, exécuté à la visite de l'`EnumCtor`, suffit (l'enum lui-même n'est pas une alloc, donc un `EnumCtor` au top-level — retourné — prend la branche `else` → `mark_frame` sur chaque payload, ce qui les garde sur le tas). Strictement plus conservatif. Le commentaire arène/escape.rs:271 doit être resserré (il ne couvre que la famille ControlFlow).

Variante minimale encore plus sûre et plus simple à raisonner : marquer inconditionnellement `mark_frame(p)` pour chaque payload (parité exacte avec le pass pile qui garde toujours les payloads sur le tas). Légèrement moins fin (un enum scope-local perd la promotion arène de son payload), mais zéro risque et exactement iso avec le comportement pile. Recommandation : la variante `alloc_stack`-aware ci-dessus, qui préserve la promotion dans le cas scope-local sûr.

**Test manquant à ajouter** (`escape/arena/mod.rs` tests) : `test_returned_enum_ctor_object_payload_stays_heap` — un `EnumCtor` avec un `heap_node` en payload, retourné, doit rester `HeapAlloc` après `promote_arena_allocations`.

**Sévérité : S1.**

---

### F3 — Bras `RefcountInc`/`RefcountDec` du `FrameWalker` sont morts au moment où la passe s'exécute — dette/clarté — S4

**Le fait.** `escape/arena/escape.rs:357` traite `RefcountInc`/`RefcountDec` (`mark_frame(inner)`). Or ces nœuds sont insérés par `drop_insertion` / `refcount_balance` (`hir_passes/…`), qui s'exécutent **après** `run_pre_check` (où vit `promote_stack_allocations`, lequel appelle `promote_arena_allocations` dans la même invocation, escape/mod.rs:134-163). Au moment de la promotion arène, aucun `RefcountInc/Dec` n'existe encore dans le HIR. Le bras est donc inatteignable. (`ShareOwned`, lui, est produit au build HIR et existe bien — son bras est vivant et nécessaire.)

**Pourquoi c'est un risque.** Pas un bug : c'est du code défensif qui anticipe un éventuel réordonnancement de passes. Mais il induit un lecteur en erreur (« ces nœuds peuvent apparaître ici »), et le pass pile (`collector.rs`) ne les traite pas — l'asymétrie apparente invite à un « alignement » erroné. Risque faible, dette de lisibilité.

**Correction proposée (iso-sémantique).** Deux options, au choix de l'équipe : (a) supprimer les deux bras `RefcountInc/RefcountDec` du `FrameWalker` (ils sont morts) et documenter dans le `//!` que les transitions refcount n'existent pas encore à ce stade ; (b) les conserver mais ajouter un commentaire intemporel précisant qu'ils ne peuvent apparaître que si l'ordre des passes change, en garde de robustesse. Ne rien faire est également acceptable. Aucun changement de comportement dans les deux cas.

**Sévérité : S4.**

---

### F4 — `escape/arena/mod.rs` tests : `Span::dummy()` et `unreachable!`/`panic!` dans les fixtures — conforme (zone test) mais à noter — S4

**Le fait.** `escape/arena/mod.rs:117` `Span::dummy()`, `:182` `unreachable!`, etc., et `escape/tests.rs` usent `panic!`/`unwrap`. Tout est sous `#[cfg(test)]` → toléré par CONV-021/023/024/033.

**Pourquoi ce n'est pas un risque.** Conforme à la constitution (panic/unwrap/dummy autorisés en test). Mentionné uniquement pour calibrer : RAS sur cet axe.

**Sévérité : S4 (info, aucune action).**

---

## Axes audités jugés SAINS (pour éviter une « correction » destructrice)

- **Formes conditionnelles-par-valeur** : `ControlFlowRef::for_each_branch` (project.rs:164) couvre exhaustivement les cinq variantes ; `family.rs` est garde-fou anti-drift (`wildcard_enum_match_arm = deny`). Les deux walkers (`collector.rs:189`, `escape.rs:273`) routent par ce classifieur unique → pas de divergence sur cet axe. Le `Block` tail est délibérément traité au niveau bloc (collector.rs:156, escape.rs:241), pas dans `for_each_branch` — cohérent.
- **Bornes / index / null** : tous les accès tableaux/maps sont bornés (`resolve_call_fid` via `.get().and_then().get().copied()` → `None` conservatif ; `callee_retains_arg` via `.get(...).unwrap_or(true)` conservatif). Aucun `[]` brut, aucun `unwrap` en prod, aucun cast pointeur, aucun `unsafe` dans le périmètre.
- **Laundering par réassignation** : le mécanisme `reassigns` + `seal` (collector.rs) et `reassigned_into`/`reassign_aliases` + `seal_reassigns` (escape.rs) ferme correctement le trou que `OriginMap` (qui ne voit que les inits de `VariableDecl`) laisserait sur `q = p` / `q = new T()`. Testé (`reassign_laundered_heap_alloc_escapes`). Fixpoints à terminaison garantie (insertions monotones dans des ensembles finis).
- **Stdlib handles & classes à destructeur** : correctement exclus de la promotion dans les deux passes (`promoter.rs:41`, `arena/promote.rs:49-53`, `arena/mod.rs:96-104`). Testé (`class_with_destructor_stays_heap`).
- **`HeapOwned<class>` stocké dans un champ via receiver local** : `handle_assign` (escape.rs:200-229) force `mark_frame` pour un objet `HeapOwned<class>` (libéré individuellement par le dtor synthétisé via `libc::free`, incompatible arène) — distinction correcte d'avec un buffer primitif. Bonne maille.
- **`ShareOwned` / `Spawn`** : marqués dans les deux passes avec justification correcte (free du buffer source / capture trans-frame). Cohérents.
- **Couches & SSOT** : `OwnershipKind` lu depuis `axle_common` (L1), pas de littéral ABI/label/seuil dans le périmètre, messages absents (passe muette). Conforme R-01…R-08, CONV-005…009.
- **Taille fichiers** : tous ≤ 450 lignes prod (escape.rs 428, collector.rs 300). Conforme CONV-017.
- **Docs `//!`** : présentes et précises sur chaque module. Conforme CONV-030.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---|---|---|---|
| F1 | Arg tas passé `borrow`/`mut` à une `async fn` promu pile/arène → déplacé dans le frame coroutine persistant → UAF | `escape/mod.rs:113`, `axle_common/src/lang.rs:50` ; chemin `async_lowering/{mod.rs:135,frame.rs:69}` | **S1** | Ajouter un bit `callee_is_async` aux tables ; `callee_retains_arg` retourne `true` pour tout arg d'un callee async. Tests pile+arène. Corriger le commentaire de `retains_argument`. |
| F2 | Payload objet d'`EnumCtor` promu en arène (aucun bras `EnumCtor` dans `FrameWalker`) alors que le pass pile le garde tas → enum retourné porte un pointeur arène réinitialisé → UAF | `escape/arena/escape.rs:276-369` (vs `escape/collector.rs:230`) ; stockage par pointeur `aggregates/enum_ctor.rs:99` | **S1** | Ajouter le bras `EnumCtor` au `FrameWalker` (parité `StructInit` : `add_alloc_dep` sous `alloc_stack`, sinon `mark_frame`). Test arène retour-enum-payload-objet. |
| F3 | Bras `RefcountInc`/`RefcountDec` du `FrameWalker` morts au stade pré-check (nœuds insérés plus tard) | `escape/arena/escape.rs:357` | S4 | Supprimer ou documenter comme garde de robustesse. Aucun changement de comportement. |
| F4 | `Span::dummy` / `panic!` / `unwrap` dans fixtures de test | `escape/arena/mod.rs`, `escape/tests.rs` | S4 | RAS (conforme zone test). |

**Conclusion.** Le cœur de l'analyse d'échappement (laundering, fixpoints, exclusions dtor/handle, formes conditionnelles) est solide et bien testé. Deux trous d'échappement réels subsistent, tous deux S1 et tous deux des **asymétries** entre ce que le pass pile sait et ce que le pass arène (ou la classification d'ownership) en fait : (F1) le frame coroutine async ignoré côté caller, (F2) le payload d'`EnumCtor` ignoré par le `FrameWalker`. Les deux corrections sont strictement conservatives (élargissent la garde tas), donc iso-sémantiques.
