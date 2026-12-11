# Reference 📌

> One of the seven thematic files of the ledger. The `§N.M` numbers are
> **stable identifiers**: they do not follow the order of the document and do not change
> when an entry moves to another file. The table that says in which file each id lives
> is in [`README.md`](README.md).

*Not work to do: context, conventions, invariants, checklists, quick references.*

Each invariant, tripwire or checklist line was checked against the code at the
date of this review: the names, paths and constants cited exist, except for the
passages marked **to reconfirm**, whose name or path was not found.
The numbers are kept; an entry does not change them.

| n | subject | area |
|---|---|---|
| 1 | Context and ground rules | HIR pipeline, hard contracts, API sources |
| 11.1 | Consolidated conventions | exceptions, naming, handles, throwing ABI |
| 11.3 | Open API decisions | stdlib surface (`T?`, `Result`, `malloc`, `floorToInt`) |
| 12 | Resumption checklist | build, tests, clippy, smoke test |
| 13 | Invariants to preserve | HIR, stdlib, builtins, visitors, samples |
| 14 | Tripwires | stale binaries, serialisation, natives, HIR passes |
| 0.2 | Session remainder | query system (P4), fuzz |
| Helpers | Handle and exception factories | `axle_stdlib` native, `axle_runtime` marshal |
| Hierarchy | Exception tree | stdlib `lang.axle` |
| Sprint-11 | Deferred and open debt | codegen, sema, runtime |
| 0.06 | Latent assumptions, sound today | codegen, runtime, sema |
| Decided mechanisms | What we do not reopen | sema, codegen, kernels |

---

### 1. Context & ground rules

The pipeline is HIR-first: `AST → HIR (axle_sema) → LLVM IR
(axle_codegen) → binary`. Architecture and layering rules (R-01…R-09)
live in `docs/internal/overview/pipeline.md` +
`docs/internal/overview/crate-layout.md`.

Hard contracts that must not regress:

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly. Do not re-add a `TypedProgram` wrapper.
- **Errors sorted deterministically.** `analyze_with_opts` returns
  errors sorted by `(span.start, code)` (`crates/2-sema/axle_sema_lowering/src/lowering/crate_front.rs`).
- **the cross-pass invariants suite passes** —
  `crates/2-sema/axle_sema/tests/invariants.rs`; it locks the pass ordering
  end to end, so a reordered pass reddens it rather than a page.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation; the `prelude.toml` → `stdlib_meta.bin`
  path is authoritative.

API surface lives in the source: `crates/5-stdlib/axle_stdlib/axle/<group>/*.axle`
+ `crates/4-runtime/axle_runtime/axle/*.axle` are the user-visible
declarations. Rust-side bindings sit next door under
`native/*.rs` / `src/`. No external inventory doc — read the
code.

---

#### 11.1 Consolidated conventions (reminder)

- No `xxxNew` factory — `new ArrayList<i32>()` directly, via the synthetic ctor routed
  to `__axle_stdlib_<mod>_<Class>_new`.
- Static-style dispatch: `Class.method(args)` desugared into
  `(new Class()).method(args)` by sema.
- Handle classes: one field `handle : i64`. No state field
  other than the handle.
- Exception classes: the root `Exception`
  (`crates/5-stdlib/axle_stdlib/axle/lang/lang.axle`, root to reconfirm) carries `message : string`, its
  constructor and `getMessage()`; each subclass is an empty body
  that adds neither field nor method.
- Throwing ABI: no output parameter. A function that throws leaves
  the exception in a thread-local slot of the runtime, and the caller
  emits an `axle_has_exception()` poll after each call it does not know
  to be non-throwing. The detail is in
  [`docs/internal/codegen/lowering/exceptions.md`](/docs/internal/codegen/lowering/exceptions.md).
- Naming: `handle`, `max` (not `maximum`), `removeAt(i)` on
  lists, `remove(arg)` on sets/maps, `from(s)` for the
  string factories (`of` reserved).
- Sema enforcement: `throw X(...)` requires `X` to descend
  from `Exception`. In user code every thrown / propagated exception —
  checked *or* unchecked — must be declared in the enclosing `! E`
  return set or caught (E0005, total non-silence); stdlib code is
  lenient. The error set lives in the return type (`: R ! E1, E2`);
  there is no `throws` keyword.

#### 11.3 Open API decisions

| # | Question | Recommendation |
|---|---|---|
| 2 | Optional vs `T?` ? | Coexistence. `T?` preferred for signatures; `Optional<T>` for functional pipelines once lambdas are available. |
| 3 | `Result<T, E>` ? | Not urgent. The error set `! E` covers the majority. |
| 4 | Boxing wrappers ? | Wait for FFI overload resolution. |
| 5 | `BigInteger` / `BigDecimal` ? | Out of scope while 64-bit primitives suffice. `num` dependency on the FFI side if requested. |
| 7 | `floorToInt` / `truncToInt` / `ceilToInt` return `i64` | Consistent among themselves and documented (`crates/5-stdlib/axle_stdlib/axle/numeric/math.axle`), but the choice is justified nowhere, and a caller who wants an `i32` writes an `as i32` at every site. Three ways out: add `floorToI32` alongside (no break) · change the return type (**silent break**: existing code still compiles and truncates) · `floor() : f64` plus a single explicit cast. |

### 12. Resumption checklist

- [ ] `cargo test --workspace` green, including the cross-pass
      invariants in `crates/2-sema/axle_sema/tests/invariants.rs` and the
      visitor post-order regression in
      `crates/0-base/axle_hir/src/visitor/mod.rs`.
