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

Auto-invoked at every scope exit by `hir_passes::drop_insertion` :

- **`HeapShared` binding** → `RefcountDec` ; on `count == 0` the dec branch calls the destructor then `axle_shared_free`.
- **`HeapAlloc` / `MallocArray`** → `libc::free(ptr)` ; if the type carries a `~Class()`, the destructor fires from the dec branch of an enclosing `Shared<T>` wrapper.
- **`StackAlloc` of a user class with `~Class()`** → `StackDtor` cleanup kind ; codegen emits a direct `<class>::__dtor(ptr)` at frame pop, no `free` (the alloca is reclaimed by the LLVM frame).
- **`T[]` with refcounted or destructor-bearing element type** → element walk before `libc::free(arr)` ; each non-null slot is dec'd or destructed individually. See [`../tiers/dynamic-arrays.md`](../tiers/dynamic-arrays.md) §"Element cleanup walk".

### Arena objects

Arena objects **do not** run their destructor on `axle_arena_reset` — the arena resets blindly. `hir_passes::escape::arena` refuses to promote classes that carry a user destructor for this reason ; they stay on the heap and follow the normal `dtor + free` path. A class owning an external resource (file handle, socket, mutex guard, …) is therefore allocated on the heap or behind `Shared<T>`, never in an arena.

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

Sema accepts and lowers ; codegen returns `CodegenError::Unsupported` until the resource-cleanup machinery lands. Bodies that do not need it compile fine via plain `try`.

## Cleanup ordering at function exit

A single chain fires at every function-exit terminator (`Return` / `Throw` / unwind), in this order :

```
flush_pending_defers         (LIFO over defer_stack)
  → emit_pending_cleanups    (synchronized unlocks, MutexDestroy, …)
  → emit_owned_ffi_string_frees
  → emit_arena_reset_if_used (or reset_to_mark for per-loop scopes)
  → terminator               (ret / resume)
```

`Break` / `Continue` follow the same chain bounded to the enclosing loop's frame. `defer` bodies always fire before any other cleanup at their scope's exit so a `defer free(p)` runs before the `synchronized` unlock that englobes it.

## See also

- [`allocator-routing.md`](allocator-routing.md) — HirAllocBuilder + invoke_ctor
- [`../tiers/arena.md`](../tiers/arena.md) — why no dtor on arena
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) — dtor invoked at strong=0
