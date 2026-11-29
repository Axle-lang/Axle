# Plan — "codegen transcribes" leftovers: compat aliases, `coerce_numeric`, `LoopShape`

> **VIABLE** — the `#[allow(unused_imports)]` alias blocks of `stmt/mod.rs` and
> `expr/mod.rs` are still in place, `coerce_numeric` is still the entry point of operand
> coercion (`ops/arith.rs`, `ops/cmp.rs`, `assignment/assign.rs`, `expr/{control,match_expr,range_value}.rs`,
> `loops/range/{compare,lower}.rs`), and `hir_analyses/loops/loop_shape.rs` still stamps only
> `has_outer_continue`.

> Last review: 2026-11-29

## Context

`axle_codegen` must be a pure transcriber ("sema decides, codegen reads", CONV-001). What
remains is mechanical hygiene plus a real deduplication: the only place where codegen still
builds conversion instructions outside the `Cast` machinery. No observable change in behaviour
(`compile_pass` / `compile_fail` and `invariants.rs` identical, CONV-034).

---

## Phase A — Remove the compat aliases (zero behaviour change)

Two blocks `#[allow(unused_imports)] pub(crate) use …` flatten the tree of `hir_codegen` (the
block of `hir_codegen/mod.rs` became flat re-exports without the attribute — `dispatch_expr`,
`dispatch_stmt`, `free_stmt`, `allocation`, `runtime_call` — which have readers):

- `hir_codegen/stmt/mod.rs` — re-exports the flat aliases one level down (`allocation`,
  `dispatch_expr`, `free_stmt`, `runtime_call`, `synchronized`, the children of `expr`), so that the
  dispatcher resolves `super::runtime_call`, …
- `hir_codegen/expr/mod.rs` — the expression-side counterpart (`dispatch_stmt`, `free_stmt`,
  `allocation`, `runtime_call`, …), whose comment declares the attribute that carries it: a child
  reaches these names through `super::Foo`, which the unused-import lint does not credit.

Mechanical search/replace towards the canonical path: `dispatch_expr` → `expr::dispatcher`,
`dispatch_stmt` → `stmt::dispatcher`, `allocation` → `alloc::heap`, `free_stmt` → `alloc::free`,
`runtime_call` → `runtime::call_builder`, and the aliases `numeric` / `calls` / `casts` / … repointed
to `expr::*`. Check with `grep` that no residue remains, then remove both blocks **and** their
`#[allow(unused_imports)]` — the attribute is what stops the compiler from reporting that an alias
has no reader any more.

*Gate A: tests green, watchdogs green. No behaviour diff.*

---

## Phase B — `coerce_numeric` → explicit `Cast` in sema (the riskiest, isolated last)

**Finding.** Sema already stamps `unified_ty` on `HirArithBinary` / `HirCmpBinary`
(`crates/0-base/axle_hir/src/expr/payloads/operators.rs`, set by `hir_builder/expr/binary/{arith,cmp}.rs`).
`coerce_numeric` (`hir_codegen/expr/numeric.rs:28`) decides nothing: it mechanically emits
`sext` / `zext` / `trunc` / `sitofp` / `fpext` / `fptrunc` to bring the operand to the stamped type.
The target is therefore the **deduplication** with `casts::lower` (`hir_codegen/expr/casts.rs:33`),
not the removal of a leaked decision.

- **Sema**: in `hir_builder/expr/binary/{arith,cmp}.rs`, wrap every operand whose type is not
  `unified_ty` in an `HirExprKind::Cast { expr, target: unified_ty, kind: <CastKind> }`
  (`CastKind`: `crates/0-base/axle_hir/src/ops.rs`). The `unified_ty` payloads can then be removed, or
  kept inert during the transition.
- **Codegen**: delete `expr/numeric.rs::coerce_numeric`; its callers — `ops/{arith,cmp}.rs`,
  `assignment/assign.rs`, `expr/{control,match_expr,range_value}.rs`, `loops/range/{compare,lower}.rs` —
  call nothing any more, the operands arriving at the right LLVM type through the `Cast` nodes
  lowered by `casts::lower`. The sites other than binary operators widen the scope: they coerce an
  assigned value, a loop bound, an initialised field, a `match` arm, and for each one it must be
  decided whether the `Cast` is inserted at lowering or the site keeps a call.
- **Traps to cover** (otherwise regression): (a) SIMD `Vec` operand — no `Cast`, the shapes are
  already equal; (b) the tolerant pass-through of `null` / pointer-in-a-numeric-slot that
  `coerce_numeric` lets through via its explicit pass-through arm list (`| HirType::Error => Ok(v)`, `expr/numeric.rs:86`) — `casts::lower` must reproduce that
  pass-through, or sema must not insert a `Cast` in that case; (c) `i1` / bool → `zext`, not `sext`;
  (d) `Char` lowers to `i32` and reconciles through the integer path — an operation on mixed-width
  `char` / `int` that lost its coercion would produce IR that is textually valid and that the
  bitcode reader rejects.
