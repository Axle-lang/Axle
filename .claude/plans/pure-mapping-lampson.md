# Plan — Consolidation mémoire : fermeture des trous résiduels (S2-04, S1-02b, S1-06)

## Contexte (réconcilié avec le code au 2026-06-14)

L'audit `AXLE_MEMORY_AUDIT.md` est périmé à ~90 % : `Tier`, defer-frames, refcount let-alias,
toutes les variantes HIR de cleanup, runtime `mutex_destroy`/`arena_mark`/header 16 B, pipeline
`Vec<Box<dyn HirCheck>>` à DAG — déjà en place. Après re-lecture ciblée du code (3 sondes), le
travail réel se réduit à **trois** changements. S1-02c reste **explicitement exclu**.

**Vérification du code effectuée.** Les trois bugs sont **réels et toujours présents**. Corrections
de dérive par rapport à la rédaction initiale (numéros de ligne + un raisonnement Item 1 + l'état de
départ Item 3) intégrées ci-dessous.

---

## Item 1 — S2-04 : `TryResources` / `Synchronized` ne purgent pas leurs locals (faux positifs ownership)

**Fichier :** `crates/axle_sema/src/hir_checks/ownership/flow/walk/stmt.rs`
(arm `TryResources` **l.146-151**, arm `Synchronized` **l.152-157** — corrige le « ~150/~156 » initial)

**Problème confirmé :** contrairement aux arms `If` (l.40-57) et `TryCatch`/`finally` (l.119-145) qui
font `collect_block_locals` + `forget_local_keys` sur chaque branche, ces deux arms walkent leur body
dans le `state` partagé **sans** purge. Un local consommé/droppé reste `LiveOwned` après le construct
→ faux `E0501`/`E0502`, aggravé par le smear inter-itérations en boucle.

**Subtilité critique confirmée (réfute le fix naïf) :** `HirResourceDecl`
(`axle_hir/src/stmt/payloads.rs:244-252`) porte `pub local: LocalId`, et l'arm ne walke que
`r.init` — jamais `r.local`. Donc `collect_block_locals(&tr.body, …)` **ne voit pas** les locals de
ressource ; il faut les ajouter explicitement depuis `tr.resources[*].local`.

