# Allocation baseline

What the bench set asks the allocator for, measured with `axle build
--alloc-stats -O2` (see [`docs/internal/overview/introspection.md`](../../docs/internal/overview/introspection.md)).
Regenerate with:

```bash
axle build tests/bench/<cat>/<name>/<name>.axle --alloc-stats -O2 -o <name>
./<name> 2>&1 >/dev/null | grep axle-alloc-stats
```

`hist` bands are labelled by the power of two the band starts at: `8=3000000`
means three million allocations of 8..15 bytes.

## What the counters cover

Every allocator entry the **compiled module** calls: the libc four (`malloc` /
`calloc` / `realloc` / `free`), the huge tier (`__axle_runtime_huge_alloc` and
its pair), and the string-buffer recycler (`axle_string_pool_alloc` / `_free`).
The redirect runs after every body has been folded into the module — the merged
bitcodes *and* the imported native leaves — because a fold that lands after it
reintroduces references the rename never saw. Two notes on reading the result:

- **Runtime-internal allocations are invisible.** The arena's chunks and
  `Shared<T>`'s blocks are allocated by Rust code inside the runtime staticlib,
  not by a call the module emits, so no module-level redirect reaches them.
  `arena_micro` and `shared_rc_micro` therefore report nothing — they are not
  allocation-free, they are allocation-*elsewhere*.
- **The set balances.** Every counted bench releases as many blocks as it
  allocates: `frees` equals `allocs` on each row. A bench that stops doing so
  has started to leak, or to free what it did not allocate, and the
  `alloc_balanced` sweep holds that line over the whole corpus.

## The set

| Bench | allocs | bytes | frees | reallocs | mean | dominant band |
|---|---|---|---|---|---|---|
| word_freq_topk | 150 030 | 13 718 124 | 150 030 | 0 | 91 | **8 = 150 000** |
| hashmap_string_owned | 500 034 | 46 298 362 | 500 034 | 0 | 92 | **8 = 500 000** |
| hashmap_string | 500 028 | 16 992 567 | 500 028 | 0 | 33 | **8 = 500 000** |
| hashmap_mixed | 72 554 | 746 707 952 | 72 554 | 0 | 10 291 | 256/1024/4096 = 14 400 each |
| strmap_intensive | 40 049 | 3 333 248 | 40 049 | 0 | 83 | **32 = 40 000** |
| set_jaccard | 70 | 93 193 728 | 70 | 0 | 1 331 338 | spread |
| lru_cache | 21 | 9 770 496 | 21 | 0 | 465 261 | spread |
| hashmap_int | 22 | 34 909 280 | 22 | 0 | 1 586 785 | spread |
| hashset_intensive | 22 | 18 481 632 | 22 | 0 | 840 074 | spread |
| lzw_compress | 25 | 86 560 912 | 25 | 0 | 3 462 436 | spread |
| arraylist_intensive | 19 | 33 554 672 | 19 | **18** | 1 766 035 | geometric, one per doubling |
| rabin_karp_multi | 15 | 32 786 720 | 15 | 0 | 2 185 781 | spread |
| sliding_window_distinct | 11 | 20 092 992 | 11 | 0 | 1 826 635 | spread |
| sort_int | 3 | 32 000 112 | 3 | 1 | 10 666 704 | 8 MiB x 2 |
| nucleotides | 2 | 136 262 144 | 2 | 0 | 68 131 072 | 128 MiB x 1 |
| arena_micro | — | — | — | — | — | allocates in the arena (uncounted) |
| shared_rc_micro | — | — | — | — | — | allocates in the shared tier (uncounted) |

## What it says

**The set splits in two, and only one half has a problem.**

Ten of the fifteen counted benches allocate *fewer than a hundred times* for
tens of megabytes. Their buffers are large, few, and long-lived: the geometric
growth of a collection, one buffer per phase. There is no allocation problem
there and no recycler would find one — `nucleotides` moves 136 MB in two calls.

Three benches allocate in the hundreds of thousands, and they have one shape in
common: a tiny block, in the 8..32-byte band, taken and released per element.

`word_freq_topk` takes 150 030 — one per *distinct* key rather than one per
update, because the copy a container makes of a key it stores is emitted on the
insert branch only, and `hir_passes::upsert_idiom` is what puts an insert branch
there. The full A/B is under "Result — the fused upsert" below.

**The growth idiom is already handled.** `arraylist_intensive` performs 18
reallocs for 19 allocations: sema's
realloc-idiom recogniser rewrites the stdlib's malloc + copy + free growth into
`realloc`, so a doubling can extend the block in place instead of copying it.
That lever is spent, not available.

**The uniform tiny block is the target.** Hundreds of thousands of same-sized short-lived
allocations are exactly what a size-classed recycler collapses into a pointer
pop, and exactly what a denser object layout removes outright. That is the
signal the next phases are aimed at — and it is a stronger one than the static
reading predicted, because it is dominated by *strings*, not by class objects.

The timings in the sections below were measured once, when each change landed,
and are not re-run with the counts above: read them as the size of an effect, not
as current figures. Allocation counts are the ones the table holds.

## Result — the string-buffer recycler

Routing both ends of the string buffer through a thread-local size-classed LIFO
(`axle_runtime::string_cache`), `-O3`, best of five, **interleaved** A/B:

| Bench | allocations | before | after | delta |
|---|---|---|---|---|
| word_freq_topk | 3 000 030 | 472 ms | 334 ms | **−29 %** |
| hashmap_string | 500 028 | 105 ms | 89 ms | **−15 %** |
| hashmap_string_owned | 500 034 | 164 ms | 166 ms | +1 % |
| strmap_intensive | 40 049 | 36 ms | 35 ms | −2 % |