- [ ] `cargo build --workspace` zero warnings.
- [ ] `cargo clippy --workspace -- -D warnings` clean.
- [ ] Smoke test: `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.

---

### 13. Invariants to preserve

- **HIR is the only codegen path.**
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle` compile + run end-to-end.**
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation.
- **Builtin registry is centralised.** `axle_hir_core::builtins`
  (`axle_hir_core/src/tables/builtins/table.rs`) — one declarative `BuiltinSpec`
  per builtin (name, arity, return type, memory/ownership effect) — is
  the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new variant must
  fail to compile in every consumer until they update.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant: matches in `crates/2-sema/axle_sema_lowering/src/hir_builder/` are
  inside `#[cfg(test)]` only.
- **`use path::X;` is the only module-import shape.** `import` /
  `export` / `from` are not reserved keywords.
- **Errors sorted deterministically.**
- **The cross-pass invariants suite passes.**

---

### 14. Tripwires

For any pass touching HIR / stdlib / runtime:

0. **Two stale binaries silently lie about your change.**
   - The MCP server runs `target/release/axle-mcp.exe` and links the
     compiler *in-process*. `cargo build -p axle_mcp` builds the
     **debug** and prints "Finished": the server keeps answering
     with the old compiler, without the slightest warning. Rebuild
     `--release`, `axle_restart`, reconnect. The rebuild fails with
     `os error 5` as long as the process holds the exe → stop the server
     first. Sign: the emitted IR contains a symbol that the tree has
     removed.
   - `target/debug/deps/axle_runtime.lib` is searched **before**
     `target/debug/` (the test binary lives in `deps/`). An orphaned copy
     there makes `cargo test -p axle_cli --test integration` link against
     a stale runtime, and `cargo build -p axle_runtime` does not
     refresh it. Delete it.

   Always cross-check with `cargo run -p axle_cli -- build f.axle
   --emit={hir,llvm}`, which uses the freshly compiled code.

1. **Serialisable HIR unchanged for `stdlib_meta.bin`** — new
   fields must be `#[serde(default)]` when the type derives
   Serialize/Deserialize.
2. **`#[axle_native]` proc-macro** does not touch types/return;
   the `with_or_*` helpers must remain *callable* from
   code annotated `#[no_mangle] pub extern "C"`.
3. **`MethodId.0` indexes `HirTypeDef::Class.methods` directly**
   — any split of the dispatch table must preserve the order.
4. **`escape::promote_stack_allocations` rewrites `HirExprKind`** —
   if `HirExpr` gains fields, the promoter must copy the
   metadata fields.
5. **`HirVisitMut` is exhaustive** — adding a field to a
   variant breaks the walkers; that is the right behaviour, but
   one must accept that the phase updates N walkers.
6. **Codegen tests often synthesise `HirFunction`s without
   going through sema** — the analysis helpers must remain
   *pure-fn-callable*.
7. **The stdlib `build.rs` panics on the slightest FFI divergence**
   — migrating the shims cannot break the mangling.
8. **No `panic!` / `unwrap` outside tests** (CLAUDE.md) — every
   helper introduced returns `Result` or `Option`.
9. **Decision log — `spawn` argument shapes.** `spawn fn(args)`
   (free function), `spawn obj.method(args)` (method receiver
   captured in the thunk) and `spawn new Class(args)` (the ctor runs
   inside the thunk) are the supported shapes.
   `spawn builtin(args)` against an Axle builtin such as `println`
   is **intentionally** unsupported — builtins lower as inlined
   LLVM IR or direct printf, no `HirCallTarget::Function` id to
   capture.

**Patterns to keep watching across future audits**

10. **`.expect()` in prod code** — an `.expect(msg)` is admissible only
    when `msg` states the invariant that makes the panic unreachable
    (CONV-022). `axle_internal_lint`'s `no-panic-family` rejects the empty message;
    the quality of a non-empty one is a review call, not a grep.
11. **Silent `_ => { ... }` fallback in HIR visitors** — escape
    collector, termination walker, ownership walker all used to
    leak this shape. New visitors must be exhaustive; let the
    compiler flag missing arms.
12. **Return code ignored on `RuntimeCall`** — `refcount_dec`
    was the original offender (closed in G-02). Audit any new
    runtime shim with a non-void return.
13. **Documentation lying about Drop / free** — `AxleString`'s
    doc claimed it freed via `Drop` for years before G-01
    wired the actual scope-exit emission. Cross-check every
    ownership doc against `git grep`.
14. **Thread-local zeroed placeholders** — C-04's exception
    payload was the source. Any new thread-local `UnsafeCell`
    placeholder deserves a payload-class-specific check.

---

### 0.2 — Session remainder (resumption order)

- **P4 — query system**: the whole-artifact cache exists
  (`axle_cli::build_cache`, `.axle-cache/`), not the query layer.
  Stage 0 = scaffold `crates/axle_db` (absent from `crates/` at review; Query/Db/MemoryCache + cycle
  detection), then Stage 1 (TokenizeQ / ParseModuleQ behind
  `AXLE_DB_DISABLED=1`). What remains to cache is listed in §15.2; the
  detailed plan is in `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md`.
- **Fuzz generators H2/H3** (`ast_gen`/`hir_gen`): the invariant oracle
  is in place, the typed generators are not — M-L each. Same item as the
  first point of [`tooling.md`](tooling.md) §15.3.

### Available helpers / factories (reference)

