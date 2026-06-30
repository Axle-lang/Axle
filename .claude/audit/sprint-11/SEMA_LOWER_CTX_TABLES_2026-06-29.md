# Sema — LowerCtx, Tables & Statement Lowering Audit

**Date:** 2026-06-29

**Scope:**
- `crates/axle_sema/src/hir_builder/ctx/` — `lower_ctx.rs` (691 L), `function_ctx.rs` (115 L), `snapshot.rs` (154 L), `callable.rs` (102 L), `mod.rs` (27 L)
- `crates/axle_sema/src/hir_builder/tables.rs` (532 L)
- `crates/axle_sema/src/hir_builder/stmt/` — `mod.rs` (257 L), `block.rs` (160 L), `if_stmt.rs` (91 L), `loops.rs` (397 L), `exceptions.rs` (373 L), `misc.rs` (262 L), `var_decl.rs` (319 L), `return_stmt.rs` (71 L)

Cross-referenced: `pipeline/orchestrate.rs` (freeze ordering), `passes/preregister_ids.rs`, CONVENTIONS.md (CONV-010/011/013/014/016/017/021..027/031/035).

---

## Résumé

| Severity | Count |
|---|---|
| **S1** (crash / memory / miscompile) | 0 |
| **S2** (logic / architecture) | 2 |
| **S3** (convention / debt / oversized) | 7 |
| **S4** (naming / idiom) | 5 |

**Verdict global:** the lowering layer is **defensively sound** — zero `.unwrap()` / `panic!` / `Span::dummy()` in production, every fallible operand path emits a typed diagnostic instead of deferring to a codegen `internal_err`, the freeze/write-once discipline holds at runtime, and the scope-frame push/pop balance is pinned by tests at every guarded site. No S1. The findings are about **encapsulation drift** (LowerCtx accreting cross-cutting field clusters → god-object trend), a **doc-vs-reality contract gap** on `IdTable`, **duplicated local-binding boilerplate** across the statement lowerers, and two near-cap files that warrant a pre-emptive split.

---

## Findings

### [S2] — `LowerCtx` is trending toward a god-object: three orthogonal field clusters

**Fichier:ligne:** `ctx/lower_ctx.rs:31-126` (struct definition, 19 fields)

**Problème:** `LowerCtx` carries 19 fields spanning at least five unrelated concerns:
1. Per-program build state — `program`, `errors`, `naming`, `stdlib_meta`, `next_hir_node_id` (genuine carrier core).
2. Compilation-mode flags — `is_stdlib_module`, `inline_trivial`, `require_main`, `strict_error_model` (4 bare `bool`s).
3. SIMD target — `simd_capabilities`.
4. Generic-instantiation cluster — `generic_instances`, `class_param_bounds`, `trait_impl_self`, `instantiate_depth` (4 fields that move and mutate together, only touched by `stdlib_class::instantiate`).
5. Cross-crate resolution cluster — `current_crate`, `dep_aliases`, `exports` (3 fields, empty on the single-crate path, mutated only by `enter_crate` / `resolve_crate_item`).

Clusters 4 and 5 are cohesive sub-states that travel together through several calls — exactly the CONV-014 trigger for a named param-object (`XxxState` / `XxxPlan`). Cluster 2 is four positionally-ambiguous booleans on the same struct (CONV-015 risk when constructed/read together).

**Pourquoi:** the carrier is the right home for the *core* state, and methods on it are correct per CONV-010 — that is not the issue. The issue is that every new feature (generics, multi-crate, LSP flags) bolts another field onto one struct, so `new()` is a 21-line flat initialiser (`ctx/lower_ctx.rs:129-151`), the per-program/per-function split documented at the top is the *only* grouping, and a reader cannot tell which fields are live on the single-crate path. Left unchecked this is how a carrier becomes unreviewable.

**Correction proposée:** extract three sub-structs, each `Default`-constructible so `LowerCtx::new()` shrinks to `..Default` per cluster:
- `struct GenericInstState { instances, param_bounds, trait_impl_self, depth }` — owns the monomorphisation cache; instantiate code already forms a unit.
- `struct CrateResolution { current: CrateId, dep_aliases, exports }` — already empty-on-single-crate, makes that explicit.
- `struct LowerFlags { is_stdlib_module, inline_trivial, require_main, strict_error_model }` — groups the mode booleans behind named accessors.

