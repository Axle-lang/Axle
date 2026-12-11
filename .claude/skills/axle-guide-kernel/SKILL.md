---
name: axle-guide-kernel
description: "How to consolidate the compiler around its kernels — the 'game engine' model where `axle_sema_kernel`, `axle_codegen_kernel` and `axle_codegen_llvm_kernel` own every long, strategic or algorithmic mechanism (fixpoints, dominance, exactly-once release, guarded IR construction, annotation resolution, pass scheduling) and sema/codegen only drive them; a rich HIR whose fields carry decisions instead of recomputing them; and clean boundaries between axle_hir, sema, codegen, stdlib and runtime. Covers the doctrine, how to spot salad (duplicated, divergent or forgotten paths), the rule for what moves into a kernel, the proof contract, and the dated reports with ASCII call trees. Use for a consolidation or refactor pass, not for a feature."
---

# Axle — consolidating around the kernels

**The model.** A game does not drive the GPU; it calls an engine that does the whole mechanism.
Axle is the same: anything **long, strategic, algorithmic, or that travels across several passes or
files** has its engine in a kernel — total, panic-free, tested over toy domains — and sema/codegen
**drive** it. Today's recurring defect is the opposite: a consumer re-implements the mechanism
with holes, forgotten cases, path-specific differences and duplicates.

Second axis: **a rich HIR.** Do not compute a datum, lose it, and compute it again (or twice, in two
places). Write it once into the HIR with a good enum or struct, from one pass through its one
`set_<fact>` door, and read the field everywhere after. A strategy stamped on the HIR is also a
debugging gift: the dump can *explain* the decision.

This is **consolidation, not a feature**: no new language capability.

## Read first

- @docs/internal/overview/kernels.md and @docs/internal/overview/kernels/ — what each kernel module holds and the purity boundary **R-09**.
- @docs/internal/overview/crate-layout.md, @docs/internal/overview/philosophy.md, @docs/internal/sema/analyses/lowering-stamps.md.
- @.claude/roadmap/cleanup.md — the running five-crate simplification with its doctrine, findings, batches and proof; do not duplicate what it records, extend it.
- @.claude/rules/CONVENTIONS.md — CONV-001…004, 010…016, 028, 040…044.
- `axle-guide-layers`, `axle-guide-code`, `axle-guide-clean-code`; `axle-guide-findery` to map who calls what.

## The doctrine (each finding is judged against it)

1. **Sema decides, codegen transcribes.** No fact of shape is derived in the back end.
2. **The kernel carries the mechanism and is *mechanical*.** A guarantee holds by a type, an `assert!` that fires in release, a single door, or an exhaustiveness that breaks the build — never by callers behaving. The kernel also **reconciles several facts** (one release per backing, the second refused ⇒ no double free by construction).
3. **One thing, one home.** No second implementation of an existing fact; no reference table buried among runtime code; no flat folder where a taxonomy already reads in the names.
4. **Proportionality.** Heavy lots are fine; a gratuitous giant move is not. What costs more than it earns is **declined, with the reason**.
5. **Comments are precise and useful.** Kill the *redundancy* (the same reason on every member of a family), not the length. No temporal marker, no measured figure.
6. **File architecture is a deliverable.** Subfolders as soon as a folder piles up; one responsibility per file under the cap.

## Finding the salad — how to look

Use findery in batches (`axle-guide-findery`) and `Grep` to confirm:

- **Hand-rolled mechanism outside a kernel**: loops that iterate "until nothing changed" (`let mut changed`, `while changed`) instead of the dataflow engines; hand-built CFG walks instead of `StructuredBuilder`/`DomTree`; ad-hoc interval or difference-constraint algebra instead of `interval`/`relational`; per-pass release bookkeeping instead of `Backings`/`ReleaseLedger`; direct `inkwell` calls in codegen instead of the guarded `FnBuilder`/regions; attribute plans assembled by hand instead of `attr_plan`; inline name tables instead of the annotation `Registry`.
- **Two paths to one outcome** that differ (declared vs synthesized, generic vs instantiated, stack vs heap, success vs unwind): the difference is either a bug or a missing parameter.
- **A fact computed twice**: a codegen helper `fn(&HirExpr) -> bool/Option/u64`, an `EmitState` map mirroring a `HirLocal` field, a pass that re-runs another pass's analysis. The cure is a HIR field (`axle-hunt-hir`).
- **Forgotten cases**: `_ =>` over a closed enum; `if … else if …` chains that stand in for an exclusive `match`; a defaulting rule nobody wrote the direction of.
- **Free-function sprawl**: `fn helper(&x)` created at a call site; a long chained call repeated in many places; state threaded as the same four parameters through five functions — each wants a method on the owning type or a small struct with `self`.
- **Hardcoded strings**: error text outside `error/msg/*`; LLVM labels outside `labels/`; symbol names outside `axle_common::abi`; thresholds outside `axle_common::limits`; env var and flag names outside one constants module.

