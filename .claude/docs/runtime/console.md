# `runtime/console` — typed stdio

**File**: `crates/axle_runtime/axle/console.axle`.
**Auto-imported**: yes, via `prelude.toml::[builtin_classes]`.

## Definition

`class Console` — fully static utility class: no fields, no constructor, no receiver synthesised at the call site. Every method is a `static fn`. `Console.println(x)` is dispatched as a static call, not desugared to `(new Console()).println(x)`.

`print` / `println` are overloaded on the argument type rather than spelled out as per-type methods. The string overloads are `static fn` bodies in `console.axle` that lower to libc (`fputs` / `puts`). Every non-string printable type (`i32`, `i64`, `f64`, `boolean`, and mixed-argument calls) routes through the codegen typed-variadic builtin (`axle_codegen::hir_codegen::builtins::print`) onto the matching `axle_printf_*` runtime helper; sema's overload resolution prefers the exact string `static fn` when the argument is a `string`.

## Surface

`print` / `println` / `error` / `errorln` / `flush` / `readLine` / `readI64` (throws `ParseException`).

`print` and `println` accept any printable type via the typed-variadic path described above; `error` / `errorln` write the string form to stderr, `flush` runs `fflush(stdout)`. `readLine` / `readI64` are `static native fn` backed by the Rust stdin shims.

Full signatures live next to the implementation in `crates/axle_runtime/axle/console.axle` (the static class + libc bindings) and `crates/axle_runtime/native/console.rs` (the two stdin shims).

## See also

- [`lang.md`](lang.md) — root types
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — how stdlib classes are synthesised and dispatched
