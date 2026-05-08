//! Tail-call detection + LLVM `tail`/`musttail` attachment.
//!
//! Filled in P1.5 from audit items 3.2.27 / 3.3.14. The detector
//! identifies `Return(Call(...))` and `expr_position == Tail`; the
//! attacher calls `CallSiteValue::set_tail_call(true)` (or `musttail`
//! when the HIR caller is annotated `@tailcall`).
