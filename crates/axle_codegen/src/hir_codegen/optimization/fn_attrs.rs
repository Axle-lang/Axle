//! Function-level LLVM attributes beyond the existing `alwaysinline`.
//!
//! Filled progressively:
//!   - P1.6: `cold` / `hot` driven by branch_weights profiles (3.2.21).
//!   - P1.7: `inlinehint` (cost-based) and `noinline` (`@noinline`)
//!     (3.2.22 / 3.2.23).
//!   - P4.1-4.2: `willreturn`, `mustprogress`, `nofree`, `nosync` from
//!     analyses (3.2.17-20).
