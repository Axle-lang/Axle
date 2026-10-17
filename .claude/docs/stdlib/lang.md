# `std/lang` — exception cascade

**What it is.** The exception types that the compiler and runtime know by name. **Why it matters.** A `! E` set in a signature refers to these classes, so a catch of a base class covers its whole family. **How to use it.** Catch the base class to handle a family, or the leaf class to handle one case.

```axle
fn parseAge(text : string) : i32 ! ParseException {
    if (text.length == 0) {
        throw ParseException("empty age");
    }
    return 0;
}

fn main() : i32 {
    try {
        let age : i32 = parseAge("");
    } catch e : ParseException {
        println("bad input: ", e.message);
    }
    return 0;
}
```

Every exception type in this module is an **exception with an empty body**: zero own fields, zero methods. The module also carries one non-exception class, `DefaultRankable`, described below. The types exist to be caught and thrown, and are declared with the `exception` form. `Object` and the throwable root `Exception` live in [`../runtime/lang.md`](../runtime/lang.md).

## The cascade at a glance

```text
  Exception (runtime/lang, the throwable root)
     ├── RuntimeException                     bug-shaped family
     │     ├── IllegalArgumentException
     │     ├── IllegalStateException
     │     ├── NullPointerException
     │     ├── IndexOutOfBoundsException
     │     ├── ArithmeticException
     │     ├── ClassCastException
     │     ├── UnsupportedOperationException
     │     ├── NoSuchElementException
     │     └── ConcurrentModificationException
     ├── IOException                          recoverable family
     │     ├── FileNotFoundException
     │     ├── EOFException
     │     ├── SocketException
     │     ├── ConnectException
     │     └── HttpException
     ├── InterruptedException
     ├── TimeoutException
     └── ParseException
```

Field and dispatch facts that the cascade relies on:

- **Fields are inherited.** An exception inherits its base's fields and prepends them to its own. Every exception therefore has `message : string` from `Exception`, so `e.message` resolves in a `catch`. An exception that wants an integer code declares its own `code` field.
- **Constructors are not inherited.** An exception that needs a constructor declares one in its body. The constructor forwards the message to the base with `super(message)`, as its first statement, and then sets its own fields.
- **Error sets use `!`.** A fallible signature lists the exceptions it raises after `!`, as in `fn read() : i32 ! IOException`. `!` is the single surface for declaring them, and `catch` consumes them.
- **A catch covers its descendants.** Codegen's dispatch (`hir_codegen/exceptions/dispatch.rs`) accepts a clause if the thrown class id is in the clause's class-id set, which holds the clause's own id and every subclass id (`clause_class_ids`). So `catch e : Exception` covers every descendant. The reverse does not hold: a catch of a child does not cover a thrown parent, which sema's exception check enforces.

## `RuntimeException` family — bug-shaped, still witnessed

Conceptually the panic-like family. A `RuntimeException` marks a programming bug rather than a recoverable condition. The runtime catches it like any other throwable, so `catch e : Exception` covers it.

It carries **no sema exemption**. A `throw RuntimeException(…)`, or any call that may raise one, must be declared in the enclosing `!` error set or caught. Otherwise it is **E0005**, the same rule every family obeys.

| Exception | Parent |
|---|---|
| `RuntimeException` | `Exception` |
| `IllegalArgumentException` | `RuntimeException` |
| `IllegalStateException` | `RuntimeException` |
| `NullPointerException` | `RuntimeException` |
| `IndexOutOfBoundsException` | `RuntimeException` |
| `ArithmeticException` | `RuntimeException` |
| `ClassCastException` | `RuntimeException` |
| `UnsupportedOperationException` | `RuntimeException` |
| `NoSuchElementException` | `RuntimeException` |
| `ConcurrentModificationException` | `RuntimeException` |

## Recoverable families — `IOException` / `ParseException` / …

The other half of the hierarchy, under the same E0005 rule. These are the failures a caller is expected to handle.

| Exception | Parent |
|---|---|
| `IOException` | `Exception` |
| `FileNotFoundException` | `IOException` |
| `EOFException` | `IOException` |
| `SocketException` | `IOException` |
| `ConnectException` | `IOException` |
| `HttpException` | `IOException` |
| `InterruptedException` | `Exception` |
| `TimeoutException` | `Exception` |
| `ParseException` | `Exception` |

## Trait default-method carrier — `Rankable` / `DefaultRankable`

`std/lang` also carries the cross-crate example of a trait default body.

- `trait Rankable { fn rank(self) : i32 { return 0; } }` — a trait with a default method body.
- `class DefaultRankable : Rankable` (a single `handle : i32`, zero-argument constructor) satisfies the trait and omits `rank()`. The stdlib build itself grafts the default into it, so it carries the body.

These are load-bearing, not a sample. The default body travels in the stdlib metadata as `HirTraitMethodExport::default_body`. A user class that declares `: Rankable` and omits `rank()` receives the graft from `axle_sema::hir_builder::type_def::trait_default`. Removing `DefaultRankable` would drop the only in-tree proof that a trait default survives the metadata round-trip.

## See also

- [`../runtime/lang.md`](../runtime/lang.md): the root types, `Object` and `Exception`.
- [`../sema/checks/exception-and-return.md`](../sema/checks/exception-and-return.md): E0005 enforcement.
- [`../errors/catalogue.md`](../errors/catalogue.md): the diagnostic codes.

## Limits / Uncabled

No item on this page is open. Every exception listed is declared in `axle/lang/lang.axle`, and the `Rankable` graft is exercised by the stdlib build.
