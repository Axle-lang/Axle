# `closeable_check` — E0511

Rejects a local of a `Closeable`-implementing class that goes out of scope without a visible `close()` call. The runtime resource (file descriptor, socket, mutex guard, …) would otherwise leak past the scope boundary.

```axle
fn read_file(path : string) {
    let f = File.open(path);      // Closeable
    let data = f.read();
    // E0511: `f` reaches end of scope without `close()`
}

fn read_file_ok(path : string) {
    let f = File.open(path);
    let data = f.read();
    f.close();                    // OK
}
```

The walker scans every `let` whose static type implements `Closeable`
(`class_implements` against the trait's own `TypeId`, so both routes to the
contract are covered — a class synthesised from stdlib metadata and one declared
in user code) and clears the binding when it sees either a visible
`local.close()` call OR a `return local` (ownership transfer to the caller —
including the implicit tail `f.body.result`). Parameters are never tracked — the
caller passed the handle in and stays responsible for closing it (the
borrowed-handle convention).

## Only bindings the author wrote

A local whose name is internal (`naming::is_internal` — the reserved `__`
prefix) is skipped. The shape that forces it is `expr catch e { … }` in value
position, which desugars to

```text
{ let __catch_tmp : T; try { __catch_tmp = <body> } catch { __catch_tmp = … }; __catch_tmp }
```

The temp is neither closed nor returned: it hands its value to the `let` the
user *did* write, which is tracked and carries the obligation. Tracking it as
well reported the same resource a second time, under a name that appears
nowhere in the source, with a hint — "call `__catch_tmp.close()`" — that cannot
be followed. A diagnostic naming a binding the author cannot write is worse
than no diagnostic: it sends them looking for something that does not exist.

The price is stated rather than hidden: a fallible resource whose value is
**discarded** (`open() catch e { … };` as a statement) is no longer reported,
because the only binding holding it is the temp.

## `Closeable` and `close` are reserved names

Both are reserved **by the language**, the way `AutoCloseable` is in Java: the
trait ships with the runtime (`axle_runtime/axle/lang.axle`) and a type opts in by
implementing it. `closeable_check.rs` therefore holds the two names
(`axle_hir::naming::CLOSEABLE_TRAIT_NAME` / `CLOSEABLE_RELEASE_METHOD`) rather
than discovering which trait plays the part from an annotation on the
declaration.

A reserved name is a name that can drift out from under the code that reserves
it: a stdlib rename that kept every `.axle` source consistent would leave this
check resolving nothing and reporting nothing, in silence. The unit test
`the_reserved_closeable_contract_is_declared_as_written` pins the runtime's
declaration against the two constants, so the rename fails the build instead.

The trait's absence is not an error. If sema never had to synthesise it — no
user class names it in `implements`, no stdlib class brought it in transitively
— there is nothing to check and the pass returns.

## Scope

The check is off while the standard library compiles itself
(`HirProgram::is_stdlib_build`), and that is a claim about the stdlib's own
`Closeable`s rather than a licence: `ByteArrayOutputStream` and its kin hold no
OS handle and their `close()` has an empty body, so a local one that is never
closed releases its buffer through the destructor like any other object. Held
to this check they would need a `close()` call that does nothing, written only
to satisfy the checker.

The seam is the program's **provenance**, not the `!` / `?` model: that model is
now the same on both sides
([`exception-and-return.md`](exception-and-return.md)), so reading it here would
turn this check on over the stdlib as a side effect of a decision about
exceptions.

## Limits

Two shapes are out of scope, and both are silent rather than wrong:

- **Branch-aware analysis.** The check is structural — a `close()` in one arm of
  an `if` clears the local even when the other arm never reaches it. The lattice
  machinery in `ownership::flow` is what would sharpen it, once a real
  false-positive is observed to aim at. The intent is the obvious leak (never
  closed at all), not a full liveness analysis.
- **A resource stored in a struct field or a global.** Only locals are tracked,
  so a resource that escapes into one is not this check's business.

## What keeps it honest

`tests/samples/compile_fail/ownership/resource_local_not_released.axle` exercises
both resolution routes — a stdlib-synthesised `Closeable` and a user-declared one
— because nothing else notices this check going quiet.

## See also

- `crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs`
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0511 detail
- [`../../runtime/lang.md`](../../runtime/lang.md) — the `Closeable` declaration
