# Loop and function-call facts

Three stamps coordinate loop optimization and tail-expression handling.

## `loop_unroll`

Combines the source-level `@vectorize` / `@unroll` annotation with
the heuristic detectors (small-trip + nested loops, non-affine
indexed reads, strided-scatter shapes) into a single sema-decided
directive.

Stamps `meta.unroll_directive: LoopUnrollDirective` (on the shared
`HirLoopMeta` carried by every loop payload — `HirForOfStmt`,
`HirWhileStmt`, `HirDoWhileStmt`, `HirForLoopStmt`). Variants encode small-trip +
nested loops, non-affine indexed reads, and strided-scatter shapes.
Codegen reads the variant at the latch and translates to
`!llvm.loop.unroll.count` / `!llvm.loop.vectorize.enable` /
`!llvm.loop.unroll.disable`.

The non-affine-read detector counts a **read-modify-write target** —
`a[v] += 1`, `a[v]++`, and the `a[v] = a[v] OP x` long-hand sema rebuilds
into the same node — as one of those reads: the slot is loaded before it is
stored, which is exactly the cache-missing load the boost exists to cover. A
*plain* store target (`a[v] = x`) is not: nothing is loaded through it.

## `loop_arena_scope`

Stamps `meta.arena_per_iteration: bool` (`HirLoopMeta`) on loop variants whose body
allocates into the arena without leaking refs past the iteration
boundary. Codegen wraps the body between `axle_arena_mark()` and
`axle_arena_reset_to_mark(mark)` so peak arena RSS stays bounded by
one iteration's footprint. See [`../../../memory/tiers/arena.md`](../../../memory/tiers/arena.md).

Conservative : any loop that observably leaks an arena value past the
iteration (returned, thrown, stored in a local declared outside the body,
passed as a call argument, or embedded in an aggregate / behind `&` / through a
cast) does NOT get the stamp — the function-level arena reset still releases it
at function exit. An "arena value" is detected by **origin, not by the
`ArenaRef` type**: `escape::arena::promote` rewrites `HeapAlloc` → `ArenaAlloc`
while keeping the original `HeapOwned<T>` annotation, so a type-only test is
blind to every auto-promoted value (the dominant case). A value is arena when it
flows from an `ArenaAlloc` node (directly or through a `Cast` / `Local` /
`Field` / `Index` / `Deref` / `AddrOf` chain), or carries the explicit
`HirType::ArenaRef` type.

## `tail_expr`

Stamps `HirFunction::tail_expr_returns: bool` — `true` when the body
ends in an implicit tail expression (`body.result`) whose value must be
routed into a real `ret`, i.e. both the declared `return_type` and the
promoted `effective_return_type` are non-Unit. Codegen's `lower_body`
reads the field to choose the tail-return path vs the fall-through
default-return path, instead of re-deriving the shape from
`body.result` + the two return types. Must run **after**
`main_signature` (it reads `effective_return_type`; `void main`
promoted to `i32 main` still keeps `return_type == Unit`, so the tail
of `fn main() : void { … }` stays a statement, not a return value).

## See also

- `../lowering-stamps.md` — the master index
- `bounds-and-length.md` — loop trip-count bounds
- [`../tail-call-inline.md`](../tail-call-inline.md) — `tail_call` + `inline_decision` decisions
- [`../../../codegen/lowering/control-flow.md`](../../../codegen/lowering/control-flow.md) — codegen loop lowering
