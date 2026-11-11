# Length source — where a bounds guard reads the length

**What.** The three ways a buffer's length reaches a bounds guard, how sema classifies each access, and what codegen does with each class.

**Why.** A guard compares an index against a length. If the guard and the address it protects read two different lengths, a passing guard can still let an `inbounds` address reach past the end. The length source is therefore stamped on each access beside its bounds policy, and both the guard and the address read that one stamp.

**How.** `HirLenSource` rides every indexed access and every `arr.length`. Lowering writes it from the receiver type through `hir_builder::bounds::len_source_of`. `hir_analyses::length::len_source` completes it from the declaring local. Codegen matches the enum and derives nothing from `receiver.ty`.

## The three classes

| `HirLenSource` | Meaning | Codegen |
|---|---|---|
| `Const(n)` | a compile-time element count | the guard compares against the constant `n` |
| `Header` | the runtime length in the `[capacity \| length]` header, at offset `ARRAY_LEN_OFFSET` (`-8`) from the user pointer | the guard compares against a load of that word |
| `Unknown` | a receiver with no length: a scalar `HeapOwned<T>` or a raw `ptr<T>` | no guard, and the address is unchecked by design |

## How sema completes the stamp

```
receiver type ──► len_source_of  (lowering: Const / Header / Unknown)
                       │
                       ▼
local's static_buf_count?  ──yes──► Const(count)   wins over Header
                       │ no
                       ▼
          re-bound local (buf_count)?  ──yes──► Header   never Unknown
```

- A local declared with a compile-time buffer size carries `static_buf_count`,
  which **wins** over `Header`. The two describe the same buffer, and a
  compile-time length lets LLVM's SCEV drop a guard that a loaded length cannot.
- A re-bound local drops its static count (`buf_count`). A re-binding may
  shrink the buffer, and the stale count would then be **larger** than the real
  length, the one direction that removes a guard an overrun needs. Such an
  access is downgraded to `Header`, not to `Unknown`, because the buffer still
  has a header.

## The three readers

Codegen reads the same stamp in three places, and they treat `Unknown` differently
on purpose.

| Reader | On `Unknown` | Why |
|---|---|---|
| an indexed access (`mem::index`) | emits no guard | the receiver has no length to check against |
| `arr.length` (`mem::index::length::array_len`) | loads the header | sema-synthesised nodes (idiom rewrites, async frame release) carry the default stamp on a buffer that does have a header |
| a hoisted precheck (`stamped_array_len`) | a typed internal error | the hoist takes only accesses whose length it can read. An unstamped source there means the stamp and the hoist gate have drifted |

A typed internal error is preferred to a fallback here. A fallback that loads a
header anyway would let a precheck read a word off a buffer that carries none.

## The header load and `!invariant.load`

The `Header` load carries `!invariant.load` only while the header is write-once.
The metadata says the word at `ptr - 8` never changes. The `realloc` grow path
(`mem/new_array.rs`, `__axle_runtime_buffer_realloc`) rewrites exactly that word,
in place when the allocator can extend the block, and by moving it otherwise. With
the metadata attached, LLVM could answer a post-grow guard from a pre-grow load,
at an address the grow was entitled to move.

So `load_dynamic_array_len` attaches the metadata only when
`read::program::array_header_is_write_once` holds. That predicate reads
`HirProgram::has_buffer_realloc`, which the realloc pass raises when a stamp
lands, not when the pass runs. The question is asked of the whole program, not of
the buffer, because a length load names an address codegen cannot trace back to
the allocation that produced it. The two errors cost different amounts. One grow
anywhere removes the metadata from every length load, which costs one reload per
guard. The opposite error reads through a freed block.

## A folded copy that was guarded keeps its guard

When a copy that carried checked accesses is replaced by a grow, sema stamps
`CopyBounds::Checked` on the `HirReallocSource`. `mem/realloc_guard.rs` then emits
one comparison before the grow. It compares the count the loop ran to against the
smaller of the old length and the new count, and aborts at that index as the loop
would have. The old length of a null buffer is `0`, read through a slot that is
always loadable rather than the word before null. Codegen reads the stamp and the
count sema proved stable, and decides neither.

## Precheck hoisting

The same stamp rides `HirArrayLen` and `HirBoundsPrecheck`. A program therefore
cannot guard an access against one length while reading another for the same
buffer. An unstamped source on a precheck is the typed error described above.

## Static count and the `.length` read

The completion writes the index surface only. `static_buf_count` is **not** folded
into `arr.length`. A guard wants the largest index the allocation admits. A
`.length` read wants the value the program observes. Keeping them apart means a
`.length` that is not already `Const` loads the header, the live value, so the two
can never silently disagree over a loop.

## Dynamic and static element counts in the type

For `T[N]`, a `T[N]` filled with a value, and `new T[N]` locals, the count comes
from `HirLocal::static_buf_count`. Codegen then emits the typed `[N x T] [0, i]`
GEP rather than the flat `T [i]` shape, which keeps SCEV on the `i64` induction
path. The layout helpers live under `hir_codegen/aggregates/array/`.
`hir_codegen/types/array_storage.rs` is a different table: it widens the `Bool`
element between `i8` and `i1`.

## Reading the code

| Question | Where |
|---|---|
| Which class does this access carry? | `hir_builder/bounds/mod.rs`, `len_source_of` |
| Which class after the local is known? | `hir_analyses/length/len_source.rs` |
| Is the count still stable? | `hir_analyses/length/buf_count.rs` |
| What does the guard compare against? | `mem/index/gep.rs`, `discharge_bounds` |
| When does the header load carry `!invariant.load`? | `mem/index/length.rs`, `load_dynamic_array_len` |
| The realloc guard | `mem/realloc_guard.rs` |

## See also

- [`addressing.md`](addressing.md) — the index GEP and the bounds guard that read this stamp
- [`array-layout.md`](array-layout.md) — the header the length lives in
- [`../../../sema/analyses/lowering-stamps/bounds-and-length.md`](../../../sema/analyses/lowering-stamps/bounds-and-length.md) — the stamp's writer and readers
- [`../loops.md`](../loops.md) — the hoisted prechecks that read this stamp

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| The `Header` load is emitted with no `!invariant.load` whenever the program has any realloc stamp | the metadata is program-wide, so one grow costs every length load its hint | a per-buffer write-once fact, if a length load could be traced to its allocation |
