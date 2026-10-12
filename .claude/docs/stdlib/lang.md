# `std/lang` — exception cascade

Exception subclass cascade. Every type empty (zero own fields, zero methods) — they exist only as catchable types, declared with the `exception` form.

`Object` and the throwable root `Exception` live in [`../runtime/lang.md`](../runtime/lang.md).

> **Field inheritance is wired**: an exception inherits its base's fields and prepends them to its own, so `exception IOException` gets `message` from `Exception` — `e.message` resolves correctly in `catch` blocks. An exception that wants an integer code declares its own `code` field.
>
> **Constructor inheritance is NOT** — an exception that needs a ctor declares one in its body (class grammar); it forwards the message to the base with `super(message)` (first statement), then sets its own fields. A ctor never assigns `self.message` directly.
>
> **Error sets ride the `!` syntax** — a fallible signature lists the exceptions it raises after a `!` (`fn read() : i32 ! IOException`). There is no `throws` keyword; `!` is the single surface for checked-error declaration, and `catch` consumes it.
>
> **Subclass `catch` dispatch is wired** — codegen's dispatch chain (`exceptions/dispatch.rs`) matches the caught class id against the expected id *and every subclass id* (`catch_id_set`), so `catch e : Exception` covers all descendants, mirroring sema's polymorphic exception check.

## `RuntimeException` family — bug-shaped, still witnessed

Conceptually the panic-like family: a `RuntimeException` marks a
programming bug rather than a recoverable condition, and the runtime
catches it like any other throwable (`catch e : Exception` covers it).
It carries **no sema exemption** — a `throw RuntimeException(…)`, or any
call that may raise one, must be declared in the enclosing `!` error set
or caught, else **E0005**, the same rule every family obeys.

- `exception RuntimeException`
- `exception IllegalArgumentException : RuntimeException`
- `exception IllegalStateException : RuntimeException`
- `exception NullPointerException : RuntimeException`
- `exception IndexOutOfBoundsException : RuntimeException`
- `exception ArithmeticException : RuntimeException`
- `exception ClassCastException : RuntimeException`
- `exception UnsupportedOperationException : RuntimeException`
- `exception NoSuchElementException : RuntimeException`
- `exception ConcurrentModificationException : RuntimeException`

## Recoverable families — `IOException` / `ParseException` / …

The other half of the hierarchy, under the same E0005 rule:

- `exception IOException`
- `exception FileNotFoundException : IOException`
- `exception EOFException : IOException`
- `exception SocketException : IOException`
- `exception ConnectException : IOException`
- `exception HttpException : IOException`
- `exception InterruptedException`
- `exception TimeoutException`
- `exception ParseException`

## Trait default-method carrier — `Rankable` / `DefaultRankable`

`std/lang` also carries the cross-crate trait-default-body exemplar:

- `trait Rankable { fn rank(self) : i32 { return 0; } }` — a trait with a
  default method body.
- `class DefaultRankable : Rankable` (a single `handle : i32`, zero-arg
  ctor) — satisfies the trait and omits `rank()`, so the stdlib build
  itself grafts and thus *carries* the default body.

These are load-bearing, not a sample: the default body travels in the
stdlib metadata as `HirTraitMethodExport::default_body` and is grafted
into a user class that declares `: Rankable` and omits `rank()` by
`axle_sema::hir_builder::type_def::trait_default`. Removing them drops the
only in-tree proof that a trait default survives the metadata round-trip.

## See also

- [`../runtime/lang.md`](../runtime/lang.md) — root types
- [`../sema/checks/exception-and-return.md`](../sema/checks/exception-and-return.md) — E0005 enforcement
- [`../errors/catalogue.md`](../errors/catalogue.md)
