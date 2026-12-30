# Operators and control flow

**What.** The expression operators, their precedence, and the statements that steer control. **Why.** Several operators look alike but differ in what they evaluate or convert (`==` against `===`, `??` against `?.`). **How to read it.** Find the operator or the statement below, then read its rule.

| Question | File | Entry point |
|---|---|---|
| How an expression binds | `crates/1-frontend/axle_parser/src/operator.rs` | `infix_binding_power`, `postfix_binding_power` |
| Which statement a keyword opens | `crates/1-frontend/axle_parser/src/statements/mod.rs` | `parse_statement` |
| Equality and identity | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/` | `cmp.rs`, `structural.rs` |
| `for … of` over a held range or a protocol | `crates/2-sema/axle_sema_lowering/src/hir_builder/stmt/loops/` | `for_of_range_value.rs`, `for_of_protocol.rs` |

## Operators

| Group | Operators |
|---|---|
| Arithmetic | `+` `-` `*` `/` `%` (unary `-`) |
| Comparison | `==` `!=` `===` `!==` `<` `<=` `>` `>=` (on `string`, `==` / `!=` compare content) |
| Logical | `&&` `\|\|` `!` |
| Bitwise | `&` `\|` `^` `~` `<<` `>>` `>>>` (integer operands) |
| Assignment | `=` and the compound forms `+=` `-=` `*=` `/=` `%=` `&=` `\|=` `^=` `<<=` `>>=` `>>>=` `&&=` `\|\|=` `??=` |
| Increment | `++` `--` (prefix / postfix) |
| Type / range / null | `as` · `is` / `!is` · `..` / `..=` · `??` |
| Conditional / failure | `c ? a : b` · `expr catch e { … }` ([`exceptions.md`](exceptions.md)) |

### Operator precedence

**Tightest first.** Binary operators on one row share a level and associate to the left unless the row says otherwise.

| Level | Operators | Associates |
|---|---|---|
| 1 | `.` `?.` `::` `[ ]` `( )` | left |
| 2 | postfix `++` `--` | — |
| 3 | prefix `-` `!` `~` `*` `&` `++` `--` | — |
| 4 | `as` | left |
| 5 | `*` `/` `%` | left |
| 6 | `+` `-` | left |
| 7 | `<<` `>>` `>>>` `..` `..=` | left |
| 8 | `<` `<=` `>` `>=` `is` `!is` | left |
| 9 | `==` `!=` `===` `!==` | left |
| 10 | `&` | left |
| 11 | `^` | left |
| 12 | `\|` | left |
| 13 | `&&` | left |
| 14 | `\|\|` | left |
| 15 | `?:` and `??` | right |
| 16 | `=` and every compound assignment | right |
| 17 | `catch` | wraps the whole expression before it |

Three consequences that surprise:

- **Comparison binds tighter than the bitwise operators.** `x & 3 == 1` is `x & (3 == 1)`, so write `(x & 3) == 1`.
- **`..` sits below `+`.** `0..n + 1` is `0..(n + 1)`.
- **`??` and `?:` share one level, grouping to the right.** `a ?? flag ? 1 : 2` is `a ?? (flag ? 1 : 2)`; bracket the `??` to test it first.

`spawn` and `...` take the whole expression that follows them.
A `?` or `!` after a finished expression is refused by name: a failure is declared by the `!` set, not marked at the call site.

### Identity `===` and equality `==`

**`===` / `!==` are reference identity.** They ask whether two names hold the
same object, and are allowed on objects, `T[]` arrays, `Shared<T>`, `Weak<T>`,
trait objects and the nullable forms of those (`x === null` included).

On a value (a number, `bool`, `char`, `string`, enum, struct, tuple, `T[N]`) the question has no
meaning and the pair is **E0772**, with a hint toward `==`.

Sema decides it in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/cmp.rs` through
`HirProgram::has_identity`; the node that reaches codegen is the same `CmpBinary` an address
comparison of two handles already is, so codegen has no identity path of its own.

A `User(id)` whose definition is not registered yet when a body lowers reads
as a reference there: only a definition already in the type table is held to
the value rule. The node carries no comparison kind of its own, so nothing
later can re-ask the question once the definition is known.

An identity comparison is stamped on its `CmpBinary` by a `Ptr(None)` common
operand type (`HirCmpBinary::identity_type`, read back by
`HirCmpBinary::compares_addresses`): codegen compares two addresses, and
`aggregate_equality` leaves the node alone whatever the operand types. `==` is
**not** identity.

