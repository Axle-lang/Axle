# `runtime/lang` — root types

**File**: `crates/axle_runtime/axle/lang.axle`.
**Auto-imported**: yes, via `prelude.toml::[types]` and lazy synthesis at first reference — user code references these roots in `!` effect annotations / `catch` and declares its own `exception MyError { … }` without a `use`.

## Inheritance status

- **Field inheritance**: **wired** — a subclass inherits its base's fields and prepends them to its own (re-declared names dedupe, own shadows inherited). So every exception inherits `message` from `Exception`, and a subclass that also declares a `line` field ends up with `[message, line]`. `this.message` / `e.message` resolve on any subclass.
- **Constructor inheritance**: **not wired** — a subclass needing a ctor declares one; it forwards the message to the base with `super(message)` as the first statement, then sets its own fields. A ctor never assigns `this.message` directly.
- **Subclass `catch` dispatch**: **wired** — `catch e : Expected` matches `Expected` plus every class whose base chain reaches it. Sema's `hir_analyses::subclass_closure` pass stamps `HirProgram::subclass_closure`; codegen reads it via the `HirProgram::catch_closure(expected) -> Vec<TypeId>` query (`exceptions/dispatch.rs`) so `catch e : Exception` covers every subclass. This is a precomputed subclass-id closure, not LLVM-native EH (`invoke` / `landingpad`), which remains unused.

## Definitions

### `class Object`

Root of every reference type. The `handle : i32` field is the layout marker codegen reads to lay out a real type slot; the slot value itself is unused.

### `class Throwable`

Base of every thrown value. Field: `message : string`. Methods: `constructor(m : string)`, `getMessage() : string`.

### `class Exception extends Throwable`

Canonical base of every `exception`. Its sole field is the inherited
`message`; an exception that needs an integer code declares its own `code`
field (it is not a base concept).

Fields: none of its own — inherits `message : string` from `Throwable`.
Method: `constructor(m : string)`.

### `class Error extends Throwable`

Unrecoverable failure. Field: `message : string`. Method: `constructor(m : string)`.

### `interface Closeable`

Marker for resources that own a releasable handle (file descriptor, socket, mutex guard, …). Implementations promise that `close()` releases the resource and is idempotent.

Used by the future `try (let r = …) { … }` resource-management sugar; every implementer becomes a valid try-resource binding that auto-closes on scope exit.

Method: `close() : void ! IOException` (the `!` effect annotation marks `close()` as able to throw `IOException`).

Implementers: `File`, `BufferedReader`, `BufferedWriter`, `PrintWriter`, `Scanner`, `FileInputStream`, `FileOutputStream`, `ByteArrayInputStream`, `ByteArrayOutputStream`, `UnboundedChannel`, `BoundedChannel`, `Socket`, `ServerSocket`, `Process`, `Pattern`. `interface Channel extends Closeable` lifts the contract to every channel kind.

## See also

- [`console.md`](console.md) — `Console` typed stdio
- [`../stdlib/lang.md`](../stdlib/lang.md) — the exception cascade extending these roots
- [`../sema/checks/exception-and-return.md`](../sema/checks/exception-and-return.md) — checked-exception enforcement
