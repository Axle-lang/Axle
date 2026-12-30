# `closeable_check` — E0511

**What this page covers.** The leak check for `Closeable` resources: what it
tracks, which paths it follows, what counts as a release on a path, which names
it reserves, where it is switched off, and the shapes it does not model. It
rejects a resource that some path ends without closing — a file descriptor, a
socket, a mutex guard would otherwise leak past the scope boundary. The check is
path-sensitive: one forward walk over each function body, on the kernel's
lattice.

```axle
fn read_file(path : string) {
    let f = File.open(path);      // Closeable
    let data = f.read();
    // E0511: `f` reaches the end of its block without `close()`
}

fn read_file_ok(path : string) {
    try (f : File = File.open(path)) {   // closes at every exit of the block
        let data = f.read();
    }
}

fn read_file_defer(path : string) {
    let f = File.open(path);
    defer f.close();                      // closes at every exit of this block
    let data = f.read();
}
```

## The rule

A resource must be released on **every path where its owner's life ends**: the
same points at which the compiler would release the storage.

| Exit | Checked at |
|---|---|
| `return` | every open block of the function, parameters included |
| `break` / `continue` | the blocks opened inside the loop it leaves |
| end of a block | the resource's declaring block |

The loop a jump leaves is the innermost one whose **body** holds it
(`LoopParts`): a `break` written in a loop's test or update leaves the loop
around that one, so it owes the release of what the outer body opened.

A merge keeps a resource open when any path into it leaves it open, so a
`close()` on one arm of an `if` does not satisfy the other. A loop is walked as
the cycle it is, and the path that skips its body counts: a `close()` written
only inside a `while` leaves the zero-iteration path open. A loop that only a
`break` leaves (`while (true)`, `for (;;)`) has no such path.

The header is re-walked at most `owed resources + 2` times: the state only
ascends a finite-height must-lattice, where each resource flips from `Released`
to `Held` at most once, so it stabilises within that bound. A run that does not
is refused: every owed resource is reported unreleased and the path falls back
to the loop entry. That can refuse a program that releases everything, and never
accepts one that leaks.

```text
let p = …;            p: Held
if (c) { p.close(); } then: Released      else: Held
                      join: Held   ──► E0511 at the end of p's block
```

## What is tracked and what releases it

