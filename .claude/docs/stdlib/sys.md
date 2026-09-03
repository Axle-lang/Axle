# `std/sys` + sub-modules

The logger is the one member of this group that keeps a `std/system` path:
`std/system/log`.

## `std/sys`

### Free functions

Free functions only — the group has no class-form façade. `exit`, `sleep`,
`now` and `nanoTime` are prelude entries reachable bare; the string-returning
helpers need `use std::sys::…;`.

| fn | sig |
|---|---|
| `now()` / `nanoTime()` | `() : i64` |
| `osName()` / `osArch()` / `osVersion()` | `() : string` |
| `lineSeparator()` / `fileSeparator()` / `pathSeparator()` | `() : string` |
| `exit(code)` — the one spelling of process termination | `(i32) : void` |
| `sleep(ms)` | `(i64) : void` |
| `gc()` (no-op) | `() : void` |
| `getProperty(key)` | `(string) : string` |
| `hasProperty(key)` | `(string) : bool` |
| `setProperty(key, value)` | `(string, string) : void` |

`now`, `nanoTime` and `sleep` are the runtime's `ffi/os_time.rs` seen from
Axle — the natives call `wall_clock_millis` / `monotonic_nanos` /
`sleep_millis` and hold no clock of their own. One implementation for the
question, and the platform lives in the two `sys` blocks
`check_platform_cross.sh` compiles for both targets. `nanoTime` is therefore
anchored where the platform anchors it (boot), not at process start: only
differences between two readings are meaningful, which is what its contract
has always said.

## `std/sys/process`

### Free functions

| fn | sig | throws |
|---|---|---|
| `cwd()` | `() : string` | — |
| `chdir(path)` | `(string) : void` | `IOException` |
| `argc()` (includes argv[0]) | `() : i32` | — |
| `argAt(index)` | `(i32) : string` | `IndexOutOfBoundsException` |
| `programName()` (argv[0]) | `() : string` | — |
| `getEnv(key)` / `envOrDefault(key, fallback)` | `(string) : string` / `(string, string) : string` | — |
| `hasEnv(key)` | `(string) : bool` | — |
| `setEnv(key, value)` / `unsetEnv(key)` | `(string, string) : void` / `(string) : void` | — |
| `pid()` / `parentPid()` | `() : i64` | — |
| `abort()` (SIGABRT) | `() : void` | — |

### `class ProcessBuilder`

| Method | Signature |
|---|---|
| `constructor(command)` | `(string)` |
| `addArg(arg)` | `(string) : ProcessBuilder` |
| `setDirectory(dir)` | `(string) : ProcessBuilder` |
| `setEnv(key, value)` | `(string, string) : ProcessBuilder` |
| `inheritIO()` | `() : ProcessBuilder` |
| `start()` (handle 0 on spawn failure) | `() : Process` |

### `class Process : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `waitFor` (-1 on error) | `() : i32` | — |
| `exitValue` / `pid` | `() : i32` / `() : i64` | — |
| `isAlive` | `() : bool` | — |
| `destroy` | `() : void` | — |
| `getStdout` / `getStderr` | `() : string` | — |
| `close` (kills child if still running, then releases handle) | `() : void` | `IOException` |

## `std/sys/cli`

Minimal argv parser.

| fn | sig |
|---|---|
| `argParseFlag(name)` | `(string) : bool` |
| `argParseOption(name)` ("" if absent) | `(string) : string` |
| `argHasOption(name)` | `(string) : bool` |
| `argFirstPositional()` (-1 if none) | `() : i32` |

## `std/sys/env`

OS-standard dirs. XDG / Apple / Win conventions.

| fn | sig | throws |
|---|---|---|
| `homeDir()` / `tempDir()` / `configDir()` / `cacheDir()` / `dataDir()` | `() : string` | — |
| `currentExe()` | `() : string` | `IOException` |

## `std/system/log`

Leveled stderr logger. Process-wide minimum level (AtomicI32 gate so below-threshold calls short-circuit before formatting). Level is the `enum LogLevel : i32 { TRACE=0, DEBUG=10, INFO=20, WARN=30, ERROR=40 }`; the public fns take/return it (pure-Axle facades over the i32 `extern "C" fn __…Raw` shims, unwrapping the discriminant with `level as i32`).

| fn | sig |
|---|---|
| `setLevel(level)` / `getLevel()` | `(LogLevel) : void` / `() : LogLevel` |
| `trace(message)` / `debug` / `info` / `warn` / `error` | `(string) : void` |
| `isEnabled(level)` | `(LogLevel) : bool` |

## `std/sys/sysinfo`

| fn | sig | throws |
|---|---|---|
| `cpuCount()` | `() : i32` | — |
| `pageSize()` | `() : i64` | — |
| `hostname()` / `username()` ("" if unknown) | `() : string` | — |
| `exePath()` (non-throwing; "" on failure — see `std/sys/env::currentExe` for the throwing form) | `() : string` | — |
| `totalMemory()` / `availableMemory()` | `() : i64` | `UnsupportedOperationException` |

> `username()` is pure Axle over the inherited environment: it reads `$USER`, then `$LOGNAME`, then `$USERNAME` in turn (via `std/sys/process::getEnv`), returning `""` when none is set. The other entries are native shims.

> `totalMemory` / `availableMemory` raise `UnsupportedOperationException` rather than silently returning 0 (no platform-agnostic syscall path without a sysinfo crate dep).
