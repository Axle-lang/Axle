//! The stamps a function's body decides — is it a template, does it use the
//! arena, what can it raise — and whether they still describe the bodies.
//!
//! The three analyses ([`template_body`], [`arena_usage`], [`may_throw`]) walk
//! every body and, for the raise set, the whole call graph. The transforms that
//! restructure bodies read them as gates; deriving them again at each gate
//! would pay for the same answer several times in one compilation.
//!
//! Entry: any program. Exit: after [`recompute`] or [`ensure`] the three stamps
//! are derived from the bodies as they stand and the program's `body_stamps` bit
//! is set.
//!
//! The bit is the freshness claim. It is set here and cleared everywhere else,
//! never the other way round:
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

/// Where the stamps [`ensure`] hands back came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StampsSource {
    /// They were current: nothing was derived.
    Reused,
    /// They were not current: all three were derived again.
    Recomputed,
}

/// Derive the three stamps from the bodies as they stand and record that they are
/// current.
pub(crate) fn recompute(program: &mut HirProgram) {
    template_body::run(program);
    arena_usage::compute(program);
    may_throw::compute(program);
    program.record_body_stamps_fresh();
}

/// The stamps current for the bodies as they stand: derived only when a rewrite
/// since the last derivation may have spoiled them.
pub(crate) fn ensure(program: &mut HirProgram) -> StampsSource {
    match program.body_stamps_are_fresh() {
        true => StampsSource::Reused,
        false => {
            recompute(program);
            StampsSource::Recomputed
        }
    }
}

/// Record that the stamps derived before `branch_outline` split regions out are
/// still the stamps of the split program.
///
/// A region leaves only from a candidate body, and the candidate gate admits no
/// body that uses the arena, may raise or is a template. What moves out is a
/// piece of such a body, hence a function that uses no arena, raises nothing
/// (no `throw`, and no call that could, which would have made the caller raise
/// too) and is no template: exactly the default stamps a new function carries. The
/// caller lost code and gained a call to a function that raises nothing, so its
/// own stamps are unchanged.
///
/// Only sound straight after [`recompute`], with [`HirProgram::push_function`] as
/// the only rewrite since: the one caller is the pass that does both.
pub(crate) fn keep_through_outlining(program: &mut HirProgram) {
    program.record_body_stamps_fresh();
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;

    use super::*;
    use crate::pass::facts::{self, FactSet};

    fn function_named(name: &str) -> HirFunction {
        HirFunction {
            name: name.into(),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        }
    }

    fn program_with_one_function() -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(function_named("f"));
        program
    }

    /// Mark the only function a template — a stamp the bodies do not justify —
    /// so a derivation that ran shows as the stamp falling back to `false`.
    fn plant_wrong_stamp(program: &mut HirProgram) {
        for f in program.functions.iter_mut() {
            f.set_is_template_body(true);
        }
    }

    fn stamp_survived(program: &HirProgram) -> bool {
        program.functions.iter().all(|f| f.is_template_body)
    }

    #[test]
    fn test_ensure_derives_the_stamps_of_a_program_nothing_derived() {
        let mut program = program_with_one_function();
        assert_eq!(ensure(&mut program), StampsSource::Recomputed);
        assert!(program.body_stamps_are_fresh());
    }

    #[test]
    fn test_ensure_reuses_the_stamps_when_no_rewrite_ran() {
        let mut program = program_with_one_function();
        recompute(&mut program);
        plant_wrong_stamp(&mut program);
        assert_eq!(ensure(&mut program), StampsSource::Reused);
        assert!(
            stamp_survived(&program),
            "a reused stamp is the one on the function, not a new derivation"
        );
    }

    #[test]
    fn test_ensure_derives_again_after_a_row_that_changed_the_program() {
        let mut program = program_with_one_function();
        recompute(&mut program);
        plant_wrong_stamp(&mut program);
        // What the driver does after a row that reported a change.
        facts::apply(&mut program, FactSet::NONE);
        assert_eq!(ensure(&mut program), StampsSource::Recomputed);
        assert!(
            !stamp_survived(&program),
            "the derivation must replace the stamp the bodies do not justify"
        );
    }

    #[test]
    fn test_ensure_reuses_the_stamps_across_a_row_that_keeps_them() {
        let mut program = program_with_one_function();
        recompute(&mut program);
        facts::apply(&mut program, FactSet::NONE.keeping_body_stamps());
        assert_eq!(ensure(&mut program), StampsSource::Reused);
    }

    #[test]
    fn test_ensure_derives_again_after_a_function_is_added() {
        let mut program = program_with_one_function();
        recompute(&mut program);
        program.push_function(function_named("added"));
        assert_eq!(ensure(&mut program), StampsSource::Recomputed);
    }

    #[test]
    fn test_ensure_derives_again_after_a_function_is_replaced() {
        let mut program = program_with_one_function();
        recompute(&mut program);
        let id = program.functions[0].id;
        program.set_function(id, function_named("replaced"));
        assert_eq!(ensure(&mut program), StampsSource::Recomputed);
    }
}