**`==` is content equality.** Numbers and `string`s compare by value, a payload-free enum by tag.

A struct, an enum with a payload and a class compare through their `equals` (`@derive(Eq)` or
hand-written): `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/structural.rs` rewrites
`a == b` into `a.equals(b)` at lowering, and `!=` into that call compared with `false`.

A type with no `equals` keeps its `CmpBinary` and `aggregate_equality` refuses it with **E0761**,
whose hint names `@derive(Eq)` and `===`.

A tuple and a `T[N]` have no `equals` to call and are refused the same way, and a mixed-width
numeric pair (`i32 == u32`, `i64 == f64`) compares at the join of the two types, not exactly.

`@derive(Eq, Hashable)` applies to a struct and an enum as well as a class: the
parser desugar (`crates/1-frontend/axle_parser/src/declarations/derive/value.rs`) pushes `equals` /
`hashCode` onto the declaration's method list. An enum's `equals` is a
`match self` over the variants, each arm a `match other` comparing the payload.

### Shifts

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
`n` holding -1 shifts by `width - 1`. Masking the count is what makes the rotate above correct at `n == 0`: the
second count is the full width and shifts the value by nothing.

A count written as a **literal** is refused instead when it falls outside
`[0, width)` (**E0001**, `shift_count_too_wide`) — `1 << 32` and
`1 >> -1` are mistakes an author can be told about, and telling them beats
re-answering the first as `1 << 0`. So the modulo is what a count the compiler
cannot read means, not a second answer for one it can.

The count's own type is irrelevant to the window: `x << n` is bounded by `x`'s
width, not by `n`'s. For an integer-lane vector the lane's width is the one
that bounds each lane's count.

### Literals and compound assignment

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

When `e` cannot observe being evaluated twice (bindings, literals, field and element reads, and the
eager operators over them — no call, no store, no allocation), the compiler collapses the two
evaluations into the read-modify-write form, which computes the same value, traps on the same
inputs, and is indistinguishable from the outside.

The collapse applies to a numeric element and to `+`, `-`, `*` and the bitwise operators; division
and remainder keep the long form. A `e` that *can* be observed keeps both evaluations.

The short-circuit compounds `&&=` / `\|\|=` / `??=` keep their binary op's laziness — `e` runs only
when the assignment can change the target (`&&=`: target true; `\|\|=`: target false; `??=`: target
null).

Because they desugar to `x = x op e`, the target must be a plain variable or a field chain; an
indexed target (whose receiver or index could re-run user code) is refused with **E0001**
(`logical_compound_target_impure`), and the hint is to stage the receiver in a local first.

**`+=` on a `string` concatenates.** `s += t` is `s = s + t`: a new string replaces the old one,
through the canonical `+` on strings, so any value `+` renders may be appended (`s += 7`). It rides
the same desugar and the same pure-target gate as the short-circuit compounds.

Every other arithmetic compound needs a number or a SIMD vector target, updated in place; a struct,
a class or an array target is refused with **E0001** (`arith_compound_non_numeric`).

### Integer overflow wraps, and one switch says so

An integer `+ - *`, unary `-`, `+= -= *=` and `++ --` is taken modulo 2^bits.

The node carries what the source meant (`ArithOverflow`: `Exact` for the plain operator, `Wrapping`,
`Saturating`, `Reported`) and, for a plain one, the engine's verdict (`ArithFit`): a proven
operation lowers to `add nsw` / `nuw`, an unproven one to the plain instruction.

[`value-range/arith-fit.md`](../sema/analyses/value-range/arith-fit.md) holds the engine, the
writers of the verdict and the policy.

What the plain operator does outside the width is one constant, `ArithOverflow::PLAIN_OPERATOR`
(`PlainOverflow::Wraps` or `Traps`), read by `OverflowSafety::can_trap` and
`permits_modular_rewrite` for every pass and by codegen's `ops::overflow` table for the instruction.

Under `Traps` an unproven plain operation lowers to `llvm.*.with.overflow` and an abort, and the
rewrites below require it to wrap or be proven; under `Wraps` they hold for every plain operation.

