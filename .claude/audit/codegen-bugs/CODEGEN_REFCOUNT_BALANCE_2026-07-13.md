# Codegen bugs — Équilibre inc/dec refcount (émission)

**Date:** 2026-07-13

**Lens:** L'émission de `RefcountInc` / `RefcountDec` et du drop last-strong
d'un `shared<T>` : ordre mémoire (monotonic/release + fence Acquire),
gardes overflow/underflow, invocation du dtor avant `axle_shared_free`, et
la fidélité au runtime. On vérifie aussi le point récurrent (mémoire
`refcount-shared-aliasing-sound`) : le pattern **VariableDecl-only n'est
PAS un bug** — on contrôle plutôt reassign / field-store / walk d'array.
Lecture : `hir_codegen/alloc/refcount.rs`, `alloc/array_free.rs`,
`mem/reclaim_slot.rs`, `stmt/cleanup.rs`. Consolidation seule. `file:line`
réels ; hypothèses **(à confirmer)**.

---

## Résumé

La machinerie refcount est **fidèlement transcrite** du runtime et honore
toutes les garanties mémoire : inc = `atomicrmw add monotonic` +
garde overflow `prev == u32::MAX` (refcount.rs:145-167) ; dec =
`atomicrmw sub release` + garde underflow `prev == 0` (refcount.rs:225-248)
+ prédicat last-drop `prev == 1` (sentinelle nommée `REFCOUNT_LAST_DROP`,
refcount.rs:58, 249) ; **fence `Acquire` sur la seule arête last-drop**,
*avant* le dtor et le `axle_shared_free` (refcount.rs:308-332). Le
null-skip mirroir le no-op runtime sur `Nullable<Shared<T>>`
(refcount.rs:139-140, 219-220). Le `class_id` est lu du variant HIR
(sema-stampé, CONV-001), jamais re-dérivé de `inner.ty` (refcount.rs:
176-177). Le drop last-strong est **unifié** entre `RefcountDec`
mono-objet et le walk `FreeArray` per-slot (refcount.rs:282-292 ;
array_free.rs:72-77), donc la séquence critique vit à un seul endroit — pas
de drift entre les deux.

Aucun déséquilibre inc/dec, aucun double-free trouvé sur les chemins
reassign / field-store / walk. Les réserves sont périphériques : la
**pureté de `inner`** supposée sans garde, et les appels de dtor
**non pollés** (un destructeur qui lèverait serait avalé).

Comptes : **0 S1**, **0 S2**, **3 S3**, **1 S4**. Garanties mémoire :
toutes honorées (voir §Garanties).

---

## Findings

### [S3 — à confirmer] refcount.rs:90-99, 178-187 — `refcount_inc`/`dec` lower `inner` via `lower_expr` sans garantie de pureté → double-évaluation possible
`refcount_inc` / `refcount_dec` font `cg.lower_expr(inner)` puis
`expect_pointer` (refcount.rs:95-96, 183-184), incrémentent/décrémentent,
et **retournent la valeur lowered** (`Ok(val)`) pour rester transparents.
Si sema stampe un jour un `RefcountInc`/`Dec` dont `inner` est une
expression à effet de bord (un appel `foo()` rendant `shared<T>`), le
`lower_expr` **ré-exécute** cet effet : l'inc/dec porterait sur le second
appel, et le premier resterait sans balance → déséquilibre + double effet.
Aujourd'hui sema stampe ces nœuds sur des **places** (lecture de local /
champ), donc pas atteignable ; mais aucune garde ne matérialise
l'hypothèse « `inner` est un pointeur déjà matérialisé, pur ».

**FIX** : documenter/asserter que `inner` d'un `RefcountInc`/`Dec` est une
place pure (Local/Param/Field), ou passer le `PointerValue` déjà en main
plutôt qu'une `HirExpr` re-lowerée. `emit_refcount_inc_ptr` /
`emit_refcount_dec_with_drop` (raw-pointeur) sont déjà la bonne forme —
n'exposer que celle-là aux sites internes. **(à confirmer)** que sema ne
stampe jamais sur un appel.

### [S3 — à confirmer] refcount.rs:319-329 ; array_free.rs:176-193 ; cleanup.rs:56-73 — les appels de dtor last-drop ne sont pas pollés : un destructeur qui lève est avalé
Sur l'arête last-drop, `emit_refcount_dec_with_drop` appelle
`<class>::__dtor(ptr)` via `cg.ir().call` (refcount.rs:325-327) **sans**
poll d'exception, puis enchaîne `axle_shared_free`. Idem `emit_dtor_then_free`
(array_free.rs:182-186) et `lower_stack_dtor` (cleanup.rs:67-71). Si un
destructeur pose l'exception thread-local et retourne, codegen poursuit le
`free` et continue le flot — l'exception est **avalée** (ou pire, observée
plus tard par un poll incohérent après que la mémoire a été libérée). Le
walk `FreeArray` per-slot amplifie : un dtor levant à la slot k laisserait
les slots k+1..len non traités **et** le buffer libéré, avec une exception
pendante.