This drops `LowerCtx` to ~9 fields and is the enabler for the `lower_ctx.rs` split (see oversized-files §). CONV-014, CONV-010.

---

### [S2] — `IdTable` doc claims "read-only after the pre-pass" but nested-fn lowering mutates it

**Fichier:ligne:** `tables.rs:42-47` + `tables.rs:76-88` (doc) vs `stmt/mod.rs:165` (`nested.naming.ids.insert_function(...)`)

**Problème:** the `IdTable` doc states *"Filled exactly once by `passes::preregister_ids` and treated as read-only afterwards… They never grow once the pre-pass returns."* That is **factually false**: `lower_nested_function` (`stmt/mod.rs:152-174`) inserts a fresh `name → FunctionId` into `functions_by_name` during **body lowering**, long after `preregister_ids` returned. The runtime is not unsound — `freeze()` is only called at `orchestrate.rs:141`, *after* `lower_all_crates()` (`orchestrate.rs:140`), so the insert lands before the freeze flag flips and no `assert_unfrozen` trips (à confirmer: verified the call order in `orchestrate.rs`, not the multi-crate interleaving). But the contract a maintainer reads is wrong, and CONV-027 ("write-once, frozen between passes") is in practice "write-during-the-whole-of-phase-1", a weaker guarantee than the prose advertises.

Secondary correctness wrinkle: the nested insert uses `insert_function`, **not** `try_insert_function`, so a nested `fn` silently overwrites a same-named top-level function in `functions_by_name`, making bare-name resolution **order-dependent** within a crate (documented at `stmt/mod.rs:162-164`, but it is a real soundness footgun for resolution, not just a style note).

**Pourquoi:** a doc that lies about an invariant is worse than no doc (CONV-035). A future optimisation that trusts "read-only after pre-pass" (e.g. caching a resolved view, or freezing earlier) would break exactly on nested functions, with no test catching it because the corpus may not exercise nested-fn shadowing of a top-level name.

**Correction proposée:** (a) reword the `IdTable` doc to "filled by `preregister_ids` and by nested-function lowering; frozen by `freeze()` at the end of phase 1" — describe the real lifecycle (CONV-035/031). (b) Consider routing the nested insert through `try_insert_function` and emitting a diagnostic on collision rather than silently overwriting, or document why last-wins is safe for the corpus. CONV-027, CONV-035.

---

### [S3] — Duplicated "allocate LocalId + push HirLocal slot + declare in scope" boilerplate

**Fichier:ligne:** `stmt/exceptions.rs:167-191` (`lower_catch`), `stmt/exceptions.rs:201-223` (`lower_resource`), `stmt/var_decl.rs:83-105` (`check`)

**Problème:** three sites repeat the same three-step dance:
```
let local = ctx.alloc_local_id();
ctx.fn_ctx.current_locals.push(HirLocal { id: local, name, ty, span, ..Default::default() });
ctx.fn_ctx.scope.declare(name, Symbol { kind: SymbolKind::Local(local), ty, mutability });
```
`lower_resource` and `lower_catch` are near-identical (only the `with_scope` wrapping and the mutability differ); `var_decl` adds `static_buf_count` + range binding on top of the same skeleton. The `Symbol { kind: SymbolKind::Local(id), ty, mutability }` construction is itself repeated a fourth time in `loops.rs:294-301` (`declare_iter_binding`, which deliberately omits the `current_locals` push — see note below).

**Pourquoi:** the rule "a backing-storage local needs an alloca slot AND a scope binding" lives in three places. A future change to `HirLocal` (a new analysis field, a slot-class stamp) or to how a binding is declared must be applied N times, and a missed site is a silent "name resolves but has no alloca" bug — exactly the failure mode the comments at `exceptions.rs:174-178` and `var_decl.rs:96` warn about.

**Correction proposée:** add a carrier method `LowerCtx::declare_storage_local(&mut self, name: &str, ty: HirType, mutability: Mutability, span: Span) -> LocalId` that does alloc + `current_locals.push` + `scope.declare`, returning the id. `lower_catch` / `lower_resource` become one call each; `var_decl` calls it then stamps `static_buf_count` / range on the just-pushed `HirLocal`. This is a method (CONV-010): the subject *is* the carrier's own `fn_ctx` state. Keep `declare_iter_binding` separate (it intentionally has no slot) or add a sibling `declare_phi_local` that only does alloc + `scope.declare`. CONV-010, G-1.

