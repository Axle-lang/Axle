---
name: axle-hunt-kernels
description: "Bug-hunt map of the L0 kernels — `axle_interval` (the interval domain and the window obligation), `axle_sema_kernel` (pass scheduler, fixpoint engines, CFG and dominance, exactly-once release ledger, induction algebra, relational/bounds domains, annotation engine) and `axle_codegen_llvm_kernel` (guarded IR builder, regions, bounds proofs, ABI layout, attribute plan) and `axle_codegen_kernel` (scoped caches, release walk, builtin router). The kernel must never contain a bug: how to prove termination, soundness of the algebra, overflow-free arithmetic and the purity boundary. Use when auditing or changing an engine, or when a sema or codegen bug might really be a kernel gap."
---

# Hunting in the kernels

Part of `axle-guide-bug-hunt`. The kernels are **mechanism with no Axle type in sight**: they own
*termination* and the *algebra*; the consumer owns *soundness* (monotone transfer functions,
widening thresholds, mapping HIR onto the domain). A bug here is the worst kind, because every
consumer inherits it. The standard is higher than anywhere else: total, panic-free, overflow-free,
with unit tests over toy lattices and toy graphs.

## The region

`axle_interval/src/` (the interval lattice, `arith_fit`), `axle_sema_kernel/src/{pass, dataflow, graph, ownership, induction, relational, bounds, annotation}` and
`axle_codegen_llvm_kernel/src/{ir, builder, regions, heap, annotate, module, machine}` (plus its large `tests/`, same tree),
and `axle_codegen_kernel/src/{scoped_cache, dense_map, unwind, builtins}`.

## Read first

- @docs/internal/overview/kernels.md and each page of @docs/internal/overview/kernels/ — scheduler, dataflow, graph, ownership, induction, domains, annotations, ir-builder.
- @docs/internal/overview/crate-layout.md — rule **R-09** (purity) and `tools/watchdogs/check_l0_purity.sh`.
- `axle-guide-kernel` — when the right fix is to move a mechanism *into* a kernel.

## How a bug is born here

- **Non-termination.** A worklist or fixpoint loop with no monotonicity or fuel; widening that does not widen; a `while changed` that can flip forever. The kernel must terminate for a **non-monotone** consumer (it may converge to an order-dependent result, but it must stop) — and say so in the interface.
- **A truncated ascent read as a fixpoint.** `iterate_to_fixpoint` and the worklist solver return a `Fixpoint` / `Solved` whose state is private behind `trusted()`: `Some` only when the run converged, `None` when the cap was exhausted (the state is then a widening, not a proof). Audit every consumer for a path that reads the widened state *without* asking by name; and every new engine for the same discipline — a result type that cannot be misread beats a doc comment.
- **Algebra overflow.** `i64`/`i128` arithmetic in `Poly`, `Recurrence`, interval bounds, zone closure, span computation: use checked/saturating operations and make the wrap argument explicit; a silently wrapped bound is a wrongly proven guard elision.
- **Domain soundness.** Join/meet/widen/narrow laws (idempotent, commutative, associative, monotone); the top and bottom elements; empty and singleton intervals; an unsatisfiable zone state reported as satisfiable. Test the laws, not just examples.
- **Graph invariants.** The three `BuiltCfg` invariants; dominance, post-dominance and the loop forest on **unreachable** blocks, self-loops, irreducible shapes, an empty function, a single block; the φ-seal guard.
- **Exactly-once release.** `Backings` (which names reach one storage) and `ReleaseLedger` (one storage, one release): a second release must be refused, an aliased backing must not be counted twice. A verdict is `#[must_use]`: a caller that drops a `Claim` is the bug.
- **Exit frames.** `ExitFrames` answers which entries each way out runs (`leaving_body`, `leaving_loop`, `raising`) and what each enclosing handler withholds, one level per handler, innermost first. Hunt: a region left without being entered, a region outliving its frame, a frame closed out of order, a serial reused, a level run by two handlers or by none. Each is an `ExitFault` value, never a panic, and the structure is unchanged after a refusal.
- **Reach.** `Reach` records what a name may point into and closes it transitively. Hunt: a cycle, a withdrawn source still reported, a closure that is not idempotent, a quadratic closure on a long chain.
- **IR-builder holes.** A region opened and not closed on an error path; a guard a caller can skip; a scoped cache that is not invalidated by a write; an `IndexProof` that does not actually imply in-bounds under wrap; alignment and ABI layout computed from the wrong width.
- **Purity breaches.** A kernel that reads a policy half of `axle_common` (`limits`, `abi`, `word_access`) is not reusable; `check_l0_purity.sh` greps for it.

## Census

- `Grep` `unsafe|unwrap\(\)|expect\(|panic!|unreachable!` — must be absent in production kernel code.
- `Grep` `\+ |\* |\- ` on integer algebra without `checked_`/`saturating_`/`wrapping_` — every raw operator in `induction/`, `relational/`, `bounds/` and the whole of `axle_interval`.
- `Grep` `as (i|u)(8|16|32|64|128|size)` — narrowing.
- `Grep` `loop\s*\{|while ` — what bounds each iteration?
- `Grep` `_ =>` on a domain enum.

## Tests to grow (substantial — this is where depth is cheap)

- Property tests (`proptest`-style generators if present, otherwise exhaustive small domains) for every lattice law and every transfer function used by a consumer.
- Toy graphs for every CFG shape above; a fixpoint test that is deliberately non-monotone and still terminates.
- Overflow edge tests at `i64::MIN/MAX` for each algebra function.
- A test per error path of the builder (region left open, double finish).
- Each test **seen red** against a deliberately broken engine before it is trusted.

## Reports

`.claude/audit/kernels/SEMA_KERNEL_<module>_<subject>_<date>.md`, `…/CODEGEN_KERNEL_<module>_…`.
