# hir_builder ↔ hir_codegen maintenance — CLOSED as a standalone audit

This audit overlapped the coherence + perf audits (CONV-037..045, dispatcher
purity, `RuntimeCall`) and the "sema decides, codegen reads" displacements. The
bounded items are done; the rest is non-blocking (the binary is correct) and
folded into the live ledger.

- Done: #3 (auto-hint moved out of the dispatcher), dispatcher purity (literals +
  cleanup helpers, see the coherence audit I-07/I-08), the
  `noalias`-on-aliased-own gate.
- Open "sema decides / codegen reads" displacements (`coerce_numeric` →
  `Cast` nodes, `call_is_pure` → stamped `CallEffect`, `needs_zero_init` →
  `HirAllocation.requires_zero_init`, `tail_expr_returns`, `nonnull`/TBAA/loop-shape
  metadata stamping) → `.claude/roadmap/remaining.md` §6.2. Non-blocking.
- File splits / `ForOf`↔`ForIn` unification are informational —
  `check_file_lengths.sh` is green.

No findings lost; they live in `remaining.md` §6.2. This audit file is closed.