The intent methods — `wrappingAdd/Sub/Mul/Neg`, `saturatingAdd/Sub/Mul`, `checkedAdd/Sub/Mul` — are
rows of `axle_hir_core::tables::integer_intents`, lowered by
`hir_builder::expr::dispatch::calls::intrinsics::integer_intents` to an arithmetic node with that
meaning (`wrappingNeg` is `0 wrappingSub x`; `checked*` is typed `T | null`).

The receiver and the operand are one integer type: an integer literal retypes to it when it fits,
anything else is **E0810**, and a wrong argument count is **E0811**. A constant expression of the
plain operator that overflows is E0001; an intent method on literals is not folded or diagnosed.

Three rewrites need the operation to wrap or be proven: `Mul` by a power of two as a shift (and a
negative factor is never reduced), a sum folded into a product, and lane-wise vectorisation of
`+ - *` and of a sum reduction.

Hoisting an operation out of a loop, or merging two of them (CSE keys on the meaning), obeys the
same rule. A SIMD operation is lane-wise modular by construction.

A trapping policy keeps a reduction scalar, because the abort sits in its loop body.

### Safe navigation `?.`

`receiver?.field` and `receiver?.method(args)` reach through a possibly-null receiver: when
`receiver` is null the whole expression short-circuits to `null` instead of dereferencing, so the
result type is the member's type made nullable.

This is the sanctioned way to reach into a `T | null` without first narrowing it — the plain forms
`nullable.field`, `nullable.method()` and `nullable[i]` are all **E0001**, and their hints point
here.

Both forms work on every receiver shape: a primitive or `string`, a class, and
a trait-typed value alike. The guard binds the receiver to a temp evaluated
exactly once and types that temp by the payload, because the member is built
only on the branch where the value is non-null — so member resolution sees a
receiver that is not nullable and needs no per-receiver-kind exception.

The index form `obj?.[i]` is not implemented; see the limits table at the end of
this page.

## Control flow

| Statement | Shape | Notes |
|---|---|---|
| conditional | `if c { } else if d { } else { }` | a statement, never a value |
| value choice | `c ? a : b`, `match` | `match` is also a statement ([`enums-and-matching.md`](enums-and-matching.md)) |
| pre-test loop | `while c { }` | |
| post-test loop | `do { } while c;` | |
| counted loop | `for init; cond; update { }` | each of the three may be empty |
| iteration loop | `for (x of iter) { }` | see below |
| jumps | `break;`, `continue;`, `return e;` | the innermost loop; no labels |
| failure | `try` / `catch` / `finally` / `throw` | [`exceptions.md`](exceptions.md) |
| scope exit | `defer`, `drop`, `synchronized` | see below |
| raw access | `unsafe { }` | [`interop-and-crates.md`](interop-and-crates.md) |

**Parentheses around a head are optional** on `if`, `while`, `do … while` and `for` (`for x of xs`, `if s > 0`). `synchronized (x)` requires them.

Without parentheses a `{` after the head opens the body, so a struct literal in a head needs them: `if (P { a: 1 }.ok) { }`.

A loop may carry `@vectorize` or `@unroll(N)` in front of `for`, `while` or `do` ([`resources-and-annotations.md`](resources-and-annotations.md)).

Guard: `tests/samples/compile_pass/` holds the running programs; the parser forms are unit-tested in `crates/1-frontend/axle_parser/src/statements/tests.rs`.

### `for … of` iterates ranges, arrays and iteration protocols

`for (x of iter)` accepts three kinds of iterable:

```text
for (x of iter)
   │
   ├─ a range `lo..hi` / `lo..=hi` ───► counted loop, ends read once
   ├─ a held `Range<T>` value ────────► walked from its `start` / `end` fields
   ├─ an array `T[N]` / `T[]` ────────► `for i of 0..xs.length`, `let x = xs[i]`
   ├─ a class with a protocol ────────► `while` over `next()` or a slot search
   └─ anything else ──────────────────► E0517
```

An array is an iterable in every shape a type says so: a literal, a static array, a parameter, a call result.

```axle
for (v of xs) { … }
// is exactly
for ($for_index of 0..xs.length) { let v = xs[$for_index]; … }
```

That equivalence is the definition of the array form. Sema desugars it, so `v` binds what `xs[i]` reads and the iterable is evaluated once.

**A range is evaluated once too.** In `for (i of lo..hi)` the start and the end are read when the
loop is entered, and the trip count is fixed from then on: a call in `hi` runs once, and a body that
shrinks a name or a field `hi` reads does not shorten the loop.