---

### [S3] — Six near-identical `local.X.get().or_else(base.X.get())` lookup methods

**Fichier:ligne:** `tables.rs:231-237, 247-253, 257-263, 267-273, 277-283` (+ `contains_type_id` 288-290, `is_name_taken` 300-315)

**Problème:** `lookup_function`, `lookup_type`, `lookup_import`, `lookup_global`, `lookup_module_alias` each spell out the identical two-view probe `self.local.<map>.get(k).or_else(|| self.base.<map>.get(k))`. The `try_insert_function` / `try_insert_type` pair (`tables.rs:186-192, 205-213`) likewise duplicate the `local.contains_key || base.contains_key` "taken?" probe.

**Pourquoi:** the "probe local then base" policy is the core invariant of the two-view table, scattered across six methods. If the resolution order ever changes (e.g. a shadowing rule), it must be edited in six places — and a missed one is a silent resolution divergence between, say, types and functions.

**Correction proposée:** a private generic `fn probe<'a, V>(&'a self, sel: impl Fn(&'a NameMaps) -> Option<&'a V>) -> Option<&'a V>` that applies `sel` to `local` then `base`; each public lookup becomes `self.probe(|m| m.functions_by_name.get(name))`. The "taken?" pair gets `fn is_taken(&self, sel: impl Fn(&NameMaps) -> bool) -> bool`. Collapses the policy to one site. CONV-010 (method on the table). Low risk — pure mechanical extraction, tests at `tables.rs:451-531` pin the freeze behaviour.

---

### [S3] — `lower_ctx.rs` at ~448 production lines: at the CONV-017 cap, no headroom

**Fichier:ligne:** `ctx/lower_ctx.rs:1-448` (production; tests 450-691)

**Problème:** production code is ~448 lines against the 450 hard cap (`check_file_lengths.sh`). One more helper or doc paragraph trips the watchdog. The file mixes four distinct method families on `LowerCtx`: (1) scope/narrowing guards (`with_scope`, `with_narrowed_guard`, `with_unsafe`, `with_type_param_scope`, `lookup_type_param`), (2) id/expr construction (`make_expr`, `make_error`, `intern_string`), (3) diagnostic/pretty wrappers (`pretty_type`, `pretty_type_id`, `err`, `err_argument_mismatch`, `lookup_type_or_err`, `walk_args_for_errors`), (4) assignability wrappers (`is_subclass_or_same`, `is_assignable_in`).

**Pourquoi:** a file pinned at the cap forces every future edit to also do a split, coupling unrelated changes. CONV-018 (1 file = 1 responsibility) is already strained — these are four responsibilities.

**Correction proposée:** split into `ctx/scope_guards.rs` (family 1, `impl LowerCtx`), `ctx/queries.rs` (families 3+4 — diagnostics + assignability + type lookup), leaving `lower_ctx.rs` with the struct, `new`/`Default`, and id/expr construction. The S2 field-cluster extraction further shrinks the struct + `new()`. Targets ~200 lines each. CONV-017, CONV-018.

---

### [S3] — `tables.rs` at ~449 production lines: at the CONV-017 cap, three types in one file

**Fichier:ligne:** `tables.rs:1-449` (production; tests 451-532)

**Problème:** ~449 production lines holding `NameMaps` + `IdTable` (phase-1), `SignatureTable` + `FieldLayoutEntry` + `MethodEntry` + `ConflictKind` (phase-2), and the `NamingCache` façade — three logically separate tables the module doc itself distinguishes as "phase 1 / phase 2 / façade". At the cap.

**Pourquoi:** same as above — no headroom, and the phase-1 vs phase-2 split is already conceptual, so the file boundary should mirror it.

**Correction proposée:** `tables/id_table.rs` (NameMaps + IdTable + ConflictKind), `tables/signature_table.rs` (SignatureTable + entries), `tables/mod.rs` (NamingCache façade + `resolve_user_type_in` + re-exports). Each ~200 lines, each independently testable (the doc at `tables.rs:1-16` already sells "consume the typed sub-tables directly"). CONV-017, CONV-018.

---

### [S3] — Cross-crate `IdTable` lifecycle (`clear_crate_view` + shared `base`) lacks an invariant test

