# Performance audit — CLOSED as a standalone audit

Bounded, low-risk residuals applied (2026-06-08):

- **OPT-005** — `axle_refcount_increment` strong bump `AcqRel` → `Relaxed`
  (exactly `std::sync::Arc::clone`; the happens-before is carried by the final
  `fetch_sub(Release)` + `fence(Acquire)`). Drops a needless barrier on AArch64.
- **OPT-002** — `runtime_attrs::CATALOG` extended for `refcount_increment` /
  `refcount_decrement`, `arena_allocate` / `arena_reset`, `mutex_lock` /
  `mutex_unlock`, `now`, `exit` (conservative per-symbol: `nounwind` universal;
  `nofree` off for the freeing helpers; `willreturn` off for the blocking lock;
  `noreturn` on `exit`). Declaration-attr only — no IR-shape change, locked by new
  catalog unit tests.

Everything else is greenfield / later-phase and lives in the live ledger to avoid
a drifting second source of truth:

- Already landed before this pass: allocator family/allocsize attrs, branch
  weights, `Linkage::Internal` + `private unnamed_addr`, refcount saturate+fence,
  `fptosi.sat` casts.
- Open: `struct_init`/`tuple_init` → `insertvalue` (OPT-010/011), hierarchical
  TBAA (OPT-009/025), `-O0..-O3` differentiation, the LICM/CSE/BCE/NCE/loop
  transform catalog → `.claude/roadmap/remaining.md` §6.3 / §6.4.

No findings lost. This audit file is closed.
