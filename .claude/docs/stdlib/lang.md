# `std/lang` — exception cascade

Exception subclass cascade. Every class empty (zero fields, zero methods) — they exist only as catchable types.

Roots (`Object` / `Throwable` / `Exception` / `Error`) live in [`../runtime/lang.md`](../runtime/lang.md).

> **Field inheritance is wired** (S1-13): a subclass with no own declared fields inherits its immediate base's field layout, so `class IOException extends Exception { }` gets `code` / `message` from `Exception` — `e.code` / `e.message` resolve correctly in `catch` blocks.
>
> **Constructor inheritance is NOT** — subclasses that need a ctor must declare one that assigns the inherited fields explicitly (`this.code = c`).
>
> **Subclass `catch` dispatch is NOT** — codegen compares class ids exactly, so `catch (Exception e)` only catches values whose static type IS `Exception`. RTTI / landing-pad work is Priority 1 in `.claude/roadmap/remaining.md`.

## Unchecked — `RuntimeException` family

Sema does **not** require `throws`.

- `class RuntimeException extends Exception { }`
- `class IllegalArgumentException extends RuntimeException { }`
- `class IllegalStateException extends RuntimeException { }`
- `class NullPointerException extends RuntimeException { }`
- `class IndexOutOfBoundsException extends RuntimeException { }`
- `class ArithmeticException extends RuntimeException { }`
- `class ClassCastException extends RuntimeException { }`
- `class UnsupportedOperationException extends RuntimeException { }`
- `class NoSuchElementException extends RuntimeException { }`
- `class ConcurrentModificationException extends RuntimeException { }`

## Checked — sema E0005 requires `throws` or `catch`

- `class IOException extends Exception { }`
- `class FileNotFoundException extends IOException { }`
- `class EOFException extends IOException { }`
- `class SocketException extends IOException { }`
- `class ConnectException extends IOException { }`
- `class HttpException extends IOException { }`
- `class InterruptedException extends Exception { }`
- `class TimeoutException extends Exception { }`
- `class ParseException extends Exception { }`

## See also

- [`../runtime/lang.md`](../runtime/lang.md) — root types
- [`../sema/checks/exception-and-return.md`](../sema/checks/exception-and-return.md) — E0005 enforcement
- [`../errors/catalogue.md`](../errors/catalogue.md)
