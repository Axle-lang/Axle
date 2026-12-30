# Declarations — order, modifiers, variables, functions

**What.** The surface form of a declaration: modifiers, the visibility ladder, the `;` rule, `let`, `const` and `fn`.

**Why.** Each modifier answers one question about a name: who may see it, who may write it, who owns an argument.

**How to read it.** Take the modifier table, then the section for the form you are writing.

| Question | File | Entry point |
|---|---|---|
| Which modifiers a member takes | `crates/1-frontend/axle_parser/src/declarations/structs/mod.rs` | `try_parse_member`, `parse_field_modifiers` |
| A retired word (`async`, `native`) | `crates/1-frontend/axle_parser/src/declarations/retired_spelling.rs` | `refuse_retired_spelling` |
| Folding a top-level constant | `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/global_const_eval.rs` | `eval_global_const` |
| A class `static` field | `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/class_statics.rs` | `register` |
| Argument labels | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/args/named_args.rs` | the E0745 check |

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

A method's grammar is the field's with the type dropped, so `pub static fn parse(s : string)` and
`pub static MAX : i32 = 1` put the same two words in the same order — one rule, not two.

The unmarked rung follows the declaration form: the declaring class for a `class` member, and for a
`struct` or `enum` member the struct itself — open data, as visible as the type that holds it, since
a struct **is** its state.

A struct that needs an invariant is a class; a struct member can still be narrowed by writing a
rung.

The rule, its module key and its exemptions are in
[`sema/checks/visibility.md`](../sema/checks/visibility.md).

## Visibility / modifiers

| Modifier | Effect |
|---|---|
| `pub` … `pub(crate)` … `pub(file)` … `pub(derived)` | The visibility ladder; see [below](#the-visibility-ladder) |
| `static` | Class-level, not per instance; see [below](#static) |
| `readonly` | Read-only field — assignable only inside the owning class's constructor (on `self`); any other write is **E0004**. |
| `const` | Field marker, or a file-scope constant; see [below](#const-and-mut) |
| `mut` | The callee writes what the caller passed; see [below](#const-and-mut) |
| `Shared<T>` | refcount + cross-thread (type, not a modifier — see [`../memory/tiers/shared-refcount.md`](../memory/tiers/shared-refcount.md)) |

#### The visibility ladder

The ladder is `pub`, optionally narrowed; there is no `public` / `private` / `protected` keyword.

| Where | Without `pub` | Rungs, narrowest to widest |
|---|---|---|
| top-level item | private to the crate | `pub` exports it **across the crate boundary** |
| `class` member (field or method) | the declaring class | `pub(derived)`, `pub(file)`, `pub(crate)`, `pub` |
| `struct` / `enum` member | open, as visible as the type | the same rungs narrow it |

Sema enforces the rungs where each kind of access is built. The module key and exemptions are in [`sema/checks/visibility.md`](../sema/checks/visibility.md); see also [Crates & workspaces](interop-and-crates.md#crates--workspaces).

#### `static`

**Class-level, not per instance.** It is written after the visibility, like every field modifier.

| On | Meaning |
|---|---|
| a method | no receiver, called `Class::method(…)`; a class method with neither `self` nor `static` is a parse error |
| a **class** field | one slot for the class, read as `Class::FIELD`; no space in an instance, no GEP offset |
| a `struct` field or an `enum` variant | parse error: a struct is a value with no class behind it, a variant is not storage |

A `static` field needs a constant initialiser, since no constructor ever builds a class slot. The value is materialised at each use, so the field is a class-scoped **constant**.

#### `const` and `mut`

**`const`.** On a **field** (with `[static] [const] [readonly]` above): a field-mutability marker. At **file scope**: a top-level constant. It is not a local-binding keyword — inside a body, write `let` (never reassigned) or `var` (reassigned). See [Variable declarations](#variable-declarations).

**`mut`.** On a parameter or a receiver only: the ownership prefix saying the callee writes what the caller passed. It is not a binding marker — `let mut` is a parse error that names `var`. See [Variable declarations](#variable-declarations).

These modifiers span **three orthogonal channels** — keep them distinct:

1. **Ownership of a parameter** — the prefixes `own` (consume) and `mut`
   (mutable borrow), default = immutable borrow. They govern *who owns the
   argument*, only at a parameter position.
2. **Sharing of a heap value** — the `Shared<T>` *type* (refcounted,
   cross-thread). It governs *aliasing/lifetime*, and is a type, not a prefix.
3. **Assignability of a binding, writability of a field** — `let` (binding) refuses a new value for
   the name, `readonly` (field) refuses a write after the constructor (both E0004). Neither governs ownership or sharing.

What a `let` freezes depends on what the name designates:

| The `let` holds | Writing through it |
|---|---|
| the handle of an object, a `T[]` or a `Shared<T>` | the contents stay writable |
| a struct, a tuple or a `T[N]` | frozen: a field, an element, a `mut self` call or a `mut` grant is E0004 (`let_value_written`) |

A `var` that read a struct out of a place without `copy` and is then written in part is E0799.

The `let` refusals pass one door, `hir_builder::expr::access_grp::value_write`, asked by field and element assignment, the `mut self` receiver and the `mut` grant.

```text
  s.pos.x = 1        follow fields, elements and tuple elements of values
      │              (HirExpr::local_holding_the_value)
      ▼
  local reached? ──► `let` ──► E0004
      │
      └─ a step through an object, a T[] or a pointer is a handle: stop
