# Closures capture the variable, not a copy

> Last review: 2026-11-29

> **Status.** The principle is decided (2026-11-24): a lambda sees its function's variables the way the function sees them. The matrix cells, the diagnostics and the phase split are a proposal to validate. Nothing is built. This plan replaces remediation 3.12 of [`../../decisions/2026-11-23-syntax-review-v0.23.md`](../../decisions/2026-11-23-syntax-review-v0.23.md) (D14), which kept the copy and the prohibition on writing.

## What the compiler does today

Checked in `hir_builder/expr/ctrl/lambda.rs`, `lambda_capture.rs` and [`../../../docs/language/concurrency-and-closures.md`](../../../docs/language/concurrency-and-closures.md):

| Form | Today |
|---|---|
| read a scalar or a `Shared<T>` of the function | copied into the environment **at creation** |
| read a `string`, a struct, an object, an array | refused (E0731) |
| reassign a captured variable | refused (E0733) |
| read `self`, nest a lambda that captures | refused (E0700) |
| a capturing lambda, passed to `spawn` or alive after an `await` | refused (E0734) |

The copy at creation gives this, with no diagnostic:

```axle
var count = 1;
let f : () => i32 = () => count;
count = 5;
f();          // 1 in Axle; 5 in JS, Kotlin, Swift, C#, Python
```

