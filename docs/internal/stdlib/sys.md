# `std/sys` + sub-modules

**What it is.** The process, environment, clock and logging surface. **Why it matters.** Each function here reads or changes state outside the program. **How to use it.** Call the free function for a single fact, or the class for a process you start and wait on.

The logger is the one member of this group that keeps a `std/system` path:
`std/system/log`.

## `std/sys`

```axle
use std::sys::process;
use std::sys::env;

fn report() : i32 ! IOException {
    let started : i64 = nanoTime();          // monotonic: take differences only
    let home : string = env::homeDir();      // "" when no convention applies
    let pid : i64 = process::pid();
    let took : i64 = nanoTime() - started;
    return 0;
}
```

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

`exit` binds the runtime's own departure straight from the `.axle`: a
compiled program already leaves through that symbol, and a shim in front of
it would be a second answer to what flushes and in what order. `gc` is a
pure-Axle no-op — Axle has no collector, so there is nothing for a shim to
call.

The property table is the one member of this group that stays native:
it is process-wide mutable state, and Axle has no module-level `mut`.

`now` and `nanoTime` are the runtime's `ffi/os_time.rs` seen from Axle — the
natives call `wall_clock_millis` / `monotonic_nanos` and hold no clock of
their own. One implementation for the question, and the platform lives in the
`sys` blocks `check_platform_cross.sh` compiles for every target it names.

`nanoTime` is therefore anchored where the platform anchors it (boot), not at
process start: only differences between two readings are meaningful, which is
what its contract says.

`sleep` is the runtime's `__axle_sleep`, and it is declared `@wait(parks)`: a
task parks on a timer its carrier settles (`wait::sleep_in_task`), so the other
tasks sharing the thread keep running through the pause. A plain frame whose
thread carries tasks runs that thread's loop until the deadline, and one with
nothing to run sleeps its thread (`ffi/os_sleep.rs`).

A non-positive duration is a no-op. Its suspend form is `__timer`
(`axle_timer_create`), which a machine awaits and `spawn sleep(ms)` becomes.

`__deadline(ms)` (`axle_deadline`) answers the instant `ms` from now, in the
runtime's own monotonic reading. The compiler calls it once for each
`await f.timeout(ms)`; its reserved name keeps it out of user code.

`osName`, `osArch` and the three separators are **pure Axle over
`target::os` / `target::arch`** — a `match` over the build's own target,
which the compiler substitutes while lowering, so the scrutinee is a literal
by the time any pass sees it and the backend keeps one arm.

There is no native shim behind them, and so no second place the answer to "which OS" is
decided. A `match` and not `@target(…)` because every arm typechecks on
every target; `@target` is for a declaration that could not.

`osVersion` is Axle over the `osVersionRaw()` seam, which asks the OS and
answers `""` when it will not say — `uname(2)`'s `release` field on unix,
`ntdll!RtlGetVersion` reached through `GetProcAddress` on Windows.

Neither runs a shell: reading a version string by spawning `uname -r` / `cmd /c ver`
costs a process, and reaching that through `std::process` costs every
compiled program a link edge into `std`.

`RtlGetVersion` and not `GetVersionExW` because the documented entry point answers the version the
binary's *manifest* claims, which for an unmanifested one is Windows 8
forever; `GetProcAddress` and not an import so no library joins the link line
of every Axle program to read a string. The fallback to `osName()` lives in
the Axle surface, so the substitution a caller sees is stated where a caller
reads.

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
| `setEnv(key, value)` / `unsetEnv(key)` | `(string, string) : void` / `(string) : void` | `IllegalStateException`, once a thread exists |
| `pid()` / `parentPid()` | `() : i64` | — |
| `abort()` (SIGABRT) | `() : void` | — |

`argc`, `hasEnv`, `pid` and `parentPid` are prelude entries, reachable bare
(`axle/prelude.toml`).