**Correction de la rédaction initiale :** le commentaire de tête (l.100-116, **pas** 115-120) ne
« ment » pas — il dit honnêtement « resources stay live for the body ». Il décrit l'état *avant* fix.
Après fix, mettre à jour la puce `TryResources`/`Synchronized` pour énoncer que les locals de
ressource + de body sont **oubliés à la sortie du construct** (les consommations n'y fuient plus),
en restant timeless (CONV-031/035).

**Fix (helpers existants : `collect_block_locals` sig. `(&HirBlock, &mut Vec<u32>)`,
`forget_local_keys` sig. `(&[u32])`) :**
```rust
HirStmtKind::TryResources(tr) => {
    for r in &tr.resources { walk_expr(t, &r.init, state); }
    walk_block(t, &tr.body, state);
    let mut locals: Vec<u32> = tr.resources.iter().map(|r| r.local.0).collect();
    collect_block_locals(&tr.body, &mut locals);
    state.forget_local_keys(&locals);
}
HirStmtKind::Synchronized(s) => {
    if let Some(lock) = &s.lock { walk_expr(t, lock, state); }
    walk_block(t, &s.body, state);
    let mut body_locals: Vec<u32> = Vec::new();
    collect_block_locals(&s.body, &mut body_locals);
    state.forget_local_keys(&body_locals);
}
```

---

## Item 2 — S1-02b : rebind `q = p` d'un `Shared<T>` non équilibré (leak + double-free)

**Fichier :** `crates/axle_sema/src/hir_passes/refcount_balance.rs` (114 l. au total)

**Reachability confirmée.** `q = p` (deux `HeapShared`) est accepté par sema ; aucun rejet de type.

**Problème confirmé :** `Walker::rewrite_stmt` (**l.79-99**) ne traite que `HirStmtKind::VariableDecl`
(`let q = p`, l.84-96 : émet `mk_inc_stmt` quand `decl.ty` et la source résolue sont `HeapShared`).
**Aucune** branche `Expression(Assign)`. `drop_insertion` enregistre pourtant un `RefcountDec` de
scope-exit par binding `HeapShared`. Après `q = p` : l'ancien objet de `q` perd un référent sans dec
(leak) ; `q` et `p` décrémentent tous deux le nouvel objet en sortie de scope (double-free).

**Correction de pointeur :** le commentaire « each alias is a distinct refcount slot tracked by
refcount_balance » est à `drop_insertion/handle_stmt.rs:197-200` (pas 42-44). Pas de modif requise —
ce fix le rend simplement vrai aussi pour l'Assign.

**Helpers présents dans le fichier :** `fresh_id` (l.51-53), `lookup_type` (l.55-60),
`mk_inc_stmt` (l.62-75 — calcule `class_id = local_ty.peel_class_id()` puis émet
`HirExprKind::RefcountInc { class_id, inner }`), `resolve_shared_source` (l.108-114 — `Local` |
`Cast` récursif). **`mk_dec_stmt` est absent** de ce fichier (il n'existe que dans
`drop_insertion/emit_dec.rs`, qui dispatche array/StackDtor/Weak — **à ne pas réutiliser**).

**Fix :** ajouter dans `rewrite_stmt`, **avant** `walk_stmt_rewrite`, une branche `Expression(Assign)`
restreinte à `target = HirLValue::Local(dst)` de type `HeapShared` **et** `value` résolu par
`resolve_shared_source` vers un `Local`/`Cast` de type `HeapShared` (via `lookup_type`). Émettre :
```rust
out.push(self.mk_inc_stmt(src, src_ty.clone(), stmt.span)); // inc du NOUVEAU référent d'abord
out.push(self.mk_dec_stmt(dst, dst_ty.clone(), stmt.span)); // puis dec de l'ANCIEN (gère q = q)
```
Ajouter un `mk_dec_stmt` local minimal — **miroir exact** de `mk_inc_stmt` mais émettant
`HirExprKind::RefcountDec { class_id, inner }` (forme confirmée par `emit_dec.rs:124-134`).
L'ordre inc-avant-dec garantit que le compte ne passe pas transitoirement à 0 quand `rhs` aliase
`lvalue`.

**Restrictions de périmètre (ne pas élargir) :** uniquement `HirLValue::Local` (Field/Index/Deref
passent déjà par un `RefcountInc` au site de store) ; uniquement rhs résolu par
`resolve_shared_source` (un `SharedAlloc` frais démarre à 1, aucun inc — comme la branche
VariableDecl le raisonne déjà).

---

## Item 3 — S1-06 : registre de locks runtime auto-nettoyant (croissance non bornée)

**Fichier :** `crates/axle_runtime/src/mutex.rs` (runtime seul — compilateur intouché)

**État de départ réel (corrige la rédaction initiale).** Le fichier a **déjà** : `axle_mutex_destroy`
qui `map.remove(&key)` (l.204-219), le `debug_assert!` cap 64Ki (l.123-126), la section `//!`
« Lifetime of registry entries » (l.28-34), le test `destroy_removes_registry_entry` (l.306-317). La
structure courante est `static KEYS: OnceLock<Mutex<HashMap<usize, Arc<PerKey>>>>` (l.76) avec
`struct PerKey { raw: RawMutex, owner_tid: AtomicU64, reentries: AtomicU32 }` (l.54-74).

**Le bug est néanmoins réel.** `HirStmtKind::MutexDestroy` n'est **construit par aucune passe** (grep :
défini en `stmt/mod.rs:210`, énuméré dans les analyses, lowered par `codegen/.../stmt/cleanup.rs` —
**jamais émis**). Le doc-comment de `axle_mutex_destroy` (l.192-196) prétend « Codegen emits this at
the end of the lock's owning scope » : **c'est faux**. Donc le chemin destroy est mort et `KEYS`
croît linéairement pour tout programme long-running qui mint des moniteurs frais. Le fix remplace la
dépendance-à-destroy par une **auto-éviction par compteur de liveness**.

