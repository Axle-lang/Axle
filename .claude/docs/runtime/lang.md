# `runtime/lang` — root types

**File**: `crates/axle_runtime/axle/lang.axle`.
**Auto-imported**: yes, via `prelude.toml::[types]` and lazy synthesis at first reference — user code can write `class MyError extends Exception { ... }` without a `use`.

## Inheritance status

- **Field inheritance** (S1-13): **wired** — a subclass with no own declared fields automatically inherits the immediate base's layout. `class IOException extends Exception { }` exposes `code` / `message` via `catch (Exception e)`.
- **Constructor inheritance**: **not wired** — a subclass needing a ctor must declare one and assign inherited fields explicitly.
- **Subclass `catch` dispatch**: **not wired** — codegen matches class ids exactly. `catch (Exception e)` only catches values whose static type IS `Exception`. RTTI / landing-pad work is Priority 1.

## Definitions

### `class Object`

Root of every reference type. The `handle : i32` field is the layout marker codegen reads to lay out a real type slot; the slot value itself is unused.

### `class Throwable`

Base of every thrown value. Field: `message : string`. Methods: `constructor(m : string)`, `getMessage() : string`.

### `class Exception extends Throwable`

Canonical exception with `(code, message)` payload — the only exception with real fields visible via `catch (Exception e)`.

Fields: `code : i32`, `message : string` (shadows `Throwable.message`).
Methods: `constructor(c : i32, m : string)`, `getCode() : i32`.

### `class Error extends Throwable`

Unrecoverable failure. Field: `message : string`. Method: `constructor(m : string)`.

### `interface Closeable`

Marker for resources that own a releasable handle (file descriptor, socket, mutex guard, …). Implementations promise that `close()` releases the resource and is idempotent.

Used by the future `try (let r = …) { … }` resource-management sugar; every implementer becomes a valid try-resource binding that auto-closes on scope exit.

Method: `close() : void throws IOException`.

Implementers: `File`, `BufferedReader`, `BufferedWriter`, `PrintWriter`, `Scanner`, `FileInputStream`, `FileOutputStream`, `ByteArrayInputStream`, `ByteArrayOutputStream`, `UnboundedChannel`, `BoundedChannel`, `Socket`, `ServerSocket`, `Process`, `Pattern`. `interface Channel extends Closeable` lifts the contract to every channel kind.

## See also

- [`console.md`](console.md) — `Console` typed stdio
- [`../stdlib/lang.md`](../stdlib/lang.md) — the exception cascade extending these roots
- [`../sema/checks/exception-and-return.md`](../sema/checks/exception-and-return.md) — checked-exception enforcement
