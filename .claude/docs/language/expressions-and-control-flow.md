# Operators and control flow

The operator table with precedence and short-circuit behaviour, and every control-flow construct: `if` / `while` / `for` / `defer` / `synchronized`.

**What it is.** The expression operators and the statements that steer control. **Why it matters.** Several operators look alike but differ in what they evaluate, convert or leave alone (`==` against `===`, `??` against `?.`), and the table and rules below say which. **How to use it.** Find the operator in the table, then read its rule before relying on a conversion.

## Operators

| Group | Operators |
|---|---|
| Arithmetic | `+` `-` `*` `/` `%` (unary `-`) |
| Comparison | `==` `!=` `===` `<` `<=` `>` `>=` (on `string`, `==` / `!=` compare content) |
| Logical | `&&` `\|\|` `!` |
| Bitwise | `&` `\|` `^` `~` `<<` `>>` `>>>` (integer operands) |
| Assignment | `=` and the compound forms `+=` `-=` `*=` `/=` `%=` `&=` `\|=` `^=` `<<=` `>>=` `>>>=` `&&=` `\|\|=` `??=` |
| Increment | `++` `--` (prefix / postfix) |
| Type / range / null | `as` · `is` / `!is` · `..` / `..=` · `??` |

**`===` is equality of two operands of the same type.** `==` converts to make
its sides meet: it widens an `i32` to an `i64`, floats a `T | null` against a
concrete value, and joins two numerics at the wider of the two.

`===` refuses to do any of that. A pair whose two sides are not the same type
is **E0772**, instead of an answer that depends on a conversion the reader
cannot see.

- `i32 === i32` compares.
- Two `string`s compare by content.
- An object compares by its address, as `==` does for that pair.
- `i32 === i64` does not compile.

A literal is not a conversion. `255` has no type of its own and takes its
counterpart's width, so `n === 0` on an `i64` is the same pair. A shape no
comparison lowering consumes (a struct, a tuple) is the same **E0761** that the
pair written with `==` earns.

`>>` takes its meaning from the operand's type. On a signed value it is the
arithmetic shift and replicates the sign bit, so `-16 >> 2 == -4`. On an
unsigned value it shifts in zeros.

`>>>` is the logical (zero-fill) right shift on both signednesses: the
vacated high bits become zero regardless of sign, so `(1 << 63) >>> 4` is
positive. It makes the canonical rotate `(x << n) | (x >>> (w - n))`
expressible without a defensive sign-bit mask.

> **Unverified:** whether the backend folds that shape to a single rotate
> instruction. The operator's lowering is confirmed; no search reached the fold.

**A shift count is taken modulo the width of the value being shifted.** On an
`i32` or `u32` the count is `n & 31`, on a 64-bit value `n & 63`, on a byte
`n & 7`; a count that is negative at run time lands in the same window, so a
`n` holding -1 shifts by `width - 1`. The rule is Java's, C#'s and
JavaScript's, and it is what makes the rotate above correct at `n == 0`: the
second count is the full width and shifts the value by nothing.

A count written as a **literal** is refused instead when it falls outside
`[0, width)` (**E0001**, `shift_count_too_wide`) — `1 << 32` and
`1 >> -1` are mistakes an author can be told about, and telling them beats
re-answering the first as `1 << 0`. So the modulo is what a count the compiler
cannot read means, not a second answer for one it can.

The count's own type is irrelevant to the window: `x << n` is bounded by `x`'s
width, not by `n`'s. For an integer-lane vector the lane's width is the one
that bounds each lane's count.

Integer literals accept hex (`0xFF`), binary (`0b1010`) and octal (`0o17`)
forms with `_` digit separators. A compound assignment `x op= e` applies
`op` to `x` and `e` and stores the result back into `x`; the bitwise
compound forms desugar through the same path as the arithmetic ones.

**A compound assignment evaluates its target exactly once.** In
`a[f()] += 1` the index expression `f()` runs one time: the target is read
and written through the same address. This is the defining property of the
operator, not an optimisation — the arithmetic and bitwise families ride a
single read-modify-write form all the way to the backend.

The long-hand spelling `a[e] = a[e] + v` is a *plain* assignment, so it
evaluates `e` twice — `a[f()] = a[f()] + 1` calls `f` twice, and the write
lands on the first call's index while the read came from the second's.

When `e` cannot observe being evaluated twice (bindings, literals, field and
element reads, and the eager operators over them — no call, no store, no
allocation), the compiler collapses the two evaluations into the
read-modify-write form, which computes the same value, traps on the same
inputs, and is indistinguishable from the outside. The collapse applies to
a numeric element and to `+`, `-`, `*` and the bitwise operators; division
and remainder keep the long form. A `e` that *can* be observed keeps both
evaluations.

The short-circuit compounds `&&=` / `\|\|=` / `??=` keep their binary
op's laziness — `e` runs only when the assignment can change the
target (`&&=`: target true; `\|\|=`: target false; `??=`: target
null). Because they desugar to `x = x op e`, the target must be a
plain variable or a field chain; an indexed target (whose receiver or
index could re-run user code) is refused with **E0001**
(`logical_compound_target_impure`), and the hint is to stage the
receiver in a local first.

### Safe navigation `?.`

`receiver?.field` and `receiver?.method(args)` reach through a possibly-null
receiver: when `receiver` is null the whole expression short-circuits to
`null` instead of dereferencing, so the result type is the member's type made
nullable. This is the sanctioned way to reach into a `T | null` without first
narrowing it — the plain forms `nullable.field` and `nullable.method()` are
both **E0001**, and their hints point here.

