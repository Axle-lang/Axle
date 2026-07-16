# Perf sprint — master plan (from the 4 sprint-11 + bench-fairness audits, 2026-07-16)

> Theme: **the compiler plays correlations to optimize the runtime, without bloating
> the compiler** (narrow, facts-reused, default-safe passes — never polyhedra).
> Every item ships with e2e tests (compile_pass/fail) + a fair dedicated benchmark
> + an IR-text guard where an elision is involved + full corpus green.
> Sources: `.claude/audit/sprint-11/perf/{runtime,codegen,linker,sema-hir}` (verified
> against code by 4 audit agents), and the tests/bench fairness audit.

## Ranking key
ROI × (1/risk) × correlation-fit. Soundness-critical elisions (a wrong bounds/range/
alias fact = memory corruption) go LAST with maximal test coverage.

---

## TIER 1 — high ROI, low risk, mechanism/facts already exist

**T1.1 — Inline the exception poll `axle_has_exception`** — **REJECTED / DEFERRED (unsafe, verified 2026-07-16)**
- The runtime audit rated this the biggest win, but it treated the poll like the 5 existing
  STATELESS leaves (`string_byte_len` etc. read their pointer argument — no shared state).
  The exception poll is fundamentally different: it reads the **mutable thread-local**
  `CURRENT_EXCEPTION` that `__axle_throw` writes. Two verified blockers:
  1. **Silent exception-swallowing.** A standalone `-O` compile of `axle_has_exception`
     folds the TLS read to `ret i1 false` when it can't see a writer, and the leaf's
     `CURRENT_EXCEPTION` is a **crate-hash-mangled private symbol** that does NOT match the
     staticlib's. Folding it `available_externally` + inlining would make the poll always
     return false → every thrown exception is silently dropped, no diagnostic. Catastrophic.
  2. **Stable toolchain** (rustc 1.95.0 stable, `rust-toolchain` channel="stable") → the
     clean route (a named `#[thread_local]` static codegen loads directly) is nightly-only.
- On stable Rust there is no way to expose a stable-named thread-local the fold/codegen can
  reference; the poll stays an out-of-line call (cheap: a TLS load + null check). Do NOT
  fold stateful leaves through the `available_externally` mechanism — it is sound only for
  stateless, argument-driven leaves.

