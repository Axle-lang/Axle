# Declarations — order, modifiers, variables, functions

**What it is.** The surface form of a declaration: the modifiers that may sit in front of a name, the visibility ladder, the `;` rule, and how `let`, `const` and `fn` are written. **Why it matters.** Each modifier answers one question about a name (who may see it, who may write it, who owns an argument), and the three channels below keep those questions apart. **How to use it.** Read the modifier table, then the section for the form you are writing.

## Canonical declaration order

```
[visibility] [static] [const] [readonly] name : Type [= value]
```

Example:
```axle
class Limits {
    pub static MAX_SIZE : i32 = 1024;   // class-level, read as `Limits::MAX_SIZE`
    pub(file) used : i32 = 0;           // per instance, set at construction
}
```

One ladder governs both halves of a class. A member — field or method — is its
declaring class's own unless a marker widens it, and the marker is the same
word in both places:

```axle
class Cache {
    entries : i32 = 0;                       // the class's own
    pub(file) hits : i32 = 0;                // every declaration in this file

    fn grow(mut self, n : i32) { … }         // the class's own
    pub(file) fn stats(self) : i32 { … }     // every declaration in this file
    pub fn get(self, k : string) : i32 { … } // everywhere
}
```

A method's grammar is the field's with the type dropped, so
`pub static fn parse(s : string)` and `pub static MAX : i32 = 1` put the same
two words in the same order — one rule, not two. The unmarked rung follows the
declaration form: the declaring class for a `class` member, and for a `struct`
or `enum` member the struct itself — open data, as visible as the type that
holds it, since a struct **is** its state. A struct that needs an invariant is a
class; a struct member can still be narrowed by writing a rung.

The rule, its module key and its exemptions are in
[`sema/checks/visibility.md`](../sema/checks/visibility.md).

## Visibility / modifiers

