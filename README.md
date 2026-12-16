<div align="center">

<img src="assets/brand/logo/axle-logo-katana.svg" width="88" alt="Axle logo" />

# Axle

**Low-level control, high-level code.**<br/>
Classes, generics and `match` in readable, statically typed source,<br/>
compiled ahead of time through LLVM into one native binary.<br/>
**No garbage collector. No lifetime annotations. No virtual machine.**

[![Get started](https://img.shields.io/badge/get%20started-5B4BE1?style=for-the-badge&labelColor=1b1b2b)](https://doc.axle-lang.dev/guide) [![Language tour](https://img.shields.io/badge/language%20tour-1D6FB8?style=for-the-badge&labelColor=1b1b2b)](https://doc.axle-lang.dev/language/tour) [![Benchmarks](https://img.shields.io/badge/benchmarks-FF7A45?style=for-the-badge&labelColor=1b1b2b)](https://axle-lang.dev/benchmarks) [![Changelog](https://img.shields.io/badge/changelog-2E9E6B?style=for-the-badge&labelColor=1b1b2b)](CHANGELOG.md)<br/>
[![Version](https://img.shields.io/badge/version-0.25.0-informational.svg)](CHANGELOG.md) [![Status](https://img.shields.io/badge/status-pre--1.0-orange.svg)](#roadmap) [![LLVM](https://img.shields.io/badge/backend-LLVM%2021-blue.svg)](https://llvm.org/) [![Platforms](https://img.shields.io/badge/platforms-Linux%20%C2%B7%20macOS%20%C2%B7%20Windows-lightgrey.svg)](#quick-start) [![Corpus](https://img.shields.io/badge/corpus-2500%2B%20sample%20programs-brightgreen.svg)](tests/samples/) [![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)<br/>
<sub>[Quick start](#quick-start) · [Why Axle](#why-axle) · [Memory](#memory-without-a-gc-and-without-lifetime-annotations) · [Performance](#performance-is-designed-in) · [Concurrency](#concurrency-one-handle-two-backings) · [Errors](#errors-typed-and-never-silent) · [Built with Axle](#built-with-axle) · [Roadmap](#roadmap) · [Docs](#documentation)</sub>

</div>

---

```rs
class Point {
    x : f64,
    y : f64,
    constructor(x : f64, y : f64) { self.x = x; self.y = y; }

    pub fn dist(self, other : Point) : f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        return (dx * dx + dy * dy).sqrt();
    }
}

fn main() : i32 {
    let a = new Point(0.0, 0.0);   // proven non-escaping → a stack slot
    let b = new Point(3.0, 4.0);   // no malloc, no free, no GC
    println(a.dist(b));            // 5.0
    return 0;
}
```

## Why Axle

<table>
<tr>
<td width="50%" valign="top">

**🧠 Memory the compiler places**<br/>
Every `new T()` lands on the **stack**, in an **arena**, on the **heap** or behind a **refcount**: the cheapest tier the compiler can prove safe. You never annotate it; `Shared<T>` is the one explicit opt-in.

</td>
<td width="50%" valign="top">

**🛡️ Safe by construction**<br/>
Use after move, double free and an escaping borrow are **compile errors**. A `Closeable` resource must be closed on every path, or the program does not compile.

</td>
</tr>
<tr>
<td valign="top">

**⚠️ Failure is part of the type**<br/>
`fn read() : string ! IOException` reads as *a string, or an IOException*. Every call site handles it or passes it on. Nothing throws behind your back.

</td>
<td valign="top">

**⚡ First-class SIMD**<br/>
Real vector types (`f64x4`, `f32x8`), fused multiply-add, an auto-vectoriser and `@vectorize`. One binary probes the CPU at startup and runs the widest instructions it has.

</td>
</tr>
<tr>
<td valign="top">

**🔍 Checks it can prove away**<br/>
Bounds checks, null unwraps and divide guards vanish when the surrounding code already proves them, and stay when it doesn't. *When in doubt, the check stays.*

</td>
<td valign="top">

**🔋 Batteries included**<br/>
Lists, maps, sets, JSON, regex, sockets, an HTTP client, tasks and async I/O, and a C FFI in both directions.

</td>
</tr>
</table>

Native code usually makes you choose: manage memory by hand, spell out
ownership in annotations, or pay a garbage collector on every run. Axle's bet is that the
choice is not forced. Ownership is **inferred**:
the compiler runs the ownership and escape analyses and writes every release
itself.

## Quick start

```bash
# 1. Prerequisites: Rust (stable) + LLVM 21
sudo apt-get install llvm-21 llvm-21-dev lld-21 clang-21 build-essential   # Linux
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21

brew install llvm@21 && export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21) # macOS
# Windows → see docs/public/getting-started/build-windows.md

# 2. Build the compiler
git clone https://github.com/Axle-lang/Axle && cd Axle
cargo build --release --workspace          # → target/release/axle

# 3. Hello, world
echo 'fn main() : void { println("Hello, World!"); }' > hello.axle
axle build hello.axle -o hello && ./hello
```

Anything bigger than one file is a project: a manifest, a `src/`, and path
dependencies.

```bash
axle new myapp && cd myapp
axle run                      # build and run the current project
axle check                    # semantics only, no code generation
axle fmt                      # format in place (--check to verify)
```

Every stage of the pipeline is one flag away, including the IR **exactly as
codegen emits it**, before LLVM has had the chance to make it look better than it
is, and the journal of what each optimisation decided and why:

```bash
axle build prog.axle --emit={ast,hir,llvm,llvm-raw,asm,object,bitcode,header,decisions,checks,binary}
axle build prog.axle --target aarch64-apple-darwin --target-features +neon
```

## A taste of Axle

<table>
<tr>
<td width="50%" valign="top">

**Pattern matching with ranges**

```rs
fn classify(x : i32) : string {
    return match x {
        0       => "zero",
        1..=10  => "small",
        _       => "large",
    };
}
```

</td>
<td width="50%" valign="top">

**Nullables the compiler tracks**

```rs
let cfg : Box | null = lookup();
let v = cfg ?? defaultBox();
cfg ??= defaultBox();   // only when null
```

</td>
</tr>
<tr>
<td valign="top">

**Methods on the values they are about**

```rs
let r = (-9.0).abs().sqrt();        // 3.0
println("root = ${r.toString()}");
```

</td>
<td valign="top">

**SIMD that lowers to real vector instructions**

```rs
let a : f64x4 = f64x4.splat(2.0);
let b : f64x4 = f64x4.load(buf, 0);
let c = a.fma(b, a);   // a*b + a, fused
```

</td>
</tr>
</table>

Also: structs with value semantics, monomorphised generics, enums with payloads,
inheritance and traits, `for … of` iteration, `defer` for LIFO cleanup,
`unsafe { }` as a hard gate for raw-pointer work, `extern "C"` in both
directions, and a `use std::…` module system. The reader-facing tour is
[`docs/public/language/tour.md`](docs/public/language/tour.md); the specification
is [`docs/internal/language.md`](docs/internal/language.md).

## Built with Axle

Everything below is written in Axle itself, with **no C, no bindings and no vendored native library**.

```
┌──────────────────────────────── your program ────────────────────────────────┐
├────────────────────────┬────────────────────────┬────────────────────────────┤
│  zaffre                │  ludax                 │  calx                      │
│  native UI components  │  game engine           │  vectors · matrices · SIMD │
├────────────────────────┴────────────────────────┴────────────────────────────┤
│  smalt   window · input · audio · timing · maths · software 3D renderer      │
├──────────────────────────────────────────────────────────────────────────────┤
│  Axle compiler + std                                                         │
└──────────────────────────────────────────────────────────────────────────────┘
```

<table>
<tr>
<td width="50%" valign="top">

**🪟 [smalt](https://github.com/Axle-lang/smalt)**<br/>
A window, input, audio and a CPU software 3D renderer. Speaks Win32, X11 and Wayland directly: no SDL, no DLL to ship.

</td>
<td width="50%" valign="top">

**🔷 [zaffre](https://github.com/Axle-lang/zaffre)**<br/>
A native UI library: 60+ components, light and dark themes, a virtualized data grid.

</td>
</tr>
<tr>
<td valign="top">

**📐 [calx](https://github.com/Axle-lang/calx)**<br/>
The math foundation: vectors, matrices, quaternions, geometry, with SIMD kernels.

</td>
<td valign="top">

**🎮 [ludax](https://github.com/Axle-lang/ludax) · [voxel-axle](https://github.com/Axle-lang/voxel-axle) · [netaudit](https://github.com/Axle-lang/netaudit)**<br/>
A game engine, a voxel game, and a per-process network audit.

</td>
</tr>
</table>

Larger programs live in [`examples/`](examples/), each with its own manifest:

| Program | What it is |
|---|---|
| [`tetris`](examples/tetris/) | A colour terminal Tetris |
| [`snake`](examples/snake/) | A real-time terminal Snake |
| [`mario`](examples/mario/) | A side-scrolling terminal platformer |
| [`donut-shell`](examples/donut-shell/) | A shaded, spinning 3D torus: software rendering, no graphics library |

The four read the keyboard through the Windows console runtime, so they build on
Windows only; on Linux and macOS they are not compiled.

---

## Memory without a GC, and without lifetime annotations

The flagship. **Sema decides where every allocation lives; codegen transcribes.**

| Tier | Chosen when | Cleanup |
|------|------------|---------|
| **Stack** | Escape analysis proves the value stays local | Frame pop |
| **Arena** | Scoped and short-lived | O(1) bulk reset |
| **Owned heap** | Escapes its frame (returned, stored) | A release the compiler inserts at the owner's scope exit |
| **Shared** | Aliased or crossing threads (`Shared<T>`) | Refcount, atomic only for a class that can reach another thread; `Weak<T>` for cycles |

Ownership is **three parameter keywords** — borrow (the default), `mut`, `own` —
checked by a branch-aware flow analysis. Use after move, double free and an
escaping borrow are **compile errors**. Destructors (`drop()`), `defer` blocks,
element-wise array teardown and cleanup on an exception path are all inserted by
the compiler.

The guarantee is tested by *running*, not by inspection:

- the sample corpus is compiled **and executed**, with its exit code asserted, at
  several optimisation levels;
- every runnable sample is also built with an allocation counter and held to
  **as many releases as allocations**; a sample that is known to leak has to say
  so, with a reason, and that list is only allowed to shrink;
- inside the compiler, one ledger grants at most one release per storage, and a
  function that acquires storage and never decides its release is refused as a
  compiler error.

Deep dive: [`docs/internal/memory/`](docs/internal/memory/README.md).

---

## Performance is designed in

The discipline is always the same: **measure, read the emitted IR, and fix the
missing fact in the front end** instead of patching the back end. Every semantic
fact is stamped on the HIR, so the optimiser sees what the front end proved.

- **Bounds-check elision** — when the range analysis proves an index in bounds,
  no guard is emitted.
- **Attributes and metadata from proofs** — aliasing, ranges, nullability and
  call effects reach LLVM only where an analysis established them.
- **SIMD** — explicit `f64x4` / `f32x8` types, an auto-vectoriser that rewrites
  scalar loops, and runtime dispatch on the CPU's features.
- **Four memory tiers** — an arena reset is O(1); a stack-resident value costs
  nothing to reclaim.
- **Ask the compiler why** — `--emit=decisions` lists what each optimisation
  decided at each site, and what stopped the ones that refused.

The harness is built in, so numbers are reproducible on your machine, including a
head-to-head with the C++ and Rust versions of the same program:

```bash
axle bench prog.axle                           # time it (optionally against C++ / Rust)
axle profile prog.axle                         # flamegraph the hot paths (Linux + perf)
axle build prog.axle --timings --alloc-stats   # per-phase compile time, then an allocation tally
```

---

## Concurrency: one handle, two backings

Tasks and coroutines share **one** handle type, `Future<T>`, so they compose and
one verb consumes both.

**Tasks** — `spawn` any call, get a typed `Future<T>`, `await` it:

```rs
fn main() : i32 {
    let a : Future<i32> = spawn heavy(21);   // runs on a stack the runtime owns
    let b : Future<i32> = spawn heavy(21);   // ...alongside the first
    return await a + await b;                // 42
}

fn heavy(x : i32) : i32 { return x * 2; }
```

**Async** — `async fn` mints the same handle, driven by the built-in event loop;
`await` suspends without blocking a thread:

```rs
async fn work(x : i32) : i32 {
    await Async::sleep(1);         // suspends the coroutine, frees the thread
    return x * 2;
}

fn main() : i32 {
    let t : Future<i32> = work(21);
    return await t;                // 42
}
```

`await all` joins a set of futures into one. A `Thread` is the third handle and
the only one with a blocking verb: `Thread::run(f, args…)` gives a `Thread` you
consume with `.join()`. `synchronized` blocks, atomics, latches and channels round
out the model.

Details: [`docs/internal/concurrency/`](docs/internal/concurrency/README.md).

---

## Errors: typed, and never silent

A function's exception contract is part of its type, after `!`:

```rs
exception Boom {
    constructor(msg : string) { super(msg); }
}

fn risky(id : i32) : i32 ! Boom {
    defer println("cleanup");              // LIFO — runs on every exit path
    if (id < 0) { throw Boom("bad id"); }  // attested in the `! Boom` contract
    return id * 2;
}

fn main() : i32 {
    try {
        return risky(-1);
    } catch e : Boom {
        return 0;                          // also catchable as `Exception`
    }
}
```

Every exception a function can raise is **attested** in the `! E` clause or
caught: an unhandled, unattested `throw` does not compile. Catches follow the
class hierarchy, and `defer` runs on every path, the raising one included.

The compiler holds its own output to the same standard. Every diagnostic carries
a span, a plain-language message and a hint you can act on:

```text
[E0501] Error: Use of 'buf' after it was consumed by an `own` argument earlier on this path
   ╭─[ prog.axle:6:12 ]
   │
 6 │     return buf[0] as i32;
   │            ─┬─
   │             ╰─── Use of 'buf' after it was consumed by an `own` argument earlier on this path
   │
   │ Help: Move the read above the consuming call, or clone the value before passing it.
───╯
```

The catalogue of `E0xxx` codes: [`docs/internal/errors/`](docs/internal/errors/README.md).

---

## Standard library

Written in Axle itself, over a thin native layer:

| Module | What's inside |
|---|---|
| `collections` | `ArrayList`, `HashMap`, `HashSet` |
| `io` | files, paths, streams |
| `net` | TCP sockets, DNS, an HTTP client with async verbs |
| `text` | string building, formatting, regex, JSON, CSV, URL, UUID, encoding, hashing |
| `time` | instants, durations, clocks |
| `concurrent` | `Thread`, locks, channels, atomics, latches, semaphores |
| `numeric` | numeric helpers, math |
| `sys` | environment, process, CLI arguments, system info |
| `system` | levelled logging (`std::system::log`) |
| `ffi` | the single libc / libm binding surface |
| `core` / `lang` | the prelude types and the exception hierarchy |

```rs
use std::collections::HashMap;

fn scores() : i32 {
    let m = new HashMap<string, i32>();   // type inferred from `new`
    m.put("alice", 10);
    m.put("bob", 20);
    return (m.get("alice") ?? 0) + (m.get("bob") ?? 0);   // 30 — get() returns a nullable
}
```

The API reference is generated from doc comments by [`axle_doc`](crates/7-dev/axle_doc/).

---

## Tooling

| Tool | What it does |
|---|---|
| **`axle`** | `new`, `build`, `run`, `check`, `fmt`, `bench`, `profile`, `ports`, `toolchain`: one binary |
| **Language server** (`axle-lsp`) | Diagnostics as you type, completion, go-to and rename across files, inlay hints, semantic highlighting, and hover that shows the **memory behaviour** of a value: its tier and its ownership |
| **VS Code extension** ([`editors/vscode/`](editors/vscode/)) | Grammar, themes, snippets, walkthrough |
| **JetBrains plugin** ([`editors/jetbrains/`](editors/jetbrains/)) | Every IDE of the IntelliJ platform: the language server through LSP4IJ, syntax highlighting that works before the server starts, the same colour palette as VS Code |
| **Formatter** ([`axle_fmt`](crates/6-tools/axle_fmt/)) | Width-aware pretty-printer behind `axle fmt` |
| **Projects** | An `axle.toml` manifest, `use crate::…` imports, path dependencies, workspaces, native-library linking |
| **Cross-compilation** | `--target`, `--target-cpu`, `--target-features` |
| **Benchmarks and profiles** | `axle bench`, `axle profile` |
| **MCP server** ([`axle_mcp`](crates/7-dev/axle_mcp/)) | Lets an AI assistant check a snippet, read one function's HIR or IR, and ask why an optimisation refused |

---

## How the compiler is built

```
.axle ──lexer──▶ tokens ──parser──▶ AST ──sema──▶ HIR ──codegen──▶ LLVM IR ──lld──▶ native binary
                                         │
                                         └─ ownership · escape · exceptions · types
                                            (every decision is stamped on the HIR)
```

Thirty-nine Rust crates in a strictly layered workspace. The founding contract —
**sema decides, codegen transcribes** — means the back end never re-derives a
semantic fact, which is what keeps the memory model trustworthy. Four kernel
crates underneath own the mechanisms that must not be written twice: the interval algebra, the pass scheduler,
the fixpoint engines, the release ledger, and a guarded LLVM IR builder.

The invariants are enforced, not hoped for. A property of the code is a rule of
[`axle_internal_lint`](crates/7-dev/axle_internal_lint/), asked of the syntax
tree; a property of the tree around it is a script under
[`tools/watchdogs/`](tools/watchdogs/). Each gate ships with a fixture it must
reject — a gate nobody has seen fail is not a gate. Documentation is held the
same way: [`axle_doccheck`](crates/7-dev/axle_doccheck/) resolves every link,
path and code citation in both documentation trees and in every Rust comment, on
every test run.

The walk-through is **[ARCHITECTURE.md](ARCHITECTURE.md)**; the internals, written
to be read *before* the code, are under [`docs/internal/`](docs/internal/README.md).

---

## Roadmap

Axle is **pre-1.0**. The language and the standard library still change between
minor versions; every breaking change is listed, with its migration, in the
[CHANGELOG](CHANGELOG.md).

**Shipped**

- [x] Native compilation on Windows, Linux and macOS, to one self-contained binary
- [x] A standard library written in Axle itself, over libc: files, network,
      collections, text, JSON, time, concurrency
- [x] A benchmark harness in the compiler (`axle bench`) and flamegraphs
      (`axle profile`, alpha)
- [x] Bounded integer types (`i32<0..28>`): the range is part of the type and
      proven at compile time
- [x] Declaration annotations (`@layout`, `@link`, `@float`, `@vectorize`, …)
- [x] Projects, workspaces and path dependencies; `axle toolchain` installs what
      a Windows machine needs to link
- [x] The language documentation, the public site, and editor support for
      VS Code and the JetBrains IDEs

**In progress**

- [ ] Performance: the auto-vectoriser and CPU-level dispatch reach more loop
      shapes, and each remaining gap in the benchmark suite is closed by a fact
      the front end proves
- [ ] One language server behind both editors, with the same features in each
- [ ] ARM64 as a tested, first-class target

**Planned**

| Area | What |
|---|---|
| **Language** | Macros · multi-dimensional `for` loops over several ranges, bounds-proven and vectorised · inline LLVM IR, read and injected by codegen |
| **Compute** | GPU kernels (`@gpu`), with the same native support SIMD has: the specification exists under [`docs/internal/gpu/`](docs/internal/gpu/README.md), the code does not |
| **Tooling** | A unit-test framework · a package manager that resolves dependencies from git repositories · a debugger · a profiler beyond flamegraphs |
| **Targets** | WebAssembly (a limited mode first), and with it a playground in the browser · Android |
| **Runtime** | Loading `.axle` modules while the program runs |
| **Documentation** | Versioned docs, shipped as Markdown that tools and agents can read, and available from the compiler itself · release notes on the site |

**Not planned**: a garbage collector; lifetime annotations.

Known gaps — bugs and leaks included — are listed openly, each with a
reproduction, in the ledger under [`.claude/roadmap/`](.claude/roadmap/README.md).

---

## Documentation

| | |
|---|---|
| **User documentation** (tour, recipes, stdlib, interop) | [`docs/public/`](docs/public/SUMMARY.md) |
| **Architecture** (pipeline, crates, layering) | [ARCHITECTURE.md](ARCHITECTURE.md) |
| **Language specification** | [`docs/internal/language.md`](docs/internal/language.md) |
| **Compiler internals** (sema, codegen, memory, concurrency, LSP…) | [`docs/internal/`](docs/internal/README.md) |
| **Coding constitution** | [`.claude/rules/CONVENTIONS.md`](.claude/rules/CONVENTIONS.md) |
| **Release notes** | [CHANGELOG.md](CHANGELOG.md) |
| **Open work** | [`.claude/roadmap/`](.claude/roadmap/README.md) |
| **Windows setup** | [Build on Windows](docs/public/getting-started/build-windows.md) |

---

## Contributing

Axle is specification-first and heavily gated. In short: read the page for the
area you touch, keep errors as typed data (no `panic!` or `unwrap` in
production), update the page in the *same* commit as the behaviour it describes,
and bring a test that fails without your change.

The workflow, the commands and the definition of done are in
**[CONTRIBUTING.md](CONTRIBUTING.md)**. Please read the
[Code of Conduct](CODE_OF_CONDUCT.md). Security issues: [SECURITY.md](SECURITY.md).

---

## License

Axle is free software under the **[GNU Affero General Public License, version 3](LICENSE)**
(SPDX `AGPL-3.0-only`), © the Axle authors: the compiler, the tools and the editor
support.

**What you build with Axle is yours.** The runtime and the standard library are the
code the compiler links into every program it produces, so they carry the
[Axle Runtime Library Exception](LICENSE-RUNTIME-EXCEPTION)
(`AGPL-3.0-only WITH AdditionRef-Axle-Runtime-Exception`): the Axle code you write
and the binaries made from it can be released under any license, proprietary and
commercial ones included. The exception covers `axle_runtime`, `axle_reactor`,
`axle_stdlib`, `axle_tls`, the standard library's Axle sources and the part of
`axle_common` they include, and nothing else.

Third-party code keeps its own terms: [`vendor/blondie`](vendor/blondie/LICENSE) is
distributed under the licenses its own manifest lists, and every dependency
resolved from crates.io is held to the allow-list in [`deny.toml`](deny.toml).
