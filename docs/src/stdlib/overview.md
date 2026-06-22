---
title: "Standard library overview"
description: "How Axle's standard library is organised and reached via use — the std modules from collections and io to net, text, numeric and system."
tags: ["stdlib", "standard-library", "modules"]
---

# Standard library overview

Every public symbol in Axle's standard library is reachable
from user code via `use`:

```axle
use std::collections::ArrayList;     // import one symbol
use std::numeric::random::nextI64;
use std::text;                        // or bind the module: text::parseI32("42")
```

## Short module paths

Nested modules also answer to a flat short spelling — both forms
name the same module, pick whichever reads better:

| Short | Full path |
|---|---|
| `use std::math;` | `use std::numeric::math;` |
| `use std::random;` | `use std::numeric::random;` |
| `use std::process;` | `use std::system::process;` |
| `use std::env;` | `use std::system::env;` |
| `use std::sysinfo;` | `use std::system::sysinfo;` |
| `use std::cli;` | `use std::system::cli;` |
| `use std::log;` | `use std::system::log;` |
| `use std::regex;` | `use std::text::regex;` |
| `use std::boxing;` | `use std::text::boxing;` |
| `use std::util;` | `use std::core::util;` |
| `use std::path;` | `use std::io::path;` |

## Module map

| Module             | Purpose                                                   | Recipe |
|--------------------|-----------------------------------------------------------|--------|
| [`std/core`](./reference/README.md)         | Tiny pure helpers (`ascii`, `bits`, `bytes`, `checks`, `util`) | — |
| [`std/lang`](./reference/lang.md)         | The exception class hierarchy (`Exception`, `RuntimeException`, `IOException`, …), auto-imported. (`Console` is a separate prelude class from the runtime, not this module.) | [Error handling](../errors/error-handling.md) |
| [`std/collections`](./reference/collections.md)  | `ArrayList<T>` (T = i32 / i64 / f64 / string) / `HashSet<T>` (T = i32 / i64 / string), `HashMap<K,V>` (K = i32 / i64 / string, V = i32 / i64 / f64 / string) | [Collections](../recipes/collections.md) |
| [`std/numeric`](./reference/numeric_math.md)      | `Math` constants & functions, `Random` PRNG               | [Numeric and time](../recipes/numeric-time.md) |
| [`std/text`](./reference/text.md)         | String utilities, JSON / CSV / URL / regex / UUID / hashing | [Strings and text](../recipes/strings-text.md) |
| [`std/io`](./reference/io.md)           | File I/O, path manipulation                               | [Files and I/O](../recipes/io-files.md) |
| [`std/net`](./reference/net.md)          | TCP sockets, HTTP client, DNS resolution                  | — |
| [`std/time`](./reference/time.md)         | Time, datetime, sleep                                     | [Numeric and time](../recipes/numeric-time.md) |
| [`std/system`](./reference/system.md)       | Process / env / sysinfo / log / CLI args                  | [CLI tools and system](../recipes/cli-system.md) |
| [`std/concurrent`](./reference/concurrent.md)   | Locks (`ReentrantLock`, `ReadWriteLock`), channels, atomics | [Concurrency primitives](../concurrency/concurrency-primitives.md) |
| [`std/ffi/libc`](./reference/ffi_libm.md) | libc / libm bindings (`sqrt`, `malloc`, `free`, …)        | [FFI](../interop/ffi.md) |

## API reference

The [auto-generated API reference](./reference/README.md) lists
every public class, interface, and free function in the stdlib
with the exact signature lifted from the source. Each entry
carries the parsed `@param` / `@return` / `@throws` tags exactly
as written above the declaration.

The reference is regenerated on every documentation build, so it
always matches the stdlib that shipped with your `axle` binary.

## See also

- [Language tour → Modules and imports](../language/tour.md#modules-and-imports)
  — `use` syntax.
- [Conventions → Modules and use](../language/conventions.md#modules-and-use)
  — one-symbol-per-line style.
- [Recipes](../recipes/README.md) — every module above has at
  least one recipe showing its idiomatic usage pattern.
- [Concept index](../language/concept-index.md) — every stdlib topic
  cross-linked to its recipe and reference page.
