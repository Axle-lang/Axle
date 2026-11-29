# Complete guide — Performance, LLVM Inspection and Debugging in Axle

> Last review: 2026-11-29

> **Audience**: you, Claude Code, and any Axle contributor.
> **Scope**: everything that explains why an Axle program compiles and runs the way it does, and how to investigate when something goes wrong.
>
> **System prerequisites**: `llvm` **21** (the version `inkwell` requires — see `LLVM_SYS_211_PREFIX` in `CLAUDE.md`; an `opt`/`llc` from another version reads the bitcode but does not always read the recent attributes), `clang`, `opt`, `llc`, `lli` in `$PATH`. On macOS: `brew install llvm`. On Linux: `apt install llvm clang llvm-dev`. On Windows: WSL2 is recommended for the analysis tooling.

---

## Table of contents

**Part I — Inspecting the compiler**

1. [The CLI inspection flags](#1-cli-state)
3. [Reading the LLVM IR output](#3-ir-reading)
4. [Reading the assembly output](#4-asm-reading)
5. [Dumping the intermediate HIR](#5-hir-dump)
6. [Dumping the AST](#6-ast-dump)

**Part II — Performance analysis**

7. [Measurement tools — `axle bench`, hyperfine, wrk, perf](#7-measurement)
8. [Runtime profiling — perf, callgrind, samply](#8-profiling)
9. [Flamegraphs — `axle profile`](#9-flamegraphs)
10. [Hardware counters — what they mean](#10-hw-counters)
11. [Comparing Axle and Rust/Zig on the same benchmark](#11-comparison)

**Part III — Debugging**

12. [Debugging the compiler (Rust side)](#12-debug-compiler)
13. [Debugging compiled Axle programs](#13-debug-axle-programs)
14. [GDB and LLDB with Axle binaries](#14-gdb-lldb)
15. [Valgrind and sanitizers](#15-valgrind-sanitizers)
16. [When LLVM verification fails](#16-llvm-verify)
17. [Diagnosing runtime crashes](#17-runtime-crashes)

**Part IV — Claude Code workflow**

18. [Effective prompts for performance investigation](#18-claude-perf)
19. [Effective prompts for compiler bugs](#19-claude-bug)
20. [Session type "minimal reproduction"](#20-mrepro)

**Part V — Appendices**

21. [Known optimisation checklist](#21-opt-checklist)
22. [Anti-patterns to avoid](#22-antipatterns)
23. [Useful external links](#23-links)

---

# Part I — Inspecting the compiler

<a id="1-cli-state"></a>

## 1. The CLI inspection flags

`axle build` accepts `--emit=<kind>` with eleven values (`cli_args.rs:23-51`): `binary` (default), `llvm`, `llvm-raw`, `bitcode`, `asm`, `object`, `hir`, `ast`, `header`, `decisions` (the decision journal) and `checks` (the bounds-check inventory). It also takes `-O <0..3>`, `--timings`, `-v`, `--target`, `--target-cpu`, `--target-features`, `--pie`, `--alloc-stats`, `--incremental` and `--features`. Run `axle build --help` for the up-to-date list.

**Two distinctions that decide what you look at**:

- `--emit=llvm-raw` outputs the IR **exactly as codegen emits it, before any LLVM pass**; `--emit=llvm` outputs the IR **after** the pipeline. From `-O1` upward the pipeline runs `always-inline,inline,mem2reg,sroa,early-cse,simplifycfg` (`axle_codegen/src/config.rs:222`), so the memory-SSA that codegen emits on purpose (bindings, counters, `match` merges) is already promoted in a `--emit=llvm` from `-O1` on. At `-O0` the pass spec is empty and no pass runs. An audit that counts `alloca`s must say which of the two it reads.
- The **default of `-O` is 1**, not 0: `-O 0` runs neither the optional HIR transforms nor any LLVM pass, and it is the level at which to ask "is an optimisation responsible?".

**There is no `-g` flag.** Debug symbols are driven by the environment variable `AXLE_DEBUG_INFO` (`binary/linker/flags.rs:22`). When it is set, the link keeps `.symtab` (`--strip-debug` instead of `--strip-all`, `binary/linker/argv.rs:124`) and, on Windows, asks for a `.pdb` (`binary/linker/flags.rs:62`). `axle profile` sets it itself (`axle_bench/src/profile/compile.rs:34`). There is also no `--no-strip` and no `--sanitize`.

**Common workflows**:

```bash
# LLVM IR after the pass pipeline
axle build foo.axle --emit=llvm -o foo.ll

# LLVM IR as codegen emits it, before any pass
axle build foo.axle --emit=llvm-raw -o foo.raw.ll

# Native assembly
axle build foo.axle --emit=asm -O3 -o foo.s

# Pretty-printed HIR (§5)
axle build foo.axle --emit=hir

# AST debug print
axle build foo.axle --emit=ast

# Optimised binary, symbols kept
AXLE_DEBUG_INFO=1 axle build foo.axle -O3 -o foo

# Pipeline timings
axle build foo.axle --timings

# Allocation count of the produced program (it costs time:
# do not time with it)
axle build foo.axle --alloc-stats
```

Sections §3-§11 below explain how to **read** this output.

---

<a id="3-ir-reading"></a>

## 3. Reading the LLVM IR output

### 3.1. Structure of a `.ll` file

```llvm
; ModuleID = 'hello'
source_filename = "hello"
target datalayout = "..."
target triple = "x86_64-unknown-linux-gnu"

; ─── Type declarations ─────────────────────────────────
%TreeNode = type { ptr, ptr }          ; struct TreeNode { left, right }

; ─── External runtime declarations ─────────────────────
declare void @axle_refcount_increment(ptr)
declare void @__axle_stdlib_io_println(ptr)
declare ptr @axle_arena_allocate(i64)

; ─── User functions ────────────────────────────────────
define ptr @bottomUpTree(i32 %depth) {
entry:
  %d.alloca = alloca i32, align 4
  store i32 %depth, ptr %d.alloca
  %cmp = icmp sle i32 %depth, 0
  br i1 %cmp, label %then, label %else

then:
  %node = call ptr @axle_arena_allocate(i64 16)
  ret ptr %node

else:
  ; ... recursive case
  ret ptr %node2
}

define i32 @main() {
entry:
  ...
  ret i32 0
}
```

### 3.2. Reading the output — points of attention, by priority

#### 3.2.1. Check the allocations

**Look for**: `@malloc`, `@axle_arena_allocate`, `@axle_shared_alloc`, `alloca`.

- `alloca` = stack allocation. **Free** (a pointer and an offset). Very fast.
- `call @axle_arena_allocate(i64 N)` = arena. **~1-5 cycles** (a pointer bump).
- `call @malloc(i64 N)` = general heap. **~50-200 cycles** (freelist search).
- `call @axle_shared_alloc(i64 N)` = refcounted heap. `malloc` plus initialisation of a 16-byte header.

**Warning sign**: a `call @malloc` in a hot loop on a TreeNode when you wrote `arena TreeNode()`. It means escape analysis escalated to the heap. Either there is a bug on the sema side, or the escape is legitimate (the node really is captured).

#### 3.2.2. Check the refcounts

**Look for**: `axle_refcount_increment`, `axle_refcount_decrement`.

If your code does **not** explicitly manipulate `shared<T>`, these calls should **not** appear. If you see them on every binding of an `ArenaRef<T>` (for example when you assign a field), **that is a bug**: the arena should not trigger any refcount.

#### 3.2.3. Check the inlining

**Look for**: `call`s with short names that recur in a loop.

Anti-pattern:
```llvm
loop:
  %t1 = call i32 @getLeft(ptr %node)    ; ← short method not inlined
  %t2 = call i32 @getRight(ptr %node)
  ...
  br label %loop
```

Versus a well-inlined loop (target):
```llvm
loop:
  %t1.ptr = getelementptr %TreeNode, ptr %node, i32 0, i32 0
  %t1 = load ptr, ptr %t1.ptr
  %t2.ptr = getelementptr %TreeNode, ptr %node, i32 0, i32 1
  %t2 = load ptr, ptr %t2.ptr
  ...
```

Trivial getters and setters **must** be inlined, and the mechanism is already in place: `hir_analyses/dispatch/inline_decision.rs` stamps `InlineHint::Always` on every non-recursive, non-arena body of at most 16 statements (`INLINE_ALWAYS_STMT_THRESHOLD`, `axle_common/src/limits.rs:228`), and LLVM's `AlwaysInliner` runs from `-O1`. A getter that is not inlined is therefore not a missing attribute: it is a body that missed the stamp. Look at why in `inline_decision.rs`, rather than adding an `alwaysinline` by hand.

#### 3.2.4. Check the bounds checks

**Look for**: `axle_panic_oob` (the real symbol, `axle_common::abi::symbol::PANIC_OOB`), `@llvm.trap`, and conditional branches before each `getelementptr`.

```llvm
; Anti-pattern: bounds check on every access
%idx_ok = icmp ult i32 %i, %arr.len
br i1 %idx_ok, label %ok, label %panic
panic:
  call void @axle_panic_oob(i64 %i, i64 %arr.len)
  unreachable
ok:
  %elem = load i32, ptr %elem_ptr
```

In a `for i in 0..arr.len` loop, LLVM should eliminate the check (it is loop-invariant). If you see it **inside** the loop, something is wrong:
- Either your IR does not carry enough information for LLVM to conclude.
- Or `arr.len` can change (the array is mutated inside the loop).
- Or `-O` is too low (O0 does not do this).

Switch to `-O2` and look again. If the check disappears, the optimisation was simply missing.

#### 3.2.5. Check the function attributes

**Look for**, at the end of the `.ll`: `attributes #0 = { ... }`.

The attributes you **want** to see on the right functions:
- `noinline`: never. If you see one, investigate.
- `alwaysinline`: on trivial accessors.
- `nounwind`: on everything that cannot throw.
- `readnone` / `readonly`: on pure functions — enables large-scale optimisation.
- `noreturn`: on `exit`, `panic`, `throw`.

Missing them **deprives LLVM of information** it would have exploited.

### 3.3. Useful commands on a `.ll`

```bash
# Run the optimisation passes and emit the result
opt -O3 -S hello.ll -o hello-opt.ll

# Just check that the IR is valid
opt -verify -S hello.ll -o /dev/null

# See the optimisation passes at work (verbose)
opt -O3 -debug-pass-manager hello.ll -o /dev/null 2>&1 | head -50

# Pass statistics (how many instructions before/after)
opt -O3 -stats hello.ll -o /dev/null 2>&1

# CFG analysis (control-flow graph)
opt -dot-cfg hello.ll
# Generates .dot files → render with graphviz:
dot -Tpng .main.dot -o cfg.png

# Diff before/after one specific optimisation
opt -S -inline hello.ll -o after-inline.ll
diff hello.ll after-inline.ll | less
```

### 3.4. Learning resources

The book **"LLVM Essentials"** by Bhakar/Bhatia, or the official LangRef documentation: https://llvm.org/docs/LangRef.html.

To get started quickly: read 10-15 `.ll` files produced by `axle build --emit=llvm` on simple programs. The IR becomes familiar after about one week of regular exposure.

---

<a id="4-asm-reading"></a>

## 4. Reading the assembly output

Assembly is what the CPU actually sees. It is the last line of defence when you want to understand a performance problem.

### 4.1. Invocation

```bash
axle build --emit=asm -O3 hello.axle       # once the flags are in place
# or with llc:
axle build --emit=bitcode hello.axle
llc -O3 -filetype=asm hello.bc -o hello.s
```

### 4.2. Reading a fragment — what to look for

```asm
.globl bottomUpTree
bottomUpTree:
    push    rbp
    mov     rbp, rsp
    sub     rsp, 16
    ...
    call    axle_arena_allocate    ; ← allocation
    mov     qword ptr [rax], 0     ; ← init left pointer
    mov     qword ptr [rax+8], 0   ; ← init right pointer
    ...
    ret
```

### 4.3. Concrete signals

#### 4.3.1. Too many `mov`s between registers and the stack

```asm
    mov     rax, qword ptr [rbp-8]   ; load from stack
    add     rax, 1
    mov     qword ptr [rbp-8], rax   ; store back
    mov     rax, qword ptr [rbp-8]   ; ← re-load ! anti-pattern
```

This is **register pressure** or an unoptimised `-O0` build. At `-O2+`, values should stay in registers for as long as possible.

#### 4.3.2. Unnecessary function calls

Search for `call`s to a stdlib name (e.g. `call __axle_stdlib_io_println`). Each `call` costs:
- Push/pop of callee-saved registers.
- Save/restore of the frame pointer.
- A potential branch mispredict.

If `println` is called **in a hot loop** to emit 10 characters, you lose ~80% of the time to call overhead. **Buffer it.**

#### 4.3.3. Vector instructions (SIMD)

Look for `vaddpd`, `vmulpd`, `vpaddq`, `xmm*`, `ymm*`, `zmm*`.

On compute-bound code (mandelbrot, nbody) you **want** to see SIMD. If there is none, LLVM did not vectorise. Common causes:
- A loop whose count is not known at compile time.
- Non-contiguous memory accesses.
- Data dependencies (each iteration uses the previous one).
- Unaligned types.

By default the codegen builds for the **portable baseline of the target**, not for the build machine. `--target-cpu` and `--target-features` override that baseline; `--target-cpu native` asks for the machine doing the compilation. Host tuning is refused on a default build and on a cross target (`compiler/pipeline.rs:248-277`, `host_tuning` and `default_cpu_attrs`). There is no `-mcpu`. If `-O3` still does not vectorise, investigate deeper: sema vectorisation is `hir_passes/loops/auto_vectorize`, gated by `legality.rs`.

#### 4.3.4. Branches in hot loops

The `jne`, `je`, `jge` instructions in a loop are **branches** the CPU has to predict. A misprediction costs ~15 cycles. In a tight loop running at 1 cycle per iteration, one misprediction every 15 iterations doubles the time.

Solution: make the branch predictable (sort the data first, stable patterns), or go **branchless** (use `cmov`, `sbb`, bit tricks).

### 4.4. Comparing Axle and Rust asm

A remarkably effective technique: write **the same algorithm** in Axle and in Rust, emit the asm of both, and compare them with `vimdiff` or `delta`. Concrete differences speak louder than any profiling.

```bash
axle build --emit=asm -O3 fib.axle   -o fib-axle.s
rustc          --emit=asm -O     fib.rs      -o fib-rust.s

delta fib-axle.s fib-rust.s
```

---

<a id="5-hir-dump"></a>

## 5. Dumping the intermediate HIR

The HIR is the representation after sema. If codegen produces strange code, **90% of the time the HIR already contains the anomaly**. Better to see it early.

### 5.1. HIR pretty-printer — shipped

The dedicated HIR pretty-printer lives in `axle_sema::pretty::pretty_hir` (`axle_sema/src/pretty/hir_dump/mod.rs:34`) and is wired to `axle build --emit=hir` (`axle_cli/src/pipeline/emit.rs:356`). One line per statement, one per expression, types rendered through `pretty_type` (`Array<i32>`, `Point*`), infix operators, IDs `local#N` / `param#N` / `field#N`.

Example output:

```
hir_program {
  types: [
    TypeId(0): Struct { name: "Point", fields: [x: i32, y: i32], implements: 0 ifaces },
  ],
  functions: [
    0: f {
      params: [n: i32 (Borrowed)]
      returns: i32
      body:
        let x : i32 = 7;
        return local#0;
    },
  ],
}
```

### 5.2. HIR invariants to check by eye

When you read a HIR dump, these points deserve attention:

- **Every expression has a resolved `ty`** — no `HirType::Unit` on an expression that should return something.
- **Every `Call` has a resolved `target`** — no `HirCallTarget::Function(FunctionId(99999))` pointing at something that does not exist.
- **`HeapAlloc` vs `ArenaAlloc` vs `StackAlloc`** — they must match your source syntax (`new` / `arena` / escape-promoted).
- **No `Error` nodes** — if you see a `HirExpr::Error`, sema let through something it should have rejected.
- **`throws` is propagated** — a function that calls a throwing fn should itself declare `throws` or catch the exception.

### 5.3. HIR snapshot for regression tests

A very useful technique: `cargo insta` to snapshot-test the HIR:

```rust
#[test]
fn hir_snapshot_hello() {
    let source = include_str!("../samples/hello.axle");
    let (_, typed) =
        front::run_analysis_pipeline(source, "hello.axle", opt_level, &target_facts, &prof);
    insta::assert_snapshot!(axle_sema::pretty::pretty_hir(typed.hir.as_ref().unwrap()));
}
```

Result: `hir_snapshot_hello.snap` is versioned. Any change that alters the HIR produced is visible in the git diff — **impossible to miss in review**.

---

<a id="6-ast-dump"></a>

## 6. Dumping the AST

Less often useful than the HIR, but occasionally indispensable:
- A parsing bug (some expressions misread).
- Syntactic ambiguity (operators, precedence).
- A mismatch between what you wrote and what the parser saw.

Today `{:#?}` on `Program` does the job. It is a flag of `build`, not of `check`: `axle check` accepts `--target`, `--features` and `--deep` (which also lowers the program to LLVM IR and verifies it, without writing anything):

```bash
axle build --emit=ast hello.axle
```

**Too verbose** in practice (each `Span` is printed over 5 lines). A more compact AST pretty-printer would be welcome, but it is rarely critical.

To investigate the parser without a full AST dump, **`axle_parser` (`crates/1-frontend/axle_parser`) exposes tests** such as `let tokens = tokenize(src)` → inspect the tokens. That is usually enough.

---

# Part II — Performance analysis

<a id="7-measurement"></a>

## 7. Measurement tools

### 7.0. `axle bench` — the built-in harness

Before reaching for hyperfine there is `axle bench` (`axle_cli/src/commands/bench.rs`, engine `crates/6-tools/axle_bench/`): it compiles, warms up, measures, and can compare against the same sources written in another language.

```bash
# Sweeps O0..O3 in one invocation (omit -O)
axle bench prog.axle

# One level, 30 measured runs after 5 warm-up runs
axle bench prog.axle -O 3 --runs 30 --warmup 5

# Time budget rather than a number of runs
axle bench prog.axle --min-seconds 10

# Compare against prog.cpp / prog.rs placed alongside
axle bench prog.axle --compare cpp,rust

# Structured report
axle bench prog.axle --format json --output report.json
```

`--compare` reads `<stem>.cpp` / `<stem>.rs` next to the input unless `--cpp-source` / `--rust-source` name the file, and skips with a warning if the compiler or the source is missing. `--min-seconds` sizes the number of runs from the warm-up timings (capped at 5000).

### 7.1. hyperfine — to compare binaries already built

```bash
cargo install hyperfine
# or: brew install hyperfine / apt install hyperfine
```

**Usage**:

```bash
hyperfine --warmup 3 --runs 20 \
    './program-axle' \
    './program-rust' \
    './program-zig'
```

Output:

```
Benchmark 1: ./program-axle
  Time (mean ± σ):      124.3 ms ±   3.2 ms
  Range (min … max):    119.8 ms … 131.4 ms    20 runs

Benchmark 2: ./program-rust
  Time (mean ± σ):      156.1 ms ±   2.1 ms
  Range (min … max):    153.0 ms … 160.7 ms    20 runs

Summary
  './program-axle' ran
    1.26 ± 0.04 times faster than './program-rust'
```

**Good practice**:
- Always `--warmup 3` at least (avoid a cold cache).
- `--runs 20+` for meaningful statistics.
- Close other applications while benchmarking.
- Constant CPU cooling (no throttling).
- If variance is above 5%, investigate (another process, I/O).

### 7.2. `time` and `/usr/bin/time` (POSIX)

Minimal version:

```bash
time ./program
```

Richer version (`/usr/bin/time -v` on Linux):

```bash
/usr/bin/time -v ./program
```

Gives **peak memory (RSS), page faults, context switches, I/O waits**. Useful for profiling memory without a heavier tool.

### 7.3. Compiler benchmark vs runtime benchmark

**Be careful to distinguish**:
- `hyperfine 'axle build foo.axle'` measures the **compilation**.
- `hyperfine './foo'` measures the **execution** of the produced binary.

These are **two different worlds**. A fast binary can come out of a slow compiler (typically Rust), and vice versa.

### 7.4. wrk for HTTP

The repository already ships a cross-language TCP load-test server under `tests/http_server/` (`server.axle` + `server.c` / `server.rs` / `server_win.c`, driven by `driver.rs` and `linux.sh` / `windows.sh` — see its `README.md`). For an ad hoc server:

```bash
wrk -t8 -c100 -d30s --latency http://localhost:8080/
```

- `-t8`: 8 client threads.
- `-c100`: 100 concurrent connections.
- `-d30s`: for 30 s.
- `--latency`: P50/P95/P99 distribution.

Typical output:

```
Running 30s test @ http://localhost:8080/
  8 threads and 100 connections
  Thread Stats   Avg      Stdev     Max   +/- Stdev
    Latency     1.23ms    2.10ms  42.00ms   95.00%
    Req/Sec    10.5k     1.2k    15.3k    71.00%
  Latency Distribution
     50%    1.10ms
     75%    1.43ms
     90%    1.92ms
     99%    8.50ms
  2_512_412 requests in 30.00s
  Requests/sec:  83_747
  Transfer/sec:      9.87MB
```

**Metrics to watch**:
- **Req/Sec**: throughput.
- **P99 latency**: user experience. A server at 100k req/s with a P99 of 500ms is often worse than one at 50k req/s with a P99 of 5ms.
- **Stdev**: if high, the server has pauses (GC, lock contention, I/O stalls).

### 7.5. Other HTTP tools

- **`hey`**: simpler than wrk, Go-based. `hey -n 10000 -c 100 http://localhost:8080/`.
- **`bombardier`**: faster still, Go-based. `bombardier -c 100 -d 30s http://localhost:8080/`.
- **`k6`**: scripted in JavaScript, for realistic scenarios (login → browse → logout). Better for realistic tests.

---

<a id="8-profiling"></a>

## 8. Runtime profiling

### 8.1. `perf` on Linux

The gold-standard tool. It needs `sudo` for hardware counters (or `echo -1 > /proc/sys/kernel/perf_event_paranoid`).

**Sample profiling**:

```bash
# Record
perf record -F 999 --call-graph dwarf ./program

# Report (interactive TUI)
perf report

# Or a non-interactive report:
perf report --stdio | head -50
```

Output:

```
# Overhead  Command  Shared Object      Symbol
# ........  .......  .................  .........................
#
    42.15%  program  program            [.] bottomUpTree
    18.44%  program  program            [.] axle_arena_allocate
     9.01%  program  program            [.] checkTree
     5.33%  program  libc.so.6          [.] __memset_avx2
     ...
```

**Reading it**:
- **Symbol**: which function is consuming.
- **Overhead**: percentage of total time.
- The top 3-5 symbols often account for 70-80% of the time.
- `[.]` = user code, `[k]` = kernel.

### 8.2. Making `perf` show readable function names

The binary must keep its symbols. By default the link passes `--strip-all`; setting `AXLE_DEBUG_INFO` switches to `--strip-debug`, which keeps `.symtab` (`binary/linker/argv.rs:124`):

```bash
AXLE_DEBUG_INFO=1 axle build foo.axle -O3 -o foo
```

Without it, `perf` shows anonymous hex addresses — practically unusable.
(`axle profile` sets the variable itself; there is nothing to do.)

Check:

```bash
file ./program
# target: "with debug_info, not stripped"

nm ./program | head
# must list the function symbols
```

### 8.3. `samply` — cross-platform alternative

On macOS / Windows / Linux:

```bash
cargo install samply

samply record ./program
# → opens an interactive profiler in the browser
```

Same interface as the Firefox Profiler, very pleasant to use. **Recommended** on macOS, where `perf` does not exist natively.

### 8.4. Callgrind (valgrind) — precise but slow

```bash
valgrind --tool=callgrind ./program
# → produces callgrind.out.<pid>

# Read with KCachegrind (GUI) or
callgrind_annotate callgrind.out.* | head -30
```

**Advantages**:
- **Exact** instruction counts (not sampling).
- Complete call graph.
- Cache simulation is possible.

**Drawbacks**:
- ~20-50x slower than native. Keep it for short runs.

### 8.5. When to use what

| Situation | Tool |
|-----------|------|
| "Where does my time go?" (overview) | `perf record` + `perf report` or `samply` |
| "Why is this particular function slow?" | `perf annotate` or `callgrind` |
| "Which calls cost me?" | `perf record --call-graph` + flamegraph (§9) |
| "Does this function make good use of the cache?" | `perf stat -d` (§10) or `valgrind --tool=cachegrind` |
| "Is my program stalling on I/O?" | `strace -c` or `perf trace` |
| "Is it lock contention?" | `perf lock` |

---

<a id="9-flamegraphs"></a>

## 9. Flamegraphs

A visual representation of aggregated call stacks. **The best tool** for "where does the time go" in complex code.

### 9.0. `axle profile` — the built-in path

```bash
axle profile prog.axle                            # → prog.cpu.svg and prog.ram.svg
axle profile prog.axle -O 3 --timeout 60 -o out   # → out.cpu.svg and out.ram.svg
axle profile prog.axle --sample --frequency 999   # → one flamegraph, OS sampling
```

By default `axle profile` builds the program with the compiler's entry / exit hooks at `-O 3` (the program as it ships), runs it, folds the stacks, and writes two flamegraphs, `<name>.cpu.svg` and `<name>.ram.svg`; `-o` sets the base path. Every frame is still named, because the hooks are emitted before the optimiser runs, but a function the optimiser inlined no longer costs a call. The default needs no kernel permission. `--sample` asks `perf` (Linux) or an ETW session (Windows) to sample instead: no instrumentation overhead, only the frames that still have a symbol, and a single flamegraph (`axle_cli/src/commands/profile.rs`; the engines are `axle_bench/src/profile/linux.rs` and `axle_bench/src/profile/windows.rs`). `axle profile` sets `AXLE_DEBUG_INFO` itself (`axle_bench/src/profile/compile.rs:34`), so the symbols are there without any setup. A program with a main loop is ended by `--timeout` or by Ctrl-C, and the report is written either way. The sections below remain useful when you want to drive `perf` yourself (differential flamegraphs, particular record options).

### 9.1. Manual generation

```bash
# Install
cargo install flamegraph
# or Brendan Gregg's scripts:
git clone https://github.com/brendangregg/FlameGraph
```

```bash
# On Linux:
cargo flamegraph -- ./program
# → flamegraph.svg

# Or by hand:
perf record -F 999 --call-graph dwarf ./program
perf script | FlameGraph/stackcollapse-perf.pl | FlameGraph/flamegraph.pl > fg.svg

# Open:
firefox fg.svg
```

### 9.2. Reading

- **X axis**: width = time spent in the function (+ its callees).
- **Y axis**: stack depth (main at the bottom, callees above).
- **Colours**: red/yellow (hot), blue/green (cold) — but sometimes arbitrary.
- **Click**: zoom into a branch.

**Look for the "plateaus"**: functions that appear as wide, low rectangles. These are the **hot leaves** — where the CPU actually spends its time.

### 9.3. Reading a typical Axle flamegraph

On an ideal binarytrees run, you should see:

```
main (100%)
  ↳ buildTree (80%)
      ↳ axle_arena_allocate (45%)   ← hot leaf, normal
      ↳ [recursion] (35%)
  ↳ checkTree (20%)
      ↳ [recursion] (18%)
```

**If `axle_arena_allocate` is above 60%**: either the benchmark penalises allocation more than expected, or the arena is badly implemented (lock contention?).

**If an `axle_refcount_*` appears wide**: a bug — the arena should not trigger any refcount.

### 9.4. Differential flamegraphs

Compare two profiles to see **what changed**:

```bash
# Before optimisation
perf record -o perf-before.data ./program
perf script -i perf-before.data | stackcollapse-perf.pl > before.collapsed

# After optimisation
perf record -o perf-after.data ./program
perf script -i perf-after.data | stackcollapse-perf.pl > after.collapsed

# Diff
difffolded.pl before.collapsed after.collapsed | flamegraph.pl > diff.svg
```

Red = more time than before, blue = less. **Immediately evident** whether your optimisation had the intended effect.

---

<a id="10-hw-counters"></a>

## 10. Hardware counters

`perf stat` gives an immediate pulse on what limits performance.

### 10.1. Usage

```bash
perf stat -d ./program

# More detail:
perf stat -d -d -d ./program
```

### 10.2. Key metrics and what they mean

```
 Performance counter stats for './program':

          1,234.56 msec task-clock                #    0.999 CPUs utilized
                10      context-switches          #    0.008 K/sec
                 2      cpu-migrations            #    0.002 K/sec
             2,345      page-faults               #    0.002 M/sec
     4,567,890,123      cycles                    #    3.700 GHz
     9,876,543,210      instructions              #    2.16  insn per cycle  ← IPC
         1,234,567      branches                  #    1.000 M/sec
            23,456      branch-misses             #    1.90% of all branches
            45,678      cache-misses              #   15.23% of all cache refs
     1,234,567,890      L1-dcache-loads
           234,567      L1-dcache-load-misses     #    0.02% of all L1-dcache accesses
       100,000,000      L1-icache-loads
         1,234,567      L1-icache-load-misses

       1.235678901 seconds time elapsed
```

**Indicators and how to read them**:

- **IPC (instructions per cycle)**:
  - < 0.5: very poor, the CPU stalls on memory or dependencies.
  - 0.5-1.5: normal for branchy code.
  - 1.5-3: well-optimised code.
  - 3-4: excellent, fully vectorised.
  - **If IPC is low on compute-bound code → memory-bound**.

- **Branch misses**:
  - < 2%: OK.
  - 2-5%: a few mispredicted branches.
  - > 5%: a major problem. A sign of an algorithm with unpredictable branches (e.g. sorting random data → many mispredicts).

- **Cache misses (L1-dcache)**:
  - < 1%: perfectly local accesses.
  - 1-5%: normal.
  - > 5%: scattered memory accesses. Check the layout of the structures (AoS vs SoA).

- **Page faults**:
  - **Major** faults > 0 during a run: your program is thrashing. A bad sign.
  - Minor faults are normal at startup (lazy heap initialisation).

### 10.3. Comparing two versions

```bash
# Baseline
perf stat -o baseline.txt ./program-v1
# After optimisation
perf stat -o optim.txt ./program-v2

diff baseline.txt optim.txt
```

**If** IPC rises and cycles fall, your optimisation works.
**If** instructions fall but cycles stay the same: LLVM reduced the code, but the bottleneck is elsewhere (memory).

---

<a id="11-comparison"></a>

## 11. Comparing Axle and Rust/Zig on the same benchmark

A reproducible workflow for producing a defensible comparison.

### 11.1. Directory setup

```
bench-axle/
├── binarytrees/
│   ├── axle/
│   │   └── main.axle
│   ├── rust/
│   │   ├── Cargo.toml
│   │   └── src/main.rs
│   ├── zig/
│   │   └── main.zig
│   ├── c/
│   │   └── main.c
│   ├── build.sh       # compile all the versions
│   ├── bench.sh       # hyperfine comparison
│   └── verify.sh      # checks that the outputs are identical
```

### 11.2. `build.sh`

```bash
#!/usr/bin/env bash
set -euo pipefail

# Build each implementation at equivalent optim level.
(cd axle && axle build -O3 main.axle -o ../axle-bin)
(cd rust && cargo build --release && cp target/release/binarytrees ../rust-bin)
(cd zig  && zig build-exe -OReleaseFast main.zig -femit-bin=../zig-bin)
(cd c    && clang -O3 -march=native main.c -o ../c-bin)

echo "All built ✓"
```

### 11.3. `verify.sh` — critical

```bash
#!/usr/bin/env bash
set -euo pipefail

INPUT=18
EXPECTED=$(./c-bin $INPUT)

for bin in axle-bin rust-bin zig-bin; do
    actual=$(./$bin $INPUT)
    if [ "$actual" != "$EXPECTED" ]; then
        echo "FAIL: $bin produced different output from c-bin"
        diff <(echo "$actual") <(echo "$EXPECTED")
        exit 1
    fi
done
echo "All outputs identical ✓"
```

**Never skip this step.** A benchmark where Axle is 10x faster because it optimises an incorrect `return early` caused by a sema bug is not a win — it is a silent regression.

### 11.4. `bench.sh`

```bash
#!/usr/bin/env bash
hyperfine \
    --warmup 5 --runs 30 --export-markdown result.md \
    --prepare 'sync; sleep 0.5' \
    './axle-bin 18' \
    './rust-bin 18' \
    './zig-bin 18' \
    './c-bin 18'

cat result.md
```

### 11.5. Publishing the result — honesty

When you publish:
- **Commit the whole setup** to a public repo.
- **Detailed hardware**: exact CPU, RAM, OS, toolchain versions.
- **The exact command** used.
- **Raw results** (not just the mean).

Example of a publishable table:

```markdown
## binarytrees (N=18)

Hardware: AMD Ryzen 9 7950X, 32 GB DDR5-5600, Ubuntu 24.04
Toolchains: axle <version>, rustc <version>, zig <version>, clang <version>

| Language   | Time (mean)  | Stdev    | vs Axle |
|------------|--------------|----------|---------|
| Axle       | 480 ms       | ±3 ms    | 1.00x   |
| Rust       | 720 ms       | ±5 ms    | 1.50x   |
| Zig        | 860 ms       | ±4 ms    | 1.79x   |
| C (gcc)    | 1,100 ms     | ±8 ms    | 2.29x   |

Reproducible: https://github.com/you/axle-benchmarks
```

**Never** round aggressively or omit the stdev. Credibility beats the punchline.

---

# Part III — Debugging

<a id="12-debug-compiler"></a>

## 12. Debugging the compiler (Rust side)

### 12.1. Structured logging with `tracing` — **a proposal, not the current state**

`tracing` / `tracing-subscriber` are wired only into **`axle_lsp`** (`crates/6-tools/axle_lsp/Cargo.toml:43-44`, initialised in `axle_lsp/src/logging.rs`, which honours `RUST_LOG`). The rest of the compiler has no subscriber: `RUST_LOG=axle_sema=debug axle build …` prints nothing today. What exists on the `axle build` side is `--timings` / `-v` (`axle_cli/src/pipeline/profiling.rs`).

What follows therefore describes the **target**, not the existing state:

```rust
// In each crate:
use tracing::{debug, info, trace, warn};

// In axle_sema/src/hir_builder/mod.rs:
pub fn build_hir(ast: &Program, ...) -> ... {
    info!(num_decls = ast.declarations.len(), "starting HIR build");
    for decl in &ast.declarations {
        trace!(kind = ?decl.kind, "processing declaration");
        // ...
    }
    debug!("HIR build complete with {} functions", program.functions.len());
}
```

**CLI configuration**:

```rust
// main.rs
tracing_subscriber::fmt()
    .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
    .init();
```

**Usage**:

```bash
RUST_LOG=axle_sema=debug,axle_codegen=trace axle build foo.axle
```

You see **exactly** what happens at each step. Crucial for debugging a compiler.

### 12.2. Assertions and panics with context

Hidden `unwrap()`s are time bombs. When a compiler panics in production, the user sees:

```
thread 'main' panicked at 'called `Option::unwrap()` on a `None` value', src/lib.rs:123:45
```

Without context it is useless. **Patterns**:

```rust
// Bad:
let ty = ctx.lookup_type(name).unwrap();

// Better:
let ty = ctx.lookup_type(name)
    .expect("lookup_type: pass1_register should have registered all types");

// Better still — return an error:
let ty = ctx.lookup_type(name)
    .ok_or_else(|| SemanticError::internal(format!(
        "type `{}` not registered at lowering time (pass1 bug?)",
        name
    )))?;
```

### 12.3. Unit tests with snapshots

For every non-trivial `.rs` file of the compiler, **inline `#[cfg(test)] mod tests`** tests. For passes that produce HIR or IR, **snapshot tests**:

```rust
#[test]
fn snapshot_if_else_hir() {
    let source = r#"
        fn main() : void {
            if (true) { println("yes"); } else { println("no"); }
        }
    "#;
    let (_, typed) = pipeline::analyze(source, "test.axle").unwrap();
    insta::assert_snapshot!(axle_sema::pretty::pretty_hir(typed.hir.as_ref().unwrap()));
}
```

First run: creates the snapshot. Subsequent runs: compare. Any change = a visible diff. `cargo insta review` to accept or reject.

### 12.4. `dbg!()` — the under-used macro

```rust
let result = some_computation();
dbg!(&result);   // prints variable=value with the file:line
```

Better than `println!` for ad hoc debugging. Prints the type and the formatted value.

### 12.5. Debugging the compiler under LLDB/GDB

```bash
cargo build  # debug build
rust-gdb --args target/debug/axle build foo.axle

(gdb) break axle_sema::hir_builder::build_with_ctx   # api.rs:349
(gdb) run
(gdb) print ctx.errors
(gdb) step
```

`rust-gdb` (shipped with Rust) improves the pretty-printing of Rust types.

### 12.6. When the compiler hangs / loops forever

```bash
# In the 1st shell:
axle build foo.axle  # will freeze

# In the 2nd shell:
pidof axle
gdb --pid <pid>
(gdb) thread apply all bt
```

You see the stack trace at the moment of the freeze. Often: an infinite recursion in a walker, or lock contention.

---

<a id="13-debug-axle-programs"></a>

## 13. Debugging compiled Axle programs

### 13.1. Compiling while keeping the symbols

There is no `-g` flag: the environment variable `AXLE_DEBUG_INFO` makes the link keep `.symtab` (`binary/linker/argv.rs:124`), and on Windows asks for a `.pdb` (`binary/linker/flags.rs:62`).

```bash
AXLE_DEBUG_INFO=1 axle build -O 0 foo.axle   # debuggable
AXLE_DEBUG_INFO=1 axle build -O 2 foo.axle   # optimised, symbols present
                                             # (variables often optimised away)
```

Without it, a debugger sees hex addresses, not names. Note the limit: it is the **symbol table** that is kept, not a full DWARF — there is no source-level debug info emitted, so `break foo.axle:42` and `list` stay out of reach (cf. §14.5).

### 13.2. Checking that the binary has its symbols

```bash
file foo
# expected: ELF 64-bit LSB executable, ..., not stripped

# List the functions:
nm foo | head
```

### 13.3. `println` debugging

Classic but effective as a first level:

```axle
fn bottomUpTree(depth: i32) : ArenaRef<TreeNode> {
    println("bottomUpTree depth=" + depth.toString());
    // ...
}
```

Limits:
- Slows things down enormously in hot loops.
- Axle's `println` goes through the stdlib FFI, not inlined → visible overhead.
- Changes the behaviour (fewer spawns, more I/O).

### 13.4. Conditional logging

Axle has no equivalent of `#[cfg(debug_assertions)]`. Workaround: a `debug_log(msg: string)` function that does nothing in release:

```axle
fn debug_log(msg: string) : void {
    // In dev: calls println. In release: a no-op, compiled out.
    println(msg);
}
```

**Eventually**: a proper `@Debug` annotation that conditionally compiles.

### 13.5. Runtime assertions

At present Axle has no native assertion syntax. Manual wrapper:

```axle
fn assert(cond: boolean, msg: string) : void {
    if (!cond) {
        println("ASSERT FAILED: " + msg);
        exit(1);
    }
}

fn foo(x: i32) : i32 {
    assert(x > 0, "x must be positive");
    return x * 2;
}
```

**Eventually**: a native `assert cond, msg;` syntax that compiles to a no-op in release.

---

<a id="14-gdb-lldb"></a>

## 14. GDB and LLDB with Axle binaries

Axle binaries are **standard ELF/Mach-O** produced by LLVM. All the native tools work, provided the binary keeps its symbols (`AXLE_DEBUG_INFO`, §13.1).

### 14.1. Basic GDB

```bash
gdb ./foo

(gdb) list main              # show the source around main
(gdb) break main             # breakpoint on main
(gdb) break foo.axle:42      # breakpoint at line 42
(gdb) run                    # start
(gdb) step                   # advance one line (steps into functions)
(gdb) next                   # advance one line (steps over functions)
(gdb) continue               # continue to the next breakpoint
(gdb) print x                # print a variable
(gdb) backtrace              # stack trace
(gdb) frame 2                # go to frame 2
(gdb) info locals            # local variables
(gdb) info args              # arguments of the current function
```

### 14.2. Function names after mangling

Axle functions can have mangled names (e.g. `TreeNode.insert` stays `TreeNode.insert` at the LLVM level, but a constructor will be `TreeNode.__ctor`). When you set a breakpoint:

```
(gdb) break TreeNode.__ctor     # constructor
(gdb) break bottomUpTree        # free function
(gdb) info functions            # list all functions, useful for finding the exact name
```

### 14.3. LLDB — equivalent on macOS/Linux

```bash
lldb ./foo

(lldb) b main
(lldb) r
(lldb) bt
(lldb) p x
(lldb) step
(lldb) continue
```

Similar interface, more modern on macOS.

### 14.4. Visual TUI

```bash
gdb --tui ./foo
```

Split screen: source at the top, commands at the bottom. **Better ergonomics** than the pure CLI.

Alternative: **VS Code + the CodeLLDB extension** for graphical debugging with clickable breakpoints.

### 14.5. Current limit — no pretty-printing for Axle types

GDB/LLDB do not know Axle types. An `ArenaRef<TreeNode>` will appear as an opaque `ptr`. Eventually, a Python pretty-printer plugin for GDB would be a large UX gain — but that is well after v1.

---

<a id="15-valgrind-sanitizers"></a>

## 15. Valgrind and sanitizers

### 15.1. Valgrind memcheck — detecting memory leaks

```bash
valgrind --leak-check=full --show-leak-kinds=all ./program
```

**What it detects**:
- **Uninitialized reads**: reading uninitialised memory.
- **Invalid reads/writes**: out of bounds, use-after-free.
- **Leaked allocations**: memory allocated and never freed.

**Limits**:
- Very slow (~10-50x slowdown).
- **Does not understand custom arenas**. An `axle_arena_allocate` → `arena_reset` is reported as a leak because valgrind does not track the reset.

**Workaround**: instrument the arena to call the `VALGRIND_MEMPOOL_*` macros:

```rust
// In the arena runtime (crates/4-runtime/axle_runtime/src/mem/arena/)
use crabgrind as cg;

pub fn arena_allocate(size: u64) -> *mut u8 {
    let ptr = /* bump */;
    cg::memcheck::malloclike_block(ptr, size, 0, false);
    ptr
}

pub fn arena_reset(arena: &mut Arena) {
    for ptr in arena.allocated {
        cg::memcheck::freelike_block(ptr, 0);
    }
    arena.cursor = arena.start;
}
```

Valgrind then **really** understands the arena pattern.

### 15.2. AddressSanitizer (ASan) — **not shipped**

Faster than valgrind (~2x slowdown vs 10-50x), **equivalent in detection**. Compiled directly into the binary. There is **no `--sanitize` flag** in the CLI today; what follows describes the intended form:

```bash
# TARGET, not yet shipped
axle build --sanitize=address foo.axle -o foo-asan
./foo-asan
```

Implementation on the Axle side: pass `-fsanitize=address` to `clang` during the final link (the Unix link line in `binary/linker/argv.rs`).

**Detects**: use-after-free, buffer overflow, use-after-scope, double-free.

### 15.3. UndefinedBehaviorSanitizer (UBSan) — **not shipped**

Detects undefined behaviour that slips in through the IR. Same status as §15.2:

```bash
# TARGET, not yet shipped
axle build --sanitize=undefined foo.axle
./foo
# → on signed overflow, division by 0, etc.: a detailed message
```

**Useful for**: debugging crashes that only reproduce in release (where UB manifests differently).

### 15.4. ThreadSanitizer (TSan)

Axle does have real threading (`spawn` → `Future<T>` on an OS thread, `synchronized` on the runtime's own `RawMutex` (`axle_runtime::concurrency::sync`, reached through the `mutex_lock` / `mutex_unlock` symbols), an offload worker pool):

```bash
# TARGET, not yet shipped
axle build --sanitize=thread foo.axle
./foo
# → detects data races
```

Essential for validating the "no data races by design" claim.

### 15.5. Recommendation

- **Dev**: ASan always on (a 2x slowdown is tolerable) — as soon as it exists.
- **CI**: valgrind on the critical samples, ASan on all tests.
- **Release**: no sanitizer.

Until the flags exist, the real lever for memory correctness is the `cargo test -p axle_cli --test integration` corpus, which **compiles AND runs**: a double-free shows up there as a wrong exit code or a SIGSEGV.

---

<a id="16-llvm-verify"></a>

## 16. When LLVM verification fails

This is the classic compiler nightmare: "your IR is invalid, LLVM refuses to consume it".

### 16.1. The typical message

```
llvm error: Argument value type does not match pointer operand type!
  %0 = load i32, ptr %ptr, align 4
```

or:

```
Basic Block in function 'foo' does not have terminator!
label %merge:
```

### 16.2. How to isolate it

**Step 1**: emit the IR before verification.

```bash
axle build --emit=llvm-raw foo.axle
# → the IR as codegen emitted it, before any pass
```

Note: the module is verified at the **single choke point of emission**, `verify_and_write` in `axle_codegen_kernel/src/emit.rs:80`, which calls `module.verify()` just before `write_to_file`. The message's own documentation (`axle_codegen/src/error/msg/linker.rs:43-50`) says it covers every user-facing emit path (binary, IR, object, asm, bitcode). Object and assembly writes reach the check through `write_module` (`axle_codegen/src/binary/object/machine.rs:32`), which calls `verify_and_write` at line 46. If the message comes from `module_verify_failed`, the IR was invalid **before** the backend.

**Step 2**: run verify by hand on a copy:

```bash
opt -verify -S foo.ll -o /dev/null 2>&1 | head -20
```

**Step 3**: locate the faulty function. The message points to a function and a block. Open `foo.ll` and search for the function.

**Step 4**: back to the HIR. Often the bug is upstream. Dump the HIR — and also dump the **pre-pass** IR to know whether codegen or an LLVM pass produced the invalid form:

```bash
axle build --emit=hir foo.axle
axle build --emit=llvm-raw foo.axle
```

Look for the anomaly in the HIR (§5.2). **Most LLVM errors come from an inconsistent HIR.**

### 16.3. Classic errors and their causes

| LLVM error | Probable cause on the Axle side |
|-------------|--------------------------|
| "Basic Block does not have terminator" | A `stmt::lower_*` did not emit a branch/return when it had to |
| "Argument type does not match" | A missing cast between different types (i32 ↔ i64, different ptr types) |
| "Instruction does not dominate all uses" | Variable used before it is stored (codegen anti-pattern) |
| "Unreachable basic block" | Orphan block after a return / an `unreachable` inserted without cleanup |
| "Invalid type for llvm.dbg.declare" | Malformed debug info |
| "Function return type does not match" | HIR says i32, the LLVM function signature says i64 or something else |

### 16.4. Anti-regression trick

Add a test that runs `opt -verify` on the IR produced for each sample:

(The kernel already verifies at every object emission; the test below remains useful to cover the paths that do not emit an object.)

```rust
#[test]
fn all_samples_produce_valid_ir() {
    for sample in glob::glob("tests/samples/compile_pass/**/*.axle").unwrap() {
        let path = sample.unwrap();
        let source = fs::read_to_string(&path).unwrap();
        let (_, typed) = pipeline::analyze(&source, path.to_str().unwrap()).unwrap();
        let ir = Compiler::new("test").compile_hir_to_ir_str(typed.hir.as_ref().unwrap()).unwrap();

        // Run opt -verify
        let mut cmd = Command::new("opt")
            .arg("-verify").arg("-S")
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped())
            .spawn().unwrap();
        cmd.stdin.as_mut().unwrap().write_all(ir.as_bytes()).unwrap();
        let out = cmd.wait_with_output().unwrap();

        assert!(out.status.success(), "IR invalid for {}:\n{}",
                path.display(), String::from_utf8_lossy(&out.stderr));
    }
}
```

If you ever introduce a codegen bug that produces invalid IR, CI goes red immediately.

---

<a id="17-runtime-crashes"></a>

## 17. Diagnosing runtime crashes

### 17.1. Segfault (SIGSEGV)

**Common causes**:
- Null pointer dereference (following an ownership bug).
- Use-after-free (premature drop).
- Stack overflow (unbounded infinite recursion).
- Buffer overflow.

**First step**: run under GDB/LLDB.

```bash
gdb ./foo
(gdb) r
# ... crash ...
(gdb) bt    # stack trace at the moment of the crash
(gdb) info registers
(gdb) list
```

`bt` shows **where** the crash happened. `list` shows the source code if debug symbols are present.

### 17.2. Stack overflow

Symptom: `Segmentation fault` inside a deep recursion.

```bash
# Increase the stack:
ulimit -s unlimited
./foo

# If it passes → it really was a stack overflow
```

**Axle fix**: deep recursion is inherent to binarytrees (depth=18 = 2^18 nodes, but the **recursion** is only depth = 18, which is fine). If you reach thousands of levels, revisit the algorithm.

### 17.3. Double free

Symptom: `free(): invalid pointer` or an abort via `malloc_consolidate`.

**Typical Axle cause**: an `ArenaRef<T>` is promoted to the heap by escape analysis, then the automatic drop calls `free` while the arena reset reuses it.

**Diagnosis**: ASan would tell you exactly where the first and the second free happened — but the flag does not exist yet (§15.2). Until then: `valgrind --leak-check=full ./foo`, and above all the `cargo test -p axle_cli --test integration` corpus, which **compiles and runs** each sample: a double-free shows up there as a wrong exit code or a SIGSEGV. It is the repository's anti-double-free tripwire.

```bash
cargo build -p axle_stdlib -p axle_runtime   # the two staticlibs first
cargo test -p axle_cli --test integration
valgrind --leak-check=full ./foo
```

### 17.4. Use-after-free

Symptom varies: a crash or silent corruption (odd data).

**ASan diagnosis**:

```
==12345==ERROR: AddressSanitizer: heap-use-after-free on address 0x602000000010
READ of size 8 at 0x602000000010 thread T0
    #0 0x... in checkTree foo.axle:42
    #1 0x... in main foo.axle:60

0x602000000010 is located 0 bytes inside of 16-byte region [...]
freed by thread T0 here:
    #0 0x... in free
    #1 0x... in drop_tree foo.axle:55
```

The **`freed by thread T0`** line: where the free happened. The **`READ of size 8`** line: where you accessed it afterwards.

### 17.5. Silent memory corruption

The worst kind. Symptom: the program gives wrong results without crashing. Causes:

- Buffer overflow without a crash (writes into another struct).
- Race condition (two threads modify the same data).
- Compiler bug (generated code does not match the HIR's intent).

**Diagnosis**:
1. ASan for buffer overflow.
2. TSan for race conditions (as soon as the flag exists).
3. Diff the HIR (`--emit=hir`) against the **pre-pass** IR (`--emit=llvm-raw`) for a codegen bug; diff `--emit=llvm-raw` against `--emit=llvm` to blame an LLVM pass.

---

# Part IV — Claude Code workflow

<a id="18-claude-perf"></a>

## 18. Effective prompts for performance investigation

Claude Code is powerful when it has **the precise context**. Vague prompts produce generic answers. Targeted prompts produce actionable ones.

### 18.1. Pattern: "performance evaluation of one specific benchmark"

**Bad prompt**:
> "Why is my Axle code slow?"

**Good prompt**:
> "Here is the SVG flamegraph for binarytrees (N=18): [file]. The total time is 1250 ms. I expected ~500 ms based on the programming-language-benchmarks data. `axle_arena_allocate` appears as 35% of the time — is that normal? Also look at the .ll at [file] and tell me whether this function is inlined or not."

This prompt gives Claude:
- Quantified context (1250 ms observed, 500 ms expected).
- The location of the bottleneck.
- The artefacts to examine (flamegraph + IR).
- A precise question.

### 18.2. Pattern: "compare two versions"

> "I have two versions of a sort algorithm in Axle. Version A in `sort-v1.axle`, version B in `sort-v2.axle`. hyperfine gives:
> - A: 124 ± 3 ms
> - B: 156 ± 2 ms
>
> "V2 is supposed to be faster, but it is the opposite. Here are the files; emit the LLVM IR of both (`--emit=llvm`), compare them, and tell me where the regression comes from."

Claude can:
1. Read both sources.
2. Make the structural diff.
3. Look at the IRs.
4. Point to the difference.

### 18.3. Pattern: "investigating a hot spot"

> "Profiling shows that `__axle_stdlib_io___string_concat` takes 40% of the time on [bench]. Here is the Axle source [file] and the IR [file]. Hypotheses:
> 1. Too many calls → merge the concatenations?
> 2. A sub-optimal concat algorithm on the Rust stdlib side?
> 3. No inlining → switch to `alwaysinline`?
>
> For each hypothesis, propose an empirical check and a fix if it is confirmed."

### 18.4. The meta workflow — "instrument and iterate"

When you have a vague performance problem, rather than asking for "the answer", ask for **a measurement harness to be built**:

> "I want to understand whether the arena really is the bottleneck. Write me a small Axle program that:
> 1. Allocates N nodes in an arena and computes the total time.
> 2. Allocates N nodes on the heap (`new`) and computes the total time.
> 3. Prints the ratio.
>
> "Then I want to see whether jemalloc changes the picture: do the same, but linking against jemalloc."

With that, **you** will learn where the time goes. Claude helps you build the experiment, rather than giving a verdict.

---

<a id="19-claude-bug"></a>

## 19. Effective prompts for compiler bugs

### 19.1. Pattern: "minimal reproduction"

**Bad**:
> "The compiler crashes on my project."

**Good**:
> "The compiler panics with 'called Option::unwrap() on a None value' when compiling [300-line file]. Can you help me find the minimal reproduction? Start by identifying which declaration in the file causes the crash, by bisecting (compile the first 150 lines, then 75, etc.)."

Claude can automate this bisection.

### 19.2. Pattern: "diagnosis from a stack trace"

> "Panic stack trace:
> ```
> thread 'main' panicked at crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:229:40:
> index out of bounds: the len is 3 but the index is 4
> stack backtrace:
>    0: ...
>    7: axle_sema::hir_builder::expr::calls::resolve_method
>    8: axle_sema::hir_builder::expr::calls::method_call
> ```
>
> "Here is the file that reproduces it: [file]. Here is the code of `method.rs:229`: [excerpt]. Analyse what happens: why is index 4 used when the len is 3?"

Claude has **everything** it needs to reason: trace, code, input. It can point to the exact cause.

### 19.3. Pattern: "HIR/IR comparison"

> "I have a bug: this Axle program [file] compiles but produces the wrong result (expected 42, got 0).
>
> "Here is the HIR: [file]. Here is the LLVM IR: [file].
>
> "Tell me whether the error is in the HIR (sema bug) or in the IR (codegen bug). To do that, analyse the `main` function in both."

### 19.4. Pattern: "LLVM optimisation bug"

> "My program gives the right result at -O0 but the wrong one at -O2. The -O0 IR is [file1], the -O2 one is [file2]. The likely difference is an LLVM optimisation that exploits undefined behaviour in my IR.
>
> "Check the -O0 IR for any sign of UB: uninitialised reads, out-of-bounds pointer arithmetic, integer overflow on `nsw` attributes. If you find one, tell me where the problem comes from on the codegen side."

### 19.5. Pattern: "when Claude has to go looking"

When the code involved is too large:

> "The bug is in `crates/2-sema/axle_sema/src/hir_passes/memory/escape/`. Read the whole folder (`mod.rs`, `collector/`, `promoter.rs`, `seal.rs`, `arena/`). Then look at the failing test in `hir_passes/memory/escape/tests.rs`. Explain why this test fails after the change [diff] I made."

---

<a id="20-mrepro"></a>

## 20. Session type: "minimal reproduction"

A proven workflow for isolating a bug. It demands discipline and pays off in efficiency.

### 20.1. Goal

Start from a 500-line file that crashes the compiler → reach 15 lines that reproduce the bug. Once you get there, **the fix is 10x easier**.

### 20.2. Steps

**Step 1 — Check the reproduction**:

```bash
axle check bug.axle        # confirm that it crashes
```

**Step 2 — Delete half**:

Copy `bug.axle` → `bug-half.axle`, delete half of it (the least critical lines first — imports, auxiliary functions). Run:

```bash
axle check bug-half.axle
```

- If it still crashes: keep dividing that half.
- If it passes: the cause was in the removed half. Do the opposite.

**Step 3 — Iterate**:

Each iteration halves the size. Starting from 500 lines → 9 iterations → ~1 line.

**Step 4 — Clean up**:

Once the minimal repro is found (e.g. 15 lines):
- Rename the variables to `a`, `b`, `f`, `T` — make the code **sterile**.
- Remove all domain comments.
- Comment each line that **contributes** to the bug.

Typical result:

```axle
// Repro of bug: method call on a nullable field panics in hir_builder.
class A {
    x : B?,           // nullable field -- required
}
class B {
    fn ping() : void { println("p"); }
}
fn main() : void {
    let a : A = new A();
    a.x.ping();       // ← panic here: sema should reject, instead unwraps None
}
```

**This version** is what you use to:
- Open an issue.
- Write a regression test.
- Ask Claude Code for help.

### 20.3. Automating it with a script

```bash
#!/usr/bin/env bash
# bisect.sh: reduces an .axle file that crashes the compiler.

FILE=$1
EXPECTED_ERROR=$2   # e.g. "panicked at"

check() {
    axle check "$1" 2>&1 | grep -q "$EXPECTED_ERROR"
}

# You need to install `creduce` or `shrinkray` for C-like bisection.
# For .axle, a naive algorithm working in chunks of 10 lines:

while true; do
    before_lines=$(wc -l < "$FILE")
    for start in $(seq 1 10 $before_lines); do
        sed "${start},$((start+9))d" "$FILE" > /tmp/trial.axle
        if check /tmp/trial.axle; then
            cp /tmp/trial.axle "$FILE"
            echo "reduced from $before_lines to $(wc -l < $FILE)"
            break
        fi
    done
    after_lines=$(wc -l < "$FILE")
    if [ "$before_lines" = "$after_lines" ]; then
        echo "no more reduction possible"
        break
    fi
done
```

Not perfect, but it gives a first automated pass.

---

# Part V — Appendices

<a id="21-opt-checklist"></a>

## 21. Known optimisation checklist

The optimisations to check first when you profile an Axle hot spot. Ordered by effort / gain.

The living catalogue of open levers, with the **missing fact** that blocks each one, lives in [`../roadmap/optimisations.md`](../roadmap/optimisations.md) — that is where to look before opening a workstream. What follows is the *diagnostic* checklist: what to verify on a hot spot before drawing a conclusion.

### Check first, on the binary you are measuring

- [ ] **The `-O` level.** The default is `1`. Compare `-O 1` and `-O 3` before drawing any conclusion.
- [ ] **The CPU tuning.** The default is the target's portable baseline (`x86-64` on x86-64), not the build machine; `--target-cpu native` opts into the build machine's features, such as AVX2 or AVX-512. Compare builds made with the same setting.
- [ ] **The count of guards at `-O0`.** A lost sema proof (bounds, non-negativity) shows up at `-O0` and is hidden by LLVM at `-O3`. Count the guards at the right level.
- [ ] **`--emit=llvm-raw` vs `--emit=llvm`.** An `alloca` seen in the second is not the same signal as one seen in the first.
- [ ] **`--alloc-stats`** to find out whether the hot spot is allocation traffic (but do not time with it: it costs a call and two atomics per allocation).

### Already shipped — do not re-propose

- **Inlining of trivial methods**: `inline_decision` stamps `Always` at ≤ 16 statements, and the `AlwaysInliner` runs from `-O1`.
- **Strength reduction**: `hir_passes/numeric/strength_reduce.rs` (`x * 2^k`, `x * -(2^k)`, and `x / 2^k` → `ushr` / `x % 2^k` → mask, under a proof of non-negativity).
- **String interning**: `intern_cstring` (`hir_codegen/expr/leaves/string_literal.rs`) and `interned_string` (`hir_codegen/read/program.rs`), globals with `Private` linkage.
- **SIMD exposed on the Axle side**: native vector types (`i8x16`, `f64x4`, …) with `splat` / `load` / `movemask` — the stdlib `HashMap` uses them for its probe.
- **Auto-vectorisation**: `hir_passes/loops/auto_vectorize` (map, zip-map, AXPY, additive reduction).
- **ICF + `--gc-sections` + internalisation**: see `perf/linker/`.

### Open levers — each has its entry in `optimisations.md`

- [ ] **Finer escape analysis** (arena → stack, generalised) — `ALLOC_ROUTING` F2.
- [ ] **Dense `match` as a jump table** — `perf/codegen/PERF_CODEGEN_SWITCH_TABLE`, the most profitable item of the codegen campaign.
- [ ] **Devirtualisation** on sealed types.
- [ ] **Inter-block PRE / GVN** — `CSE_GVN` F6.
- [ ] **Scoped `!noalias`** — blocked on a missing alias oracle, and a false `!noalias` is a miscompile that `module.verify` does not catch.
- [ ] **Profile-Guided Optimization**.
- [ ] **Struct layout optimization**: reorder fields to align them on cache lines.

---

<a id="22-antipatterns"></a>

## 22. Anti-patterns to avoid

Common mistakes that waste days.

### 22.1. Benchmarking

- **Measuring a debug build** (`-O0`) and drawing conclusions → wrong.
- **A single run** without mean/stdev → variance hides the signal.
- **No warm-up** → the first run is penalised by a cold cache.
- **Background processes** running (Slack, browser, backups) → ±20% noise.
- **Measuring with `AXLE_DEBUG_INFO` set** → the binary keeps `.symtab`, which is not the shipped form.
- **Comparing the wrong thing**: `axle build` (compilation) and `./bin` (execution) are two different metrics.

### 22.2. Profiling

- **Profiling a `-O 0` build** → hot spots that disappear at `-O 2`. (Conversely: **counting guards at `-O3`** hides a lost sema proof.)
- **No symbols** (`AXLE_DEBUG_INFO` not set, or `axle profile` not used) → unreadable flamegraph.
- **Sampling frequency too low** → missing short hot functions.
- **Not checking the result**: a profile where the final output is wrong teaches nothing.

### 22.3. Premature optimisation

- **Optimising before profiling**: 90% of the time you optimise the wrong place.
- **Micro-optimisations** on cold code: invisible gain, degraded maintainability.
- **Optimising before the language is complete**: you pay the debt again with every feature added.

### 22.4. Debugging

- **Not reproducing** before fixing: you end up fixing something else.
- **Fixing without a test**: it comes back within three months.
- **Believing "it works on my machine"**: hardware, OS and toolchain differ.
- **Debugging in production**: add `println`, redeploy, re-test. Use a local reproduction environment.

### 22.5. Claude Code specifics

- **Vague prompts**: "it doesn't work, fix it". Claude can only guess.
- **No context**: attach the relevant files, traces and versions.
- **Ignoring partial answers**: Claude may point to one aspect of the problem; use it and iterate.
- **Accepting the first solution** without validating it. Always test.

---

<a id="23-links"></a>

## 23. Useful external links

### LLVM
- **LangRef**: https://llvm.org/docs/LangRef.html
- **Passes documentation**: https://llvm.org/docs/Passes.html
- **Optimization cookbook**: https://llvm.org/docs/CodingStandards.html

### Perf & profiling
- **Brendan Gregg's FlameGraph**: https://github.com/brendangregg/FlameGraph
- **perf examples**: https://www.brendangregg.com/perf.html
- **Systems Performance book (B. Gregg)**: the definitive reference.

### Benchmarking
- **Benchmarks Game**: https://benchmarksgame-team.pages.debian.net/benchmarksgame/
- **Programming Language Benchmarks**: https://programming-language-benchmarks.vercel.app/
- **hyperfine docs**: https://github.com/sharkdp/hyperfine

### Compiler internals
- **Rust compiler dev guide**: https://rustc-dev-guide.rust-lang.org/ — the reference for learning how rustc does things.
- **Zig compiler source**: https://github.com/ziglang/zig — well commented, instructive.
- **Cranelift**: https://github.com/bytecodealliance/wasmtime/tree/main/cranelift — an alternative compiler to LLVM, modern architecture.

### Allocators
- **jemalloc**: https://jemalloc.net/
- **mimalloc**: https://github.com/microsoft/mimalloc
- **tcmalloc**: https://github.com/google/tcmalloc

### Books (reference)
- **"Optimizing Software in C++"** — Agner Fog (free): pure CPU optimisation, very applicable to any compiled language.
- **"Crafting Interpreters"** — Robert Nystrom (free): excellent for understanding the basics of a language.
- **"Engineering a Compiler"** — Cooper & Torczon: the academic reference.

---

## Bonus appendix — ultra-compact cheat sheet

```bash
# ─── INSPECTION ────────────────────────────────────────
axle build --emit=llvm     foo.axle  # LLVM IR AFTER the passes
axle build --emit=llvm-raw foo.axle  # LLVM IR BEFORE any pass
axle build --emit=asm      foo.axle  # assembly
axle build --emit=bitcode  foo.axle  # bitcode
axle build --emit=object   foo.axle  # .o pre-link
axle build --emit=hir      foo.axle  # HIR pretty-print
axle build --emit=ast      foo.axle  # AST debug print
axle build --emit=header   foo.axle  # .h of the extern "C" exports
axle build --timings       foo.axle  # timings per phase
axle build --alloc-stats   foo.axle  # allocation tally of the program
axle build -O 3            foo.axle  # optimised binary (default: -O 1)
AXLE_DEBUG_INFO=1 axle build foo.axle   # keeps .symtab (no -g flag)

# ─── MEASURE ──────────────────────────────────────────
axle bench foo.axle                          # sweeps O0..O3
axle bench foo.axle -O 3 --runs 30 --warmup 5
axle bench foo.axle --compare cpp,rust       # reads foo.cpp / foo.rs
axle bench foo.axle --format json --output r.json
hyperfine --warmup 3 --runs 20 './foo'
time ./foo
/usr/bin/time -v ./foo              # peak mem + page faults
wrk -t8 -c100 -d30s http://.../     # HTTP stress

# ─── PROFILE ──────────────────────────────────────────
axle profile foo.axle -O 3 -o foo        # → foo.cpu.svg and foo.ram.svg (instrumented)
axle profile foo.axle --sample -o foo    # OS sampling (perf on Linux, ETW on Windows)
perf record -F 999 --call-graph dwarf ./foo
perf report
perf stat -d ./foo
samply record ./foo                  # cross-platform

# ─── DEBUG ────────────────────────────────────────────
gdb ./foo                            # interactive
rust-gdb --args target/debug/axle build foo.axle   # debug the compiler
lldb ./foo                           # macOS / Linux
valgrind --leak-check=full ./foo
# (no --sanitize in the CLI: see §15.2)

# ─── IR INVESTIGATION ─────────────────────────────────
opt -verify -S foo.ll -o /dev/null
opt -O3 -S foo.ll -o foo-opt.ll
opt -O3 -stats foo.ll -o /dev/null 2>&1
llc -O3 -filetype=asm foo.bc -o foo.s

# ─── RUST COMPILER DEBUG ──────────────────────────────
RUST_BACKTRACE=full axle build foo.axle
cargo test -p axle_sema test_name -- --nocapture
# RUST_LOG only acts on axle_lsp (the only crate with a tracing subscriber)

# ─── COMPARE AXLE vs RUST ─────────────────────────────
axle build --emit=asm -O 3 foo.axle     -o foo-axle.s
rustc      --emit=asm -O   foo.rs       -o foo-rust.s
delta foo-axle.s foo-rust.s
```

---

*This document evolves. As soon as a new tool or technique becomes useful in your workflow, add it here. This file must be the single reference for everything concerning performance investigation and debugging in the Axle ecosystem.*

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Sanitizers: `address`, `undefined`, `thread` (§15.2–§15.4) | Not started | the Unix link line in `binary/linker/argv.rs`; the options in `axle_cli/src/pipeline/mod.rs` | `tooling.md`, section 9, "Sanitizers" (no numeric id) |
| `tracing` in the compiler crates (§12.1) | Not started | each crate's entry point, on the pattern of `axle_lsp/src/logging.rs` | `tooling.md`, section 9, "Compiler observability + profiling tooling" |
| Debug info: `-g`, DWARF (§13.1, §14.5) | Not started | the codegen emitter; `attribution.rs` states that no debug info is emitted | `tooling.md` §333; section 9, "Debug info & assertions" |
| `--no-strip` flag (§1, §13.1) | Unwired | `SymbolRetention::from_environment` in `binary/linker/flags.rs`: the mechanism exists, only `AXLE_DEBUG_INFO` drives it | `tooling.md`, section 9, "Debug info & assertions" |
| `debug_log`, `@Debug`, native `assert` (§13.4–§13.5) | Not started | a new language construct: spec first (parser and sema) | `tooling.md`, section 9, "Debug info & assertions" |
| Valgrind arena hook (§15.1) | Not started | the mark rewind `axle_arena_reset_to_mark` in `crates/4-runtime/axle_runtime/src/mem/arena/` | `tooling.md`, section 9, "Debug info & assertions" |
| Hardware-counter wrapper (§10) | Not started | the `axle_bench` profile harness | `tooling.md`, section 9, "Compiler observability + profiling tooling" |
| Introspection surface not described in this guide (`--emit=decisions`, `--emit=checks`, `axle_why`, `axle_matrix`, `axle_trace`) | Not finished | §1, §5 and §16 of this guide | staged §923 |
| Dense `match` as a jump table (§21) | Not started | the enum `match` lowering in `hir_codegen/expr/match_enum.rs`, with a density stamp from sema | staged §920 (same mechanism as `perf/codegen/PERF_CODEGEN_SWITCH_TABLE`) |
| Devirtualisation on sealed types (§21) | Not started | extends `hir_passes/dispatch/sole_class_bodies.rs` (a static call when every descendant runs one body) | staged §921 |
| Profile-guided optimisation (§21) | Not started | the pipeline in `axle_cli/src/pipeline` | staged §922 |
| Finer escape analysis, arena → stack (§21) | Not finished | the escape walkers (high soundness risk) | `optimisations.md`, row "Escape : fusionner les deux walkers" (no numeric id) |
| Inter-block PRE / GVN (§21) | Not started | a dominator tree on the HIR | `optimisations.md`, row "CSE / GVN inter-bloc (PRE)" (no numeric id) |
| Scoped `!noalias` (§21) | Not finished | an alias oracle | `optimisations.md`, §5.1 and §5.3 |
| Struct layout optimisation (§21) | Not started | the layout of private structs | `tooling.md`, §X28 |
| ICF gate and section partitioning (§21, "already shipped") | Not finished | `binary/linker/argv.rs`; the partitioning gate `is_linux()` in `compiler/pipeline.rs:131` | `perf.md`, §884 |
| `bench-axle/` directory and build / verify / bench scripts (§11) | Not started | a how-to only: no such layout exists in the repository | none (how-to) |
