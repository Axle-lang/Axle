# `runtime/console` — typed stdio

**File**: `crates/4-runtime/axle_runtime/axle/console.axle`.
**Auto-imported**: yes, via `prelude.toml::[builtin_classes]`.

## Definition

`class Console` — fully static utility class: no fields, no constructor, no receiver synthesised at the call site. Every method is a `static fn`. `Console::println(x)` is dispatched as a static call, not desugared to `(new Console()).println(x)`.

`print` / `println` are overloaded on the argument type rather than spelled out as per-type methods. The string overloads are `static fn` bodies in `console.axle` that lower to libc (`fputs` / `puts`). Every non-string printable type (`i32`, `i64`, `f64`, `bool`, and mixed-argument calls) routes through the codegen typed-variadic builtin (`axle_codegen::hir_codegen::builtins::print`) onto the matching `axle_printf_*` runtime helper; sema's overload resolution prefers the exact string `static fn` when the argument is a `string`.

## Surface

`print` / `println` / `error` / `errorln` / `flush`.

`Console` covers stdout / stderr; stdin input is provided by `std::io::Scanner`. `print` and `println` accept any printable type via the typed-variadic path described above; `error` / `errorln` write the string form to stderr, `flush` runs `fflush(stdout)`. Every method is a `static fn` lowering to a libc primitive — the class has no native (Rust) backing.

Full signatures live next to the implementation in `crates/4-runtime/axle_runtime/axle/console.axle` (the static class + libc bindings).

## See also

- [`lang.md`](lang.md) — root types
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — how stdlib classes are synthesised and dispatched
