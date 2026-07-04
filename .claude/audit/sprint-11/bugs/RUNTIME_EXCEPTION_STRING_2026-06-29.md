# Bugs — Runtime exception/string/FFI — reliquat

Fixed items removed. Living état : `.claude/roadmap/remaining.md` §0.05.

## Résolu par vérification

**S2-2 (UAF cross-thread) — NON-ISSUE (2026-07-04).** La garantie escape est présente et
inconditionnelle : `hir_passes/escape/arena/escape.rs:263` `HirStmtKind::Throw(t) =>
self.mark_frame(&t.value)` marque tout objet thrown comme échappant la frame (interdit la
promotion arène) ET `escape/collector.rs:166` `mark_if_heap(&t.value)` interdit la promotion
stack. Un objet thrown reste donc au tier **heap** (jamais arène/stack), process-wide, qui
survit au teardown du worker. Le `Send`/`ptr` du runtime est donc sound — sa justification
(« l'objet heap est independently owned et survit ») tient par construction. Aucun correctif.

## Ouvert

### S3-1 🟡 (leak) — `axle_future_cancel` d'un `Future<string>` résolu droppe le buffer
`crates/axle_runtime/src/coro/consume.rs` (`axle_future_cancel`) : ne libère le frame que pour
`TaskEntry::Coro`. Pour `TaskEntry::Done { result, .. }`, l'entrée est droppée ; `result: i64`
est une valeur — **rien ne libère un pointeur string possédé** porté par `result`. Un
`Future<string>` résolu puis **annulé** (au lieu d'`await`) fuit le buffer `[len|bytes|NUL]`
(memory-safe, jamais double-free).

**Fix** : traiter `Done` à l'annulation comme le consommateur `await` le ferait pour le tier
string — mais le runtime ne sait pas si `result` est un pointeur possédé → besoin d'un
descripteur d'ownership **codegen** (note de contrat, fix codegen-side).
