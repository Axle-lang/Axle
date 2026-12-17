# `runtime/console` — typed stdio

**What.** The printing surface of a program. Two spellings reach it: the
`Console` class (`Console::print`, `Console::println`, `Console::error`,
`Console::errorln`, `Console::flush`) and the bare prelude builtins `print`,
`println`, `eprint` and `eprintln`, which need no import and no receiver.

**Why.** Printing is the first thing a program does, so it is available in every
program without an import. The bare builtins carry the typed, variadic form
(`println("n = ", n)`); `Console` keeps the `Console::` spelling for code that
names its stream and gives the language server a class to show signature help for.

**How.** A `string` argument goes straight to libc (`fputs` / `puts`) through a
`static fn` in `console.axle`. A number or a boolean goes through a typed
`axle_printf_*` wrapper that codegen selects by the argument type.

**File**: `crates/4-runtime/axle_runtime/axle/console.axle`.
**Auto-imported**: yes, via `prelude.toml::[builtin_classes]`.

## Two spellings, one runtime

```text
println("hi")              bare builtin   -> codegen builtins/print/ -> axle_printf_* / axle_printf_0
Console::println("hi")     static fn      -> console.axle -> libc puts
eprintln("x", 42)          bare builtin   -> codegen builtins/print/ (PrintStream::Stderr) -> axle_eprintf_*
Console::errorln("x")      static fn      -> console.axle -> libc fputs(stderr)
```

## Definition

`class Console` — fully static utility class (no fields, no constructor, no receiver).

Every method is a `static fn` dispatched directly (`Console::println(x)`), not as a desugared instance call.

**Overload dispatch** for `Console::println` and `Console::print`:

| Argument type | Path | Lowering |
|---|---|---|
| `string` | `static fn` in `console.axle` | libc `puts` (`println`) / `fputs` (`print`) |
| `i32`, `i64`, `f64`, `bool` | codegen typed-variadic builtin | `axle_printf_d`, `axle_printf_ld`, `axle_printf_f`, `axle_printf_d` |
| Mixed arguments | typed-variadic | one `axle_printf_*` call per argument |

The comment block at the top of `console.axle` names the same mapping.

The variadic form is codegen's, not the class's. `builtins/print/` emits one typed call per argument, with the newline folded into the last argument's format. Only a zero-argument `println()` emits `axle_printf_0("\n")`.

## Bare prelude builtins

`print`, `println`, `eprint` and `eprintln` are builtins (`BuiltinSpec::bare_prelude`).
A call resolves straight to its `BuiltinId`, with no `use` and no `Console::`
qualifier. `print` and `println` write stdout; `eprint` and `eprintln` write
stderr through the `axle_eprintf_*` family in `ffi/printf.rs`. The two families
differ only in the `Stream` each fixes on the shared `emit_formatted` body.

The bare path flushes stdout after each write (`write_stream` in `ffi/printf.rs`),
so a prompt printed without a newline is visible at once. `Console` does not:
see the last row of the limits table.

The bare builtins print a `string` by its Axle length header, not by scanning to
a NUL, so a value holding an interior NUL reaches the stream whole —
`print("A\0B")` writes three bytes. The `Console` static methods hand the
payload to libc `fputs` / `puts`, which stop at that byte; the two spellings
differ exactly there.

A format directive with no argument left to consume is printed literally rather
than dropped: `print("%d %d", 1)` writes `1 %d`, so an argument-count mistake is
visible in the output.

## Surface

| Method | Stream | Newline | Lowering |
|---|---|---|---|
| `Console::print(s)` | stdout | none | `fputs(s, stdout)` |
| `Console::println(s)` | stdout | yes | `puts(s)` |
| `Console::error(s)` | stderr | none | `fputs(s, stderr)` |
| `Console::errorln(s)` | stderr | yes | `fputs(s, stderr)`, then `fputs("\n", stderr)` |
| `Console::flush()` | stdout | — | `fflush(stdout)` |

`Console` covers stdout and stderr. Stdin input is provided by `std::io::Scanner`.

The `FILE*` handles come from the `axle_libc_stdout` and `axle_libc_stderr` accessors in `ffi/stdio_streams.rs`.

`stderr` is unbuffered, so `Console` has no flush for it.

Full signatures live next to the implementation in `crates/4-runtime/axle_runtime/axle/console.axle` (the static class + libc bindings).

**Unverified:** that sema's overload resolution prefers the exact `string`
`static fn` over the typed-variadic builtin. The rule is stated in the comment
at `console.axle` (the block above the `println` overloads); no test pinning it
was located.

## See also

- [`lang.md`](lang.md) — root types
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — how stdlib classes are synthesised and dispatched
- [`../stdlib/io.md`](../stdlib/io.md) — `Scanner` and the stdin side

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `Console` has no `eprint` / `eprintln` method | Absent by design. The stderr print is the bare builtin; `Console` spells it `error` / `errorln`. | Not needed unless the class must mirror the bare vocabulary. |
| Stdout is not flushed at a `Console` write | `Console::print` and `Console::println` go through libc `fputs` / `puts`, which leave stdout buffered. `Console::flush()` is the explicit flush. | `Console::flush()` at the call site that needs ordering against a child process. |
