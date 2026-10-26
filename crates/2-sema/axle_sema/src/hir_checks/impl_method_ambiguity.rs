//! Two impl blocks equipping one receiver with the same method name leave a
//! bare `value.method()` with no trait to select the body, so the second
//! declaration is refused instead of resolved by table order.

use axle_hir::{HirProgram, HirType, ImplMethod, TypeId};

use crate::error::SemanticError;

pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    Equipped::new(&program.impl_methods).report(program, errors);
}

/// The rows already seen, keyed by `(receiver, method)`.
struct Equipped<'a> {
    rows: &'a [ImplMethod],
    seen: Vec<(&'a HirType, &'a str, TypeId)>,
}

impl<'a> Equipped<'a> {
    fn new(rows: &'a [ImplMethod]) -> Self {
        Self {
            rows,
            seen: Vec::new(),
        }
    }

    fn report(&mut self, program: &HirProgram, errors: &mut Vec<SemanticError>) {
        let rows = self.rows;
        for row in rows {
            let first = self
                .seen
                .iter()
                .find(|(receiver, method, _)| *receiver == &row.receiver && *method == row.method)
                .map(|(_, _, trait_id)| *trait_id);
            let Some(first) = first else {
                self.seen.push((&row.receiver, &row.method, row.trait_id));
                continue;
            };
            if first != row.trait_id {
                errors.push(SemanticError::impl_method_ambiguous(
                    &crate::pretty::pretty_type(&program.types, &row.receiver),
                    &row.method,
                    program.type_def(first).name(),
                    program.type_def(row.trait_id).name(),
                    program.function(row.function).span,
                ));
            }
        }
    }
}
