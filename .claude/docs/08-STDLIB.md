# 08 — Standard library (`axle_stdlib`)

> **Layer** : L3.
> **Crates** : `crates/axle_stdlib/` (`.axle` signatures + Rust
> FFI), `crates/axle_runtime/` (process-wide runtime ABI),
> `crates/axle_stdlib_macros/` (`#[axle_native]` proc-macro).
> **Source of truth for the *target* architecture** :
> [`.claude/audit/refonte/stdlib_redesign.md`](../audit/refonte/stdlib_redesign.md).
> This file is a *meta-doc* — it tracks the gap between what is
> shipped today and where the redesign is heading. It deliberately
> does NOT re-list every method.

---

## 1. Two-tier architecture

```
Tier A — Rust runtime              crates/axle_runtime/
  → libaxle_runtime.a              statically linked into every
                                   compiled Axle binary.
  → arena, refcount, mutex,
    exception unwind, FFI ABI.

Tier B — Stdlib                    crates/axle_stdlib/
  ├── axle/        *.axle          Class signatures + bodies.
  │                                Pre-compiled to LLVM bitcode
  │                                by build.rs and embedded as
  │                                STDLIB_BITCODE.
  └── native/      *.rs            #[axle_native] FFI symbols
                                   (__axle_stdlib_*) for the
                                   methods marked `native fn`.
```

Sema receives the `StdlibMetadata` via `AnalyzeOptions::with_stdlib`
(deserialised from the embedded blob — see `07-CLI-BUILD.md` §4).
Codegen links every user module against the embedded
`STDLIB_BITCODE` plus the runtime archive ; it never opens a
stdlib `.axle` file at user-compile time.

---

## 2. Currently shipped

The `crates/axle_stdlib/axle/` tree contains seven `.axle`
modules and the prelude manifest. Line counts give a rough idea
of surface area :

| Module | Lines | What's there today |
|---|---|---|
| `lang.axle`        |  85 | `Exception` (`code, message`) + 18 marker subclasses (RuntimeException, IOException, FileNotFoundException, …). Subclasses are empty bodies — see §3 limitation. |
| `system.axle`      |  39 | Free `native fn` : `now`, `nanoTime`, `osName`, `osArch`, `lineSeparator`, `fileSeparator`, `pathSeparator`, `exit`, `sleep`. |
| `process.axle`     |  60 | Free `native fn` : `cwd`, `chdir`, `argc`, `argAt`, `programName`, `getEnv`, `hasEnv`, `setEnv`, `unsetEnv`, `pid`, `parentPid`, `processExit`, `processAbort`. |
| `io.axle`          |  77 | `class File` (exists/length/delete/readAll/writeAll), `class BufferedReader`, `class BufferedWriter`, `class PrintWriter`, factory fns `fileNew`, `bufferedReaderNew`, etc. |
| `net.axle`         |  66 | `class Socket`, `class ServerSocket`, `class HttpClient` (skeletal). |
| `collections.axle` | 445 | `interface Iterator` / `Collection`, `class ArrayList<T>` / `LinkedList<T>` / `HashMap<K,V>` / `HashSet<T>`. Bodies still throw `UnsupportedOperationException` for many ops — the Rust impls in `native/collections.rs` are not yet wired through `#[axle_native]`. |
| `concurrent.axle`  | 180 | `interface Runnable`, `class Thread`, `class ReentrantLock`, `class Channel` / `UnboundedChannel` / `BoundedChannel`, `class ThreadPoolExecutor`, `class AtomicInteger`. |
| `prelude.toml`     |   — | Auto-imported symbols (free fns + types + lowered `__intrinsics`). |

The Rust side (`crates/axle_stdlib/native/`) totals ~3 000 lines :

| File | Lines | Role |
|---|---|---|
| `system.rs`      | 164 | Time, OS info, exit, sleep. |
| `process.rs`     | 236 | argv, cwd, env, pid. |
| `io.rs`          | 612 | File / BufferedReader / BufferedWriter / PrintWriter natives. |
| `net.rs`         | 472 | Socket / ServerSocket / HttpClient. |
| `concurrent.rs`  | 611 | Threads, locks, channels, atomics, executor. |
| `collections.rs` | 602 | Pure-Rust `ArrayList` / `HashMap` / `HashSet` (single-thread + concurrent variants). **Not yet linked to the `.axle` side.** |
| `handles.rs`     | 113 | `i32 → Box<dyn Any>` registry for opaque handles. |
| `marshal.rs`     | 150 | `AxleString` / `AxleException` FFI shapes. |
| `errors.rs`      |  25 | `AxleResult` helpers. |

---

## 3. Known limitations of the current stdlib

