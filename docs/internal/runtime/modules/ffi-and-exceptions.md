# FFI, marshalling, and exception dispatch

**What.** The C-ABI boundary of the runtime: how a `string` and an exception cross it, and which shims serve the filesystem, the environment and the diagnostics.

**Why.** Foreign code knows nothing of Axle's layout, so every value that crosses is converted at the boundary, and an exception must not unwind into C.

**How to read it.** One section per seam, in the order of the table. Each section header names its files under `crates/4-runtime/axle_runtime/src/`.

| Section | Answers |
|---|---|
| `ffi/os_time.rs`, `os_sleep.rs`, `win32.rs` | the two clocks and the thread sleep |
| `ffi/os_env.rs`, `ffi/process_env/` | the environment, for the runtime's own knobs and for the language |
| `ffi/process_args/` | the command line |
| `ffi/ffi.rs`, `ffi/marshal/` | the scalar entry points, printf wrappers and the string layout |
| `ffi/fs_shims/` | the filesystem |
| `exception/` | the throw slot, dispatch and the terminal traps |
| `diag.rs`, `stackfmt.rs` | diagnostics that never allocate |

## `ffi/os_time.rs`, `ffi/os_sleep.rs` and `ffi/win32.rs` — the two clocks, the thread sleep, and the Windows calls they share

The clocks are `os_time.rs`; the sleep is `os_sleep.rs`. Both modules are `pub`,
split by the question each answers, and each carries its own `sys` blocks.
`os_sleep` imports `os_time`'s unit conversions and `os_time` imports nothing of
`os_sleep`, so the pair is a one-way edge.

Every caller takes a name from the module that defines it:

| Caller | Reaches |
|---|---|
| `__axle_sleep`, from a plain frame — the stdlib's sleep native goes through `__axle_sleep` itself | `os_sleep::sleep_millis` |
| the runtime's own callers — the coroutine scheduler's park, the carrier inbox's park (`inbox::park_on_inbox`), the offload wait, the thread teardown | `os_sleep::sleep_at_least`, `os_sleep::teardown` |

On Windows the sleep serves `sleep_at_least` from one high-resolution waitable
timer per thread, created on first use and closed by the thread's teardown, and
falls back to `Sleep` when the system has none.

`win32.rs` (`#[cfg(windows)]`, `pub(crate)`) holds what more than one Windows seam
names: `WaitForSingleObject`, `CloseHandle`, `GetStdHandle`, `WriteFile`, the
`INFINITE`, `STD_ERROR_HANDLE` and `WAIT_FAILED` constants, and
`write_stderr_unbuffered`, the stderr write the fault path's diagnostic takes.
Its importers are the thread seam (`concurrency/thread/os_sys_windows.rs`), the
sleep's timer (`os_sleep.rs`), the platform locks
(`concurrency/sync/platform/windows.rs`, which takes `INFINITE`), the
diagnostic primitives (`diag.rs`), the profiler's stop event
(`profile/stop_event.rs`) and the filesystem seam
(`ffi/fs_shims/sys_windows/ffi.rs`, which re-exports `CloseHandle` beside the
calls only it makes); a call only one seam makes stays in that seam's own
`extern` block.

A timer wait the platform refuses (`WAIT_FAILED`) is not taken for a finished
sleep: the sleep falls back to `Sleep` for the requested time.

Three questions `std::time::SystemTime`, `std::time::Instant` and `std::thread::sleep` also answer, taken from the OS instead.

Not for speed: the object holding this crate's `extern "C"` entry points names what it calls, so an undefined `std` symbol there is followed by the linker in **every** program — including one whose `main` is `return 0`, which then pays for a clock it never reads, and no byte moves until the last such edge is gone.

`Duration` stays: it is `core`'s, pure arithmetic over two integers, and names no symbol the linker has to find.

| Answer | Platform call | Failure answer |
|---|---|---|
| `wall_clock_millis` — epoch milliseconds | `clock_gettime(CLOCK_REALTIME)` / `GetSystemTimeAsFileTime` | `0`, the epoch |
| `Monotonic::now` — a reading of the monotonic clock | `clock_gettime(CLOCK_MONOTONIC)` / `QueryPerformanceCounter` scaled by `QueryPerformanceFrequency` | `Monotonic::UNREADABLE`, the far future |
| `monotonic_nanos` — the same reading clamped into `i64` | as above | `i64::MAX`, the same direction |
| `sleep_millis` / `sleep_at_least` — block the caller | `nanosleep`, resuming on `EINTR` with the reported remainder, / `Sleep` | a non-positive duration is a no-op |