**Fix — éviction par compteur de liveness (concurrence-correct) :**
```rust
struct Entry { state: Arc<PerKey>, refs: u64 } // refs = (locks) - (unlocks) de la clé, muté SOUS le verrou map seul
static KEYS: OnceLock<Mutex<HashMap<usize, Entry>>> = ...;
```
- `axle_mutex_lock` : sous verrou map, `or_insert(Entry { state: Arc::new(PerKey::new()), refs: 0 })`,
  `entry.refs += 1`, cloner `entry.state` ; puis fast-path réentrant / contention `raw` inchangés sur
  le clone.
- `axle_mutex_unlock` : cloner `entry.state` sous verrou map (raise inchangé si clé absente) ;
  owner-check ; `reentries.fetch_sub` ; si `prev == 1` → `owner = 0` + `raw.unlock()`. **Ensuite,
  section verrou-map séparée** (après `raw.unlock`, pour ne jamais tenir le verrou map à travers
  `raw.unlock` → pas d'inversion d'ordre) : `entry.refs -= 1; if entry.refs == 0 { map.remove(&key) }`.

Décrémenter `refs` à **chaque** unlock (pas seulement le final) : un cycle lock/unlock réentrant
s'équilibre (lock×2 → refs 2, unlock×2 → refs 0, évincé seulement après le dernier).

**Correction de la race éviction-pendant-attente (le point dur, validé) :** un waiter B a déjà fait
`refs += 1` sous le verrou map pendant *son* acquire (avant de se parker sur `raw`) et garde son clone
`Arc<PerKey>` toute la durée. Quand A (unlock final) `raw.unlock()` réveille B puis décrémente,
`refs ≥ 1` (contribution de B) → entrée **non retirée** → B set son owner sur le **même** `PerKey`.
Aucune fenêtre où un thread C `or_insert` un `PerKey` neuf pendant que B utilise l'ancien. Les clones
`Arc` en vol maintiennent `PerKey` vivant au-delà d'un `map.remove` (pas d'UAF). Coût : zéro prise de
verrou map supplémentaire (déjà 2 : lock + unlock).

**Détails (CONV-031 timeless) :**
- Réécrire le message du `debug_assert!` 64Ki (l.123-126) : la borne vient désormais du **fan-out de
  locks vivants concurrents**, pas d'un `axle_mutex_destroy` manquant.
- Réécrire la section `//!` « Lifetime of registry entries » (l.28-34) : registre borné par le fan-out
  de locks vivants, pas par le total d'adresses jamais vues.
- Réécrire le doc-comment de `axle_mutex_destroy` (l.192-196) qui ment (« Codegen emits this… ») :
  fonction conservée pour l'ABI, idempotente, retire défensivement l'entrée ; son corps adapte
  `map.get(&key)` → `&Entry` (lecture `entry.state.owner_tid` pour le `debug_assert!` destroy-while-held).
  **Ne pas** la retirer : l'enlever toucherait ABI + dispatcher codegen → hors périmètre « runtime only ».

**Tests :**
- **À réécrire** : `destroy_removes_registry_entry` (l.306-317) → `lock_then_unlock_self_evicts_entry`.
  L'assertion actuelle `registry_len() == 1` après lock+unlock casse sous auto-éviction ; asserter
  l'éviction : lock → `len == 1`, unlock → `len == 0`.
