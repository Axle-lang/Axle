# Array spread & concatenation — semantics

**What.** What a program means when it spreads or concatenates arrays. **Why.**
One meaning for three spellings. **How to read it.** Surfaces first, then
evaluation and the interactions.

---

## Overview

A plain array literal is fixed-arity (`[a, b, c]` → `T[N]`, `N` known at
compile time). Three spellings build a longer array from existing ones:

| Surface | Meaning |
|---|---|
| Spread element `[a, ...arr, b]` | a `...expr` where `expr : T[]` splices all its elements |
| Concatenation `a + b` | `a, b : T[]` → a fresh `T[]` of `a` then `b` |
| Concatenation method `a.concat(b)` | the same lowering as `a + b` |

Because a spread's length can be known only at run time, **any literal
containing a spread — and every concat — produces a runtime-sized heap
`T[]`** (`Array { size: Dynamic }`, carrying the `[ capacity | length ]`
header), never a fixed `T[N]`.

```axle
let a : i32[3] = [1, 2, 3];                    // fixed literal

let head : i32[] = [0];
let tail : i32[] = new i32[2];  tail[0] = 5; tail[1] = 6;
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

`Future::all([f(), g()])` and `Future::all(futs)` materialise their `Future<T>[]`
buffer through the same node
([`../../../concurrency/join-all.md`](../../../concurrency/join-all.md)).

---

## What is supported and what is refused

| Case | Behaviour |
|---|---|
| `...expr` mixed freely with plain elements | supported |
| `T[] + T[]` and `.concat()` | supported |
| Result array | heap, `[ capacity | length ]` header, freed once at scope exit by `drop_insertion` |
| Scalar, borrowed `string`, `Shared<U>`, trait elements | copied; `Shared<U>` takes one `RefcountInc` per slot |
| A **non-shared owned** element (a class with a destructor, or owning a heap field) | refused, **E0737**: a copy would make two owners |
| A spread into a static `T[N]` slot | not available: a spread always yields the dynamic form |
| A spread of `Vec<...>` (SIMD), `Range<T>` or a tuple | refused, **E0736**: not an array |
| In-place `push` / `append` | not built; use `+` |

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

`...` is the token `Token::DotDotDot`; logos longest-match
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
- **Waits**: `ArrayConcat` is neither a wait nor an arena allocation, so it never
  keeps a body from becoming a machine. Its heap buffer is a frame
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
