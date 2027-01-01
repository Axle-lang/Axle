# Ownership keywords

**What.** A parameter may carry one of two prefix keywords, `mut` or `own`. With no keyword it is a borrow, read-only by contract.

**Why.** Three contracts cover read, mutate and consume. For a class they all compile to one pointer and only the checks differ, so the contract is a prefix, not a type. `Shared<T>` has a distinct layout, so it is a type.

**How to read it.** Syntax is `[mut|own] name : T`. The signature states the contract and the call site grants it.

| Question | Section |
|---|---|
| What may each form do, and which error enforces it? | [Table](#table) |
| What must the caller write? | [The call site grants the right](#the-call-site-grants-the-right) |
| `self`, `mut self`, `own self`, constructors | [The method receiver](#the-method-receiver--self--mut-self--own-self) |
| `Shared<T>` | [Shared is a type](#shared-is-a-type-not-a-qualifier) |
| What `copy`/`own` mean for a struct | [`aggregates.md`](aggregates.md) |

## Table

| Form | Semantics | Compile-time enforcement |
|---|---|---|
| `x : T` (no keyword) | Borrow, read-only by contract. The caller keeps ownership. | **E0283**, whatever the type: a write of a field or an element through the parameter (a vector or word store into its buffer included), a call to a `mut self` / `own self` method on it, or a lend to a `mut` parameter of a callee. The receiver follows the same rule (below). A raw `ptr<T>` is outside it. |
| `mut x : T` | Borrow with mutation. The caller keeps ownership. | **E0281**: a `mut` parameter never mutated in the body, a hand-over to another by-address parameter, or a lend to a callee that takes it `mut`, counting as a mutation (`hir_checks/ownership/mutate.rs`). |
| `own x : T` | Move or consume. The callee takes ownership. | **E0501** to **E0506**: branch-aware use-after-move and double move, from the ownership-flow walker (`hir_checks/ownership/flow/`). |

For a class, an exception or a trait the three forms share one runtime representation, a single pointer: the contract is the only difference.

| Parameter type | Under `mut` | Under no prefix or `own` |
|---|---|---|
| class, exception, trait | the pointer, writes visible | the pointer |
| struct | the address of the caller's storage ([`aggregates.md`](aggregates.md)) | a value |
| enum, scalar, `string` | **refused, E0797**: nothing would reach the caller | a value |

The compiler's enum is `axle_common::OwnershipKind`: `Borrowed`, `Mutable` and `Owned`.

**E0283** enforces "read-only" for the receiver and for every parameter whatever its type, a write through a local naming the parameter's storage, or through the result of a getter handing it back, included.

## The call site grants the right

A `mut` or `own` parameter given a place needs the same word in front of the argument.

```axle
bump(mut a);        // `fn bump(mut p : P)`
consume(own node);  // `fn consume(own x : Node)`
bump(a);            // E0798: write `mut`
```

| Written | Refusal |
|---|---|
| no word for a `mut` / `own` parameter, over a place | **E0798** (a struct holding a resource given to `own` with neither `copy` nor `own` is E0794) |
| a word the parameter does not claim, or over a temporary | **E0795** |

A call through a function value or to a trait method neither requires nor refuses a word. The rules are in `hir_builder/expr/mem/value_gestures/grants.rs`; see [`value-gestures.md`](../../sema/lowering/value-gestures.md).

## Examples

```axle
fn read_only(x : MyClass)             { x.field }              // borrow by default
fn mutate(mut x : MyClass)            { x.field = 42 }         // mutate via borrow
fn consume(own x : MyClass)           { /* x moved here */ }   // E0501 if reused after
fn share(x : Shared<MyClass>)         { /* x is a refcounted handle */ }
```

### A struct argument: `copy` or `own`

When the struct holds an array, an object or a `Shared<T>`, the caller of an `own` parameter writes which it means:

| Call | Effect on `a` |
|---|---|
| `keep(copy a)` | `a` stays readable |
| `keep(own a)` | `a` ends |
| `keep(a)` | refused, **E0794** |

A plain parameter is lent the struct and takes neither form (**E0795**). A function that took it `own` and did not hand it on releases it at every exit ([`aggregates.md`](aggregates.md#what-let-b--a-does)).

## The method receiver — `self` / `mut self` / `own self`

An instance method on a `class`, `struct`, `enum` or `trait` takes its
receiver as an explicit first parameter. The same three contracts apply to it:

| Receiver | Semantics |
|---|---|
| `self` | Read-only borrow. Fields may be read. A write through the receiver, or a call to a `mut self` / `own self` method on it, is **E0283**. |
| `mut self` | `OwnershipKind::Mutable`: write access, not exclusivity. Two `mut` parameters may name one object, because a call never compares its arguments with each other. Field writes are allowed, and for a class or a by-pointer struct they are visible to the caller. |
| `own self` | Consumes the receiver. The callee takes ownership. |

A method with no `self` receiver is a static, or associated, function, called
on the type.

Constructors and destructors (`drop()`) spell no receiver. They carry an
**implicit mutable receiver**, so their bodies use `self` and may write
fields. A `readonly` field is writable only in the owning class's constructor;
any other write is **E0004**.

`this` is not a keyword: the lexer's keyword table holds no such spelling, so
`this` reads as an ordinary identifier. The receiver is always spelled `self`.

```axle
class Counter {
    n : i32;
    Counter()          { self.n = 0 }        // implicit mutable receiver
    fn get(self) : i32     { return self.n }      // read-only borrow
    fn bump(mut self)      { self.n = self.n + 1 } // mutating receiver
}
```

## Subtleties

- **E0509**: passing a borrow of a caller's local into `spawn` (`spawn f(&local)`), or handing a borrowed object (a parameter that is not `own`, `self`, a field of either) to `spawn`, `Thread::run` or `Thread::create`. The task can outlive the caller's frame: hold the object as a `Shared<T>` or take it `own`.
- **E0731**: a lambda captures only by-value scalars (numbers, `bool`, `char`) and `Shared<T>` handles.
- **E0280** was the counter-based check that predates the flow walker. It is
  retired and its slot is not reused. **E0501** covers the same family with
  branch awareness.

## Where it lives in the code

- `hir_checks/ownership/mutate.rs`: the unused `mut` check, E0281. A `mut self` receiver and a parameter whose `mut` a trait contract imposes are exempt.
- `hir_checks/ownership/flow/`: the fixpoint walker over `BindingKey` states,
  E0501 to E0506.
- `axle_common::OwnershipKind`: the three-variant enum.

## Shared is a type, not a qualifier

`Shared<T>` is a real type constructor, written with a capital S and angle brackets, not a prefix keyword: its runtime representation is a 16-byte header, `[strong: AtomicU32 | weak: AtomicU32 | size: u64]`, in front of the payload.

It composes with containers:

```axle
class Pool {
    entries : ArrayList<Shared<Entry>>
}

fn process(cache : Shared<Cache>, key : i32) {
    cache.lookup(key)
}
```

The constructor sugar `share new T(...)` produces a `Shared<T>` value:

```axle
let p : Shared<Cell> = share new Cell(42)
let q = share new Cell(7)              // type inferred as Shared<Cell>
```

See [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) for the
runtime header layout, the destructor-then-free drop path and the aliasing
limits.

## Why 2 keywords and not more

Two prefix keywords plus the default borrow cover read, mutate and consume. `Shared<T>` covers the cross-thread and aliased case as a real type. There are no lifetime annotations.

Raw-pointer work is confined to `unsafe { ... }`: taking an address with `&`, dereferencing a `ptr<T>`, or casting between `i64` and `ptr<T>`, outside it is **E0707** ([`../philosophy.md`](../philosophy.md), "Raw pointers are confined, not blessed").

## See also

- [`escape-analysis.md`](escape-analysis.md): how these keywords influence the
  chosen tier.
- [`flow-lattice.md`](flow-lattice.md): the E0501 to E0506 dataflow checks.
- [`../tiers/overview.md`](../tiers/overview.md): the four storage tiers.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Closure over an `own` parameter returned from the callee | The escape path is not traced here. | Escape analysis in `hir_passes/memory/escape/`. |
| `Borrowed` as a read-only proof | Not one. The keyword says who keeps ownership, and the LLVM `readonly` bit is decided from the body by `param_ref_attrs`, not from the keyword. | The `param_ref_attrs` walk in `hir_analyses/abi/`. |
