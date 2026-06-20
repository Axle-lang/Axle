# `std/lang` — exception cascade

Exception subclass cascade. Every type empty (zero own fields, zero methods) — they exist only as catchable types, declared with the `exception` form.

Roots (`Object` / `Throwable` / `Exception` / `Error`) live in [`../runtime/lang.md`](../runtime/lang.md).

> **Field inheritance is wired**: an exception inherits its base's fields and prepends them to its own, so `exception IOException` gets `message` from `Exception` — `e.message` resolves correctly in `catch` blocks. An exception that wants an integer code declares its own `code` field.
>
> **Constructor inheritance is NOT** — an exception that needs a ctor declares one in its body (class grammar); it forwards the message to the base with `super(message)` (first statement), then sets its own fields. A ctor never assigns `this.message` directly.
>
> **Error sets ride the `!` syntax** — a fallible signature lists the exceptions it raises after a `!` (`fn read() : i32 ! IOException`). There is no `throws` keyword; `!` is the single surface for checked-error declaration, and `catch` / the `?` operator consume it.
>
> **Subclass `catch` dispatch is wired** — codegen's dispatch chain (`exceptions/dispatch.rs`) matches the caught class id against the expected id *and every subclass id* (`catch_id_set`), so `catch e : Exception` covers all descendants, mirroring sema's polymorphic exception check.

## Unchecked — `RuntimeException` family

Sema does **not** require a `!` error-set declaration or a `catch`.

- `exception RuntimeException`
- `exception IllegalArgumentException extends RuntimeException`
- `exception IllegalStateException extends RuntimeException`
- `exception NullPointerException extends RuntimeException`
- `exception IndexOutOfBoundsException extends RuntimeException`
- `exception ArithmeticException extends RuntimeException`
- `exception ClassCastException extends RuntimeException`
- `exception UnsupportedOperationException extends RuntimeException`
- `exception NoSuchElementException extends RuntimeException`
- `exception ConcurrentModificationException extends RuntimeException`

## Checked — sema E0005 requires a `!` error set or `catch`

- `exception IOException`
- `exception FileNotFoundException extends IOException`
- `exception EOFException extends IOException`
- `exception SocketException extends IOException`
- `exception ConnectException extends IOException`
- `exception HttpException extends IOException`
- `exception InterruptedException`
- `exception TimeoutException`
- `exception ParseException`

## See also

- [`../runtime/lang.md`](../runtime/lang.md) — root types
- [`../sema/checks/exception-and-return.md`](../sema/checks/exception-and-return.md) — E0005 enforcement
- [`../errors/catalogue.md`](../errors/catalogue.md)
