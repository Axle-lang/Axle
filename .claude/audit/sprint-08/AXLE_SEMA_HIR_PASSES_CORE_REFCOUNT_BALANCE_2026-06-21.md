# Audit sprint-08 — `axle_sema::hir_passes` (cœur + `refcount_balance`) — sûreté de l'appariement inc/dec

**Thématique** : équilibre des comptes de références (inc/dec appariés), ordre global des passes, descente dans les blocs-valeur, double-free / leak.
**Sévérité dominante** : S2 (un trou d'appariement inc/dec réel mais sur un chemin étroit — `Weak<T>` / `Nullable<Shared<T>>` aliasé — pouvant dégénérer en double-décrément mémoire S1 selon l'atteignabilité).
**Risque de régression d'une correction** : moyen — toute modification de `refcount_balance` doit rester exactement appariée avec `drop_insertion` ; les deux passes sont jumelles et la moindre asymétrie corrompt le compte. Les corrections proposées ci-dessous sont iso-sémantiques (elles ajoutent l'inc manquant là où `drop_insertion` ajoute déjà le dec, ou cantonnent le dec là où l'inc existe — aucun changement de comportement observable sur le corpus actuel, qui n'exerce pas le chemin trouvé).

Périmètre lu intégralement : `hir_passes/mod.rs`, `hir_passes/pipeline.rs`, `hir_passes/refcount_balance.rs`, et — pour valider l'appariement — `hir_passes/drop_insertion/{mod.rs, handle_stmt.rs, walker_ops.rs}`, `axle_hir/src/visitor/rewrite.rs`, `axle_hir/src/expr/predicates.rs`, `axle_hir/src/ty/peel.rs`, `hir_builder/pipeline/checks_run.rs` + `orchestrate.rs`, `hir_checks/ownership/flow/*`.

Le contrat fondateur est respecté partout dans ce périmètre : `refcount_balance` ne dérive aucun fait du shape pour codegen ; il *stampe* des nœuds `RefcountInc`/`RefcountDec` que codegen transcrit ensuite. L'ordre global `ownership → refcount_balance → drop_insertion` est encodé en `requires` et vérifié par `assert_topological` (debug). La descente dans les blocs-valeur (`match` arm body, `Block` expr) est couverte symétriquement par les deux passes via `rewrite_value_blocks` / `rewrite_value_blocks_in_stmt`. C'est sain et bien conçu.

---

## Finding 1 — `refcount_balance` n'incrémente QUE `HeapShared(_)` strict ; `drop_insertion` décrémente AUSSI `HeapWeak` et `Nullable<HeapShared>` → un alias `let w2 = w1` (Weak) ou `let r2 = r` (Nullable<Shared>) produit un dec sans inc apparié → double-décrément

### Le fait

Côté **inc** (`refcount_balance.rs`), les deux seuls sites qui posent un `RefcountInc` exigent un type *exactement* `HeapShared` :

```rust
// refcount_balance.rs:194-201  (let q = p)
if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
    if matches!(decl.ty, HirType::HeapShared(_)) {        // <-- HeapShared STRICT
        if let Some(init) = &decl.init {
            if let Some(src) = self.aliased_shared_source(init) { ... out.push(inc); }
```

```rust
// refcount_balance.rs:212-220  (q = p)
if let HirExprKind::Assign(a) = &e.kind {
    if let HirLValue::Local(dst) = a.target {
        if let Some(dst_ty) = self.lookup_type(dst).cloned() {
            if matches!(dst_ty, HirType::HeapShared(_)) {  // <-- HeapShared STRICT
                if let Some(src) = self.aliased_shared_source(&a.value) { ... }
```

De plus, `aliased_shared_source` (lignes 153-176) n'accepte une feuille `Local` que si `lookup_type(id) == Some(HeapShared(_))`, et une projection que si `src.ty == HeapShared(_)`. Donc aucun `RefcountInc` n'est jamais émis pour un binding `Weak<T>` (`HeapWeak`) ni pour un `Nullable<Shared<T>>`.

Côté **dec** (`drop_insertion/handle_stmt.rs:172-198`), le critère est strictement plus large :

