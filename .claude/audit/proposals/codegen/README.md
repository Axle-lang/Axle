# `codegen/` — `axle_codegen`: leftovers and trait dispatch

> Last review: 2026-11-29

Four plans, all **viable** and independent. Three are leftovers of the rule "sema decides, codegen transcribes"; only one changes an emitted shape.

| File | Subject | Status |
|---|---|---|
| [`coverage-gap-hardening.md`](coverage-gap-hardening.md) | two silent-failure channels: nullable ranges, `array_storage` width | **viable** — two local fixes (a `peel_nullable`, a `debug_assert!`) |
| [`codegen-transcriber-residue.md`](codegen-transcriber-residue.md) | `#[allow(unused_imports)]` compatibility aliases, `coerce_numeric`, `LoopShape` | **viable** — the two alias blocks and the callers of `coerce_numeric` are still there |
| [`codegen-unwind-consolidation.md`](codegen-unwind-consolidation.md) | leftover of the ordered unwind chain: `return` and `throw` read the same list, the loop exit copies its order by hand | **viable, reduced** |
| [`trait-global-vtables.md`](trait-global-vtables.md) | replace the trait-dispatch `switch` with a global vtable array | **viable, bounded gain** — the RTTI tag is a sparse hash: a table indexed by tag has no size |

## Resumption order

`coverage-gap-hardening` (the smallest, no risk) → `codegen-transcriber-residue` → `codegen-unwind-consolidation` → `trait-global-vtables` (the only one to change the emitted IR, so the only one to require a measurement before and after).

## What links them to `resource-audit/`

None of these plans touches measurement. But `codegen-unwind-consolidation` specifies the order of teardown, which the resource analysis reads to know *when* a block is released on a `throw` path ([`../resource-audit/03-analyse-statique.md`](../resource-audit/03-analyse-statique.md), rule `throw` / `catch`).