- **Signedness**: `coerce_to_float` picks `sitofp` / `uitofp` from the source type's signedness
  (`from.scalar_signedness()`, `expr/numeric.rs`), and `coerce_to_int` takes the unified type's
  signedness; neither reads the per-operand `ScalarSignedness` stamp that the `arith` / `cmp` sites
  already receive. The `Cast` inserted by sema is the occasion to carry that stamp through to emission.
- **Tests**: regenerate the `pretty/hir_dump` dumps (the HIR now contains explicit `Cast` nodes);
  every `tests/samples/compile_pass/operators/arith_*` must produce an identical binary.
- **Fallback**: if inserting `Cast` proves too invasive (the tolerant cases above), keep
  `coerce_numeric` and document that the decision (`unified_ty`) is already in sema — the contract is
  then respected in spirit. Decided at implementation, according to the size of the diff.

*Gate B: binary / IR observably identical; arith samples green.*

---

## Phase C — Enrich `LoopShape` (optional)

`crates/2-sema/axle_sema/src/hir_analyses/loops/loop_shape.rs` stamps only `has_outer_continue` today.
Enriching it towards `LoopShape { Affine | Strided | RandomAccess | Generic }`, stamped on the loops,
would factor the detectors of `hir_analyses/loops/loop_unroll/*`. A large workstream, medium value;
to be assessed only once phases A and B are delivered. The name `LoopShape` is already taken on the
codegen side (`hir_codegen/loops/mod.rs:21`, `While | For | DoWhile`, the shape of the emitted CFG):
the sema stamp needs another name.

---

## Phase D — File splits (polish, **not a red CI gate**)

The CONV-017 cap / the `file-too-long` rule of `axle_internal_lint` is 450 production lines (inline
test modules excluded) and nobody exceeds it. A lower threshold is a preference, not the rule. **To
do only if time allows**, by sub-theme: `loops/range/{header,body,update,induction}`,
`ctx/emit_state/{bindings,scopes,caches,cache_keys}`, `ctx/program_codegen/{new,compile,api}`,
`ctx/cache_api/{locals,heap_ptr,gep,arith,cast}`, `alloc/{kinds,init,ctor,stdlib_handle}`,
`error/msg/invariants/{expr,stmt,types,runtime}`.

---

## Critical files

| Zone | Files |
|---|---|
| Aliases (Phase A) | `hir_codegen/stmt/mod.rs`, `hir_codegen/expr/mod.rs` (the flat re-exports of `hir_codegen/mod.rs` have readers and stay) |
| Sema (Phase B) | `hir_builder/expr/binary/{arith,cmp}.rs` |
| Codegen (Phase B) | `expr/numeric.rs` (delete `coerce_numeric`), `ops/{arith,cmp}.rs`, `assignment/assign.rs`, `expr/{control,match_expr,range_value}.rs`, `loops/range/{compare,lower}.rs` |
| Sema (Phase C) | `hir_analyses/loops/loop_shape.rs`, `hir_analyses/loops/loop_unroll/` |

## Reuse (existing code not to reinvent)

- `CastKind` (`axle_hir/src/ops.rs`) + `casts::lower` (`hir_codegen/expr/casts.rs:33`): the Phase B
  machinery already exists.
- Stamp model read in codegen: `LoadAbiAttrs.nonnull` → `nonnull_md::attach_from_stamp`
  (`mem/field.rs`); `unroll_directive` → `vectorize_hint_from_directive` (`loops/`).
- `hir_analyses/loops/loop_unroll/*` shows how an analysis moved into sema is structured.

## Verification (per phase, gated)

1. `cargo build --workspace && cargo test --workspace`
2. `cargo build -p axle_stdlib -p axle_runtime && cargo test -p axle_cli --test integration`
3. `cargo clippy --workspace -- -D warnings && cargo fmt --check`
4. `for s in tools/watchdogs/check_*.sh; do bash "$s"; done` and `cargo run -p axle_internal_lint` —
   in particular the rules `hir-walker-in-codegen`, `hir-read-outside-reading-surface`,
   `no-panic-family` and `file-too-long`, and `check_layers.sh`.
5. `tests/samples/{compile_pass,compile_fail}` + `crates/2-sema/axle_sema/tests/invariants.rs`:
   **identical** (CONV-034).
6. After Phase B: zero IR diff on `arith_*`; regenerate the `pretty/hir_dump` dumps and check that
   only `Cast` nodes appear.
7. Non-regression greps: `coerce_numeric`, `dispatch_expr`, `free_stmt`, `runtime_call` ⇒ zero hits
   outside the docs.
8. CONV-035: update the area docs (`.claude/docs/sema/analyses/*`, `.claude/docs/codegen/*`) **in the
   same commit** as the behaviour.

## Risks

- **Phase B**: the only change of HIR shape; risk on the dumps and on the tolerant cases
  (null / SIMD / bool / `Char`). Isolated last, with a documented fallback.
- **Phase A**: mechanical — removal of shims and repointing of imports.
