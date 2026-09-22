//! Which fields the rule speaks about, and how they are named in the message.
//!
//! One answer, read by both halves — the per-constructor walk and the
//! no-constructor rule — so a field cannot be required of a constructor and
//! optional of a class that has none.

use axle_diagnostics::Span;
use axle_hir::{HirProgram, HirTypeDef, TypeId};

use crate::hir_checks::zero_init_owner::zero_init_is_a_dangling_owner;
use crate::pretty;

/// One field the constructor must assign: its layout index, name, and a
/// rendered type (for the diagnostic).
pub(super) struct RequiredField {
    pub(super) index: u32,
    pub(super) name: String,
    pub(super) ty: String,
    /// The field's own declaration. The no-constructor rule reports there —
    /// the line the author must change is the declaration, not a constructor
    /// that does not exist.
    pub(super) span: Span,
}

/// The non-nullable heap fields of `class` — the ones whose null value is a
/// type violation that segfaults on teardown. A class with a base is skipped
/// (see the module doc).
pub(super) fn required_fields(program: &HirProgram, class: TypeId) -> Vec<RequiredField> {
    let Some((_, def)) = program.types.get(class.0 as usize) else {
        return Vec::new();
    };
    let (fields, base) = match def {
        HirTypeDef::Class { fields, base, .. } | HirTypeDef::Exception { fields, base, .. } => {
            (fields, base.is_some())
        }
        HirTypeDef::Struct { fields, .. } => (fields, false),
        _ => return Vec::new(),
    };
    if base {
        return Vec::new();
    }
    fields
        .iter()
        .enumerate()
        .filter(|(_, f)| zero_init_is_a_dangling_owner(&f.ty))
        .map(|(i, f)| RequiredField {
            index: i as u32,
            name: f.name.clone(),
            ty: pretty::pretty_type(&program.types, &f.ty),
            span: f.span,
        })
        .collect()
}

pub(super) fn class_name(program: &HirProgram, class: TypeId) -> String {
    match program.types.get(class.0 as usize).map(|(_, def)| def) {
        Some(
            HirTypeDef::Class { name, .. }
            | HirTypeDef::Exception { name, .. }
            | HirTypeDef::Struct { name, .. },
        ) => name.clone(),
        _ => String::new(),
    }
}