```rust
// crates/5-stdlib/axle_stdlib/native/handles.rs
// crates/5-stdlib/axle_stdlib/native/diagnostics.rs
pub fn invalid_handle_for(class: &str) -> String;
pub fn register<T: Send + Sync + 'static>(value: T) -> i64;
pub fn register_locked<T: Send + 'static>(value: T) -> i64;
pub fn with<T: 'static, R>(handle: i64, f: impl FnOnce(&T) -> R) -> Option<R>;
pub fn with_or_default<T, R>(handle: i64, default: R, f: impl FnOnce(&T) -> R) -> R;
pub fn with_or_raise<T, R, E: Display>(handle: i64, raise: HandleRaise<'_>, default: R, f: impl FnOnce(&T) -> Result<R, E>) -> R;
pub fn with_mut<T: 'static, R>(handle: i64, f: impl FnOnce(&mut T) -> R) -> Option<R>;
pub fn with_locked<T: 'static, R>(handle: i64, default: R, f: impl FnOnce(&mut T) -> R) -> R;
pub fn with_string<T: 'static>(handle: i64, f: impl FnOnce(&T) -> String) -> AxleString;
pub fn release<T: 'static>(handle: i64);

// HandleRaise factories
HandleRaise::io("File")               // IOException
HandleRaise::illegal_argument("X")    // IllegalArgumentException
HandleRaise::no_such_element("Map")   // NoSuchElementException
HandleRaise::parse("Pattern")         // ParseException
HandleRaise::index_out_of_bounds("X") // IndexOutOfBoundsException

// crates/4-runtime/axle_runtime/src/ffi/marshal/{mod,exception}.rs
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

### Exception hierarchy (quick reference)

```
Exception                                         [stdlib lang/lang.axle, root]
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

---

## Sprint-11 remediation — deferred/open

Findings from the sprint-11 consolidation audits that are **not** closed — each
needs a sema/runtime decision, an @arch call, or a repro test before it can
land. This list is the **only** record of them: the audit blocks they were
extracted from are pruned, which is what it was written for. Each line is
`severity · file:construct · why deferred`.

- 🟡 S3 · perf codegen/linker — the genuinely-open items surviving the
  `audit/perf/{codegen,linker}/` notes (`libaxle_stdlib.a`'s
  optional `net` feature inflating the on-disk archive / build time — measured
  to NOT reach the final linked binary, `--gc-sections` already prunes it
  (**re-measurement required**: it is a comparison of two links, to be redone — the run
  must show that the linked binary is unchanged, archive with or without `net`, the
  segment having been removed by `--gc-sections` before reaching it);
  RELR deferred on the glibc floor;
  `.a` runtime `target-cpu=generic` for the residual non-inlined native-IR
  calls; `.eh_frame` on 100%-`nounwind` binaries; `internal_linkage_default`
  default; three under-fed LLVM metadata findings) are tracked with their
  blocking reason in [`optimisations.md`](optimisations.md) (section title to reconfirm; former: « Sprint-11 perf
  codegen/linker — still to do»). Everything else in those notes (function-grain
  sections via `post_link`, ICF `--icf=safe`, `-Wl,-O2`, `--build-id=none`,
  `RelocMode::Static`/`-no-pie` for the final ELF executable, and — landed
  this pass — refcount inc/dec as inline `atomicrmw`, the arena bump-alloc
  fast path, and the `Shared`/`Weak` free/downgrade/upgrade + string
  free/length leaves folding in as `available_externally` via
  `axle_codegen_llvm_kernel::module::NativeIrRegistry`) is landed.