Sema binds an end that a body write or a program state could change to an immutable `$for_range_end`
local ahead of the loop (the pre-check pass `hir_passes/loops/for_of_range_end.rs`, which runs once
the whole function is lowered).

An end the body cannot change stays in place, since reading it again answers the same:

| End | Stays in place when the body |
|---|---|
| a literal, a constant, a parameter or local, arithmetic over those, the length of an array held in a name | never writes a name it reads; and when the function takes the address of one of those names anywhere (`&n`), also stores through no pointer and calls nothing |
| a field read, or a field's array length | also stores into no field, stores through no pointer, calls nothing, awaits nothing and takes no address |
| the same, reading an element | also stores into no element |
| anything else (a call, for instance) | never: it is read once, before the loop |

When the end is read once, the start is read once first, unless it is a literal, so the two keep the order they are written in. For a per-iteration read, write a `while`.

**A range held in a value is walked from its fields.** `for (i of r)` over a `Range<T>` that is a
binding, a field, a parameter or a call result is written by sema as
`if (r.inclusive) { for (i of r.start ..= r.end) … } else { for (i of r.start .. r.end) … }`, the
body lowered once per arm, so the counted loop codegen lowers is the same one a header range reaches
(`hir_builder/stmt/loops/for_of_range_value.rs`).

A path to a binding is read where it is written; a computed range is evaluated once into a
`$for_range_value` local. A held inclusive range ending at its element type's maximum is walked in
full, like the same range written in the header: no `end + 1` is formed.

The loop takes what the type *says* is a run of elements. A `new T[n]` buffer is a `T[]` and is accepted. A pointer to one heap object is refused: iterating it would walk off its end.

#### The two protocols

A class is iterable when it **declares the methods** of one protocol, with their shapes. Listing `: Iterator<T>` or `: Iterable<T>` is optional; when written it is checked against the contract.

| Protocol | Methods | `for (x of it)` is |
|---|---|---|
| `Iterator<T>` | `hasNext() : bool`, `next() : T` | `while (it.hasNext()) { let x = it.next(); … }` |
| `Iterable<T>` | `nextSlot(start : i64) : i64`, `elementAt(slot : i64) : T` | search a slot, stop on a negative one, `let x = it.elementAt(slot);` |

Sema writes both as ordinary AST, so:

- the element type is what `next()` / `elementAt()` returns;
- a tuple element destructures (`for ([a, b] of it)`);
- `break`, `continue`, `return` and nesting behave as in the hand-written loop.

The desugar and its evaluation rules are in [`../sema/checks/range-and-double-await.md`](../sema/checks/range-and-double-await.md).

`ArrayList<T>`, `HashSet<T>` and `HashMap<K, V>` (over its keys) declare the `Iterable` pair:

