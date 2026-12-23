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
  unary, a cast, the awaited call of an `await`, the receiver of a field read, the value of a store into a place
  reached without acting, the arguments of a call, and the condition or left
  side of `?:`, `&&` and `||`;
- a block's value is a root position too, but only a call standing alone there
  is lifted.

The declarations land ahead of the statement, in the order the expression
evaluated them.

## The order rule

A lifted argument lands ahead of every operand left behind. So it is lifted only while
each operand before it is either:

- **inert** (`is_inert`: a storage read, a constant, or an integer width change of one), or
- a plain scalar that is itself moved into a temp to keep its place.

`peek(new A()) + peek(new B())` becomes `let a = new A(); let first = peek(a);
let b = new B();` and the expression `first + peek(b)`.

An acting operand that is not a plain scalar (an object, a handle) cannot be copied into a
temp without a second owner. So it closes the walk: what follows it leaks.

A read of a binding whose address is taken somewhere in the function is an acting operand
too, since a lifted call can write it through the pointer.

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
| a value stored through a pointer, or into a field or an element whose place is computed by something that acts | the place is evaluated after the value |
| an index, a `match`, and every shape whose operand order the walk does not model | the order is unproved |

A value stored into a name, or into a field or an element of one, is walked, and
so is the value of a compound store into a name whose address is not taken.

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

A call statement whose value it discards is the same position with nothing
around it (`make();`), and its result is named too.

## The temp

The temp is given the argument's own type and span, so the release filed against
it has the same shape the analysis files for a `let`-bound value: the point is
naming, not changing what the teardown does.

## See also

- [`drop-insertion/ledger.md`](drop-insertion/ledger.md) — where the release of the named temporary is filed.
- [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md) — what that release runs.
