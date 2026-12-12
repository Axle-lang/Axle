//! A trait that redeclares a method of a trait it extends keeps its
//! signature — `E0803`.
//!
//! `trait InputStream : Closeable` may declare `close` again: the
//! redeclaration documents what `close` means for a stream (its doc comment is
//! what a hover on `stream.close()` shows) and gives the method a slot in
//! `InputStream`'s own contract. It is the same contract, so it cannot change
//! it: a different receiver, parameter, return type or `!` set would leave one
//! body answering two signatures.
//!
//! A generic trait on either side writes its signature over its own
//! parameters, which no `extends` edge binds, so the pair is not compared.

use axle_hir_core::ids::TypeId;

use axle_hir::program::collect_trait_closure;
use axle_hir::program::{HirProgram, HirTraitMethod, HirTypeDef};

use crate::error::SemanticError;

/// Refuse every redeclared trait method whose signature differs from the
/// nearest supertrait declaring it.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for &(id, ref def) in &program.types {
        let HirTypeDef::Trait {
            name,
            methods,
            type_params,
            ..
        } = def
        else {
            continue;
        };
        if !type_params.is_empty() {
            continue;
        }
        let supertraits = non_generic_supertraits(program, id);
        for method in methods {
            let declared_above = supertraits.iter().find_map(|&t| {
                program
                    .trait_method(t, &method.name)
                    .map(|inherited| (t, inherited))
            });
            let Some((first, inherited)) = declared_above else {
                continue;
            };
            if !same_signature(method, inherited) {
                errors.push(SemanticError::trait_redeclaration_changes_signature(
                    name,
                    &method.name,
                    program.type_def(first).name(),
                    method.span,
                ));
            }
        }
    }
}

/// The traits `trait_id` extends, transitively, that declare no type
/// parameter.
fn non_generic_supertraits(program: &HirProgram, trait_id: TypeId) -> Vec<TypeId> {
    let mut closure = Vec::new();
    collect_trait_closure(program, trait_id, &mut closure);
    closure
        .into_iter()
        .filter(|&t| t != trait_id)
        .filter(|&t| {
            matches!(
                program.type_def(t),
                HirTypeDef::Trait { type_params, .. } if type_params.is_empty()
            )
        })
        .collect()
}

/// Whether a redeclaration states the contract it inherits: the receiver, each
/// parameter's type and convention, the return type and the `!` set.
fn same_signature(redeclared: &HirTraitMethod, inherited: &HirTraitMethod) -> bool {
    let same_params = redeclared.params.len() == inherited.params.len()
        && redeclared
            .params
            .iter()
            .zip(&inherited.params)
            .all(|(a, b)| a.ty == b.ty && a.ownership == b.ownership);
    redeclared.receiver == inherited.receiver
        && same_params
        && redeclared.return_type == inherited.return_type
        && redeclared.throws == inherited.throws
}