**This module is the whole of the answer, on both surfaces.** `__axle_now` / `__axle_sleep` are its C-ABI entry points; the stdlib's `std::sys::now` and `nanoTime` natives call `os_time::wall_clock_millis` and `os_time::monotonic_nanos` directly, and its `sleep` native calls `__axle_sleep`.

One implementation, one platform seam — and the seam is the guarded one, since `check_platform_cross.sh` compiles this crate for both targets. A second clock inside `axle_stdlib` would be a second thing to keep right and a second origin for `nanoTime` to be anchored at.

`__axle_now` has no Axle caller of its own; `__axle_sleep` is what the stdlib's
`sleep` (`axle/sys/sys.axle`) reaches, and the terminal demos under `examples/` bind it with
`@link(symbol = "__axle_sleep")` for their frame pacing. The pair is kept whole:
they are the same seam at the same ABI.

**A sleep from a task parks the task, not the carrier.** `__axle_sleep` with a
positive delay takes one of three routes by where it is called:

| Caller | Route |
|---|---|
| a task's stack | awaits a timer (`wait::sleep_in_task`, the one task-side sleep), so the carrier keeps running the tasks it shares |
| a plain frame whose thread carries tasks (a carrier, or a thread holding rows its loop can advance) | runs that loop until the deadline (`carrier::drive_until`), since the tasks it would hold may be what it waits for |
| a plain frame with nothing to run | blocks the thread on `os_sleep::sleep_millis` |

A non-positive delay is a no-op on all three. A sleep therefore parks the calling frame,
which is why the stdlib's `sleep` is declared `@wait(parks)`.

All of them are **total**, because their callers are `extern "C"` entry points
and event-loop steps with no error channel, where a failure would have to become
a panic crossing the C-ABI boundary (CONV-023). The platform lives in the two
`sys` blocks and nowhere else, the shape `os_thread` and `io_poller`'s
raw-handle trio already follow, so `check_platform_cross.sh` holds the line.

**`Monotonic`** is an eight-byte `Copy` reading in nanoseconds from an origin the platform picks and never restates.

Only differences between two readings mean anything, which is what the event loop asks of it — order two deadlines, park until the nearest, decide whether one has passed — and the unspecified origin is also why it is the right clock for that job: the wall clock jumps when the machine is re-synchronised, and a deadline that moved backwards with it would fire late by however far the correction went.

It is the `BTreeMap` key of `task_table`'s deadline index, so it carries `Ord`.

Two directions the type states rather than assumes:

- **A refused clock answers the far future, not zero.** These readings are
  compared against deadlines. Zero would put every deadline forever ahead and
  hang the event loop; the maximum puts every deadline already behind, so the
  loop spins where it would have slept — wasteful, and still answering.
- **Deadline arithmetic saturates, never wraps.** The delay reaches
  `saturating_add_millis` straight from user code (`Timer.after(hugeValue)`,
  `.timeout(hugeValue)`), and a wrap would land the deadline in the *past* and resolve at
  once the timer the program asked to be effectively never.

`sleep_at_least` rounds a sub-millisecond wait **up**: the platform sleep is
millisecond-granular, and rounding down would turn the scheduler's short idle
park into a busy loop. Its test lives in `os_sleep.rs`, beside the function.

## `ffi/os_env.rs` — environment-variable lookup

The same argument as `os_time`, applied to `std::env::var` / `var_os`: one seam
for the whole crate rather than a lookup beside each caller, so the platform
split has one place to be right (`getenv` on unix, `GetEnvironmentVariableW` on
Windows).

What each `std` entry point costs is not its panic but its **link edge**: the object holding the runtime's `extern "C"` entry points names it as an undefined symbol, so the linker pulls `std`'s codegen unit into every program, and with it the panic hook, the backtrace printer and the symbol demangler.

Removing all but the last such edge buys nothing — that one still drags the unit — which is why each of them is worth a seam of its own. A second copy of this seam would be a second place for the platform split to drift.

Entry is an **ASCII** variable name, always a `const` of the reader's own module,
so the restriction is on names that do not exist rather than on a caller's data.
Both queries are total; neither allocates, and the value lands in a
caller-owned buffer.

The **W** entry point and not `getenv` on Windows, and the distinction is
load-bearing: the C runtime keeps its own copy of the environment, taken at
startup and updated only through `_putenv`, so a variable set through the Win32
API after the process began — which is what every Rust caller does — is
invisible to it. Reading the process environment block reads the same table the
setter wrote.

Two answers, because they are not the same question:

- `is_set` is exact on both platforms, including for a variable set to the empty
  string. On Windows that costs a `GetLastError` check, since the API reports an
  empty value and a missing variable with the same zero. The last-error slot is
  cleared with `SetLastError(0)` before the `GetEnvironmentVariableW`, because
  nothing obliges a Win32 call to *set* the code on a path it considers
  successful: without the clear, a stale `ERROR_ENVVAR_NOT_FOUND` from any
  earlier call on the thread makes a variable set to the empty string read as
  absent.
