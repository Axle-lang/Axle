//! Static branch-weight profiles attached as `!prof` metadata.
//!
//! Filled in P1.6 from audit item 3.1.5. Profiles canonically named:
//!
//!   - `ExceptionUnwind`     — post-call exception checks (cold path).
//!   - `RuntimeErrorGuard`   — sdiv/srem/array-len/null guards (cold).
//!   - `LoopContinuation`    — while/for loop back-edges (hot).
//!   - `NullCheck`           — `if (p != null)` guards (likely-true).
//!
//! Each profile maps to a `(taken, not_taken)` weight pair the
//! attacher writes into a metadata node and stamps onto the matching
//! `br` instruction.
