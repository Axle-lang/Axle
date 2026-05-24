# Destructors, `defer`, RAII

Deterministic cleanup without GC: auto-invoked destructors, LIFO `defer`, RAII for resources.

## Destructors

A class with `~ClassName()` compiles to a synthetic `ClassName::__dtor(self)` function, mangled by `axle_hir::naming::dtor_of`.

```axle
class Buffer {
    handle : i32,

    ~Buffer() {
        close(this.handle);
    }
}
```

Auto-invoked before `free` when a `HeapAlloc`/`SharedAlloc` object is released, and before frame pop for `StackAlloc` (drop elaboration partial).

### Limit: arena objects

Arena objects **do not** run their destructor on `axle_arena_reset` — the arena resets blindly. Any class owning an external resource must be:
- a `Shared<T>` handle (refcount drop branch runs the dtor)
- explicitly released via `defer ... .close()`
- not in an arena at all

## `defer`

`defer stmt` registers a `HirStmt` on the enclosing function's `defer_stack`. Flushed LIFO before each `return` via `flush_pending_defers`, and before the default tail terminator.

```axle
fn process(path : string) {
    let f = openFile(path)
    defer f.close()                  // runs at any return
    if (error) return                // close() called here
}                                     // close() called here
```

## `try-resources`

Sema accepts and lowers; codegen returns `CodegenError::Unsupported` until real lowering lands. Bodies that don't need resource cleanup compile fine via plain `try`.

## Drop elaboration (in progress)

A planned **drop elaboration** pass will fold into a single ordered cleanup chain at each exit point:
- destructor calls per binding
- `axle_arena_reset`
- refcount-dec
- `defer` flushes

Today those concerns live as ad-hoc emissions in `functions/return_policy.rs` and `EmitState::cleanup_stack`. Unifying is tracked in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md).

## Status

- [x] `defer` stack with LIFO flush at `return`
- [x] Destructors invoked for `HeapAlloc` / `SharedAlloc`
- [ ] Destructors for `StackAlloc` at frame pop
- [ ] Destructors for arena objects (impossible by design?)
- [ ] Destructors for elements of a `User<T>[]` / `Shared<T>[]` — `Free(arr)` is shallow, dtors on the slots never fire. See [`../tiers/dynamic-arrays.md`](../tiers/dynamic-arrays.md) §"Refcounted element walk". Sema gates the unsafe shape with `E0512`.
- [ ] `try-resources` codegen
- [ ] Unified drop elaboration pass

## See also

- [`allocator-routing.md`](allocator-routing.md) — HirAllocBuilder + invoke_ctor
- [`../tiers/arena.md`](../tiers/arena.md) — why no dtor on arena
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) — dtor invoked at strong=0
