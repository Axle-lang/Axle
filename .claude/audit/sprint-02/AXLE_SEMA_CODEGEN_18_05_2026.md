# Sema/Codegen maintenance — HIR optimization catalog (CLOSED as a standalone audit)

This report was a large catalog of HIR-level optimizations (DCE-extended,
const/copy-propagation, CSE, LICM, reassoc, bounds-/null-check elimination,
loop unroll/fusion, SCEV, NRVO, tail-call-elim, …) plus an LLVM-emission gap
list (TBAA hierarchy, `!align`/`!dereferenceable`, allocator family attrs,
per-param ABI attrs) and a file-split inventory.

It is **greenfield / later-phase work** and has been folded into the live ledger
to avoid a second, drifting source of truth:

- Landed since: CSE (pure-arith subset), LICM (scalar), self-tail-recursion→loop,
  peephole div/mod-by-one + ternary self-collapse, `runtime_attrs` allocator
  family + refcount/arena/mutex/now/exit hints, refcount `Relaxed` increment.
- Open HIR-opt catalog → `.claude/roadmap/remaining.md` §6.3 / §6.4 (and §15 for
  the strategic framing). File splits are informational only —
  `check_file_lengths.sh` is green (no hard-cap breach).

No findings are lost; they live in `remaining.md`. This audit file is closed.
