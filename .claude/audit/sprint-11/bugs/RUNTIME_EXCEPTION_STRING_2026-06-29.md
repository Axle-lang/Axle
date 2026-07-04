# Bugs — Runtime exception/string/FFI — reliquat

Fixed items removed. Living état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert

### S2-2 🟠 (UAF potentiel, à confirmer) — re-throw cross-thread d'une exception heap par ptr brut
`crates/axle_runtime/src/thread.rs` (`axle_thread_await`) et `coro/consume.rs` (`try_consume`),
branche `native_message == None` : `__axle_throw(exc.ptr, exc.class_id)` re-lance l'objet
thrown par **pointeur brut**. `StashedException::ptr` est justifié `Send` par « l'objet heap
est independently owned et survit à la fenêtre throw→catch ». Le doute : pour un `TaskEntry::Thread`,
l'objet a été alloué **sur le worker** ; si l'analyse d'échappement sema peut router un
`throw new MyError(...)` vers le tier **arène** (parce qu'il ne s'échappe pas intra-fonction),
alors `exc.ptr` **dangle** au teardown de l'arène du worker → UAF au re-throw du joiner.

**Dépend de la garantie escape sema** : un objet thrown est-il toujours promu heap/shared
(jamais arène) ? Si oui → note de contrat ; sinon → S1 UAF. À trancher `@architect`/escape.
Fix (si confirmé) : forcer le tier shared (refcount process-wide) pour tout type apparaissant
dans un `throw` atteignable depuis `spawn`/`async`, ou snapshot/promotion au point de capture.

### S3-1 🟡 (leak) — `axle_future_cancel` d'un `Future<string>` résolu droppe le buffer
`crates/axle_runtime/src/coro/consume.rs` (`axle_future_cancel`) : ne libère le frame que pour
`TaskEntry::Coro`. Pour `TaskEntry::Done { result, .. }`, l'entrée est droppée ; `result: i64`
est une valeur — **rien ne libère un pointeur string possédé** porté par `result`. Un
`Future<string>` résolu puis **annulé** (au lieu d'`await`) fuit le buffer `[len|bytes|NUL]`
(memory-safe, jamais double-free).

**Fix** : traiter `Done` à l'annulation comme le consommateur `await` le ferait pour le tier
string — mais le runtime ne sait pas si `result` est un pointeur possédé → besoin d'un
descripteur d'ownership **codegen** (note de contrat, fix codegen-side).
