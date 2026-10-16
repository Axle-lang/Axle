# Array spread & concatenation — semantics

---

## Overview

Axle array literals are fixed-arity (`[a, b, c]` → `T[N]`, `N` known at
compile time). This feature adds three connected capabilities:

| Surface | Before | After |
|---|---|---|
| Spread element | — (does not exist) | `[a, ...arr, b]`, `[...a, ...b]` — a `...expr` where `expr : T[]` splices all its elements |
| Concatenation `+` | — | `a + b` where `a, b : T[]` → a fresh `T[]` of `a` then `b` |
| Concatenation method | — | `a.concat(b)` — sugar for the same lowering as `a + b` |

Because a spread's length can be known only at run time, **any literal
containing a spread — and every concat — produces a runtime-sized heap
`T[]`** (`Array { size: Dynamic }`, carrying the `[ capacity | length ]`
header), never a fixed `T[N]`.

```axle
// Before: only fixed literals.
let a : i32[3] = [1, 2, 3];

// After:
let head : i32[] = [0];
let tail : i32[] = malloc<i32>(2);  tail[0] = 5; tail[1] = 6;
let all  : i32[] = [ ...head, 99, ...tail ];   // {0, 99, 5, 6}, length 4, heap
let cat  : i32[] = head + tail;                // {0, 5, 6}, via `+`
let cat2 : i32[] = head.concat(tail);          // identical lowering to `head + tail`
```

What `[ ...head, 99, ...tail ]` builds, slot by slot:

```text
head = { 0 }            tail = { 5, 6 }          (both borrowed, untouched)

[ ...head, 99, ...tail ]
  segment 1  Spread(head)  → copy 1 slot   → [ 0 ]
  segment 2  One(99)       → copy 1 slot   → [ 0, 99 ]
  segment 3  Spread(tail)  → copy 2 slots  → [ 0, 99, 5, 6 ]   length 4
```

Value: array building without a manual `malloc<T>(n)` + index loop; and it is
the substrate `await all [f(), g()]` and `Async::all(futs)` reuse to
materialise their `Future<T>[]` buffer (see [`../../../concurrency/join-all.md`](../../../concurrency/join-all.md)).

---

## Goals & Non-Goals

### Goals (V1)

- `...expr` spread elements in an array literal, freely mixed with plain
  elements.
- `T[] + T[]` concatenation and its `.concat()` method alias.
- Runtime-sized (dynamic, heap) result arrays with the standard
  `[ capacity | length ]` header, freed once at scope exit through the
  existing `drop_insertion` machinery.
- Correct element copy-ownership: scalar/`string`(borrowed)/`Shared<U>`/trait
  elements, with a per-element `RefcountInc` for `Shared<U>`.

### Non-Goals (V1)

- Spread of a **non-shared owned** element type (a class with a destructor, or
  owning a heap field) — rejected (**E0737**), because copying would create two
  owners → double free.
- Spread in a **static** (`T[N]`) target that must stay stack-allocated — a
  spread always forces the heap-dynamic form.
- Spread/concat of `Vec<...>` (SIMD), `Range<T>`, tuples — element type must be
  a genuine array element type.
- In-place mutation helpers (`push`, `append`) — out of scope; use `+`.

---

## Language semantics

### Grammar

```
array_literal   ::= '[' (array_element (',' array_element)* ','?)? ']'
array_element   ::= '...' expression        // spread element
                  | expression              // plain element
concat_expr     ::= expression '+' expression        // both operands : T[]
                  | expression '.' 'concat' '(' expression ')'
```

`...` is a new token (`Token::DotDotDot`, spelled `...`); logos longest-match
makes it win over the range operators `..` / `..=`.

### Evaluation semantics

- Elements and spread sources are evaluated **left to right, exactly once**.
  For a spread source, the backing pointer and its length are each read once.
- The result buffer's length is `Σ(1 per plain element) + Σ(length of each
  spread source)`, computed at run time.
- A spread **copies** its source's elements into the fresh buffer; the source
  array is **borrowed** (untouched, still owned by whoever owned it). It is not
  consumed and not aliased — the result is a genuinely new buffer.
- `a + b` and `a.concat(b)` are **exactly** `[ ...a, ...b ]` — pure sugar over
  the same lowering.

### Interaction with the rest of the language

- **Ownership keywords**: the result is an `own` dynamic `T[]` (heap). Spread
  sources are read as `borrowed`. No `mut`/`Borrow` escape (`E0513`) is
  introduced — the copy severs any aliasing.
- **Exceptions / async**: `ArrayConcat` is neither a suspension point nor an
  arena allocation, so it is allowed in an `async fn` body: `async_check` lists
  it in the enumerated no-gate arm of its body walker. Its heap buffer is a frame
  local like any other.
- **Empty result**: `[]` with no declared element type stays the empty
  `ArrayInit` (`Unit` element, `Static(0)`), which is what the literal lowerer's
  unit test checks. A `[]` aimed at a declared dynamic `T[]` slot takes that
  element type, and a scalar element then lowers to a zero-length `HeapArrayInit`
  carrying the header the slot's teardown reads.

---

## See also

- [ownership.md](ownership.md) — element copy-ownership contract
- [lowering.md](lowering.md) — pipeline trace, forms, sema lowering, analyses, codegen, tests
- [../array-spread-concat.md](../array-spread-concat.md) — parent index
