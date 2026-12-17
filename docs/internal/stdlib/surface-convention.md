# The surface convention — who is the subject?

**What it is.** The rule that decides whether a standard-library name is a method or a free function. **Why it matters.** One rule keeps every module's names predictable. **How to use it.** Ask the questions in the order the page gives them.

**This page covers** the three-question rule, the prelude gate (what earns a bare name), how each answer is implemented in sema and the stdlib, the borderline classes (`Random`, `Async`, `Float`, `Char`, `Process`) and the one gap the rule works around.

Every name the standard library exposes is placed by one rule, asked as three
questions in order. The rule is not a style preference: it decides whether a
caller writes `x.abs().sqrt()` or the shape this page rejects — a fieldless
`Math` class forcing `Math::sqrt(Math::absF64(x))`.

That second spelling reads
outside-in, never chains, and needs one name per operand width for an idea the
compiler already types.

The compiler's own `method`-vs-`free-fn` rule (CONV-010/011) asks the same
question about `ProgramCodegen` and `LowerCtx`. This page is that question
asked about the library, where the carriers are the user's own values.

## The decision, in order

| Ask | Answer | Shape | Example |
|---|---|---|---|
| 1. Does the operation act on **one value**? | yes | a method on that value | `x.sqrt()`, `n.abs()`, `a.min(b)`, `s.toI32()`, `v.toHex()` |
| 2. Is there **state or a resource** living between two calls? | yes | a class with a constructor | `File`, `Socket`, `ArrayList<T>`, `Process`, `StringBuilder` |
| 3. Neither | — | a free function of a module | `libc::malloc(n)`, `math::pi()`, `math::atan2(y, x)`, `text::parseI32("42")` |

```text
  an operation about a name in the library
        │
        ├─ acts on one value?              ── yes ──► method on the value
        │
        ├─ carries state between calls?    ── yes ──► class with a constructor
        │
        └─ neither                          ──────► free function of the module
```

The questions are ordered because the first two can both look true. A
`StringBuilder` *is* acted on by `append`, but what makes it a class is the
buffer that survives between calls — question 2 is what the class is for, and
question 1 is what a method on a *fieldless* value would be.

### The forbidden shape: a class with no field

**A class with no field is not a namespace.** It is the shape a language
without free functions is forced into, copied into one that has module paths.
`class Math { static fn sqrt(x : f64) : f64 { … } }` costs a caller five
characters on every call and buys nothing a `use std::numeric::math;` does not
already give — and the class form cannot be a method, so the operation never
composes with the value it is about.

Concretely, the cost is a name per width. A static utility class holding
`absI32`, `absI64`, `absF32`, `absF64` makes the author keep a suffix in step
with a type the compiler knows; `n.abs()` resolves the width from the receiver
and there is one idea with one name.

The test is mechanical: **if the class has no field, it is not a class.**
Either its members are about a value (question 1: methods) or they are not
(question 3: free functions of the module).

`tools/watchdogs/check_facade_delegates.sh` holds the neighbouring edge: a
static facade that survives (`Random`, `Float`, `Char`) delegates to the
free functions of its file and never re-declares an `extern "C" fn` the file
already declares at top level.

## The prelude gate

A name goes **bare** into the prelude only when both hold:

1. It is **unambiguous in every program** — no plausible user identifier
   collides with it.
2. It is called at a rate that makes the qualifier a **real cost**, paid on
   every call site.

`println` passes both: it is the single most frequent call any program makes,
and no program means something else by it.

`info`, `sqrt`, `round`, `pow`,
`seed`, `sin` fail the first — each is an ordinary word a program is entitled
to define — so they stay behind their module path or their receiver. Writing
`sqrt(x)` bare is refused with `E0002`, because the name genuinely does
not exist in the user namespace rather than being shadowed by a library one.

Both halves matter. A rare name that is unambiguous still does not earn the
prelude — the prelude is the language's vocabulary. A frequent name that is
ambiguous earns it even less.

What an entry costs the user turns on whether it is a **free function** or a
**type**:

- A bare free function in the prelude is a word the program **cannot spend**.
  A call to `pid` is the library's however the source declares it, so `fn pid()`
  is refused where it is written (`E0003`), rather than shadowed at every call
  site.
