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

### Affine is not enough: the index must survive being asked twice

`classify` was written for `random_access`, which *reads* a verdict to stamp an
unroll directive. Nothing there re-emits anything, so its catch-all — an
unmodelled shape, and an argument-less call, read as `Invariant` — is a lost
boost and nothing worse.

This pass re-emits. The lookahead materialises the index expression once inside
the shifted value and once inside the comparison that clamps it, so a recognised
gather evaluates it **three times per iteration** counting the real access. Read
as a licence to duplicate, that catch-all stops being benign:
`table[index[bump(j)]]` classifies affine — a call folds over its arguments —
and the hint would call `bump` twice more per iteration.

So `recognise::rematerialisable` asks the question separately, as a closed
whitelist: literals, bindings, `self`, and pure arithmetic / casts over them.
Loads and calls are refused, and the default is refusal. Combined with the
affine test, the only binding that can appear is the induction variable itself.

## What it emits

At the head of the loop body, before the gather it anticipates:

```
prefetch( table[ index[ ((j+D) as u64 < len(index) as u64) ? (j + D) : 0 ] ] );
```

`D` is `axle_common::limits::PREFETCH_DISTANCE` — a count of *iterations*, not a
size. What it has to cover is memory latency measured in cycles, which does not
vary between machines the way a cache size does; it was swept over four
distances spanning two orders of magnitude and sits in a broad flat optimum.

The lookahead is **clamped, not guarded**, and that clamp is what lets the inner
read carry `BoundsCheckPolicy::Elided`: the index is in `[0, len)` by
construction, so a guard would trap on nothing and cost a block.

**One comparison tests both ends, because it is unsigned.** Read as `u64`, a
negative `j + D` is a value above `2^63`, so a single `<` against the length
rejects a lookahead that ran off either end — below the buffer and past it —
with one instruction. Signed, the same lone `<` accepts a negative index and
hands it to a read carrying `Elided`: an unguarded load below the buffer.

*This is a boundary worth knowing about beyond this pass:* the request is made
by **type**, not by stamp. `hir_analyses::scalar_signedness` is the single
declared producer of `HirCmpBinary::signedness`, it runs in the analyses phase
after every transform, and it re-derives the field from `unified_ty` — so an
`Unsigned` minted on an `i64` node is overwritten with `Signed` before codegen
reads it. The two `as u64` reinterprets (`CastKind::Reinterpret`: the same 64
bits, read the other way) are what make the claim survive, and any other
minting pass wanting an unsigned operation has to do the same.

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

A *literal* count answers `Const(n)` rather than `Header`: the two describe the
same buffer, the constant is the more precise description and folds the whole
size test at compile time, and it is the same answer `HirLocal::static_buf_count`
carries for that site — so the length the guard weighs and the one the GEP shape
is picked from cannot come out different. Codegen reads that one field for both,
through `IndexAccess::hinted`.

That recovery is deliberately narrower than `len_source`'s and is **not a second
opinion about bounds**: nothing here can remove a guard or widen one. The only
thing it decides is whether a hint fires, and its refusal is "no hint".

A stack or arena tier reachable from a `malloc<T>(…)` site is what would break
it — the header read would be the eight bytes below a frame slot. That is why
the premise is written down beside the code that rests on it.

## Only what the body runs anyway

The hint is inserted at `body.stmts[0]`, so it may only re-materialise what the
body reaches on its **own** path. `recognise::Scan` descends through
straight-line statements and through operators that evaluate every operand — and
into nothing else: not an `if`, a nested loop, a `try`, a `defer`, nor the arms
of a ternary or a short-circuit.

A gather under a branch is refused, and the reason is not that the hint would be
wasted. It would be a **different program**: `if (d != 0) { table[index[j / d]] }`
divides by zero from a position the guard does not cover, and a buffer the branch
declares is not even in scope there. Both were reachable, and both are locked by
samples in the corpus.

## The refusals, and where to read them

Ten, filed as `Subject::Prefetch` decisions — one verdict per `for … of` loop,
anchored on its iterable. The `axle_why` tool reports them with
`target: not:prefetch`, each naming the missing premise and what would supply
it:

| Blocker | The premise |
|---|---|
| `LoopNamesNoInduction` | a destructuring `for` names no single variable, and every question is asked of one |
| `NoIndexedReadOverALocalArray` | the body holds nothing shaped like a gather |
| `AccessAlreadyWalksInStep` | the hardware prefetcher already has the line |
| `IndexIsNotAnArrayRead` | `table[v]` has one `v`, not a sequence |
| `IndexArrayNotReadInStep` | the index array is itself read somewhere the loop does not determine, so there is no `j + D` to shift |
| `IndexWalkNotRematerialisable` | it walks in step, but cannot be *evaluated again* |
| `ReceiverDeclaredInsideTheLoop` | the buffer is not in scope where the hint goes |
| `ElementTypeNotScalar` | an owning element opens teardown decisions the hint has no reason to touch |
| `IndexElementNotInteger` | those are not indices |
| `BufferLengthNotEstablished` | no extent to weigh, no bound to clamp into |

A gather **outside** a loop files nothing at all — there is no next iteration to
anticipate, so no decision was taken.

## Guards

- `hir_passes/gather_prefetch/tests.rs` — recognition, all ten refusals, the
  length stamps reaching the minted nodes, the re-materialisation clause in both
  directions, and the journal.
- `tests/samples/compile_pass/optimize/gather_prefetch_hints_a_scattered_read.axle`
  and `…_leaves_an_affine_read_alone.axle` — the end-to-end shapes, compiled and
  run by the CONV-034 corpus and by `opt_floor_equivalence`.
- `axle_cli/tests/gather_prefetch_opt.rs` — the emitted IR at `-O2`: the hint is
  present on the gather and absent on the refusals, the size test travels with
  it, and the host query sits outside the loop. Plus every sample run at `-O0`,
  `-O1` and `-O2` **with the hint forced on** through `AXLE_LLC_BYTES`.

  That forcing is the non-vacuity half. The corpus-wide `opt_floor_equivalence`
  runs each binary with no override, so the size test weighs the sample's table
  against the runner's real cache — and a sample big enough to exceed a
  last-level cache is unfit for a suite that runs on every push. Unforced, both
  levels take the suppressed path and agree by never exercising the transform.
