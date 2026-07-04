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

### S3-1 🟡 (leak, memory-safe) — `axle_future_cancel` d'un `Future<string>` résolu droppe le buffer
`crates/axle_runtime/src/coro/consume.rs` (`axle_future_cancel`) : ne libère le frame que pour
`TaskEntry::Coro`. Pour `TaskEntry::Done { result, .. }`, l'entrée est droppée ; `result: i64`
est une valeur — **rien ne libère un pointeur string possédé** porté par `result`. Un
`Future<string>` résolu puis **annulé** (au lieu d'`await`) fuit le buffer `[len|bytes|NUL]`
(jamais double-free : `await` et `cancel` retirent l'entrée, mutuellement exclusifs).

**Fix scopé (4 couches, CONV-001)** — le runtime ne sait pas si `result` est un pointeur possédé ;
il faut un flag stampé qui suit exactement le patron `owned_str_offsets` déjà en place :
1. **HIR** : `HirFunction.async_result_owns_string: bool` (`#[serde(default)]`) — **attention** :
   `HirFunction` est sérialisé dans `generic_body`, donc ce champ **bumpe `CURRENT_SCHEMA_VERSION`**
   et le canary `stdlib_metadata_shape_is_pinned_to_schema_version`.
2. **Sema** : stamper (async ET `return_type` peel → `String`), à côté de `main_signature`.
3. **Codegen** `concurrency/coro_create.rs` : lire le flag, l'ajouter comme 6ᵉ arg à
   `axle_coro_create(resume, frame, size, owned_str_offsets, n, result_owns_string)`.
4. **Runtime** : `CoroTask` porte le flag → à la complétion le scheduler (`insert_done`) le passe →
   `TaskEntry::Done` le stocke → `axle_future_cancel` fait `axle_string_free(result as ptr)` si set.

Effort disproportionné pour une fuite bornée memory-safe (annulation-après-résolution, rare) ; le
chemin est entièrement scopé pour une passe dédiée.