- A prelude **type** is a fallback, not a reservation. The prelude is injected
  ahead of the program's declarations, so it does not offer a name the program
  declares: `class Console` of its own is what `Console` means. A name a
  *library* class needs in its own definition is another matter —
  `ProcessBuilder` names `Process` — and a declaration under that one is the
  duplicate it is. See
  [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md#a-name-the-program-declares-itself).

The four bare builtins (`print`, `println`, `eprint`, `eprintln`) declare
themselves so, on the builtin they describe: `BuiltinSpec::bare_prelude`
(`axle_hir_core::tables::builtins`), read by `LowerCtx::resolve_callable`.

They are
the exception to the free-function rule above: `resolve_callable` answers a
user's own top-level function before a bare-prelude builtin, so `fn println`
is accepted and outranks the builtin. See
[`../runtime/console.md`](../runtime/console.md) for the dispatch.

## How each answer is implemented

### Question 1 — a method on a value

A user-defined class answers with an ordinary method. A **primitive** receiver
has no method table to hold one, so the surface lives in the
`axle_hir_core::tables::primitive_methods` tables: one row per `(receiver type, method
name)`, naming a **top-level `__`-prefixed free function** and the return type
sema stamps on the call.

Each row must name a top-level free function, and the "must" is structural
rather than conventional: the primitive path resolves its target through
`free_function::synthesize`, which refuses a qualified `Class.method` key by
construction. A static on a class is not a reachable target, so the
implementations are free functions and nothing delegates to a class.

The receiver gate (`hir_builder::expr::dispatch::calls::method`, asking
`primitive_methods::admits_receiver`) admits `string`, `i32`,
`i64`, `f64`, `f32`, `char`, `bool`, and the four unsigned widths (`u8` / `u16`
/ `u32` / `u64`) — admission is derived from the table, so a receiver is offered
exactly when a row names it.

Rows are keyed on **exact** receiver equality —
`min` on `i32` and on `i64` are two rows — because the resolved function's own
signature is what `check_call_signature` widens the arguments against, and one
row cannot stand for two signatures.

The tables are the single source of truth shared with the LSP's member
completion ([`../lsp/completion.md`](../lsp/completion.md)), so what completes
and what type-checks cannot drift.

### Question 2 — a class with a constructor

The class holds its state in fields. For the OS-boundary types that is one
`handle : i64` naming a live resource on the native side; for the pure-Axle
ones it is the real data (`StringBuilder`'s `data` / `len` / `cap`). Either
way there is something between two calls, and `new Foo()` is what brings it
into being.

`axle_internal_lint` `vestigial-handle` holds the boundary from the other side: a
`handle : i64` field only lives on a class that actually populates it. A
fieldless class carrying a handle "so the facade mechanism has something to
dispatch on" is the forbidden shape wearing a field.

### Question 3 — a free function of a module

Reached by the module path after a `use`: `use std::numeric::math;` then
`math::pi()`. Module paths are what make the namespace class unnecessary, and
the short spelling is derived rather than tabulated — a module answers to its
own last segment under its own root (see
[`README.md`](README.md#short-module-paths)).

## Where the boundary actually falls — the cases that argue

Three groups sit close to the line, and each is placed by argument rather than
by omission.

**`Random` and `Async` are classes, and hold no user-visible field.** They
carry a *stream*: `Random` a process-wide PRNG whose next value depends on
every previous one, `Async` the executor it drives. That is state between two
calls — question 2 — and the fact that it lives process-wide rather than
per-instance does not make it absent.

What the class buys here is that every
call demonstrably reaches the one stream.

**`Float` and `Char` are classes for their producers and bounds.** The receiver
gate admits `f32` and `char`, so every *value* operation of either is a method —
`x.toString()`, `c.toI32()`.

What has no receiver to hang on stays on the
class: `Float::parse` (which a `s.toF32()` would make a method on the text, one
row away), `Char::fromI32` / `parse`, and the zero-argument bounds
(`Float::min()`, `Float::positiveInfinity()`, `Char::max()`, …), which are
statics of the class because a type-associated constant does not exist (see the
gap below).

Both classes also keep a static spelling of each value operation
(`Char::isDigit(c)`, `Float::isNaN(v)`) that delegates to the same `__`-prefixed
free function the table names, so the two spellings — `c.isDigit()` and
`Char::isDigit(c)` — cannot answer differently.

**`ProcessBuilder` and `Process` are classes.** A pid and live stdio handles
are exactly what question 2 asks about. What they do not carry is a stateless
static delegating to a module free function. A static `Process.exit` beside the
free `exit` would be one operation with two spellings, and the spelling that is
not about a `Process` object is not the one that survives.

## The gap this convention names

Axle has **no type-associated constant**.

A type's bounds therefore cannot be
written where they belong (`i32::MIN`), and they are not a value's method
either — `i32Min()` has no receiver, since asking a particular `i32` for the
type's minimum is a different question from asking it for its own magnitude.
They land on question 3 as free functions of `math`: `math::i32Min()`,
`math::i64Max()`, `math::f64PositiveInfinity()`, `math::f64NotANumber()`.

The reader should know this is a workaround, and also why the workaround is
not a fieldless class with a zero-argument `min`.

`a.min(b)` is the binary
operation on two values; a type's bound is a different question. One word for
both meanings is a trap, and the free function is what keeps them apart —
`math::i32Min()` is reached by a module path and `a.min(b)` by a receiver, so
neither spelling can be read as the other.

## See also

- [`README.md`](README.md) — the module map, the prelude, and the FFI layering
- [`numeric.md`](numeric.md) — the surface this convention produced for `math`
- [`../runtime/console.md`](../runtime/console.md) — the bare print vocabulary
- [`../lsp/completion.md`](../lsp/completion.md) — the same tables, read for completion
- [`../../rules/CONVENTIONS.md`](/.claude/rules/CONVENTIONS.md) §3 — the same question asked about the compiler's own code

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Type-associated constants (`i32::MIN`) | Not in the language, so the bounds are free functions (`math::i32Min()`). | The language, see the gap section above. |