```rust
let is_shared_like = matches!(decl.ty, HirType::HeapShared(_) | HirType::HeapWeak(_))
    || matches!(&decl.ty, HirType::Nullable(i) if matches!(i.as_ref(), HirType::HeapShared(_)));
if is_shared_like || is_heap_array(&decl.ty) {
    let collapse_eligible = is_heap_array(&decl.ty);   // <-- shared/weak NON éligibles au collapse
    ...
    if !is_alias { ... self.register_cleanup(decl.local); }   // chaque alias garde SON dec
}
```

`drop_insertion` émet donc un `WeakDec` pour *chaque* binding `HeapWeak` et un `RefcountDec` null-safe pour *chaque* `Nullable<HeapShared>`, sans aucune fusion d'alias (le collapse n'est ouvert qu'aux tableaux). Le commentaire en regard (handle_stmt.rs:179-180) affirme pourtant que ces alias sont « tracked by `transforms::refcount_balance` » — ce qui est **faux** pour `HeapWeak` et `Nullable<HeapShared>` : `refcount_balance` ne les voit pas.

L'aliasing par simple lecture est bien le modèle retenu : dans `hir_checks/ownership/flow/walk/expr.rs:29-31`, lire un `Local` ne consomme jamais le binding (`check_readable`, pas de transition `Consumed`). Donc `let w2 = w1;` laisse `w1` vivant : `drop_insertion` enregistrera `w1` ET `w2` pour un `WeakDec`. `collect_moved_out` (drop_insertion/mod.rs) ne marque `w1` *moved_out* que s'il est passé à un appel / stocké dans un champ / spawné — un simple `let w2 = w1` n'en fait rien.

Atteignabilité : aucun `compile_fail` n'interdit l'aliasing d'un `Weak`, et `tests/samples/compile_pass/memory/weak_upgrade_after_drop_null.axle` montre un `fn makeWeak() : Weak<Cell>` qui fait circuler des `Weak` dans des bindings et un return. Un `let w2 : Weak<Cell> = w1;` non-échappant typecheck (même type, lecture pure non-consommante).

### Pourquoi c'est un risque ou un bug

Le runtime maintient un compteur faible réel et **détecte** le sous-dépassement : `axle_runtime/src/refcount.rs:97` — `"release_weak: weak count was already 0 — double-free on {:p}"`. Pour `let w2 = w1` (Weak, non échappant) :

- compte faible initial après `downgrade` = 1 ;
- `WeakDec(w2)` → 0 ;
- `WeakDec(w1)` → sous-dépassement → en debug : abort (la garde tripwire) ; en release : `wrapping_sub` vers `u32::MAX` (refcount.rs:101) → le bloc n'est *jamais* libéré → fuite permanente, OU, pire, libération prématurée selon l'entrelacement strong/weak.

