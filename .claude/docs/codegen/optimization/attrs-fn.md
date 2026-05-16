# Function attributes — `alwaysinline` / `cold` / `hot` / `nounwind` / `willreturn` / `memory()`

`hir_codegen/optimization/fn_attrs.rs` + `inline_hint.rs` — attaches LLVM attributes on fn `declare`/`define`.

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `alwaysinline` | `inline_hint == Always` | `analyses::inline_decision` or user `@alwaysinline` |
| `inlinehint` | `inline_hint == Hint` | idem |
| `noinline` | `inline_hint == Never` | idem |
| `cold` | user `@cold` annotation | source-level |
| `hot` | user `@hot` annotation | source-level |
| `nounwind` | `may_throw == false` | `analyses::may_throw` |
| `willreturn` | `termination == Yes` | `analyses::termination` |
| `mustprogress` | idem | `analyses::termination` |
| `memory(none)` | `purity == NoAccess` | `analyses::purity` |
| `memory(read)` | `purity == ReadOnly` | `analyses::purity` |
| `memory(write)` | unspecified writes | (default) |
| `readnone` | `memory(none)` (legacy) | `analyses::purity` |
| `nofree` | no `free` in body | `analyses::purity` |
| `nosync` | no atomic sync | `analyses::purity` |

## Why attach

LLVM reads these to:
- **Inline** more aggressively (`alwaysinline` / `inlinehint`)
- **Hoist** calls out of loops (`memory(none)` + `nounwind` + `willreturn`)
- **DCE** calls whose result isn't used (`memory(none)` or `readonly` + no side-effects)
- **Optimise scheduling** (`cold` vs `hot` block placement)

## See also

- [`overview.md`](overview.md)
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — may_throw / purity / termination
- [`../../sema/analyses/tail-call-inline.md`](../../sema/analyses/tail-call-inline.md) — inline_decision
- [`runtime-attrs.md`](runtime-attrs.md) — attrs for runtime fns specifically
