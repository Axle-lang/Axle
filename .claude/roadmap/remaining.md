# Axle — open-work ledger

Single source of truth for work still open across the compiler.
Closed items live in `git log`. Consolidates the seven
previously-scattered audit / roadmap docs.

---

## Table of contents

1. [Context & ground rules](#1-context--ground-rules)
2. [Open runtime bugs](#2-open-runtime-bugs)
3. [Native → Axle migration (strategic)](#3-native--axle-migration-strategic)
4. [Stdlib & runtime hardening](#4-stdlib--runtime-hardening)
5. [Sema work](#5-sema-work)
6. [Codegen work](#6-codegen-work)
7. [LSP Phase 5](#7-lsp-phase-5)
8. [SIMD Phase 3 + follow-up](#8-simd-phase-3--follow-up)
9. [CLI / tooling](#9-cli--tooling)
10. [Maintenance refactors](#10-maintenance-refactors)
11. [Stdlib redesign — open decisions](#11-stdlib-redesign--open-decisions)
12. [Resumption checklist](#12-resumption-checklist)
13. [Invariants to preserve](#13-invariants-to-preserve)
14. [Tripwires](#14-tripwires)

---

## 1. Context & ground rules

The pipeline is HIR-first: `AST → HIR (axle_sema) → LLVM IR
(axle_codegen) → binary`. Architecture map at
`.claude/audit/sema_codegen_map.md`; layering rules in
`.claude/docs/00-SETUP.md` §6 (R-01…R-08).

Hard contracts that must not regress:

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly. Do not re-add a `TypedProgram` wrapper.
- **Errors sorted deterministically.** `analyze_with_opts` returns
  errors sorted by `(span.start, code)`.
- **9 cross-pass invariants pass** —
  `crates/axle_sema/tests/invariants.rs`.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation; the `prelude.toml` → `stdlib_meta.bin`
  path is authoritative.

API surface lives in the source: `crates/axle_stdlib/axle/*.axle`
+ `crates/axle_runtime/axle/*.axle` are the user-visible
declarations. Rust-side bindings sit next door under
`native/*.rs` / `src/`. No external inventory doc — read the
code.

---

## 2. Open runtime bugs

Surface bugs surfaced by the stdlib compile_pass coverage sweep
that still need investigation or are dependent on bigger fixes:

- **`process::argAt` — possible SIGSEGV.** A defensive null-check
  on the `out: *mut AxleString` parameter landed in `8c713994`.
  If the segfault persists, root cause is deeper — codegen-side
  stack-slot alignment for the out-param, or interaction with
  `_err`. Re-test under the new null-check; escalate as a codegen
  bug if still firing.

- **`ThreadPoolExecutor` — unusable, stale `stdlib_meta.bin`.** Any
  program referencing `ThreadPoolExecutor` fails sema with
  "stdlib metadata references unknown type `Runnable`". `Runnable`
  is an `interface` in `concurrent.axle`; the embedded
  `stdlib_meta.bin` doesn't carry it. Teach the metadata serialiser
  (`axle_stdlib/build.rs`) about `interface` declarations.

---

## 3. Native → Axle migration (strategic)

The runtime-stability review framed the right line of partition:
**native = OS boundary, Axle = data structures and logic**. Today
native has overshot — collections, StringBuilder, even some
pure-algo modules (checksum, version) live in Rust. The strategic
chantier is bringing those back inside Axle's memory model
(escape analysis, arena, refcount, deterministic free). It is
gated on language extensions that don't exist yet.

### 3.1 Why it matters

Native code is opaque to Axle analyses:

- Escape analysis can never promote a `HashMap` to the stack or
  put it in an arena — sema sees only an `i64` handle.
- Collections allocate through `std::alloc`, not
  `axle_arena_allocate` / `axle_shared_alloc`. `arena_reset()`
  frees zero bytes of collection storage.
- Every `map.put` pays an FFI boundary + the collection's own
  `Mutex`. A `Vec` operation that should be inline is a foreign
  call.

The original design intent — *small native footprint
(libc + alloc) + everything else in Axle* — is the right shape;
collections drifting native is the regression to undo.

### 3.2 What blocks pure-Axle collections (LANGUAGE features)

- **Dynamic raw alloc on the Axle side.** Static `i32[N]` works;
  dynamic-size buffers + grow + memcpy need `axle_arena_allocate`
  / `axle_heap_alloc` callable from `.axle` source, with pointer
  arithmetic primitives.
- **`T[]` truly generic.** Phase 3 mono works for methods on
  generic classes but not for array types — `T[N]` where `T` is a
  type parameter degrades. Need codegen-aware specialisation for
  array element types.
- **`unsafe` blocks in surface Axle.** A no-bounds-check buffer
  access (the hot path of `ArrayList.get`) needs an escape hatch.
- **`hashCode(t: T)` generic.** Without trait dispatch or
  reflection, hashing arbitrary `T` is impossible from pure Axle.
  Rust impls cheat via `Hash` impl per mono dim; Axle needs an
  equivalent (`interface Hashable { hashCode() }` with required
  implementation, or compiler-synthesised hash by mono dim).
- **`cfg`-like platform conditionals.** Cross-platform syscall
  bindings need `#[cfg(windows)]` / `#[cfg(unix)]` equivalents on
  the Axle side. Today the only path is doing platform branching
  inside a `axle_runtime::syscall` Rust wrapper.

Until those land, pure-Axle data structures are restricted to
concrete-dim wrappers (`IntList` on `i32[N]`, etc.). The generic
`ArrayList<T>` necessarily routes through Rust.

**Note**: Phase 3 FFI monomorphisation (codegen mangling + per-T
Rust impls) is **landed** — sema clones methods per T, codegen
lowers via the standard FunctionId path, and the Rust side ships
`__axle_stdlib_collections_<Class>_<dim>_<method>` symbols for
i32/i64/f64/string. `tests/samples/compile_pass/stdlib/collections/generic_arraylist.axle`
exercises it end-to-end. The blocker for Axle-pur collections is
**not** mono — it's the language features listed above.

### 3.3 What MIGHT migrate now (no language extension needed)

- **`std/core/ascii`, `std/core/bits`, `std/core/checks`** — pure
  bitwise / boolean algos. Currently native for no reason.
- **`std/text/checksum` (CRC32, Adler-32)** — pure integer
  arithmetic.
- **`std/text/version` (semver parse + compare)** — string +
  integer ops, no FFI need.
- **`std/text/escape` (HTML / shell / SQL escaping)** — string
  scan + replace.

Migration plan per module:
1. Pick one (start with `core/bits` — smallest).
2. Re-implement methods in `.axle` using existing primitives
   (`string.length()`, `&`, `>>`, etc).
3. Drop the `native/*.rs` file and the corresponding `#[axle_native]`
   exports.
4. Verify `build.rs::validate_coherence` reports no missing
   symbols.
5. Run the module's compile_pass sample.

### 3.4 Mid-term enabler: `axle_runtime::syscall` layer

Pre-condition to migrating IO / Process / Time off ad-hoc
`std::fs` / `std::process` calls into a unified surface. Even
before any Axle-side pure rewrite, this consolidates dispersed
Rust code into one cross-platform shim layer.

Shape:

```rust
// crates/axle_runtime/src/syscall/mod.rs (NEW)
pub mod fs;       // open, read, write, close, fstat, …
pub mod process;  // getpid, getppid, exec, spawn, env_get, …
pub mod time;     // monotonic_now, system_now, sleep_ms, …
pub mod net;      // socket, bind, connect, send, recv, getaddrinfo, …
```

Each `pub fn` returns `Result<T, std::io::Error>` (caller raises
the Axle exception with the message) or a sentinel for
void-throwing patterns. `#[cfg]`-bridge POSIX / Windows.

Immediate benefit: `axle_stdlib::native::system::process.rs`,
`io/file.rs`, `net/socket.rs`, etc. stop mixing platforms inline
and route through `axle_runtime::syscall`.

### 3.5 Long-term enabler: lambdas

Per remaining.md v1 estimate: ~2 weeks. Anonymous fn + closure
capture struct, `captures: Vec<LocalId>` on `HirLambda`, dedicated
`EscapeCollector` walker. Unblocks:

- `Optional.map` / `Optional.filter` / `Optional.ifPresent`
- `Stream<T>` API (Java 8 shape: filter / map / flatMap / forEach /
  collect / reduce)
- `Map.computeIfAbsent`
- `Thread.start(runnable)` + `ThreadPoolExecutor.execute(task)`
  (today UOE because the Runnable callback ABI is missing)

---

## 4. Stdlib & runtime hardening

### 4.1 Handles cycle of life (P1)

- **Codegen emits automatic `close()`/`release` at scope end**
  for non-escaping bindings to `Closeable` classes and to all
  handle-backed stdlib collections. Today every `new HashMap()`
  in a loop leaks structurally — the registry was killed in the
  raw-pointer migration, but bare `Box::into_raw` returns still
  require an explicit free that codegen does not emit. Extend
  the existing `defer` / cleanup mechanism to the `Closeable`
  interface.

- **Type / generation tagging on handles.** Today a handle is a
  raw `i64` pointer with no in-band tag. Wrong-`T` dispatch is
  prevented only by codegen emitting the receiver-typed FFI
  symbol. A double-`close` is silent UB. Options:
  - `struct Handle { tag: u16, generation: u16, ptr: usize }`
    packed in 64 bits — costs one mask per access, gains UAF
    detection.
  - Or a process-wide `HashSet<i64>` of live handles checked in
    `with` / `with_mut` until codegen scope-end emission lands.
  Pick one before exposing handles in user-defined classes.

### 4.2 Migration `handles::with(...)` → `with_or_*` (~125 sites)

The mechanical follow-up to the ReadWriteLock / CountDownLatch
migration in `8c713994`. Three remaining shapes:

- **~70 sites** : `handles::with(...).unwrap_or(default)` →
  `handles::with_or_default` (gain marginal, mostly cosmetic).
- **~30 sites** : `match handles::with(...) { Some(Ok)/Some(Err)/None }`
  → `with_or_raise`. Concentrated in `concurrent/{atomics,locks}.rs`.
- **~25 sites** : typed `Option<T>` → raise on `None` →
  `with_some_or_raise`.

Tracked as a single mechanical commit; not blocking.

### 4.3 Eager-format of `with_some_or_raise` diagnostic strings

Several call sites pass `&handles::diag::invalid_handle_for("X")`
as the `not_found_msg`. The `format!` runs on every call, even
on the happy path. Either pass `&str` literal where the message
is static, or make `with_some_or_raise` take a closure.

### 4.4 Exception placeholder size

24 bytes hard-coded as the largest stdlib exception base layout
(see `runtime/exception.rs:271`). Once field inheritance lands,
this needs to be a compile-time assertion against
`size_of::<ExceptionBase>()` rather than a magic constant.

---

## 5. Sema work

### 5.0 `Shared<T>` aliasing — `RefcountInc` on copy

`transforms::drop_insertion` inserts a `RefcountDec` at scope-exit
for every `HeapShared` binding; codegen branches on the runtime's
`i32` return to emit the dtor + `axle_shared_free` when the count
hits zero. The remaining gap is aliasing: `let q = p` on a
`Shared<T>` binding doesn't yet insert a `RefcountInc` at the
alias site, so the per-scope dec would drop the count below the
actual reachable references.

To wire it:

1. Walk every `HirStmtKind::VariableDecl` whose init reads a
   `HeapShared` binding (Local/Param read on the rhs) and whose
   `decl.ty` is also `HeapShared`. Insert
   `HirExprKind::RefcountInc(Local(src))` as a side-effect before
   the decl (or fold into the init expression).
2. Same for assignment statements and function-call argument
   passing where the callee param is `HeapShared`.
3. `BindingState::LiveShared` is reserved in
   `checks/ownership/flow/state.rs` for the future link with the
   flow walker.

Until this lands, aliasing a `Shared<T>` binding triggers a UAF
at the dec site (count drops to zero while the alias is still
live). Programs using `Shared<T>` without aliasing are unaffected.

### 5.1 Module-qualified import access

`use std::math; math::sqrt(2.0)` is rejected — sema only handles
`use std::math::sqrt;` (item-by-item). Two paths:

1. Surface a real namespace binding when `use <module-path>;`
   appears without a trailing item, walk module exports for
   `<alias>::name`.
2. Reject the module-form `use` at parse time with a diagnostic
   pointing the user to the item form.

Pick (1) for ergonomics; `mod_path` constants in
`axle_common::abi` already carry the per-module name.

### 5.2 `string` + `null` diagnostic polish

- `s = s + 55;` (s : string) — **rejected**. Add implicit
  `i32 → string` coercion in binop typing for `String + T`, or
  surface a hint pointing at `i32ToString`.
- `s = s + null;` (s : string) — **accepted** silently, produces
  `"null"` literal à la Java. Either document or reject in
  parallel with the `T + null` case.
- `s = null;` (s : string) — message wrong:
  `Cannot assign void? to a slot of type String` (capital S = the
  boxed class form that doesn't exist in surface syntax).
  Special-case the source-side `null`-literal type; render target
  with its surface spelling.

### 5.3 Multi-day sema features

- `consume::check` is **branch-blind**. False positive E0280 on
  `if/else` branches that each consume an `own<T>` exactly once.
  Make the flow-sensitive tracker default.
- Flow-ownership loop tracker false positives on rebind in scope.
- `spawn fn(&local, ...)` capture-borrow detection. Axle has no
  surface `&` operator today; escape analysis may need extension
  when stack-allocated args reach a thread.
- Double `await` on the same future — sema linear analysis.

### 5.4 Checked vs unchecked exception refinement

Sema accepts any `throw e` deriving from `Exception` without
distinguishing checked / unchecked. Refine E0005 to require the
`throws` clause on checked exceptions
(`IOException` / `ParseException` / `InterruptedException`
families). `RuntimeException` and descendants stay unchecked.

---

## 6. Codegen work

### 6.1 LLVM-EH stricte (re-open when inkwell exposes funclets)

Polling MVP for `try`/`catch` is shipped and verified on Windows
MSVC. LLVM-EH stricte (`invoke` / `landingpad` / `resume` + MSVC
SEH funclets) is blocked on inkwell exposing `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. Re-open when those
ship, or when codegen is willing to call `LLVMBuildCatchPad` /
`LLVMBuildCatchSwitch` directly via `llvm-sys`.

Polling follow-up still open:

- `readonly` / `memory(read)` attribute on `axle_has_exception`
  to let LLVM hoist the load out of loops (blocked on inkwell
  0.6 exposing the typed `memory(read)` builder).

### 6.2 Sema → HIR enrichment (move decisions out of codegen)

Codegen still derives a handful of LLVM annotations from raw
`HirType` matches. The contract is "sema decides, codegen
transcribes" — these are leaks. Files / count:

- `optimization/nonnull_md.rs` (9 matches) — `!nonnull` metadata.
  Should be `HirAccess.metadata.nonnull: bool` stamped by sema.
- `optimization/tbaa.rs` (5 matches) — alias-class. Should be
  `HirAccess.metadata.alias_class: AliasClass`.
- `loops/auto_hint.rs` (5 matches) — partial: sema already
  stamps `HirLoop.auto_hint`, codegen re-derives in parallel.
  Drop the codegen path.

New HIR fields needed:

```rust
// crates/axle_hir/src/access.rs (NEW)
pub struct AccessMetadata {
    pub nonnull: bool,
    pub align: u32,
    pub alias_class: AliasClass,
    pub range: Option<(i128, i128)>,
}
pub enum AliasClass { Heap, Shared, Stack, Arena, Param, Global }

// crates/axle_hir/src/expr.rs (extend HirCallExpr)
pub struct CallEffect {
    pub pure: bool,
    pub throws: bool,
    pub divergent: bool,
    pub touches_arena: bool,
    pub tail_position: bool,
}

// crates/axle_hir/src/stmt.rs (extend HirIf)
pub struct HirIf {
    // …existing fields…
    pub branch_weight: Option<BranchWeight>,
}
```

Sema analyses to add: `analysis/access_metadata.rs`,
`analysis/branch_weights.rs`, `analysis/call_effects.rs`,
finish `transforms/escape/loop_hint.rs`.

### 6.3 Codegen perf (open)

Medium difficulty, real gains:

- `!alias.scope` / `!noalias` metadata on distinct calloc
  results — extends Opt A. Gain: matmul vectorisable even when
  LLVM-O2 hesitates.
- **Loop strength reduction at sema** — detect
  `(loop_var * const) + invariant`. Gain: **20-40%** on matmul /
  Pascal / GoL at -O0. ~1 day in sema.
- **Stack-promote fixed-size arrays** — extend
  `escape::promote_stack_allocations` to `HirArrayRepeat ≤ 4 KB`
  that does not escape. Gain: **20-30%** on temporary arrays.

Multi-day:

- **True mem2reg sema-side** — phi-node SSA construction at the
  header of each loop. **The** big bottleneck at -O0. Expected
  gain **2-3×** on the O0/O2 ratio.
- **Const propagation HIR-side** — propagate literals through
  locals.
- **Inline expansion non-trivial** — extend `inline_trivial` to
  2-3 statement bodies.

### 6.4 Other open codegen items

- `string_concat` is O(N²). Add runtime variadic
  `__axle_stdlib_io___string_concat_n(parts, count)`.
- `EmitState::locals/params` `HashMap<u32, …>` → `Vec<Option<…>>`
  (LocalId is dense + monotone).
- `inkwell::types::BasicTypeEnum::ScalableVectorType` match arms
  — silent dependency on ARM SVE LLVM types. Wait for inkwell to
  gate behind a feature, or add an
  `unimplemented_unreachable_branch!` macro.
- 32-bit hosts unsupported. The `u64` cache keys mitigate the
  immediate issue; full 32-bit support needs a target sweep.

### 6.5 Deferred-with-rationale (each has a doc-comment at source)

- `is_same_buffer` (`loops/idiom.rs`) — trivial textual check;
  real alias analysis is gated on the ownership rewrite.
- `malloc_array` (`mem/malloc_array.rs`) — runtime count check
  would panic on every dynamic-count site; gated on opt-in flag.
- Linker subprocess timeout (`binary/linker.rs`) — needs
  `wait-timeout` dep or thread+pipe. lld hangs are rare.
- `IdTable::freeze` (`tables.rs`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.

---

## 7. LSP Phase 5

Salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC, plus
ancillary polish (VSCode extension, formatter, find-impl). See
[`lsp-roadmap.md`](lsp-roadmap.md).

Scope: 1-2 weeks. Not blocked on anything external.

---

## 8. SIMD Phase 3 + follow-up

Source : `axle_simd_spec.md`. Phase 0 / 1 / 2 / 4 DONE.

### Phase 3 — Types vectoriels (~1 semaine)

- [ ] `axle_hir/src/ty.rs` — `HirType::Vec { elem: Box<HirType>, lanes: u32 }`.
- [ ] `axle_sema/src/hir_builder/types.rs` — parser `f32x4`, `f32x8`,
      `i32x4`, `i32x8`, `i64x2`, `i64x4`, `f64x2`, `f64x4`, `i16x8`,
      `i16x16`, `i8x16`, `i8x32`, et variantes 512 bits.
- [ ] `axle_sema/src/hir_builder/expr/builtins.rs` — `splat`, `load`,
      `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`.
- [ ] `axle_sema/src/error.rs` — codes E0290 (Vec hors contexte
      numérique), E0293 (load/store sur tableau de taille
      insuffisante).
- [ ] `axle_codegen/src/hir_codegen/types.rs` — `HirType::Vec` →
      `BasicTypeEnum::FloatType(_).vec_type(lanes)` ou
      `IntType(_).vec_type(lanes)`.
- [ ] `axle_codegen/src/hir_codegen/builtins.rs` — chaque builtin →
      intrinsic LLVM (`llvm.fma.v8f32`, etc.).
- [ ] Test : dot product `f32x8` manuel → même résultat que scalaire,
      IR contient `fmuladd`/`llvm.fma.v8f32`.

### Phase 2 follow-up

- [ ] Self-référence dans `!llvm.loop` — inkwell 0.9 n'expose pas
      `LLVMMDNodeInContext2` + `replace_all_uses_with` directement.

---

## 9. CLI / tooling

### Sanitizers

- [ ] `--sanitize=address` / `=undefined` / `=thread`.

### Debug info & assertions

- [ ] `-g` / `--debug-info` — émettre DWARF (via
      `inkwell::debug_info::DebugInfoBuilder`).
- [ ] `--no-strip` — ne pas strip les symboles du binaire final.
- [ ] Macro `debug_log(msg)` ou `@Debug` annotation no-op en release.
- [ ] Syntaxe `assert(cond, msg)` native.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de
      `arena_reset` pour valgrind.

### Tests stress (fixtures missing)

- `binary_emit/` end-to-end (compile + run + exit code check)
- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on the timeout machinery).

### Workflow

- 9 cross-pass invariants in
  `crates/axle_sema/tests/invariants.rs`. Add more as new pass
  orderings ship.

---

## 10. Maintenance refactors

### 10.1 Oversize files (> 400 LoC) — split needed

| Fichier                                       | LoC | Recommandation |
|-----------------------------------------------|-----|----------------|
| `axle_sema/transforms/uninit_alloc.rs`        | 515 | pattern-match-loop dans `uninit_alloc/loop_overwrite_match.rs` |

(Most >400 files from the V1 audit have shipped their splits.
Track new oversize as they appear.)

### 10.2 Folder re-clustering proposed

- `axle_codegen/src/hir_codegen/` — group `simd.rs`, `slot.rs`,
  `spill.rs`, `array_storage.rs`, `termination.rs`, `exit.rs`
  under a `lowering_helpers/` sub-dir, or rattach to natural
  family.
- `axle_codegen/src/hir_codegen/optimization/` →
  `optimization/{annotations/, attrs/, metadata/}`.
- `axle_codegen/src/hir_codegen/ctx/` — sortir `attr/` dans
  son propre dossier sous optimization ; ne garder dans `ctx/`
  que les carriers (`EmitState`, `ModuleCg`, `ProgramCodegen`,
  `EmitFnCtx`).

### 10.3 Architectural rewrites (gros chantiers)

- Split `LowerCtx` (14 pub fields) into `ProgramCtx` +
  `FunctionCtx<'p>` + `ExprCtx<'f>`.
- Split `EmitState` (321 LoC, 6 caches) into `EmitStateLong` +
  `EmitStateScoped` with snapshot/restore.

### 10.4 Visibility refactor

- `EmitState` / `ProgramCodegen::state` exposed `pub(crate)`
  direct. Method-API refactor is invasive (~64 access sites).

### 10.5 Pipeline build vs CLI duplication

`axle_cli::pipeline` and `axle_stdlib/build.rs` both run
`lex / parse / sema::analyze_with_opts` at the front. Extracting
the prefix into a shared `axle_frontend` crate would dedupe but
requires a new crate (build scripts can't depend on `axle_cli`).
Reconsider if the duplication causes a divergence; today both
paths use `analyze_with_opts` directly so the contract is
respected.

---

## 11. Stdlib redesign — open decisions

### 11.1 Conventions consolidées (rappel)

- Pas de factory `xxxNew` — `new IntList()` direct via le ctor
  synthétique routé vers `__axle_stdlib_<mod>_<Class>_new`.
- Dispatch static-style : `Class.method(args)` desugared en
  `(new Class()).method(args)` par sema.
- Handle classes : un champ `handle : i64`. Pas de champ d'état
  autre que le handle.
- Exception classes : zero field, zero method (placeholder).
- Throwing ABI : `(args..., err : *mut AxleException) -> T` avec
  return direct. `err` conservé pour compat ABI mais ignoré
  côté callee. `-> bool` sur natif throws-void = inversé
  (`true` = exception raised, `false` = clean).
- Naming : `handle`, `max` (pas `maximum`), `removeAt(i)` sur
  lists, `remove(arg)` sur sets/maps, `from(s)` pour les
  factories string (`of` reserved).
- Sema enforcement : `throw new X(...)` requires `X` descendant
  de `Exception`. Checked exceptions
  (`IOException` / `ParseException` / `InterruptedException` /
  `TimeoutException` families) require enclosing `throws` clause
  or `catch`.

### 11.2 Stdlib modules outstanding

- **IO complet** — `interface InputStream` / `OutputStream` /
  `Reader` / `Writer` + concretes (`FileInputStream`,
  `FileOutputStream`, `ByteArrayInputStream`,
  `ByteArrayOutputStream`, `Scanner`). Gated on interface
  dispatch.
- **Net layer** — `class InetAddress` (déjà partiel),
  `class HttpRequest` / `HttpResponse` builders + `HttpClient.send(req)`,
  `enum HttpMethod` (gated on enums).
- **Concurrent** — `class Executors` factory,
  `interface ExecutorService` + `class ThreadPoolExecutor` (bridge
  avec `Future<T>`), `interface Condition`, `AtomicReference<T>`
  (gated on generics), real `Thread.start(Runnable)` (gated on
  closures).
- **Date / time** — `class LocalDateTime` (year/month/day wrappers
  + `plusDays` / `format`), `class ZonedDateTime` (timezone, gros).
- **Process spawn** — `class ProcessBuilder` (command, args, env,
  redirect stdin/stdout/stderr), `class Process`
  (`waitFor`/`exitValue`/`destroy`/streams).
- **Boxing wrappers** — `class String`, `class StringBuilder`,
  `class Integer` / `Long` / `Double` / `Float` / `Boolean` /
  `Char` avec `MIN_VALUE` / `MAX_VALUE` + `parseX` static
  overloads. Gated on overload resolution FFI.
- **Modules à venir** (non démarrés) — `std/crypto`, `std/db`,
  `std/json` (validate seulement aujourd'hui, pas de modèle de
  type).
- **`Result<T, E>`** Rust-like — pas urgent (`T?` couvre 80%).

### 11.3 Open API decisions

| # | Question | Recommendation |
|---|---|---|
| 1 | `Process.argv()` inclut-il `argv[0]` ? | Garder les deux : `args()` (Java, sans binary name) + `argv()` (TS/Node, avec). Formaliser quand les arrays côté stdlib seront wired. |
| 2 | Optional vs `T?` ? | Coexistence. `T?` favori pour signatures ; `Optional<T>` pour pipelines fonctionnels une fois les lambdas dispo. |
| 3 | `Result<T, E>` ? | Pas urgent. `throws` couvre la majorité. |
| 4 | Boxing wrappers ? | Attendre overload resolution FFI. |
| 5 | `BigInteger` / `BigDecimal` ? | Hors scope tant que primitifs 64-bit suffisent. Dépendance `num` côté FFI si demandé. |

### 11.4 Known gaps (cosmetic / dependent)

- `Console.println(boolean)` prints `-1` for `true` — codegen
  bool→i32 sign extension. Use `printlnBool` as workaround.
- Field inheritance not wired — subclasses don't get the parent's
  `code` / `message`. Gated on field-inheritance through
  `stdlib_meta.bin`.
- Ctor-throw with `extends Exception` skips the user ctor body.
  Gated on heap-alloc + cross-module inheritance lowering.
- `std/collections` exception placeholders shadow `std/lang`
  versions (stdlib build sees its own copies). Cosmetic — drops
  when cross-module sema is available at build time.

---

## 12. Resumption checklist

- [ ] `cargo test --workspace` green. Baseline: ≈1174 tests
      across 64 suites including 9 cross-pass invariants in
      `crates/axle_sema/tests/invariants.rs` and 1 visitor
      post-order regression in `crates/axle_hir/src/visitor.rs`.
- [ ] `cargo build --workspace` zero warnings.
- [ ] `cargo clippy --workspace -- -D warnings` clean.
- [ ] Smoke test: `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.

---

## 13. Invariants to preserve

- **HIR is the only codegen path.**
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle` compile + run end-to-end.**
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation.
- **Builtin registry is centralised.** `axle_hir::builtins`
  `BUILTIN_NAMES` is the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new variant must
  fail to compile in every consumer until they update.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant: matches in `crates/axle_sema/src/hir_builder/` are
  inside `#[cfg(test)]` only.
- **`use path::X;` is the only module-import shape.** `import` /
  `export` / `from` are no longer reserved keywords.
- **Errors sorted deterministically.**
- **9 cross-pass invariants pass.**

---

## 14. Tripwires

For any pass touching HIR / stdlib / runtime :

1. **HIR sérialisable inchangé pour `stdlib_meta.bin`** — nouveaux
   champs doivent être `#[serde(default)]` quand le type dérive
   Serialize/Deserialize.
2. **`#[axle_native]` proc-macro** ne touche pas aux types/return ;
   les helpers `with_or_*` doivent rester *appelables* depuis du
   code annoté `#[no_mangle] pub extern "C"`.
3. **`MethodId.0` indexe directement `HirTypeDef::Class.methods`**
   — tout split du dispatch table doit préserver l'ordre.
4. **`escape::promote_stack_allocations` rewrite `HirExprKind`** —
   si on enrichit `HirExpr`, le promoter doit copier les champs
   metadata.
5. **`HirVisitMut` est exhaustif** — ajouter un champ à une
   variante casse les walkers ; c'est le bon comportement, mais
   il faut accepter que la phase mette N walkers à jour.
6. **Tests de codegen synthétisent souvent des `HirFunction` sans
   passer par sema** — les helpers d'analyse doivent rester
   *pure-fn-callable*.
7. **`build.rs` du stdlib panique sur la moindre divergence FFI**
   — la migration des shims ne peut pas casser le mangling.
8. **Pas de `panic!` / `unwrap` hors tests** (CLAUDE.md) — tout
   helper introduit retourne `Result` ou `Option`.
9. **Decision log — `spawn` argument shapes.** `spawn fn(args)`
   (free function) et `spawn obj.method(args)` (method receiver
   captured in the thunk) sont les shapes supportées.
   `spawn builtin(args)` contre un builtin Axle comme `println`
   est **intentionally** unsupported — builtins lower as inlined
   LLVM IR or direct printf, no `HirCallTarget::Function` id to
   capture.

---

## Helpers / factories disponibles (référence)

```rust
// crates/axle_stdlib/native/handles.rs
pub mod diag {
    pub fn invalid_handle_for(class: &str) -> String;
}
pub fn register<T: Send + Sync + 'static>(value: T) -> i64;
pub fn with<T: 'static, R>(id: i64, f: impl FnOnce(&T) -> R) -> Option<R>;
pub fn with_or_default<T, R>(id: i64, default: R, f: impl FnOnce(&T) -> R) -> R;
pub fn with_or_raise<T, R, E: Display>(id: i64, raise: HandleRaise, default: R, f: impl FnOnce(&T) -> Result<R, E>) -> R;
pub fn with_some_or_raise<T, R>(id: i64, raise: HandleRaise, not_found_msg: &str, default: R, f: impl FnOnce(&T) -> Option<R>) -> R;
pub fn with_locked<T: Send + Sync + 'static, R>(id: i64, default: R, f: impl FnOnce(&mut T) -> R) -> R;
pub fn with_string<T: 'static>(id: i64, f: impl FnOnce(&T) -> String) -> AxleString;
pub fn release<T: 'static>(id: i64);

// HandleRaise factories
HandleRaise::io("File")               // IOException
HandleRaise::illegal_argument("X")    // IllegalArgumentException
HandleRaise::no_such_element("Map")   // NoSuchElementException
HandleRaise::parse("Pattern")         // ParseException
HandleRaise::index_out_of_bounds("X") // IndexOutOfBoundsException

// crates/axle_runtime/src/marshal.rs
impl AxleString {
    pub fn empty() -> Self;
    pub fn from_rust(s: String) -> Self;
    pub fn as_str(&self) -> &str;
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
}
impl AxleException {
    pub fn raise(kind: &str, message: &str) -> Self;
    pub fn io_exception(msg: &str) -> Self;
    pub fn parse_exception(msg: &str) -> Self;
    pub fn no_such_element(msg: &str) -> Self;
    pub fn index_out_of_bounds(msg: &str) -> Self;
    pub fn file_not_found(path: &str) -> Self;
}
```

---

## Hiérarchie d'exceptions (référence rapide)

```
Throwable                                         [runtime/lang]
├── Error                                         [runtime/lang]
│   ├── OutOfMemoryError                          [pas encore exposé]
│   └── StackOverflowError                        [pas encore exposé]
│
└── Exception                                     [runtime/lang]
    ├── RuntimeException                          (unchecked)
    │   ├── NullPointerException
    │   ├── IllegalArgumentException
    │   ├── IllegalStateException
    │   ├── IndexOutOfBoundsException
    │   ├── ArithmeticException
    │   ├── ClassCastException
    │   ├── UnsupportedOperationException
    │   ├── NoSuchElementException
    │   └── ConcurrentModificationException
    │
    ├── IOException                               (checked)
    │   ├── FileNotFoundException
    │   ├── EOFException
    │   ├── SocketException
    │   ├── ConnectException
    │   └── HttpException
    │
    ├── InterruptedException
    ├── TimeoutException
    └── ParseException
```