**T1.2 — LICM: hoist pure + non-throwing calls out of loops** *(sema #2 — WIRING, facts exist)*
- `HirProgram::purity` + `HirProgram::may_throw` are already populated; `licm/mod.rs:66`
  already has `&mut HirProgram`. Thread the facts into the `Licm` visitor, gate hoist on
  pure ∧ !may_throw ∧ the existing `body_writes_memory` veto. Low risk.

**T1.3 — LICM: hoist loop-invariant sub-expressions** *(sema #1 — "the real missing core of LICM", BIG)*
- Mint temps via `LocalMinter::for_function(f)` + `commit_to(f)` (never `max(locals)+1` —
  aliases a live for-of induction). Driven by `operands_all_external`. `build_int_op` emits
  no `nsw`/`nuw`, so hoisting arithmetic is safe; keep the coarse `body_writes_memory` veto.
  Risk low-med. Files: `hir_passes/licm/{mod,invariance}.rs`.

**T1.4 — Compile `stdlib.bc` / `runtime.bc` at `-Os`** *(runtime #5 — one-line)*
- `axle_stdlib/build.rs:237,252` + `axle_runtime/build.rs` default to O0. Add
  `.with_opt_level(OptLevel::Os)`. Big blast radius (stdlib bitcode for everything) →
  verify full corpus. Low risk, compile-time + size win.

**T1.5 — Elide the refcount null-check on proven-non-null `Shared<T>`** *(runtime #2)*
- `alloc/refcount.rs:198,272` always emit `is_null` + branch. A `HeapShared` that isn't
  `Nullable<…>` is nonnull by construction (read the existing fact, don't re-derive).
  Keep the check for `Nullable<Shared>` / post-`Weak::upgrade`. Small, low risk (gate strictly).

---

## TIER 2 — high ROI, medium risk (max tests, sequenced after T1)

**T2.1 — Extend `nonneg_values` → a full-interval side table at surviving use-sites** *(codegen #1)*
- The shipped `8f1e61b8` (boolean ≥0 via `assume` at call-args) proves the productive route
  is `assume` at use-sites that survive `mem2reg`, NOT `!range` on loads (both fiches found
  that inert). Generalize the side table from bool to `[lo,hi)`; emit `assume(lo<=x & x<hi)`
  / pick `urem`/`udiv`. Unblocks M1/M3 (`mask==len-1`, LCG unsigned magic-mod). Risk MED:
  a false interval = LLVM folds `unreachable` (UB) → interval must only tighten, IR-guard tests.

**T2.2 — `@fast` float-sum reduction** *(sema stale-fiche fix)*
- `auto_vectorize/reduce.rs:119` hardcodes `is_float() => None`, never reads `self.fp_mode`.
  Gate the rejection on `fp_mode != FpMode::Fast` (reassociation is exact only under Fast,
  never Contract/Strict — gate on the FUNCTION's fp_mode). Small-med, med risk.

---

## TIER 3 — benchmark honesty (parallel, no compiler code, low risk)

Fix the biased benches so published numbers are apples-to-apples (ranked most→least misleading):
- **T3.1 arena_micro** — Axle does ZERO alloc (stack-promoted + inlined) vs C++/Rust forced
  `NOINLINE` heap alloc/free. Force a real allocation in Axle (opaque/escape) OR exercise the
  arena path, so all three measure the same work.
- **T3.2 simd_sort** — Axle counting/bucket sort vs Rust comparison sort; "SIMD sort" misleading
  (only the max-reduce is SIMD). Same algo class across langs, add C++ sibling.
- **T3.3 sort_int** — radix (Axle) vs comparison (C++/Rust): add a comparison-path Axle variant
  (class-wrapped i64), label the radix one clearly as "stdlib algorithm choice".
- **T3.4 shared_rc_micro** — non-atomic (Axle) vs always-atomic `Arc`/`shared_ptr`: add an `Rc`
  Rust baseline OR relabel as "thread-locality feature bench".
- **T3.5 strmap_intensive** — bespoke delete-less `StrMap` vs stdlib maps: use real
  `HashMap<string,V>` (as hashmap_string.axle already does).
- **T3.6 bits_intensive** — the "loop vs intrinsic" disclosure is STALE (stdlib now routes
  popcnt/ctlz/cttz/bswap/rotl/bitreverse through intrinsics): verify codegen + update comments+manifest.
- **T3.7 strings/int** (minor footnote) + **compile-flag gap**: add `// Compile with: clang++ -O3 …`
  to every `.cpp` for parity with the `.rs`/`.c` files.
- FAIR (leave): all 8 Euler, nucleotides, mandelbrot, math_intensive, arraylist/hashset intensive,
  hashmap_int/string/frankenstein, strings append+churn.

---

## TIER 4 — the ideas (sequenced last, higher review)

- **T4.1 — Fold hot string leaves** (byteAt, charCountPrefix) via the runtime — see
  `.claude/ideas/fold-hot-string-leaves.md`. Medium blast radius (`.length` everywhere).
- **T4.2 — Relational invariant `cap == length(data)`** to elide `ArrayList.add`'s store check —
  see `.claude/ideas/relational-invariant-bounds-elision.md`. ROI ~3-5% (off the hot path),
  high review; @architect-gated. Do NOT use the `setUnchecked` shortcut (breaks
  `ContainerMove::Consumes`, caught by `compile_fail/ownership/use_after_add_into_arraylist.axle`).

---

## DO NOT TOUCH (documented unsound / blocked — verified by the audits)
- Mutex mono-thread short-circuit (`7fbe7658` → reverted `4670ec84`): a `spawn` inside the held
  block flips the global flag mid-critical-section → lost updates. Needs per-lock contention
  tracking, not a process-wide flag. **Do not resurrect the same shape.**
- `!invariant.load` on user fields / `noalias` on `borrow<T>` params: need a whole-program
  escape/alias oracle that doesn't exist. Blocked, not unimplemented.
- ALLOC_ROUTING F5 (`MallocArray` arena tier — codegen hard-errors), F9 (`SharedAlloc`→owned —
  UAF), F4 (branch-partial arena — use-after-return): would miscompile. Refused by design.
- SSO (small-string opt): ABI change, @architect-only.
- REFCOUNT "borrow/consume" + "cold-helper" P2: non-issues (already zero-cost / already cold).

---

## Execution
3 independent tracks (disjoint files): **A) Runtime perf** (T1.1, T1.4, T1.5) · **B) LICM sema**
(T1.2, T1.3) · **C) Bench fairness** (T3.*). T2 + T4 done in the main loop with max test coverage,
after A/B land. Modality for "3 agents": subagent writes may be denied here — if so, agents produce
complete edit-plans and the main loop applies+verifies+commits; if worktree isolation enables
writes, run them isolated and merge.
