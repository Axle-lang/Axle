//! Which functions return a `string` that their caller releases.
//!
//! A function is stamped when **every** value it returns is one of these, and only then:
//!
//! | Returned value | Why the caller may release it |
//! |---|---|
//! | `a + b` | a concatenation allocates its buffer |
//! | `"text"` | static storage: releasing it does nothing |
//! | a call to a stamped function, or to a shim that allocates | it hands its own over |
//! | `await` of a task that runs such a call | the task made it for whoever awaits |
//! | a local filled once with one of these, or an accumulator | the local owned it |
//! | an `own : string` parameter nobody writes | the caller's buffer comes home |
//!
//! Anything else, such as a borrowed parameter or a field, still has an owner. A function that
//! returns the `Future<string>` of such a task is stamped too: the stamp speaks of the text.
//!
//! The set starts with every function that returns a text, and drops the ones a `return`
//! contradicts until no `return` does. A function that returns its own result
//! (`return pad(n - 1);`) is thus judged by its other paths. A set grown from empty would wait
//! for that function's own stamp, and nobody would release its text.
//!
//! Entry: the program before `materialize_temps`, which adds `let`s and changes no answer. Exit:
//! [`HirFunction::returns_owned_string`], read by [`super::ffi_string_ownership`] and by
//! `materialize_temps`. The accumulators are those of [`super::string_accumulator`], the
//! predicate `drop_insertion` releases them by.
//!
//! [`HirFunction::returns_owned_string`]: axle_hir::program::HirFunction::returns_owned_string

mod callees;
mod owning_values;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_hir::program::HirProgram;

use axle_sema_kernel::dataflow;

use callees::ProgramCallees;
use owning_values::OwningValues;

/// Stamps every function of `program` whose returned text its caller releases.
///
/// The attestation comes first: a program that returns no text has run the pass too.
pub(crate) fn compute(program: &mut HirProgram) {
    program.mark_analysis_ran(|ran| &mut ran.returns_owned_string);

    let candidates: Vec<FunctionId> = program
        .function_ids_where(|f| {
            !f.is_native && matches!(f.return_type.awaited_value(), HirType::String)
        })
        .collect();
    if candidates.is_empty() {
        return;
    }

    let known = ProgramCallees::of(program);
    let owning = dataflow::shrink_fixpoint(&candidates, |id, standing| {
        let function = program.function(id);
        let values = OwningValues::of(function, known.believing(standing));
        function.returns_every(|value| values.produces(value))
    });

    for f in program.functions.iter_mut() {
        f.set_returns_owned_string(owning.contains(&f.id));
    }
}

#[cfg(test)]
mod tests;
