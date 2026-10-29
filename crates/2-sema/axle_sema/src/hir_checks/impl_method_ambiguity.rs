//! Two impl blocks equipping one receiver with the same method name leave a
//! bare `value.method()` with no trait to select the body, so the second
//! declaration is refused instead of resolved by table order.
//!
//! Entry invariant: `impl_methods` holds one row per lowered arm. Exit: one
//! E0785 per row whose `(receiver, method)` another trait already supplies.

use axle_hir::{HirProgram, HirType, TypeId};
use axle_sema_kernel::claim::{ClaimOutcome, ClaimTable};

use crate::error::SemanticError;
use crate::pretty;

/// Refuse every row whose `(receiver, method)` a different trait already holds.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let mut suppliers: ClaimTable<(&HirType, &str), TypeId> = ClaimTable::new();
    for row in &program.impl_methods {
        let key = (&row.receiver, row.method.as_str());
        if let ClaimOutcome::Contested { holder } = suppliers.claim(key, row.trait_id) {
            errors.push(SemanticError::impl_method_ambiguous(
                &pretty::pretty_type(&program.types, &row.receiver),
                &row.method,
                program.type_def(holder).name(),
                program.type_def(row.trait_id).name(),
                program.function(row.function).span,
            ));
        }
    }
}
