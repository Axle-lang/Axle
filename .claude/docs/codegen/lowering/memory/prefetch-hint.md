# Prefetch hint — the one memory decision codegen takes at run time

**What.** How a gather's cache hint (`HirExprKind::Prefetch`) is lowered, and why its size test is a run-time check rather than a compile-time decision.

**Why.** Whether a hint pays depends on the last-level cache of the machine that runs the program, which no compiler can know. Below that size the line was already on its way and the hint is pure cost. Above it the stall is the loop, and the hint helps. The size test therefore has to be evaluated when the program starts, and it has to cost almost nothing per iteration.

**How.** Sema decides which gathers qualify and names the address (`hir_passes::loops::gather_prefetch`). `mem/prefetch.rs` compares the table's size with `__axle_llc_bytes()`, a runtime query, and emits the hint under that guard. The query is called once per function, from the entry block.

## What sema decided and what codegen does

| Sema decided | Codegen reads | Codegen decides |
|---|---|---|
| the node exists only for a gather that qualifies | the `Prefetch` node | nothing about qualification |
| the address: the place expression, lookahead already clamped | the child place | nothing about the address |
| the table's length | the `HirLenSource` stamp on the child | nothing about the length |
| one hint per loop | the node's position | nothing about frequency |
| (not decided) whether the table is larger than the cache | | the run-time size test |

## The emitted shape

```
  %bytes = <stamped length> * sizeof(elem)
  %llc   = call i64 @__axle_llc_bytes()        ; in the entry block, once per function
  br (%bytes >= %llc), prefetch.hint, prefetch.cont

prefetch.hint:
  call void @llvm.prefetch(<address>, …)
  br label %prefetch.cont
```

The `%llc` value is computed in the entry block. Every prefetch site reuses it, so
the loop body holds a compare and a branch and no call.

## Three things about that shape

| Property | Why it matters |
|---|---|
| The query is in the entry block, once per function | The entry block dominates every site and sits outside every loop. At `-O1`, which runs no LICM, a per-site call would stay in the loop and cost a call per iteration to decide something that cannot change. That is slower than emitting no hint. |
| The query is declared with the catalogue row `inaccessiblemem: readwrite`, `nounwind`, `nofree`, `nosync`, `willreturn` | The first call stores the answer, so the call is not pure and is not speculatable. The placement does not rest on the attribute: the entry block keeps the call out of every loop. The `axle_cli` test `gather_prefetch_opt` asserts the placement on the emitted IR, because a guard left in the body still answers correctly and a behavioural test cannot see it. |
| The comparison is signed | Both sides are non-negative in a real program. A table size that overflowed is nonsense, and signed comparison answers false there. Unsigned would read the wrap as a huge table and hint on it. |
| The address carries no `inbounds` | The index comes from the program's data. Under `inbounds`, LLVM may assume it is in range and fold against that assumption, including deleting the bounds check the real access still needs. |
| There is no bounds guard | A prefetch of an out-of-range address is a no-op on the hardware. A guard would cost a branch per iteration to prevent nothing. |

No branch weights are attached. Which way the test goes is a property of the host,
not of the program.

## The query

`__axle_llc_bytes` returns the size of the host's last-level data cache in bytes.
It returns `i64::MAX` when the size cannot be established. That answer makes
`table_bytes >= llc` false for every table, so the hint is suppressed rather than
misapplied. The runtime caches the answer after its first probe.

`AXLE_LLC_BYTES` overrides the answer. The `tests/samples` corpus runs each
gather program with the hint forced on, at every optimisation level. Without the
override, the size test would weigh the sample's table against the runner's real
cache, and one of the two paths would go untested on any machine where the table
landed on the other side.

## Reading the code

| Question | Where |
|---|---|
| The emitted shape | `mem/prefetch.rs` |
| The once-per-function query | `mem/prefetch.rs`, `host_cache_size` |
| The query's ABI name and attributes | `axle_common::abi::host_symbol::LLC_BYTES` |
| The runtime answer | `crates/4-runtime/axle_runtime/src/host/llc.rs`, `__axle_llc_bytes` |
| The sema pass that mints the node | `crates/2-sema/axle_sema/src/hir_passes/loops/gather_prefetch/` |
| The IR guard at `-O2` | `crates/6-tools/axle_cli/tests/gather_prefetch_opt.rs` |

## See also

- [`addressing.md`](addressing.md) — the GEP shape of the address the hint names
- [`length-source.md`](length-source.md) — the length stamp the size test reads
- [`../../../sema/transforms/gather-prefetch.md`](../../../sema/transforms/gather-prefetch.md) — the pass that mints the hint and its refusals
- [`../../../memory/runtime/allocator-routing.md`](../../../memory/runtime/allocator-routing.md) — runtime allocator design

## Limits / Uncabled

None recorded on this page. The size test is a property of the host by design.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The `tests/samples` corpus runs each gather program with the hint forced on, at every optimisation level | the corpus-wide `opt_floor_equivalence` runs each binary with no `AXLE_LLC_BYTES`; only the `gather_prefetch_opt` tests force the override, over five named gather samples at `-O0`, `-O1` and `-O2` (not every level) | wrong | `crates/6-tools/axle_cli/tests/gather_prefetch_opt.rs` (module comment on the corpus-wide harness) |
