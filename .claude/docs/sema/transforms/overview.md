# Transforms — pre-check vs post-check

Driver: `transforms::pipeline::run` (= `run_pre_check` + `run_post_check`). Toggle via `TransformsToggle`; presets via `PipelineConfig` ([`../pipeline/config.md`](../pipeline/config.md)).

## Pre-check transforms (before safety walkers)

| Order | Pass | Module | Role |
|---|---|---|---|
| 1 | `const_fold` | `const_fold.rs` | Fold pure literal arithmetic (`2 + 3` → `5`, `!true` → `false`) |
| 2 | `peephole` | `peephole.rs` | Expression-level rewrites — `x + 0`, `x * 1`, `x == x`, etc. |
| 3 | `abs_idiom` | `abs_idiom.rs` | Statement-pair — recognises `if x<0 { x = -x }` as `abs(x)` |
| 4 | `array_idioms` | `array_idioms.rs` | `for i { a[i] = c }` → `HirStmtKind::ArrayFill`; `for i { dst[i] = src[i] }` → `ArrayCopy` |
| 5 | `escape_promote` | `escape/` | Marks non-escaping allocations as stack — see [`escape-promote.md`](escape-promote.md) |

See [`arithmetic-folds.md`](arithmetic-folds.md) for const_fold + peephole + abs_idiom grouped.
See [`array-idioms.md`](array-idioms.md) for memset/memcpy recognition.

## Post-check transforms (after safety walkers)

| Order | Pass | Module | Role |
|---|---|---|---|
| 6 | `inline_trivial` | `inline_trivial.rs` | Substitutes small pure callees inline. **Skipped by LSP** |
| 7 | `strength_reduce` | `strength_reduce.rs` | `x * 2^k → x << k`, `x % 2^k → x & (2^k-1)`, etc. |
| 8 | `dce` | `dce.rs` | Drops unused `let` bindings + unreachable statements |
| 9 | `uninit_alloc` | `uninit_alloc.rs` | Skips calloc zero-fill when `let arr = T[N]` is fully overwritten — codegen swaps for `malloc` |
| 10 | `monotonic_break` | `monotonic_break.rs` | Rewrites `for { if !flag { … flag = true on cond … } }` as `for { if flag break; … }` — see [`monotonic-break.md`](monotonic-break.md) |
| 11 | `slot_class` | `slot_class.rs` | Final storage-class annotation per local. Runs **last** — see [`slot-class.md`](slot-class.md) |

See [`structural.md`](structural.md) for dce + inline_trivial + uninit_alloc + strength_reduce grouped.

## Why the split

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` didn't expose. Inlining must therefore **follow** the safety walkers.

Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against — a walker sees a better HIR to decide on.

## `slot_class` last rationale

Runs last to see the post-inline shape. Otherwise, a local that seemed to escape before inlining could appear clean after — and we'd miss the stack-promote opportunity.

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — full pipeline
- [`../pipeline/config.md`](../pipeline/config.md) — how LSP disables some passes
- [`escape-promote.md`](escape-promote.md) — escape algorithm in detail
