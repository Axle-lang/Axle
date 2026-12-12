# axle_common

The words and numbers two phases have to agree on, and nothing else.

A constant here exists because **sema and codegen would otherwise each keep
their own copy**, and two copies of a threshold or a symbol name are a drift
channel: the compiler routes an allocation by one value and emits it by
another, or the linker resolves a name the runtime no longer exports. Neither
failure has a diagnostic. That is the whole reason this crate sits at the
bottom of the graph.

The position machinery — `Span`, `SourceId`, `SourceMap` — is
**not** here. It lives in the sibling [`axle_diagnostics`](../axle_diagnostics/),
and this crate re-exports none of it.

## What is here, by the job it does

**The ABI surface** — `abi/`. Every `__axle_*` symbol name, the mangling that
derives one, and the RTTI tag a class's qualified name maps to. Codegen imports
these constants; a hand-typed literal is refused by `axle_internal_lint`'s
`inline-symbol-literal` (CONV-005). The RTTI half has to agree across separately
compiled units, which is why it is a table and not a convention. Not every name
here is a codegen one: `abi::io_symbol` holds the two runtime IO entries the
stdlib socket seam reaches by C symbol, which no compiled program names — they
live here so the stdlib's `extern` block and the runtime's definitions answer to
one spelling.

**Shared vocabulary** — `lang`, `int_kind`, `target`, `node_id`, `vectorize`,
`word`, `word_access`, `span_width`. A word two phases use is
defined once: `OwnershipKind` and its `retains_argument()`, an integer's width
and signedness with the arithmetic that follows, what a compilation target *is*
(`target/`: its identity, the `@target` predicate, the host's SIMD feature set,
the relocation model), the `@vectorize` annotation carried from source to loop
metadata, a machine word's size and byte order, the table of the
word-access intrinsics (surface name, builtin, guard), and the width a hoisted
bounds precheck forms its span in.

**Shared numbers** — `limits`, `layout`, `strength_reduce`. The routing
thresholds sema decides by and codegen emits by, where a field of an aggregate
sits, and the magic-multiply constants that replace a division. A local copy of
one of these is refused by `axle_internal_lint`'s `inline-threshold` rule (CONV-007).

**Mechanisms with no domain of their own** — `id_alloc`, `hashing`, `journal`,
`profiling`, `redact`, `edit_distance`. A monotonic id minter, a SplitMix64
finaliser, an opt-in record of what a compilation observed, the per-pass time
and RSS behind `axle build --verbose`, byte-range blanking over a source text,
and the Levenshtein "did you mean" every diagnostic suggestion shares. Each is
generic machinery several phases reuse, and none of them names an Axle concept.

`contract_tests` is the odd one: cross-crate ABI and layout assertions, kept
here because here is where both sides of each contract are declared.

## What it may not become

Pure data and lookup tables. No I/O, no `inkwell`, no phase logic — a function
that *decides* something belongs to the phase that decides it. Every id is a
newtype rather than a bare `u32` (CONV-016), so a `TypeId` cannot be passed
where a `LocalId` is expected.

## See also

- [`docs/internal/overview/crate-layout.md`](/docs/internal/overview/crate-layout.md) — the layering and R-01…R-09
- [`.claude/rules/CONVENTIONS.md`](/.claude/rules/CONVENTIONS.md) §2 — the single-source-of-truth rules these tables exist to serve

## License

Part of the Axle Runtime Library: `AGPL-3.0-only WITH AdditionRef-Axle-Runtime-Exception`. A program the Axle compiler builds
may be released under any license; see
[`LICENSE-RUNTIME-EXCEPTION`](/LICENSE-RUNTIME-EXCEPTION).
