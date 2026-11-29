# Perf codegen — `tail` / `musttail` marking in tail position

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** perf — are the calls in tail position marked `tail` / `musttail` (TRE expressed down to the
backend), and are they on every call path?

Read-only audit. Scope: `hir_codegen/expr/calls.rs` (direct and indirect call emission), the sema stamp
`effect.tail_position` (`crates/0-base/axle_hir/src/expr/call_effect.rs:109`, set by
`crates/2-sema/axle_sema/src/hir_analyses/effects/tail_call.rs:77`, consumed by
`hir_analyses/effects/call_effects.rs`, scheduled at `hir_analyses/schedule.rs:54`), the calling convention
(`hir_codegen/optimization/attrs/call_conv.rs`), and the pass spec (`config.rs:222`). Cross-ref sprint-11 `PERF_HIR_INLINE_TRE` (the self-tail loop on the HIR side). Sites
whose gain depends on a bench: **(to be confirmed)**.

---

## Summary

The **direct** call path correctly reads the sema fact: when `effect.tail_position == Tail` (`calls.rs:179`) and the
callee takes no failure record and cannot throw, `calls.rs:180` calls `site.mark_tail_call()`
(`crates/3-codegen/axle_codegen_kernel/src/builder/instruction.rs:211`) — CONV-001 respected (the fact is stamped by
`hir_analyses::call_effects`, codegen reads it, it does not re-derive it). Direct recursion on *oneself* in tail
position is in addition already turned into a **loop** by the HIR pass `self_tail_call` (cf. sprint-11), so the
most common case does not depend on the backend.

Three limits remain, all on the **application of the stamp** side, not of the analysis:

1. Indirect calls (closures / function values) are never marked `tail`, even in tail position.
2. The marker is `tail`, never `musttail`: it is a *permission*, not a guarantee — without `musttail` nor
   `-tailcallopt`, only the *sibling calls* (identical signature) are really elided.
3. The level spec below `-O2` does not contain `tailcallelim` (a middle-end pass), so a non-sibling tail call keeps
   its frame at `-O0` / `-O1`.

Practical consequence: **mutual tail recursion** (or any non-sibling tail call, or one through a function value)
**always grows the stack** and can overflow — the only guaranteed TRE is direct self-recursion (through the HIR loop)
and the sibling calls of identical signature.

---

## Findings

### [S2] — Mutual recursion / non-sibling tail call: `tail` without `musttail` guarantees nothing
**`hir_codegen/expr/calls.rs:149-154`, `:179-180`**

`mark_tail_call()` sets the LLVM qualifier `tail`, which **allows** but does not **oblige** the elimination.
With the default `ccc` convention and without `-tailcallopt`, LLVM elides only the *sibling calls*: same
prototype, same types, stack that does not grow. A tail call to a function of a different signature (mutual
recursion `f`→`g`→`f` with distinct arities) keeps its frame. The comment (`calls.rs:149-151`) acknowledges it: "`musttail` would need an ABI-match proof" — this is the only occurrence of the word
`musttail` in the whole `crates/3-codegen/`.

- **Problem.** A program relying on mutual tail recursion (CPS interpreter, state → state automaton) overflows the
  stack on a deep input — correctness *and* performance: the frame per call is a memory cost + a `push`/`pop` per
  level.
- **Why.** `musttail` (+ identical ABI) forces the elision as a jump at every `-O` level; it is the only form that
  guarantees a TRE without stack growth.
- **Fix (sema side + application).** The `tail_position` fact is already stamped; a complementary fact is needed,
  "ABI-compatible for musttail" (same return/argument types, same convention), that a sema analysis can establish,
  and then `site.mark_tail_call` in `musttail` mode (or switch the internal callees to `fastcc` + enable
  `tailcallopt` through `PassBuilderOptions`). The HIR pass `self_tail_call` already covers self-recursion; this
  finding targets the **mutual** recursion that it cannot turn into a loop. Note: `fastcc` need not be enabled, it
  already is (see [S4] below) — what is missing is `tailcallopt` on the `TargetMachine`, or `musttail`.
- **Ref.** `hir_codegen/expr/calls.rs:149-154`, `:179-180`; `hir_analyses/effects/tail_call.rs:77` (stamp);
  `hir_codegen/optimization/attrs/call_conv.rs:34-38`; `config.rs:222` (no `tailcallelim`, no `tailcallopt`).

### [S2] — Indirect calls are never marked `tail`
**`hir_codegen/expr/calls.rs:241-311`**

`lower_indirect_call` (function values / closures, `:241`) does receive `effect: &CallEffect` (`:249`) but uses it
only for `args::ArgProofs::Stamped` (`:277`) and `emit_polled_unwind_check` (`:291`): the site is built by
`call_through` (`:280`) and **never consults** `tail_position` — no `mark_tail_call`, unlike the direct path
(`:180`). The only read of `tail_position` in the codegen crate is `calls.rs:179`, and the only marker is
`calls.rs:180`. A closure call in tail position therefore always keeps its frame.