**Everything above is pure Axle except `setEnv` and `unsetEnv`.**

Argv, the environment and the working directory come from the runtime's
one-symbol-per-question seams (`axle_rt_arg_count` / `axle_rt_arg_at`,
`axle_rt_env_get` / `_is_set` / `_set` / `_unset`, `axle_rt_getcwd` and
`axle_rt_chdir`), bound
in `std/ffi/env`, `std/ffi/args` and `std/ffi/path`.

They are the runtime's and not libc's because Windows
keeps both argv and the environment as UTF-16 and only the wide entry points
read them without loss: libc's narrow view is the same table rendered through
the process code page, so a value holding anything outside it comes back
mangled.

`pid` and `abort` are `@link(symbol = …)` bindings to the C entry point. The id is
the one query whose *name* diverges — `getpid` on unix, `_getpid` on the
Windows CRT — so each is declared under `@target(os = …)` beside the one
function that calls it, which is also why it is not re-exported through
`std/ffi/libc`: a gated declaration cannot be reached through a
target-agnostic `use`.

`abort` has one spelling everywhere and lives in
`std/ffi/libc/proc` as `libcAbort`. Neither goes through `std::process`,
which is a link edge into `std` and pulls the panic hook and the backtrace
printer into every compiled program.

`parentPid()` answers `0` on Windows, and that is the honest answer rather
than a gap: the creating process's id lives in a structure only the snapshot
API walks, and that walk names a *reused* id as readily as a live one — a
parent that has exited leaves its number to somebody else.

The two that stay native, and why:

* **`setEnv` / `unsetEnv`** are declared `: void ! IllegalStateException`,
  and their contract is to *refuse* — not fail — once a thread exists. The
  refusal itself is the runtime's (`axle_runtime::process_env` owns the
  single-threaded window); the native only reports it — as an
  `IllegalStateException` naming the rule a caller can satisfy — so there is
  one latch and not two.

`chdir` is Axle over `axle_rt_chdir`, whose Windows arm calls `SetCurrentDirectoryW`.

It could not be a libc binding for the reason the environment could not — the narrow `_chdir`
renders its argument through the process code page, so a directory whose name carries anything
outside it addresses the wrong path or none.

The seam answers only whether the move happened, so the raise names what was asked rather than
inventing one of the three reasons (no such directory, not a directory, no permission) the platform
does not distinguish.

### `class ProcessBuilder`

| Method | Signature |
|---|---|
| `ProcessBuilder(command)` | `(string)` |
| `addArg(arg)` | `(string) : ProcessBuilder` |
| `setDirectory(dir)` | `(string) : ProcessBuilder` |
| `setEnv(key, value)` | `(string, string) : ProcessBuilder` |
| `inheritIO()` | `() : ProcessBuilder` |
| `start()` (handle 0 on spawn failure) | `() : Process ! IOException` |

The four setters are Axle bodies: each calls a private `void` native that edits
the builder (`__addArg`, `__setDirectory`, `__setEnv`, `__inheritIO`), then
`return self`. The build exports that verdict, so `let c = b.addArg(x);` makes
`c` a second name for `b`, and the builder is released once, at the exit of
whichever name owns it.

### `class Process : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `waitFor` (-1 on error) — `@wait(parks)`: the wait is handed off the carrier | `() : i32` | — |
| `exitValue` / `pid` | `() : i32` / `() : i64` | — |
| `isAlive` | `() : bool` | — |
| `destroy` | `() : void` | — |
| `getStdout` / `getStderr` | `() : string` | — |
| `close` (kills child if still running) | `() : void` | `IOException` |

`getStdout` and `getStderr` decode the captured bytes for Axle source and
never raise.

Two substitutions are lossy by design: a byte sequence that is
not UTF-8 becomes `U+FFFD`, and so does an interior NUL, which an Axle
`string` cannot carry across the C boundary. The bytes around either
substitution stay readable. Binary output belongs to a stream the caller
redirects, not to these accessors.

