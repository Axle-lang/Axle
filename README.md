<div align="center">

# ⚙️ Axle

**A statically-typed language that compiles to native code — TypeScript ergonomics, C-class performance, and memory safety without a garbage collector — ownership checked by the compiler, with no lifetime annotations to write.**

[![Language](https://img.shields.io/badge/language-Rust-orange.svg)](https://www.rust-lang.org/)
[![Backend](https://img.shields.io/badge/backend-LLVM%2018-blue.svg)](https://llvm.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![Tests](https://img.shields.io/badge/tests-400%2B%20sample%20programs-brightgreen.svg)](tests/samples/)

[Quick start](#-quick-start) · [Why Axle?](#-why-axle) · [Language tour](#-a-taste-of-axle) · [Memory model](#-memory-without-a-gc--and-without-lifetime-annotations) · [Tooling](#-tooling) · [Docs](#-documentation)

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
    fn peek() : i32 { return self.n; }
}

fn forge(v: i32) : Box {
    return new Box(v);          // escapes → heap; the CALLER frees it
}

fn main() : i32 {
    let m = forge(7);           // owned result — released at scope exit,
    let r = m.peek();           // buffer included, no `free` to write

    let t : Task<i32> = spawn work(r);     // OS thread, one keyword
    return t.join();
}

fn work(x : i32) : i32 { return x * 6; }
```

No `free`. No `Rc<RefCell<…>>`. No GC pauses. The compiler's escape analysis decides where every value lives, inserts every release, and proves at compile time that nothing is freed twice or used after a move.

---

## 🚀 Quick start

```bash
# 1. Prerequisites: Rust (stable) + LLVM 21
sudo apt-get install llvm-21 llvm-21-dev lld-21 clang-21 build-essential   # Linux
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21

brew install llvm@21 && export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21) # macOS
# Windows → see SETUP-WINDOWS.md

# 2. Build the compiler
git clone https://gitlab.com/axle-lang/axle.git && cd axle
cargo build --release --workspace

# 3. Hello, world
echo 'fn main() : void { Console.println("Hello, World!"); }' > hello.axle
cargo run --release -p axle_cli -- build hello.axle -o hello
./hello
```

Want to look under the hood? Every intermediate stage is one flag away:

```bash
axle build prog.axle --emit={ast,hir,llvm,asm,object,binary}
```

---

## 💡 Why Axle?

| | The usual trade-off | Axle's answer |
|---|---|---|
| **Memory** | GC pauses *or* annotating lifetimes | Compiler-checked **ownership** (move / borrow-escape) + **escape analysis + 4 storage tiers** — deterministic frees, no lifetime annotations |
| **Performance** | Interpreter / JIT warm-up | **Native binaries via LLVM 21** with the full `-O0…-O3` pipeline, SIMD intrinsics, and aggressive metadata (`!tbaa`, `!nonnull`, branch weights) |
| **Ergonomics** | Verbose systems languages | TypeScript-shaped syntax: classes, traits, `match`, nullable types `T \| null` with flow narrowing, `??` / `?.`, string interpolation |
| **Concurrency** | Callback soup or colored functions | `spawn fn(...)` → `Task<T>` → `.join()` over OS threads, `synchronized` blocks, atomics, channels |
| **Errors** | Cryptic compiler output | Every diagnostic carries a span, a message **and an actionable hint**, rendered with source snippets (ariadne) |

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

**Exceptions with typed, hierarchy-aware catches:**

```axle
fn readConfig(path : string) : string ! IOException {
    try {
        let reader = BufferedReader.open(path);   // raises FileNotFoundException
        defer reader.close();                     // LIFO — runs on every exit path
        return reader.readLine();
    } catch e : FileNotFoundException {
        return "{}";                              // subclass catch
    }
}
```

The error set after `:` … `!` is the function's checked-exception contract: every exception a function can raise is attested there (or caught), enforced by sema in user code.

**Nullables that the compiler actually tracks:**

```axle
let cfg : Box | null = lookup();
let v = cfg ?? defaultBox();   // null-coalesce — typed non-null after this
cfg ??= defaultBox();          // assign only when null (short-circuit)
```

**Deterministic cleanup, three ways:**

```axle
fn process(path : string) {
    let f = openFile(path);
    defer f.close();           // LIFO, runs at every return
    // … destructors (`drop()`) and scope-exit frees are automatic
}
```

Plus: structs with value semantics, generics (monomorphised), enums, inheritance + traits, SIMD vector types (`f32x8.fma(...)` → real AVX), `unsafe { }` as a hard gate for raw-pointer work, and a `use std::…` module system with a batteries-included stdlib (collections, io, net, text, time, concurrent…).

The complete spec lives in [`.claude/docs/language.md`](.claude/docs/language.md); the user guide in [`docs/`](docs/src/).

---

## 🧠 Memory without a GC — and without lifetime annotations

The flagship. Sema decides where every allocation lives; codegen transcribes:

| Tier | Chosen when | Cleanup |
|------|------------|---------|
| **Stack** | Escape analysis proves the value local | Frame pop — free |
| **Arena** | Scoped / short-lived (the vast majority) | O(1) bulk reset |
| **Owned heap** | Escapes its frame (returned, stored) | Compiler-inserted free at the owner's scope exit |
| **Shared** | Crosses threads / aliased (`Shared<T>`) | Atomic refcount, `Weak<T>` for cycles |

Ownership is three parameter keywords — borrow (default), `mut`, `own` — checked by a branch-aware flow lattice: use-after-move, double-free, leaked borrows and unbalanced refcounts are **compile errors**, not crashes. Destructors, `defer`, element-wise array teardown and exception-unwind cleanup are all inserted by the compiler and verified by a compile-AND-RUN corpus of 400+ sample programs.

Deep dive: [`.claude/docs/memory/`](.claude/docs/memory/README.md).

---

## 🛠 Tooling

- **LSP server** (`axle-lsp`) — diagnostics as you type, hover with **memory-behaviour insights** (which tier, which ownership), completion, goto/rename across files, inlay hints, semantic highlighting.
- **VS Code extension** ([`editors/vscode/`](editors/vscode/)) — grammar, themes, snippets, walkthrough; speaks to `axle-lsp`.
- **Multi-file projects** — `axle.toml` manifest, `use crate::…` imports, path dependencies.
- **`axle bench` / `axle profile`** — benchmarking + flamegraph harness built in.
- **`axle_doc`** — generates the stdlib API reference straight from doc-comments.

---

## 🏗 How the compiler is built

```
.axle ──lexer──▶ tokens ──parser──▶ AST ──sema──▶ HIR ──codegen──▶ LLVM IR ──lld──▶ native binary
                                         │
                                         └─ ownership · escape · exceptions · types
                                            (every decision is stamped on the HIR)
```

Seventeen Rust crates in a strictly layered workspace (L1 data → L2 front-end → L3 back-end → L4 drivers). The founding contract: **sema decides, codegen transcribes** — the backend never re-derives a semantic fact, which is what keeps the memory model trustworthy. Architecture rules are enforced in CI by a suite of watchdog scripts ([`tools/`](tools/)).

Each crate carries its own README detailing its role, dependencies, public entry points, and invariants:

| Layer | Crate | Role |
|---|---|---|
| **L1** data / core | [`axle_common`](crates/axle_common/) | Shared domain constants, ABI symbol names, limits, `NodeId` |
| | [`axle_diagnostics`](crates/axle_diagnostics/) | `Span` / `SourceMap` / `Diagnostic` / `ErrorCode` |
| | [`axle_ast`](crates/axle_ast/) | AST node definitions + visitor traits |
| | [`axle_hir`](crates/axle_hir/) | Resolved, typed HIR — the sema↔codegen contract |
| **L2** front-end | [`axle_lexer`](crates/axle_lexer/) | Source bytes → `Vec<SpannedToken>` (logos) |
| | [`axle_parser`](crates/axle_parser/) | Tokens → AST (recursive descent + Pratt) |
| | [`axle_sema`](crates/axle_sema/) | AST → HIR + ownership / exception / type / escape analysis |
| **L3** back-end | [`axle_project`](crates/axle_project/) | `axle.toml` + import-graph resolution, shared by CLI & LSP |
| | [`axle_codegen`](crates/axle_codegen/) | HIR → LLVM IR (inkwell) → object → binary (lld) |
| | [`axle_runtime`](crates/axle_runtime/) | `libaxle_runtime.a`: arena, refcount, mutex, exception, FFI |
| | [`axle_stdlib`](crates/axle_stdlib/) | Standard library (`.axle` modules + `#[axle_native]` shims) |
| | [`axle_stdlib_macros`](crates/axle_stdlib_macros/) | `#[axle_native]` proc-macro backing the stdlib FFI layer |
| **L4** drivers | [`axle_cli`](crates/axle_cli/) | The `axle` binary — pipeline orchestration + CLI |
| | [`axle_lsp`](crates/axle_lsp/) | The `axle-lsp` Language Server |
| | [`axle_bench`](crates/axle_bench/) | Benchmark + profile harness (backs `axle bench` / `profile`) |
| | [`axle_doc`](crates/axle_doc/) | Stdlib doc-comment extractor → docs-site reference pages |
| _(outside workspace)_ | [`axle_fuzz`](crates/axle_fuzz/) | Nightly-only `cargo-fuzz` harnesses for the front-end + runtime |

Full internals documentation — written to be read before the code — under [`.claude/docs/`](.claude/docs/README.md).

---

## 📚 Documentation

| | |
|---|---|
| **User guide** (install, tour, memory, errors, stdlib) | [`docs/src/`](docs/src/) — source for the docs site (`web/`, SvelteKit → Cloudflare Pages) |
| **Language spec** | [`.claude/docs/language.md`](.claude/docs/language.md) |
| **Compiler internals** (pipeline, sema, codegen, memory, LSP…) | [`.claude/docs/`](.claude/docs/README.md) |
| **Stdlib API reference** | [`docs/src/stdlib/reference/`](docs/src/stdlib/) (generated) |
| **Windows setup** | [SETUP-WINDOWS.md](SETUP-WINDOWS.md) |

---

## 🤝 Contributing

The repo is specification-first and heavily gated:

1. Read the matching spec under [`.claude/docs/`](.claude/docs/README.md) before touching an area.
2. Conventions live in [`.claude/rules/CONVENTIONS.md`](.claude/rules/CONVENTIONS.md) — errors as typed data (no `panic!`/`unwrap`), exhaustive matches, files ≤ 450 lines, single source of truth for every shared constant.
3. Definition of done: `cargo fmt --check` + `clippy -D warnings` + `cargo test --workspace` + every [`tools/check_*.sh`](tools/) + the compile-and-run sample corpus — all green.

Open work is tracked in [`.claude/roadmap/remaining.md`](.claude/roadmap/remaining.md).

---

## 📄 License

[MIT](LICENSE)
