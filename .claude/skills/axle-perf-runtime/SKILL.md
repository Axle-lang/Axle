---
name: axle-perf-runtime
description: "Performance-hunt map of the runtime and the standard library hot paths — refcount and string leaves folded into user code (the native-IR-leaf fold), allocator tiers and block caches, array and string headers, task switching, hash and sort cores, StringBuilder, collection growth, I/O copies. Which functions sit on hot paths, whether they inline at -O2 and why not, which allocations in loops can go, and how a stdlib `.axle` body differs from a runtime Rust leaf for the optimiser. Use when a benchmark spends time in `axle_*` symbols, in an allocator, or in a collection."
---

# Performance hunting in the runtime and the stdlib

Part of `axle-guide-perf-hunt`. The runtime is an **opaque static
archive**: a call into it is a real call the optimiser cannot inline, so each hot symbol is either
folded into user code or costs a call. The stdlib is **Axle compiled by the same compiler**, so its
quality is the compiler's quality on real code.

## Read first

- @docs/internal/runtime/modules/native-ir-leaves.md — the **leaf fold**: a registry of self-contained Rust leaves compiled to host IR at build time and merged into every user module (`LeafFolding::Inline` = `available_externally`, so a call LLVM does not inline resolves to the linked definition; out-of-line for the rest). What is folded (shared alloc/free/dealloc/downgrade/upgrade, string length and byte reads, refcount) and **why the fold stops where it does** (e.g. `axle_weak_decrement` stays a real call).
- @docs/internal/runtime/modules/memory.md, @docs/internal/memory/runtime/{allocator-routing,block-cache}.md, @docs/internal/memory/tiers/ — tier choice, zeroing, the per-thread block cache.
- @docs/internal/stdlib/collections.md, @docs/internal/stdlib/text.md, @docs/public/internals/runtime-inlining.md, @docs/public/optimisations/memory-placement.md.
- @tests/bench/ (collections, strings, memory, concurrency, graphs) and `axle bench --compare cpp,rust`.

## Hot-path inventory (Section 6 of the report)

For each function a benchmark actually calls in its loop, record: **IR size**, **inlined at `-O 2`?**, if not **why** (opaque archive call, too large, `noinline`, no leaf entry), **should it get a leaf entry / an `#[inline]` equivalent / be simplified**, and the **costly pattern**:

- **Refcount**: atomic where sema proved thread-local (`RefcountAtomicity`); a retain/release pair around a call that LLVM cannot cancel; the drop-edge `fence`.
- **Strings**: header length reads, the static-literal tag mask, `StringBuilder.toString()` allocating each call, concatenation in a loop re-copying the prefix, hashing a string by byte call per byte instead of word reads.
- **Arrays and collections**: growth policy and copy (a grow that `realloc`s in place vs `malloc` + copy + free), per-access header read, hash probing width and mirror bytes, `removeAt`/insert shifting, sort scratch allocation and scatter passes, a list of owning elements permuted by copy rather than move.
- **Allocation**: zeroing a buffer the next loop overwrites (`new unzeroed` for scalar buffers filled in full), a small block that bypasses the per-thread cache, a huge request that should take the page tier, an allocation per iteration that escape analysis could confine.
- **Concurrency**: carrier and handle-space lookups per await, frame-pool misses, task switch cost, reactor wake-ups.
- **I/O and text**: per-byte syscalls or FFI calls, copies between buffers, line splitting that allocates per line.

## How to hunt

1. Profile first: `axle profile prog.axle --top 20` (instrumented, shape is real, absolute times are longer) or `--sample`; `--alloc-stats` for how many times each allocation site *ran*.
2. For each `axle_*` symbol in the hot list, check `.ll` at `-O 2` for a `call` versus an inlined body, and the leaf registry for an entry.
3. Read the **stdlib `.axle` body** of each hot collection method at `-O 2` like any user function — bounds guards that survive, header reloads, scalar tails (`axle-perf-sema`), `unsafe`/unchecked variants.
4. Compare with the Rust and C++ baselines in the same bench folder; the gap names the cost.

## Constraints

A leaf entry must stay **self-contained** (no TLS, no unwinding, no archive-private state) and **byte-identical to its linked body** so the inlined path and the fallback cannot drift. Never trade a correctness argument for a cycle: an owning-element container must still release exactly once. Rebuild `axle_cli` after a stdlib edit and the four staticlibs after a runtime edit before measuring, and build the shipped archives with `tools/scripts/build-libs.sh` before quoting a binary size.

## Reports

`.claude/audit/perf/PERF_RUNTIME_<subfolder>_<YYYY-MM-DD>.md`, `.claude/audit/perf/PERF_STDLIB_<module>_<YYYY-MM-DD>.md`, following the seven sections in `axle-guide-perf-hunt`.
