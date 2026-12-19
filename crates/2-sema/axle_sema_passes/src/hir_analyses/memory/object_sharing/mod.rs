//! Object sharing — which classes may have an instance held by more than one
//! owning place, and so cannot be released by one owner.
//!
//! # Pipeline role
//!
//! A class instance stored into a field, or into an element of a field array,
//! is released by the container's destructor on the assumption that the
//! container is its only holder. Nothing proves it: `self.b[0] = self.a[0]`
//! gives one object two holders, and both teardowns release it. This pass
//! reads every store into such a place and asks whether the stored value is a
//! *unique transfer* — a fresh allocation, a moved temp, an `own` parameter, a
//! call result the callee hands over. A store that is not makes the object's
//! **family** (a class with its bases and descendants, and the implementers of
//! a trait-typed slot it is held through) counted.
//!
//! The verdict is stamped on [`axle_hir::program::ClassFacts::sharing`], the sites that
//! decided it on [`axle_hir::program::OwnershipProofs::sharing_witnesses`], and each site is
//! filed on the decision journal. The pass reads, stamps and rewrites no
//! expression.
//!
//! # Which way it errs
//!
//! Towards counting. A value the pass cannot show to be handed over is treated
//! as a second holder, so a wrong answer costs a class a count it did not need,
//! never a double release.
//!
//! Entry: the program after `bound_dispatch`. A call result is read through
//! `CalleeReturns`, the answer `drop_insertion` reads, so a trait call is a
//! transfer when every body it may dispatch to hands its result over.
//!
//! Exit: every class carrying facts has a verdict; running again recomputes it
//! from scratch.

mod families;
mod places;
mod source;
mod stamp;
mod walk;

use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::ProgramCallees;

/// The pass's name in the pre-check table and in the decision journal.
pub(crate) const PASS_NAME: &str = "object_sharing";

/// Compute and stamp the sharing verdict of every class.
pub(crate) fn run(program: &mut HirProgram) {
    let ownership = OwnershipFacts::build(program);
    let callees = ProgramCallees::solved_returns(program, &ownership);
    let sharing = walk::file_stores(program, callees.returns());
    stamp::stamp(program, &sharing);
}