These are documented in the redesign doc §1.1 ; tracked here so
each one has a stable reference :

1. **No exception field inheritance.** `class IOException extends
   Exception { }` does not inherit `code` / `message` because
   class layout doesn't yet embed base-class fields. Workaround
   today : construct `Exception` directly with a kind code, or
   redeclare fields on the subclass.
2. **Factory functions instead of constructors.** Today's API
   ships `fileNew(path)`, `bufferedReaderNew(stream)`,
   `atomicIntegerNew(n)` etc. The redesign moves everything to
   `new File("…")` / `new BufferedReader(stream)`.
3. **Handle fields are public.** `BufferedReader.inner : i32`,
   `Thread.runnable : i32` etc. leak the registry id. The
   redesign marks them `private`.
4. **Collections bodies still throw.** Many `ArrayList` / `HashMap`
   methods raise `UnsupportedOperationException` because the
   `#[axle_native]` symbols on the Rust side are not yet bridged
   to the `.axle` declarations. The Rust impls exist, the bridge
   does not.
5. **No `String` class methods.** `string` is a primitive type;
   there is no `s.length()`, `s.split(…)`, `s.trim()`. Users
   work around this with C-FFI helpers.
6. **No `Math`, `Random`, `Date`, `Optional`, `Result`, `Stream`,
   `Scanner`, `StringBuilder`, `Path`.** None of these classes
   exist in the current stdlib.
7. **`InterruptedException` / `IOException` are marker classes.**
   They resolve as type names but cannot be instantiated through
   inheritance because of (1).
8. **No `static fn` on classes yet.** `System.now()` /
   `Math.abs(x)` are not callable as class-static methods —
   they ship as free functions in the prelude. The parser does
   not yet accept `static fn` inside class bodies.
9. **Catch is exact-type, not subtype.** Codegen's compile-time
   dispatch compares class ids exactly. `catch (Exception e)`
   only catches values whose static type IS `Exception` ;
   subclass dispatch is queued behind RTTI / landing-pad work
   (Priority 1 in `.claude/roadmap/remaining.md`).

---

## 4. Target architecture

The full target is documented in
[`.claude/audit/refonte/stdlib_redesign.md`](../audit/refonte/stdlib_redesign.md).
At a glance, the redesign reorganises the stdlib into twelve
modules :

| Module | Headline classes |
|---|---|
| `std/lang`        | `Throwable`, `Exception`, full exception hierarchy, `Object`, `Comparable<T>`, `Iterable<T>`, `Iterator<T>`, `Closeable`, `AutoCloseable`. |
| `std/text`        | `String` (class layered on the primitive), `StringBuilder`, `Integer`/`Long`/`Float`/`Double`/`Boolean`/`Char` boxing wrappers with `parseX`. |
| `std/io`          | `File`, `Path`, `InputStream`/`OutputStream`, `Reader`/`Writer`, `BufferedReader`/`BufferedWriter`, `PrintWriter`, `Scanner`, `Console`. |
| `std/net`         | `InetAddress`, `Socket`, `ServerSocket`, `HttpRequest`/`HttpResponse`/`HttpClient` with `HttpMethod` enum. |
| `std/collections` | `List<T>` / `Set<T>` / `Map<K,V>` interfaces, `ArrayList` / `LinkedList` / `ArrayDeque` / `HashMap` / `TreeMap` / `LinkedHashMap` / `HashSet` / `TreeSet` / `LinkedHashSet`, `Stream<T>` (gated on lambdas), `Collections` static utilities. |
| `std/concurrent`  | `Thread`, `Lock`/`ReentrantLock`/`ReadWriteLock`/`Condition`, `Channel<T>` (unbounded + bounded), `AtomicInteger`/`Long`/`Boolean`/`Reference`, `Executor`/`ExecutorService`/`ThreadPoolExecutor`/`Executors`. |
| `std/system`      | `class System` with statics (`now`, `nanoTime`, `osName`, `arch`, `lineSeparator`, exit, gc, `getProperty`/`setProperty`) and standard streams (`stdin`/`stdout`/`stderr`). |
| `std/process`     | `class Process` with statics (`args`/`argv`/`programName`, `cwd`/`chdir`, `env`/`setEnv`/`envAll`, `pid`/`parentPid`, exit/abort/sleep). |
| `std/math`        | `class Math` (PI/E/TAU + 30+ static numeric fns). |
| `std/random`      | `class Random` (per-instance + `Random.global()`). |
| `std/time`        | `Instant`, `Duration`, `LocalDateTime`. |
| `std/util`        | `Optional<T>`, `Result<T,E>`, `Pair<A,B>`. |

