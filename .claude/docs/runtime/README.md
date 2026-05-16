# runtime — pre-loaded `.axle` modules

Two `.axle` modules loaded **before** any `std/*` so the exception cascade in `std/lang.axle` can extend `Exception` from here.

Source: `crates/axle_runtime/axle/`. Native shims: `crates/axle_runtime/native/`.

Both modules are auto-imported via `prelude.toml` — user code does not need a `use`.

## Modules

- [`console.md`](console.md) — `class Console` typed stdio
- [`lang.md`](lang.md) — root types (`Object` / `Throwable` / `Exception` / `Error` / `Closeable`)

## See also

- [`.claude/audit/api/runtime.md`](../../audit/api/runtime.md) — full per-method signatures
- [`../stdlib/`](../stdlib/) — the rest of the standard library
