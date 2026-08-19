# `gather_prefetch` — anticipating the one load the hardware cannot

Pass: `axle_sema::hir_passes::gather_prefetch` (`recognise.rs` + `mod.rs`).
Row: post-check table, `PassTier::Optimise`, `requires = ["auto_vectorize"]`.
Toggle: `TransformsToggle::gather_prefetch`. Off under `PipelineConfig::for_lsp()`.

## What it recognises, and why each half

```
for (i of 0..n) {
    total = total + table[index[i]];
}
```

`index[i]` walks in step and the hardware prefetcher has it. `table[…]` does
not: the address of the next iteration's load is a value this iteration has not
read yet, so the core stalls on it. Past the last-level cache that stall *is*
the loop.

The recognised shape is `table[index[j]]`, and each half is required for its own
reason:

- **the outer index is scattered** — that is what makes the load unpredictable
  and therefore worth anticipating;
- **the inner index is affine** — that is what makes anticipating it *possible*:
  the value at `j + D` is a shift of an expression the pass can re-materialise,
  where a scattered inner index would have to be run forward to be known.

Both classifications come from `hir_analyses::loop_unroll::scatter_index::classify`,
which answers about the whole index expression rather than testing whether it is
*spelled* as a bare local — so `table[seq[i] * 4 + seq[i + 1]]` and
`table[k]` (`let k = seq[i] …`) classify alike.

`table[v]` for a plain non-induction local is scattered too, and is refused for
exactly that reason: there is no `v` at `j + D` to read.

## What it emits

At the head of the loop body, before the gather it anticipates:

```
prefetch( table[ index[ (j + D) <u len(index) ? (j + D) : 0 ] ] );
```

`D` is `axle_common::limits::PREFETCH_DISTANCE` — a count of *iterations*, not a
size. What it has to cover is memory latency measured in cycles, which does not
vary between machines the way a cache size does; it was swept over four
distances spanning two orders of magnitude and sits in a broad flat optimum.

The lookahead is **clamped, not guarded**. The comparison is unsigned, so one
instruction rejects a negative `j + D` and an overlarge one alike, and the select
that follows is branch-free. That clamp is what lets the inner read carry
`BoundsCheckPolicy::Elided`: the index is in `[0, len)` by construction, so a
guard would trap on nothing and cost a block.

The *outer* index is not clamped and does not need to be — its address is only
hinted at, and codegen forms it without an `inbounds` claim.

## Where the threshold is not

**Nothing here decides whether the hint fires.** A hint pays above the host's
last-level cache and costs by a comparable margin below it, and that cliff
belongs to the machine *running* the program, not the one that compiled it. A
constant in the compiler would be one development box written into the language.

So this pass decides only which gathers qualify **by shape**; codegen emits the
size test, against a figure `axle_runtime::host::llc` reads off the host — see
[`../../codegen/lowering/memory.md`](../../codegen/lowering/memory.md).

## The length, and why it is not simply read off the receiver

The size test weighs `len(table) × sizeof(elem)`, so the minted access must
carry a `HirLenSource` — codegen reads a stamp, never a shape (CONV-001).

The stamp is copied off the real access the hint shadows: same receiver, same
buffer, same truth. But that is not enough on its own, and the gap is the shape
the feature exists for. **A table big enough for a prefetch to pay is a table
whose count is not a literal.** Such a buffer carries no
`HirLocal::static_buf_count`, so `hir_analyses::len_source` — which runs later
and completes the stamp *from* that count — has nothing to complete; and by the
time an index node is built its receiver types as `HeapOwned<T>` rather than
`T[]`, which `hir_builder::bounds::len_source_of` answers `Unknown` for.

So `recognise::Buffers` recovers a length from the **declaring initialiser**: a
local declared by `malloc<T>(count)` always carries the `[capacity | length]`
header, because `alloc_routing::decide_malloc_array` routes such a site to
`LibcMalloc` or `HugeAlloc` and to nothing else, and both allocate
`payload + ARRAY_HEADER_SIZE`. A local the body **re-binds** is excluded — the
declaration is evidence about the binding it initialised, not about a name.

That recovery is deliberately narrower than `len_source`'s and is **not a second
opinion about bounds**: nothing here can remove a guard or widen one. The only
thing it decides is whether a hint fires, and its refusal is "no hint".

A stack or arena tier reachable from a `malloc<T>(…)` site is what would break
it — the header read would be the eight bytes below a frame slot. That is why
the premise is written down beside the code that rests on it.

## The refusals, and where to read them

Eight, filed as `Subject::Prefetch` decisions — one verdict per `for … of` loop,
anchored on its iterable. `axle_why --target not:prefetch` reports them, each
naming the missing premise and what would supply it:

| Blocker | The premise |
|---|---|
| `LoopNamesNoInduction` | a destructuring `for` names no single variable, and every question is asked of one |
| `NoIndexedReadOverALocalArray` | the body holds nothing shaped like a gather |
| `AccessAlreadyWalksInStep` | the hardware prefetcher already has the line |
| `IndexIsNotAnArrayRead` | `table[v]` has one `v`, not a sequence |
| `IndexArrayNotReadInStep` | the lookahead cannot be re-materialised |
| `ElementTypeNotScalar` | an owning element opens teardown decisions the hint has no reason to touch |
| `IndexElementNotInteger` | those are not indices |
| `BufferLengthNotEstablished` | no extent to weigh, no bound to clamp into |

A gather **outside** a loop files nothing at all — there is no next iteration to
anticipate, so no decision was taken.

## Guards

- `hir_passes/gather_prefetch/tests.rs` — recognition, the eight refusals, the
  length stamps reaching the minted nodes, and the journal.
- `tests/samples/compile_pass/optimize/gather_prefetch_hints_a_scattered_read.axle`
  and `…_leaves_an_affine_read_alone.axle` — the end-to-end shapes, compiled and
  run by the CONV-034 corpus and by `opt_floor_equivalence`.
- `axle_cli/tests/gather_prefetch_opt.rs` — the emitted IR at `-O2`: the hint is
  present on the gather and absent on the refusals, the size test travels with
  it, and the query is hoisted out of the loop. Plus both sides of the guard
  run, forced through `AXLE_LLC_BYTES`.
