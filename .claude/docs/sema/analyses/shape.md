# Shape analyses — arena_usage + ctor_init + loop_shape + main_signature

Four grouped analyses producing structural facts about a function.

## `arena_usage.rs`

Detects whether a fn touches a `HirExprKind::ArenaAlloc` anywhere. Caches on `EmitState::function_uses_arena`. Codegen emits `axle_arena_reset()` at return only for concerned fns — zero cost for arena-free fns.

See [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md).

## `ctor_init.rs`

Checks a constructor initialises all fields before return. Emits E0001 if a field stays uninit.

```axle
class Point {
    x : i32, y : i32

    constructor(a : i32, b : i32) {
        this.x = a;
        // E0001: this.y not initialized
    }
}
```

For classes `extends Parent`, also checks a `super(...)` is called first (unless Parent has a default ctor).

## `loop_shape.rs`

Walks every `for-of` / `for-in` body and stamps a single boolean:
`has_outer_continue` (true when the body contains a `continue` whose
target is this loop, traversing nested `if` / `switch` / `try` but
**not** nested loops). Stored on
`HirForOfStmt.has_outer_continue` / `HirForInStmt.has_outer_continue`.

Codegen consumes the flag in `loops/range.rs`:
- `has_outer_continue = true`  → emit a dedicated `update_bb` so the
  increment is reachable from a `continue`.
- `has_outer_continue = false` → fold the increment into the body's
  fall-through edge (one fewer BB, friendlier to LLVM).

The richer `LoopShape { Affine, Strided, RandomAccess, Generic }`
classification proposed in earlier drafts is **not** implemented;
`axle_hir::analysis::LoopShapeInfo` exists as a placeholder struct
but is not populated. The vectorize / unroll decision is owned by
`hir_analyses::loop_unroll` (see [`lowering-stamps.md`](lowering-stamps.md))
which stamps a `LoopUnrollDirective` on the loop ; codegen reads the
variant at the latch and attaches the matching `!llvm.loop` metadata.

## `main_signature.rs`

Checks / promotes the `main` signature:
- `fn main() : void` → promoted to `fn main() : i32` returning `0`
- `fn main() : i32` → left as-is
- `fn main(args : string[]) : i32` → requires argv infra (roadmap)

Needed because codegen emits an `__main` wrapper that calls `main` and returns an exit code to the OS.

## See also

- [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md)
- [`lowering-stamps.md`](lowering-stamps.md) — `loop_unroll`, `loop_arena_scope`, …
- [`../../codegen/lowering/control-flow.md`](../../codegen/lowering/control-flow.md) — main wrapper
