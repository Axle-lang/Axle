# `runtime/console` — typed stdio

**File**: `crates/4-runtime/axle_runtime/axle/console.axle`.
**Auto-imported**: yes, via `prelude.toml::[builtin_classes]`.

## Definition

`class Console` — fully static utility class (no fields, no constructor, no receiver).

Every method is a `static fn` dispatched directly (`Console::println(x)`), not as a desugared instance call.

**Overload dispatch**:

| Argument type | Path | Lowering |
|---|---|---|
| `string` | `static fn` in `console.axle` | libc `fputs` / `puts` |
| `i32`, `i64`, `f64`, `bool` | Codegen typed-variadic builtin | Route to `axle_printf_*` runtime helper |
| Mixed arguments | Typed-variadic | Route to `axle_printf_*` runtime helper |

Sema's overload resolution prefers an exact string `static fn` when available.

## Surface

`print` / `println` / `error` / `errorln` / `flush`.

`Console` covers stdout / stderr; stdin input is provided by `std::io::Scanner`. `print` and `println` accept any printable type via the typed-variadic path described above; `error` / `errorln` write the string form to stderr, `flush` runs `fflush(stdout)`. Every method is a `static fn` lowering to a libc primitive — the class has no native (Rust) backing.

Full signatures live next to the implementation in `crates/4-runtime/axle_runtime/axle/console.axle` (the static class + libc bindings).

## See also

- [`lang.md`](lang.md) — root types
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — how stdlib classes are synthesised and dispatched