| Step | Rule |
|---|---|
| Tracked | every author-named local of the function whose class `class_declares_trait` the `Closeable` trait's own `TypeId` (the check reads the function's locals, not the declaration form), and an `own` parameter of such a class other than `self` (the caller handed the duty over). Both routes to the contract are covered (a class synthesised from stdlib metadata, a class declared in user code), and a subclass reaches it through its base |
| Skipped: compiler-minted name | `naming::is_compiler_temporary` (the reserved `__` and `$` prefixes and the `own$` ownership temporaries), see [Only bindings the author wrote](#only-bindings-the-author-wrote) |
| Skipped: compiler-closed handle | a stdlib handle class with a registered teardown (`HirProgram::stdlib_handle_teardown`): `drop_insertion` stamps one scope-exit `CloseStdlibHandle` on the sole owner, so asking the author for the call would duplicate it. The skip is keyed on the registered teardown, not on being a handle class: one *without* a release is left un-torn-down on purpose (a leak, never a double free) and is the case to report |
| Skipped: a counted handle | `Shared<T>` and `Weak<T>` (and their nullable forms): the compiler balances the count, so there is no single owner to hold to a `close()` |
| Skipped: a view of an argument | a local declared from a call whose result may be (inside) one of the call's arguments, as `ResultSources::named_arguments` answers (`let r = self.pick();` over an accessor returning a field): the storage belongs to whoever owns the field. A call that builds a fresh object (`make()`) names no argument and stays tracked. An unresolved callee names every storage-holding argument, which widens the skip: a missed leak, never a false refusal. A local reassigned later keeps the skip |
| Skipped: pattern bindings | a `for … of` variable, a `match` or `catch` binder: each names storage another owner keeps; only `let` / `const` declare a resource |
| Released | the reserved `close` called on the binding (through `Cast` wrappers); a `defer` / `try (…)` close; `return local`, or the implicit tail `f.body.result` that is the bare local; the binding passed to a parameter declared `own`; the binding passed to an `own` parameter of a constructor (`new C(f)`, `super(f)`); a store of the binding into a field, a slot or a pointee; the binding as a field of a struct literal |
| Not a release | passing the binding to a borrowed or `mut` parameter: the callee only looks at it |
| Rebound | an assignment to the binding starts a new value that owes a release of its own, and drops the old one: when the binding is still `Held` at the store, the value it held is never closed and the binding is reported (`let p = open1(); p = open2(); p.close();`). A binding already closed, handed over, declared without a value or set to `null` is not |

A branch that finds the binding at `null` has nothing to close
(`HirExpr::null_tests_when`, which null narrowing reads too), so the usual test
is enough:

```text
if (p != null) { p.close(); }     then: Released    else: p is null, Released
                                  join: Released
```

A call is read as the release only when the method name *is* `close`: the
segment after the dotted `Class.close`, the bare `close`, or the trailing
segment of an FFI-mangled name (admitted only under the `axle_common::abi`
mangling prefixes, which no author writes). Never a suffix of an author's name:
reading `force_close` as `close` would whiten a genuine leak, the worst
direction for this check.

## Defers and `try (…)` resources

The check runs **after** `drop_insertion` (its schedule row `requires` it), which takes over every `defer` and
splices a copy of its body into each exit of the block that registered it: a
`return`, a `break`, a `continue` and the end of the block. A `try (r : T = …)`
is a block holding the binding and a `defer r.close()`, so its close is spliced
the same way. The walk therefore reads ordinary `close()` calls ahead of each
exit and has no frame of deferred bodies of its own. A `defer` registered inside
an `if` closes at the end of that `if` only, so the path that skips it leaves the
resource open.

## Constructs and how they are read

| Construct | Reading |
|---|---|
| `if` / `else if` / `else` | each arm is walked from the state at the condition; the arms join |
| `while`, `for`, `for … of` | re-walked from the join of the entry and the back edge until the header stops changing; the loop is left by the failing test (zero iterations included) and by every `break` |
| `do … while` | the body runs once before the test |
| `match`, `match type`, `?:`, `&&` / `\|\|`, `??` | each arm or operand is a branch; the branches join. A `match type` has no scrutinee value, so its arms start from the entry state |
| a block in value position | a nested block, with its own exits |
| `try` / `catch` | the protected block is walked on the path of its normal completion; a handler starts from the entry state with every release the block makes applied — `Path`'s handler policy, `HandlerEntry::AfterEveryRelease`, read through the kernel's `ProtectedBlock::after_every_release` door. It errs toward accepting, see [Not modelled](#not-modelled) |
| `finally` | walked after the join of the body and its handlers; each `return`, `break` and `continue` that leaves the `try` holds its own copy (`LeaveTry`), walked on that path. A `finally` that closes under a condition is so judged path by path at every exit |
| `throw`, a call stamped never-returning | the path ends without a verdict |

An expression the walk reads leniently, or a construct it cannot order, only ever
**adds** releases: the direction is a missed leak, never a refusal of a program
that closes its resource.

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

The temporary `drop_insertion` binds a returned value to, when a deferred body
must run before the `return` evaluates it, is followed: a `return` of it releases
the binding it was bound from.

The price is stated rather than hidden: a fallible resource whose value is
**discarded** (`open() catch e { … };` as a statement) is not reported,
because the only binding holding it is the temp.

## `Closeable` and `close` are reserved names

Both are reserved **by the language**: the
trait ships with the runtime (`crates/4-runtime/axle_runtime/axle/lang.axle`)
and a type opts in by implementing it. `closeable_check.rs` therefore holds the
two names (`axle_hir_core::naming::CLOSEABLE_TRAIT_NAME` /
`CLOSEABLE_RELEASE_METHOD`) rather than discovering which trait plays the part
from an annotation on the declaration.

A reserved name is a name that can drift out from under the code that reserves
it: a stdlib rename that kept every `.axle` source consistent would leave this
check resolving nothing and reporting nothing, in silence. The test
`the_reserved_closeable_contract_is_declared_as_written`
(`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs`) pins the runtime's
declaration against the two constants, so the rename fails the build instead.

The trait's absence is not an error. If sema never had to synthesise it — no
user class names it after `:`, no stdlib class brought it in transitively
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

## Where the code is

| File | Holds |
|---|---|
| `closeable_check.rs` | the entry: which bindings are tracked, the view-of-an-argument skip, the diagnostics |
| `closeable_check/resource.rs` | `Resource`, the `Obligation` lattice (`Held` is ⊤, `Released` is ⊥) and `Path`, which lifts a `MapLattice` of them with the kernel's `Lifted` reachability |
| `closeable_check/release.rs` | what counts as a release (`ReleaseRules`), and the lenient scan used where a path cannot be followed |
| `closeable_check/flow.rs` | the walk: frames, exits, statements, `try` / `catch` / `finally` |
| `closeable_check/flow/loops.rs` | loops, walked through the kernel's `settle_loop_cycle` (a `TurnBound` argued from the number of owed resources; an unsettled cycle is a `CycleVerdict` refusal, never a truncated state), and the `break` / `continue` exits |
| `closeable_check/flow/expressions.rs` | the control flow an expression hides (`match`, `?:`, `&&`, `??`, a value-position block) and the releases an expression makes |

## Not modelled

| Item | State | Where it would plug in |
|---|---|---|
| An exception path | a `throw` ends its path without a verdict, and a handler starts from the state its `try` would have if the block had made every release it makes, so a `close()` written after a call that may throw is accepted. `try (…)` is the form that covers the throw path | `closeable_check/flow.rs`, reading the unwind edges `drop_insertion` stamps on the raising calls |
| `Shared<T>` and `Weak<T>` | not tracked: the compiler balances the count | none: a counted handle has no single owner to hold to a `close()` |
| A resource stored in a global, or held by an object whose class never closes it | accepted at the store: the container takes the duty, and its own `close()` must release the field | `closeable_check.rs`, extended to field and global places |
| A release inside a `match` guard | counted wherever it runs | `closeable_check/flow.rs` |
| A discarded fallible resource (`open() catch e { … };` as a statement) | not reported: the only binding holding it is the internal `__catch_tmp` temp, which the check skips | `closeable_check.rs`, reading the catch temp's obligation from `hir_builder/expr/ctrl/catch_expr.rs` |

## What keeps it honest

`tests/samples/compile_fail/ownership/resource_local_not_released.axle` exercises
both resolution routes — a stdlib-synthesised `Closeable` and a user-declared one
— because nothing else notices this check going quiet. Six siblings pin the
path rule (a close on one branch only, inside a loop only, a return on one path
only, a `defer` inside an `if`, an early return before the close, an `own`
parameter closed on one path), and seven `compile_pass/ownership/closeable_*`
samples pin the forms that must be accepted (both arms, a top-level `defer`
before two returns, `try (…)` with an early return, an `own` callee, a returned
resource). The unit tests beside `closeable_check.rs` pin the name matching
(`pre_close` / `force_close` still leak, the exact and FFI-mangled spellings
clear) and the teardown skip; the lattice and the loop walk have their own.

## See also

- `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check.rs`
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0511 detail
- [`../../runtime/lang.md`](../../runtime/lang.md) — the `Closeable` declaration