`destroy()` ends the child through a kill handle the process state keeps
apart from the child, so it reaches a child a `waitFor` is parked on (the wait
returns the killed status); a second `waitFor` waits for the first to record
the status and answers it.

On unix the handle names the pid only while it is
unreaped — the wait blocks in `waitid(WNOWAIT)` and reaps under the lock a
kill reads — and on Windows it is a share of the process handle.

`close()` is pure Axle delegating to `destroy()` — the two are the same act, and a second FFI symbol
for it would be a second place that could stop being true.

It releases the *resource* and never the registration: the handle stays valid afterwards so
`exitValue()` still answers, which is what makes the idempotence the `Closeable` contract promises
true rather than merely stated.

The registration is handed back by `__release`, stamped once by `drop_insertion` at the owning
scope's exit.

### The spawn seam

`ProcessBuilder.start()` reaches `posix_spawnp` on unix and `CreateProcessW`
on Windows — never `std::process::Command`, which would name
`std::sys::process` from this crate's object and so pull `std`'s codegen unit
into every compiled program.

The platform lives in `native/sys/subprocess/spawn/sys_unix.rs` and
`…/sys_windows.rs` and nowhere else, so `check_platform_cross.sh` holds the
line. What the portable half above them owns: what a stdio disposition means,
what an exit status is when the platform has no number for one (`-1`), and
the vocabulary a refusal is reported in.

**A death with no exit number reads `-1` on both platforms.** On unix that is
a signal death (`WIFEXITED` false).

On Windows a fault death carries an
NTSTATUS exception code with its top bit set (`0xC000_0005` for an access
violation), which as an `i32` would be a large negative number no program
produced. `exit_status` maps any code with that bit to `-1`, the same
"no exit number" answer.

A code with the bit clear keeps its value. A C
`exit(-1)` arrives as `0xFFFF_FFFF` and still reads `-1`; any other negative
exit status (`exit(-2)`) also has the bit set and collapses to `-1` too.

Four things the two halves do **not** share, and each is why the seam is
Rust rather than Axle:

* **Argument vectors.** Unix takes a NULL-terminated array of pointers;
  Windows takes one string it re-splits with the C runtime's rule, so the
  quoting has to be written by the caller and has to invert exactly. The two
  are not the same value in two spellings.
* **Environment.** Unix wants `NAME=VALUE` byte strings and the parent's
  `environ`; Windows wants a sorted, double-NUL-terminated UTF-16 block whose
  names compare case-insensitively — so `Path` and `PATH` are one variable
  there and two here.
* **Inheritance.** Unix marks a descriptor close-on-exec and hands the child
  its end through a `dup2` file action; Windows marks a *handle* inheritable,
  which reaches the child of any `CreateProcessW` made with
  `bInheritHandles`, so the parent's own end has the flag cleared immediately
  after the pipe is made.
* **C aggregates.** `posix_spawn_file_actions_t`, `STARTUPINFOW`,
  `PROCESS_INFORMATION` and `SECURITY_ATTRIBUTES` are structs passed by
  pointer whose size and field order are the platform's. Axle has no
  C-layout aggregate — `field_layout` permutes a struct's fields for density
  — no `sizeof` of a foreign type, and no array-of-pointer or UTF-16 buffer
  to marshal, so this half could not be written above the seam even with
  `@target(os = …)` splitting the declarations.

Both pipes are drained **together** and before the wait. A pipe holds a
bounded amount: a child that fills one blocks inside its own `write` and
never reaches its exit, so a wait that ran first would wait forever, and
reading stdout to the end while stderr fills deadlocks on whichever stream
the child favours.

## `std/sys/cli`

Minimal argv parser.

