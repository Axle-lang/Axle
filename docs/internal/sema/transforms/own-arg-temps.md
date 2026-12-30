# `own_arg_temps` — naming an owned rvalue so a release can be filed

| Item | Where |
|---|---|
| Pass | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps.rs` |
| Walk | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/operands.rs` |
| Row | a blocking-checks schedule row, after `ownership` and before `drop_insertion`, whose vocabulary it widens |

## Why it exists

Every provenance of sole ownership `drop_insertion` recognises is recognised in
initialiser position, against a `VariableDecl`'s local.

A value that never becomes a local is never released. Without this pass, `sum(make(), 3)`
would free nothing it allocates, where `let b = make(); sum(b, 3)` frees all of it.

The pass therefore decides nothing about ownership. It names the argument, and lets the
analysis that works on names decide. That includes withholding a release for an argument
the callee takes with `own` (a move out of the temp).

## A `new T(…)` argument

A `new T(…)` argument is the same position, and what the constructor does with
it decides the rest.

| The constructor | The argument is | Example |
|---|---|---|
| only reads it | lent, like a function's: named, the caller releases it | `new Holder(new Tag(5))` over a constructor that copies `t.v` |
| parks it in a field | the object's from then on: not named, a name would release it twice | `new Holder(new Tag(5))` over a constructor that stores `t` |
| parks a strong `Shared` | named: the field co-owns the count it raises; the caller's own end has no name | `new Holder(share new G())` leaks that end |

## Where it lifts

It lifts the owed arguments of every call in the **evaluated-in-order part** of
a statement's expression:

- a bare expression statement, a `let` initialiser, a `return` operand, an `if`
  condition;
- below those, the operands of arithmetic, comparison and bitwise operations, a
  unary, a cast, the awaited call of an `await`, the receiver of a field read,
  the value of a store into a place reached without acting, the arguments of a
  call, and the condition or left side of `?:`, `&&` and `||`;
- the arguments of an `await spawn f(new T())` whose result may name one of
  them, asked at the awaited type; any other launch leaves a fresh argument to
  its task;
- a block's value is a root position too, but only a call standing alone there
  is lifted.

The declarations land ahead of the statement, in the order the expression
evaluated them.

## The order rule

A lifted argument lands ahead of every operand left behind. So it is lifted only while
each operand before it is either:

- **inert** (`HirExpr::is_inert_operand`: a name, a constant, or arithmetic over those that
  cannot trap), or
- a plain scalar that is itself moved into a temp to keep its place.

`peek(new A()) + peek(new B())` becomes `let a = new A(); let first = peek(a);
let b = new B();` and the expression `first + peek(b)`.

An acting operand that is not a plain scalar (an object, a handle) cannot be copied into a
temp without a second owner. So it closes the walk: what follows it leaks.

A read of a name is an acting operand when what follows can change the name. That is so in
two cases:

- a later operand writes it: `f(x, make(x = 5))` hands `f` the `x` read before the store
  (`BindingWrites::after_each`);
- its address is taken somewhere in the function, since a lifted call can write it through
  the pointer (`AddressTaken`).

`AddressTaken::moves_unseen` asks both.

The receiver's handle and an indirect call's callee expression are evaluated
with the call and obey the same rule: a handle read out of an index or a call
pins the order.

## What it declines

A declined shape leaks. That is the safe direction: a reorder past an unproved
side effect is a miscompile, a leak a missed optimisation.

| Declined | Why |
|---|---|
| the right side of `&&` and `||`, both arms of `?:` | they run only on some paths; hoisting a `new` out of them runs it on a path that must not |
| a `while`, `do … while` or `for` condition | it runs every iteration, where a declaration ahead of the loop runs once |
| an object or a handle stored where the place must be found first | it would leave the inner block with an owner of its own to settle |
| an index, a `match`, and every shape whose operand order the walk does not model | the order is unproved |

Each value left this way is filed in the decision journal as `TemporaryHasNoName`
(`crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/unnamed.rs`).
The report asks the rewritten body the question the walk asks, `owes_release`: a
named value is a read of a local by then and owes nothing, so what still owes is
what leaks. An argument the callee takes with `own`, or a task takes at its
launch, is given and files nothing.

## The value of a store

| The place | Where the names are made | Example |
|---|---|---|
| nothing tells when it is found: a name, or a field or an element of one, that neither the value nor a pointer writes | ahead of the statement | `n = f(make())` |
| it must be found first: its index or its own value is written by the value, or finding it acts | in a block that stands for the value | `d += f(make(d = 5))` becomes `d += { let t = make(d = 5); let r = f(t); r }` |

The block keeps the source order and still gives the release a name. It is made only for a
value that holds no pointer.

## Receivers

The receiver of a method on a `Shared<T>` is a payload cast over the handle
(`make().getVox(1)` reads `make() as Store`). The cast is a lent view and names
nothing; when the handle under it is an unbound rvalue, the handle is what is
named, so its count is given back at scope exit. A handle that is already a name
keeps its one owner. Only argument 0 of a method call is looked through.

The receiver of a field read is the same position: `make().n` evaluates
`make()` first and nothing names it, so the call result is named
(`let t = make(); t.n`) and released at the scope exit, the field read staying a
view into it.

## What is not named

A call result that is a view of one of the call's own arguments
(`peek(cell.view())` over an accessor returning a field) has an owner already
and is not named. A strong `Shared` result is the exception, since a getter
hands back a count of its own.

A handle a lambda captured (`() => view.read()`) is a name of its own: the
environment holds the one count, and a call that named it again would lower that
count each time the lambda runs
(`tests/samples/compile_pass/memory/a_captured_handle_outlives_every_call.axle`).

A call statement whose value it discards is the same position with nothing
around it (`make();`), and its result is named too.

A launch statement is named for its handle (`spawn work();`), whatever the task
returns. The task runs to its end either way. The name is what the cancel of an
unread handle is filed against
([`handle-space.md`](../../concurrency/handle-space.md)), and that cancel is what
has the runtime release the result. The name lives in a block of its own, so the
handle is given up right after the launch.

## The temp

The temp is given the argument's own type and span, so the release filed against
it has the same shape the analysis files for a `let`-bound value: the point is
naming, not changing what the teardown does.

## See also

- [`drop-insertion/ledger.md`](drop-insertion/ledger.md) — where the release of the named temporary is filed.
- [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md) — what that release runs.
