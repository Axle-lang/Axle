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

Classifies each loop:
- **Affine**: `for (i of 0..N)` with `i++` induction
- **Strided**: `for (i of 0..N step k)`
- **Random access**: non-monotone index (`arr[hash(i)]`)
- **Generic**: none of the above

Stored on `HirLoop.shape: LoopShape`. Consumed by [`../../codegen/lowering/auto-hint.md`](../../codegen/lowering/auto-hint.md).

## `main_signature.rs`

Checks / promotes the `main` signature:
- `fn main() : void` → promoted to `fn main() : i32` returning `0`
- `fn main() : i32` → left as-is
- `fn main(args : string[]) : i32` → requires argv infra (roadmap)

Needed because codegen emits an `__main` wrapper that calls `main` and returns an exit code to the OS.

## See also

- [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md)
- [`../../codegen/lowering/auto-hint.md`](../../codegen/lowering/auto-hint.md) — loop_shape consumed
- [`../../codegen/lowering/control-flow.md`](../../codegen/lowering/control-flow.md) — main wrapper