## What moves into a kernel — the test

Move it when **all** hold: it is language-agnostic (no `Hir*` or `Axle*` type in its signature); it has a correctness argument that is independent of Axle semantics (termination, algebra laws, exactly-once, a guarded construction); at least two consumers need it, or one consumer has already got it wrong once; and it can be tested over toy inputs. Keep soundness-of-meaning (what a transfer function *says* about HIR) in the consumer.

When it moves: the kernel API makes the wrong use **unrepresentable** (private field behind `trusted()`, a builder that cannot leave a region open, a ledger that refuses the second release); the consumers become thin drivers; the old code is **deleted**, proven by `cargo build --workspace` failing if a reader survives.

## Boundaries between the trunks

```text
  axle_hir_core   the vocabulary: ids, types, stamps (enums/structs), verdicts      (no algorithm)
  axle_hir        the rich model: nodes, program tables, setters                    (no algorithm)
      ▲   writes            reads
  axle_sema ────────────────────────────────▶ axle_codegen ──▶ LLVM
  (algorithms, facts)                          (transcription only)
      │  drives                                    │  drives
      ▼                                            ▼
  axle_sema_kernel                          axle_codegen_llvm_kernel
  (engines, algebra)                        (guarded builder, ABI layout, attr plan)
                                            axle_codegen_kernel
                                            (caches, release walk, builtin router)

  axle_stdlib (.axle + native)  ◀── consumes the HIR/metadata contract; ──▶ axle_runtime (symbols via axle_common::abi)
```

- **stdlib and runtime consume the rich HIR and the shared constants; they decide nothing the compiler decided.** A header layout, a symbol name, an ABI width has one home in `axle_common`; a runtime constant that restates a compiler constant is a drift channel.
- LLVM gets **as much metadata as sema can honestly prove** (see `axle-guide-perf-hunt`); each claim is a promise, so it is stamped, not guessed.

## The proof contract (non-negotiable)

- **No observable change**: `tests/samples/{compile_pass,compile_fail,pending_features}` and `axle_sema/tests/invariants.rs` stay identical, except in a lot that explicitly says it touches them and why.
- **Kernel tests are heavy and real**: property tests of lattice laws and transfer functions, toy graphs of every shape, overflow edges, a test per refused misuse. Each seen red against a deliberately broken engine.
- **Run properly**: every `cargo test`/`cargo build` through `guard` or redirected with `$?` read on its own line; the four staticlibs first; the compile-and-run corpus and the three `--ignored` sweeps for anything touching memory or codegen; the IR floors (`bench_ir_floor`) for anything touching what LLVM sees.
- **Docs in the same commit** (CONV-035); fixed ledger entries deleted; residue becomes a new entry with a repro.

## Output: complete, named, dated reports

Write long Markdown reports — **named for the problem, never generic, with the date** — under
`.claude/audit/<theme>/<PROBLEM_NAMED>_<YYYY-MM-DD>.md`, French or English like the neighbouring
files. Each report contains, not in a separate file:

1. The problem and its evidence (`file:line`), the conditions that produce it, its blast radius.
2. A **viable target architecture** for the area (for `axle_codegen_lowering`: the folders, who owns what, the dispatch tree), drawn as **ASCII schemas with arrows and a legend**.
3. A **complete call tree** for the algorithm: every function named semantically, every case handled, so that **nothing unforeseen has a place to happen** — a table of cases × outcomes with no `_` row.
4. The migration lots in dependency order, each with its proof and the tests it adds.
5. What was **declined**, and why.

Open items reach the ledger (`axle-guide-roadmap`) with their `§id`; the report keeps the argument.

## Related

- `axle-hunt-kernels`, `axle-hunt-hir`, `axle-hunt-codegen`, `axle-hunt-sema-analyses` — the regions this reshapes.
- `axle-guide-bug-hunt` — the sibling sweep for correctness; `axle-guide-feature` — when a real feature, not a consolidation, is the task.