The gain tracks allocation volume — 3 M, 500 k, 40 k — which is what separates a
real effect from a lucky run. `hashmap_string_owned` allocates as often as
`hashmap_string` and does not move, because its mean block is 92 bytes against
33: the larger the buffer, the more the `memcpy` dominates the allocation it
sits on.

**Measure interleaved.** A first pass timed all the "after" binaries and then
all the "before" ones and reported a uniform *regression* of 13 %. Nothing was
wrong with the build: the two groups ran on a machine in two different states,
one of them still settling from a toolchain rebuild. Alternating the pair inside
one loop is what made the numbers repeatable, and it reversed the sign of the
conclusion.

## Result — the child in the parent

The other half of the tiny-block problem is the one no recycler reaches: an
allocation that should not happen. `hir_analyses::field_inline` folds an owned
child into its parent when the child is created by the parent and never
observed apart from it, so `class Pair { a : Wrap; b : Wrap; }` is one object
rather than three.

Measured on a 2 M-iteration loop building a `Pair` per turn and reading both
children, `-O2` for the counts and `-O3` best-of-nine **interleaved** for the
time:

| | allocations | time |
|---|---|---|
| children folded in | 2 000 001 | 46 ms |
| children behind pointers | 6 000 001 | 106 ms |
| | **−67 %** | **−57 %** |

The control is the *same program*. Its only difference is a never-taken branch
that hands a child to a function — enough to disqualify the field, and nothing
the hot path executes. Comparing against a differently-written loop would have
measured the rewrite instead of the layout.

Both numbers come from one compiler. An A/B across two builds could not measure
this one: `--alloc-stats` is itself newer than the baseline the comparison would
need, so the "before" binary has no counters to read.

**What this does not reach.** The string-buffer band above is untouched by it: a
string buffer is not an owned child of anything, and the three benches that
allocate most often allocate *strings*. The two results are additive
because they target different halves of the same measurement.

## Where the next lever is, and where it is not

Three candidates were measured rather than argued. Two do not earn their cost;
the numbers are here so the next reader does not re-derive them.

### Counting allocations is not counting time

The recycler above already collapsed a string allocation into a pointer pop, so
*removing* one of those allocations now saves a pop and a `memcpy`, not a
`malloc`. Measured: **11.5 ns** per clone-and-release of a short string. That
reframes anything phrased as "N million allocations removed" — the honest unit
after a recycler lands is milliseconds, not counts.

### `word_freq_topk`, decomposed

`-O3`, best of five, against a variant whose `put` is skipped on an existing key:

| | ms |
|---|---|
| whole benchmark | 425 |
| the 2 800 000 redundant `put`s | 198 |
| — of which clone + reclaim (removable) | 32 |
| — of which second hash + probe + key compare | 166 |

The loop is `getOrDefault(w, 0)` then `put(w, c + 1)`: the idiomatic counter,
and it hashes and probes the same key **twice**. That second probe is 39 % of
the benchmark and no allocator work touches it.

- **Eliding the container's key copy on an overwrite** — a `ContainerMove`
  variant plus a callee-side clone on the insert path — buys the 32 ms line,
  **7.5 %**. `container_acquire`'s own module doc records two prior attempts at
  callee-side ownership, each of which produced a use-after-free.
- **Fusing the lookup/update pair into one upsert** buys both lines, and needs
  no change to the program. Landed as `hir_passes::upsert_idiom`; measured
  below.

### Result — the fused upsert

`-O3`, best of five, three paired rounds. The A/B withholds the five
`@upsert` annotations from `collections/hashmap.axle` and rebuilds, so the two
compilers differ by five declarations and nothing else:

| | before | after | delta |
|---|---|---|---|
| round 1 | 533 ms | 312 ms | −41 % |
| round 2 | 560 ms | 286 ms | −49 % |
| round 3 | 460 ms | 286 ms | −38 % |
| allocations | 3 000 030 | 150 030 | **−95 %** |

Both predicted lines arrive, and the allocation collapse is the larger surprise:
one copy per *distinct* key instead of one per update, because the pass leaves an
insert branch for `container_acquire` to put the copy in. The three rounds differ
more on the "before" side than the "after" — the unfused build spends its extra
time in the allocator, which is the part that varies with machine state.

### Inlining the `Shared<T>` block cache: measured, and declined

`axle_shared_cache_alloc` is an out-of-line call inside an otherwise inlined
leaf, because a standalone-compiled leaf cannot name a crate-local
`thread_local!`. Isolated, the difference is real:

| the cache operation alone | ns per alloc+free pair |
|---|---|
| out-of-line, TLS resolved per call | 1.55 |
| inlined, TLS hoistable out of the loop | 0.27 |

On the full Axle pair — allocate, construct, refcount, free — that is 3.7 ns
today and ~2.4 ns inlined, **−35 % on `Shared<T>` churn**. It is also 0 % here:
`word_freq_topk` allocates no `Shared<T>` at all.

It is declined on structure, not on the number. Codegen cannot simply hand the
leaf its globals: `available_externally` means two copies of the leaf exist and
only one sees them, so codegen would have to emit the *whole* path — including
the refcount header stores. The header layout would then be written down twice,
in `shared_obj.rs` and in emitted IR, on the hot allocation path. The arena
escapes this because what codegen owns there is a **cursor** — a number — while
Rust keeps the chunks and frees them. There is no equivalent split here: the
cache's head pointer *is* the ownership.
