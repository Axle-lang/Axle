# `narrowChecked<T>(x)` — a cast that is control flow

**What.** The checked integer narrowing: `narrowChecked<T>(x)` yields `x` as `T` when the target holds the value, and traps otherwise.

**Why.** A narrowing that silently truncates is a wrong value with no diagnostic. The check is a shape, not a conversion: up to two compares, a cold abort block that never returns, and the narrowed value on the path that resumes. It is therefore lowered as control flow, apart from the ordinary value conversions in `expr/casts.rs`.

**How.** `expr/narrow_guard.rs` decides which bounds the source can miss and calls the kernel's `guard_int_window`, which owns the guard skeleton. The trap receives its operands through the constants of `axle_common::abi::narrow_trap`.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Route a `Cast` | `expr/casts.rs` | `lower` |
| Checked narrowing | `expr/narrow_guard.rs` | `checked_narrow` |

## The pipeline of one check

```text
 CastKind::CheckedIntNarrowing
        │
        ▼
 checked_narrow ──► which bounds can the source miss?  (IntWindow)
        │
        ▼
 guard_int_window ──► compare(s) ─► cold block: call axle_panic_narrow
        │                               (value, min, max, reading)
        ▼
 match_int_width ──► the narrowed value
```

The runtime symbol is `axle_panic_narrow` (`symbol::PANIC_NARROW`). Each guard branch carries the `BranchProfile::RuntimeErrorGuard` weights.

## Which bounds can be missed

The answer is a question about the two types, not about the value. The kernel
compares each source window against each target window and emits a compare only
where the source can fall outside the target.

| Source | Target | Lower bound missed? | Upper bound missed? | Compares |
|---|---|---|---|---|
| `u32` | `u8` | no (source floor is `0`) | yes | 1 |
| `i32` | `u8` | yes (negative values) | yes | 2 |
| `i64` | `i8` | yes | yes | 2 |
| `u8` | `i16` | no | no | none: sema does not emit the kind here, and the lowerer reports an internal error if it sees one |

Sema emits the kind only where a check can fail. A window that holds every source
value reaching this lowerer is reported as an internal error, so a drift between
the sema decision and the type windows is loud.

The target is always a plain integer type: this is the explicit `T::exact(x)`.

A bounded integer (`i32<0..28>`) is a contract sema proves, so a `CheckedIntNarrowing` whose target declares a window is refused here as an internal error — the window proof withdraws every store check it shows to hold, and `E0820` refuses the rest ([`../../sema/analyses/value-range.md`](../../sema/analyses/value-range.md#declared-windows--a-premise-and-its-proof)).

## The guard

```text
%x  = <source value>
%lo = icmp <pred> %x, <target.min in source width>   ; only when the source can go below
br i1 %lo, label %narrow.panic, label %narrow.hi
narrow.hi:
%hi = icmp <pred> %x, <target.max in source width>   ; only when the source can go above
br i1 %hi, label %narrow.panic, label %narrow.ok
narrow.panic:                                        ; cold, unreachable after the call
call trap(value, window, reading)
unreachable
narrow.ok:
%r  = trunc / sext / zext %x to T
```

The shape is a sketch: the label names are the `LL_NARROW_*` constants in `labels/`.

Guard: the tests of `expr/narrow_guard.rs`.

## Why the compares run in the source's width and signedness

The compares run in the **source's** width, against the target's bounds widened
into it, under the **source's** signedness. A negative `i32` must read as below a
`u8`'s zero. An unsigned compare would read it as a very large value and let it
through. That case is the reason the intrinsic exists, so the predicate is read
from the source, never from the target.

## Two compares, not one `or`

Each bound gets its own guard. The abort block is cold, so a second branch costs
nothing a correct execution takes, and each trap names in the IR which bound was
missed. A single `or` would merge the two and lose that.

## The trap's words

`narrow_trap_args` hands the runtime four `i64` words: the refused value, the window's
minimum and maximum, and the reading word `axle_common::abi::narrow_trap` defines. The
runtime takes them apart with those same constants, so the encoding lives in
`axle_common` on both sides, not in a literal here.

## Reading the code

| Question | Where |
|---|---|
| Which bounds does this source miss? | `expr/narrow_guard.rs`, `checked_narrow` |
| Which compare and which abort block? | `axle_codegen_llvm_kernel/src/builder/guards/window.rs`, `guard_int_window` |
| What does the trap receive? | `narrow_trap_args` and `axle_common::abi::narrow_trap` |
| What does a window that holds everything do? | `IntWindow::holds_all_of`, refused as an internal error |

## See also

- [`control-flow.md`](control-flow.md) — the other control-flow shapes
- [`narrow-convert.md`](narrow-convert.md) — the conversions that answer `null` or saturate instead of trapping
- [`../types/type-mapping.md`](../types/type-mapping.md) — the integer widths the windows are built from
- [`../types/labels.md`](../types/labels.md) — the `LL_NARROW_*` labels

## Limits / Uncabled

None recorded on this page.
