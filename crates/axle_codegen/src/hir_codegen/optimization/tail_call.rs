//! Tail-call detection + LLVM `tail` / `musttail` attachment.
//!
//! Reserved module. Active emission of the `tail` flag now lives on
//! the call site itself (see `expr::calls`); this module stays as the
//! landing zone for the future `@tailcall` HIR annotation that would
//! require LLVM's stricter `musttail`. Kept around so the next
//! contributor doesn't reinvent the file.
