# `defer` and try-with-resources

**What.** `defer stmt` runs a statement at the exit of the block that registered it.
`try (a : T = init; …) { body }` is the same mechanism, applied to each resource
the block declares.

**Why.** An external resource (a file, a socket, a lock) must be released at a known
point, on every exit path. A `defer` keeps the release next to the acquisition.

**How to read it.** `defer` is not a codegen construct. `hir_passes::memory::drop_insertion`
takes the `HirStmtKind::Defer` over at the point it was written and pushes the body
onto the enclosing block's cleanup frame, in the same list as that block's releases.
Codegen never sees the statement. Try-with-resources has no HIR node at all: it is
lowered to a `let` and a `defer` by sema's statement lowering (`try_resources`).

Related: [`destructors.md`](destructors.md) (index), [`exit-chain.md`](exit-chain.md)
(the releases a deferred body is interleaved with).

## Registration and exits

Every exit of the registering block emits its frame in reverse registration order:

| Exit of the block | Deferred bodies run |
|---|---|
| fall-through | yes |
| `return` | yes, after the `finally` of each `try` nested in this block, and before the function's own exit chain |
| `throw` | yes, on the way out |
| `break`, `continue` leaving the block | yes |

```axle
fn process(path : string) {
    let f = openFile(path);
    defer f.close();                 // runs at any exit of this block
    if (error) { return; }           // close() called here
}                                     // close() called here
```

The innermost block finishes first, whichever way out is taken: a `defer` inside a
`try` runs before the `finally`, one around the `try` runs after it.

A `defer` inside a nested block (`if`, `for`, a bare `{ … }`) fires at the end of
that block. Inside a loop body it fires once per iteration.

## One list, one order

Deferred bodies and scope releases share one list, and the order is reverse
registration. There is only one correct interleaving:

- a `defer` written after a declaration may read what was declared, so it runs
  before that binding is released;
- a declaration written after a `defer` creates a resource the `defer` cannot name,
  so releasing it first is right.

Reverse registration order gives both. Two separate lists cannot: the ordering
question is between the two kinds, not within either. For the same reason the
schedule belongs to sema. A deferred body placed at the terminator would run after
every release of its own scope:

```axle
class Buffer {
    cells : i32[];
    Buffer(n : i64) { self.cells = new i32[n]; }
    fn close(self) : void { drop self.cells; }
}

fn main() : i32 {
    let b = new Buffer(8);
    defer b.close();     // must run BEFORE b's destructor
    return 0;            // …or `cells` is freed twice: glibc reports a double free
}
```

The list entries are `CleanupEntry::Defer(body)` and `CleanupEntry::Release(local)`
in `hir_passes::memory::drop_insertion::ledger::scope`.

## What a pass adds to a deferred statement stays in it

`drop_insertion` walks one copy of the deferred statement at each way out, and files there the
releases of what it declares. So a pass that runs earlier completes the statement in place:

```text
 source            defer { let h = s; see(h); }

 own_arg_temps     a value with no name gets one           inside the `defer`
 refcount_balance  `h` takes a count: inc(h)               inside the `defer`
 drop_insertion    at each way out:  { inc; let h = s; see(h); dec(h) }
```

`HirStmtRewrite` enters the `defer` for every pass that inserts statements
(`crates/0-base/axle_hir/src/visitor/rewrite.rs`).

Guards: `tests/samples/compile_pass/memory/a_shared_named_again_in_a_defer_is_counted.axle`,
`tests/samples/compile_pass/memory/an_object_made_in_a_deferred_statement_is_released.axle`.

## A value leaving the block is bound first

A deferred body is user code that runs as part of the exit. An exit expression
(`return x * 3`) and a block's tail value are evaluated after the statements before
them. Left in place, the value would report what the deferred body wrote. When a
frame owes a deferred body, the value is hoisted into a temporary before the chain,
and the temporary is what leaves. A `Unit` tail is turned into a statement, since
there is no value to bind.

Guard: `tests/samples/compile_pass/control_flow/try_finally_with_defer.axle`.

## Try-with-resources

`try (a : T = init; …) { body }` is lowered to `{ let a = init; defer a.close(); … body }`.
The closes are ordinary deferred bodies. `drop_insertion` splices them at every exit
of the block, in reverse declaration order, on the throw path as well as the normal one.

The HIR holds no statement kind for try-with-resources. There is no node to lower,
walk or reject, and the construct exists only as the `let` and `defer` block it
becomes. A resource's close and a hand-written `defer` are therefore the same
statement by the time anything downstream reads them.

A `catch` or `finally` on the same `try` guards that block. The statement lowers to
the ordinary `try`/`catch`/`finally` with the desugared block as its try block, so the
closes run before the first matching catch and before the `finally`. A wait
inside the form keeps its task on a stack
([`../../concurrency/spawn-backing.md`](../../concurrency/spawn-backing.md)).

Guards:
`tests/samples/compile_pass/errors/try_with_resources.axle` (the plain form) and
`tests/samples/compile_pass/errors/try_with_resources_catch.axle` (the catch tail and
its order).

## See also

- [`exit-chain.md`](exit-chain.md): the chain that the deferred bodies sit ahead of.
- [`explicit-drop.md`](explicit-drop.md): `drop`, the other hand-written release.
- [`../../language/expressions-and-control-flow.md`](../../language/expressions-and-control-flow.md): the statement forms around `defer`.
