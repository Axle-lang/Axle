# `runtime/console` — typed stdio

**What.** The printing surface of a program. Two spellings reach it: the
`Console` class (`Console::print`, `Console::println`, `Console::error`,
`Console::errorln`, `Console::flush`) and the bare prelude builtins `print`,
`println`, `eprint` and `eprintln`, which need no import and no receiver.

**Why.** Printing is the first thing a program does, so it is available in every
program without an import. The bare builtins carry the typed, variadic form
(`println("n = ", n)`); `Console` keeps the `Console::` spelling for code that
names its stream and gives the language server a class to show signature help for.

**How to read it.** Every `print` / `println` call, bare or through `Console::`, is a codegen builtin. Only `Console::error`, `errorln` and `flush` run the Axle bodies in `console.axle`.

| Step | File (under `crates/`) | Entry point |
|---|---|---|
| Call resolution | `2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method/static_call.rs` | `static_identifier_call`, `id_for_method` |
| Emission | `3-codegen/axle_codegen_lowering/src/builtins/print/` | `PrintStream` |
| Runtime | `4-runtime/axle_runtime/src/ffi/printf.rs` | `write_stream` |

**File**: `crates/4-runtime/axle_runtime/axle/console.axle`.
**Auto-imported**: yes, via `prelude.toml::[builtin_classes]`.

## Two spellings, one runtime

```text
println("hi")              bare builtin          -> builtins/print/ -> axle_printf_*
Console::println("hi")     same BuiltinId        -> builtins/print/ -> axle_printf_*
eprintln("x", 42)          bare builtin          -> builtins/print/ (Stderr) -> axle_eprintf_*
Console::errorln("x")      static fn             -> console.axle -> libc fputs(stderr)
```

## Definition

`class Console` — fully static utility class (no fields, no constructor, no receiver).

Every method is a `static fn` dispatched directly (`Console::println(x)`), not as a desugared instance call.

**How a `Console::` call resolves.** `Console` is a row of `prelude.toml` `[builtin_classes]`, so a method whose name has a builtin (`print`, `println`) lowers to `HirCallTarget::Builtin` before the class's own methods are asked. A `string` argument is no exception.

| Call | Lowering |
|---|---|
| `Console::print` / `println`, any arguments | builtin: one `axle_printf_*` call per argument, the newline folded into the last format; `println()` emits `axle_printf_0("\n")` |
| `Console::error` / `errorln` / `flush` | the `static fn` in `console.axle` (libc `fputs` / `fflush`) |

The `print(s : string)` and `println(s : string)` bodies of `console.axle` are therefore not reached from a `Console::` call. The language server reads their signature for signature help.

## Bare prelude builtins

`print`, `println`, `eprint` and `eprintln` are builtins (`BuiltinSpec::bare_prelude`).
A call resolves straight to its `BuiltinId`, with no `use` and no `Console::`
qualifier. `print` and `println` write stdout; `eprint` and `eprintln` write
stderr through the `axle_eprintf_*` family in `ffi/printf.rs`. The two families
differ only in the `Stream` each fixes on the shared `emit_formatted` body.

The builtin path flushes stdout after each write (`write_stream` in `ffi/printf.rs`), so a prompt printed without a newline is visible at once.

The builtins print a `string` by its Axle length header, not by scanning to a NUL, so `print("A\0B")` writes three bytes. `Console::error` / `errorln` hand the payload to libc `fputs`, which stops at the interior NUL.

A format directive with no argument left to consume is printed literally rather
than dropped: `print("%d %d", 1)` writes `1 %d`, so an argument-count mistake is
visible in the output.

## Surface

| Method | Stream | Newline | Lowering |
|---|---|---|---|
| `Console::print(...)` | stdout | none | builtin, `axle_printf_*` |
| `Console::println(...)` | stdout | yes | builtin, `axle_printf_*` |
| `Console::error(s)` | stderr | none | `fputs(s, stderr)` |
| `Console::errorln(s)` | stderr | yes | `fputs(s, stderr)`, then `fputs("\n", stderr)` |
| `Console::flush()` | stdout | — | `fflush(stdout)` |

`Console` covers stdout and stderr. Stdin input is provided by `std::io::Scanner`.

The `FILE*` handles come from the `axle_libc_stdout` and `axle_libc_stderr` accessors in `ffi/stdio_streams.rs`.

`stderr` is unbuffered, so `Console` has no flush for it.

Full signatures live next to the implementation in `crates/4-runtime/axle_runtime/axle/console.axle` (the static class + libc bindings).

## See also

- [`lang.md`](lang.md) — root types
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — how stdlib classes are synthesised and dispatched
- [`../stdlib/io.md`](../stdlib/io.md) — `Scanner` and the stdin side

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `Console` has no `eprint` / `eprintln` method | Absent by design. The stderr print is the bare builtin; `Console` spells it `error` / `errorln`. | Not needed unless the class must mirror the bare vocabulary. |