| fn | sig |
|---|---|
| `argParseFlag(name)` | `(string) : bool` |
| `argParseOption(name)` ("" if absent) | `(string) : string` |
| `argHasOption(name)` | `(string) : bool` |
| `argFirstPositional()` (-1 if none) | `() : i32` |

**Pure Axle**, over two `axle_rt_arg_*` shims.

Only the *split* of a command line into arguments diverges per OS — Windows hands a process one
UTF-16 string rather than a vector, and only `GetCommandLineW` reads it without loss — so that one
question is resolved in the runtime (`/proc/self/cmdline`, `_NSGetArgv`, or the runtime's own parser
over `GetCommandLineW`) and everything above it is Axle: the two spellings of a flag, the two
spellings of an option, the first-positional walk.

The vector is captured once, so a lookup is a walk over it rather than a syscall.

An argument is read whole, whatever its length: the scratch buffer doubles until
it fits, as `getEnv`'s does. The value after `--name=` is cut
with `std::text`'s byte-indexed `__txtSubstr`, not with the character-indexed
`substring`, which is what keeps these lookups non-throwing.

## `std/sys/env`

OS-standard dirs. XDG / Apple / Win conventions.

| fn | sig | throws |
|---|---|---|
| `homeDir()` / `tempDir()` / `configDir()` / `cacheDir()` / `dataDir()` | `() : string` | — |
| `currentExe()` | `() : string` | `IOException` |

**Pure Axle**, over the runtime's `axle_rt_env_get` and the `axle_rt_exe_path`
that `std/io/path` already binds. Every lookup is a read of the inherited
environment plus a string join; what varies per OS is *which* variables carry
the convention, and that is a value — `match target::os`, whose arms all
typecheck everywhere — rather than a declaration gated to one target.

The five directory lookups are **total** and answer `""` when the host names no convention: a caller
has no better default to offer than the convention itself.

A variable set to the *empty* string counts as unset throughout — it names no directory, so it must
not shadow the fallback behind it — and a value is read through `std/sys/process::getEnv`, which
grows its buffer up to `ENV_VALUE_MAX_BYTES`; past that the value reads as unset rather than cut,
because a cut path names a different directory.

`tempDir` is the environment order `GetTempPathW` itself consults (`TMP`, `TEMP`, `USERPROFILE`) or
`$TMPDIR` else `/tmp`, rather than a call into that entry point; unlike `GetTempPathW` it carries
**no trailing separator**.

`currentExe` is the one surface that keeps the four `PathRefusal` reasons apart, because it throws
and so has an exception to carry the reason in; `std/sys/sysinfo::exePath` folds all four onto `""`.

The separator is `std::sys::fileSeparator`, not a second copy of the same fact,
and the `i64 → ptr` decay goes through `std::text::addrAsPtr`, which is the one
site that owns it. The join is a concatenation rather than `Path::join`: `Path`
emits `/` on output whatever it was given, and these lookups answer in the
host's own spelling — which is what a caller hands straight back to the OS.

## `std/system/log`

Leveled stderr logger. Process-wide minimum level (AtomicI32 gate so below-threshold calls
short-circuit before formatting).

A line is composed whole — timestamp, level, message and terminator — and written in one `fwrite`
through `axle_runtime::diag::eprint_bytes`, so two threads logging at the same moment cannot
interleave inside a line and nothing is truncated.

The stamp is milliseconds since the epoch, not a calendar rendering: the raw figure still sorts
lexicographically, which is what a log reader wants of it.

Level is the `enum LogLevel as i32 { TRACE=0, DEBUG=10, INFO=20, WARN=30, ERROR=40 }`; `setLevel`,
`getLevel` and `isEnabled` are pure-Axle facades over the `i32` `extern "C" fn __…Raw` shims,
unwrapping the discriminant with `level as i32`.

`trace` through `error` bind their native directly and take the message as a `string`.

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

> `username()` is pure Axle over the inherited environment: it reads `$USER`, then `$LOGNAME`, then `$USERNAME` in turn (via `std/sys/process::getEnv`), returning `""` when none is set.

