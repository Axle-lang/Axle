//! Stamps what each enum releases when a value of it dies
//! ([`axle_hir::program::HirProgram::enum_teardowns`]).
//!
//! Entry invariant: `synth_destructors` has run, so an element type with a
//! destructor is known to have one. Exit invariant: every enum with an owning
//! payload has an entry, and an enum without one is a teardown codegen refuses.

use std::collections::HashMap;

use axle_hir_core::ids::TypeId;

use axle_hir::program::{EnumTeardown, HirProgram};
use axle_hir::query::destructors::DtorIndex;

/// Stamp the teardown of every enum that owns a payload.
pub(crate) fn run(program: &mut HirProgram) {
    let teardowns = teardowns_of(program);
    program.set_enum_teardowns(teardowns);
}

fn teardowns_of(program: &HirProgram) -> HashMap<TypeId, EnumTeardown> {
    let destructors = DtorIndex::build(program);
    let teardown_of = |id: TypeId| {
        let teardown = program.derive_enum_teardown(id, &destructors)?;
        Some((id, teardown))
    };
    program
        .types
        .iter()
        .filter_map(|(id, _)| teardown_of(*id))
        .collect()
}