Pour `Nullable<Shared<T>>` aliasé (`let r2 = r;` où `r` provient d'un `Weak::upgrade` vivant), c'est un **double `RefcountDec` fort** : compte fort 1 → 0 (dtor + `axle_shared_free`) → second dec sur mémoire libérée = **double-free / use-after-free franc (S1)**.

C'est exactement la classe de bug que `refcount_balance` existe pour empêcher (cf. son `//!` ligne 4-12 : « deux bindings indépendamment nettoyés … faisant chuter le compte de 1 à -1 et double-libérant »). Le trou est que la passe a été écrite pour `HeapShared` strict alors que sa jumelle `drop_insertion` couvre trois types.

### Correction / durcissement proposé (iso-sémantique)

Aligner exactement le critère d'inc de `refcount_balance` sur le critère de dec de `drop_insertion`. Deux mécanismes selon le type :

1. `Nullable<HeapShared>` aliasé → émettre un `RefcountInc` null-safe (le même nœud `RefcountInc` ; codegen l'émet déjà sous garde de nullité côté dec — vérifier que `RefcountInc` honore la nullité, sinon réutiliser la forme null-safe). L'opérande est la feuille `Nullable<Shared>` aliasée.
2. `HeapWeak` aliasé → il n'existe **aucun** `WeakInc` dans le HIR aujourd'hui (seul `WeakDec` existe, dispatcher.rs:114). Deux options iso-sémantiques :
   - (préférée, minimale) **fermer le trou côté dec** : rendre `HeapWeak` *collapse-éligible* dans `drop_insertion` comme les tableaux (un `let w2 = w1` partage le même bloc faible → un seul `WeakDec`), via une résolution d'origine sur la feuille locale. Le modèle « un alias = un slot » n'a de sens que quand un inc le compense ; faute d'inc faible, l'alias faible doit fusionner son dec.
   - (symétrique) introduire un `HirExprKind::WeakInc` + son émetteur codegen (`axle_weak_increment` existe-t-il ? sinon l'ajouter au runtime), puis l'émettre ici. Plus lourd, change la surface HIR — à réserver si l'aliasing faible doit rester « un slot par alias ».

Quelle que soit l'option, **mettre à jour le commentaire handle_stmt.rs:179-180** qui ment (« tracked by refcount_balance ») et étendre `aliased_shared_source` / les deux gardes `matches!(…, HeapShared(_))` pour traiter `Nullable<HeapShared>`. Ajouter deux invariants dans `crates/axle_sema/tests/invariants.rs` (jumeaux de `test_shared_alias_balances_inc_and_dec`) : un pour l'alias `Weak`, un pour l'alias `Nullable<Shared>`, asservissant inc_count == dec_count - 1 (ou dec_count == 1 si l'on choisit le collapse).

### Sévérité

**S2** (logique/mémoire) sur le chemin général, escaladant en **S1** (double-free franc) pour le sous-cas `Nullable<Shared>` aliasé. À traiter en priorité.

---

## Finding 2 — Le commentaire de `drop_insertion` affirme une garantie que le périmètre ne tient pas (« tracked by refcount_balance »)

### Le fait

`drop_insertion/handle_stmt.rs:177-181` :

```rust
// A `Shared<T>` binding is the opposite — each alias is a distinct
// refcount slot tracked by `transforms::refcount_balance`, so
// every alias keeps its own scope-exit dec.
let collapse_eligible = is_heap_array(&decl.ty);
```

Le bloc `is_shared_like` qui précède inclut `HeapWeak` et `Nullable<HeapShared>`, mais le commentaire ne parle que de `Shared<T>`. Un lecteur (humain ou agent) conclut que les trois types sont équilibrés par `refcount_balance`, ce qui est faux (Finding 1).

### Pourquoi c'est un risque

CONV-029/030 : un commentaire doit énoncer le *pourquoi* exact et l'invariant réel. Ici il documente une garantie inexistante pour deux des trois types couverts, masquant précisément le trou du Finding 1. C'est le genre de commentaire qui fait passer une revue à tort.

### Correction proposée (iso-sémantique)

Une fois le Finding 1 corrigé, réécrire le commentaire pour énumérer exactement les trois types et le mécanisme d'équilibrage *réel* de chacun (`RefcountInc` apparié pour `HeapShared` et `Nullable<HeapShared>` ; collapse-de-dec ou `WeakInc` pour `HeapWeak`). Description intemporelle, sans marqueur de process.

### Sévérité

**S3** (convention / documentation trompeuse) — mais directement adjacent au S2 ; à corriger dans le même commit.

---

## Finding 3 — `refcount_balance::run` ignore silencieusement les fonctions `Destructor`, comme `drop_insertion`, mais sans la moindre note d'appariement croisé

### Le fait

`refcount_balance.rs:75-77` et `drop_insertion/mod.rs:162-164` sautent tous deux les `HirFunctionKind::Destructor`. C'est cohérent (un dtor ne doit pas décrémenter `this`). Mais rien dans `refcount_balance` ne *justifie* le skip côté inc : son `//!` n'en parle pas, et le skip n'est valide *que parce que* `drop_insertion` saute les mêmes fonctions. Si l'un des deux skips était retiré dans un futur refactor, l'appariement se romprait silencieusement.

### Pourquoi c'est un risque

C'est un invariant inter-passes implicite et non testé. Le périmètre est sain aujourd'hui (les deux sautent), mais la fragilité est réelle : ces deux passes DOIVENT sauter exactement le même ensemble de fonctions, sinon inc et dec divergent sur les dtors.

### Correction proposée (iso-sémantique)

Aucun changement de comportement. Deux durcissements légers :
1. Ajouter une phrase au `//!` de `refcount_balance` : « saute les `Destructor` pour rester apparié au skip identique de `drop_insertion` (un dtor ne décrémente pas `this`) ».
2. Optionnel : factoriser le prédicat « fonction éligible au refcount balancing » dans un seul helper partagé (`hir_passes/mod.rs`, à côté de `record_binding_write` / `next_local_id`) consommé par les deux passes, pour que le skip ne puisse plus diverger.

### Sévérité

**S4** (info / durcissement anti-dérive).

---

## Finding 4 — Réassignation `q = p` : la fuite de l'ancien référent quand le RHS n'est PAS un alias pur est correcte mais asymétrique et non testée

### Le fait

`refcount_balance.rs:212-224` : sur `q = p`, le `dec(ancien q)` n'est émis QUE si `aliased_shared_source(&a.value)` retourne `Some`. Donc pour `q = SharedAlloc` (RHS = allocation fraîche, source non pure → `None`), aucun `dec(ancien q)` n'est posé. L'ancien référent de `q` fuit (documenté ligne 28-33 comme analogue à la réassignation tableau/enum, memory-safe). Côté `drop_insertion`, `q` garde son unique dec de fin de portée (le RHS frais démarre à 1) — pas de double-free. C'est sain.

Mais ce comportement (fuite intentionnelle sur overwrite-sans-drop) n'a **aucun test unitaire** dans `refcount_balance.rs` (les trois tests couvrent : alias local, alias champ, alloc fraîche en `let` — aucun sur la *réassignation*). CONV-033 exige happy path + cas limite par unité ; la branche réassignation (la plus subtile, avec son ordre inc-avant-dec anti-self-assign) n'est pas exercée du tout.

### Pourquoi c'est un risque

Le code le plus délicat de la passe (inc-avant-dec pour que `q = q` ne libère pas transitoirement, ligne 217-219) est non testé. Une régression future (inversion de l'ordre push, oubli du dec) passerait verte. Latent, pas un bug actif.

### Correction proposée (iso-sémantique)

Ajouter dans le `mod tests` de `refcount_balance.rs` :
- `test_reassign_shared_alias_emits_inc_then_dec` : `q = p` (deux `Shared` vivants) produit exactement un `RefcountInc` (sur `p`) suivi d'un `RefcountDec` (sur `q`), dans cet ordre.
- `test_reassign_self_emits_inc_before_dec` : `q = q` produit inc puis dec (jamais dec puis inc) — verrouille la garantie anti-self-assign-transient-free.
- `test_reassign_fresh_alloc_emits_no_balance` : `q = SharedAlloc` ne produit ni inc ni dec (l'ancien référent fuit, par conception).

### Sévérité

**S3** (lacune de tests sur une mécanique mémoire critique).

---

## Finding 5 — `next_local_id` (mod.rs) sature au plafond `u32` sans diagnostic ; `refcount_balance` n'en dépend pas mais `drop_insertion` jumelle si

### Le fait

`hir_passes/mod.rs:70-76` : `next_local_id` calcule `max + 1` avec `saturating_add(1)`. Au plafond (`u32::MAX`), il *réutilise* `u32::MAX` au lieu de croître — silencieusement. `refcount_balance` n'en mint pas (il ne crée que des nœuds, pas de locals), donc ce périmètre cœur est indemne ; mais `drop_insertion` (la passe jumelle qui suit immédiatement) s'en sert pour hoister des temps de retour, et une collision de `LocalId` y corromprait un GEP / une alloca.

### Pourquoi c'est un risque

Inatteignable en pratique (4 milliards de locals dans une fonction), donc le commentaire le qualifie honnêtement de « unreachable for real programs ». Mais la saturation *silencieuse* viole l'esprit CONV-021/023 : un invariant supposé (« il reste de la place ») non vérifié. Au lieu de réutiliser un id existant (corruption potentielle), un `.expect("LocalId space exhausted")` documenterait l'invariant et transformerait l'impossible en panique tracée plutôt qu'en miscompile.

### Correction proposée (iso-sémantique)

Remplacer `.map_or(0, |m| m.saturating_add(1))` par une forme qui, à `u32::MAX`, `.expect("LocalId u32 space exhausted")` (l'invariant EST le message, CONV-022) plutôt que de réutiliser le max. Aucun changement observable pour tout programme réel ; supprime un canal de corruption silencieuse au plafond. Helper partagé donc à corriger une fois.

### Sévérité

**S4** (durcissement d'un invariant non vérifié ; inatteignable en pratique).

---

## Ce qui est SAIN (calibrage — ne pas « corriger »)

- **Ordre des passes** (`checks_run.rs`) : `ownership → refcount_balance → drop_insertion` encodé en `requires` + `assert_topological` (debug). `refcount_balance` après ownership (forme de binding user-visible), avant drop_insertion (decs appariés). Correct et auto-vérifié.
- **`refresh_ids`** (refcount_balance.rs:54-68) : ré-stampe des `HirNodeId` frais sur l'opérande cloné de l'inc, en recursant *exactement* sur la chaîne que `resolve_pure_shared_source` accepte (Local/Cast/Field/SafeField/Index/Deref). Pas de collision d'id. Sain.
- **`aliased_shared_source` + `is_read_only_expr`** : la garde de pureté (refcount_balance.rs:161) interdit de re-évaluer une chaîne portant un effet (`Call`) pour l'inc ; `is_read_only_expr` (predicates.rs:98) est conservateur et exhaustif (lint `wildcard_enum_match_arm = deny`). Re-lire `arr[i]` / `obj.f` / `*p` pour l'inc est une charge pure — pas de double-effet. Sain (dans la limite du Finding 1 sur le *type* couvert).
- **Symétrie de descente blocs-valeur** : `refcount_balance::rewrite_block` (walk + `rewrite_value_blocks` sur le tail) et `rewrite_stmt` (`rewrite_value_blocks_in_stmt` + `walk_stmt_rewrite`) couvrent le même ensemble que `drop_insertion`. Une seule descente par bloc (pas de double-inc). Vérifié contre `axle_hir/src/visitor/rewrite.rs`. Sain.
- **Ordre inc-avant-dec sur réassignation** (refcount_balance.rs:217-219) : empêche un self-assign `q = q` de chuter le compte à 0 transitoirement. Correct (bien que non testé — Finding 4).
- **`peel_class_id`** (peel.rs) : exhaustif, peels Nullable/Heap*/Borrow/ArenaRef vers le bon `TypeId`. L'inc et le dec utilisent le même class_id → le bon dtor. Sain.
- **Skip des `Destructor`** : cohérent entre les deux passes (Finding 3 = durcissement, pas bug).
- **`emit_loop_exit_decs` / fall-through suppression** : sur `break`/`continue`, `drop_insertion` émet les decs des bindings de la portée-boucle ; `finalize_block_tail` supprime le fall-through après un terminateur → un seul dec par chemin. L'inc d'alias (posé une fois au `let`) reste apparié par itération. Vérifié sur `test_break_emits_cleanup_for_shared_binding`. Sain.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 1 | Inc limité à `HeapShared` strict ; dec couvre aussi `HeapWeak` + `Nullable<HeapShared>` → alias `Weak`/`Nullable<Shared>` = dec sans inc → double-décrément (double-free pour Nullable<Shared>) | `refcount_balance.rs:194-220`, `aliased_shared_source:153-176` vs `drop_insertion/handle_stmt.rs:172-198` | **S2→S1** | Aligner le critère d'inc sur celui de dec : `RefcountInc` null-safe pour `Nullable<Shared>` ; collapse-de-dec (ou `WeakInc`) pour `Weak`. + 2 invariants. |
| 2 | Commentaire « tracked by refcount_balance » faux pour Weak/Nullable<Shared> | `drop_insertion/handle_stmt.rs:179-180` | **S3** | Réécrire le commentaire après correction du #1 (intemporel, exact). |
| 3 | Skip `Destructor` apparié mais non justifié/non factorisé | `refcount_balance.rs:75-77` vs `drop_insertion/mod.rs:162-164` | **S4** | Note `//!` + helper partagé du prédicat d'éligibilité. |
| 4 | Branche réassignation `q = p` (inc-avant-dec, fuite-sur-overwrite) non testée | `refcount_balance.rs:212-224` (tests:257-403) | **S3** | 3 tests : alias-reassign, self-assign, fresh-alloc-reassign. |
| 5 | `next_local_id` sature au plafond u32 sans diagnostic (réutilise l'id) | `hir_passes/mod.rs:70-76` | **S4** | `.expect("LocalId u32 space exhausted")` au plafond (invariant = message). |

Le finding 1 est le seul à enjeu mémoire direct ; les autres sont durcissement/dette/test. La correction du 1 doit impérativement embarquer la mise à jour du commentaire (2) et les invariants jumeaux pour rester apparié à `drop_insertion`.
