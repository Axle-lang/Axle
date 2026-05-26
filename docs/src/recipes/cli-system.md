# CLI tools and system access

Build a command-line tool — read args and env, find user config
paths, run child processes, log output. The bricks live in
`std/system` (a multi-module package).

## Command-line arguments

```axle
use std::system::process;

fn main() : i32 throws IndexOutOfBoundsException {
    let n : i32 = process::argc();
    let prog : string = process::programName();

    let i : i32 = 0;
    while (i < n) {
        let a : string = process::argAt(i);
        // … inspect a …
        i = i + 1;
    }
    return 0;
}
```

- `argc()` — count of arguments **including** the program name at
  index 0.
- `argAt(i)` — the i-th arg ; throws `IndexOutOfBoundsException`
  on out-of-range.
- `programName()` — same as `argAt(0)`, exposed separately for
  clarity.

### Flag and option parsing

`std/system/cli` ships small helpers for ad-hoc CLI parsing :

```axle
use std::system::cli;

fn main() : i32 {
    if (cli::argParseFlag("--verbose")) {
        // -v / --verbose mode
    }
    if (cli::argHasOption("--input")) {
        let path : string = cli::argParseOption("--input");
        // …
    }
    let firstPos : i32 = cli::argFirstPositional();
    // firstPos is the index of the first non-flag argument, or -1
    return 0;
}
```

These match Unix-style `--name`, `--name=value`, and
`--name value` conventions. For real CLIs with subcommands, use
a proper argument parser (or build one on top — `process::argc` +
`argAt` give you the raw vector).

## Environment variables

```axle
use std::system::process;

fn main() : i32 {
    let term : string = process::getEnv("TERM");        // "" if absent
    if (process::hasEnv("DEBUG")) {
        // explicit presence check — useful for "set but empty"
    }

    process::setEnv("MY_APP_KEY", "value");
    let fallback : string = process::envOrDefault("PORT", "8080");

    process::unsetEnv("OLD_VAR");
    return 0;
}
```

`getEnv(key)` returns `""` for missing vars — combine with
`hasEnv` to distinguish "missing" from "present but empty".

## Standard paths

```axle
use std::system::env;

fn main() : i32 throws IOException {
    let home   : string = env::homeDir();         // /home/user, C:\Users\user, /Users/user
    let temp   : string = env::tempDir();         // /tmp, %TEMP%, /var/folders/...
    let config : string = env::configDir();       // $XDG_CONFIG_HOME / %APPDATA% / ~/Library/...
    let cache  : string = env::cacheDir();
    let data   : string = env::dataDir();
    let exe    : string = env::currentExe();      // absolute path of the running binary
    return 0;
}
```

Use these instead of hardcoded paths — they Do The Right Thing
per-OS without `if (System.osName() == "Linux")` ladders.

## Process introspection

```axle
use std::system::process;

let pid    : i64 = process::pid();
let parent : i64 = process::parentPid();
let cwd    : string = process::cwd();

process::chdir("/tmp");                         // throws IOException
```

## OS info

```axle
use std::system::System;

let name : string = System.osName();              // "Linux" / "Windows" / "macOS"
let arch : string = System.osArch();              // "x86_64" / "aarch64"
let nl   : string = System.lineSeparator();       // "\n" or "\r\n"
let sep  : string = System.fileSeparator();       // "/" or "\\"
let psep : string = System.pathSeparator();       // ":" or ";"
```

`lineSeparator()` is the platform-native newline — use it when
writing files for human consumption ; for protocols / config
parsers, hardcode `"\n"` to avoid surprising consumers.

## Exit codes

```axle
use std::system::System;

fn main() : i32 {
    if (sanityCheckFailed()) {
        System.exit(2);                          // explicit exit code
    }
    return 0;
}
```

`fn main` returning a non-zero `i32` and `System.exit(code)` both
work ; the explicit form is needed when you want to bail from
deep inside the call stack.

`System.abort()` skips destructors and `defer` blocks — use only
for unrecoverable corruption ; otherwise prefer `exit`.

## Sleeping / timing

```axle
use std::system::System;

System.sleep(500);                                // milliseconds — blocks the thread

let start : i64 = System.nanoTime();              // monotonic
work();
let elapsed_ns : i64 = System.nanoTime() - start;
```

See [numeric & time](./numeric-time.md) for `LocalDateTime` and
wall-clock formatting.

## Running a child process

```axle
use std::system::process::ProcessBuilder;
use std::system::process::Process;

fn main() : i32 throws IOException {
    let pb : ProcessBuilder = new ProcessBuilder("ls")
        .addArg("-la")
        .addArg("/tmp")
        .inheritIO();                            // forwards child stdio to our stdout/stderr

    let p : Process = pb.start();
    defer p.close();                             // signals + reaps the child

    let exitCode : i32 = p.waitFor();
    return exitCode;
}
```

