//! `!invariant.load` metadata + `@llvm.invariant.start/end` intrinsics.
//!
//! Filled in P2.5 from audit items 3.1.4, 3.1.10, 3.1.11. Targets:
//! string globals, vtable lookups, struct fields marked `final` in
//! Axle, anything sema flags as const-after-init.