- the cursor lives in the loop, so two loops over one collection are independent;
- a loop over an empty collection never runs its body;
- the binding borrows the element: do not read it after the body removed or overwrote that element ([`../stdlib/collections.md`](../stdlib/collections.md#the-binding-after-a-mutation)).

Everything else is **E0517**: a `string`, a `T | null`, a trait-typed iterator, and a buffer held through a plain pointer. Each is refused; the hint names the `for (i of 0..items.length)` loop the author writes by hand.

### `drop x;` releases a value by hand

`drop` is a prefix statement like `return` and `throw`: its operand follows it bare (`drop buf;`,
`drop self.cells;`, `drop a[0];`), and the parenthesised call spelling is refused.

It runs the object's destructor, then returns its block, exactly as the scope exit would; on an
array of owning elements it releases every slot before the buffer.

The place is dead afterwards: reading it, or dropping it again, is **E0506**, and a slot written
with a variable index is emptied at run time so a second `drop` is harmless.

What it cannot release is refused where it is written: an arena reference, a static
`T[N]` array and a field read out of a `Shared<T>` / `Weak<T>` value are **E0001**;
a borrowed parameter, or a field or slot of one, is **E0514**. `unshare` first, or let
the owner release it. `defer` runs a statement at the exit of its block.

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

Multiple defers in the same block fire in LIFO order (last registered → first to run), and they
share that order with the compiler's own scope cleanup: `hir_passes::drop_insertion` holds both in
one per-block list, so a `defer` written under a declaration runs before that binding is released.

That interleaving is the point — a schedule that ran every deferred body after the block's releases
would hand `defer b.close()` an object whose owned buffers are already back with the allocator.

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

The tail guards the same block the resources close in, which fixes the order: **the closes run first**, then the `catch` the body routed to (the body's exception only reaches it once the block has unwound), then the `finally`.

### `synchronized (x) { … }`

The monitor is keyed on the **address** the operand evaluates to, so `x`
must be an object reference. The lock is held for exactly the block, on
normal exit, on `return`, and on a throw.

```axle
class Counter {
    pub(file) n : i32;
    Counter() { self.n = 0; }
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

The verdict and the lowering are in [`../codegen/runtime-interface/synchronized.md`](../codegen/runtime-interface/synchronized.md).

Guard: `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/monitor_exclusion.rs` tests, and `crates/6-tools/axle_cli/tests/integration/synchronized_monitor_ir.rs`.

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| `a === b` on numbers (`i32` and `i64`) | a value has no identity | E0772 | `compile_fail/operators/strict_equals_across_widths_is_e0772.axle` |
| `a === b` on `string`s | a value has no identity | E0772 | `compile_fail/operators/identity_on_string_is_e0772.axle` |
| `a !== b` on enums | a value has no identity | E0772 | `compile_fail/operators/not_identical_on_enum_is_e0772.axle` |
| `1 << 32` | literal shift count outside the width | E0001 (`shift_count_too_wide`) | `compile_fail/shift_count_overflow.axle` |
| `a[i] &&= b`, `xs[i] += "t"` on a `string[]` | target has a call or index | E0001 (`logical_compound_target_impure`) | `compile_fail/operators/compound_logical_impure_target.axle` |
| `c += d` on a class, struct or array | `+=` updates a number or a vector in place | E0001 (`arith_compound_non_numeric`) | `compile_fail/ownership/borrow_escape_compound.axle` |
| `obj.field` on a `T \| null` that is not narrowed | use `?.`, or narrow first | E0001 (`field_on_nullable_receiver`) | `compile_fail/field_on_nullable_unproven.axle` |
| `for (x of obj)` | not a range, an array, or a type with an iteration protocol | E0517 | `compile_fail/loops/for_of_non_iterable.axle`, `compile_fail/loops/for_of_trait_typed_iterator.axle` |
| `for (f of 0.0..2.0)` | range element is not an integer | E0518 | `compile_fail/loops/s08_for_of_float_range.axle` |
| `synchronized (n)` on an `i32` | operand has no address | E0770 | `compile_fail/concurrency/synchronized_on_a_non_reference_is_e0770.axle` |
| `drop x;` followed by a read of `x` | the released place is dead | E0506 | `compile_fail/memory/field_read_after_drop.axle`, `compile_fail/memory/slot_read_after_drop.axle` |
| `drop p.f;` where `p` is a borrowed parameter | the caller still owns the buffer | E0514 | `compile_fail/memory/drop_of_a_field_of_a_borrowed_parameter.axle` |
| `drop` of a static `T[N]` array | cannot be released by hand | E0001 | `compile_fail/memory/drop_of_a_static_array.axle` |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `if` used as a value | Refused by the parser (`unexpected `if` in expression position`); write `?:` or `match`. | A prefix arm in `crates/1-frontend/axle_parser/src/expressions/prefix.rs` |
| Loop labels | `break` and `continue` take no operand and reach the innermost loop. | `statements/mod.rs` of the parser and the loop context in sema |
| `obj?.[i]`, the safe-navigation index form | Not implemented. Chain through a non-null binding instead. | The postfix index path in `axle_parser` and its lowering in sema. |
| `for … of` over a string | Rejected with E0517: a `string` declares neither protocol. | `nextSlot` / `elementAt` on a string surface, once a character read exists. |
| `for … of` over a trait-typed iterator (`it : Iterator<i32>`) | Rejected with E0517. | A trait value that carries its type arguments, beside `crates/2-sema/axle_sema_lowering/src/hir_builder/stmt/loops/for_of_protocol.rs`. The contract cannot name the element type. |
| `@vectorize` on a protocol `for … of` | Rejected with E0292. | The loop is a `while` over method calls. |
| `for … of` over a map's entries | A `HashMap` iterates its keys; the value is `get(key)`. | A tuple-returning `elementAt` on the map. |
