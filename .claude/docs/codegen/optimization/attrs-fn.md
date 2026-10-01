# Function attributes — `alwaysinline` / `noinline` / `cold` / `nounwind` / `mustprogress` / `memory(...)`

`hir_codegen/optimization/attrs/inline_hint.rs` (`alwaysinline` /
`inlinehint`) + `functions/declare.rs` — attach LLVM attributes on fn
`declare` / `define`.

Every attribute a declaration earns is **filed into one `FnAttrPlan` and
attached in one go**: `declare.rs` builds it through the `DeclaredAttrs`
extension trait (`.with_target` / `.with_inline_hint` / `.with_unwind` /
`.with_purity` / `.with_cold` / `.with_call_conv` / `.with_return` /
`.with_params`) and hands it to `annotate::apply_fn_plan`. Two things follow:
the plan is screened whole before its first attribute lands, so a declaration
is never half-attributed by a derivation that failed after the second one; and
what each *position* carries is a value a test can compare, which an IR
substring search cannot answer.

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `alwaysinline` | `inline_hint == Always` | `hir_analyses::inline_decision` — a source `inline fn`, or a body within `INLINE_ALWAYS_STMT_THRESHOLD`; both refused on a call cycle or an arena body |
| `inlinehint` | `inline_hint == Hint` | `hir_analyses::inline_decision` — expanded size within `INLINE_HINT_STMT_THRESHOLD`, or an `inline fn` the `Always` gates refused |
| `noinline` | `inline_hint == Never` | `hir_analyses::inline_decision` — a body `branch_outline` split out of its caller, or one declared `@heat(cold)` (`kept_out_of_line`) |
| `cold` | function always throws (+ transitive callers) | `hir_analyses::cold_fn` (`HirProgram::cold_functions`) |
| `nounwind` | every function | the polling exception model: a throw returns, and a native `extern "C"` aborts on panic — no function unwinds |
| `willreturn` | never stamped — LLVM infers it | a trap ends a path without returning, which `willreturn` makes undefined (see below) |
| `mustprogress` | `termination.must_progress` | `hir_analyses::termination` |
| `memory(...)` | `purity.memory_effect` (any non-default variant) | `hir_analyses::purity` |
| `nofree` | `purity.no_free` | `hir_analyses::purity` (+ the call-graph `hir_analyses::nofree`) |
| `nosync` | `purity.no_sync` | `hir_analyses::purity` |

`.with_purity` projects the sema `MemoryEffect` onto LLVM's **typed**
`memory(...)` attribute via `memory_effect::memory_effect_spec`, which maps the
sema effect onto the kernel's `MemoryEffectSpec` and files it as a field of the
plan — so it lands through `apply_fn_plan` like everything else rather than
through a stamping call of its own. The legacy single-bit `readnone` /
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
- **Inline** more aggressively (`alwaysinline` / `inlinehint`), or never
  (`noinline`)
- **Hoist** calls out of loops (`memory(none)` + `nounwind`, with the
  `willreturn` LLVM infers)
- **DCE** calls whose result isn't used (`memory(none)` / `memory(read)` + no side-effects)
- **Optimise scheduling** (`cold` block placement — always-throwing paths sunk off the hot path)

`willreturn` is the one LLVM infers rather than reads. `termination.will_return`
proves every path *ends*, and a path may end in a trap — a bounds, refcount or
allocation check calling a `noreturn` abort. Under `willreturn` reaching that
abort is undefined, so LLVM deletes the check and the access runs out of bounds
(`arrays/index_i64_min_on_a_dynamic_array_traps.axle` at `-O2`). The abort
entry points carry no `willreturn`, so LLVM's own inference grants it exactly
to the functions that reach none.

## See also

- [`overview.md`](overview.md)
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — may_throw / purity / termination
- [`../../sema/analyses/tail-call-inline.md`](../../sema/analyses/tail-call-inline.md) — inline_decision
- [`runtime-attrs.md`](runtime-attrs.md) — attrs for runtime fns specifically
