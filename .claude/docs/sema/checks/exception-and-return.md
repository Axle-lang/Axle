# `exception_check` + `return_type` — E0005 + return type compat

## `exception_check.rs` — E0005

A `HirVisit` walk. For each call whose callee declares `throws X`
(`HirCallTarget::Function`, `Method`, or `Constructor`), it verifies the
call is either:
- Inside a `try { } catch e : X { }` whose catch clause covers `X` (the class or an ancestor), or
- Inside a function whose own `throws` clause lists `X`.

Otherwise it reports **E0005**. `Builtin`, `Lambda`, and `Import` targets
carry no checked-throws clause, so they are not gated.

A `finally` block is walked **after** the enclosing try's catch frame
is popped: the finally runs outside the protected region, so a checked
`throw` (or a call to a `throws` callee) inside it must be covered by an
**outer** catch or the function's own `throws` clause — otherwise it is
**E0005**, exactly as if it sat after the whole `try`/`catch`.

```axle
fn readFile(path : string) : string {
    return open(path).read();   // E0005: open() declares throws IOException
}

fn readFile(path : string) : string throws IOException {
    return open(path).read();   // OK
}
```

### Checked vs unchecked
A bare `throw e` is gated only when `e`'s class (or any ancestor on its
`extends` chain) is a **checked** exception — the `IOException` /
`ParseException` / `InterruptedException` families listed in
`axle_hir::naming::CHECKED_EXCEPTION_NAMES`. The `RuntimeException` and
`Error` families are unchecked and propagate without a `throws` clause
or `catch`. Coverage is **polymorphic**: catching (or declaring
`throws`) a parent covers every descendant, because the check walks the
thrown class's `base` chain and matches any name in the active catch
frames or the function's own `throws` set.

> **Invariant — name-based coverage ≡ id-based catch.** This check decides
> coverage by **name** (`HashSet<String>` of `extends`-chain names,
> `is_covered_chain`), while codegen decides *capture* by **TypeId**
> (`HirProgram::catch_closure`, see
> [`codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md)).
> The two models of identity must stay equivalent: any throw sema accepts as
> covered must be captured by the matching catch at runtime, and vice versa.
> They coincide today because the `class_is_throwable(id)` gate filters both
> `throw` and `catch` upstream of the name match, and a cross-module
> stdlib↔user throw is reconciled by `axle_native_throw(name, …)`. A user
> subtype of a stdlib exception caught by a parent
> (`exception MyIO extends IOException` caught by `catch e : Exception`) is the
> seam where the two could drift; `compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`
> pins it.

### Owned-local release on the propagation edge

This check governs *which* exceptions may propagate; the memory model
governs *what is freed* when one does. When an exception leaves a frame
with no enclosing `try`, the owned locals live at the throwing call must
still be released on the synthesised unwind edge — `drop_insertion`
stamps them per call site and codegen re-emits them before propagating.
A throwing **constructor** unwinds the same way: the ctor-invoking
allocation expression (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` /
`SharedAlloc`) carries the stamp on its own node id, and codegen's
`invoke_ctor` reads it on the post-ctor unwind edge.
See
[`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md)
§"Owned-local cleanup on a propagated exception".

## `return_type.rs` — E0001 return compat

Checks each `return expr` is compatible with the declared return type. Rules via [`../typing/assignability.md`](../typing/assignability.md).

```axle
fn returnsI32() : i32 {
    return 42 as i64;           // E0001 narrowing
}

fn returnsString() : string {
    return null;                // E0001 (string non-nullable)
}
```

## See also

- [`flow-reachability.md`](flow-reachability.md) — E0001 + reachability
- [`../typing/assignability.md`](../typing/assignability.md)
- [`../../errors/catalogue.md`](../../errors/catalogue.md)
