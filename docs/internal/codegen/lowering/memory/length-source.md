# Length source — where a bounds guard reads the length

**What.** The three ways a buffer's length reaches a bounds guard, how sema classifies each access, and what codegen does with each class.

**Why.** A guard compares an index against a length. If the guard and the address it protects read two different lengths, a passing guard can still let an `inbounds` address reach past the end. The length source is therefore stamped on each access beside its bounds policy, and both the guard and the address read that one stamp.

**How.** `HirLenSource` rides every indexed access and every `arr.length`. Lowering writes it from the receiver type through `hir_builder::bounds::len_source_of`. `hir_analyses::length::len_source` completes it from the declaring local. Codegen matches the enum and derives nothing from `receiver.ty`.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| `.length` | `mem/index/length.rs` | `array_len` |
| Runtime header load | `mem/index/length.rs` | `load_dynamic_array_len` |

## The three classes

| `HirLenSource` | Meaning | Codegen |
|---|---|---|
| `Const(n)` | a compile-time element count | the guard compares against the constant `n` |
| `Header` | the runtime length in the `[capacity \| length]` header, at offset `ARRAY_LEN_OFFSET` (`-8`) from the user pointer | the guard compares against a load of that word |
| `Unknown` | a receiver with no length: a scalar `HeapOwned<T>` or a raw `ptr<T>` | no guard, and the address is unchecked by design |

## How sema completes the stamp

```text
receiver type ──► len_source_of  (lowering: Const / Header / Unknown)
                       │
                       ▼
declared count (BufferCounts)?
        │
        ├── Trusted(n) ──► Const(n)   wins over Header
        ├── Rebound    ──► Header     never Unknown
        └── none       ──► the lowering stamp stands
```

- A local declared with a compile-time buffer size carries `static_buf_count`.
  Read through `axle_sema_facts::place::counts::BufferCounts`, a count the body
  never re-binds **wins** over `Header`. The two describe the same buffer, and a
  compile-time length lets LLVM's SCEV drop a guard that a loaded length cannot.
- A re-bound local's count is refused by the door. A re-binding may shrink the
  buffer, and the stale count would then be **larger** than the real length, the
  one direction that removes a guard an overrun needs. Such an access is
  downgraded to `Header`, not to `Unknown`, because the buffer still has a header.

## The three readers

Codegen reads the same stamp in three places, and they treat `Unknown` differently
on purpose.

| Reader | On `Unknown` | Why |
|---|---|---|
| an indexed access (`mem::index`) | emits no guard | the receiver has no length to check against |
| `arr.length` (`mem::index::length::array_len`) | loads the header | sema-synthesised nodes (idiom rewrites, machine frame release) carry the default stamp on a buffer that does have a header |
| a hoisted precheck (`stamped_array_len`) | a typed internal error | the hoist takes only accesses whose length it can read. An unstamped source there means the stamp and the hoist gate have drifted |

A typed internal error is preferred to a fallback here. A fallback that loads a
header anyway would let a precheck read a word off a buffer that carries none.

## The header load and `!invariant.load`

The `Header` load carries `!range` and no `!invariant.load`. The metadata says the word at `ptr - 8` is unchanged wherever it is dereferenceable, and the allocator returns the block before the header is written.

Claiming it let LLVM answer the first length read from a zero-filling allocation's zero and delete the header stores that follow, in every program, with or without a `realloc` grow. The full argument is in [`../../optimization/metadata.md`](../../optimization/metadata.md).

What stays is the representation's own fact: a count is never negative, so
`load_dynamic_array_len` states `!range [0, i64::MAX)`. That is what lets the
loop header's signed compare and the guard's unsigned one read as the same test.

## A folded copy that was guarded keeps its guard

When a copy that carried checked accesses is replaced by a grow, sema stamps `CopyBounds::Checked` on the `HirReallocSource`. `mem/realloc_guard.rs` then emits one comparison before the grow.

It compares the count the loop ran to against the smaller of the old length and the new count, and aborts at that index as the loop would have. The old length of a null buffer is `0`, read through a slot that is always loadable rather than the word before null.

Codegen reads the stamp and the count sema proved stable, and decides neither.

## Precheck hoisting

The same stamp rides `HirArrayLen` and `HirBoundsPrecheck`. A program therefore
cannot guard an access against one length while reading another for the same
buffer. An unstamped source on a precheck is the typed error described above.

## Static count and the `.length` read

The completion writes the index surface and the two lengths of a checked bulk copy. `static_buf_count` is **not** folded into `arr.length` in general. A guard wants the largest index the allocation admits.

A `.length` read wants the value the program observes. Keeping them apart means a `.length` that is not already `Const` loads the header, the live value, so the two can never silently disagree over a loop.

The exception is `FixedLengths`: `.length` of a frame-resident `new T[k]` or an array literal whose local is never re-bound is stamped `Const`, which leaves no header load to order against the allocation-site store.

## Dynamic and static element counts in the type

For `T[N]`, a `T[N]` filled with a value, and `new T[N]` locals, the count is stamped on `HirLocal::static_buf_count`. Sema reads it through `BufferCounts` (`axle_sema_facts::place::counts`) for its length and bounds proofs; codegen does not read the field.

The layout helpers live under `axle_codegen_lowering/src/aggregates/array/`. `axle_codegen_lowering/src/types/array_storage.rs` is a different table: `ElementStorage` says how a slot holds its element, the slot type and the two conversions read it, and only `Bool` is widened, between `i1` and `i8`.

Guard: `crates/6-tools/axle_cli/tests/integration/array_length_range_ir.rs`, `field_len_ir.rs` and `realloc_idiom_ir.rs`.

## Reading the code

| Question | Where |
|---|---|
| Which class does this access carry? | `hir_builder/bounds/mod.rs`, `len_source_of` |
| Which class after the local is known? | `hir_analyses/length/len_source.rs` |
| Is the count still stable? | `axle_sema_facts/src/place/counts.rs`, `BufferCounts` |
| What does the guard compare against? | `mem/index/gep.rs`, `discharge_bounds` |
| What does the header load claim? | `mem/index/length.rs`, `load_dynamic_array_len` |
| The realloc guard | `mem/realloc_guard.rs` |

## See also

- [`addressing.md`](addressing.md) — the index GEP and the bounds guard that read this stamp
- [`array-layout.md`](array-layout.md) — the header the length lives in
- [`../../../sema/analyses/lowering-stamps/bounds-and-length.md`](../../../sema/analyses/lowering-stamps/bounds-and-length.md) — the stamp's writer and readers
- [`../loops.md`](../loops.md) — the hoisted prechecks that read this stamp

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| The `Header` load is reloaded after any store LLVM cannot prove disjoint | it carries no `!invariant.load`, which the allocation-then-header-store order forbids | a per-buffer fact from sema that the load is dominated by the header store |
