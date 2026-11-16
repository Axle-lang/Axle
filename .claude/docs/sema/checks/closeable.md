# `closeable_check` — E0511

**What this page covers.** The leak check for `Closeable` resources: what it
tracks, what clears a binding, which names it reserves, where it is switched
off, and the shapes it cannot see. It rejects a local of a
`Closeable`-implementing class that goes out of scope without a visible
`close()` call; the runtime resource (file descriptor, socket, mutex guard, …)
would otherwise leak past the scope boundary. The check is structural: it reads
the bindings and calls of one function and needs no flow lattice.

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

## What is tracked and what clears it

Per user function, the walker collects the locals to track, then walks the body
once and clears each one it can account for.

| Step | Rule |
|---|---|
| Tracked | a local whose class `class_implements` the `Closeable` trait's own `TypeId`. Both routes to the contract are covered (a class synthesised from stdlib metadata, a class declared in user code), and a subclass reaches it through its base |
| Skipped: compiler-minted name | `naming::is_compiler_temporary` (the reserved `__` and `$` prefixes and the `own$` ownership temporaries), see [Only bindings the author wrote](#only-bindings-the-author-wrote) |
| Skipped: compiler-closed handle | a stdlib handle class with a registered teardown (`HirProgram::stdlib_handle_teardown`): `drop_insertion` stamps one scope-exit `CloseStdlibHandle` on the sole owner, so asking the author for the call would duplicate it. The skip is keyed on the registered teardown, not on being a handle class: one *without* a release is left un-torn-down on purpose (a leak, never a double free) and is the case to report |
| Skipped: a view of an argument | a local declared from a call whose result may be (inside) one of the call's arguments, as `ResultSources::named_arguments` answers (`let r = self.pick();` over an accessor returning a field): the storage belongs to whoever owns the field. A call that builds a fresh object (`make()`) names no argument and stays tracked. An unresolved callee names every storage-holding argument, which widens the skip: a missed leak, never a false refusal. A local reassigned later keeps the skip |
| Skipped: parameters | never tracked; the caller passed the handle in and stays responsible for closing it (the borrowed-handle convention) |
| Cleared by a release | a method call whose receiver is the local (through `Cast` wrappers) and whose resolved method is the reserved `close` |
| Cleared by a transfer | `return local`, or the implicit tail `f.body.result` that is the bare local: ownership goes to the caller |

A call is read as the release only when the method name *is* `close`: the
segment after the dotted `Class.close`, the bare `close`, or the trailing
segment of an FFI-mangled name (admitted only under the `axle_common::abi`
mangling prefixes, which no author writes). Never a suffix of an author's name:
reading `force_close` as `close` would whiten a genuine leak, the worst
direction for this check.

## Only bindings the author wrote

A local whose name the compiler minted is skipped
(`naming::is_compiler_temporary`). Two shapes force it. An inline stream handed
to a wrapper's constructor, `new BufferedReader(new FileInputStream(path))`, is
parked in an `own$arg$N` temporary: the wrapper owns the stream and
`drop_insertion` releases the temporary at scope exit, so the author has no
binding to close. A *named* stream stays tracked. The other is
`expr catch e { … }` in value position, which desugars to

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
**discarded** (`open() catch e { … };` as a statement) is not reported,
because the only binding holding it is the temp.

## `Closeable` and `close` are reserved names

Both are reserved **by the language**, the way `AutoCloseable` is in Java: the
trait ships with the runtime (`crates/4-runtime/axle_runtime/axle/lang.axle`)
and a type opts in by implementing it. `closeable_check.rs` therefore holds the
two names (`axle_hir::naming::CLOSEABLE_TRAIT_NAME` /
`CLOSEABLE_RELEASE_METHOD`) rather than discovering which trait plays the part
from an annotation on the declaration.

A reserved name is a name that can drift out from under the code that reserves
it: a stdlib rename that kept every `.axle` source consistent would leave this
check resolving nothing and reporting nothing, in silence. The test
`the_reserved_closeable_contract_is_declared_as_written`
(`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs`) pins the runtime's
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

The seam is the program's **provenance**, not the `!` model: that model is
the same on both sides
([`exception-and-return.md`](exception-and-return.md)), so reading it here would
turn this check on over the stdlib as a side effect of a decision about
exceptions.

## What keeps it honest

`tests/samples/compile_fail/ownership/resource_local_not_released.axle` exercises
both resolution routes — a stdlib-synthesised `Closeable` and a user-declared one
— because nothing else notices this check going quiet. The unit tests beside
`closeable_check.rs` pin the name matching (`pre_close` / `force_close` still
leak, the exact and FFI-mangled spellings clear) and the teardown skip.

## See also

- `crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs`
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0511 detail
- [`../../runtime/lang.md`](../../runtime/lang.md) — the `Closeable` declaration

## Limits / Uncabled

All are silent rather than wrong, except the first three, which accept a leak:
the walker keeps one `closed` set for the whole body and has no notion of path.

| Item | State | Where it would plug in |
|---|---|---|
| Branch-aware analysis: a `close()` in one arm of an `if` clears the local even when the other arm never reaches it | not modelled; the check is structural | `hir_checks/ownership/closeable_check.rs`, reading the branch lattice of `hir_checks/ownership/flow/` once a false positive makes it worth the cost |
| A `close()` inside a loop body only (the body may run zero times) | clears the local; accepted | same |
| A `return local` on one path only | clears the local for the whole body; accepted | same |
| A resource stored in a struct field or a global | not tracked: only locals are | `closeable_check.rs`, extended to field and global places |
| A discarded fallible resource (`open() catch e { … };` as a statement) | not reported: the only binding holding it is the internal `__catch_tmp` temp, which the check skips | `closeable_check.rs`, reading the catch temp's obligation from `hir_builder/expr/ctrl/catch_expr.rs` |
