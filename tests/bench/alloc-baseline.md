# Allocation baseline

What the bench set asks the allocator for, measured with `axle build
--alloc-stats -O2` (see [`.claude/docs/overview/introspection.md`](../../.claude/docs/overview/introspection.md)).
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
- **More frees than allocs is not a bug.** A static string literal lives in
  read-only data and is never allocated, but every binding that holds one still
  reaches the release path at scope exit, where the tag makes it a no-op. Those
  calls are counted: they are calls the program made. `hashmap_string` allocates
  500 028 buffers and performs 700 028 releases for exactly that reason.

## The set

| Bench | allocs | bytes | frees | reallocs | mean | dominant band |
|---|---|---|---|---|---|---|
| word_freq_topk | 3 000 030 | 53 477 054 | 3 200 030 | 0 | 17 | **8 = 3 000 000** |
| hashmap_string_owned | 500 034 | 46 298 362 | 1 000 034 | 0 | 92 | **8 = 500 000** |
| hashmap_string | 500 028 | 16 992 567 | 700 028 | 0 | 33 | **8 = 500 000** |
| hashmap_mixed | 74 354 | 746 808 752 | 74 354 | 0 | 10 043 | 256/1024/4096 = 14 400 each |
| strmap_intensive | 40 049 | 3 333 248 | 20 049 | 20 000 | 83 | **32 = 40 000** |
| set_jaccard | 70 | 93 193 728 | 70 | 0 | 1 331 338 | spread |
| lru_cache | 23 | 18 683 440 | 23 | 0 | 812 323 | spread |
| hashmap_int | 22 | 34 909 280 | 22 | 0 | 1 586 785 | spread |
| hashset_intensive | 22 | 18 481 632 | 22 | 0 | 840 074 | spread |
| lzw_compress | 25 | 86 560 912 | 25 | 0 | 3 462 436 | spread |
| arraylist_intensive | 19 | 33 554 672 | 1 | **18** | 1 766 035 | geometric, one per doubling |
| rabin_karp_multi | 15 | 32 786 720 | 15 | 0 | 2 185 781 | spread |
| sliding_window_distinct | 11 | 20 092 992 | 11 | 0 | 1 826 635 | spread |
| sort_int | 3 | 32 000 112 | 2 | 1 | 10 666 704 | 8 MiB x 2 |
| nucleotides | 2 | 136 262 144 | 2 | 0 | 68 131 072 | 128 MiB x 1 |
| arena_micro | — | — | — | — | — | allocates in the arena (uncounted) |
| shared_rc_micro | — | — | — | — | — | allocates in the shared tier (uncounted) |

## What it says

**The set splits in two, and only one half has a problem.**

Thirteen of the seventeen benches allocate *fewer than a hundred times* for
tens of megabytes. Their buffers are large, few, and long-lived: the geometric
growth of a collection, one buffer per phase. There is no allocation problem
there and no recycler would find one — `nucleotides` moves 136 MB in two calls.

Four benches allocate in the millions, and they have one shape in common: a
tiny block, in the 8..32-byte band, taken and released per element.
`word_freq_topk` takes three million of them at a mean of 17 bytes.

**The growth idiom is already handled.** `arraylist_intensive` performs 18
reallocs for 19 allocations, and `strmap_intensive` 20 000 for 40 049: sema's
realloc-idiom recogniser rewrites the stdlib's malloc + copy + free growth into
`realloc`, so a doubling can extend the block in place instead of copying it.
That lever is spent, not available.

**The uniform tiny block is the target.** Millions of same-sized short-lived
allocations are exactly what a size-classed recycler collapses into a pointer
pop, and exactly what a denser object layout removes outright. That is the
signal the next phases are aimed at — and it is a stronger one than the static
reading predicted, because it is dominated by *strings*, not by class objects.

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
string buffer is not an owned child of anything, and the four benches that
allocate in the millions allocate *strings*. The two results are additive
because they target different halves of the same measurement.
