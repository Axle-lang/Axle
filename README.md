<div align="center">

<img src="assets/brand/logo/axle-logo-katana.svg" width="88" alt="Axle logo" />

# Axle

**A statically typed language, compiled to native code, with memory managed by the compiler.**<br/>
Because a language is judged twice, on the source you write and on the code the machine runs,<br/>
Axle works on both: a readable syntax, and a back end that places memory, removes proven checks and vectorises loops.<br/>
**No garbage collector. No lifetime annotations. No virtual machine.**

[![Get started](https://img.shields.io/badge/get%20started-5B4BE1?style=for-the-badge&labelColor=1b1b2b)](https://doc.axle-lang.dev/guide) [![Language tour](https://img.shields.io/badge/language%20tour-1D6FB8?style=for-the-badge&labelColor=1b1b2b)](https://doc.axle-lang.dev/language/tour) [![Benchmarks](https://img.shields.io/badge/benchmarks-FF7A45?style=for-the-badge&labelColor=1b1b2b)](https://axle-lang.dev/benchmarks) [![Changelog](https://img.shields.io/badge/changelog-2E9E6B?style=for-the-badge&labelColor=1b1b2b)](CHANGELOG.md)<br/>

[![Nightly](https://github.com/Axle-lang/Axle/actions/workflows/nightly.yml/badge.svg?branch=main)](https://github.com/Axle-lang/Axle/actions/workflows/nightly.yml) [![Version](https://img.shields.io/badge/version-0.25.0-informational.svg)](CHANGELOG.md) [![Status](https://img.shields.io/badge/status-pre--1.0-orange.svg)](#roadmap) [![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)<br/>
[![LLVM](https://img.shields.io/badge/backend-LLVM%2021-blue.svg)](https://llvm.org/) [![Platforms](https://img.shields.io/badge/platforms-Linux%20%C2%B7%20macOS%20%C2%B7%20Windows-lightgrey.svg)](#build) [![Corpus](https://img.shields.io/badge/corpus-2500%2B%20sample%20programs-brightgreen.svg)](tests/samples/)<br/>
<sub>[Why Axle](#why-axle) · [Build](#build) · [A taste](#a-taste-of-axle) · [Built with Axle](#built-with-axle) · [Memory](#memory-without-a-gc-and-without-lifetime-annotations) · [Performance](#performance-is-designed-in) · [Concurrency](#concurrency-one-handle-two-backings) · [Tooling](#tooling) · [Roadmap](#roadmap) · [Docs](#documentation)</sub>

</div>

---

## Why Axle

Axle has two halves. The language: classes, structs, generics, traits, `match`
and typed errors. The compiler: it decides where every object lives, proves
which safety checks are redundant, and rewrites loops onto vector registers.

<table>
<tr>
<td width="50%" valign="top">

**🧠 Memory placed by the compiler**<br/>
Stack, arena, heap or refcount: each object goes to the cheapest place that is provably safe. Nothing to annotate, and nothing to free by hand.

</td>
<td width="50%" valign="top">

**🛡️ Memory errors are compile errors**<br/>
Use after move, double free, a reference that outlives its owner, a file left open on one path: each is reported at compile time, with the line.

</td>
</tr>
<tr>
<td valign="top">

**⚡ Vectorisation at three levels**<br/>
The compiler rewrites plain loops onto vector registers. Vector types such as `f64x4` and `f32x8` are primitive types. One binary selects its AVX2 or AVX-512 code at startup.

</td>
<td valign="top">

**🔍 Checks removed when proven**<br/>
Every index, null and division is checked. A check is removed where the surrounding code already proves it, and kept otherwise.

</td>
</tr>
<tr>
<td valign="top">

**⚠️ Errors in the signature**<br/>
`fn read() : string ! IOException` returns a string or raises an `IOException`. A caller handles it or declares it.

</td>
<td valign="top">

**🧵 One `await`**<br/>
A parallel task and a coroutine both return a `Future<T>`, and `await` collects either.

</td>
</tr>
<tr>
<td valign="top">

**🔦 Decisions you can read**<br/>
`--emit=decisions` lists what each optimisation decided at each site, and the fact a refusal lacked.

</td>
<td valign="top">

**🔋 Standard library**<br/>
Collections, files, sockets, HTTP, JSON, regex, threads and channels, and a C FFI in both directions. The standard library is written in Axle.

</td>
</tr>
</table>

## Build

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

## A taste of Axle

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

**Errors in the type**

```rs
fn risky(id : i32) : i32 ! Boom {
    defer println("cleanup");   // every exit path
    if (id < 0) { throw Boom("bad id"); }
    return id * 2;
}
```

</td>
<td valign="top">

**Integers that carry their range**

```rs
var level : i32<0..10> = 4;
if (n >= 0 && n < 10) {
    level = n;      // proven by the guard
}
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

**Vectors as primitive types**

```rs
let a : f64x4 = f64x4::splat(2.0);
let b : f64x4 = f64x4::load(buf, 0);
let c = a.fma(b, a);   // a*b + a, fused
```

</td>
</tr>
</table>

Also: structs with value semantics, monomorphised generics, enums with payloads,
inheritance and traits, `@derive`, `for … of` iteration, `unsafe { }` as a hard
gate for raw-pointer work, `extern "C"` in both directions, and a `use std::…`
module system. Integer arithmetic wraps; `checkedAdd` and `saturatingAdd` say so
when you mean something else.

An exception a function can raise is declared after `!` or caught: an
undeclared `throw` does not compile, and `defer` runs on the raising path too.
The tour is [`docs/public/language/tour.md`](docs/public/language/tour.md); the
specification is [`docs/internal/language.md`](docs/internal/language.md).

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

Memory management answers two questions: **where a value lives**, and **who
frees it**. In Axle the compiler answers both at compile time.

**Where it lives.** The same `new` gets a different home depending on what the
code does with the object:

```rs
fn local() : f64        { let p = new Point(3.0, 4.0); return p.dist(p); }   // never leaves → stack
fn make()  : Point      { return new Point(3.0, 4.0); }                      // outlives the call → heap, owned by the caller
fn pool()  : Shared<Point> { return share new Point(3.0, 4.0); }             // several owners, asked for → refcount
```

| Home | The compiler picks it when | Freeing costs |
|---|---|---|
| **Inside its parent** | an object is owned by one field for its whole life | nothing: one allocation instead of two |
| **Stack** | the object never leaves its function | nothing: the frame goes away |
| **Arena** | a burst of objects dies together, at the end of a function or of a loop turn | one cursor reset, whatever the count |
| **Heap** | the object outlives the call that made it | one release, inserted by the compiler where its owner ends |
| **Refcount** | you wrote `Shared<T>`: the only tier you ask for | a counter, atomic only if the object can reach another thread |

**Who frees it.** Every value has exactly one owner, and the owner's scope
ending is the release. A function says what it does with an argument in one
word:

```rs
fn read(p : Point)      : f64  { return p.dist(p); }   // borrows: the caller keeps it
fn nudge(mut p : Point) : void { p.x = p.x + 1.0; }    // writes through: the caller keeps it
fn keep(own p : Point)  : void { }                     // takes it: the caller cannot touch it again
```

From there the compiler follows every path of your function and writes each
release itself: destructors (`drop()`), array elements, the cleanup of an
exception path. `defer` adds your own cleanup to every exit, and a `Closeable`
resource left open on any path is a compile error.

What it refuses, with the line that caused it:

| You wrote | You get |
|---|---|
| a read of a value after `own` took it | `E0501`, with the move and the read both pointed at |
| a borrow stored somewhere that outlives the call | a compile error, not a dangling pointer |
| a stream opened and not closed on one branch | `E0511` |
| a borrowed object handed to a thread | `E0509`: give it away with `own`, or share it with `Shared<T>` |

A cycle of `Shared<T>` is the one thing counting cannot free: break an edge with
`Weak<T>`.

The guarantee is tested by *running*, not by inspection. The whole sample corpus
is compiled **and executed** at several optimisation levels, and every runnable
sample is built with an allocation counter and held to **as many releases as
allocations**. A sample known to leak has to say so, with a reason, and that
list is only allowed to shrink.

To inspect the result: `axle build file.axle --emit=hir` prints `stack`, `new`
or `shared` in front of every allocation, and `--alloc-stats` counts the
allocations of a run. Deep dive: [`docs/internal/memory/`](docs/internal/memory/README.md).

---

## Performance is designed in

The principle: **the front end proves facts and passes them to the optimiser.**
The compiler knows who owns a buffer, how long it is and what range an index
stays in, and LLVM receives each of those facts.

| Concept | What happens | What you save |
|---|---|---|
| **Facts travel to the optimiser** | Ownership says a fresh buffer has no other name; analyses bound a value, prove a pointer non-null, a field immutable. Each proof becomes an LLVM attribute or metadata | Reloads, aliasing doubts, branches that cannot be taken |
| **Checks removed by proof** | Two analyses work together: one tracks the range of each value, the other the relations between variables (`i < n` and `n <= a.length`), across calls and through containers | The bounds check, the null check and the divide guard of a hot loop |
| **Memory that costs nothing** | Stack and arena placement, children folded into their parent, fields reordered so padding disappears | `malloc`, `free`, cache misses |
| **Counters only when needed** | A `Shared<T>` whose class never reaches another thread counts with a plain add, not an atomic | A locked instruction on every copy |
| **No wall around the library** | The standard library ships as compiler IR and is merged into your program before optimisation; generics are compiled per type; a call on a class is direct | Calls the optimiser could not see through |
| **Arithmetic rewritten** | A division by a constant becomes a multiply and a shift; a divisor that does not change inside a loop gets the same treatment, computed once before it | The slowest instruction of an integer loop |
| **Loops recognised** | A fill becomes `memset`, a copy `memcpy`, an invariant computation leaves the loop, a repeated one is computed once | Work redone on every turn |

### Vectorisation

Vector registers are part of the language, at three levels.

**1. Your loops, rewritten for you.** No annotation, no vector type:

```rs
fn axpy(out : f64[], a : f64[], b : f64[], x : f64, n : i32) {
    for (i of 0..n) { out[i] = a[i] * x + b[i]; }     // becomes a vector loop, fused multiply-add included
}
```

The compiler rewrites this itself, before LLVM runs, so the vector form is a
guarantee and not a cost-model guess. It covers element-wise maps, a store
chosen by a condition, and reductions (sums, running minimum and maximum). The
bounds of the whole range are checked once, ahead of the loop.

**2. Vectors as primitive types.** From 64 to 512 bits, signed, unsigned and
floating: `i8x16`, `u32x8`, `f32x8`, `f64x4`, `f32x16`. They take the ordinary
operators, and the operations real kernels need:

```rs
fn lanewiseMin(a : i32x8, b : i32x8) : i32x8 {
    return i32x8.select(a.lt(b), a, b);     // branch-free: the smaller lane of each pair
}
```

`splat`, `load` / `store`, `fma`, `select`, `shuffle`, `movemask`, compressed
stores, saturating and widening arithmetic, horizontal `sum` / `min`
/ `max`.

**3. One binary, every CPU.** A function that gains from wider registers is
compiled several times: the portable body, an AVX2 + FMA copy, an AVX-512 copy.
The program asks the CPU once at startup and each call takes the widest copy the
machine can run. You ship one file.

Floating point: `a * b + c` is rounded twice in every copy, and `.fma()` asks
for the fused result; a sum is reordered only under `@float(fast)`, so a result
does not depend on the machine.

### Ask the compiler why

```bash
axle build prog.axle --emit=decisions    # what each optimisation decided at each site, and the fact a refusal lacked
axle build prog.axle --emit=checks       # every index that kept its guard, with file and line
axle build prog.axle --emit=llvm-raw     # the IR exactly as emitted, before LLVM improves it
axle bench prog.axle                     # time it, optionally against another implementation of the same program
axle profile prog.axle                   # flamegraph the hot paths (Linux + perf)
```

A slow program is fixed the same way each time: measure, read the IR, find the
missing fact, prove it in the front end. The full list, with what the compiler
*cannot* prove, is [`docs/public/optimisations/`](docs/public/optimisations/README.md).

---

## Concurrency: one handle, two backings

There are three ways to run work concurrently:

| You write | You hold | What runs | Use it for |
|---|---|---|---|
| `spawn f(x)` | `Future<T>` | a **task**: its own small stack, on a pool of threads sized from the machine | CPU work across cores, thousands at a time |
| `async fn` | `Future<T>` | a **coroutine**: a state machine on an event loop, suspended at each `await` | waiting on many sockets and timers from one thread |
| `Thread::run(f, x)` | `Thread` | a real OS thread, collected with `.join()` | a call that blocks its thread |

A task and a coroutine hand back **the same `Future<T>`**, and `await` collects
either one. The call site never says which it is:

```rs
fn crunch(x : i32) : i32 { return x * 2; }

async fn fetch(x : i32) : i32 {
    await Async::sleep(1);                    // suspends the coroutine, frees the thread
    return x * 2;
}

fn main() : i32 {
    let a : Future<i32> = spawn crunch(21);   // runs now, on another core
    let b : Future<i32> = fetch(21);          // runs when the loop is entered
    return await a + await b;                 // 84
}
```

The compiler enforces four rules:

- **A task owns what it receives, or shares it.** An argument is a value the
  caller gives up, or a `Shared<T>`; a borrowed object is refused. A refcount is
  atomic only for the classes that cross this way.
- **A wait does not block a thread.** Waiting on a channel, a lock, a latch or
  another task parks the *task* and gives its thread to the next one.
- **Shared state is explicit.** `synchronized (x) { … }` for a section, atomics for a
  single value, channels to stream from one task to another.
- **A handle is consumed once.** `await f`, `await f.timeout(ms)` and `await Future::all(fs)` each
  consume it; `Future::all` turns an array of futures into one array of results,
  in order.

Details: [`docs/public/concurrency/`](docs/public/concurrency/tasks-and-async.md) ·
internals: [`docs/internal/concurrency/`](docs/internal/concurrency/README.md).

---

## Standard library

Written in Axle, over a thin native layer, and compiled into your program like
your own code: `collections` · `io` · `net` (TCP, DNS, HTTP) · `text` (regex,
JSON, CSV, formatting, hashing) · `time` · `concurrent` · `numeric` · `sys` ·
`ffi`. Reference: [`docs/public/stdlib/`](docs/public/stdlib/overview.md).

---

## Tooling

One binary, `axle`, plus a language server.

| You want to | Use |
|---|---|
| **Start and iterate** | `axle new`, `axle run`, `axle check`, `axle fmt` · an `axle.toml` manifest, workspaces, path dependencies, native-library linking |
| **See what the compiler did** | `--emit={ast,hir,llvm,llvm-raw,asm,decisions,checks,…}`: every stage of the pipeline is one flag away |
| **Measure** | `axle bench`, `axle profile`, `--timings` (per-phase compile time), `--alloc-stats` (allocations of a run) |
| **Ship elsewhere** | `--target`, `--target-cpu`, `--target-features`; `axle toolchain` installs what a Windows machine needs to link |
| **Edit** | A language server with diagnostics as you type, completion, rename across files, and a hover that shows a value's **memory tier and ownership** · extensions for [VS Code](editors/vscode/) and the [JetBrains IDEs](editors/jetbrains/) |
| **Work with an AI assistant** | An MCP server ([`axle_mcp`](crates/7-dev/axle_mcp/)): check a snippet, read one function's IR, ask why an optimisation refused |

Every diagnostic carries a span, a plain message and a hint you can act on:

```text
[E0501] Error: Use of 'buf' after it was consumed by an `own` argument earlier on this path
   ╭─[ prog.axle:6:12 ]
 6 │     return buf[0] as i32;
   │            ─┬─
   │             ╰─── Use of 'buf' after it was consumed by an `own` argument earlier on this path
   │ Help: Move the read above the consuming call, or clone the value before passing it.
───╯
```

---

## Architecture

```
.axle ──lexer──▶ tokens ──parser──▶ AST ──sema──▶ HIR ──codegen──▶ LLVM IR ──lld──▶ native binary
                                         │
                                         └─ ownership · escape · exceptions · types
                                            (every decision is stamped on the HIR)
```

- **Sema decides, codegen transcribes.** Every decision is a field on the HIR;
  the back end reads it and never works it out again.
- **Thirty-nine Rust crates, strictly layered**, over four kernel crates that own
  what must be written once: intervals, the pass scheduler, the fixpoint
  engines, the release ledger, a guarded IR builder.
- **Invariants are checked mechanically.** A lint over the syntax tree, a script
  per property of the tree, each with a fixture it must reject; every link and
  code citation in the docs is resolved on every test run.

The walk-through is **[ARCHITECTURE.md](ARCHITECTURE.md)**; the internals are
under [`docs/internal/`](docs/internal/README.md).

---

## Roadmap

Axle is **pre-1.0**: the language and the library still change between minor
versions, and every breaking change is in the [CHANGELOG](CHANGELOG.md) with
its migration.

| | |
|---|---|
| **Shipped** | Native binaries on Windows, Linux and macOS · the standard library · `axle bench` and `axle profile` · bounded integers (`i32<0..28>`) · annotations (`@layout`, `@float`, `@vectorize`, …) · projects and workspaces · VS Code and JetBrains support |
| **In progress** | The vectoriser and CPU dispatch on more loop shapes · one language server behind both editors · ARM64 as a tested target |
| **Planned** | Macros · GPU kernels (`@gpu`, [specified](docs/internal/gpu/README.md), not coded) · a unit-test framework, a package manager, a debugger · WebAssembly and a browser playground · Android |
| **Not planned** | A garbage collector · lifetime annotations |

Known gaps, bugs and leaks included, are listed openly with a reproduction in
[`.claude/roadmap/`](.claude/roadmap/README.md).

---

## Documentation

[User docs](docs/public/SUMMARY.md) · [Architecture](ARCHITECTURE.md) ·
[Language specification](docs/internal/language.md) ·
[Compiler internals](docs/internal/README.md) ·
[Coding rules](.claude/rules/CONVENTIONS.md) · [Changelog](CHANGELOG.md) ·
[Build on Windows](docs/public/getting-started/build-windows.md)

## Contributing

Read the page of the area you touch, keep errors as typed data, update the page
in the same commit as the behaviour, and bring a test that fails without your
change. The rest is in **[CONTRIBUTING.md](CONTRIBUTING.md)**. Please read the
[Code of Conduct](CODE_OF_CONDUCT.md); security issues go to
[SECURITY.md](SECURITY.md).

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