`ProcessBuilder` is fluent — each setter returns the same builder.
`start()` launches and yields a `Process` handle.

### Capturing stdout / stderr

Drop `inheritIO()` if you want to capture instead :

```axle
let p : Process = new ProcessBuilder("git")
    .addArg("rev-parse")
    .addArg("HEAD")
    .start();
defer p.close();

let exitCode : i32 = p.waitFor();
let sha : string = p.getStdout();
let err : string = p.getStderr();
```

The output is read after `waitFor()` ; long-running children
that print continuously fill an internal buffer — capture is
intended for small outputs (a few KB).

### Setting env / cwd

```axle
let p : Process = new ProcessBuilder("./run.sh")
    .setDirectory("/var/app")
    .setEnv("CONFIG", "/etc/app.conf")
    .setEnv("DEBUG", "1")
    .start();
```

`setDirectory` is the child's `cwd` ; the parent's `cwd` is
unaffected. `setEnv` adds to the inherited environment — to start
with a blank env, no API today (write the wrapper around your
specific use case).

### Terminating a child

```axle
let p : Process = new ProcessBuilder("longRunning").start();
defer p.close();

if (p.isAlive()) {
    p.destroy();                                 // SIGTERM on Unix, TerminateProcess on Windows
}
```

`destroy()` is synchronous on Windows ; on Unix it sends SIGTERM
and returns — the child may take a moment to actually die. For
"definitely dead", check `isAlive()` after a short sleep.

## Logging

```axle
use std::system::log;

fn main() : i32 {
    log::setLevel(2);                            // 0=trace 1=debug 2=info 3=warn 4=error 5=off

    log::trace("very chatty");                   // suppressed at level 2
    log::debug("variable details");              // suppressed
    log::info("starting up");
    log::warn("config file missing — using defaults");
    log::error("connection failed");

    if (log::isEnabled(1)) {
        // build an expensive debug message only if debug is on
    }
    return 0;
}
```

Output goes to stderr by default (one line per call, with a
timestamp + level prefix). Set the level via `setLevel(n)` or the
`AXLE_LOG_LEVEL` env var (whichever wins is implementation-defined ;
explicit `setLevel` always wins after it runs).

### Conditional expensive logging

```axle
if (log::isEnabled(1)) {                          // DEBUG level
    let sb : StringBuilder = new StringBuilder();
    sb.append("dump: ");
    // … expensive serialization …
    log::debug(sb.toString());
}
```

`log::debug(msg)` evaluates `msg` even when debug is disabled —
the level gate is inside the helper. Guard expensive
message-building with an explicit `isEnabled` check.

## System properties

A small key/value store for runtime config :

```axle
use std::system::System;

if (System.hasProperty("axle.profile")) {
    let p : string = System.getProperty("axle.profile");
    // …
}

System.setProperty("my.key", "value");
```

These are process-local and not persisted — closer to env vars in
spirit, but separate so user code can store typed defaults
without colliding with the OS environment.

## Putting it together — small CLI skeleton

```axle
use std::system::process;
use std::system::cli;
use std::system::log;
use std::system::env;

fn main() : i32 throws IOException, IndexOutOfBoundsException {
    if (cli::argParseFlag("--help")) {
        printHelp();
        return 0;
    }

    let level : i32 = 2;
    if (cli::argParseFlag("--verbose")) { level = 1; }
    if (cli::argParseFlag("--quiet"))   { level = 3; }
    log::setLevel(level);

    let cfg : string = cli::argHasOption("--config")
        ? cli::argParseOption("--config")
        : env::configDir() + "/myapp/config.toml";

    log::info("loading config from " + cfg);

    let firstPos : i32 = cli::argFirstPositional();
    if (firstPos < 0) {
        log::error("no positional argument");
        return 1;
    }

    let target : string = process::argAt(firstPos);
    return runCommand(target);
}

fn printHelp() : void {
    // emit a usage string to stdout
}

fn runCommand(name : string) : i32 {
    return 0;
}
```

Note : the `?` `:` ternary is a fictional construct here for
clarity — Axle uses `if`/`else` expressions. Substitute :

```axle
let cfg : string = env::configDir() + "/myapp/config.toml";
if (cli::argHasOption("--config")) {
    cfg = cli::argParseOption("--config");
}
```

## See also

- [`std/system` reference](../stdlib/reference/system.md)
- [`std/system/cli`](../stdlib/reference/system_cli.md) — flag parsing
- [`std/system/env`](../stdlib/reference/system_env.md) — standard dirs
- [`std/system/process`](../stdlib/reference/system_process.md) — pid / argv / chdir
- [`std/system/log`](../stdlib/reference/system_log.md) — logging
- [Error handling](./error-handling.md) — `IOException` patterns
- [Files and I/O](./io-files.md) — file ops to combine with paths
- [Concept index](../concept-index.md) — every CLI / system concept cross-linked