- 🟠 S2 · `codegen/axle_codegen_lowering/src/expr/control.rs` (`null_coalesce`) + `.../expr/match_expr.rs` — mixed-width `match`-arm / branch phi coercion; blocked on the sema policy for arm/branch width unification (question for @arch/sema).
- 🟠 S2 (architectural) · `codegen/alloc` S2-001 residual — letting `FreeArray` carry a *huge* `free_size` so element cleanup **and** huge-tier release compose on one path (today sema keeps huge owning-arrays on `DropArray`, so the matrix hole is closed by routing, not a composing emitter); needs sema-routing + `FreeArray`-variant + runtime coordination. No active bug. (The S1 array-teardown blockers this residual sits on top of are fixed: buffer-free is the single tier-aware `codegen/axle_codegen_lowering/src/alloc/tier_resolver.rs::emit_buffer_free(base, free_size)`, the `FreeArray` loop counter is an entry-block alloca, and the huge base/size are reconciled in `codegen/axle_codegen_lowering/src/alloc/{array_free,free}.rs`.)
- 🟡 S3 (CONV-001, field-surface) · `codegen/alloc/heap.rs` `resolve_ctor` S3-002 — codegen walks the base-class chain to resolve a subclass's inherited ctor; stamping `effective_ctor: Option<FunctionId>` needs a new field on `HirTypeDef::Class` (many construction sites) + a sema pass ordered after the ctor registry. Borderline (reads type-table fields, not `match &kind`), low risk today; deferred.
- 🟡 S3 (design-contraindicated) · `codegen/alloc/free.rs` `lower_free` S3-003 — the audit's proposed E07xx rejection of `drop arr` on an ownership-bearing array collides with the documented `E0512`-reserved design (owned arrays are *rewritten* to `FreeArray`, no diagnostic). Open question is whether an *explicit* user `drop arr` correctly routes to `FreeArray` or slips through as a leak — needs a sema drop-insertion/free routing trace, not a diagnostic. Do not add a rejecting E07xx.
- 🟠 S2 (unsound-as-framed) · `codegen/mem/index/gep.rs` S2-002 — `Checked` bounds policy is dropped for a const-count buffer passed as a `HeapOwned<T>` param. The framed fix (`HirParameter.static_buf_count` mirroring `HirLocal`) is **unsound**: a param has no single compile-time count (one callee, many call sites with different N). Sound alternative = sema stamps `Elided` where codegen can't recover the length (bounds-policy pass, no user-visible gain). Not a live memory bug — the GEP shape is correct, the check merely unenforced.
- 🟢 S4 · `codegen/builtins/bits.rs` `lower_abs` F7 — clean delegation to `lower_unary_intrinsic` needs a param-object (call label `LL_ABS` vs `LL_NOOP`, `LLVM_ABS_NO_VALUE` vs `bit_intrinsic_no_value`, width-derivation-from-operand + `bits ∈ {8,16,32,64}` guard vs the fixed-width equality check + poison-arg). Churn/risk exceeds the S4 dedup value; `lower_abs` already lives beside the integer intrinsics in `bits.rs`.
- 🟢 S4 (latent) · `codegen/expr/numeric.rs` OPS S2-01 residual — the width-coercion helpers (`coerce_to_float` always `sitofp`; `match_int_width` `sext` unless `i1`) assume signed scalars and do not receive the per-operand `ScalarSignedness` stamp (the `arith`/`cmp` sites already read it). No active bug (Axle has no unsigned scalar; `char` codepoint `< 2^31` so `sext == zext`). Thread the stamp into `coerce_numeric` the day an unsigned scalar lands.
- 🟡 S3 (@arch) · `codegen/ctx` cache carriers S3-001 — model the per-block caches as named *categories* (`Value` / `Pointer` / `PendingStore`) on `BlockCacheRegistry` so the membership of each cache-clear op lives once (one hand-maintained list remains after the S2-001 delegation landed). A registry-API design change.
- 🟡 S3 (@dev) · `codegen/ctx/cache/cache_api.rs` S3-002 — the cache-invalidation surface has no unit tests; they need a positioned-builder `ProgramCodegen` harness that does not exist in scope, so authoring blind risks a non-compiling test module. Deferred to a harness pass.
- 🟢 S3 (optional/CONV-011) · `codegen/ctx/program_codegen.rs` S3-004 — extract the 3-pass `compile` driver + `should_skip_body_emission` to `ctx/compile.rs` as `compile::run(cg, hir)` (transformation-over-carrier reads as a free function). Not a hard violation — judgment; deferred.
- 🟠 S2 (leak, @arch) · `codegen/concurrency/thunk.rs` `emit_ctor_alloc_call` F-01 — a `spawn new Class()` whose ctor throws leaks the libc-malloc'd `self_ptr`. The result is `HeapOwned(User(id))`, which routes through `widen_value_to_i64` (`build_ptr_to_int`) with **no** exception poll — not the composite `throw_bb` guard the audit first described. A correct fix gates a `symbol::FREE` on `axle_has_exception()` right after the ctor call inside `emit_ctor_alloc_call` (skipping `stamp_tag`): a CFG-diamond change with S1 double-free risk that needs the integration corpus to validate. Deferred.
- 🟡 S2 (contractual) · sema `assignability` F1 — implicit integer narrowing is accepted while `float→int` is rejected (asymmetry); a documented-contract semantic decision to confirm.
- 🟠 S2 · sema `hir_passes` — `array_idioms` alias map misses sub-expression reassignments (potential memcpy-overlap); LICM/CSE/strength-reduce assume non-trapping integer arithmetic; TRE lets owned-heap body locals ride on `drop_insertion` placement — all to confirm with repro samples.
- 🔴 S1 (to confirm) · sema `drop_insertion` (`peel_to_local`) F1 — a single-owner backing initialised by field/index projection (`let b = obj.buf`) is not recognised as an alias → potential double-free; needs a compile_pass/integration repro to decide reachability.
- 🟡 S2 · `axle_hir_core/src/ty/classify.rs` — `HirType::is_escapable_ref` omits dynamic `Array`; a `mut` param mutated via method can raise a false E0281 (the two docs disagree); to confirm what a `borrowed [T]` param lowers to.
- 🟠 S2 (needs @arch) · sema `driver/orchestrate.rs` — the `inline_trivial` flag doubles as the LSP-mode proxy across three sites; proposed `AnalysisMode { Codegen, Editor }` touches `AnalyzeOptions`/`LowerCtx`.
- 🟠 S2 (to confirm) · `codegen/axle_codegen_lowering/src/mem/struct_init.rs` F1/F2 — a brace-literal on a class gets `__type_id` tag 0 and omitted fields leave a non-nullable pointer slot null; no sema guard rejecting `Name { … }` on a class was found — needs a sema gate / E0xxx.
- 🟡 S2/S3 (to confirm) · `CONTRACT_TYPE_LAYOUT` F1/F2/F3 — type alias is an opaque newtype not a transparent alias (doc overstates); `HeapWeak<HandleClass>` routes to the `ptr` arm instead of the `i64` handle arm (latent width mismatch); a re-declared `message` on a throwable subclass can move it off physical index 0; each to confirm for reachability.
- 🟠 S2 · `CONTRACT_EFFECTS_MAY_THROW` F3 — anti-conservative skip-poll polarity: a `false`/missing `may_throw` verdict swallows an exception if the analysis did not run; assert `may_throw` ran before codegen.
- 🟢 S4 (hypothesis, named) · `axle_sema_facts/src/call/resolution/resolve.rs` — every `Builtin` / `VectorBuiltin` call target is one `CallEdge::Intrinsic` arm, filed as neither an edge nor an unresolved site, so the whole builtin table is "never throws" in one stroke. True today (printf wrappers, vector intrinsics); a fallible builtin (checked division, a bounded parse) would inherit the verdict silently, on the graph every interprocedural consumer reads. When one lands, the arm becomes a `builtin id → may_throw` table, and the graph files the throwing ones as edges.
- 🟢 S4 (hypothesis, named) · sema `hir_passes/numeric/peephole/three_way.rs` — the `compare(a, b) <OP> 0 → a <OP> b` fold identifies its subject by `HirCallTarget::Builtin(id)` with `name_for(id) == COMPARE` and arity 2; nothing checks the builtin *is* the 3-way `-1/0/1` compare, because there is exactly one. Held by `test_three_way_non_compare_builtin_is_not_folded` for the "other builtin" side; if `compare` is ever overloaded or reused, the fold needs a semantic tag on the builtin, not a name.
- 🟡 S2 (structural drift) · `CONTRACT_ALLOC_TIER` S2-1 — alloc-tier (phase 5) and free-tier (phase 3) are decided by separate stampers/readers; have `alloc_routing` produce the array-buffer drop fact (or add a phase-5 re-classification `debug_assert`) to close the drift channel.
- 🟡 S2 · sema `hir_builder/expr/ctrl/match_expr/mod.rs` (match audit F3) — the match result type is the first NON-`Error` arm's body type (poison-by-Error now fixed); a full **LUB** across arm types (so `match` on sub/super-class arms is order-independent) is still open — needs an `assignability`-driven join, @arch call.
- 🟡 S3 · sema `type_def/enum_.rs::eval_const_int`/`apply_bin` vs `int_eval::try_eval` (types audit F3) — two const-int evaluators (AST-side for enum discriminants, HIR-side for expressions) must stay operator-for-operator in lockstep (e.g. `ShiftRight` → `checked_shr`); no watchdog enforces it. Extraction assessed as net-negative: the two operate on different op-enum shapes (AST `BinaryOp` vs HIR split `ArithOp`/`BitOp`) with deliberately different width policies (enum folds whole-expr in i64; `int_eval` width-checks every intermediate), so a shared table would need an AST/HIR op-bridging layer that adds drift surface rather than removing it. The lockstep is documented in-code (`apply_bin` "same checked discipline as int_eval", `eval_const_int` width-policy doc). Revisit only if a third const-int evaluator appears.
- 🟡 S3 (to confirm) · sema `hir_builder/expr/coerce/type_ops.rs` (coercion audit) — the raw-`ptr` `unsafe` cast gate keys on `HirType::Ptr` only; a `Nullable<prim>` structural reinterpret escapes it. Broadening to `Nullable` is unsafe as-is: `peel_class_id` peels `Nullable`, so a managed `dog? as Animal?` upcast also classifies as `Reinterpret` and would be wrongly forced into `unsafe`. Routing confirmed: managed nullable class casts are caught by `classify_user_cast` (both sides `peel_class_id().is_some()`) *before* `CastKind::between`, so the structural hole is isolable — only a pair where at least one side has no class id reaches `classify_cast`'s `is_reinterpretable_ptr` arm. A safe gate would fire on unsafe only when the cast was NOT classified by `classify_user_cast` (a provenance flag) AND `from != to`. Still needs confirming whether `Nullable<prim>` is a constructible *value* (the type resolver accepts `i32?`, but no assignability path was found that wraps a bare primitive into it) before touching the gate — @arch.
- 🟡 S3 · sema `hir_builder/stdlib_class/instantiate/mod.rs` F-10 (stdlib synthesis audit) — a generic instantiation substitutes the field layout twice, independently: `substituted_fields` over `HirTypeDef::Class.fields` and `clone_field_layout` over `naming.sigs.field_layouts`. Both apply the same `substitute(&ty, resolved_args)` but nothing locks them order-for-order/type-for-type; a divergence would give codegen inconsistent GEP offsets between the two reads. No check validating `fields ↔ field_layouts` was found. Reco: derive one from the other, or a single `substitute_layout_pair` producing both from one source.
- 🟡 S4 · sema `hir_builder/expr/ctrl/match_expr/mod.rs` F9/D3 (match-lowering audit) — three near-identical `HirPattern::Or` descent walkers (`pattern_is_irrefutable`, `collect_covered_variants`, `collect_bool_literals`, plus `pattern_covers_null`) each re-roll the branch recursion. A generic `fold_or<T>` was considered but the four differ in shape (two `any`-fold `bool`, two accumulate distinct mutable state), so a single fold fits none cleanly. Left as-is; revisit if a fourth walker or a typed `Exhaustive | MissingEnum | Unknown` verdict lands.
- 🟡 S3 · sema `hir_passes/concurrency/async_lowering/frame.rs` + `mod.rs` (AS-1) — `async_frame_drops` releases a frame field typed `String`, `Shared<T>` or `Owned`; an owned `T[]` hoisted across a suspend still gets **no** entry, because `AsyncDropKind` has no arm for a header-bearing array buffer and `async_lowering::release_nulling` emits one only where `drop_insertion` chose a release the runtime has (see the `AsyncDropKind` doc). The frame is a headerless `Struct` with no synthesised dtor and the arms' drop statements never run on a mid-suspend cancel, so the buffer leaks on `axle_future_cancel` — deliberately, since a wrong entry would be a double free. Closing it means a fourth kind plus the runtime's array release (offsets off `ARRAY_*`), or rejecting an array local live across a suspend in `async_check` (needs liveness-across-await; a naive gate risks false-positive regressions on legitimate async bodies) — @arch. No guard forces the pairing: `test_abi_discriminant_is_the_shared_vocabulary` pins the kinds that exist to their `axle_common::abi` discriminants, but a fourth kind reaches `ResultDrop::from_abi`'s unknown-discriminant arm (`Self::None`, a silent leak) unless the runtime arm lands in the same change.
- 🟢 S3 · sema `hir_analyses/memory/ffi_string_ownership/` + `hir_passes/memory/escape/` + `axle_sema_facts/src/ownership/retention.rs` (S3-001) — three readers still resolve `(class,method)→FunctionId` / class→ctor privately instead of through `axle_sema_facts::call` (`resolve_target` / `CtorIndex`), so the `MethodId.0 = index` invariant and the ctor naming convention still have more than one home. `OwnershipFacts` is the awkward one: it keeps a standalone snapshot deliberately, because it outlives a mutable borrow of the program, so converging it means giving the shared resolver an owned form rather than a borrowing one. Two smaller items ride along: `termination/call_edges.rs` now pays a second `HirProgram::fn_id_by_name` scan for its dtor index because the ctor half moved to the shared index — a `CtorIndex` that can hand back the name index it built would fold it away; and `assume_utility`'s `CallEdge::Ctor` policy arm has no guard, because no real program reaches it (`range::carry` deposits a bound only at `Call` argument positions, and a `new T(...)` carries its arguments on an allocation node).
- 🟢 S4 · sema `hir_analyses/mod.rs` (S4-002) — stamping passes alternate `compute` vs `run` entry names with no convention; unify to `run` everywhere (a partial rename worsens the split — the 7 `compute` passes outside this scope must move in the same pass).
- 🟢 S3 · sema `hir_checks/traits/trait_conformance.rs` (D-02) — `check_class_against_trait` (name to reconfirm; error-pushing, one iface) and `class_conforms` (bool, full closure) share the resolve+signature loop; a shared `classify_slot`/`iter_class_trait_violations` helper must **preserve** that the bool path does NOT gate on `impl_throws_within_contract` (else generic-bound structural satisfaction would newly reject throws-beyond-contract — a behaviour change).
- 🟢 S3 · sema `hir_passes/loops/self_tail_call/{mod.rs,rewrite.rs}` (S3-3) — the full `HirStmtKind` pass-through arm is enumerated three times in one pass; collapse behind a `classify_stmt → {TailReturn, IfBranch(..), Other}` classifier (TRE-sensitive; the three non-pass-through arms genuinely differ — count vs mutate vs else-if link).
- 🟢 S4 · sema `hir_passes/*/tests` (S3-5/D4) — near-identical fixture builders (`local`/`arith`/`lit`/`param`/`while_loop`) copied across every pass's test module; a shared `hir_passes::test_fixtures` helper shrinks the copy-paste (test-only, no production change).
- 🟢 S3 · sema call-dispatch `hir_builder/expr/dispatch/calls/method.rs` residuals — (a) `value.staticMethod()` drops the value receiver's side effects (`getThing().staticMethod()` loses the `getThing()` eval); needs a language-policy call (reject with a `::` hint vs sequence the receiver as a block-expr) — @arch; (b) generic subst along `base_chain` for an inherited generic method reordered at `extends B<V,U>` (to confirm Axle even allows type-param reordering at inheritance); (c) `BuiltinClass::notAMethod()` — emit a targeted `method_not_found` on the builtin class instead of the `lookup_type` fall-through (diagnostic quality). *(The `finish_method_call` extraction that unified the two method-call tails and closed the static-path missing-generic-subst asymmetry landed in this pass.)*
- 🟢 S3 · sema `driver/orchestrate.rs` (`build` 6 positionals; `multi`/`set_base` positional bools) — group the workspace identity into a `WorkspaceLayout { crates, shape, crate_names, root_bin }` param-object and replace the positional bools with `BuildShape`/`IdView` enums (CONV-013/14/15); sibling of the `AnalysisMode` item above, deferred with it.
- 🟠 S2 (needs @arch) · sema `hir_passes/memory/escape/collector/` ↔ `escape/arena/escape.rs` (escape audit S2-02) — the two escape-position walkers enumerate the same HIR positions with different `mark` semantics (stack: `mark_if_heap`; frame: `mark_frame`/`place_child`), parity held by comment not construction. A missed position on the arena side is a UAF (an alloc promoted to arena while it frame-escapes). Fix = extract a shared `EscapePositions` iterator that enumerates once, each pass supplying its `mark` — genuinely @arch-scale (the semantics differ, so the extraction must preserve the stack-vs-frame distinction); a shallow structural parity test would not catch a real divergence, so deferred rather than half-covered.
- 🟢 S3 · sema `hir_builder/ctx/lower_ctx.rs` (LowerCtx audit S2) — three of the four clusters are now `Default`-constructible sub-structs in their own `ctx/` modules (`LoweringOptions`, `GenericsCtx`, `SynthesisGuards`, beside the existing `FunctionCtx`), each carrying the `impl LowerCtx` block that reaches it. What is left is `CrateResolution {current_crate, dep_aliases, exports, current_module}` plus its three methods (`enter_crate`, `resolve_crate_item`, `crate_class_statics`) — all of its call sites under `hir_builder/`, so it is localizable and no longer blocked on the file split.
- 🟢 S3 · sema `hir_builder/stmt/{exceptions,var_decl}.rs` (LowerCtx audit S3) — a `declare_storage_local` carrier method (alloc + `current_locals.push` + `scope.declare`) was proposed to fold the 3 backing-storage-binding sites. Deferred: `push_local` already centralizes the `HirLocal` construction for `lower_catch`/`lower_resource`, while `var_decl` needs a raw push (stamps `static_buf_count`) and `lower_catch` declares inside a `with_scope` closure — the three genuinely diverge, so one helper would cleanly serve at most one site without reducing the triplication the finding targets.
- 🟢 S3 · sema `hir_checks/ownership/flow/walk/stmt.rs` (ownership audit S3-5) — the flow walk does not truncate at `Return`/`Throw`: statements after a diverging stmt still mutate the lattice, so a `consume` in dead code after a `return` can be flagged (over-reports, the safe side — never a missed escape). Fix = thread a `diverged` flag and skip lattice mutation (still descend for nested-block local collection) past an unconditional diverge; pairs with the deferred E0507 (free-in-unreachable-branch) work, so staged with it.
- 🟡 S3 · sema `hir_passes/memory/drop_insertion` (drop audit F8) — a possessing binding declared inside a value-block in a **for-init** (`for (let n = match k {…}; …; …)`) is never passed to `rewrite_value_blocks` (the `ForLoop` arm is a no-op there, and the manual init routing goes straight to `handle_stmt`), so its cleanup is not inserted → rare leak (memory-safe; symmetric with the documented `Synchronized.lock`/`ForOf.iterable` omissions). Fix = rewrite the value-blocks of `s.init` in the `ForLoop` arm of `handle_stmt`, or fold it into the documented omission strategy.
- 🟢 S4 · sema `hir_passes/memory/escape/collector/`/`arena/escape.rs` (escape audit S3-03) — `visit_block` marks the queue-expression of *every* nested block as escaping, not just a function-body tail (conservative, sound; costs perf — an alloc that could be stack/arena stays heap when it is an inner `{ … }` tail). Refine only under a measured bench (→ @perf); needs threading an `is_fn_body_tail` bit.
- 🟢 S4 · sema `hir_passes/memory/synth_destructors` (ctor/dtor audit S2-001) — an explicit `drop()` owns all its cleanup (the synthesiser appends no per-field free to an explicit dtor, doc realigned). A heap field a user forgets to release in an explicit `drop()` therefore leaks with no diagnostic; an optional warning/E0xxx ("owned heap field not released in explicit `drop()`") needs a code allocation + diagnostics design — @arch.

