//! Per-parameter LLVM attribute derivers, split by category:
//!
//!   - [`annotated`] — the `@noalias` applier driven by the
//!                     user-declared HIR flag.
//!   - [`aliasing`]  — extended `noalias` + `nocapture` inferred from
//!                     ownership / borrow shape (not the user flag).
//!   - [`nullness`]  — `nonnull`, `dereferenceable(N)`, `noundef`
//!                     derived from pointer-non-null evidence.
//!
//! The three modules run side-by-side in `functions::declare`; they
//! emit non-overlapping attribute sets.

pub mod aliasing;
pub mod annotated;
pub mod nullness;
