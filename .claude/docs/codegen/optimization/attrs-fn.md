# Function attributes — `alwaysinline` / `cold` / `nounwind` / `willreturn` / `memory(...)`

`hir_codegen/optimization/attrs/inline_hint.rs` (`alwaysinline`) +
`attrs/fn_attrs.rs` (`inlinehint`) + `functions/declare.rs`
(`nounwind` / `cold` via `apply_nounwind_if_pure` / `apply_cold_attr`,
and `willreturn` / `mustprogress` / `memory(...)` / `nofree` / `nosync`
via `apply_purity_attrs`) — attach LLVM attributes on fn `declare` /
`define`.

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `alwaysinline` | `inline_hint == Always` | `hir_analyses::inline_decision` (body-shape: a single trivial expression, non-recursive) |
| `inlinehint` | `inline_hint == Hint` | `hir_analyses::inline_decision` — size heuristic, **or** a source `inline fn` keyword (escalates the hint to `Hint`) |
| `cold` | function always throws (+ transitive callers) | `hir_analyses::cold_fn` (`HirProgram::cold_functions`) |
| `nounwind` | `may_throw == false` | `hir_analyses::may_throw` |
| `willreturn` | `termination.will_return` | `hir_analyses::termination` |
| `mustprogress` | `termination.must_progress` | `hir_analyses::termination` |
| `memory(...)` | `purity.memory_effect` (any non-default variant) | `hir_analyses::purity` |
| `nofree` | `purity.no_free` | `hir_analyses::purity` (+ the call-graph `hir_analyses::nofree`) |
| `nosync` | `purity.no_sync` | `hir_analyses::purity` |

`apply_purity_attrs` projects the sema `MemoryEffect` onto LLVM 18's
**typed** `memory(...)` attribute via `attr::api::memory_effect_spec`
(mapping the sema effect to the kernel `MemoryEffectSpec`) and the kernel
`apply_fn_memory_effect`. The legacy single-bit `readnone` /
`readonly` / `writeonly` fn-level enums are rejected by the LLVM
verifier from version 16 onwards, so they are never emitted. The pack
layout mirrors LLVM's `MemoryEffects::toIntValue` (2 bits per location
— `argmem | inaccessible << 2 | other << 4`; access kind
0/1/2/3 = NoAccess/Read/Write/ReadWrite). The `Unknown` /
`InaccessibleMem` variants pack to the implicit default (full r/w
everywhere) and no-op the attach; the helper also no-ops on LLVM builds
where `get_named_enum_kind_id("memory") == 0`.

## Why attach

LLVM reads these to:
- **Inline** more aggressively (`alwaysinline` / `inlinehint`)
- **Hoist** calls out of loops (`memory(none)` + `nounwind` + `willreturn`)
- **DCE** calls whose result isn't used (`memory(none)` / `memory(read)` + no side-effects)
- **Optimise scheduling** (`cold` block placement — always-throwing paths sunk off the hot path)

## See also

- [`overview.md`](overview.md)
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — may_throw / purity / termination
- [`../../sema/analyses/tail-call-inline.md`](../../sema/analyses/tail-call-inline.md) — inline_decision
- [`runtime-attrs.md`](runtime-attrs.md) — attrs for runtime fns specifically
