---
title: "Standard library overview"
description: "How Axle's standard library is organised and reached via use — the std modules from collections and io to net, text, numeric and system."
tags: ["stdlib", "standard-library", "modules"]
---

# Standard library overview

Every public symbol in Axle's standard library is reachable
from user code via `use`:

```axle
use std::collections::ArrayList;     // import one symbol (a type)
use std::text;                        // or bind the module: text::parseI32("42")
use std::numeric::random;             // bind, then call random::nextI64()
```

## How the library is shaped

Three recurring shapes cover almost every module. Recognising them
tells you how to call a symbol before you open its reference page.

- **Free functions** — a module exposes plain functions you call
  module-qualified: `text::parseI32("42")`, `encoding::base64Encode(s)`,
  `datetime::formatIso8601(ms)`. Bind the module once
  (`use std::text;`) and reach every function through it —
  `text::parseI32(…)`, never a one-function-per-line import list. When
  a function's signature mentions a module-local *enum* (for example
  `log::setLevel`, which takes a `LogLevel`), add a second `use` for the
  enum *type* only — `use std::system::log; use std::system::log::LogLevel;`
  — and keep calling through the module: `log::setLevel(LogLevel::INFO)`.
  The type is imported; the functions never are.

- **Façade classes** — a class with only *static* methods and no
  instance state, reached through `::`. `Math::sqrt(2.0)`,
  `System::now()`, `Random::seed(42)`. Several façades (`Math`,
  `Console`) are auto-imported and need no `use`. A façade is just a
  namespace for related operations — there is nothing to construct.

- **Handle-backed classes** — a class wrapping a native resource behind
  a single `handle : i64` field: file streams, `Pattern`, `Process`,
  the `net` sockets. Most are constructed directly with `new Foo(...)`;
  a few are only ever *handed* to you, either by a static factory
  (`BufferedReader::open(path)`, `FileInputStream::fromFile(f)`,
  `ByteArrayInputStream::fromString(s)`, `Path::from(s)`) or by another
  object (`Process` comes from `ProcessBuilder.start()` and has no
  constructor at all). Whichever way you obtain one, each satisfies the `Closeable`
  contract, so you pair the open with `defer close()` and the handle is
  released on every exit path (the compiler enforces the close with
  `E0511`):

  ```axle
  let p : Pattern = new Pattern("[0-9]+");
  defer p.close();
  ```

  Releasing a handle can itself fail, so `close()` carries `! IOException`
  in its signature. A real program therefore either declares the set
  onward (`fn main() : i32 ! IOException`) or wraps the work in
  `try { … } catch e : IOException { … }` — the same no-silent-escape
  rule every fallible call obeys, see [Error handling](../errors/error-handling.md).

Ordinary data classes (`ArrayList<T>`, `HashMap<K,V>`, `StringBuilder`,
`LocalDateTime`) are also built with `new`, but hold no OS handle, so
they need no `close()`. A `string` handed to a collection is **moved**
into it — see [Collections](../recipes/collections.md) for the `s + ""`
copy idiom when the same value must live in two containers.

### Recognising the shape at the call site

The spelling of a name tells you which shape you are dealing with before
you open its reference page :

| You see… | It is a… | Reach it with |
|---|---|---|
| `mod::fn(args)` after `use std::mod;` | free function | bind the module, call through `mod::` |
| `Class::method(args)`, nothing constructed | façade (static-only class) | call through `::`; some (`Math`, `Console`) are auto-imported |
| `new Class(args)` then `.method(…)` | instance class | `new` to build; if it holds a handle, pair with `defer close()` |

The rule of thumb: **capitalised name + `::` = façade or constructor**
(a type), **lowercase name + `::` = module** (a namespace of free
functions). A façade groups related operations behind a type with no
state to construct ; a module groups free functions behind an import.
Both read as `Name::thing`, and the case of `Name` is what tells them
apart.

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
| [`std/ffi/libc`](./reference/ffi_libm.md) | libc / libm bindings (`libc_malloc`, `libc_free`, `sqrt`, …) | [FFI](../interop/ffi.md) |

## API reference

The [auto-generated API reference](./reference/README.md) lists
every public class, trait, and free function in the stdlib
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