Both forms work on every receiver shape: a primitive or `string`, a class, and
a trait-typed value alike. The guard binds the receiver to a temp evaluated
exactly once and types that temp by the payload, because the member is built
only on the branch where the value is non-null — so member resolution sees a
receiver that is not nullable and needs no per-receiver-kind exception.

The index form `obj?.[i]` is not implemented; see the limits table at the end of
this page.

## Control flow

`if` / `else`, `while`, `do { } while`, `for (i of iter)`, `break`, `continue`, `return`, `match`, `try`/`catch`/`finally`/`throw`, `defer`, `synchronized`.

### `for … of` iterates ranges and arrays

`for (x of iter)` accepts a **range** (`0..n`, `0..=n`) or an **array** —
`T[N]` or `T[]`, in every shape a type says so: an array literal, a static
array, an array parameter, an array-returning call.

```axle
for (v of xs) { … }
// is exactly
for (__for_index of 0..xs.length) { let v = xs[__for_index]; … }
```

That equivalence is the definition, not an illustration: the array form is
desugared to the counted form in sema, so `v` binds what `xs[i]` reads, the
element's ownership behaves as it does on that line, and the iterable is
evaluated once — a call is bound to a temporary first, a binding is re-read
as written.

Everything else is **E0517**. A collection (`ArrayList<T>`, `HashMap<K, V>`)
has no iterator protocol, and a `string` is iterated by index — index those over
`0..items.length` instead. See the limits table at the end of this page.

What the loop accepts is what the type *says* is a run of elements. That
includes a `malloc<T>(n)` buffer, which is a `T[]`, and excludes a pointer to
one heap object: iterating the latter would walk off the end of it.

### `defer` is block-scoped

`defer stmt;` registers `stmt` to run when the **enclosing block** exits — a `return` or `throw` through it, a `break` / `continue` leaving it, or its own fall-through. At the top level of a function body that is function exit; inside a nested block (`if`, `for`, `{ … }`, …) it is the end of that block, where what the deferred statement names is still in scope.

```axle
fn read(path : string) : string ! IOException {
    let f = openFile(path);
    if (someGuard) {
        defer f.close();         // fires when this `if` block is left
        return f.readAll();       // close() runs after readAll, before the return value escapes
    }
    return "";                    // f.close() did NOT register on this path
}
```

Multiple defers in the same block fire in LIFO order (last registered → first to run), and they share that order with the compiler's own scope cleanup: `hir_passes::drop_insertion` holds both in one per-block list, so a `defer` written under a declaration runs before that binding is released. That interleaving is the point — a schedule that ran every deferred body after the block's releases would hand `defer b.close()` an object whose owned buffers are already back with the allocator.

### `try (r : T = …)` is `defer` in one line

`try (a : Ta = initA; b : Tb = initB) { body }` acquires each resource, runs `body` with every resource in scope, and releases each with `close()` at every exit of the block — the normal path and an uncaught throw — in reverse declaration order. It lowers to the manual shape:

```axle
// try (a : Ta = initA; b : Tb = initB) { body }
{ let a : Ta = initA; let b : Tb = initB; defer a.close(); defer b.close(); body }
```

Nothing about the cleanup is special: each `close()` is a `defer`, so it fires by the rule above, and a resource whose own initialiser throws is left with the resources bound before it still closed. The resource's type must declare `close()` — the release is not synthesised.

A `catch` / `finally` tail may follow the resource block, as on a bare `try` — and like a bare `try`, it may also be absent, since releasing the resources is the statement's whole effect:

```axle
try (f : FileInputStream = open(p)) {
    read(f);
} catch e : IOException {
    report(e);
} finally {
    log("done");
}
```

The tail guards the same block the resources close in, which fixes the order: **the closes run first**, then the `catch` the body routed to (the body's exception only reaches it once the block has unwound), then the `finally`. That is the order a Java `try (…) { … } catch (…) { … }` has.

### `synchronized (x) { … }`

The monitor is keyed on the **address** the operand evaluates to, so `x`
must be an object reference. The lock is held for exactly the block, on
normal exit, on `return`, and on a throw.

```axle
class Counter {
    pub(file) n : i32;
    constructor() { self.n = 0; }
}

fn bump(c : Counter) : void {
    synchronized (c) {       // per-object monitor keyed on c's address
        c.n = c.n + 1;
    }
}
```

An operand that names no address is refused with **E0770**
(`synchronized_operand_not_a_reference`): a primitive, a `string`, an
array slot, a struct or enum value, and a stdlib lock handle such as
`ReentrantLock`. Take a lock object through its own `lock()` instead.

A monitor nothing outside the frame can name costs no lock. Sema proves
that for a plain local that is never re-pointed and whose address does not
escape, and the block then emits its body alone.

## Diagnostics at a glance

| Form | Meaning | Diagnostic |
|---|---|---|
| `a === b` with `i32` and `i64` | operands are not one type | E0772 |
| `s === p` on structs | aggregate has no equality | E0761 |
| `1 << 32` | literal shift count outside the width | E0001 (`shift_count_too_wide`) |
| `a[i] &&= b` | target has a call or index | E0001 (`logical_compound_target_impure`) |
| `obj.field` on a `T \| null` that is not narrowed | use `?.`, or narrow first | E0001 (`field_on_nullable_receiver`) |
| `for (x of list)` | not a range or an array | E0517 |
| `for (f of 0.0..2.0)` | range element is not an integer | E0518 |
| `synchronized (n)` on an `i32` | operand has no address | E0770 |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `obj?.[i]`, the safe-navigation index form | Not implemented. Chain through a non-null binding instead. | The postfix index path in `axle_parser` and its lowering in sema. |
| `for … of` over a collection or a string | Rejected with E0517: no iterator protocol for arbitrary iterables. | The iterator-protocol lowering beside `stmt/loops/for_of_array.rs`. |

