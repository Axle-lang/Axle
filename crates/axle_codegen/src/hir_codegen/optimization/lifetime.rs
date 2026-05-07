//! `@llvm.lifetime.start` / `@llvm.lifetime.end` intrinsics around
//! stack allocations.
//!
//! Filled in P2.8 from audit items 3.1.8, 3.1.9, 3.1.44. The tracker
//! registers each `alloca` and emits `lifetime.start` immediately
//! after; `lifetime.end` is emitted before every `return` instruction
//! and at the closing `}` of the lexical scope owning the slot,
//! whichever comes first.
//!
//! Win: the LLVM stack colourer can reuse a single slot for two
//! disjoint Axle scopes.
