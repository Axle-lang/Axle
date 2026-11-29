# Perf runtime — Arena: growth & chunk geometry

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** perf — the growth geometry of the arena (chunk size, growth factor, alignment, freelist reuse)

A **new** lens compared with `sprint-11/PERF_RUNTIME_ALLOCATOR` (which covered the inlining of the bump fast path, the legacy path `axle_arena_allocate`, the pooling of big allocations and the triple `with_state` of `reset_to_mark`). Here we look **only** at the *geometry*: the fixed chunk size, the absence of a growth factor, the systematic over-alignment, the fragmentation at the chunk join and the freelist cap. Read-only, no edit, no `bench` run — figures `(à confirmer)`. File (at the time of the sheet): `crates/4-runtime/axle_runtime/src/mem/arena.rs`, since split into `mem/arena/{chunk,bump,mod}.rs`.

---

## Summary

The arena has a **flat, non-adaptive** geometry: every chunk is exactly `CHUNK_SIZE = 64 KiB` (`mem/arena/chunk.rs:23`), every allocation is rounded to `ALIGN = 16` (`chunk.rs:28`), the freelist keeps at most 8 chunks (`MAX_FREELIST_CHUNKS`, `chunk.rs:36`). This choice protects the simplicity of the inlined fast path (a constant mask, a constant cap) — it is deliberate and sound for the dominant case. The costs appear only at the **two extremes**: scopes that exceed 64 KiB pay a cascade of 64 KiB `malloc` **without geometric doubling** (each overflow = a new chunk plus a round of the slow path), and small allocations (`i8`, `bool`, small structs) waste up to 15 bytes of alignment each. None of these costs is a bug; they are granularity trade-offs that become visible on atypical arena-heavy workloads.

| Severity | Subject |
|---|---|
| S2 | No geometric growth of chunks: a scope above 64 KiB makes N `malloc` of 64 KiB in cascade, without enlarging the chunk size |
| S3 | Fragmentation at the chunk join: the unused tail of the active chunk (up to ~64 KiB) is abandoned as soon as a request no longer fits |
| S3 | `ALIGN = 16` unconditional: every small allocation (`i8`/`bool`) rounded to 16 bytes → pure internal fragmentation |
| S3 | Freelist capped at 8 chunks: a scope with more than 8 live chunks is re-allocated at each iteration of a loop `arena { … } reset` |
| S4 | `align_up`: the `saturating_add` guard was replaced by a plain `+`, justified by a `CHUNK_SIZE` bound held at each call site |

---

## Findings

### [S2] — `mem/arena/chunk.rs:23`, `mem/arena/bump.rs:130` (pre-split `arena.rs:91,428-490`) — no growth factor; cascade of 64 KiB chunks