Dépend de si sema **interdit** les destructeurs levant (`drop()` non
`throws`). Si oui, inerte. Si un `drop()` peut lever, c'est un trou.

**FIX** : confirmer **(à confirmer)** que les destructeurs sont non-levant
en sema ; sinon poller après l'appel de dtor, ou rejeter un `drop()`
levant à la déclaration.

### [S3] refcount.rs:145-167 — la garde overflow abort *après* que l'`atomicrmw add` a déjà wrappé le compteur
`atomicrmw add` renvoie la valeur **pré-incrément** ; la garde teste
`prev == u32::MAX` (refcount.rs:156-159) et abort *ensuite*. Mais l'add a
déjà écrit `u32::MAX + 1 = 0` dans le header avant l'abort. Sur un objet
partagé multi-thread, un autre thread peut observer `strong == 0` dans la
fenêtre entre le wrap et l'abort, et déclencher son propre underflow-abort
ou un last-drop concurrent. Inatteignable en pratique (4 milliards de
handles vivants épuiseraient la mémoire bien avant) et **identique au
runtime** — noté pour complétude, pas actionnable. La garde est post-hoc
par nécessité (l'`atomicrmw` est atomique, on ne peut pré-tester sans CAS).

**FIX** : aucun (parité runtime ; le wrap transitoire est théorique). Si
un jour on veut la rigueur, passer à une boucle CAS `fetch_update`.

### [S4] refcount.rs:257-262 — le prédécesseur φ du last-drop relu via `insert_block()` : correct mais implicite
`emit_dec_is_last` relit le bloc courant par `insert_block()` (refcount.rs:
258-261) pour le donner comme prédécesseur φ, parce que la garde underflow
a splitté le do-path. Correct et commenté (lignes 256-257), mais l'exactitude
dépend du fait que `emit_runtime_guard` laisse le builder dans la
continuation `ok`. Un refactor du guard qui ne repositionnerait pas le
builder casserait silencieusement le φ (prédécesseur faux → IR invalide).
Fragilité de couplage, pas un bug.

**FIX** : aucun requis ; un commentaire liant `emit_runtime_guard`'s
post-condition au `insert_block()` suffirait.

---

## Garanties mémoire (vérifiées honorées)

```
✔ Inc : atomicrmw add monotonic (= Relaxed runtime), overflow-abort   refcount.rs:145-167
✔ Dec : atomicrmw sub release (= Release runtime), underflow-abort     refcount.rs:225-248
✔ Last-drop : fence Acquire AVANT dtor+free, sur cette seule arête     refcount.rs:308-318
✔ Dtor avant axle_shared_free (le free ne lance pas le dtor user)      refcount.rs:319-332
✔ Header à user_ptr - SHARED_HEADER_SIZE, offset unique                refcount.rs:66-84
✔ class_id lu du variant HIR (CONV-001), pas re-dérivé                 refcount.rs:176-177
✔ Drop unifié mono-objet / FreeArray per-slot (pas de drift)           refcount.rs:282-292
```

## Réserves confirmées saines (mémoire refcount-shared-aliasing-sound)

- **VariableDecl-only** : le pattern relevé en audit récurrent (inc au
  `VariableDecl`, dec au scope-exit) est **sain** — codegen ne fait que
  transcrire les `RefcountInc`/`Dec` que `refcount_balance` (sema) stampe.
- **Reassign** : `arr = otherArr` invalide le heap-ptr cache (assign.rs:
  268) ; la balance de l'ancienne valeur est un `Drop*`/`ReclaimSlot`
  sema distinct, pas la responsabilité de refcount.rs. Pas de double-dec.
- **Field-store** : le walk `FreeArray` `RefcountDec` per-slot
  (array_free.rs:72-77) dec chaque co-propriétaire non-null une fois via
  l'émetteur unifié — pas de double-dec sur les capacités non écrites
  (null-skip, array_free.rs:269-273).

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix |
|---|-----|------|----------|-----|
| S3-001 | 🟡 (à confirmer) | refcount.rs:95, 183 | `inner` re-lowered sans garantie de pureté → double-éval si stamp sur un appel | n'exposer que la forme raw-pointeur ; asserter place pure |
| S3-002 | 🟡 (à confirmer) | refcount.rs:325 ; array_free.rs:182 ; cleanup.rs:67 | appels de dtor non pollés → destructeur levant avalé | confirmer dtors non-levant, sinon poller |
| S3-003 | 🟡 | refcount.rs:156 | overflow-abort post-wrap (parité runtime, théorique) | aucun / CAS |
| S4-001 | 🔵 | refcount.rs:258 | prédécesseur φ via `insert_block()`, couplé au guard | commentaire de couplage |

**Verdict de la passe : APPROVED.** L'équilibre inc/dec, les ordres
mémoire, la fence Acquire et l'unification du drop sont **corrects et
fidèles au runtime** ; aucun déséquilibre ni double-free trouvé, et le
pattern VariableDecl-only est reconfirmé sain. Les deux réserves S3
(pureté de `inner`, dtors non pollés) sont conditionnelles à des garanties
sema — à trancher, pas des bugs observés.
