# Loop and function-call facts

**What.** Three stamps that decide how a loop is unrolled and vectorised, whether
its iterations get their own arena scope, and whether a function's implicit tail
expression is returned.

**Why.** Each one changes the emitted loop shape. An unroll directive that is
wrong costs speed, but an arena scope that is wrong frees memory a later iteration
still reads. The tail stamp decides whether a value reaches `ret`, and a wrong
answer there is invalid IR. Codegen reads each fact and never re-derives it
(CONV-001).

**How.** Each stamp is written by one sema pass and read by one codegen function:

```text
loop_unroll      ──▶ HirLoopMeta.unroll_directive  ──▶ loops::vectorize_hint_from_directive ──▶ !llvm.loop metadata
loop_arena_scope ──▶ HirLoopMeta.arena_per_iteration ──▶ loops::HirLoopBuilder::with_arena_scope ──▶ mark / reset at each exit
tail_expr        ──▶ HirFunction.tail_expr_returns  ──▶ functions::emit_body::lower_body        ──▶ tail ret or fall-through
```

## The stamps at a glance

| Stamp | Field | Writer pass | Reader (codegen) | Meaning |
|---|---|---|---|---|
| `loop_unroll` | `HirLoopMeta.unroll_directive: LoopUnrollDirective` | `hir_analyses::loops::loop_unroll` | `loops::vectorize_hint_from_directive` | how the loop is unrolled or vectorised |
| `loop_arena_scope` | `HirLoopMeta.arena_per_iteration`, `HirLoopMeta.arena_finalizers_per_iteration` | `hir_analyses::memory::loop_arena_scope` | `loops::HirLoopBuilder::with_arena_scope`, `ctx::emit_state::LoopContext` | each iteration rewinds the arena at its exits |
| `tail_expr` | `HirFunction.tail_expr_returns: bool` | `hir_analyses::effects::tail_expr` | `functions::emit_body::lower_body` | the implicit tail value is routed into a real `ret` |

## `loop_unroll`

Combines the source-level `@vectorize` or `@unroll` annotation with the heuristic
detectors into one sema-decided directive per loop. The detectors cover a small
trip count, a nested loop, a non-affine indexed read, and a strided-scatter shape.

Stamps `meta.unroll_directive` on the shared `HirLoopMeta` that every loop payload
carries (`HirForOfStmt`, `HirWhileStmt`, `HirDoWhileStmt`, `HirForLoopStmt`). The
variants are:

| Variant | Emitted as (`!llvm.loop`) | Produced when |
|---|---|---|
| `Inherit` | nothing; LLVM decides | no rule applies (the default) |
| `Source(hint)` | the author's `@vectorize` / `@unroll` | the source annotation is present; it always wins |
| `Disable` | `llvm.loop.unroll.disable` | a small `0..K` range wraps a heavy inner loop |
| `Boost(n)` | `llvm.loop.unroll.count = n` | a gather loop (random access) or a vector main loop earns the boost |
| `NoVectorize` | `llvm.loop.vectorize.enable = false` | the trip count is provably below the vector floor, or the loop is a strided scatter |

The rules run in order and stop at the first yes. For a `for-of`:

1. the source annotation;
2. a small `0..K` range over a heavy inner loop, which is `Disable`;
3. a trip count below the vector floor, which is `NoVectorize`;
4. a non-affine indexed read in a cheap, call-free body, which is `Boost`;
5. otherwise `Inherit`.

For a `while`, `do-while` or C-style `for` there is no induction local, so the
random-access boost never applies. The rules are the annotation, the trip-count
floor, the vector main loop that `auto_vectorize` emitted (which gets the interleave
boost), a strided scatter, and then `Inherit`. The pass runs after `auto_vectorize`,
so it, not the transform, decides the vector loop's interleave factor.

**The read-modify-write target.** The non-affine-read detector counts a
read-modify-write target as a read. Examples are `a[v] += 1`, `a[v]++`, and the
`a[v] = a[v] OP x` long-hand that sema rebuilds into the same node. The slot is
loaded before it is stored, which is exactly the cache-missing load the boost covers.
A plain store target (`a[v] = x`) does not count, because nothing is loaded through it.

### When the random-access boost is withheld

A non-affine read earns `Boost(RANDOM_ACCESS_UNROLL_FACTOR)` only if the body also
passes the `body_earns_boost` gate
(`crates/2-sema/axle_sema/src/hir_analyses/loops/loop_unroll/boost_cost.rs`):

- **No call site.** A call is a sequencing point the extra copies cannot overlap,
  and every copy duplicates it. A table built from a libm routine
  (`t[i] = x.pow(2.4)`) is the typical loss. SIMD vector builtins are inline
  instructions and do not count.