A `string` is not counted by reference: it is an owned buffer or a static literal ([`../../../docs/codegen/types/type-mapping.md`](../../../docs/codegen/types/type-mapping.md#string-representation)). The review's remediation ("string = ref-bump") therefore rests on a false fact.

## The principle

**A lambda sees its function's variables the way the function sees them.** It reads their value at the moment it runs, and reassigns a `var` as the function would. It has no right beyond what the code written in its place would have: a `let` stays fixed, a simple parameter stays read-only.

```axle
var total = 0;
xs.forEach((x : i32) => { total = total + x; });   // total accumulates
```

Two questions decide each case, and nothing else:

```
  ┌────────────────────────────┐      ┌──────────────────────────────────────┐
  │ que fait la lambda du nom ?│      │ combien de temps vit la lambda ?     │
  ├────────────────────────────┤      ├──────────────────────────────────────┤
  │ lit                        │      │ locale : elle ne survit pas à la     │
  │ réassigne (un var)         │  ×   │   fonction (appelée, passée à un     │
  │ écrit le contenu           │      │   paramètre simple, gardée dans un   │
  │                            │      │   local qui ne sort pas)             │
  │                            │      │ échappante : retournée, rangée dans  │
  │                            │      │   un champ ou une collection, passée │
  │                            │      │   à un paramètre own                 │
  │                            │      │ concurrente : spawn, Thread, ou      │
  │                            │      │   vivante après un await             │
  └────────────────────────────┘      └──────────────────────────────────────┘
```

The lifetime is a fact sema already computes: escape analysis chooses today the tier of the environment (stack or heap).

## The matrix

| The lambda captures… | local | escaping | concurrent |
|---|---|---|---|
| a `let` of a value without resource (number, `bool`, `char`, enum, data struct) | copy, indistinguishable from a read: ✓ | copy: ✓ | copy: ✓ |
| a `let` of a value with a resource (`string`, struct holding a buffer) | in-place read: ✓ | **transfer** if the function no longer reads the name after creation; otherwise refused, hint `let mine = copy x;` then capture `mine` | as escaping, and the transfer must cross the thread (thread-argument rule: "Shared or own") |
| a `let` of a reference (object, `T[]`) | in-place read, writing the contents if the function can write them: ✓ | **transfer** at the last use; otherwise refused, hint `share` | refused except `Shared<T>` |
| a `Shared<T>` | ✓ | co-ownership, as today: ✓ | ✓ (atomic count) |
| a `var` (any type) | **by address**: reads and reassigns the function's location, at no cost: ✓ | **cell**: the variable lives in a heap block shared by the function and the lambda; if the function no longer reads it, a simple transfer without a cell | refused: two tasks would reassign the same variable; hint `Shared<T>` |
| a simple parameter | read: ✓ | value without resource: copy ✓; borrow of an object, an array or a value with a resource: refused, the lambda would outlive the borrow (the E0513 family) | refused likewise |
| a `mut` parameter | read and write of the contents at the caller: ✓ | refused: it would write at the caller after the return | refused |
| an `own` parameter | as a `let` that the function owns | as a `let` | as a `let` |
| `self` | as a simple parameter; in a `mut self` method, writing the fields: ✓ | refused, hint: capture into `let`s the fields the lambda needs | refused |
| the variable of a `for … of` | a fresh binding per iteration: each lambda sees its element: ✓ | likewise: ✓ | depending on the type, as a `let` |
| the variable of the header of a `for (var i = …; …; …)` | by address: ✓ | **one binding per iteration**, like `let` in a `for` in JS: each lambda keeps the `i` of its iteration (see *Open questions*) | refused, like a `var` |
| a global `var` | read and reassigned in place, no capture: ✓ | ✓ | rules of globals |
| a lambda that itself captures | its captures compose: the inner lambda captures from the outer's environment, with the same rules | likewise | likewise |

The transfer does not change what the program observes: the name is no longer read after creation, so nobody else sees the value. It is the same proof as a move at the last read.

## What the diagnostics become

| Code | Today | After |
|---|---|---|
| E0731 | any capture of a non-scalar value | an escaping lambda captures a value with a resource, or a reference that the function reads again afterwards; the hint says `copy` or `share` |
| E0733 | any write of a capture | removed: reassigning a captured `var` is the rule. Reassigning a `let` stays E0004, as everywhere |
| E0734 | any capturing lambda, passed to `spawn` or alive after an `await` | a concurrent lambda that captures a `var`, a borrow or an unshared reference |
| E0700 | `self` and nesting | `self` in an escaping or concurrent lambda only |
| new | — | an escaping lambda captures a borrowed or `mut` parameter (attached to the E0513 family or a new code, to decide at implementation) |

## What sema decides, what codegen reads

Sema stamps each capture with a mode, which codegen transcribes without re-deriving it:

| Mode | When | Environment |
|---|---|---|
| `Copy` | value without resource, or a lambda that only reads a `let` | the value |
| `Address` | `var`, reference or value with a resource, local lambda | the address of the function's location |
| `Cell` | `var` captured by an escaping lambda and reread by the function | a pointer to a shared cell, freed once both holders have released it |
| `Transfer` | value or reference captured by an escaping lambda, name no longer reread | the value, which the environment owns and frees |

The cell is a block with a non-atomic count: the rule of the *concurrent* column guarantees it never crosses a thread. Its release goes through `drop_insertion`, like that of any owned block.

## Phases

1. **Local lambdas and `var` by address.** This is most of the need (`forEach`, `sort`, `map`, accumulators, counters). E0733 falls for them, and captures of `string`, struct, object and array become in-place reads.
2. **Escaping lambdas: `Copy` and `Transfer`.** E0731 reduces to the case where the function rereads the name.
3. **Cells** for a `var` captured by an escaping lambda that the function rereads.
4. **`self` and nesting** (E0700).
5. **Concurrency**: open to `spawn` the lambdas that capture only copies or `Shared<T>`.

Each phase has its samples: a `compile_pass` that shows the write seen from both sides (a distinct exit code per case), one `compile_fail` per refusal, and the balance of allocations counted at `-O 0` (at `-O 2`, LLVM erases the allocations that nothing reads; see `§843` in the ledger).

## Open questions

1. **The `var` in a C `for` header.** One binding per iteration avoids the historic JS `var` trap (all lambdas see the last `i`). The other answer is to refuse that an escaping lambda captures it. The per-iteration binding is JS's choice since ES6 and C#'s since version 5; it is the recommendation.
2. **A reference still reread, captured by an escaping lambda.** Refusing with a `share` hint keeps the rule "no implicit reference count". Implicit promotion to `Shared<T>` would be gentler, but it would hide a cost and a change of representation. Recommendation: refuse.
3. **The word for a wanted copy capture.** With the principle, `let snapshot = count;` then capturing `snapshot` is enough, and no capture-list syntax (`[count]`) is needed. Recommendation: do not add one.
