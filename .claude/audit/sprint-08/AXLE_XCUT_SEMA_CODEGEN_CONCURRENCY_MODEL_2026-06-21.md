# Audit transversal — Modèle d'exécution (Task/Future, spawn vs async) : sema stampe, codegen lit

**Thématique** : cohérence du contrat « sema décide, codegen transcrit » (CONV-001/002) sur
l'axe concurrence — `spawn` (monde thread, `Task<T>`) vs `async`/`await` (monde coroutine,
`Future<T>`). Périmètre : `axle_sema/src/hir_passes/async_lowering/*`,
`axle_sema/src/hir_builder/expr/dispatch/{concurrency,calls/task_methods}.rs`,
`axle_sema/src/hir_checks/{async_check,double_await}.rs`,
`axle_sema/src/hir_analyses/may_throw.rs`, `axle_codegen/src/hir_codegen/concurrency/*`,
avec lecture croisée du runtime (`axle_runtime/src/{coro,thread}.rs`) pour calibrer la sûreté.

**Sévérité dominante** : S3 (l'architecture concurrence est saine ; pas de fuite mémoire ni
de décision de modèle prise en codegen). Quelques bras `_` qui masquent un invariant et un
échec silencieux à durcir.

**Risque de régression des corrections proposées** : très faible — toutes iso-sémantiques
(remplacement de bras `_` masquants par des bras nommés exhaustifs renvoyant un
`internal_err`, et d'un `if let … {}` muet par un `internal_err`). Aucune ne change un chemin
de compilation valide.

---

## Calibrage : ce qui est SAIN (à ne PAS « corriger »)

Avant les findings, je documente honnêtement ce que j'ai vérifié et qui tient, pour éviter
toute correction destructrice :

1. **Le choix de runtime EST stampé par sema, lu par codegen (CONV-001 respecté).**
   `HirAwait.runtime: AwaitRuntime` est posé par sema :
   - `await` keyword → `AwaitRuntime::Coro`
     (`hir_builder/expr/dispatch/concurrency.rs:37`),
   - `.join()` sur `Task<T>` → `AwaitRuntime::Thread`
     (`calls/task_methods.rs:48`),
   - la ré-entrée du segmenteur dérive le runtime du type du slot pend
     (`async_lowering/segments.rs:216-219`) — c'est une **passe sema**, donc une décision
     sema, pas codegen.
   Codegen lit le champ sans réinspecter le type (`concurrency/await_op.rs:43-46`,
   commentaire explicite « codegen never re-inspects the future type — CONV-001 »).
   C'est exactement le contrat. Ne pas toucher.

2. **Le handle `i64` est correctement typé et unifié au niveau runtime.**
   `Task<T>` et `Future<T>` partagent un registre unique `tasks()` (`thread.rs` / `coro`).
   `axle_future_is_done` (`coro/mod.rs:133`) gère `TaskEntry::Thread` ET `TaskEntry::Coro` —
   donc la garde de ré-entrée du segmenteur (`FutureIsDone` sur un slot pend qui peut être un
   `Task<T>`, quand un `async fn` await un `spawn`) interroge le bon état. L'`i64` est l'ABI
   handle uniforme, déclaré partout via `axle_common::abi::symbol::*` (aucun littéral inline).
   Pas de handle mal typé.

3. **`.timeout()` inline dans un `async fn` est délibéré, pas un bug.**
   Le segmenteur ne splitte QUE sur `Await` (`segments.rs:407`), pas sur `AwaitTimeout`. Au
   premier regard cela ressemble à un trou (le `axle_future_wait_for` re-drive la boucle de
   façon ré-entrante depuis un resume). Mais `compile_pass/concurrency/async_timeout_then_await.axle`
   documente et exerce ce chemin end-to-end : « inline timeout -> frame-promoted result ». Le
   scheduler tolère le drive imbriqué (`RESUMING`/`PARK_DEP`, `coro/types.rs:71`). C'est un
   choix de conception couvert par un sample. **Ne pas « réparer » en forçant la
   segmentation** — cela casserait le sample et changerait la sémantique.

4. **Pas de fuite / double-free sur les allocations du modèle.**
   - Frame coroutine alloué par `axle_spawn_args_alloc`, libéré par `axle_coro_await` ; les
     champs owned-string sont **nullés à la création** (`coro_create.rs:55-65`, commentaire :
     « frame_pool recycles frames, so a stale pointer here would be double-freed ») et le
     descripteur d'offsets statique pilote la libération runtime.
   - Args struct du spawn : alloué côté site, libéré dans le thunk avant `return`
     (`thunk.rs:100-109`) ; cas zéro-arg = `(null, size 0)`, `axle_raw_free` no-op.
   - Box composite : `box_composite_result` ↔ `unbox_composite_result` symétriques, même
     `size_of`. La taille est passée comme `IntValue` (constante `ptrtoint(gep null,1)`) et
     non extraite tôt — commentaire `spawn.rs:243-251` qui explique pourquoi (éviter un free
     de taille 1 corruptant la freelist). C'est correct et soigné.

5. **Linéarité one-shot des futures (E0510) branch-aware et correcte.**
   `double_await.rs` intersecte les ensembles awaited aux jointures (if/match/ternary),
   gère le no-`else` (fall-through = snapshot). Couverture de tests solide.

6. **Exhaustivité may_throw sur await/join/timeout.** `may_throw.rs:211-216` taint
   `Await`/`AwaitTimeout` ; le throw d'un thread spawné est capturé et re-stashé au join
   (`thread.rs:170`). Le poll post-appel est bien émis (`await_op.rs:63`).

---

## Findings

### F-01 — Bras `_` masquant dans le mapping (type de handle → runtime) du segmenteur (S3)

**Le fait.** `async_lowering/segments.rs:216-219`, dans `emit_suspension` (chemin de
ré-entrée d'une suspension) :

```rust
let (result_ty, runtime) = match &handle_ty {
    HirType::Future(t) => ((**t).clone(), AwaitRuntime::Coro),
    HirType::Task(t)   => ((**t).clone(), AwaitRuntime::Thread),
    _ => (HirType::Unit, AwaitRuntime::Coro),
};
```

`handle_ty = fut.ty` (le type de l'expression future suspendue). Par construction (la
suspension vient d'un `await`/`.join()` normalisé), `handle_ty` est TOUJOURS `Future<_>` ou
`Task<_>`. Le bras `_` est donc « impossible » — mais s'il est atteint (drift normalize ↔
segmenter, ou un futur variant de type-future), il fabrique silencieusement un await de
résultat `Unit` runtime `Coro` sur un handle qui n'en est pas un : à l'exécution
`axle_coro_await` sur un handle non-coro, valeur tronquée/UB, **sans diagnostic**.

**Pourquoi c'est un risque.** C'est précisément la classe de drift que CONV-001/CONV-003
veut interdire : un omission silencieuse au lieu d'une erreur. Le `_` transforme un invariant
violé en miscompile muet.

**Correction (iso-sémantique).** Le segmenteur n'a pas de retour `Result` ici, mais le
champ `runtime` est déjà du type stampé ; rendre l'invariant explicite. Deux options
iso-sémantiques : (a) si la fonction peut renvoyer `Result`, remplacer le bras par un
`internal_err(msg::async_pend_not_future_handle(&handle_ty))` propagé ; (b) à défaut,
documenter l'invariant et conserver le défaut courant comme `.expect`-équivalent en posant un
`debug_assert!(matches!(handle_ty, HirType::Future(_) | HirType::Task(_)), …)` juste avant le
match, de sorte que les builds debug crashent à la violation et que le commentaire porte
l'invariant. La sémantique des programmes valides est inchangée (les deux seuls bras réels
restent identiques). **Sévérité : S3.**

---

### F-02 — Échec silencieux dans `FrameLayout::add_pend_slot` si le type-frame est absent (S3)

**Le fait.** `async_lowering/frame.rs:44-55` :

```rust
let idx = self.next_index;
self.next_index += 1;
if let Some((_, HirTypeDef::Struct { fields, .. })) =
    program.types.get_mut(self.type_id.0 as usize)
{
    fields.push(HirField { name: async_pend_field_name(idx), ty: handle_ty, span });
}
idx
```

`next_index` est incrémenté **inconditionnellement**, mais le champ n'est poussé que si le
type-frame est présent ET est un `Struct`. Si le `get_mut` échoue (ou le def n'est pas un
`Struct`), la fonction renvoie un `idx` pour un champ qui **n'existe pas** dans la struct.
Codegen (`coro_create.rs` / `segments.rs`) émettra ensuite un `struct_gep` / `field_read` sur
cet index → GEP hors-bornes silencieux.

**Pourquoi c'est un risque.** `self.type_id` vient d'être créé par `push_type` dans
`build_for`, donc en pratique l'invariant tient. Mais le code représente un **état illégal**
(index alloué sans champ) sans le signaler. Si une refonte future change l'ordre des passes
ou recycle des `TypeId`, c'est un GEP corrupteur sans diagnostic.

**Correction (iso-sémantique).** Faire échouer bruyamment au lieu de continuer : soit
remonter un `Result` et renvoyer `internal_err(msg::async_frame_type_missing(self.type_id))`
sur le `else`, soit `.expect("async frame TypeId must resolve to its freshly-pushed Struct —
async_lowering invariant")` (CONV-022 : le message EST l'invariant). N'incrémenter
`next_index` qu'après le `push` réussi. Aucun programme valide ne change de comportement.
**Sévérité : S3.**

---

### F-03 — `into_dispatch` se termine par `chain.unwrap_or_else(…)` : invariant non porté (S4)

**Le fait.** `async_lowering/segments.rs:331` :

```rust
chain.unwrap_or_else(|| HirStmt::new(HirStmtKind::Return(None), span))
```

`chain` est `None` seulement si **tous** les arms sont vides — impossible : `build_machine`
pousse toujours un `done` + `Return` dans le dernier arm avant `into_dispatch`
(`segments.rs:54-56`). Le `unwrap_or_else` fabrique donc un fallback jamais atteint dont rien
ne documente pourquoi il est inatteignable.

**Pourquoi c'est un risque.** Faible : le fallback est un `return;` sémantiquement neutre.
Mais il masque le raisonnement (« le dernier arm n'est jamais vide »), ce qui rend une
régression future indétectable (un refactor qui viderait le dernier arm produirait une
machine qui ne fait que `return` au lieu de crasher/diagnostiquer).

**Correction (iso-sémantique).** Conserver le `unwrap_or_else` mais ajouter un commentaire
d'intention portant l'invariant (« le dernier arm porte toujours le DONE-store + Return, donc
`chain` est `Some` ; le défaut n'est qu'un garde-fou de type-checker »), OU le promouvoir en
`.expect("dispatch chain non-empty: build_machine always seeds the final arm")`. Pas de
changement de comportement. **Sévérité : S4.**

---

### F-04 — `spawn` d'une fonction non-async renvoyant `Future<T>`/`Task<T>` : `internal_err` au lieu d'E0xxx amont (S3)

**Le fait.** `spawn_expr` (`concurrency/spawn.rs:63-66`) pèle un seul niveau :
`Task<T>|Future<T> → T`. Si la cible du `spawn` est une fonction **non-async** dont le type
de retour est lui-même `Future<U>` (ou `Task<U>`), alors `inner.ty = Task<Future<U>>`, pelé
en `Future<U>`. Ce `result_ty = Future<U>` est passé à `widen_value_to_i64`
(`thunk.rs:201`), dont le match n'a **aucun bras** `HirType::Future`/`HirType::Task` →
chute sur `(Some(_v), _other) => internal_err(msg::spawn_widen_value_unmatched(…))`.
Idem côté await : `narrow_i64_to_hir_type` n'a pas de bras `Future`/`Task` → `other =>
unsupported(…)`.

**Pourquoi c'est un risque.** C'est exactement l'application end-to-end de CONV-001 décrite
par `check_unsupported_in_codegen.sh` : toute feature non supportée doit être rejetée en sema
par un E0xxx, jamais surgir en `Unsupported`/`internal_err` côté codegen. Ici un programme
parfaitement typé (`fn makeFut(): Future<i32> { … }` puis `spawn makeFut()`) atteint codegen
et y produit une erreur interne plutôt qu'un diagnostic clair à la source. Cas de bord, mais
représentable et silencieux jusqu'au backend.

**Correction (iso-sémantique).** En sema, dans `dispatch/concurrency.rs::spawn`, après le
calcul de `inner.ty`, rejeter le cas où l'`inner` (le résultat à transporter sur le handle)
est lui-même un `Future`/`Task` avec un E0xxx dédié (« spawn of a future-returning call is
not supported — await it first, or spawn the inner work »). Cela ne change aucun programme
qui compile aujourd'hui (ceux-ci échouent déjà, juste plus tard et moins lisiblement) et
referme le trou `Unsupported`-en-codegen. **Sévérité : S3.**

---

### F-05 — Doublon de la logique « peel Future/Task → inner » entre sema et codegen (S4)

**Le fait.** Le motif « `match ty { Task(t)|Future(t) => *t, t => t }` » apparaît à
plusieurs endroits :
- `concurrency/spawn.rs:63-66` (codegen, pèle pour `widen`),
- `async_lowering/segments.rs:216-219` (sema, pèle + choisit le runtime),
- `calls/task_methods.rs` et `dispatch/concurrency.rs` (sema, pèle au typage de
  `await`/`.join()`/`.timeout()`).

Le « unwrap du type interne d'un handle » est une opération de modèle répétée. Côté sema
c'est légitime (sema décide). Côté codegen (`spawn.rs:63`) c'est un *peel* de type stampé, à
la limite acceptable (lecture, pas re-dérivation de fait sémantique) — mais c'est une
connaissance du modèle (« un handle enveloppe son inner ») dupliquée.

**Pourquoi c'est un risque.** Faible (S4). La duplication est petite et chaque site lit un
champ stampé. Mais si la représentation des handles évolue (p.ex. un 3ᵉ monde), ces sites
divergent.

**Correction (iso-sémantique).** Exposer un accesseur unique sur `HirType` dans `axle_hir`,
p.ex. `HirType::handle_inner(&self) -> Option<&HirType>` (Some pour `Task`/`Future`), et
router les sites de lecture dessus. Pur refactor, aucun changement de comportement. À ne
faire que si un 3ᵉ site apparaît — sinon, laisser tel quel. **Sévérité : S4.**

---

### F-06 — Lacunes de tests unitaires ciblées sur le pont thread↔coro (S3, dette de test)

**Le fait.** La couverture est bonne globalement (samples e2e + tests unitaires
async_lowering / async_check / double_await). Manquent des tests unitaires sur des invariants
du *pont* entre les deux mondes, précisément les zones des findings ci-dessus :

1. Aucun test unitaire n'exerce `emit_suspension` avec un slot pend **`Task<T>`** (un `async
   fn` qui `await spawn f()` — un `await` keyword sur un `Task` est rejeté E0719, mais la
   ré-entrée d'un `.join()` segmenté produit bien un slot `Task` runtime `Thread`). Le mapping
   `Task → AwaitRuntime::Thread` du segmenteur (F-01) n'est pas couvert en isolation.
2. `widen_value_to_i64` / `narrow_i64_to_hir_type` n'ont pas de test unitaire de **symétrie**
   (chaque type que l'un gère, l'autre doit le gérer — c'est un invariant écrit en commentaire
   `thunk.rs:199-200` mais non testé).
3. Pas de `compile_fail` pour F-04 (`spawn` d'un appel renvoyant `Future`).

**Pourquoi c'est un risque.** Ce sont les invariants de drift sema↔codegen les plus coûteux
(miscompile muet). CONV-033 exige happy-path + ≥1 cas d'erreur par unité.

**Correction (iso-sémantique).** Ajouter :
- un test `async_lowering` : `async fn` segmentant un `.join()` (slot pend `Task`), asserter
  que le `HirAwait` ré-entrée porte `AwaitRuntime::Thread` ;
- (si F-04 corrigé) un `compile_fail/concurrency/spawn_future_returning.axle` ;
- un commentaire de test croisé documentant l'invariant de symétrie widen/narrow (idéalement
  un test paramétré listant les types et vérifiant que chaque côté accepte le même ensemble).
**Sévérité : S3 (dette de test).**

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité |
|---|---------|---------------|-----|----------|
| F-01 | Bras `_` masquant dans le mapping handle-type → runtime du segmenteur (miscompile muet si drift) | `axle_sema/src/hir_passes/async_lowering/segments.rs:216-219` | CONV-001/003, sûreté exécution | **S3** |
| F-02 | `add_pend_slot` incrémente l'index même si le champ n'est pas poussé (GEP hors-bornes silencieux possible) | `axle_sema/src/hir_passes/async_lowering/frame.rs:44-55` | État illégal représentable, échec silencieux | **S3** |
| F-04 | `spawn` d'un appel renvoyant `Future`/`Task` → `internal_err`/`Unsupported` en codegen au lieu d'E0xxx amont | `axle_codegen/src/hir_codegen/concurrency/{spawn.rs:63,thunk.rs:201,await_op.rs:279}` | CONV-001 (unsupported-en-codegen) | **S3** |
| F-06 | Tests manquants sur le pont thread↔coro (mapping Task→Thread, symétrie widen/narrow, F-04) | `async_lowering/*`, `concurrency/{thunk,await_op}.rs` | CONV-033, anti-drift | **S3** |
| F-03 | `into_dispatch` finit par `unwrap_or_else` dont l'inatteignabilité n'est pas portée | `axle_sema/src/hir_passes/async_lowering/segments.rs:331` | Invariant non documenté | **S4** |
| F-05 | Logique « peel handle → inner » dupliquée (sema + codegen) | `spawn.rs:63`, `segments.rs:216`, `task_methods.rs`, `dispatch/concurrency.rs` | Duplication / SSOT modèle | **S4** |

**Conclusion.** Sur l'axe assigné — le modèle d'exécution est-il stampé par sema et seulement
lu par codegen ? — **le contrat est respecté** : `AwaitRuntime` est décidé en sema, lu en
codegen ; aucun handle mal typé (le registre runtime unifie Task/Future) ; aucune décision de
modèle prise en codegen. Les six findings sont des durcissements anti-drift (S3/S4), pas des
bugs actifs : aucun ne casse un programme qui compile aujourd'hui, et aucune correction
proposée n'est observable sur le corpus existant. La priorité est F-01/F-02/F-04 (fermer les
chemins silencieux) et F-06 (verrouiller les invariants du pont par des tests).