| Modifier | Effect |
|---|---|
| `pub` … `pub(crate)` … `pub(file)` … `pub(derived)` | **The visibility ladder** — `pub` optionally narrowed, never a `public` / `private` / `protected` keyword. On a top-level item, `pub` exports it **across the crate boundary** and its absence keeps it crate-private. On a class **member** — field or method alike — the rungs nest: the declaring class (a `struct`'s or `enum`'s: open, as visible as the type itself), `pub(derived)`, `pub(file)`, `pub(crate)`, `pub`. Sema enforces them at the one point each kind of access is built; the full rule, the module key and the exemptions are in [`sema/checks/visibility.md`](../sema/checks/visibility.md). See also [Crates & workspaces](interop-and-crates.md#crates--workspaces). |
| `static` | **Class-level, not per instance.** On a method: no receiver, called `Class::method(…)`; a class method with neither `self` nor `static` is a parse error. On a **class** field: one slot for the class, read as `Class::FIELD`, taking no space in any instance and no GEP offset. It requires a constant initialiser — nothing constructs a class-level slot per object, so there is no later moment at which it could be given a value — and that value is materialised at each use, so a static field is a class-scoped **constant**. A `struct` field and an `enum` variant refuse it at parse: a struct is a value with no class behind it, and a variant is not storage. Written after the visibility, like every other field modifier. |
| `readonly` | Read-only field — assignable only inside the owning class's constructor (on `self`); any other write is **E0004**. |
| `const` | On a **field** (with `[static] [const] [readonly]` above): a field-mutability marker. At **file scope**: a top-level constant. It is not a local-binding keyword — inside a body, write `let` (never reassigned) or `var` (reassigned). See [Variable declarations](#variable-declarations). |
| `mut` | On a parameter or a receiver only: the ownership prefix saying the callee writes what the caller passed. It is not a binding marker — `let mut` is a parse error that names `var`. See [Variable declarations](#variable-declarations). |
| `Shared<T>` | refcount + cross-thread (type, not a modifier — see [`../memory/tiers/shared-refcount.md`](../memory/tiers/shared-refcount.md)) |
| `async` | `async fn` only — the body is rewritten into a coroutine state machine; calling it mints `Future<T>`. See [`async fn`](#async-fn) below. |

These modifiers span **three orthogonal channels** — keep them distinct:

1. **Ownership of a parameter** — the prefixes `own` (consume) and `mut`
   (mutable borrow), default = immutable borrow. They govern *who owns the
   argument*, only at a parameter position.
2. **Sharing of a heap value** — the `Shared<T>` *type* (refcounted,
   cross-thread). It governs *aliasing/lifetime*, and is a type, not a prefix.
3. **Assignability of a binding, writability of a field** — `let` (binding)
   refuses a new value for the name, `readonly` (field) refuses a write after
   the constructor (both E0004). Neither governs ownership or sharing. A
   `let` keeps what its name designates: the handle of an object, a `T[]` or
   a `Shared<T>`, whose contents stay writable through it, and the whole of a
   struct, a tuple or a `T[N]`, which it freezes — a field, an element, a
   `mut self` call or a `mut` grant on one is E0004 (`let_value_written`). A
   `var` that read a struct out of a place without `copy` and is then written
   in part is E0799. Both are one door,
   `hir_builder::expr::access_grp::value_write`, asked by the field and
   element assignment, the `mut self` receiver and the `mut` grant. The
   written place is followed to its local through fields, elements and tuple
   elements of values (`HirExpr::local_holding_the_value`); a step through an
   object, a `T[]` or a pointer is a handle and stops the walk.

### `async fn`

The body is rewritten into a coroutine state machine
(`concurrency/async_lowering`). Calling it runs the body up to its first wait and mints a `Future<T>`; `await` drives the cooperative event loop of the awaiting thread,
where several machines interleave. Another thread runs its own loop over its own
task table and reactor.

**What the body refuses.** Each gate is scoped to an `async fn` body — the same
shapes are legal in an ordinary function:

| Code | Refuses | Sample (under `tests/samples/compile_fail/concurrency/`) |
|---|---|---|
| E0721 | `await` inside a loop | `async_await_in_loop.axle` |
| E0722 | `await` inside `defer` / `synchronized` / `try`-with-`finally` — a bare `try`/`catch` around an `await` is allowed (the NodeJS model). A `try (r : T = …)` resource's close is a `defer`, so the rule reaches it through the `defer` spelling, not the `try` — except when the form carries its own `finally`, which is a `try`-with-`finally` and refused as one | `async_await_in_try_finally.axle` |
| E0723 | `async fn main` | `async_main.axle` |
| E0725 | an arena allocation (no sample; unit test `test_async_check_arena_alloc_in_async_emits_e0725`) | none |
| E0726 | a body with no suspension point | `async_no_suspension.axle` |
| E0767 | anything that parks the task driving the machine: a `synchronized` block, or a call reaching a function that waits | `async_fn_enters_synchronized_is_e0767.axle` |

E0724 (`spawn` of an `async fn`) is retired and never emitted: `spawn` of an
`async fn` drives the coroutine on the spawned task, and an `async fn` may
`spawn` a `Future<T>` and `await` it across a suspension.

**One error channel.** A `throw` re-raises at the awaiting site and is caught by
an in-body `try`/`catch`.

**The awaitables.**

- `Async::sleep(ms) : Future<void>` is the base awaitable.
- `await t.timeout(ms)` resolves with a deadline or throws `TimeoutException`, caught
  by the same `try`/`catch`.
- `Future::all(futures)` joins a `Future<T>[]` into one
  storable `Future<T[]>` (E0738 operand shape, E0739 arity).
- The awaitable stdlib IO: `Socket.connectAsync` / `readAsync` / `writeAsync`
  and `ServerSocket.acceptAsync` arm the OS event queue behind `io_poller`
  (epoll / kqueue / event ports / IOCP); `dnsResolveAsync` runs on the
  runtime's elastic offload worker pool.
- HTTP is not among them: `HttpClient::getAsync` / `postAsync` are written in
  Axle and `spawn` the exchange, answering a `Future<string>` whose `await` is
  itself a suspension point.
- File IO has no async verbs. See the limits table at the end of this page.

## Modifier, signature or annotation

**The rule.** A property of a function is written as a modifier or in its signature when removing it makes a caller stop compiling. It is an annotation when no caller can tell.

| Property | Does a caller notice? | Written as |
|---|---|---|
| `pub`, `pub(crate)`, `pub(file)`, `pub(derived)` | Yes: the name is no longer reachable | modifier |
| `static` | Yes: the call is `Class::method(…)` | modifier |
| `async` | Yes: the call answers a `Future<T>` | modifier |
| `self`, `mut self`, `own self`; `own` and `mut` on a parameter | Yes: the caller must give or lend | signature |
| `! E` | Yes: the caller must catch or declare it (E0005) | signature |
| `@inline`, `@heat`, `@float`, `@vectorize`, `@unroll` | No: the program computes the same value | annotation |
| `@target`, `@link`, `@layout` | No: they describe the binding to what lies outside the program | annotation |
| `@derive` | No: it generates code beside the declaration | annotation |

`@wait(parks)` is the one annotation that fails the test: a caller notices it (an `async fn` may not call a function that parks, E0767). It is written by the standard library alone, and a program that writes it is refused (E0011, E0012), because an annotation is a claim taken at its word.

## Statement termination

Every statement ends with a mandatory `;` — variable declarations,
expression statements, `return` / `break` / `continue` / `throw`, and
`super(...)`. There is **no** automatic semicolon insertion and no
newline-based termination; a missing `;` is a parse error. Block-bodied
forms (`if` / `while` / `for` / `match` / a function or class body) are
terminated by their closing `}` and take no trailing `;`. The `;` inside
a `for (init; cond; step)` header separates clauses, not statements.

## Variable declarations

A binding is written with `let` when the name is never given a new value,
and with `var` when it is. The type annotation is optional; it is inferred
from the initialiser when absent.

```axle
let x : i32 = 0;          // never reassigned; `x = 1;` is E0004
let y = "hello";          // type inferred → string
var n : i32 = 0;          // reassigned
n = n + 1;                // the keyword is what allows this
```

**Two axes, two words.** `let` / `var` answer whether the *name* is
re-bound. `mut` answers whether a *callee* writes what its caller passed,
and appears on a parameter or a receiver only. A local has no caller, so
`mut` has no role on one: `let mut x` is refused by the parser
(`ERR_LET_MUT_IS_VAR`) with a hint naming `var`.

A destructuring binding takes the same keyword, and it covers every name it
introduces — the syntax has no per-name form:

```axle
let (q, r) = divmod(17, 5);
var (a, b) = pair();   // both names reassignable
```

### `let` semantics

- **The name, not the value.** Sema rejects re-binding a `let` — `x = 7`,
  `x += 7`, `x++` — with **E0004 "Cannot assign to immutable variable"**
  (`hir_builder/expr/access_grp/lvalue.rs`). A write that changes what the
  binding holds without re-binding it is accepted: a field (`p.x = 7`), an
  element (`a[0] = 7`), a deref (`*q = 7`), a `mut self` call, or the binding
  lent to a `mut` parameter. Freezing the contents would not hold anyway: an
  object or an array is reached through any alias of it, so a frozen `let`
  would be written through the next `var` that names the same object.
- **Range tracking.** A scalar has nothing to write but itself, so a scalar
  `let` keeps its initial value for the whole scope, and sema carries the
  inferred `[lo, hi]` range to every later read for bounds analysis. A `var`
  binding is tracked too, but every write invalidates what was proven about
  it (see [`../sema/analyses/value-range/range.md`](../sema/analyses/value-range/range.md)).
  The same scalar argument is what lets `const_fold` substitute a `let`
  integer's literal.
- **Compile-time `const`.** When the initialiser is a constant
  integer expression, the value participates in `T[N]` array sizes
  and other compile-time slots — see
  [`../sema/lowering/int-eval.md`](../sema/lowering/int-eval.md).
- **Function parameters.** A parameter is never re-bound: `p = …` is
  **E0004** (`parameter_reassignment`), and the hint says to copy it into a
  `var` of its own name (`var left = copy p;` for a struct the body changes in
  part, which is E0799 without `copy`). The one exception is a `mut` parameter held by value
  (a struct, a tuple, a `T[N]`): its name is the caller's value, so
  `p = Point { … }` writes the caller, as `p.x = …` does
  (`compile_pass/structs/mut_param_whole_value_store_writes_through.axle`). A
  `mut` object or array is a handle, and re-binding it would leave the caller's
  untouched, so it is refused like any other. No local may take a
  parameter's name (**E0003**, `local_reuses_parameter_name`) — a `let` /
  `var`, a destructuring, a `for … of` variable, a `catch` binding or a `match`
  binder — so inside the body the name always means what the caller passed.
  `lower_param::bind_param` binds that one exception `Mutability::Mutable`
  and every other parameter `Immutable`, and the assignment door reads the
  binding alone. What a callee writes
  *through* a parameter is its `OwnershipKind`: plain is read only (E0283),
  `mut` writes the caller's value, and `mut` on a number, a `bool`, a
  `char`, a `string` or an enum is **E0797** — nothing reaches the caller
  through one. The call site mirrors the parameter's contract: an argument
  that is a place the caller still holds (a local, a parameter, a field, an
  element) is written `f(mut x)` for a `mut` parameter and `f(own x)` for an
  `own` one, and bare for a parameter that reads. A bare place for a `mut` or
  `own` parameter is **E0798**; a marker the parameter does not claim, or one
  over a temporary, is **E0795**. A temporary (`keep(new Box(1))`) takes no
  marker; a receiver (`b.bump()`) stays implicit. The rule is on
  [`../sema/lowering/value-gestures.md`](../sema/lowering/value-gestures.md).

```axle
fn main() : void {
    let limit : i32 = 10;
    for (i of 0..limit) {
        print(i);
    }
    // limit = 20      // ❌ E0004 — Cannot assign to immutable variable `limit`
}
```

### Top-level constants

A `const` / `let` written at file scope is a **top-level constant**:

```axle
const SCREEN_W : i32 = 960;
const GRAVITY  : f64 = -9.81;
const TITLE          = "axle";   // type inferred → string
```

The two spellings are synonyms *there* and nowhere else: neither carries
runtime storage, so both are the same immutable global. `let` is also accepted
at file scope; `const` is the spelling that says what the item is.

Inside a body, `const` is refused (`ERR_CONST_LOCAL_IS_LET`): a local
binding is a `let`, and being immutable is what a `let` already is.

The initialiser must be a compile-time constant: a literal, an operator over
constants (arithmetic, bitwise, shifts, comparisons, `&&` / `||`, `-` / `!` /
`~`), or the name of another constant. Pass 1 folds it
(`crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/global_const_eval.rs`, literals in `global_const_literals.rs`,
operators in `global_const_fold.rs` and `global_const_operands.rs`, names in
`global_constants.rs`), so a name resolves to a constant declared **above or
below** — a forward read folds the other constant on demand and registration
reuses the value. Three refusals, all **E0720**: a missing or non-constant
initialiser (a call: nothing runs while pass 1 registers ids), a name that is
not a constant (the message names the constant that read it; a file-scope
`var` is a variable and is one too), and a cycle (`A` defined from `B`
defined from `A`).

Folding keeps the language's typing, the one a local binding has, and asks the
same functions. The declared type reaches an expression made **only of
literals** and operators (`const A : i8 = 1 + 1`), an integer one through an
integer slot and a float one through a float slot, never a named constant: a
constant keeps its own type, so `A / B` over two `i32` constants is the integer
quotient, widened into an `f64` slot once it is computed, and `~U` over a `u32`
complements 32 bits. A literal beside an **unsigned** operand takes its type
(`U + 255` is a `u32` operation); beside a signed or a float operand it keeps the
type its value gives it (`i32`, `i64`, `u64`) and the two meet at the wider, so
`BASE * 1099511627776` over an `i32` is an `i64`, however the literal is
spelled. Two typed operands meet by the language's own numeric join, which
refuses a signed beside an unsigned one, and the finished value is carried into
the slot by the rule `let x : T = value` applies (`u32` does not reach `i64`,
`i32` reaches `f64`), so `const X : i32 = 1 < 2;` is a mismatch (**E0001**). An
`f32` constant is rounded to single precision after every operation, so it
compares and widens as the run-time value would. A failed read, a refused
operator or a mismatched pair leaves a poison constant of type `Error` that
every operator above it answers with itself: one mistake is one diagnostic.
Integers fold in `i128`. `+ - *` and negation are errors (**E0001**) when the
result does not fit its type, where a runtime operation would wrap; a shift is a
bit operation and wraps like the instruction (`1 << 31` over an `i32` is its
sign bit, `-1 >>> 1` is the logical shift of the unsigned image), and only a
count outside `0..width` is refused, as for a literal count at run time. An
integer zero divisor is **E0019** (a float one follows IEEE-754). An initialiser
whose type contradicts the annotation is **E0001**. Sema evaluates the value and
codegen materialises it inline at each read (constants carry no runtime
storage). A top-level constant is visible to any module that imports it
(`use crate::config::SCREEN_W;`), so it is the idiomatic way to **export**
shared tunables across a project, and a `pub` one crosses a crate
boundary like any other item: a dependent writes `use dep::SCREEN_W;` and
binds the dependency's own slot. A non-`pub` global stays private to its
crate and reads as **E0028**, which says "you may not" rather than "it is
not there".

## Function declarations

```axle
fn name(p1 : T1, p2 : T2) : R ! Exc1, Exc2 {
    // body
}
```

- No default arguments — every parameter is written at every call site. A `Parameter` carries a name, a type, an ownership kind, a span and a `noalias` flag, and no default; `p2 : T2 = v` stops at the `=`.
- `! Exc1, Exc2` error set in the return type — see [Exceptions](exceptions.md#exceptions)
- Ownership prefixes on params: `mut name: T` (mutable borrow), `own name: T` (move/consume), nothing (read-only borrow)
- Refcounted handles use the `Shared<T>` type (not a prefix): `fn f(x: Shared<Cell>)`
- `@inline(always | never)` on a function or method overrides the size-based inlining decision (`HirFunction::inline_request`); `always` beside `@heat(cold)` is **E0001**
- Two parameters cannot share a name (**E0003**), except `_`: a `_` parameter
  binds no name, so it may repeat and the body cannot read it

### Argument names at the call site

An argument may carry the name of the parameter it is written in front of:

```axle
Texture::checker(size: 128, cells: 8, a: orange, b: brown);
```

The label is checked against the callee's declaration and then removed, so the
lowered call is exactly the one the positional form produces. It works on a
free function, a constructor, an instance method, and a static method, and it
mixes freely with positional arguments.

**A label annotates a position; it does not move the value.** `checker(cells:
1, size: 2)` is **E0745**, not a reorder. Naming without reordering already
buys both things the label is for — the call site says what each value is, and
a swapped pair becomes a compile error instead of a runtime bug. Reordering
would additionally raise the evaluation-order question: arguments evaluate left
to right as written, so permuting the lowered list changes that order,
observably as soon as an argument calls something. Answering it means binding
each argument to a temporary in source order and calling with the temporaries —
a separate change, pinned by
`tests/samples/compile_fail/functions/named_argument_out_of_order.axle`.

A label whose name matches no parameter of the callee is E0745 too. So is one
written at a call whose declared parameters are not reachable — a builtin such
as `println`, whose variadic signature names nothing. A label is never
silently ignored: dropping one would leave a wrong label reading as a correct
one, which is the failure the feature exists to prevent.

## See also

- [`../language.md`](../language.md) — the language spec index
- [`types.md`](types.md) — Types
- [`modules-and-imports.md`](modules-and-imports.md) — `use`, module aliases, re-exports
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
- [`enums-and-matching.md`](enums-and-matching.md) — Enums and pattern matching

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `readFileAsync` / `writeFileAsync` | Not implemented: the file IO surface has no async verbs. There is no fd the reactor can watch for a regular file. | The file module of `axle_stdlib`, beside the reactor-backed socket verbs. |
| Default values on parameters (`p : T = v`) | Not implemented: `Parameter` carries a name, a type, an ownership kind, a span and a `noalias` flag, and the parser reads no `=`. The stdlib uses name families (`appendI32`, `appendI64`) instead. | `Parameter` in `crates/0-base/axle_ast/src/declaration/function.rs`, with the constant-only rule of E0760 reused for the default. |
| Reordering arguments by label (`f(b: 1, a: 2)`) | Refused with E0745: a label names a position and does not move the value. The open question is evaluation order. | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/args/named_args.rs`, by binding each argument to a temporary in source order before the call. |
| Assignment to a class `static` field | A static field is read through `::` as a class-scoped constant. Whether a write has any form is **Unverified**: no search reached the write path. | The lvalue path in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/lvalue.rs`, beside `enforce_field_writable`. |

## Diagnostics at a glance

| Form | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|
| `let mut name` | parse error (`ERR_LET_MUT_IS_VAR`) | `compile_fail/variables/let_mut_is_refused.axle` |
| assignment to an immutable `let` binding | E0004 | `compile_fail/functions/const_reassignment.axle`, `compile_fail/variables/let_is_not_reassigned.axle` |
| a local named like a parameter (`var n = n;`) | E0003 | `compile_fail/variables/local_takes_a_parameter_name.axle` |
| reassigning a parameter, except a `mut` one held by value | E0004 | `compile_fail/variables/parameter_is_not_reassigned.axle`, `compile_fail/variables/mut_parameter_is_not_reassigned.axle` |
| `mut` on a number, `bool`, `char`, `string` or enum parameter | E0797 | `compile_fail/ownership/mut_parameter_of_a_number.axle`, `compile_fail/ownership/mut_parameter_of_a_string.axle`, `compile_fail/ownership/mut_parameter_of_an_enum.axle` |
| a place given to a `mut` or `own` parameter without `mut` / `own` | E0798 | `compile_fail/ownership/mut_parameter_given_a_bare_place.axle`, `compile_fail/ownership/own_parameter_given_a_bare_place.axle` |
| a marker the parameter does not claim, or over a temporary | E0795 | `compile_fail/ownership/mut_written_for_a_parameter_that_only_reads.axle`, `compile_fail/ownership/own_written_for_a_mut_parameter.axle`, `compile_fail/ownership/grant_written_over_a_temporary.axle` |
| every grant written as the parameter claims it | accepted | `compile_pass/ownership/call_site_grants_mirror_the_parameter.axle` |
| a field, an element or a `mut self` call through a `let` object or `T[]` | accepted | `compile_pass/variables/let_keeps_a_value_and_a_handle.axle` |
| a field, an element or a `mut self` call through a `let` struct, tuple or `T[N]` | E0004 | `compile_fail/variables/let_struct_field_is_not_written.axle`, `compile_fail/variables/let_struct_mut_self_is_not_called.axle`, `compile_fail/variables/let_fixed_array_element_is_not_written.axle` |
| a `var` read out of a place without `copy`, then written in part | E0799 | `compile_fail/variables/var_copy_of_an_element_written_without_copy.axle` |
| `p = S { … }` on a `mut` struct parameter | accepted, writes the caller | `compile_pass/structs/mut_param_whole_value_store_writes_through.axle` |
| the try-with-resources binding is written | E0004 | `compile_fail/exceptions/try_resource_binding_is_immutable.axle` |
| a top-level initialiser that is not a constant | E0720 | `compile_fail/globals/non_const_initializer.axle` |
| a top-level constant that reads a file-scope `var` or forms a cycle | E0720 | `compile_fail/globals/const_mutable_global.axle`, `compile_fail/globals/const_cycle.axle` |
| an integer constant divided by zero | E0019 | `compile_fail/globals/const_division_by_zero.axle` |
| a non-`pub` global read from another crate | E0028 | none; held by the unit test `test_workspace_cross_crate_private_global_import_is_rejected` in `crates/2-sema/axle_sema/tests/pipeline/workspace.rs` |
| a `const` written inside a body | parse error `ERR_CONST_LOCAL_IS_LET` | none |
| a label that names no parameter, or a label out of position | E0745 | `compile_fail/functions/named_argument_out_of_order.axle` |
| `@inline(always)` with `@heat(cold)` | E0001 | `compile_fail/functions/inline_always_declared_cold.axle` |
| `Future::all` on a value that is not `Future<T>[]` | E0738 | `compile_fail/concurrency/future_all_not_array.axle` |
| `Future::all` with the wrong number of arguments | E0739 | none |
