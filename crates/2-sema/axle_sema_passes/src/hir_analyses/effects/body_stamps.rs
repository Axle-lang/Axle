//! The stamps a function's body decides — is it a template, does it use the
//! arena, what can it raise — and whether they still describe the bodies.
//!
//! The three analyses ([`template_body`], [`arena_usage`], [`may_throw`]) walk
//! every body and, for the raise set, the whole call graph. The transforms that
//! restructure bodies read them as gates; deriving them again at each gate
//! would pay for the same answer several times in one compilation.
//!
//! Entry: any program. Exit: after [`recompute`] the three stamps
//! are derived from the bodies as they stand and the program's `body_stamps` bit
//! is set.
//!
//! The bit is the freshness claim. It is set here, and by a pass that splits
//! bodies it proved leave the stamps true ([`crate::hir_passes::branch_outline`]);
//! it is cleared everywhere else, never the other way round:
//!
//! - the pass driver clears it after every transform row that reports a change,
//!   unless the row declares it keeps the stamps
//!   ([`crate::pass::facts::FactSet::keeping_body_stamps`]), so a row added to a
//!   table spoils the claim until someone proves it does not;
//! - the table doors that add or replace a function clear it themselves, so a
//!   pass that appends a function cannot forget to.
//!
//! A clear bit costs one derivation and never a wrong answer, which is why the
//! default is the clear one.

use axle_hir::program::HirProgram;

use crate::hir_analyses::{arena_usage, may_throw, template_body};

/// Derive the three stamps from the bodies as they stand and record that they are
/// current.
pub(crate) fn recompute(program: &mut HirProgram) {
    template_body::run(program);
    arena_usage::compute(program);
    may_throw::compute(program);
    program.record_body_stamps_fresh();
}