Deferred for later phases : `std/json`, `std/regex`, `std/encoding`,
`std/crypto`, `std/log`, `std/db`.

`std/ffi` and `std/testing` are out of scope for the current
redesign — neither has a target shape in
`.claude/audit/refonte/stdlib_redesign.md` and no module is
planned. FFI today goes through `extern "C"` on the user side
(see `specs/11-LANGUAGE-DESIGN.md` §13); a unit-test framework
remains tracked separately should the need land.

---

## 5. Key design decisions (recap)

These are pulled from the redesign doc §2–§7. They drive every
new module added to the stdlib :

- **Java first, with pragmatic borrows.** Classes + interfaces
  are first-class. Streams, exception hierarchy, AutoCloseable,
  builder pattern.
- **Constructors, not factory functions.** `new File(path)`, not
  `fileNew(path)`. Codegen already supports
  `HirCallTarget::Constructor`.
- **`System` vs `Process` split.** `System` exposes runtime
  invariants (clocks, OS info, standard streams). `Process`
  exposes the launched executable's state (argv, cwd, env, pid).
  `Process.exit` is a deliberate alias of `System.exit`.
- **`String` is primitive *and* class.** The prelude aliases the
  primitive type to `std/text::String`. Methods come from the
  class ; the primitive keeps its zero-cost calling convention.
- **`T?` *and* `Optional<T>` coexist.** `T?` is the native
  zero-cost nullable ; `Optional<T>` is for functional pipelines.
- **Exception hierarchy is enforced by sema.** Every `throw e`
  must carry a class type that derives from `Exception` (E0005).
  The Java checked-vs-unchecked distinction (`RuntimeException`
  doesn't require `throws`) is a future sema refinement.
- **Lambdas gate `Stream` / `Optional.map` / `forEach(consumer)`.**
  Until lambda lowering lands in codegen, the `Stream` API ships
  through explicit `Consumer<T>` / `Function<T,R>` interface
  instantiations (Java pre-8 style) or is omitted entirely.
- **No GC.** `System.gc()` ships as a no-op stub for
  source-compatibility ; finalisers are not planned.

---

## 6. Migration plan

The redesign doc §6 lays out nine phases :

1. **Foundations** — enable `private` and `static fn` in the
   parser ; flesh out the exception hierarchy in `std/lang`.
2. **`std/system` + `std/process`** — drop the `placeholder`
   field, ship `Process` with argv/cwd/env/pid.
3. **Strings** — `class String` + `StringBuilder` +
   `Integer.parseInt` etc.
4. **IO** — `InputStream`/`OutputStream`/`Reader`/`Writer`
   hierarchy, `Scanner`, `Console`, enriched `File`.
5. **Collections** — wire `ArrayList`/`HashMap`/`HashSet` to the
   existing native impls ; ship `LinkedList`, `ArrayDeque`,
   `TreeMap`, `TreeSet` once generics are fully lowered.
6. **Concurrent** — `AtomicLong`/`AtomicBoolean`/`AtomicReference`,
   `ReadWriteLock`, `Condition`, `CountDownLatch`, `Semaphore`,
   `Executors` factory + `Future<T>`.
7. **Math / Random / Time** — full `Math`, `Random`, `Instant`,
   `Duration`, `LocalDateTime`.
8. **Optional / Result / Stream** — gated on lambda lowering.
9. **Documentation & tests** — per-class samples in
   `tests/samples/compile_pass/stdlib/` + a generated
   `crates/axle_stdlib/README.md`.

Phase numbering matches the redesign doc. Each phase lands as
small commits ; the tracker is in
`.claude/roadmap/remaining.md`.

---

## 7. Validation criteria

The end state for the refonte (per redesign doc §8) :

- [ ] No `// Stub` or unjustified `return null` in `axle/*.axle`.
- [ ] Full exception hierarchy ; `throw new IOException("msg")`
      works everywhere.
- [ ] `Process.argv()` / `Process.cwd()` / `Process.env("HOME")`
      pass an end-to-end `compile_pass` sample.
- [ ] `cargo test --workspace` ≥ baseline + 30–50 new stdlib
      samples per module.
- [ ] No `xxxNew(…)` factory in user-facing samples — only
      `new Xxx(…)`.
- [ ] `bash tools/check_no_dummy_span.sh` and other guard scripts
      remain green.
- [ ] `axle build hello.axle && ./hello` stays ≤ 5 s for a
      < 100 LOC file.

**Next** → [09-MEMORY.md](09-MEMORY.md). The async / concurrency
deep dive lives in [`specs/10-ASYNC-AWAIT.md`](specs/10-ASYNC-AWAIT.md).
