# Recomputation & algorithmic complexity — `sema` / `codegen`

> **Campaign**: 19 June 2026. **Still open, checked against the tree on 31 August 2026.**
> **Severity**: performance + consistency (a recomputation is an occasion for divergence).
> Last review: 2026-11-29

Linear scans `iter().find` remain off the hot path, and the volume of `.clone()`
remains a subject to profile, not to micro-optimise blindly — `axle build --timings`
(`cli_args.rs:140`, engine `axle_cli/src/pipeline/profiling.rs:18`) already times
each pass, so measurement precedes action.

---

## 1. `TypeIndices::compute` is recomputed in seven sema sites

`axle_hir/src/query/indices.rs:62` (`TypeIndices::compute`) — the construction itself is linear: the nominal
fallback goes through a name index built once (`program.fn_id_by_name()`, `:110`) and does two
O(1) lookups per class, the pass by `HirFunctionKind` (`:79-103`) treating the correctly
typed ctors/dtors first. The doc comment on `class_defs` (`indices.rs:46`) names the form
`hir.types.iter().find(…)` as the O(T) lookup that a logarithmic map replaces.

The cost is the **repetition**: seven sema sites rebuild the same projection
(grep `TypeIndices::compute`, test modules excluded) — `axle_hir_facts/src/call/resolve.rs:162`,
`hir_analyses/memory/zero_init.rs:38`, `hir_checks/ctor_field_init/no_constructor.rs:24`,
`hir_checks/ctor_field_init/rules.rs:24`, `hir_checks/exceptions/exception_check.rs:58`,
`hir_passes/memory/drop_insertion/program/program_facts.rs:119` and
`hir_passes/memory/escape/handover/entry.rs:45`. Between the first and the last, no pass
touches the type table or the signatures — the intermediate passes rewrite *bodies*. The
codegen computation (`hir_codegen/ctx/program_codegen.rs:191`) is legitimate: another
crate, another program.

The target is a sema index computed **once after `synth_dtor`** (so after the synthetic
destructors have a `FunctionId`) and read afterwards. Freshness is the only real
constraint: computed too early, it misses the synthesised destructors.

Beyond the time saved, the point is consistency: seven computations of the same relation
are seven occasions for a divergence to set in without anything signalling it.

## 2. `OwnershipFacts` is rebuilt for each consumer

`axle_hir_facts/src/ownership/retention.rs` — `OwnershipFacts::build` is called by about
twenty-four production sites (grep `OwnershipFacts::build` over `crates/**`, test modules
excluded), two of them in the `escape` pass alone (`hir_passes/memory/escape/mod.rs:160`
and `:196`), among them `hir_passes/memory/drop_insertion/exit_scene.rs:144`,
`hir_analyses/memory/ffi_string_ownership/facts.rs:61`,
`hir_analyses/memory/thread_locality/run.rs:19` and
`hir_analyses/memory/returns_owned_string.rs:75`.
It is the same shape as §1, over a heavier projection (callee ownership resolution, the
`ctor_ownership` / `ctor_retains_arg` tables), and the same remedy: build once after the
last pass that changes a signature, then read. The freshness constraint is identical, and
it is that constraint which must dictate the point of computation.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| One `TypeIndices` computed after `synth_dtor` and read by the passes of §1 | Not started | `axle_hir` query index (`query/indices.rs`), read by the sema sites of §1 | §35 |
| One `OwnershipFacts` per program state, read by the consumers of §2 | Not started | `axle_hir_facts/src/ownership/retention.rs` (its builder; the `OwnershipFacts` snapshot is standalone by design) | §35, §530 |