- **Problem.** Idiomatic higher-order code (callbacks, dispatch through a table of functions in tail position)
  enjoys no elision, even sibling. A pure asymmetry with the direct call.
- **Why.** The `tail_position` fact is already carried by the `Call` node, independently of the direct or indirect
  target; the indirect path simply ignores it.
- **Fix.** Read the same `effect.tail_position` on the indirect path and call `mark_tail_call()` on the
  `call_indirect` site — no new fact, pure application parity. (A `tail` on an indirect call remains a permission,
  so ideally couple it with [S2-1] for the guarantee.)
- **Ref.** `hir_codegen/expr/calls.rs:241-311` (indirect path) vs `:155-218` (direct path).

### [S3] — Under `-O2`, `tailcallelim` absent: only sibling calls are elided
**`config.rs:192`**

The `-O1` canonicalisation spec (`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`, `config.rs:222`; `-O0`
runs no pass) does not contain `tailcallelim`. The middle-end elimination of non-sibling tail calls only runs at `-O2+` (`default<O…>`). The
SelectionDAG backend still honours `tail` for sibling calls, so the marking is not inert — but a non-sibling tail call
under `-O2` keeps its frame until [S2-1] (musttail) forces the elision whatever the level.

- **Problem.** Behavioural gap of TRE between `-O0`/`-O1` (siblings only) and `-O2+` (tailcallelim). A test that
  passes at `-O2` may overflow at `-O1`.
- **Fix.** `musttail` ([S2-1]) makes the TRE independent of the level and removes the gap; otherwise, adding
  `tailcallelim` to the canonicalisation spec covers the non-siblings at the price of one more pass.
- **Ref.** `config.rs:222`.

### [S4] — `tail` read from the stamp, `fastcc` already applied (to preserve)
**`expr/calls.rs:178-184` ; `optimization/attrs/call_conv.rs:40-53`**

The read is `matches!(effect.tail_position, TailPosition::Tail)` at `calls.rs:179`, on the call node's own
sema-stamped `effect` (CONV-001), not a program-level set. This is the right pattern — noted to rule out any "simplification" that would re-derive the tail position in codegen (that
would be a CONV-001 violation).

`fastcc` is not a lever to wire: it already is. `is_fastcc_eligible` (`call_conv.rs:34-38`) takes sema's
`CallConvention::Fast` verdict (`crates/2-sema/axle_sema/src/hir_analyses/abi/call_convention.rs`, whose header names
the native, entry-point and address-taken edges) on a body of internal linkage (`has_internal_linkage`,
`call_conv.rs:48`). It sets `LLVM_CALLCONV_FAST` on the declaration (`decl_conv`, `call_conv.rs:59`) and on the call
site (`apply_to_call_site`, `call_conv.rs:68`, called at `expr/calls.rs:185`). Constructors, destructors, methods and static methods stay `ccc`. What is missing for [S2-1]
is therefore only `tailcallopt` on the `TargetMachine`.

---

## Prioritised synthesis

| # | Severity | Site | Finding | Fix | Sema fact |
|---|---|---|---|---|---|
| 1 | S2 (L, correctness + performance) | `calls.rs:149-154`, `:179-180` | `tail` without `musttail`: only sibling calls elided; mutual recursion overflows | "ABI-compatible musttail" fact + `set_tail_call` in musttail mode, or `tailcallopt` on the machine (fastcc already set) | to create (ABI compatibility) |
| 2 | S2 (M) | `calls.rs:241-311` | indirect calls never marked `tail` | read `effect.tail_position` on the indirect path | none (the stamp exists) |
| 3 | S3 (M) | `config.rs:222` | spec under `-O2` without `tailcallelim`: TRE gap vs `-O2+` | musttail (#1) or add `tailcallelim` to the spec | — |
| 4 | S4 (—) | `calls.rs:179-180`, `call_conv.rs:34-38` | stamp read without re-derivation; `fastcc` already set | nothing (to preserve, CONV-001) | — |

**Verdict.** The framework is correct and CONV-clean: the `tail_position` stamp is read, and self-recursion is already
a loop on the HIR side (`self_tail_call`). The gaps are all on the **application** side: [S2-2] (indirect calls not
marked) is a trivial fix with no new fact — pure parity with the direct call; [S2-1] (no `musttail`) is the real
correctness and performance stake for **mutual** tail recursion, which overflows the stack today for lack of an
elision guarantee. Attack [S2-2] first (free), then [S2-1], which requires an ABI-compatibility analysis; [S3]
disappears with `musttail`.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Mutual tail recursion (non-sibling tail calls) grows the stack: `tail` without `musttail`; `tailcallopt` absent; `tailcallelim` absent under `-O0`/`-O1` | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs`, `crates/3-codegen/axle_codegen/src/config.rs`; a sema ABI-compatibility fact in `crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs` | §894 |
| Indirect calls (function values, closures) in tail position are never marked `tail` | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs` (`lower_indirect_call`) | §895 |
