# Function attributes — `alwaysinline` / `cold` / `hot` / `nounwind` / `willreturn` / `memory()`

`hir_codegen/optimization/attrs/fn_attrs.rs` + `attrs/inline_hint.rs`
+ `functions/declare.rs::apply_purity_attrs` — attaches LLVM
attributes on fn `declare` / `define`.

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `alwaysinline` | `inline_hint == Always` | `hir_analyses::inline_decision` or user `@alwaysinline` |
| `inlinehint` | `inline_hint == Hint` | `hir_analyses::inline_decision` — size heuristic, **or** a source `inline fn` keyword (escalates the hint to ≥ `Hint`) |
| `noinline` | `inline_hint == Never` | idem |
| `cold` | user `@cold` annotation | source-level |
| `hot` | user `@hot` annotation | source-level |
| `nounwind` | `may_throw == false` | `hir_analyses::may_throw` |
| `willreturn` | `termination.will_return` | `hir_analyses::termination` |
| `mustprogress` | `termination.must_progress` | `hir_analyses::termination` |
| `readnone` | `purity.memory_effect == None` | `hir_analyses::purity` |
| `readonly` | `purity.memory_effect == ReadOnly` or `ArgMemRead` | `hir_analyses::purity` |
| `writeonly` | `purity.memory_effect == WriteOnly` or `ArgMemWrite` | `hir_analyses::purity` |
| `nofree` | `purity.no_free` | `hir_analyses::purity` |
| `nosync` | `purity.no_sync` | `hir_analyses::purity` |

The `memory()` typed attribute family (`memory(none)`, `memory(read)`,
`memory(argmem: write)`, …) is the long-term target; today inkwell 0.9
only exposes the legacy single-bit `readnone` / `readonly` /
`writeonly` enum form, which LLVM still accepts as the conservative
coarse-grained equivalent. The match in `apply_purity_attrs` is
exhaustive on every `MemoryEffect` variant, so a future swap to the
typed builder is a one-place change.

## Why attach

LLVM reads these to:
- **Inline** more aggressively (`alwaysinline` / `inlinehint`)
- **Hoist** calls out of loops (`readnone` + `nounwind` + `willreturn`)
- **DCE** calls whose result isn't used (`readnone` or `readonly` + no side-effects)
- **Optimise scheduling** (`cold` vs `hot` block placement)

## See also

- [`overview.md`](overview.md)
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — may_throw / purity / termination
- [`../../sema/analyses/tail-call-inline.md`](../../sema/analyses/tail-call-inline.md) — inline_decision
- [`runtime-attrs.md`](runtime-attrs.md) — attrs for runtime fns specifically
