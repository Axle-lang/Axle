//! Per-parameter attribute deriver — split by category.
//!
//! The existing `hir_codegen::param_attrs::apply` (the legacy
//! `@noalias`-only path) keeps wiring parameters; the sub-modules
//! here cover:
//!
//!   - `nullness`: `nonnull` + `dereferenceable(N)` + `noundef`.
//!   - `aliasing`: `noalias` (extension of legacy `@noalias`) +
//!     `nocapture`.
//!   - `safety`: `noundef` for params guaranteed initialised.

pub mod aliasing;
pub mod legacy;
pub mod nullness;
pub mod safety;