```

### A function that waits

Nothing in a declaration says that a function waits, and its callers do not
change: `f(x)` waits for the result, `spawn f(x)` gives a `Future<T>`. `async` is
an ordinary identifier; before a declaration or a block it earns a parse error
that says what to write (`async_is_not_a_keyword.axle`).

**One error channel.** A `throw` re-raises at the awaiting site and is caught by
an in-body `try`/`catch`.

**The awaitables.**

- `spawn sleep(ms) : Future<void>` is a timer. `sleep(ms)` waits in place.
- `await t.timeout(ms)` resolves with a deadline or throws `TimeoutException`, caught
  by the same `try`/`catch`.
- `Future::all(futures)` joins a `Future<T>[]` into one
  storable `Future<T[]>` (E0738 operand shape, E0739 arity).
- The stdlib's waits are ordinary verbs, which a spawned function makes without
  a stack. `Socket.connect` / `read` / `write` and `ServerSocket.accept` arm the
  OS event queue behind `io_poller` (epoll / kqueue / event ports / IOCP);
  `dnsResolve` runs on the runtime's elastic offload worker pool.
- HTTP is written in Axle over those verbs: to overlap requests, `spawn` a
  function that makes one.
- File IO has no awaitable verbs. See the limits table at the end of this page.

## Modifier, signature or annotation

**The rule.** A property of a function is written as a modifier or in its signature when removing it makes a caller stop compiling. It is an annotation when no caller can tell.

| Property | Does a caller notice? | Written as |
|---|---|---|
| `pub`, `pub(crate)`, `pub(file)`, `pub(derived)` | Yes: the name is no longer reachable | modifier |
| `static` | Yes: the call is `Class::method(…)` | modifier |
| `self`, `mut self`, `own self`; `own` and `mut` on a parameter | Yes: the caller must give or lend | signature |
| `! E` | Yes: the caller must catch or declare it (E0005) | signature |
| `@inline`, `@heat`, `@float`, `@vectorize`, `@unroll` | No: the program computes the same value | annotation |
| `@target`, `@link`, `@layout` | No: they describe the binding to what lies outside the program | annotation |
| `@derive` | No: it generates code beside the declaration | annotation |

`@wait(parks)` is written by the standard library alone, on a native that waits: it
tells the compiler what no body can show. A program that writes it is refused
(E0011, E0012), because an annotation is a claim taken at its word.

## Statement termination

Every statement ends with a mandatory `;` — variable declarations, expression statements, `return` /
`break` / `continue` / `throw`, and `super(...)`. There is **no** automatic semicolon insertion and
no newline-based termination; a missing `;` is a parse error.

Block-bodied forms (`if` / `while` / `for` / `match` / a function or class body) are terminated by
their closing `}` and take no trailing `;`. The `;` inside a `for (init; cond; step)` header
separates clauses, not statements.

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

**The name, not the value.** Sema rejects re-binding a `let` (`x = 7`, `x += 7`, `x++`) with **E0004 "Cannot assign to immutable variable"** (`hir_builder/expr/access_grp/lvalue.rs`).

| Through a `let` that holds a handle | Verdict |
|---|---|
| a field (`p.x = 7`), an element (`a[0] = 7`), a deref (`*q = 7`) | accepted |
| a `mut self` call, or lending the binding to a `mut` parameter | accepted |

Freezing the contents would not hold: an object or an array is reached through any alias, so a frozen `let` would be written through the next `var` naming the same object.

- **Range tracking.** A scalar has nothing to write but itself, so a scalar `let` keeps its initial value for the whole scope, and sema carries the inferred `[lo, hi]` range to later reads for bounds analysis.
  - A `var` is tracked too, but every write invalidates what was proven about it (see
    [`../sema/analyses/value-range/range.md`](../sema/analyses/value-range/range.md)).
  - The same argument lets `const_fold` substitute a `let` integer's literal.
- **Compile-time `const`.** When the initialiser is a constant
  integer expression, the value participates in `T[N]` array sizes
  and other compile-time slots — see
  [`../sema/lowering/int-eval.md`](../sema/lowering/int-eval.md).

#### Function parameters

**A parameter is never re-bound.** `p = …` is **E0004** (`parameter_reassignment`), and the hint says to copy it into a `var` of its own name (`var left = copy p;` for a struct the body changes in part, which is E0799 without `copy`).

| Case | Rule |
|---|---|
| a `mut` parameter held by value (struct, tuple, `T[N]`) | the one exception: the name is the caller's value, so `p = Point { … }` writes the caller, as `p.x = …` does, whatever place the caller named (a binding, a field, an element, a tuple element) |
| a `mut` object or array | a handle; re-binding it would leave the caller's untouched, so refused |
| a local named like a parameter (`let`, `var`, destructuring, `for … of` variable, `catch` or `match` binder) | **E0003** (`local_reuses_parameter_name`) |

So inside the body the name always means what the caller passed. `lower_param::bind_param` binds the exception `Mutability::Mutable` and every other parameter `Immutable`; the assignment door reads the binding alone. Sample: `compile_pass/structs/mut_param_whole_value_store_writes_through.axle`.

**What a callee writes through a parameter is its `OwnershipKind`.**

| Written | Callee may | Refusal |
|---|---|---|
| plain | read only | E0283 on a write |
| `mut` | write the caller's value | **E0797** on a number, `bool`, `char`, `string` or enum: nothing reaches the caller through one |
| `own` | consume it | |

**The call site mirrors the contract** ([`../sema/lowering/value-gestures.md`](../sema/lowering/value-gestures.md)).

| Argument | Written | Mistake |
|---|---|---|
| a place the caller still holds (local, parameter, field, element), `mut` or `own` parameter | `f(mut x)` / `f(own x)` | bare: **E0798** |
| the same, for a parameter that reads | `f(x)` | a marker: **E0795** |
| a temporary (`keep(new Box(1))`) | no marker | a marker: **E0795** |
| a receiver (`b.bump()`) | implicit | |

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

**The initialiser must be a compile-time constant:** a literal, an operator over constants (arithmetic, bitwise, shifts, comparisons, `&&` / `||`, `-` / `!` / `~`), or the name of another constant.

#### Folding (pass 1)

```text
 initialiser ──► global_const_eval ──► literals  (global_const_literals.rs)
                       │               operators (global_const_fold.rs, global_const_operands.rs)
                       │               names     (global_constants.rs)
                       ▼
              name declared above or below: a forward read folds the other
              constant on demand, registration reuses the value