### 0.06 — Latent assumptions, sound today

Sound, but carried by an external invariant rather than by the analysis —
none is reachable from the current surface of the language. These are not
tasks: they are the conditions to re-read if the invariant changes.

- **`termination` assumes that a leaf without a body returns control.** The call guard
  seeds its fixed point with each `extern "C"` declaration without a body
  and treats the `Builtin` / `VectorBuiltin` intrinsics as returning.
  Carrying invariant: no shipped native in `axle_runtime` / `axle_stdlib` loops
  indefinitely without carrying `noreturn`. Refusing them would be sound but
  would remove `willreturn` from everything that reaches `Console::println` — that is,
  every real program. To reopen if a blocking or diverging native arrives without
  `noreturn`.
- **Single-thread mutex elision** (`concurrency/synchronized.rs`, path to reconfirm). `axle_mutex_lock`
  / `_unlock` take the registry entry by key at each call, with no
  single-thread fast path. The naive elision — conditioning it on a global snapshot
  `threads_spawned()` — is **unsafe**: the snapshot can be falsified by a
  `spawn` *inside* the held `synchronized` block, which flips the flag
  in the middle of the critical section; a peer thread joining the same key finds
  no registered entry and «acquires» a fresh, uncontended mutex. A
  safe elision must key on contention *per lock* — to be built
  only once that signal exists.
