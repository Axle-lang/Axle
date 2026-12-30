//! What each field owns of the payload it holds: the one decision both a
//! field's destructor and its overwrite reclaim read.
//!
//! Two facts the field's type cannot answer. A `string` field may hold a
//! literal or an allocation ([`super::owned_string_fields`]); an array field's
//! slots may hold elements another owner also holds
//! ([`super::shared_slots`]). The destructor is written from them here, and the
//! field plan `drop_insertion` solves later reads the stamp rather than asking
//! again: asked twice, of two shapes of the program, an "owned" here and a
//! "shared" there would free at teardown what a copy still holds.
//!
//! Entry: AST→HIR complete, before any destructor is pushed. Exit: the answer,
//! which `synth_destructors::run` stamps through `HirProgram::set_field_payloads`.

use axle_hir::program::{FieldPayloadOwnership, HirProgram};

use axle_sema_facts::ownership::clean_move_ins::CleanMoveIns;

use super::{owned_string_fields, shared_slots};
use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;
use crate::hir_passes::drop_insertion::ProgramCallees;

/// Decide both facts over `program`.
pub(crate) fn decide(program: &HirProgram, strings: &OwnedStringFacts) -> FieldPayloadOwnership {
    let owned_strings = owned_string_fields::owned_string_fields(program, strings);
    let ownership = strings.ownership();
    let program_callees = ProgramCallees::solved_returns(program, ownership);
    let callees = program_callees.returns();
    let clean_move_ins = CleanMoveIns::of(program, ownership, &callees);
    let shared_slots = shared_slots::fields_with_shared_slots(program, &clean_move_ins, callees);
    FieldPayloadOwnership {
        owned_strings,
        shared_slots,
    }
}
