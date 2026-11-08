# Ownership keywords

**What.** A function parameter may carry one of two prefix keywords, `mut` or
`own`. With no keyword, the parameter is a read-only borrow. The keyword
records the contract the caller and callee agree on. For a class, an exception or
a trait it does not change the runtime representation.

**Why.** Three contracts cover read, mutate and consume. For a class they all
compile to one pointer and only the checks differ, so the contract is spelled as
a prefix, not as a type. A struct, an enum or a scalar crosses as a value today
(see the limits at the end); the rule that lends them like a class is specified
in [`aggregates.md`](aggregates.md). `Shared<T>` is different, because its layout is
distinct, so it is a type (see the last section).

**How.**

```
[mut|own] name : T
```

## Table

| Form | Semantics | Compile-time enforcement |
|---|---|---|
| `x : T` (no keyword) | Borrow, read-only by contract. The caller keeps ownership. | **Not enforced for an ordinary parameter**: a write through it compiles, to the caller's object for a class and to a private copy for a struct. The receiver is enforced (**E0283**, below). |
| `mut x : T` | Borrow with mutation. The caller keeps ownership. | **E0281**: a `mut` parameter never mutated in the body, a hand-over to another by-address parameter counting as a mutation (`hir_checks/ownership/mutate.rs`). |
| `own x : T` | Move or consume. The callee takes ownership. | **E0501** to **E0506**: branch-aware use-after-move and double move, from the ownership-flow walker (`hir_checks/ownership/flow/`). |

For a class, an exception or a trait the three forms share one runtime
representation, a single pointer, and the contract is the only difference. A
`mut` parameter of a **struct** type is the caller's own storage, passed as its
address ([`aggregates.md`](aggregates.md)); a struct under any other prefix, an
enum and a scalar are passed as values, so `mut` on an enum or a scalar writes a
copy (see the limits below).

The compiler's enum for these contracts is `axle_common::OwnershipKind`, with
three variants: `Borrowed`, `Mutable` and `Owned`.

## Examples

```axle
fn read_only(x : MyClass)             { x.field }              // borrow by default
fn mutate(mut x : MyClass)            { x.field = 42 }         // mutate via borrow
fn consume(own x : MyClass)           { /* x moved here */ }   // E0501 if reused after
fn share(x : Shared<MyClass>)         { /* x is a refcounted handle */ }
```

## The method receiver — `self` / `mut self` / `own self`

An instance method on a `class`, `struct`, `enum` or `trait` takes its
receiver as an explicit first parameter. The same three contracts apply to it:

| Receiver | Semantics |
|---|---|
| `self` | Read-only borrow. Fields may be read. A write through the receiver, or a call to a `mut self` / `own self` method on it, is **E0283**. |
| `mut self` | Mutable borrow. Field writes are allowed, and for a class or a by-pointer struct they are visible to the caller. |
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
    constructor()          { self.n = 0 }        // implicit mutable receiver
    fn get(self) : i32     { return self.n }      // read-only borrow
    fn bump(mut self)      { self.n = self.n + 1 } // mutating receiver
}
```

## Subtleties

- Passing a borrow of a caller's local into `spawn` (`spawn f(&local)`) is
  rejected with **E0509**. The task can outlive the caller's frame.
- A lambda cannot yet capture an owning or non-scalar value by value: **E0731**,
  an unsupported-feature refusal. Only by-value scalars are captured today.
- **E0280** was the counter-based check that predates the flow walker. It is
  retired and its slot is not reused. **E0501** covers the same family with
  branch awareness.

## Where it lives in the code

- `hir_checks/ownership/mutate.rs`: the unused `mut` check, E0281.
- `hir_checks/ownership/flow/`: the fixpoint walker over `BindingKey` states,
  E0501 to E0506.
- `axle_common::OwnershipKind`: the three-variant enum.

## Shared is a type, not a qualifier

`Shared<T>` has a distinct runtime representation. It is a 16-byte header,
`[strong: AtomicU32 | weak: AtomicU32 | size: u64]`, in front of the payload.
`mut`, `own` and borrow all compile to the same pointer with different
contracts. So `Shared<T>` is a real type constructor, written with a capital S
and angle brackets, and it is not a prefix keyword. It composes with
containers:

```axle
class Pool {
    entries : ArrayList<Shared<Entry>>
}

fn process(cache : Shared<Cache>, mut counter : i32) {
    counter = counter + 1
    cache.lookup(counter)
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

Two prefix keywords plus the default borrow cover read, mutate and consume.
`Shared<T>` covers the cross-thread and aliased case as a real type. There are
no lifetime annotations.

Raw-pointer work is confined to `unsafe { ... }`. Dereferencing a `ptr<T>`, and
casting between `i64` and `ptr<T>`, outside it is rejected with **E0707**. See
[`../philosophy.md`](../philosophy.md), section "Raw pointers are confined,
not blessed".

## See also

- [`escape-analysis.md`](escape-analysis.md): how these keywords influence the
  chosen tier.
- [`flow-lattice.md`](flow-lattice.md): the E0501 to E0506 dataflow checks.
- [`../tiers/overview.md`](../tiers/overview.md): the four storage tiers.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Write to a plain (non-`mut`) parameter | Refused by the receiver check (E0283) for `self`. The refusal for an ordinary parameter is not traced. | The lvalue lowering in `hir_builder/expr/access_grp/lvalue.rs`. |
| Closure over an `own` parameter returned from the callee | The escape path is not traced here. | Escape analysis in `hir_passes/memory/escape/`. |
| `Borrowed` as a read-only proof | Not one. The keyword says who keeps ownership, and the LLVM `readonly` bit is decided from the body by `param_ref_attrs`, not from the keyword. | The `param_ref_attrs` walk in `hir_analyses/abi/`. |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Read-only enforcement of an ordinary parameter | Not enforced: `fn w(k : K) { k.n = 1; }` compiles, and so does `fn w(p : P) { p.x = 1; }` on a struct, where it writes a private copy. Only the `self` receiver is checked (E0283). | `hir_checks/ownership/receiver_mut.rs`, extended past the receiver |
| `mut` on an enum or a scalar parameter | Writes a copy: the caller's value does not change, with no diagnostic | the by-address parameter of [`aggregates.md`](aggregates.md), whose `param_passing` stamp admits only a struct today |
