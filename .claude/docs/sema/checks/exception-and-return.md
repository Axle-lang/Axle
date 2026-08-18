# `exception_check` + `return_type` — E0005 / E0001 + return type compat

## `exception_check.rs` — E0005 / E0001

A `HirVisit` walk. For each call whose callee declares a thrown type `X`
in its `HirFunction::throws` set (`HirCallTarget::Function`, `Method`, or
`Constructor`), it verifies the call is either:
- Inside a `try { } catch e : X { }` whose catch clause covers `X` (the class or an ancestor), or
- Inside a function whose own `!` error set (lowered to `HirFunction::throws`) lists `X`.

Otherwise it reports **E0005**. `Builtin`, `Lambda`, and `Import` targets
carry no error set, so they are not gated.

A `new Foo(args)` is an allocation expression, not a
`HirCallTarget::Constructor`, so the walk also resolves the constructor
of every `HeapAlloc` / `StackAlloc` / `SharedAlloc` / `ArenaAlloc` site
(via `TypeIndices::constructors`) and runs the same coverage check
against the ctor's `!` set. Without this a constructor's checked
exception would be silently bypassed at every `new` site.

A call through a **trait-typed receiver** (`HirCallTarget::TraitMethod`)
has no single static callee, but the trait *contract* declares the method's
`!` set — the union every implementer must honour. `check_trait_method_throws`
reads the contract's `throws` off `HirTypeDef::Trait` and runs the same
coverage check (`check_throws_set`, shared with the direct-call / `new` paths),
so a checked exception cannot cross a trait-typed call unhandled even though the
concrete body is selected only at runtime by `__type_id`.

A `finally` block is walked **after** the enclosing try's catch frame
is popped: the finally runs outside the protected region, so a
`throw` (or a call to a throwing callee) inside it must be covered by an
**outer** catch or the function's own `!` error set — otherwise it is
**E0005**, exactly as if it sat after the whole `try`/`catch`.

```axle
fn readFile(path : string) : string {
    return open(path).read();   // E0005: open() declares ! IOException
}

fn readFile(path : string) : string ! IOException {
    return open(path).read();   // OK
}
```

### Strict vs lenient (checked vs unchecked)
The model is selected by `HirProgram::strict_error_model` (the run flag
threaded from `AnalyzeOptions`): on by default for user code, off for
stdlib modules. Under the **strict** model every declared / thrown
exception of any family must be declared in the enclosing `!` set or
caught. Under the **lenient** (stdlib) model, only a **checked**
exception is gated — `e`'s class, or any ancestor on its base chain,
carrying `checked: true` on its `HirTypeDef::Exception` (via the
`is_checked` helper); the `RuntimeException` / `Error` families propagate
freely.

That flag is the author's `@checked` annotation, read once where the
declaration is lowered (`type_def::class`). Only the **roots** of a
checked branch carry it — `IOException`, `InterruptedException`,
`TimeoutException`, `ParseException` in `std/lang.axle` — and a subclass
says nothing: it inherits the verdict through the same `base` chain that
already carries catch coverage. The alternative, a name list the compiler
consults, makes "is this checked?" a question about spelling: a user
branch off `IOException` is checked in the type system and unchecked in
the list, and a stdlib rename is a silent behaviour change. Coverage is **polymorphic**: catching (or declaring)
a parent covers every descendant, because the check walks the thrown
class's `base` id-chain (`thrown_chains`) and matches any `TypeId` in
the active catch frames or the function's own error set
(`is_covered_chain`). A non-class / non-throwable thrown or caught value
is rejected with **E0001** (`throw_non_exception` / `catch_non_throwable`,
gated by `class_is_throwable`).

> **Invariant — id-based coverage ≡ id-based catch.** This check decides
> coverage by **`TypeId`** (the thrown class's `base` id-chain via
> `thrown_chains` / `is_covered_chain`), aligned with codegen's *capture*
> by **TypeId** (`HirProgram::catch_closure`, see
> [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md)).
> Keying coverage on the id rather than the simple class name closes the
> cross-module aliasing hole: two exception classes that share a simple name
> across crates do not cover one another, so sema's verdict cannot diverge
> from codegen's id-based dispatch. The checked-family classification
> (`is_checked`, over `thrown_name_chain`) stays name-based because it gates
> only the lenient stdlib path and never decides catch coverage.
> The models coincide because the `class_is_throwable(id)` gate filters both
> `throw` and `catch` upstream of the match, and a cross-module
> stdlib↔user throw is reconciled by `axle_native_throw(name, …)`. A user
> subtype of a stdlib exception caught by a parent
> (`exception MyIO : IOException` caught by `catch e : Exception`) is the
> seam where the two could drift; `compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`
> pins it.

The one place throws are compared **by name, not by `TypeId`**, is trait
conformance: `trait_conformance.rs`'s `impl_throws_within_contract` checks that
an implementing method throws no *more* checked exceptions than the trait
contract's `throws` set promises. It reuses `exception_check`'s name-chain
primitives (`thrown_name_chain` / `is_checked`) deliberately — a stdlib trait
synthesised from `stdlib_meta.bin` / `runtime_meta.bin` resolves its `throws`
names to fresh `TypeId`s distinct from the ones the implementing class resolves,
so a `TypeId` comparison would spuriously reject every conforming stdlib impl
(the synthesized-exception distinct-`TypeId` landmine). Coverage keying stays
id-based; only this implementer-vs-contract subset comparison is name-based.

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