The whole module is **pure Axle**, including the two queries whose OS API diverges. Those are
`@target`-selected *declarations* rather than one body branching at run time: the Windows arm calls
an entry point no unix has and vice versa, so neither could typecheck against the other's world.

Each binds the symbol it needs beside the one function that calls it, because a `@target`-gated
declaration cannot be re-exported through a target-agnostic `use`.

> `cpuCount()` is `GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)` on Windows and `sysconf(_SC_NPROCESSORS_ONLN)` on unix — the logical processors the OS reports **online**, and deliberately not narrowed by the affinity mask or the cgroup quota. It therefore over-reports inside a container or under `taskset`: a pool sized from it holds more workers than there are cores, which is a scheduling cost and never a correctness one. Never below `1`. The `_SC_` number is per-kernel, so it is a `@target`-selected value rather than a shared constant.

> `hostname()` asks the kernel through `gethostname` on unix rather than reading `$HOSTNAME`, which most shells never export — an environment lookup answers `""` on most unix hosts and agrees with the kernel only by accident. On Windows it stays `%COMPUTERNAME%`: the narrow `GetComputerNameEx` renders the name through the process ANSI code page and the wide form returns UTF-16, which Axle cannot marshal, while the environment block is the same name already UTF-8 by the time the runtime's env shim hands it over. `""` still means "the host names none".

> `exePath()` is `Path::exe().toString()` — `std/io/path` already owns that query and folds the same refusals onto `""`, so there is one reader of `axle_rt_exe_path` per refusal policy rather than one per caller.

> `totalMemory()` / `availableMemory()` and `pageSize()` ask the OS nothing; `pageSize()` answers the conventional 4 KiB rather than raising.

Nothing in this module is cached, so every call is the syscall behind it —
deliberate for `hostname`, since a machine can be renamed under a long-lived
program. Code that polls one of these in a loop holds the answer itself.

> `totalMemory` / `availableMemory` raise `UnsupportedOperationException` rather than silently returning 0 (no platform-agnostic syscall path without a sysinfo crate dep).

## `std/sys/target`

The build's own target, as enums, for a `match` that must be exhaustive over every target a program can name.

| Enum | Variants |
|---|---|
| `TargetOs : i32` | `WINDOWS = 0`, `MACOS = 1`, `LINUX = 2` |
| `TargetArch : i32` | `X86_64 = 0`, `AARCH64 = 1` |

The compiler substitutes the build's own values while lowering `target::os` and `target::arch`, so a `match` over them keeps one arm. The `osName`, `osArch` and separator functions above are written that way.

## See also

- [`README.md`](README.md) — the stdlib surface index this module belongs to
- [`time.md`](time.md) — both clocks are built on `std/sys`'s `now` / `nanoTime`
- [`io.md`](io.md) — the file and process surface, which reaches the same
  `ffi/` seam
- [`../runtime/README.md`](../runtime/README.md) — the `axle_rt_*` shims behind
  the filesystem and metadata calls

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `totalMemory()` / `availableMemory()` | Raise `UnsupportedOperationException` on every platform. There is no platform-agnostic syscall path without a sysinfo dependency. | A native pair per platform in `native/sys/`, declared under `@target(os = …)` in `axle/sys/sysinfo.axle`. |
| `hostname()` on Windows | Reads `%COMPUTERNAME%`, not the kernel name. The wide name API returns UTF-16, which Axle cannot marshal yet. | A UTF-16 to string seam in the runtime, then `GetComputerNameExW` in `axle/sys/sysinfo.axle`. |
| `cpuCount()` in a container or under affinity | Reports the online logical processors, not the affinity mask or cgroup quota, so it over-reports in a container. A pool sized from it holds more workers than cores. | An affinity- and quota-aware count in the runtime's `host/cpu_count.rs`. |
