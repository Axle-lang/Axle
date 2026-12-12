//! Methods that name the trait they serve — `E0801` and `E0802`.
//!
//! A type body may write `fn Shape::v(self)`: the member answers the slot `v`
//! of `Shape` and of no other trait (`HirProgram::trait_slot_member`).
//!
//! - **E0801** — the path names no trait the type implements, or a trait whose
//!   contract declares no such method: the member would serve nothing.
//! - **E0802** — two traits the type implements both declare `v` and the type
//!   answers with one plain `fn v`: one body would silently serve two
//!   contracts that only share a name. Each is named instead.
//!
//! A trait that extends another and redeclares its method restates that
//! contract (E0803 holds the signature), and a slot a trait default fills is
//! not the type's member, so neither raises E0802.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::collect_trait_closure;
use axle_hir::program::{HirProgram, HirTypeDef};

use crate::error::SemanticError;

/// Run both checks over every class, exception, struct and enum.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (id, def) in &program.types {
        let (name, methods, traits) = match def {
            HirTypeDef::Class { name, methods, .. }
            | HirTypeDef::Exception { name, methods, .. } => {
                (name, methods, program.implemented_trait_closure(*id))
            }
            HirTypeDef::Struct { name, methods, .. } | HirTypeDef::Enum { name, methods, .. } => {
                (name, methods, program.value_type_trait_closure(*id))
            }
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => continue,
        };
        if program.is_stdlib_synthesized_class(*id) {
            continue;
        }
        check_named_traits(program, *id, name, methods, &traits, errors);
        check_shared_names(program, *id, name, &traits, errors);
    }
}

/// E0801: every `fn Path::m` names an implemented trait that declares `m`.
fn check_named_traits(
    program: &HirProgram,
    type_id: TypeId,
    type_name: &str,
    methods: &[FunctionId],
    traits: &[TypeId],
    errors: &mut Vec<SemanticError>,
) {
    for &fid in methods {
        let function = program.function(fid);
        let Some((path, method)) = program.trait_named_member(type_id, fid) else {
            continue;
        };
        let served = traits.iter().any(|&t| {
            program.path_names_trait(path, t) && program.trait_method(t, method).is_some()
        });
        if !served {
            errors.push(SemanticError::trait_qualified_member_serves_nothing(
                type_name,
                path,
                method,
                function.span,
            ));
        }
    }
}

/// E0802: a method name two implemented traits declare is answered by a
/// member that names each trait, not by one plain member.
fn check_shared_names(
    program: &HirProgram,
    type_id: TypeId,
    type_name: &str,
    traits: &[TypeId],
    errors: &mut Vec<SemanticError>,
) {
    let mut declared_by: HashMap<&str, Vec<TypeId>> = HashMap::new();
    for &t in traits {
        let HirTypeDef::Trait { methods, .. } = program.type_def(t) else {
            continue;
        };
        for m in methods {
            declared_by.entry(m.name.as_str()).or_default().push(t);
        }
    }
    let mut shared: Vec<(&str, Vec<TypeId>)> = declared_by
        .into_iter()
        .filter(|(_, owners)| owners.len() > 1)
        .collect();
    shared.sort_by(|a, b| a.0.cmp(b.0));
    for (method, owners) in shared {
        let plain = program
            .resolve_class_method_fid(type_id, method)
            .or_else(|| program.resolve_value_method_fid(type_id, method));
        let Some(plain) = plain else {
            continue;
        };
        let answered_by_plain: Vec<TypeId> = unrelated(program, &owners)
            .into_iter()
            .filter(|&t| program.trait_slot_member(type_id, t, method) == Some(plain))
            .collect();
        if let [first, second, ..] = answered_by_plain.as_slice() {
            errors.push(SemanticError::trait_shared_method_unqualified(
                type_name,
                method,
                program.type_def(*first).name(),
                program.type_def(*second).name(),
                program.function(plain).span,
            ));
        }
    }
}

/// The traits of `owners` no other one extends: `trait InputStream :
/// Closeable` redeclaring `close` restates `Closeable`'s contract rather than
/// sharing a name with it, so only `InputStream` is kept.
fn unrelated(program: &HirProgram, owners: &[TypeId]) -> Vec<TypeId> {
    owners
        .iter()
        .copied()
        .filter(|&t| {
            !owners.iter().any(|&other| {
                if other == t {
                    return false;
                }
                let mut closure = Vec::new();
                collect_trait_closure(program, other, &mut closure);
                closure.contains(&t)
            })
        })
        .collect()
}
