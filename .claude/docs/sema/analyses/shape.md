# Shape analyses — arena_usage + ctor_init + loop_shape + main_signature

Four grouped analyses producing structural facts about a function.

## `arena_usage.rs`

Detects whether a fn touches a `HirExprKind::ArenaAlloc` anywhere. Stamps `HirFunction::uses_arena`. Codegen reads the flag and emits `axle_arena_reset()` at return only for concerned fns — zero cost for arena-free fns.

See [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md).

## `ctor_init.rs`

A read-only analysis (not a diagnostic check): it stamps
`HirFunction::ctor_inits_all` — `true` when every declared field of the
class is unconditionally written at the top level of the constructor
body. It emits no error.

```axle
class Point {
    x : i32, y : i32

    constructor(a : i32, b : i32) {
        self.x = a;
        self.y = b;
        // ctor_inits_all = true — both fields written unconditionally
    }
}
```

The flag is the input to `zero_init` (see
[`lowering-stamps.md`](lowering-stamps.md)): a ctor that initialises
all fields lets codegen skip the pre-ctor `memset(self, 0)`. A
conditional or partial write leaves `ctor_inits_all = false`, so the
memset is kept (conservative, never a correctness risk). `zero_init`
must therefore run after `ctor_init`.

Only a write that *dominates* the constructor's exit counts. The tally
stops at the first `return` / `throw` — whether it sits at the top level
or hidden inside a branch (`if (early) { return; }`) — because a field
written after an early exit is skipped on that path, and counting it
would drop the memset the early-exit path still needs. So a constructor
whose last `self.f = v` follows a conditional early return stays
`false`.

## `loop_shape.rs`

Walks every `for-of` body and stamps a single bool:
`has_outer_continue` (true when the body contains a `continue` whose
target is this loop, traversing nested `if` / `try` but
**not** nested loops). Stored on `HirForOfStmt.has_outer_continue`.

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

## `template_body.rs`

Stamps `HirFunction::is_template_body` — `true` when a function is a
method (instance / static / ctor / dtor) of an **un-instantiated generic
class template**, i.e. its owning `HirTypeDef::Class` still carries
`type_params` and no `type_args`. Such a body holds unsubstituted
`TypeParam(i)` annotations with no LLVM mapping; `stdlib_class::instantiate`
has already cloned a fully-substituted instance per `Class<T1,…>` site, and
only the instance is reachable.

Codegen's pass-3 body loop reads the flag and skips emission
(`if f.is_template_body { continue; }`), instead of re-deriving the "is
this a template?" fact from the class shape at emit time — keeping the
shape decision in sema (CONV-001). A fully-instantiated clone has its
class carrying `type_args`, so it is stamped `false` and emitted normally;
a free function is never a template body. Runs after the type table is
finalised (instantiation happens during HIR building).

## See also

- [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md)
- [`lowering-stamps.md`](lowering-stamps.md) — `loop_unroll`, `loop_arena_scope`, …
- [`../../codegen/lowering/control-flow.md`](../../codegen/lowering/control-flow.md) — main wrapper