- **The reclaim of a slot releases before the RHS is evaluated**
  (`codegen`'s `mem::reclaim_slot`). `ReclaimSlot` is stamped *before* the store
  paired with it, so a RHS that read the released slot would read freed memory.
  Carrying invariant: `element_reclaim`'s `store_disposition` stamps one only
  for a RHS `HirExprKind::Param(_)` — a parameter of the mutator, computed before
  the call, which cannot name the slot. To reopen if the rewrite widens to
  RHS expressions: the RHS must then be evaluated before the reclaim.
- **The hash-seed globals are not atomic**
  (`codegen`'s `builtins::hash`). A thread created by `spawn` reads them with a
  plain `load`. Carrying invariant: written once, at the top of the prologue
  of `main`, hence before any thread creation — after which they are
  read-only, and a read-only sharing behind the happens-before of thread
  creation is not a race. To reopen the day a re-seed
  exists: atomic accesses or a per-thread draw will be needed.
- **`RefcountInc` / `RefcountDec` assume a pure `inner`.** The lowering passes it
  through `lower_expr` then yields the lowered value, so an `inner` with a side
  effect would be evaluated twice and the inc would act on the second evaluation.
  Carrying invariant: sema stamps these nodes only on places (reads of
  a local, a parameter, a field). The raw-pointer form
  (`emit_refcount_inc_ptr`) does not have the problem and is what would need to be
  generalised if a call could ever carry the inc.
- **`phi_seal::seal` does not check predecessor completeness.** It refuses
  the empty φ, the φ with inconsistent types and the duplicated predecessor with
  divergent values — not the under-populated φ, which only `verify()` rejects. Carrying
  invariant: the joins with a conditionally live edge all go through
  `Diamond::seal`, which reasons over `(Option<value>, Option<block>)`;
  `phi_seal` has only one caller, the induction φ of the range loop. To re-read
  if a new consumer relies on `seal()` alone.
- **A block left without a terminator is detected only by `verify()`.** The
  kernel refuses an instruction placed *after* a terminator, never the absence of
  a terminator — it is only seen once the function is built. Carrying
  invariant: the fall-through closers (`branch_if_live`, name to reconfirm: absent from the code at review) close the intermediate blocks and
  `emit_body`'s `emit_default_return` catches the current block. A block
  intermediate left open on an early error path would escape both; a
  closing pass per function would name the faulty block where `verify()` gives
  a generic message.
- **The bounds guard of a constant-count buffer compares against the capacity.**
  For a bare `T[]`, length ≡ capacity ≡ N, so the guard is exact. A
  backing whose logical length would be below the capacity would see the
  guard allow reading slots beyond it — null cells rather
  than a bounds error. Carrying invariant: no backing with a separate logical
  length goes through the `static_buf_count` path today.

### Hand-rolled guarded mechanisms: decided, do not reopen

- `IdTable` / `ModuleCg` → `FrozenMap`: `naming.ids` is a **stored field**,
  threaded by reference — each insertion site receives it, none is given
  ownership of it. The consume-on-freeze type-state
  requires a transfer of ownership — impossible on a field of fixed type without
  (a) a runtime enum (zero compile-time gain) or (b) threading two types through
  the whole pipeline. The runtime `assert!` covers the edge case, and the readers
  `&IdTable` already cannot mutate.
- Generic `dataflow` for the two escape fixed points: leak-critical,
  hand-rolled ones are correct and guarded. `subclass_closure`, by contrast, **has moved** onto
  `dataflow::propagate`: the constraint that kept it out is real — the IR of
  exception dispatch depends on the order of the descendants, which the `HashSet` of
  `propagate` does not give — but it is upheld by a sort of the answer rather
  than by a hand-rolled fixed point (`out.sort_unstable()`, guarded by
  `test_subclass_closure_descendants_are_sorted_by_id`). The cost it paid
  was a scan of the graph per parent; it now lies in what the parent
  reaches.
- `orchestrate` → `pass::Schedule`: `run_recovering` is not a uniform list of
  passes (interleaved bookkeeping, two gates); the internal
  uniform lists (`checks_schedule` / `transforms_schedule`) are already on
  `Schedule`; the outer orchestrator is imperative by design.

### §457 — The sema→codegen fact table (pass 4 GLM, 2026-11-01)

*Not work to do: the inventory of stamped facts, compiled by pass 4 to give
the following audits the tool that `arch` calls the table (carrier,
single writer, window, readers). Windows: **B** build/lowering, **PC**
pre-check, **V** blocking checks, **As** lower_async, **Po** post-check
(Optimise), **A** analyses, **CG** codegen. Structural finding, verified: the
two erasers (`inline_trivial`, Po line 1; generic instantiation, B)
run before phase A, so the side tables keyed by `HirNodeId` are written
after them — the « clone = lost key » holds; the facts carried by the nodes
travel with the clones; `slot_class` in the last line of Po covers the
locals minted by cse/licm/branch_outline.*

| Fact | Carrier | Writer (window) | Readers | Default when not run |
|---|---|---|---|---|
| `may_throw` / `escapes: ErrorMask` | node `HirFunction` | `may_throw::compute` (A, two runs including `post_fault`) | ctor_init, loop_bounds_hoist, codegen cleanup | not-throwing |
| `CallEffect` (tail_position, preserves_caller_locals, unwind) | node `HirCallExpr` | `call_effects` (A, two runs) | codegen `expr::calls` | No / false / empty |
| `len_source` | node Index/LValue/ArrayLen | lowering (derived from the type) then `len_source::run` (A) | codegen `gep`/`array_len`, range/bounds | `Unknown` = no guard |
| `check: BoundsCheckPolicy` | node Index/LValue | `range`/`bounds_dom`/`bounds_redundancy` (A) **and** `loop_bounds_hoist` (A — §449) | codegen `discharge_bounds` | `Checked` |
| `scalar_signedness` / `idx_signedness` | node Arith/Index | `scalar_signedness` / `index_signedness` (A) | ops arith/cmp/bit, gep | Signed |
| `access_bytes` | node Field/Index/Call | `layout::access_bytes` (A) | mem::field/index/assignment, tbaa, vector_builtins | `Reinterpreted` |
| `strategy: HirAllocStrategy` | node alloc ×3 | `alloc_routing` (A) | codegen tier_resolver, new_array | omit (error) |
| `confinement: FrameConfinement` | node `HirNewArray` | `escape::frame_confinement` (PC) | drop_insertion (V), alloc_routing (A) | `Escapes` |
| `escape` | node alloc/closure | `escape_analyse`/`escape_promote` (PC) | drop_insertion, codegen alloc | conservative |
| `nullability` | node `HirLocal`/`HirParameter` | `local_nullability` (V) | refcount_balance, drop_insertion, codegen | `MaybeNull` (guard emitted) |
| `slot_class` | node local/param | `slot_class` (**Po, last line**) | codegen `read/local` | `Alloca` |
| `refcount_pair_is_net_zero` | node `HirLocal` | `refcount_balance` (V) | refcount_balance, drop_insertion | false |
| `returns_fresh_alloc` | `HirFunction` | drop_insertion (V); erased by async_lowering (As — §453); imported (B) | thread_result_release, ffi_string_ownership, codegen noalias | conservative(false) |
| `handover` / `result_release` / `unclaimed_release` | node `HirSpawn` | escape::handover (PC) + thread_result_release (A) — §454 | drop_insertion, async_check, codegen spawn | leak, never double release |
| `unwind_cleanups` + `withheld` | carrier node | drop_insertion::unwind (V) — declines `carried_body` (§433) | codegen unwind edge | empty = leak on a throwing path |
| `nonneg_values` / `loop_guard_ranges` / `discharged_faults` / `cold_if_arms` / `unpredictable_branches` | **side tables keyed by `HirNodeId`** | range / nonneg_params / relational / cold_fn / unpredictable_branch (A) | array_count_check_downgrade, assume_utility, short_trip, fault_lower, call_effects, codegen | absent = conservative |
| `subclass_closure` / `trait_dispatch_rows` / `rtti_layout` / `field_inline` / `field_layout` / `thread_locality` | program tables keyed by TypeId | the complete `requires` chain (A) | codegen dispatch/rtti/layout | conservative |
| `uses_arena` / `uses_hash_key` / `uses_exceptions` | program, scalars | arena_usage, hash_key_usage (A, last), builders | codegen `main` prologue | conservative |

The contract gaps found in this table live in §449–§456
(`refactor.md`) and §433 (`bugs.md`).