- **Cost at most `RANDOM_ACCESS_BOOST_BODY_COST_MAX`.** Cost is the number of
  statements plus expressions in the body, nested loops included. In a large body the
  index-then-load chain is a small share of what is copied, so the factor only grows
  the code. Inlining clones such loops, which multiplies it.

Which way "conservative" runs:

- **Withholding** costs memory-level parallelism on a small cache-missing loop that
  holds a call, or runs just over the bound.
- **Granting** costs code size and instruction-cache pressure.
- The bound sits above the widest histogram loop in
  `tests/bench/algorithms/nucleotides`, so the shape the boost exists for keeps it.
  **Unverified:** the loop widths the bound is compared against were not measured here.
- A source `@unroll` or `@vectorize` hint is decided first and ignores both gates.

The boost is held by
[`gather_unroll_boost_ir.rs`](../../../../../crates/6-tools/axle_cli/tests/integration/gather_unroll_boost_ir.rs):
a small gather loop keeps `llvm.loop.unroll.count`, and a large-body loop has none.

## `loop_arena_scope`

Stamps `meta.arena_per_iteration` on a loop whose body allocates into the arena
without leaking a reference past the iteration boundary. Codegen then takes the mark inline,
from the arena's thread-local globals (it emits no call to `axle_arena_mark`), and rewinds at
every exit of the body: a bare cursor rewind on the common path, with a call to
`axle_arena_reset_to_mark` only when the scope spilled into a new chunk. The peak arena
footprint stays bounded by one iteration. See
[`../../../memory/tiers/arena.md`](../../../memory/tiers/arena.md).

The pass also stamps `arena_finalizers_per_iteration` in the same breath. That flag
is implied by `arena_per_iteration` and never independent of it: a rewind that
recycles storage must also run the teardowns registered in that storage.

**The qualification rule.** A body qualifies when all of these hold:

1. it contains at least one `ArenaAlloc`, since otherwise the wrap is wasted IR;
2. it contains no `return` and no `throw`, since either exits the function carrying
   live arena state, and the reset must wait for the function exit;
3. no arena value escapes the iteration. An escape is an assignment to a local
   declared outside the body, a call argument, an aggregate, a borrow, or a cast.

Bodies that fail the rule keep `arena_per_iteration = false`. The function-exit rewind
still bounds total memory, just not per iteration.

**An arena value is detected by origin, not by type.** Auto-promotion
(`escape::arena::promote`) rewrites a `HeapAlloc` to an `ArenaAlloc` but keeps the
original `HeapOwned<T>` annotation. A type-only test is therefore blind to every
auto-promoted value, which is the dominant case. A value is arena when it flows from
an `ArenaAlloc` node (directly, or through a `Cast`, `Local`, `Field`, `Index`,
`Deref` or `AddrOf` chain), or when it carries the explicit `HirType::ArenaRef` type.
Without the origin gate, a value smuggled to an outer local would be freed by the
per-iteration reset and then read on the next iteration: a use-after-free.

## `tail_expr`

Stamps `HirFunction::tail_expr_returns`: `true` when the body ends in an implicit tail
expression (`body.result`) whose value must be routed into a real `ret`. The condition
has three parts:

- the declared `return_type` is non-`Unit`;
- the promoted `effective_return_type` is non-`Unit`;
- the tail itself yields a value. A tail that yields nothing does not qualify.

The third part is not a formality. A block's trailing statement lands in `result`
whatever it is, and a `match` whose arms all return yields nothing. Stamping it `true`
would route the arms' `Unit` into an `i32` return, which is malformed IR.

The pass runs after `main_signature`, because it reads `effective_return_type`. A
`void main` is promoted to `i32 main`, but its `return_type` stays `Unit`. So the tail
of `fn main() : void { … }` remains a statement, not a return value.

Codegen's `lower_body` reads the field and chooses the tail-return path or the
fall-through default-return path. It does not re-derive the choice from `body.result`
and the two return types.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md): the master index of stamps
- [`bounds-and-length.md`](bounds-and-length.md): loop trip-count bounds, consumed by `loop_unroll`
- [`../tail-call-inline.md`](../tail-call-inline.md): `tail_call` and `inline_decision`
- [`../../../codegen/lowering/control-flow.md`](../../../codegen/lowering/control-flow.md): codegen loop lowering

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Random-access detector inside some expression shapes | a read under a `StructInit` field or an allocation-count sub-expression is not seen, so the boost is missed. The detector's walk is conservative, so this under-detects and never over-detects | `hir_analyses::loops::loop_unroll::random_access`, in its expression walk |
