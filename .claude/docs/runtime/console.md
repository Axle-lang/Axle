# `runtime/console` — typed stdio

**File**: `crates/axle_runtime/axle/console.axle`.
**Auto-imported**: yes, via `prelude.toml::[builtin_classes]`.

## Definition

`class Console` — stateless utility class.

`handle : i64` is the §2.2-mandated layout marker; methods ignore it. `Console.foo(args)` desugars to `(new Console()).foo(args)` via sema's static-style dispatch.

Method names that match a `BuiltinId` (`print`, `println`) lower through codegen's typed-variadic path; others go through the regular FFI.

## Surface

`print` / `println` / `printI32` / `printlnI32` / `printI64` / `printlnI64` / `printF64` / `printlnF64` / `printBool` / `printlnBool` / `error` / `errorln` / `readLine` / `readI64` (throws `ParseException`) / `flush`.

Full signatures live next to the implementation in `crates/axle_runtime/axle/console.axle` and `crates/axle_runtime/native/console.rs`.

## Known gap

`Console.println(boolean)` via the typed-variadic builtin path prints `-1` for `true` (codegen bool→i32 sign-extension bug). Use `printlnBool` until fixed.

## See also

- [`lang.md`](lang.md) — root types
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — how the static-style dispatch desugars
