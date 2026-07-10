---
title: "Projects and dependencies"
description: "Axle's project system: the axle.toml manifest, local dependencies and native-library linking, driven by axle new, axle build and axle run."
tags: ["projects", "dependencies", "axle-toml", "build"]
---

# Projects and dependencies

Beyond compiling a single `.axle` file, Axle has a lightweight project
system: a manifest (`axle.toml`), local dependencies, and native-library
linking — driven by `axle new`, `axle build`, and `axle run`.

## Create a project

```bash
axle new hello
cd hello
axle run
```

`axle new` scaffolds:

```
hello/
├── axle.toml
└── src/
    └── main.axle
```

`axle build` and `axle run` with no path build the project in the current
directory; you can also pass a project directory: `axle build hello`.
A binary is written to `target/`. Passing a `.axle` file instead of a
directory keeps the single-file behaviour.

## The manifest

```toml
[package]
name = "hello"
version = "0.1.0"
# entry = "src/main.axle"   # the default

[dependencies]
mathx = { path = "../mathx" }

[link]
libs  = ["SDL2"]
paths = ["C:/SDL2/lib"]
```

- **`[package]`** — `name` (also the artefact name), `version`, and an
  optional `entry` (defaults to `src/main.axle`).
- **`[dependencies]`** — local path dependencies. A dependency is itself
  a project (its own `axle.toml` and `src/`). A **library** dependency
  has `src/lib.axle` as its entry file (and no `src/main.axle`) — the
  compiler treats a project as a library exactly when `src/lib.axle` is
  present and `src/main.axle` is not. A symbol becomes importable with
  `use <name>::Symbol;` when it is marked `pub` **and** reachable from
  `lib.axle`'s import closure (declared in `lib.axle`, or pulled in there
  with a `use crate::…`). A dependency's own `main.axle` is never pulled
  into your build, so its `main` can't collide with yours.
- **`[link]`** — native libraries to link (`libs`) and the directories to
  search for them (`paths`). On Windows these become
  `/DEFAULTLIB:<name>.lib` / `/LIBPATH:<dir>`; on Unix `-l<name>` /
  `-L<dir>`.

## Multiple files in one project

Inside a project, split your code across files under `src/` and
import with the `crate::` root — `crate::a::b` resolves to
`src/a/b.axle`:

```axle
// src/config.axle
const SCREEN_W : i32 = 960;
```

```axle
// src/main.axle
use crate::config::SCREEN_W;     // import one symbol …
use crate::config;               // … or bind the module: config::SCREEN_W

fn main() : i32 {
    return SCREEN_W;
}
```

The compiler discovers the import closure from the entry file —
no file list to maintain in the manifest. The language server
understands the same layout, so goto / rename / references work
across the project's files.

## Using a dependency

```toml
# app/axle.toml
[dependencies]
mathx = { path = "../mathx" }
```

```axle
// mathx/src/lib.axle  (mathx is a library — a lib.axle entry, no main.axle)
pub fn clampI32(v : i32, lo : i32, hi : i32) : i32 {   // `pub` = importable
    if (v < lo) { return lo; }
    if (v > hi) { return hi; }
    return v;
}
```

```axle
// app/src/main.axle
use mathx::clampI32;

fn main() : void {
    Console::println("clamped: " + clampI32(15, 0, 10));   // clamped: 10
}
```

The `clampI32` above is declared right in `lib.axle`. To keep a library
split across several files, re-export each one from `lib.axle` with a
`use crate::…` line — only what `lib.axle`'s closure reaches, and only
the `pub` names in it, are visible to the consumer:

```axle
// mathx/src/lib.axle
use crate::clamp::clampI32;      // pulls src/clamp.axle into the library surface
use crate::interp::lerp;         // … and src/interp.axle
```

## Linking a native library

The same flags are available ad hoc on the command line, and combine
with the manifest's `[link]` table:

```bash
axle build --link-lib SDL2 --lib-path C:/SDL2/lib
```

This is how an Axle program reaches a C library whose API is expressed in
scalars and pointers (handles), e.g. SDL2. Libraries whose API passes C
structs **by value** (such as raylib's `Vector3` / `Color`) need a thin C
shim that flattens those structs into scalar arguments, since Axle's FFI
marshals scalars, pointers, and strings — not by-value aggregates.

On Windows, after a successful build the compiler also copies each
linked library's `<name>.dll` (found in your `--lib-path` /
`[link] paths` directories) **next to the produced executable**, so
the binary runs without touching `PATH`. Static and system
libraries have no DLL — that's fine, the copy is skipped.

## What is not here yet

Path dependencies only — there is no remote registry or git source, and
no lockfile. Cross-compiling a project (`--target`) builds the code for
the target but names the artefact for the host; pass `--output` to
override.