```

All these files are in `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/`.

| Refused with **E0720** | Note |
|---|---|
| a missing or non-constant initialiser | a call too: nothing runs while pass 1 registers ids |
| a name that is not a constant | the message names the constant that read it; a file-scope `var` is one |
| a cycle (`A` from `B` from `A`) | |

**Folding keeps the typing a local binding has**, and asks the same functions.

| Situation | Typing |
|---|---|
| an expression made only of literals and operators (`const A : i8 = 1 + 1`) | the declared type reaches it: integer through an integer slot, float through a float slot |
| a named constant | keeps its own type: `A / B` over two `i32` is the integer quotient, then widened into an `f64` slot; `~U` over a `u32` complements 32 bits |
| a literal beside an **unsigned** operand | takes its type (`U + 255` is `u32`) |
| a literal beside a signed or float operand | keeps the type its value gives (`i32`, `i64`, `u64`); the two meet at the wider, so `BASE * 1099511627776` over an `i32` is `i64` |
| two typed operands | the language's numeric join, which refuses signed beside unsigned |
| the finished value into the slot | the `let x : T = value` rule: `u32` does not reach `i64`, `i32` reaches `f64`, `const X : i32 = 1 < 2;` is **E0001** |

| Evaluation | Rule |
|---|---|
| `f32` constants | rounded to single precision after every operation |
| integers | folded in `i128` |
| `+ - *`, negation | **E0001** when the result does not fit its type (a runtime operation wraps) |
| shifts | `<<` is refused when the result leaves the type (`1 << 31` over `i32`; `-1 << 31` is the least `i32`), as the tag of an enum is; `-1 >>> 1` is the logical shift; a count outside `0..width` is refused |
| integer zero divisor | **E0019** (a float one follows IEEE-754) |
| initialiser contradicting the annotation | **E0001** |
| failed read or refused operator | a poison constant of type `Error` that every operator above answers with itself: one mistake, one diagnostic |

Sema evaluates the value and codegen materialises it inline at each read: constants carry no runtime storage.

**Visibility.** A top-level constant is visible to any module that imports it (`use crate::config::SCREEN_W;`), so it is the way to **export** shared tunables. A `pub` one crosses a crate boundary like any item (`use dep::SCREEN_W;` binds the dependency's own slot). A non-`pub` one read from another crate is **E0028**, "you may not" rather than "it is not there".

## Function declarations

```axle
fn name(p1 : T1, p2 : T2) : R ! Exc1, Exc2 {
    // body
}
```

| Rule | Detail |
|---|---|
| no default arguments | every parameter is written at every call; `p2 : T2 = v` stops at the `=` |
| `! Exc1, Exc2` | error set in the return type, see [Exceptions](exceptions.md#exceptions) |
| prefixes | `mut name: T` (mutable borrow), `own name: T` (move), nothing (read-only borrow) |
| refcounted handles | the `Shared<T>` type, not a prefix: `fn f(x: Shared<Cell>)` |
| `@inline(always \| never)` | overrides the size-based inlining decision (`HirFunction::inline_request`); `always` with `@heat(cold)` is **E0001** |
| duplicate names | **E0003**, except `_`: it binds nothing, so it may repeat and the body cannot read it |

### Argument names at the call site

An argument may carry the name of the parameter it is written in front of:

```axle
Texture::checker(size: 128, cells: 8, a: orange, b: brown);
```

**The label is checked, then removed**, so the lowered call is the positional one. It works on a free function, a constructor, an instance method and a static method, and mixes with positional arguments.

**A label annotates a position; it does not move the value.**

| Written | Verdict |
|---|---|
| `checker(cells: 1, size: 2)` | **E0745**, not a reorder |
| a label naming no parameter of the callee | **E0745** |
| a label on a call with no reachable declared parameters (`println`) | **E0745** |

A label is never silently ignored, or a wrong one would read as correct. Naming alone says what each value is, and turns a swapped pair into a compile error.

Reordering would change the evaluation order: arguments evaluate left to right as written, observably once an argument calls something. It would need each argument bound to a temporary in source order first; `tests/samples/compile_fail/functions/named_argument_out_of_order.axle` pins the refusal.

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
| `readFileAsync` / `writeFileAsync` | Not implemented: the file IO surface has no awaitable verbs. There is no fd the reactor can watch for a regular file. | The file module of `axle_stdlib`, beside the reactor-backed socket verbs. |
| Default values on parameters (`p : T = v`) | Not implemented: `Parameter` carries a name, a type, an ownership kind, a span and a `noalias` flag, and the parser reads no `=`. The stdlib uses name families (`appendI32`, `appendI64`) instead. | `Parameter` in `crates/0-base/axle_ast/src/declaration/function.rs`, with the constant-only rule of E0760 reused for the default. |
| Reordering arguments by label (`f(b: 1, a: 2)`) | Refused with E0745: a label names a position and does not move the value. The open question is evaluation order. | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/args/named_args.rs`, by binding each argument to a temporary in source order before the call. |
| Assignment to a class `static` field | No form: `Class::FIELD = v` is not one of the assignable shapes and is refused with **E0001** ("Cannot assign to this expression"). | The lvalue match in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/lvalue.rs`. |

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
| a `const` written inside a body | parse error `ERR_CONST_LOCAL_IS_LET` | `compile_fail/variables/const_local_removed.axle` |
| `async` before a declaration | parse error | `compile_fail/concurrency/async_is_not_a_keyword.axle` |
| a class method with neither `self` nor `static` | parse error | `compile_fail/classes/method_without_receiver.axle` |
| `static` on a struct field | parse error | `compile_fail/structs/static_field_on_struct.axle` |
| two parameters with one name | E0003 | `compile_fail/functions/duplicate_parameter.axle` |
| a label that names no parameter, or a label out of position | E0745 | `compile_fail/functions/named_argument_out_of_order.axle` |
| `@inline(always)` with `@heat(cold)` | E0001 | `compile_fail/functions/inline_always_declared_cold.axle` |
| `Future::all` on a value that is not `Future<T>[]` | E0738 | `compile_fail/concurrency/future_all_not_array.axle` |
| `Future::all` with the wrong number of arguments | E0739 | none |
