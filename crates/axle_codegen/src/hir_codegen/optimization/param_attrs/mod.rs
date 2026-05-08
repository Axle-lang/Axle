//! Per-parameter attribute deriver — split by category.
//!
//! Until P1 lands, the existing `hir_codegen::param_attrs::apply`
//! (the legacy `@noalias`-only path) keeps wiring parameters; the
//! sub-modules here are dormant scaffolding.
//!
//!   - `nullness`: `nonnull` + `dereferenceable(N)` + `noundef`
//!     (audit items 3.2.1 / 3.2.2 / 3.2.8) — P1.1.
//!   - `aliasing`: `noalias` (extension of legacy `@noalias`) +
//!     `nocapture` (3.2.4 / 3.2.10) — P1.2.
//!   - `safety`: `noundef` for params guaranteed initialised (3.2.8)
//!     — P1.1.

pub mod aliasing;
pub mod legacy;
pub mod nullness;
pub mod safety;