**Fichier:ligne:** `tables.rs:132-134` (`clear_crate_view`), `tables.rs:125-127` (`set_registering_base`), driven from `orchestrate.rs:241,250`

**Problème:** the two-view design (per-crate `local` cleared between crates, shared `base` never cleared) is correctness-critical for multi-crate symbol isolation, but the only tests in `tables.rs` cover freeze-panics and default-emptiness. There is no test that, after `clear_crate_view`, a name registered in crate A's `local` is gone while a `base` name survives — and none that a post-`freeze` lookup against the last crate's residual `local` resolves as intended. (à confirmer: the multi-crate path was read only at the orchestrator level, not exhaustively.)

**Pourquoi:** CONV-034 — the cross-crate namespace isolation is part of the language contract (two crates' homonymous items must not collide). An untested invariant on a write-once table is the classic spot for a silent index/namespace regression.

**Correction proposée:** add `test_idtable_clear_crate_view_drops_local_keeps_base` and `test_idtable_lookup_prefers_local_over_base` to the `tables.rs` test module. No production change. CONV-034.

---

### [S3] — `make_error` / error-recovery placeholders never assert `HirType` ≠ a real slot (defensive note)

**Fichier:ligne:** `ctx/lower_ctx.rs:334-336` (`make_error`), used by `stmt/mod.rs:179-182` (`error_placeholder`)

**Problème:** recovery paths build `HirExpr::Error` with a caller-supplied `HirType` (`HirType::Unit` in `error_placeholder`, `HirType::Error` elsewhere). This is correct, but the contract that an error node never carries a *real* `TypeId` (which would let a recovery placeholder masquerade as a typed value downstream) is implicit. The CONV-025 sibling concern (`TypeId(0)` sentinel) is well-guarded by `lookup_type_or_err` (`lower_ctx.rs:345-357`) and its test; the error-node type is not similarly pinned.

**Pourquoi:** low-probability, but a recovery node typed as a real class id could reach an analysis pass that trusts the type. Belt-and-braces for the "never let a silent mismatch reach codegen" doctrine (CONV-001/025).

**Correction proposée:** no code change required; document on `make_error` that the `ty` must be `HirType::Error`/`Unit` (a non-propagating type), and consider a `debug_assert!(matches!(ty, HirType::Error | HirType::Unit))`. CONV-025 (spirit), CONV-030.

---

### [S4] — CONV-031 historical narration: "matches the pre-refactor behaviour"

**Fichier:ligne:** `stmt/loops.rs:244-245` (`element_type_of` doc)

**Problème:** the comment *"Unknown shapes fall back to `Unit` — matches the pre-refactor behaviour"* narrates how the code evolved. CONV-031 bans "used to / previously / historic" narration of code evolution; the comment must describe the current state as timeless.

**Pourquoi:** "pre-refactor" rots — it means nothing to a reader who never saw the before. `check_no_temporal_marker.sh` targets process markers; this is the soft (reviewer-caught) sibling.

**Correction proposée:** reword to *"Unknown iterable shapes fall back to `Unit` until the iterator protocol lands; the body's index checks then take the silent-accept path."* CONV-031.

---

### [S4] — `NameMaps.type_ids` stores raw `u32` instead of the `TypeId` newtype

**Fichier:ligne:** `tables.rs:73` (`type_ids: HashSet<u32>`), with `tables.rs:201,211` inserting `id.0` and `tables.rs:289` probing `&id.0`

**Problème:** the O(1) `contains_type_id` mirror set is keyed by raw `u32`, peeling `id.0` at insert and lookup. CONV-016 mandates IDs stay newtypes through signatures; here a `HashSet<TypeId>` would carry the type and remove the four `.0` unwraps.

**Pourquoi:** a raw-`u32` id set invites mixing a `TypeId.0` with a `FunctionId.0`/`LocalId.0` at a future call site — the precise swap CONV-016 exists to prevent. `TypeId` is already `Copy`+hashable elsewhere.

**Correction proposée:** `type_ids: HashSet<TypeId>`; insert `id`, probe `&id`. CONV-016.

---

### [S4] — `stdlib_method_home` is an O(modules × classes × methods) linear scan per bare-import resolution

**Fichier:ligne:** `ctx/callable.rs:76-83`

**Problème:** every unresolved bare-import alias triggers a full triple-nested scan over all stdlib modules' classes' method-name lists (`flat_map(&m.hir.classes).find(...any(...))`). It runs on the cold path (only when an alias resolves to neither a free fn nor a builtin), so impact is bounded, but it is a repeated full scan with no index.

**Pourquoi:** correctness is fine; it is a latent perf/scaling smell as the stdlib surface grows. Cold path, so low priority.

**Correction proposée:** if profiling ever flags it, build a `method_name → owning_class` index once in `stdlib_meta`. Otherwise leave with a one-line note that it is the cold (error/diagnostic) path. CONV-007 spirit (shared lookup, not duplicated). (à confirmer: whether this path is hot under LSP completion.)

---

### [S4] — `is_name_taken` `&dyn Fn` closure indirection where a macro or direct chain reads cleaner

**Fichier:ligne:** `tables.rs:300-315`

**Problème:** `let has = |sel: &dyn Fn(&NameMaps) -> bool| sel(&self.local) || sel(&self.base);` then four `has(&|m| m.X.contains_key(name))` calls. The dynamic-dispatch closure is a clever dedup of the local-or-base probe, but it adds a `&dyn Fn` layer that obscures a simple "check both views for each map" intent.

**Pourquoi:** readability — minor. The logic is correct and tested implicitly via duplicate-declaration samples.

**Correction proposée:** once the generic `probe`/`is_taken` helper from the S3 lookup-dedup lands, `is_name_taken` reuses `self.is_taken(|m| m.functions_by_name.contains_key(name))` per branch, dropping the `&dyn Fn` local. CONV-010.

---

### [S4] — `with_*` guard helpers silently skip pop on panic (acknowledged, but cluster-able)

**Fichier:ligne:** `ctx/lower_ctx.rs:178-188, 225-236, 257-282, 303-308`

**Problème:** `with_type_param_scope`, `with_scope`, `with_narrowed_guard`, `with_unsafe` each manually push N frames, call `f`, then pop N frames — correct on the normal return path (and the docs correctly note CONV-023 means no panic, so it is not a `Drop` guard). They are four hand-rolled balanced-push/pop helpers with identical structure differing only in *which* frames.

**Pourquoi:** not a bug (the contract is sound and pinned by `with_narrowed_guard_balances_all_three_frames` etc.), but four copies of the push-run-pop skeleton. The `LowerFnCtx` RAII guard (`snapshot.rs:121-154`) already demonstrates the `Drop`-based alternative for the per-function snapshot.

**Correction proposée:** optional — a single private `fn with_frames(&mut self, push: impl Fn(&mut FunctionCtx), pop: impl Fn(&mut FunctionCtx), f: ...)` would unify them, or leave as-is given the tests. Lowest priority. CONV-010.

---

## Doublons

1. **Local-binding boilerplate** (alloc + `current_locals.push` + `scope.declare`) — `exceptions.rs:167-191`, `exceptions.rs:201-223`, `var_decl.rs:83-105`, partial in `loops.rs:294-301`. → carrier method `declare_storage_local` (S3 finding).
2. **Two-view probe** (`local.get().or_else(base.get())`) — six methods in `tables.rs:231-283` + the "taken?" pair `tables.rs:186-192, 205-213`. → generic `probe` / `is_taken` (S3 finding).
3. **`Symbol { kind: SymbolKind::Local(id), ty, mutability }` construction** — `loops.rs:296-300`, `exceptions.rs:183-188`, `exceptions.rs:206-211`, `var_decl.rs:85-90`. Folds into the `declare_storage_local` helper.
4. **`validate_vectorize_hint(ctx, &hint, span)` as the first line of all four loop builders** — `loops.rs:53, 81, 111, 157`. Acceptable (each loop kind owns its hint), but a reviewer should confirm it is not also re-run downstream.
5. **`ctx.program.uses_exceptions = true;`** repeated in `exceptions.rs:29, 97, 122` (throw / try_catch / try_resources). Fine — three independent entry points to the same gate; not worth a helper, but note the SSOT flag is correctly set at every exception-introducing site.

---

## Fichiers trop longs / découpage

| Fichier | Prod. lines | Cap | État | Proposition |
|---|---|---|---|---|
| `ctx/lower_ctx.rs` | ~448 | 450 | **At cap** | Split → `ctx/scope_guards.rs` (with_* + type-param), `ctx/queries.rs` (pretty/assignability/lookup-or-err), keep struct + `new` + make_expr/error/intern. Enabled by the S2 field-cluster extraction. |
| `tables.rs` | ~449 | 450 | **At cap** | Split → `tables/id_table.rs`, `tables/signature_table.rs`, `tables/mod.rs` (façade). Mirrors the doc's phase-1/phase-2/façade taxonomy. |
| `stmt/loops.rs` | 397 | 450 | OK | No split needed; well-factored (`for_iterator` shared between `for_of` and a future `for_in`). |
| `stmt/exceptions.rs` | 373 | 450 | OK | No split; `declare_storage_local` dedup (S3) trims it further. |
| `stmt/var_decl.rs` | 319 | 450 | OK | Fine; well-decomposed into `static_array_count` / `promote_array_size` / `check_assignability` / `check_const_overflow`. |

Both at-cap files pass the watchdog **today** but have zero headroom — a pre-emptive split is cheaper than an emergency one mid-feature.

---

## Centralisation/SSOT

Strong adherence overall — no hardcoded ABI/label/threshold literals found in scope:
- `exceptions.rs:160` uses `axle_common::lang::exception_name::BASE` (not a literal `"Exception"`). ✅
- `misc.rs:167` uses `axle_hir::naming::CTOR_NAME` for the ctor probe. ✅
- `callable.rs:98` uses `fn_name::HASH_KEY` for the hash-seed gate. ✅
- Diagnostics go through `SemanticError::*` factories everywhere (`throw_not_throwable`, `free_not_pointer`, `super_call_outside_method`, `var_decl_type_mismatch`, `const_int_overflow`, …) — no inline multi-line `format!` at diagnostic sites (CONV-008). ✅
- `var_decl.rs:189` uses `error::msg::types::decl_label::declared_as(...)` for the secondary label. ✅

Minor SSOT-adjacent notes:
- `tables.rs:73` raw-`u32` id set (S4 CONV-016) — not a string-SSOT issue, but the same "keep the typed handle" family.
- `stdlib_method_home` (S4) re-scans the stdlib surface per call rather than via a shared index — a perf-SSOT note, not a correctness one.

No `check_no_inline_*` watchdog violations observed in the audited files.

---

## Synthèse priorisée

**Do first (architecture / contract integrity):**
1. **[S2] Reword the `IdTable` "read-only after pre-pass" doc** (`tables.rs:42-47,76-88`) to match the real lifecycle (nested-fn inserts before `freeze()`), and decide last-wins vs `try_insert` for nested-fn name collisions (`stmt/mod.rs:165`). Cheap, removes a live footgun for any future "freeze earlier / cache the view" optimisation. CONV-027/035.
2. **[S2] Extract `LowerCtx`'s three field clusters** (`GenericInstState`, `CrateResolution`, `LowerFlags`) — `lower_ctx.rs:31-151`. Halts the god-object trend and unblocks the file split. CONV-014.

**Do next (debt / dedup):**
3. **[S3] `declare_storage_local` carrier method** — kills the alloc+push+declare triplication across `exceptions.rs` (×2) and `var_decl.rs`. CONV-010.
4. **[S3] Generic `probe` / `is_taken` helpers** in `IdTable` — collapse six lookup methods + the try-insert pair to one policy site. CONV-010.
5. **[S3] Split `lower_ctx.rs` and `tables.rs`** (both at cap) along the families/phases above. CONV-017/018.
6. **[S3] Add cross-crate `clear_crate_view` invariant tests** — pin the namespace-isolation contract. CONV-034.

**Cleanup (low risk):**
7. **[S4]** Reword `loops.rs:244` "pre-refactor behaviour" (CONV-031); switch `type_ids` to `HashSet<TypeId>` (CONV-016); fold `is_name_taken`'s `&dyn Fn` into the new `is_taken` helper; note `stdlib_method_home` as cold-path.

**Explicitly clean:** zero `.unwrap()`/`panic!`/`Span::dummy()` in production; freeze ordering sound (`orchestrate.rs:140→141`); scope-frame balance tested at every guarded site; every fallible operand (`throw`, `free`, `super`) emits a typed sema diagnostic rather than deferring to a codegen `internal_err`; `lookup_type_or_err` correctly refuses the `TypeId(0)` sentinel (CONV-025, tested). No S1.
