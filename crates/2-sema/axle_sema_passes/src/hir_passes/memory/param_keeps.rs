//! Stamp `HirParameter::body_keep`: what each function keeps of each argument once the
//! call returns.
//!
//! ```text
//!  bodies ──► OwnershipFacts ──► param_keeps ──► one stamp per parameter
//!             (reads each body)                        │
//!                                                      ▼
//!                              every later OwnershipFacts reads the stamp
//! ```
//!
//! Many passes ask the question, and reading the bodies is what makes the answer
//! expensive. So it is read once. One pass changes it, for texts alone: `string_acquire`
//! puts a copy where the body kept the text itself, and the texts are read again.
//!
//! Entry: every launch, constructor and dispatched call names the body it runs. Exit:
//! every parameter of the program carries its stamp. A function added later carries
//! none, and its body is read by whoever asks.

use axle_hir::program::{HirParameter, HirProgram};

use axle_sema_facts::ownership::retention::OwnershipFacts;

/// Read again what each body keeps of its texts. A declaration keeps what the build that
/// compiled its body said.
pub(crate) fn run_on_texts(program: &mut HirProgram) {
    let with_a_body = program.functions.iter_mut().filter(|f| f.holds_a_body());
    let params = with_a_body.flat_map(|function| &mut function.params);
    let texts = params.filter(|param| param.ty.peel_nullable().is_string());
    texts.for_each(HirParameter::withdraw_body_keep);
    run(program);
}

/// Stamp every parameter of `program`.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    for function in &mut program.functions {
        let id = function.id;
        for (index, param) in function.params.iter_mut().enumerate() {
            param.set_body_keep(facts.body_keep_of_param(id, index).exported());
        }
    }
}

#[cfg(test)]
#[path = "param_keeps_tests.rs"]
mod tests;
