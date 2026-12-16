//! Places: which one an expression names, and what writes to one.
//!
//! Questions that look like syntax and are not. Each has one answer, and each
//! has already been answered twice by two consumers that then disagreed.
//!
//! - [`axle_hir::expr::HirExpr::peel_transparent`] — peel the wrappers that name the
//!   *same* place (a cast, a reference, a value-position block whose tail is the
//!   place) without peeling a projection, which names a place *inside* a
//!   container. Two spellings that collide there are one allocation, and a
//!   missed collision registers a second cleanup on it. It lives below this
//!   crate; the modules here build on it.
//! - [`axle_hir::expr::HirExpr::root_binding`] — resolve the root `Local` / `Param`
//!   binding behind a chain of projections and indirections, so a mutation or
//!   an address-take is attributed to the slot it actually reaches. It is one
//!   fold over [`axle_hir::expr::HirExpr::place_steps`], the walk every "what is this
//!   place read out of" question rides, and lives below this crate with it.
//! - [`index`] — how an index expression relates to a loop's induction
//!   variable: fixed, affine, or unpredictable. Three answers, and the third is
//!   the access whose serial dependence an unroll factor exists to overlap.
//! - [`induction`] — which locals a loop body advances in step with its own
//!   variable, so [`index`] reads `source` in `source = source + 3` as the walk
//!   it is.
//! - [`storage_names`] — which bindings' storage a local's value may be: the
//!   second name `let d = c;` gives an object, a field object read out of a
//!   parameter, a loop cursor, a `for` variable, a `match` binder. A rule about
//!   `c` is a rule about every such name.
//! - [`counts`] — the one read door onto `HirLocal::static_buf_count`: a
//!   declared element count is trusted only for a binding the body does not
//!   re-bind, and a re-bound one answers that it was re-bound, never its first
//!   buffer's count.
//! - [`receiver`] — the shallow root of a receiver and the `(root, field)` key a
//!   field read and a later store to it share.
//! - [`addr_taken`] — the bindings whose address is taken anywhere in a function,
//!   which a store through a pointer may change without a reassignment.
//! - [`escape`] — which locals of a body can outlive its frame.
//!
//! "Which locals does a body re-bind?" is not among them: that walk derives no
//! place and needs nothing above the HIR, so it lives below this crate, once, as
//! [`axle_hir::stmt::HirBlock::binding_writes`] — the one answer `counts` and every
//! `axle_sema` reader project.
//!
//! # Which way it errs
//!
//! Peeling *more* in `peel_transparent` makes two spellings collide, so a
//! consumer sees more aliases and declines a teardown it would otherwise have
//! registered: it opens a leak and closes a double free.
//!
//! A re-binding scan that misses a write substitutes a value the running
//! program does not hold, which becomes a wrong bounds proof and then an
//! out-of-bounds access. The matches that decide one are total for that reason
//! — a new expression kind has to be classified rather than absorbed by a
//! wildcard.
//!
//! [`storage_names`] errs the other way: it never forgets a rebinding, so a
//! rule that *refuses* on it refuses slightly more than the program does, and a
//! pass that *removes* something on it must not use it. [`result_sources`] says
//! which arguments a call result may name, so the relation follows a getter.

pub mod addr_taken;
pub mod counts;
pub mod escape;
pub mod index;
pub mod induction;
pub mod receiver;
pub mod result_sources;
pub mod storage_names;
