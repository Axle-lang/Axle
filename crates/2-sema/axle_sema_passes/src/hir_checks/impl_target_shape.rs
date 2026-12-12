//! What an impl block's target has to be, asked of its resolved definition.
//!
//! `TraitImplLowering` lowers a block while the trait is walked, and a target
//! declared further down the file is still a reservation then: its kind is
//! known, its contents are not. The two refusals that read contents wait for
//! this check, which runs once every declaration is lowered:
//!
//! - a `struct` template with type parameters is not a concrete receiver
//!   (**E0784**);
//! - a target that already names the trait in its own `:` clause is equipped
//!   twice (**E0783**).
//!
//! Entry invariant: `impl_methods` holds one row per lowered arm. Exit: at most
//! one error per `(trait, receiver)` pair, at the first of its arms.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_sema_kernel::claim::ClaimTable;

use axle_hir::pretty;

use crate::error::SemanticError;

/// Refuse every equipped receiver whose resolved definition cannot carry a block.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let mut seen: ClaimTable<(TypeId, &HirType), ()> = ClaimTable::new();
    for row in &program.impl_methods {
        if !seen.claim((row.trait_id, &row.receiver), ()).is_granted() {
            continue;
        }
        let HirType::User(id) = row.receiver else {
            continue;
        };
        let span = program.function(row.function).span;
        let name = pretty::pretty_type(&program.types, &row.receiver);
        match program.resolved_def(id) {
            Some(HirTypeDef::Struct { type_params, .. }) if !type_params.is_empty() => {
                errors.push(SemanticError::impl_target_not_concrete(&name, span));
            }
            Some(_) if program.value_type_trait_closure(id).contains(&row.trait_id) => {
                errors.push(SemanticError::impl_duplicate(
                    &name,
                    program.type_def(row.trait_id).name(),
                    span,
                ));
            }
            _ => {}
        }
    }
}