- **Inchangés (régression-guards)** : `lock_unlock_increment_counters` (l.278-288, ne lit que
  `locks_count`/`unlocks_count`, **non affecté**), `reentrant_from_same_thread_does_not_deadlock`,
  `distinct_pointers_are_independent`, `second_thread_blocks_until_owner_releases` (c'est exactement la
  race analysée), `destroy_on_unknown_key_is_noop`.
- **À ajouter (CONV-032/033)** : `test_mutex_lock_unlock_evicts_registry_to_empty`,
  `test_mutex_held_lock_keeps_entry`, `test_mutex_reentrant_evicts_only_after_final_unlock`,
  `test_mutex_fresh_address_loop_stays_bounded` (100K adresses distinctes lock+unlock →
  `registry_len() == 0`, ne trippe jamais le cap 64Ki), `test_mutex_double_unlock_raises` (cas erreur).

---

## Hors périmètre (exclus avec justification)

- **S1-02c (RefcountInc au passage d'argument)** — **EXCLU**. `drop_insertion/mod.rs` est explicite :
  les params ne sont **pas** nettoyés, le callee *emprunte* (modèle callee-borrows). Un inc au site
  d'appel serait un **leak**, pas un fix. L'inc réel se fait au point d'échappement (store / spawn),
  mécanisme distinct déjà en place.
- **Refactos S3/S4** (split `heap.rs`, regroupement `hir_passes`, doc `for_opt_level`) — `heap.rs`
  sous le plafond 450, arbo déjà restructurée différemment de l'audit, valeur cosmétique.
- **MutexDestroy / arena_mark plumbing** — déjà câblé end-to-end ; intouché (sauf l'adaptation
  `&Entry` du corps de `axle_mutex_destroy`).

---

## Conventions

CONV-021 (zéro `.unwrap()` prod ; ok tests), CONV-023 (`debug_assert!` toléré, pas de panic family),
CONV-017 (≤450 l. ; les 3 fichiers restent dessous, tests non comptés), CONV-024 (spans réels —
réutiliser `stmt.span`), CONV-031/035 (commentaires + doc timeless), CONV-034 (samples = vérité).
Helpers réutilisés : `collect_block_locals`, `forget_local_keys`, `resolve_shared_source`,
`lookup_type`, `mk_inc_stmt`, `fresh_id`, `peel_class_id`.

## Vérification (end-to-end)

```bash
cargo build -p axle_runtime                    # staticlib à jour avant l'intégration
cargo test -p axle_runtime mutex               # Item 3 : registre réécrit + nouveaux
cargo test -p axle_sema --test invariants      # Item 1 : invariants ownership flow
cargo test -p axle_sema                         # Items 1+2 : pas de régression E0501/E0502
cargo test --workspace                          # samples end-to-end (CONV-034)
cargo clippy --workspace -- -D warnings && cargo fmt --check
for s in tools/check_*.sh; do bash "$s"; done   # suite complète des watchdogs
```

Nouveaux samples :
- `tests/samples/compile_pass/memory/edge_shared_reassign_balances.axle` (Item 2) :
  `let a = new shared Cell(1); let b = new shared Cell(2); a = b;` + lectures + `return 0` — un dec
  doublé/manquant abort (idéalement valgrind clean).
- `tests/samples/compile_pass/memory/edge_resource_in_loop_no_false_consume.axle` (Item 1, garde
  négative) : `synchronized`/`try(r = …)` **dans une boucle** qui consomme un local de body/ressource
  et le relit à l'itération suivante → doit **ne pas** faux-positiver E0501/E0502.

## Ordre d'implémentation suggéré

1. Item 1 (isolé, 1 fichier sema + 1 sample) → `cargo test -p axle_sema`.
2. Item 2 (1 fichier sema + `mk_dec_stmt` + 1 sample) → `cargo test -p axle_sema` + intégration.
3. Item 3 (1 fichier runtime + tests) → `cargo build -p axle_runtime` puis `cargo test -p axle_runtime`.
4. Suite complète + watchdogs + fmt/clippy.