**Problem.** `CHUNK_SIZE` is a frozen constant (`chunk.rs:23`). When an arena scope needs more than 64 KiB of simultaneous live data, it never "grows" the geometry: each time the bump cursor overflows the active chunk, `axle_arena_alloc_slow` (`bump.rs:130`) **pops a chunk from the freelist or allocates a new chunk** at the frozen `CHUNK_LAYOUT` (`chunk.rs:58`) — always the same size. A scope that allocates 512 KiB of small objects therefore makes about 8 rounds of the slow path, 8 `malloc` of 64 KiB, 8 `Vec::push` into `chunks`. Geometric allocators (Rust's `Vec`, most bump arenas of the `bumpalo` type) **double the block size** at each expansion, bringing the number of `malloc` from O(size/64 KiB) to O(log size). Here the flat geometry makes the number of allocation system calls **linear** in the size of the scope's working set.

**Why it costs.** Each round of the slow path is not free: `with_state` (TLS access + closure), `freelist.pop()` or `ArenaChunk::new()` (system `alloc`), `chunks.push` (possible reallocation of the chunk `Vec`). On an arena scope that builds a large request-scoped graph (the target use case of the arena, cf. `memory/tiers/arena.md`), this is an O(N) cost where O(log N) would suffice. The inlined fast path, for its part, stays fast **inside** a chunk — the cost is purely at the chunk **boundaries**, whose frequency is fixed by the flat size.

**Correction.** Introduce a geometric growth of the chunk size: the slow path allocates a chunk of `max(CHUNK_SIZE, next_power_of_2(active_chunks) * CHUNK_SIZE)` (capped). Careful — this touches the contract of the inlined fast path: `@axle_arena_chunk_end` is a **byte cap, an offset and not an address** (doc in `mem/arena/mod.rs`), and the fast path compares offset against offset — `new_cur <= end` where `end` is today the constant `CHUNK_SIZE`, the pointer being formed only afterwards by `base + aligned`. The global is indeed *loaded* and not inlined as a constant, so a variable `end` does not change the emitted IR. The hard point is elsewhere: `axle_arena_mark` (`mem/arena/mod.rs:149`) encodes the cursor on 32 bits (`ARENA_MARK_CURSOR_MASK`) but **not** the size of the active chunk, and the slow path as well as `reset_to_mark` write `CHUNK_SIZE` directly into `*out_end` — which would break with chunks of variable size. Variable geometry therefore requires storing the size of the surviving chunk (read from `chunks.last()`) rather than the constant. It is a **local runtime fix** (no sema decision), but not trivial — to do only if an arena-heavy `bench` exhibits the cascade. `(à confirmer par bench)`.

**Ref.** `chunk.rs:23` (`CHUNK_SIZE`), `chunk.rs:58` (`CHUNK_LAYOUT`), `bump.rs:130` (slow path, one fixed chunk per overflow), `mod.rs:149` (`axle_arena_mark`, without chunk size), and the two hard-coded writes of `CHUNK_SIZE` into `*out_end` at `bump.rs:185` and `mod.rs:263` — the obstacle to variable geometry. The doc comment at the pre-split `:407-408`, which speaks of a "`chunk_base + CHUNK_SIZE`", is itself out of date: the value written is an offset.

---

### [S3] — `mem/arena/bump.rs` (pre-split `arena.rs:462-482`) — fragmentation at the chunk join (abandoned tail)

**Problem.** When the active chunk no longer has room for the current request, the slow path **does not use** the residual space: it allocates or recycles a new chunk and serves the request from offset 0 of that new chunk (pre-split `arena.rs:476-482`: `align_up(0, ALIGN)` then `base.add(aligned)`). The tail of the previous chunk — from 1 byte up to nearly `CHUNK_SIZE` — is lost until the next `reset`. A scope that allocates objects of, say, 40 KiB: the first fits (0→40 KiB), the second overflows (40 KiB + 40 KiB > 64 KiB) → new chunk, **24 KiB lost** at the join. On a series of allocations close to half the chunk size, internal fragmentation at the join approaches 40 %.

**Why it costs.** This is an inherent characteristic of bump allocators that do not split one allocation over two chunks (correct — an object must be contiguous). The cost is over-consumption of memory (RSS) and, indirectly, more `malloc` of chunks (hence it reinforces S2). It is *not* a bug — just the price of the flat geometry at 64 KiB granularity: the closer the object size is to `CHUNK_SIZE/2`, the more waste at the join grows.

**Correction.** Two levers, both optional: (1) a larger chunk size (covered by S2) dilutes the waste relative to the join; (2) route "medium" objects (close to `CHUNK_SIZE/2`) to the dedicated big-allocation path rather than waste half a chunk. Neither is justified without a memory profile that exhibits the pattern. `(à confirmer)`.

**Ref.** pre-split `arena.rs:462-482` (new chunk served from offset 0, previous tail not reused).

---

### [S3] — `mem/arena/chunk.rs:28` (pre-split `arena.rs:100,306-315`) — `ALIGN = 16` unconditional

**Problem.** Every arena allocation is rounded to 16 bytes (`chunk.rs:28`, applied by `align_up` at `chunk.rs:118` and by the mask `~(ALIGN-1)` emitted inline by codegen). A one-byte object (`i8`, `bool`, a small enum) therefore consumes 16 bytes of cursor; an `i32` also consumes 16. The internal fragmentation is up to 15/16 for small scalars.

**Why it costs.** The 16 alignment is required for the types that need it (SIMD `i8x16`, `f64` pairs, `i128`) and for a uniform ABI — it is a simplicity choice that keeps the fast path to a single constant mask. The number is shared: `ALIGN` is `limits::ARENA_ALIGN` (`chunk.rs:28`, `axle_common/src/limits.rs:311`), the same value codegen puts in its mask `!(ARENA_ALIGN - 1)`, so the runtime and the emitted code read one constant (`contract_tests.rs` keeps the cross-check). But for a scope that allocates a flood of small scalars (for example a tree of `{tag: i8}` nodes), 15 bytes of every 16 are padding — which hastens reaching the chunk boundary (reinforces S2) and inflates RSS.

**Correction.** A per-allocation alignment driven by the type (`align_of<T>`) instead of the constant 16 would be the clean fix — but it is a **sema decision**: the fact "this object needs an alignment of A" must be stamped on the HIR and read by codegen to emit the correct mask `~(A-1)`, instead of a hard-coded 16. This moves the mask from a constant to a field. Cost/benefit is unfavourable for the common case (most arena objects are structs of at least 16 bytes), and the inlined fast path loses its constant. To be documented as a sema lead, **not** a runtime patch (CONV-001). `(à confirmer)`.

**Ref.** `chunk.rs:28` (`ALIGN`), `chunk.rs:118` (`align_up`), `axle_common/src/limits.rs:311` (`ARENA_ALIGN`), `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/arena_alloc.rs:173` (the emitted mask).

---

### [S3] — `mem/arena/chunk.rs:36` (pre-split `arena.rs:108,610-616,861-867`) — freelist capped at 8 chunks

**Problem.** `MAX_FREELIST_CHUNKS = 8` (`chunk.rs:36`). An `axle_arena_reset` or `axle_arena_reset_to_mark` recycles up to 8 chunks into the freelist and **deallocates the rest** (pre-split `arena.rs:610-616` and `:861-867`). A loop `while (…) { arena Foo(); … 700 KiB … reset }` where each iteration lives on more than 8 chunks (more than 512 KiB) gives back 8 chunks to the freelist and returns the others to the system (`dealloc`) — then the next iteration re-`alloc`s them. The pool thus covers only the first 512 KiB of a scope; beyond that, each iteration pays `malloc`+`free` on the excess.

**Why it costs.** The cap is a deliberate and documented **anti-leak protection** (pre-split `arena.rs:102-108`): without it, a pathological loop would pin an unbounded freelist memory. The price: an arena-heavy scope (more than 512 KiB live) in a tight loop does not recycle its chunks beyond 8 and falls back on the system allocator for the excess on each turn. 512 KiB is "plenty for realistic arena-heavy workloads" according to the comment — true for the targeted case, false for a scope that builds a large graph of tens of MiB per request.

**Correction.** Make the cap adaptive (a high-water mark: retain up to the number of chunks actually used at the recent peak, with a higher absolute ceiling) would recycle the full working set of a stable scope without pinning the memory of a one-off peak. Alternatively, expose the cap through `axle_common::limits` (CONV-007) to tune it per target. To be conditioned on a `bench` that shows the re-allocation in a loop. `(à confirmer)`.

**Ref.** `chunk.rs:36` (cap), pre-split `arena.rs:102-108` (cap and its rationale), `:596,610-616` (`axle_arena_reset`), `:818,861-867` (`axle_arena_reset_to_mark`).

---

### [S4] — `mem/arena/chunk.rs:118` (pre-split `arena.rs:306-315`) — `align_up`: the `saturating_add` has gone

**Finding.** `align_up` now emits the pure mask `(offset + (align - 1)) & !(align - 1)` (`chunk.rs:118`), the same as the inlined fast path (doc in `mod.rs`). The `saturating_add` guard against an offset close to `usize::MAX` was replaced by a **bound argument**, documented at the pre-split lines `:307-313`: every call site guards `offset ≤ CHUNK_SIZE` before reaching it — `legacy_try_alloc` only stores into `legacy_cursor` an `end ≤ CHUNK_SIZE` checked afterwards, and `axle_arena_reset_to_mark` rejects any mark whose cursor field exceeds `CHUNK_SIZE` before writing it back.

This is the fix that the sprint-11 finding [P2] (`legacy_try_alloc`) traced. The legacy path `axle_arena_allocate` (pre-split `arena.rs:516`) still exists and stays outside the hot inlined bump. No action here.

**Ref.** `chunk.rs:118` (pure mask and the bound argument), pre-split `:516` (the legacy path).

---

## Synthesis

| Severity | Count | Items |
|---|---|---|
| S2 | 1 | No geometric growth (cascade of 64 KiB chunks, `bump.rs:130`, `chunk.rs:23`) |
| S3 | 3 | Abandoned tail at the join (`bump.rs`); `ALIGN=16` unconditional (`chunk.rs:28`); freelist capped at 8 (`chunk.rs:36`) |
| S4 | — | `align_up`: pure mask, guard replaced by a documented bound (`chunk.rs:118`) |

**Verdict.** The arena geometry is **flat by design**, and it is the right default: it keeps the inlined fast path to a constant mask and a constant cap — the structural advantage of Axle. No finding is a bug; all are granularity trade-offs that only bite at the extremes (scopes ≫ 64 KiB or a flood of scalars ≪ 16 bytes). The only lever with a real potential impact is **S2 (geometric growth)**, but it is blocked by the encoding of `axle_arena_mark`, which does not carry the chunk size, and by the two hard-coded writes of `CHUNK_SIZE` into `*out_end` — a non-trivial fix to start only after an arena-heavy bench proves it. Everything else (alignment, freelist, join) is a matter of orientation, to be touched only on measurement. **Nothing to correct without a profile; to protect: the constancy of the fast path, the offset-and-not-address semantics of `@axle_arena_chunk_end` (test `test_reset_to_mark_writes_offset_end_not_address`, `mem/arena/mod.rs:635`), the anti-leak freelist cap, the single `limits::ARENA_ALIGN` read by both the runtime and codegen.**

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Geometric chunk growth (S2), with the tail-at-join lever (S3) | Not started (needs a bench; the mark encoding does not carry the chunk size) | `mem/arena/bump.rs` (`axle_arena_alloc_slow`), `mem/arena/mod.rs` (`axle_arena_mark`, `reset_to_mark`), `mem/arena/chunk.rs` | §953 |
| Adaptive freelist cap (S3) | Not started (needs a bench of a re-allocating loop) | `mem/arena/chunk.rs` (`MAX_FREELIST_CHUNKS`) | §954 |
| Per-type alignment instead of `ALIGN = 16` (S3) | Not started (a sema fact is required first) | the HIR alignment stamp (sema), then the mask emitted by codegen | §955 |
