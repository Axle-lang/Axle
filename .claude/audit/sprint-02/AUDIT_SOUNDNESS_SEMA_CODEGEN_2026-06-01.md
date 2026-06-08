# Adversarial soundness audit — CLOSED (2026-06-08)

All five findings are resolved:

- **FINDING-001 (borrow escape → use-after-return)** — LANDED (`8387a3ed`).
  `hir_checks/ownership/borrow_escape.rs` flags a `borrowed`/`mut` binding stored
  into a field / array element / through a pointer, or returned (E0513); spawn-arg
  capture is E0509's domain.
- **FINDING-002 (`noalias` on aliased `own`)** — LANDED. `optimization/attrs/
  param_attrs/aliasing.rs` drops `noalias` as soon as a function has >1 pointer param.
- **FINDING-003 (owned locals leaked on exception propagation)** — LANDED.
  `HirProgram::call_site_unwind_cleanups` stamps, per `Call` site, the owned-local
  scope-exit cleanups (`RefcountDec` / `FreeArray` / `DropArray` / `DropOwnedObject`
  / `StackDtor` / `WeakDec`) active there; codegen's synthesized post-call unwind
  edge re-emits them on the no-enclosing-try propagation path
  (`exceptions/post_call_check.rs`). Sound against double-free: the unwind edge
  propagates out of the frame, so the normal-path HIR decs are never also reached.
  Tripwire `memory/owned_locals_freed_on_propagated_throw.axle`. Remaining
  increments (ctor-throw, propagation to an enclosing try in the *same* frame) are
  tracked in `remaining.md` §0.1 B-S2.
- **FINDING-004 (double-free on heap-array reassignment)** — LANDED (`70cea0d8`).
  `drop_insertion` deregisters the target's scope-exit free on an aliasing
  reassignment (`a = c`). Tripwire `memory/array_realias_no_double_free.axle`.
- **FINDING-005 (late codegen `unsupported()` rejects)** — followed via
  `check_unsupported_in_codegen.sh` (baseline lowered, watchdog green); the long
  tail of remontees lives in `remaining.md` §7.2.

The test-harness and doc-truth follow-ups (S3) are folded into `remaining.md`
(§16 testing, §17 docs). This audit file is closed.
