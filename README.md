<div align="center">

# ⚙️ Axle

**A statically-typed language that compiles to native code — TypeScript-shaped syntax, C-class performance, and memory safety without a garbage collector and without lifetime annotations. The compiler proves ownership; you write none of it.**

[![LLVM](https://img.shields.io/badge/backend-LLVM%2021-blue.svg)](https://llvm.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![Corpus](https://img.shields.io/badge/corpus-1400%2B%20sample%20programs-brightgreen.svg)](tests/samples/)
[![Version](https://img.shields.io/badge/version-0.18.1-informational.svg)](CHANGELOG.md)
[![Status](https://img.shields.io/badge/status-pre--1.0-orange.svg)](.claude/roadmap/README.md)

[Quick start](#-quick-start) · [Why Axle?](#-why-axle) · [Language tour](#-a-taste-of-axle) · [Memory](#-memory-without-a-gc--and-without-lifetime-annotations) · [Performance](#-performance-is-a-design-goal-not-an-afterthought) · [Concurrency](#-concurrency-two-worlds) · [Errors](#-errors-typed-and-never-silent) · [Stdlib](#-standard-library) · [Tooling](#-tooling) · [Architecture](ARCHITECTURE.md) · [Docs](#-documentation)

</div>

---

```axle
class Box {
    data: i32[],
    n: i32,
    constructor(v: i32) {
        self.data = malloc<i32>(4);
        self.data[0] = v;
        self.n = v;
    }
    pub fn peek(self) : i32 { return self.n; }
}

fn forge(v: i32) : Box {
    return new Box(v);          // escapes → heap; the CALLER owns it
}

fn main() : i32 {
    let m = forge(7);           // owned result — released at scope exit,
    let r = m.peek();           // its buffer included, no `free` to write

    let t : Future<i32> = spawn work(r);     // a task, one keyword
    return await t;                        // and one verb to consume it
}

fn work(x : i32) : i32 { return x * 6; }
```

No `free`. No `Rc<RefCell<…>>`. No GC pauses. The compiler's escape analysis decides where every value lives, inserts every release, and proves at compile time that nothing is freed twice or used after a move.

---

## 🎯 The idea

Systems languages make you choose. C and C++ hand you the machine — and the footguns: manual `free`, dangling pointers, undefined behaviour. Rust closes the safety gap but charges it back in lifetime annotations and a borrow checker you argue with. High-level languages are a joy to write but tax every run with a garbage collector and its pauses.

Axle's bet is that you shouldn't have to choose. It reads like a high-level language — classes, generics, `match`, nullable types, string interpolation — and compiles to a native binary with no runtime and no GC. The safety Rust spells out in lifetimes, Axle *infers*: the compiler runs the ownership and escape analysis for you and writes every `free` itself. Low-level output, high-level source, and nothing in between to fight.

---

## 🚀 Quick start

```bash
# 1. Prerequisites: Rust (stable) + LLVM 21
sudo apt-get install llvm-21 llvm-21-dev lld-21 clang-21 build-essential   # Linux
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21

brew install llvm@21 && export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21) # macOS
# Windows → see SETUP-WINDOWS.md

# 2. Build the compiler
git clone <repository-url> && cd axle
cargo build --release --workspace          # → target/release/axle

# 3. Hello, world
echo 'fn main() : void { println("Hello, World!"); }' > hello.axle
axle build hello.axle -o hello && ./hello
```

Anything bigger than one file is a project — a manifest, a `src/`, and path dependencies:

```bash
axle new myapp && cd myapp
axle run                      # build and run the current project
axle check                    # semantics only, no code generation
axle fmt                      # format in place (--check to verify)
```

Every intermediate stage of the pipeline is one flag away — including the IR **exactly as codegen emits it**, before LLVM has had the chance to make it look better than it is:

```bash
axle build prog.axle --emit={ast,hir,llvm,llvm-raw,bitcode,asm,object,header,binary}
axle build prog.axle --target aarch64-apple-darwin --target-features +neon
```

---

## 💡 Why Axle?

| | The usual trade-off | Axle's answer |
|---|---|---|
| **Memory** | GC pauses *or* hand-annotated lifetimes | Compiler-checked **ownership** (borrow / `mut` / `own`) + **escape analysis across 4 storage tiers** — deterministic frees, zero lifetime syntax to write |
| **Performance** | Interpreter / JIT warm-up | **Native binaries through LLVM 21** with the full `-O0…-O3` pipeline, SIMD intrinsics, and aggressive metadata (`!tbaa`, `!nonnull`, branch weights) |
| **Ergonomics** | Verbose systems languages | TypeScript-shaped syntax: classes, traits, generics, `match`, nullable `T \| null` with flow narrowing, `??` / `?.`, string interpolation |
| **Concurrency** | Callback soup *or* colored functions | `spawn f(...)` → `Future<T>` on a stack the runtime owns **and** `async fn` → `Future<T>` over an event loop, one handle type for both |
| **Errors** | Cryptic compiler output | Every diagnostic carries a source span, a plain-language message **and an actionable hint** — and every exception a function can raise is attested in its type |

---

## ✨ A taste of Axle

**Pattern matching with ranges:**

```axle
fn classify(x : i32) : string {
    return match x {
        0       => "zero",
        1..=10  => "small",
        _       => "large",
    };
}
```

**Nullables the compiler actually tracks:**

```axle
let cfg : Box | null = lookup();
let v = cfg ?? defaultBox();   // null-coalesce — typed non-null after this
cfg ??= defaultBox();          // assign only when null (short-circuit)
```

**Methods on the values they are about — no utility class to route through:**

```axle
let r = (-9.0).abs().sqrt();          // 3.0
println("root = ${r.toString()}");    // `println` is in the prelude, bare
```

**SIMD that lowers to real vector instructions:**

```axle
let a : f64x4 = f64x4.splat(2.0);    // one scalar, broadcast to 4 lanes
let b : f64x4 = f64x4.load(buf, 0);  // 4 lanes from a f64[], at offset 0
let c = a.fma(b, a);                 // a*b + a, fused → a single AVX vfmadd
```

Plus: structs with value semantics, monomorphised generics, enums, inheritance + traits, `for … of` iteration, `defer` for LIFO cleanup, `unsafe { }` as a hard gate for raw-pointer work, `extern "C"` in both directions, and a `use std::…` module system over a batteries-included [standard library](#-standard-library).

The full language specification lives in [`.claude/docs/language.md`](.claude/docs/language.md); the reader-facing tour is [`docs/src/language/tour.md`](docs/src/language/tour.md).

---

## 🧠 Memory without a GC — and without lifetime annotations

The flagship. **Sema decides where every allocation lives; codegen only transcribes.**

| Tier | Chosen when | Cleanup |
|------|------------|---------|
| **Stack** | Escape analysis proves the value stays local | Frame pop — free |
| **Arena** | Scoped / short-lived (the common case) | O(1) bulk reset |
| **Owned heap** | Escapes its frame (returned, stored) | Compiler-inserted free at the owner's scope exit |
| **Shared** | Crosses threads / aliased (`Shared<T>`) | Refcount — atomic for a class that can reach another thread, plain otherwise; `Weak<T>` for cycles |

Ownership is **three parameter keywords** — borrow (the default), `mut`, `own` — checked by a branch-aware flow lattice. Use-after-move, double-free, leaked borrows and unbalanced refcounts are **compile errors**, not runtime crashes. Destructors (`drop()`), `defer` blocks, element-wise array teardown, and exception-unwind cleanup are all inserted by the compiler.

And the guarantee is tested by *running*, not by inspection: the sample corpus is compiled **and executed**, at every optimisation level, with its exit code asserted. A double-free or a missed release shows up as a wrong answer or a crash — which is what makes the corpus a tripwire rather than a formality.

Deep dive: [`.claude/docs/memory/`](.claude/docs/memory/README.md).

---

## 🏎 Performance is a design goal, not an afterthought

Speed isn't bolted on at `-O3` — it's designed in, and the discipline is always the same: **measure first, read the emitted IR, and fix the missing fact in sema** rather than hack the backend. Because every semantic fact is stamped on the HIR, the optimiser sees everything the front end proved.

- **LLVM 21** with the full `-O0…-O3` pipeline and aggressive metadata (`!tbaa`, `!nonnull`, branch weights).
- **Bounds-check elision** driven by sema — when the range analysis proves an index in-bounds, no runtime guard is emitted at all.
- **SIMD** — explicit `f64x4` / `f32x8` types plus an auto-vectoriser that rewrites scalar loops to vector IR.
- **No GC, four memory tiers** — arena allocation is an O(1) bulk reset; stack-resident values cost nothing to reclaim.

The harness is built in, so the numbers are reproducible on your own machine — including a head-to-head against the C++ and Rust versions of the same program:

```bash
axle bench prog.axle                           # time it (optionally against C++ / Rust)
axle profile prog.axle                         # flamegraph the hot paths (Linux + perf)
axle build prog.axle --timings --alloc-stats   # per-phase compile time, then an allocation tally
```

---

## ⚡ Concurrency: two worlds

Axle runs two concurrency backings behind **one** handle type, `Future<T>`, sharing one `i64` handle space — so the two compose without ceremony and one verb consumes both.

**Tasks** — `spawn` any call, get a typed `Future<T>`, `await` it:

```axle
fn main() : i32 {
    let a : Future<i32> = spawn heavy(21);   // runs on a stack the runtime owns
    let b : Future<i32> = spawn heavy(21);   // ...alongside the first
    return await a + await b;              // 42
}

fn heavy(x : i32) : i32 { return x * 2; }
```

**Async** — `async fn` mints the same `Future<T>` handle, driven by the built-in event loop; `await` suspends without blocking a thread:

```axle
async fn work(x : i32) : i32 {
    await Async::sleep(1);         // suspends the coroutine, frees the thread
    return x * 2;
}

fn main() : i32 {
    let t : Future<i32> = work(21);
    return await t;                // driven on the event loop → 42
}
```

A `Thread` is the third handle and the only one with a blocking verb — `Thread::run(f, args…)` gives a `Thread` you consume with `.join()`, never with `await`. `synchronized` blocks, atomics, and channels round out the model. Which execution backing answers a consume — the pooled stack or the coroutine state machine — is a property of the handle, not of the site consuming it: sema stamps no choice on the `await`, codegen emits one call, and the runtime reads the handle's own entry to decide.

Details: [`.claude/docs/concurrency/`](.claude/docs/concurrency/README.md).

---

## 🚨 Errors: typed, and never silent

A function's exception contract is part of its type, after `!`:

```axle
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
        return 0;                          // hierarchy-aware: also catchable as `Exception`
    }
}
```

Every exception a function can raise is **attested** in the `! E` clause, or caught. In user code this non-silence is total — sema rejects an unhandled, unattested throw. Catches are hierarchy-aware (a `catch` on a base type catches its subclasses), and `defer` guarantees LIFO cleanup on every path, including unwind.

The same standard applies to the compiler's own output. Every diagnostic is rendered with [ariadne](https://github.com/zesterer/ariadne) and carries a span, a plain-language message, and a hint you can act on:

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

The catalogue of `E0xxx` codes lives in [`.claude/docs/errors/`](.claude/docs/errors/README.md).

---

## 📦 Standard library

Written in Axle itself (`.axle` modules) over a thin `#[axle_native]` FFI layer:

| Module | What's inside |
|---|---|
| `collections` | `ArrayList`, `HashMap`, `HashSet` |
| `io` | files, paths, streams |
| `net` | TCP sockets, DNS, an HTTP client with async verbs |
| `text` | string building, formatting, regex |
| `time` | instants, durations, clocks |
| `concurrent` | `Thread`, locks, channels, atomics, latches, semaphores |
| `numeric` | numeric helpers, math |
| `sys` | environment, process, CLI arguments, system info |
| `ffi` | the single libc / libm binding surface |
| `core` / `lang` | the built-in prelude types |

```axle
use std::collections::HashMap;

fn scores() : i32 {
    let m = new HashMap<string, i32>();   // type inferred from `new`
    m.put("alice", 10);
    m.put("bob", 20);
    return (m.get("alice") ?? 0) + (m.get("bob") ?? 0);   // 30 — get() returns a nullable
}
```

The API reference is generated straight from doc comments by [`axle_doc`](crates/7-dev/axle_doc/).

---

## 🛠 Tooling

- **LSP server** (`axle-lsp`) — diagnostics as you type, hover with **memory-behaviour insight** (which tier, which ownership a value gets), completion, goto/rename across files, inlay hints, semantic highlighting.
- **VS Code extension** ([`editors/vscode/`](editors/vscode/)) — grammar, themes, snippets, walkthrough; speaks to `axle-lsp`.
- **Source formatter** ([`axle_fmt`](crates/6-tools/axle_fmt/)) — a Prettier-style pretty-printer, wired into `axle fmt`.
- **Multi-file projects** — an `axle.toml` manifest, `use crate::…` imports, path dependencies, and native-library linking (`--link-lib`).
- **Cross-compilation** — `--target`, `--target-cpu`, `--target-features`, with an unrecognised triple rejected before codegen runs.
- **`axle bench` / `axle profile`** — a benchmarking and flamegraph harness, built in.
- **Doc integrity** ([`axle_doccheck`](crates/7-dev/axle_doccheck/)) — every link, anchor, repository path and code citation is resolved on every test run, across both documentation trees, the crate READMEs, the top-level pages and every Rust comment. A page that lies fails the build.

---

## 🏗 How the compiler is built

```
.axle ──lexer──▶ tokens ──parser──▶ AST ──sema──▶ HIR ──codegen──▶ LLVM IR ──lld──▶ native binary
                                         │
                                         └─ ownership · escape · exceptions · types
                                            (every decision is stamped on the HIR)
```

Twenty-six Rust crates in a strictly layered workspace (**L0** kernel → **L1** data → **L2** front end → **L3** back end → **L4** drivers), plus `axle_fuzz` outside it. The founding contract — **sema decides, codegen transcribes** — means the backend never re-derives a semantic fact, which is what keeps the memory model trustworthy. The layering and the anti-drift invariants are enforced on every build, split by what each one is a property *of*: an invariant about the code is a rule of [`axle_internal_lint`](crates/7-dev/axle_internal_lint/), asked of the syntax tree so a reformatting cannot hide a violation; an invariant about the tree around it is a script under [`tools/watchdogs/`](tools/watchdogs/). Both are paired with a fixture they *must* reject — a gate nobody has seen fail is not a gate.

A full walk-through of the layers, the crates, and the pipeline is in **[ARCHITECTURE.md](ARCHITECTURE.md)**; the internals documentation — written to be read *before* the code — lives under [`.claude/docs/`](.claude/docs/README.md).

---

## 📚 Documentation

| | |
|---|---|
| **User documentation** (tour, recipes, stdlib, interop) | [`docs/src/`](docs/src/SUMMARY.md) |
| **Architecture** (pipeline, crates, layering) | [ARCHITECTURE.md](ARCHITECTURE.md) |
| **Language spec** | [`.claude/docs/language.md`](.claude/docs/language.md) |
| **Compiler internals** (sema, codegen, memory, concurrency, LSP…) | [`.claude/docs/`](.claude/docs/README.md) |
| **Coding constitution** (the rules the code obeys) | [`.claude/rules/CONVENTIONS.md`](.claude/rules/CONVENTIONS.md) |
| **Release notes** | [CHANGELOG.md](CHANGELOG.md) |
| **Open work** | [`.claude/roadmap/`](.claude/roadmap/README.md) |
| **Windows setup** | [SETUP-WINDOWS.md](SETUP-WINDOWS.md) |

---

## 🤝 Contributing

Axle is specification-first and heavily gated. In short: read the spec for the area you're touching, keep errors as typed data (no `panic!` / `unwrap` in production), update the page in the *same* commit as the behaviour it describes, and make sure the full gate suite is green before you push.

The complete workflow — prerequisites, how to run the tests and `tools/watchdogs/check_*.sh`, the definition of done, and where the specs live — is in **[CONTRIBUTING.md](CONTRIBUTING.md)**. Please also read our [Code of Conduct](CODE_OF_CONDUCT.md). Security issues: see [SECURITY.md](SECURITY.md).

Open work is tracked in [`.claude/roadmap/`](.claude/roadmap/README.md) — seven thematic ledgers (bugs, features, perf, refactor, tooling, docs, reference) addressed by stable `§N.M` ids.

---

## 📄 License

[MIT](LICENSE) © the Axle authors.