- `read_ascii` copies the value into a caller-owned buffer and reports it only
  when every byte is ASCII; a non-ASCII or over-long value reads back as `None`,
  the same answer as "unset". The collapse is what keeps the Windows half free
  of a character-set conversion, and it is conservative against *acting on a
  value nobody meant* — it forfeits telling a mis-set variable from an unset
  one, a distinction this runtime offers for neither.

Both queries are private to `os_env`.

The only way in is a cache type the reader declares as a `static` of its own — `Cached` for an answer that fits a word (`is_set`, or `decoded` with the reader's parser), `CachedText<T>` for one that is a value (`fill` once, `with_cached` to read it back) — so a reader cannot be written that re-queries the environment: the door it would need is not open.

`axle_internal_lint` `env-read-is-not-primed` holds the two halves of that shape (the seam offers no bare read; a cache is built in a `static` and nowhere else — not a local, a field, a `const`, nor a `thread_local!`, whose cache is empty again on every new thread).

It also holds the call sites: a third caller elsewhere in the runtime would read the environment at some unpredictable later point, from whichever thread got there first, and nothing in the seam could tell.

**When the environment is read, and why only then.** Both queries run before the process has a second thread, and never again. `getenv` and the unix `environ` walk hand back a pointer *into* the environment table; `setenv` / `putenv` / `unsetenv` free the string they replace and may reallocate the table itself.

`std::env::set_var` takes an internal lock for exactly that reason, and this seam joins no lock — nor could it, since the writer is `libc`'s and takes none either. A read racing a write is a use-after-free.

So the race is removed rather than guarded: `os_thread::spawn` forces every reader to its cached answer before it creates a thread, so every query in the process happens while there is exactly one.

Callers: `host/llc.rs` (`AXLE_LLC_BYTES`), `host/cpu_count.rs` (the carrier
pool's size override), `exception/verbose.rs` (`AXLE_VERBOSE`) and
`profile/dump.rs` (the profile's destination). Each names its variable from
`axle_common::abi::runtime_env`, where whatever sets it names it too.

## `ffi/process_env/` — the environment as the *language* exposes it

The second environment seam, and the split is deliberate. `os_env` above serves the runtime's **own** tuning knobs: names it declares itself, ASCII, bounded, read before a second thread exists. `std/sys/process`'s `getEnv` / `setEnv` fit none of that — the name is the user's, the value is unbounded, the call happens whenever the program says so, and there is a **writer**.

Routing them through `os_env` would not widen that seam; it would void the precondition `axle_internal_lint` `env-read-is-not-primed` exists to keep.

`mod.rs` holds the policy and the two platform seams; `abi.rs` holds the four
`extern "C"` entry points `std/env` and `std/sys/process` bind to —
`axle_rt_env_get` (out-buffer pair, byte length or a negative code),
`axle_rt_env_is_set` (exact, including for a variable set to the empty string),
`axle_rt_env_set` and `axle_rt_env_unset` (`0`, or a refusal code).

**Why a Rust seam rather than an Axle `@link(symbol = …)` on `getenv`.** Windows keeps its environment as UTF-16 and only the **W** entry points read it without loss: the narrow view libc offers is that same table rendered through the process ANSI code page, so a value holding any character outside it comes back mangled — a home directory under an accented user name, most commonly.

Axle has no UTF-16 marshalling, so an `LPWSTR`-shaped API cannot be bound from `.axle`. Everything above the four symbols — which variable carries which convention, the empty-is-unset rule, the joins — is Axle.

**What makes an unlocked read sound is the write latch, not a mutex.** `getenv`
hands back a pointer *into* the environment table, and `setenv` frees the string
it replaces; neither side takes a lock the other could join, so a read racing a
write is a silent use-after-free. Three answers were available:

| Answer | What it buys | What it costs |
|---|---|---|
| A mutex around this module | serialises *this crate's* reader against *this crate's* writer | a lock on every lookup, and it still leaves a `setenv` from linked C code unguarded — the hazard it appears to close |
| A snapshot taken at startup | removes the race by answering from a copy | *diverges* from the OS (a variable a linked library sets is invisible) — a new wrong answer in place of a rare crash — and still needs a lock for the writer's overlay |
| **Refusing the write once a thread exists** | the write window is single-threaded by construction, so no reader can hold a freed pointer | a program cannot set a variable after spawning; it is told so rather than corrupting a reader |

The third is what ships: `set` / `unset` answer `WriteRefused::ThreadsExist` once `spawn_latch::threads_spawned()` reports a thread was created. It is the same property `os_env` obtains by priming, stated as a refusal instead of as a call-site rule — which is why it can serve an arbitrary caller where `os_env` cannot.

**Which way it runs**: conservative against this language's reader racing this language's writer, which it closes completely; it does *not* guard a `setenv` issued by foreign C code on another thread, and nothing in the process could short of never reading the environment.

A name or value carrying a NUL is refused (`WriteRefused::EmbeddedNul`) rather
than cut at it — a cut would write a *different* variable, or a different value.

## `ffi/process_args/` — the command line

`std::env::args` is a link edge like the rest, so the command line is taken from
the platform. `abi.rs` holds the two entry points `std/cli` and
`std/sys/process` bind to — `axle_rt_arg_count` and `axle_rt_arg_at`
(out-buffer pair, byte length or a negative code).

The command line is captured once and **leaked**. That lets `all()` hand out a
`&'static [String]` instead of a clone per call, and the vector lives as long
as the process either way.

POSIX defines no way to mutate `argv` after start, so a captured answer is
observationally a live one.

| Seam | Source |
|---|---|
| Linux / Android | `/proc/self/cmdline`, read through libc and split on NUL |
| macOS | `_NSGetArgc` / `_NSGetArgv`, libSystem entry points every process links |
| Other unix | nothing — an empty command line, the same refusal `fs_shims::current_exe` makes rather than guessing from `argv[0]` |
| Windows | `GetCommandLineW`, split here |

Windows hands a process one string, not a vector, so the split is the seam's own. It follows the rules `CommandLineToArgvW` is specified by and does not **call** it: that entry point lives in `shell32`, and naming it from the object every compiled program links would put a `shell32` import in each of their import tables.

`argv[0]` is parsed by its own rules — up to the first separator, or to the closing quote when the line opens with one, with **no** backslash escaping — which is exactly where an installed path ending in a backslash before the closing quote would otherwise be mangled.

An argument that is not well-formed is dropped rather than replaced, on both platforms: a mangled argument still matches a flag name and could be acted on, where an absent one is simply not found.

## `ffi/ffi.rs`, `ffi/marshal/` — the C calling convention and string layout

C calling convention helpers and type conversion:

| Component | Role |
|---|---|
| `stdio_streams.rs`: `axle_libc_std{out,err,in}` | Standard stream access across platforms; `printf.rs` re-exports them so the engine and `diag` keep one path |
| `axle_printf_*` / `axle_eprintf_*` | Typed one-argument printf wrappers, stdout and stderr, mirrored entry for entry (`_0` / `_s` / `_d` / `_ld` / `_lu` / `_f`); the lowering target of the `print` / `println` / `eprint` / `eprintln` builtins |
| `AxleString` / `AxleException` | Type conversion for FFI boundary |
| `__axle_exit` / `__axle_stats_exit` / `__axle_now` / `__axle_sleep` | The four scalar entry points every program can reach, all through libc or the OS — the clock pair is one line each over `ffi/os_time.rs`, which the stdlib's `std::sys` clocks also call |

The printf wrappers exist because `@link(symbol = …)` cannot bind the C variadic
`printf` from Axle: one extern per declared signature, and LLVM auto-renames
duplicates of the same C symbol so the linker loses them. Each wrapper is a
one-liner over libc with a fixed argument shape, and the family is what makes
the variadic boundary well-defined — see
[`../console.md`](../console.md).

### String layout

Every runtime-produced string goes through `marshal::alloc_string`, which writes the length-prefixed `[ i64 len | bytes | NUL ]` format.

| Operation | Via | Complexity |
|---|---|---|
| Get byte length | `marshal::string_len::axle_string_byte_len` | O(1) header read |
| Get byte at index | `marshal::byte_at::axle_string_byte_at` | Bounds-checked |
| Get char count | `marshal::char_count::axle_string_char_count_prefix` | UTF-8 scan from header |
| Copy | `marshal::string_clone::axle_string_clone` | Allocates |
| Concatenate | `marshal::string_concat::axle_string_concat_n` | One allocation for all parts |
| Free | `axle_string_free(ptr)` — the data pointer; the function subtracts the header itself | Returns the buffer to the string-buffer recycler (`axle_string_pool_free`), never libc `free`; a static-literal buffer (`STATIC_LEN_TAG` set) is left alone |

See the "String representation" section of
[`../../codegen/types/type-mapping.md`](../../codegen/types/type-mapping.md).

The standalone leaves (`string_free`, `string_len`, `byte_at`) re-state the
header size and the static-literal tag because each compiles alone into an IR
leaf; `marshal/mod.rs` ties every copy to `axle_common::limits` with `const`
assertions. The leaf that cannot name `crate::string_cache` declares the
recycler's release by C symbol, and `ffi/contract_tests.rs` pins that spelling to
`axle_common::abi::symbol::STRING_POOL_FREE`.

**Debug mirror of a raise.** In builds with debug assertions, `marshal::raise`
also records the `(class, message)` pair for `AxleException::last_raised`. The
slot is two fixed-capacity stack buffers with no drop glue: a raise allocates
nothing in either profile and the thread-local registers no teardown callback.
A class or message past the buffer is cut in the mirror only; the throw carries
it whole.

## Shared spellings and codes

The `axle_rt_*` entries (`ffi/fs_shims`, `ffi/process_env`, `ffi/process_args`), the `axle_libc_std*` accessors and the `axle_reactor_*` entries are `#[no_mangle]` or `extern` declarations that cannot take their name from a constant.

Each spelling lives once in `axle_common::abi::{runtime_ffi_symbol, reactor_symbol}`, together with the numeric codes the `.axle` half mirrors (`ENV_UNSET`, `PATH_*`, `OPEN_*`, the write refusals, `ARG_*`, the reactor's watch verdicts). Three tests hold the other copies to it:

| Test | Holds |
|---|---|
| `axle_reactor` `lib.rs` tests | every exported entry is spelled as its constant, and the verdicts equal `WATCHING` / `UNWATCHED` |
| `ffi/contract_tests.rs` | the runtime's definitions, the runtime modules of `crates/5-stdlib/axle_stdlib/axle/ffi/`, `console.axle`, `io.axle` and `io_poller`'s `extern` block name exactly the shared set, and every numeric code those modules spell equals the Rust constant |
| the per-module `test_*_codes_are_the_abi` | the constants themselves, as literals, so a renumbering in `axle_common` goes red |

## `ffi/fs_shims/` — filesystem

Cross-platform filesystem shims behind the pure-Axle `Path` (`std/io/path`),
built on raw syscalls: `std::fs`, `std::path::Path` and
`std::env::{current_dir, current_exe}` are link edges every compiled program
follows.

| Symbol | Returns | Notes |
|---|---|---|
| `axle_rt_path_kind` | 0/1/2 (nothing/file/dir) | Symlinks followed; sockets and devices report 0 |
| `axle_rt_path_mtime_ms` | Epoch ms or −1 | Symlinks followed; a pre-epoch stamp clamps to 0 |
| `axle_rt_chdir` | 0 or non-zero | Wide entry point on Windows: the narrow one renders the name through the ANSI code page |
| `axle_rt_mkdir` / `axle_rt_mkdirs` | Status | `mkdir` fails on an existing directory, `mkdirs` tolerates one |
| `axle_rt_remove_recursive` | 0 (success) or non-zero | Recursive delete; a missing *top-level* path is a failure, a child that vanished mid-walk is not |
| `axle_rt_getcwd` / `axle_rt_exe_path` | Bytes written or a `PathRefusal` code | Out-buffer pair, no NUL |
| `axle_rt_file_open(path, mode)` | A `FILE*`, or null | Binary mode, `mode` an `OpenMode` code (`rb`, `wb`, `ab`, `r+b`, `w+b`); a directory is refused in read mode too, and an unknown code refuses rather than picking a mode |

Paths cross the boundary as NUL-terminated `i8*`. Bound Axle-side exactly once in `crates/5-stdlib/axle_stdlib/axle/ffi/path.axle`.

**The layers.** `path.rs` is the conversion seam — every path becomes one bounded, NUL-terminated `CPath` on entry, extended and cut back in place so the recursive remove walks a tree with a single buffer. `abi.rs` holds the nine entry points; `tree.rs` the portable policy they delegate to (the ancestor walk of `mkdirs`, the classification and depth bound of the remove).

`sys_unix/` and `sys_windows/` hold the platform calls **and nothing else**, the shape `os_time` / `os_env` already follow, so `check_platform_cross.sh` can hold the line.

The separator policy lives there too — `SEPARATOR`, what a child path is built with, and `is_separator`, what is read back as one — because it is a platform fact and a `cfg!` in the portable layer is the same fact stated in a second place. `push` uses both, and a seam whose two answers disagreed would append a second separator to a path that already ended in one.

Neither `sys` block reads an errno slot: every failure comes off the call's own
return value.

| Seam function | unix | Windows |
|---|---|---|
| `kind` / `mtime_millis` (follow links) | `stat` | `GetFileAttributesExW`, then `CreateFileW` + `GetFileInformationByHandle` on a reparse point |
| `link_kind` (do not follow) | `lstat` | `GetFileAttributesExW` + `FILE_ATTRIBUTE_REPARSE_POINT` |
| `create_dir` | `mkdir` | `CreateDirectoryW` |
| `remove_entry` / `remove_empty_dir` | `unlink` / `rmdir` | `DeleteFileW` / `RemoveDirectoryW` |
| `read_dir` | `opendir` / `readdir` / `closedir` | `FindFirstFileW` / `FindNextFileW` / `FindClose` |
| `current_dir` / `current_exe` | `getcwd` / `readlink("/proc/self/exe")`, then `_NSGetExecutablePath` | `GetCurrentDirectoryW` / `GetModuleFileNameW` |

**Refusals**, each a reported failure rather than a best-effort
continuation:

- **A path query that answers nothing says which refusal it was.**
  `axle_rt_getcwd` and `axle_rt_exe_path` return a byte length, or one of four
  negative codes (`PathRefusal`): `-1` the platform declined or the request was
  malformed, `-2` the path is not representable as UTF-8 (Windows only — NTFS
  permits an unpaired surrogate), `-3` it is past this runtime's path bound,
  `-4` it did not fit the buffer *the caller* supplied. Two of the four are
  actionable by the caller who reads them, which is why they are distinct
  codes rather than one `-1`. The values are
  an ABI, pinned by `test_path_refusal_codes_are_the_abi` and written once on
  the Axle side beside the two declarations in `std::ffi::path`.
- **A path past `MAX_PATH_BYTES` is refused, never truncated.** A cut path
  names a different file, and the operations here include removal. The same
  rule governs the out-buffer pair and the Windows UTF-8 ↔ UTF-16 conversion,
  which refuses non-UTF-8 input and unpaired-surrogate output rather than
  substituting `U+FFFD`.
- **A symlink is removed, never followed — and that holds against a tree
  changing under the walk.** The descent is addressed by an open directory
  rather than by a path, so deciding what an entry is and acting on it are one
  resolution. On unix a directory is opened `O_DIRECTORY | O_NOFOLLOW` — which
  refuses a link and a non-directory in the same call that opens it — and every
  question about a child is asked of that descriptor (`fstatat`, `unlinkat`,
  `openat`). On Windows there is no `openat`, so a child is still named by
  path; what makes that safe is that the parent is **held**: the handle is
  opened with `FILE_FLAG_OPEN_REPARSE_POINT` (so a link opens as the link) and
  without `FILE_SHARE_DELETE` (so nothing can rename or delete the directory
  while the walk is inside it), and the path therefore keeps naming the same
  children. A Windows junction or directory symlink goes through
  `RemoveDirectoryW`, which deletes the link.

  A path-addressed walk — classify with `lstat`, then open with `opendir`,
  which follows — would let a writer in the tree put a link where a real
  subdirectory had just been classified and have its target enumerated and
  unlinked. What closes it is the absence of a second resolution, and that is
  not observable end-to-end: a test would have to win a sub-microsecond window,
  and one written to try passes against the path-addressed walk too. The
  guards are therefore on the mechanism:
  `test_a_directory_symlink_is_refused_by_the_descent_and_removed_as_a_link`
  and `test_a_child_name_the_descent_cannot_address_is_refused`.
- **The descent stops at `MAX_REMOVE_DEPTH`**, reporting failure. What was
  already removed stays removed: the failure means "this tree is not gone", not
  "nothing happened". On unix the bound is on nesting alone — a descriptor
  descent builds no concatenated path, so `MAX_PATH_BYTES` does not bound the
  depth reachable under the named root. On Windows it still does, because a
  child is named by path there.
- **A directory entry whose name reaches the buffer without a terminator is
  skipped, never cut.** The entry then survives, so its parent's `rmdir`
  refuses and the removal reports failure — where acting on a cut name would
  have unlinked whichever sibling it happened to spell.

The walk's verdict is three-valued (`Removed::{Yes, Nothing, No}`) rather than a
`bool`, because "there was nothing there" is a **failure** for the path the
caller named and the **goal state** for a child, and one boolean cannot be both.
Collapsing them would make an entry another process removed between the listing
and the recursive call fail its parent's walk — which would then skip the
parent's own `rmdir` and report a tree it had successfully emptied as one it
could not.

Two failure directions are worth naming because they run the safe way by
construction. A `readdir` that *breaks* mid-listing is indistinguishable from
one that ended, and a Windows entry name that will not render as UTF-8 is
skipped; in both cases the directory still holds an entry, so its `rmdir` /
`RemoveDirectoryW` refuses and the removal reports failure. A partial listing
cannot make a removal claim success.

`current_exe` on unix has two sources, tried in order, because the unixes
disagree about where the answer lives: the `procfs` link, then Darwin's
`_NSGetExecutablePath`. A platform answering through neither reports
"unavailable" rather than falling back on a caller-controlled `argv[0]`.

## `exception/` — class-table dispatch

Class-table dispatch infrastructure. An exception never unwinds through C. The
runtime arms it in the calling thread's slot, returns a sentinel, and the
compiled caller polls the slot right after the call:

```text
 runtime entry (extern "C")         compiled Axle caller
 --------------------------         --------------------
 failure found
   raise(class, message) ──► slot armed
   return sentinel      ──────────► call returns
                                    poll: axle_has_exception()?
                                      yes ─► catch clause, or leave the frame
                                      no  ─► continue with the value
```

| Symbol | Role |
|---|---|
| `__axle_throw` | Arms the thread's slot with an exception object and its class id (`slot.rs`) |
| `axle_has_exception` / `axle_take_exception` / `axle_current_exception_class_id` | The post-call poll and the read-and-clear of the slot (`slot.rs`) |
| `axle_native_throw` | Raise by class *name*: the registry resolves the id, so a class minted in another module keeps its identity (`native_throw.rs`) |
| `axle_register_exception_classes` | Codegen's startup call: the program's class names and ids, one table (`registry.rs`); `axle_register_exception_class` is the one-row form for Rust callers |
| `axle_raise_timeout` | The raise of a `.timeout()` whose deadline passed (`native_throw.rs`) |
| `axle_exception_free` | Release of a caught exception object at the end of a catch handler (`free.rs`) |
| `axle_unhandled_exception` | An exception reached `main` uncaught: report it, free the object, `axle_arena_free_all`, exit 1 |

**Trap helpers** (codegen-emitted, exit instead of unwind):

| Helper | Emitted for | Argument | Role |
|---|---|---|---|
| `axle_panic_msg(msg)` | Size/overflow/divide-by-zero guards | Static NUL-terminated string | Print message and exit(1) |
| `axle_panic_oob(index, len)` | Array bounds guards | Index and length | Print `index {index} out of bounds for length {len}` and exit(1) |
| `axle_panic_narrow(value, lo, hi, unsigned)` | `narrowChecked<T>(x)` when `x` is not a value `T` holds | The value, the target's window, and a reading word (bit 0 the value, bit 1 the window) saying which operands are unsigned | Print `cannot narrow {value} — the target holds {lo}..={hi}` and exit(1) |

All four terminal paths (`axle_unhandled_exception` and the three traps) leave
through **libc's `exit`**, not `std::process::exit`, for the reason
`ffi/ffi.rs`'s own entry points give: the Rust one is reachable from the panic
printer, so naming it is a link edge every compiled program follows — including
one that never traps. Every write through `axle_printf_*` has already flushed,
so nothing is lost by leaving through libc.

`exception/stash.rs` holds `StashedException`, the raise captured off one context's slot and carried to the context that consumes it — a machine's completion to its awaiter, a task's end to its carrier, a worker's end to its joiner, a borrowed task's result to its owner.

It lives with the slot it is captured from and re-stashed onto, so the layers that carry it (the task block, the coroutine engine, a carrier's inbox) name the exception runtime and not one another. Built by the capture, which leaves the throwing slot empty; consumed exactly once, by `restash` or `discard`.

`exception/verbose.rs` holds the `AXLE_VERBOSE` gate the throw diagnostics
read: one `os_env::Cached::is_set` lookup, held in an atomic so the per-throw path is
a relaxed load. An atomic and not a `OnceLock`, because `std`'s once-cell
reaches the futex `Once` — another edge of the same kind — and nothing is lost:
two threads racing both read the same environment and store the same answer.

## `Object`, `Exception` and `Console` have no native shim

The root types of `axle/lang.axle` are plain data: `Object` is a handle, `Exception` a message field the unwinder reads by offset. `Console` has no native module either — its `static fn`s lower to libc (`puts` / `fputs` / `fflush`) directly.

The typed print path is separate: the `print` / `println` / `eprint` / `eprintln` builtins lower onto the `axle_printf_*` / `axle_eprintf_*` families in `ffi/printf.rs` ([`../console.md`](../console.md)).

## `diag.rs` — diagnostics at the C-ABI boundary

Shared runtime-diagnostic primitives for `extern "C"` entry points: `diag_eprint` (a best-effort stderr write that never panics or unwinds across the C-ABI boundary) and `abort_with_diag` (that write followed by an unconditional `libc::abort`) — the shape for an unrecoverable failure reached off a C-ABI entry point (CONV-023).

`abort_with_diag` writes `RUNTIME_LINE_PREFIX` (`axle: `) ahead of the line itself, so a caller passes the sentence alone. The prefix is what tells the runtime's own stop apart from whatever the program printed before it, and it is spelled once so that every abort reads the same way — a sentence carrying its own prefix is a second spelling waiting to happen.

The rule covers every line the runtime writes on its own account: `abort_from_fault`, the fault handler's variant, prepends it too (composed on the stack like the rest, so the fault path still allocates nothing), and `report` is the same prefixed line without the stop — the uncaught-exception report, the `axle_panic_*` traps, and the throw paths' registry-miss and `AXLE_VERBOSE` narration.

`diag_eprint` alone adds nothing: its callers are the `--alloc-stats` report lines, which a harness parses under their own `axle-alloc-stats:` prefix.

It is also the crate's **one** writer to stderr: `eprint_bytes` is `pub`, and `axle_stdlib`'s leveled logger takes it in place of `std::io::stderr()` — std's handle is reached through a thread-local with a destructor the linker keeps as a root into the panic printer.

`eprint_bytes` writes the bytes **as given**: no bound, no terminator, no formatting, so a caller composing its own line loses nothing. The bounded, marked truncation is `diag_eprint`'s, not the writer's.

**Nothing on this path allocates**, and that is a link-time property.

A diagnostic that builds a `String` names the allocator; the allocator's module carries a thread-local whose destructor the linker keeps as a root; that root reaches `std`'s panic hook, its backtrace printer and the demangler — in every binary, because the edge is followed at link time whether or not the diagnostic is ever written.

`diag_eprint` formats into a fixed stack buffer (`DIAG_LINE_BYTES`) through `core::fmt::Write`, truncating on a character boundary and marking the cut, so the chain ends at `core::fmt`.

The second reason is the one the module was written for. This is the path an
unrecoverable failure takes, and a report that needs the heap may not be
deliverable when it is most needed.

## `stackfmt.rs` — the crate's alternative to `format!`

The sink `diag.rs` was built on, lifted out so the other composers share it.
`format!` names `alloc::fmt::format::format_inner`, an undefined symbol in the
object holding this crate's `extern "C"` entry points, and the linker follows it
into `alloc` and `std` in every program — a runtime guard cannot help, because
the edge is followed whether or not the call is reached.

`StackStr<N>` is a `core::fmt::Write` sink over an `N`-byte stack array. It never fails and never allocates: past `N` it drops what does not fit, cutting on a character boundary so the kept prefix is still text, and reports the cut through `truncated()`.

`mark_truncated(marker)` stamps the marker **over** the tail rather than after it — a sink that dropped bytes is by definition full, so an appended marker would itself be dropped and the clipped text would read as complete.

The bound belongs to the caller, in a named constant beside the call: it is what
that caller is willing to put on a frame. The three are `DIAG_LINE_BYTES`
(one diagnostic line), `RAISED_MESSAGE_BYTES` (an exception message this crate
composes rather than passes through — `file_not_found`'s path, and the clipped
form of a message carrying an interior NUL) and `WORKER_NAME_BYTES` (an offload
worker's thread name).

## Limits

- **A panic must never unwind across the C-ABI boundary.** That is why the
  unrecoverable shape is `abort_with_diag` (write, then libc's `abort` through
  `halt::abort`) rather than a `panic!` — CONV-023.
- **Paths cross as NUL-terminated `i8*`.** A path containing an interior NUL is
  truncated at it, and no shim reports that as an error.
- **A path longer than `MAX_PATH_BYTES` is refused**, and so is a Windows path
  that is not valid UTF-8. Both surface as the entry point's ordinary failure
  sentinel, which `Path` turns into an `IOException`.
- **The out-buffer pair reports length, not content.** `axle_rt_getcwd` /
  `axle_rt_exe_path` return the byte length written or a negative `PathRefusal`
  code, and write no NUL; the caller sizes the buffer.

## See also

- [`../README.md`](../README.md) — the runtime index and linkage shape
- [`memory.md`](memory.md) — `string_cache`, the allocator behind every string buffer
- [`concurrency.md`](concurrency.md) — threads, tasks, the event loop
- [`../lang.md`](../lang.md) — the `Object` / `Exception` / `Closeable` root types
- [`../../codegen/types/type-mapping.md`](../../codegen/types/type-mapping.md) — the string representation

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Non-ASCII or over-long environment values through `os_env` | Read back as unset, deliberately. | A UTF-16 read on Windows once Axle has the marshalling for it (`ffi/process_env/` already reads W). |
| Writes to the environment after a thread exists | Refused with `WriteRefused::ThreadsExist`. A `setenv` issued by foreign C code on another thread is not guarded. | A process-wide lock shared with the foreign code, which the runtime cannot impose. |
