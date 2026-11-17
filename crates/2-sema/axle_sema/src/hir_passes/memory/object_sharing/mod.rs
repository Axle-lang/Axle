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
//! a `dyn` slot it is held through) counted.
//!
//! The verdict is stamped on [`axle_hir::ClassFacts::sharing`], the sites that
//! decided it on [`axle_hir::HirProgram::sharing_witnesses`], and each site is
//! filed on the decision journal. The pass reads, stamps and rewrites no
//! expression.
//!
//! # Which way it errs
//!
//! Towards counting. A value the pass cannot show to be handed over is treated
//! as a second holder, so a wrong answer costs a class a count it did not need,
//! never a double release.
//!
//! Entry: the program after `bound-dispatch`. A call result is read through
//! `CalleeReturns`, the answer `drop_insertion` reads, so a trait call is a
//! transfer when every body it may dispatch to hands its result over. Exit: every class carrying
//! facts has a verdict; running again recomputes it from scratch.

mod families;
mod places;
mod source;
mod stamp;
mod walk;

use axle_hir::HirProgram;
use axle_hir_facts::ownership::retention::OwnershipFacts;

use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};
use crate::hir_passes::memory::drop_insertion::program::returns_fresh;

/// Compute and stamp the sharing verdict of every class.
pub(crate) fn run(program: &mut HirProgram) {
    let ownership = OwnershipFacts::build(program);
    let dispatch = TraitDispatch::of(program);
    let returns_fresh = returns_fresh::compute(program, &ownership, &dispatch);
    let callees = CalleeReturns {
        facts: &ownership,
        proven: &returns_fresh,
        dispatch: &dispatch,
    };
    let sharing = walk::file_stores(program, callees);
    stamp::stamp(program, &sharing);
}
