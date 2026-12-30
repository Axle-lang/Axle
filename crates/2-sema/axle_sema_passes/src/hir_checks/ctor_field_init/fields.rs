//! Which fields the rule speaks about, and how they are named in the message.
//!
//! One answer, read by both halves — the per-constructor walk and the
//! no-constructor rule — so a field cannot be required of a constructor and
//! optional of a class that has none.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::pretty;
use axle_hir::program::{FieldPath, HirField, HirProgram, HirTypeDef};

/// One place the constructor must assign: a field, or a field of the struct one
/// holds. Its name and type are the ones the diagnostic shows.
pub(super) struct RequiredField {
    /// Where the place sits in the object.
    pub(super) path: FieldPath,
    /// The path as the author writes it after `self.`.
    pub(super) name: String,
    pub(super) ty: String,
    /// The field's own declaration. The no-constructor rule reports there —
    /// the line the author must change is the declaration, not a constructor
    /// that does not exist.
    pub(super) span: Span,
}

/// The places of `class` a zeroed object leaves null against their type
/// ([`HirProgram::null_places_when_zeroed`]). A class with a base is skipped
/// (see the module doc).
pub(super) fn required_fields(program: &HirProgram, class: TypeId) -> Vec<RequiredField> {
    let Some(def) = program.try_type_def(class) else {
        return Vec::new();
    };
    let (fields, base) = match def {
        HirTypeDef::Class { fields, base, .. } | HirTypeDef::Exception { fields, base, .. } => {
            (fields, base.is_some())
        }
        HirTypeDef::Struct { fields, .. } => (fields, false),
        HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
            return Vec::new()
        }
    };
    if base {
        return Vec::new();
    }
    FieldIndex::numbered(fields)
        .flat_map(|(index, field)| required_inside(program, index, field))
        .collect()
}

/// The places a constructor owes inside `field`, declared at `index`: the field
/// itself, or the parts of the struct it holds.
fn required_inside(
    program: &HirProgram,
    index: FieldIndex,
    field: &HirField,
) -> Vec<RequiredField> {
    program
        .null_places_when_zeroed(&field.ty)
        .into_iter()
        .map(|inner| {
            let place = innermost_field(program, field, &inner);
            RequiredField {
                name: place.name,
                ty: pretty::pretty_type(&program.types, &place.field.ty),
                path: inner.inside_field(index),
                span: field.span,
            }
        })
        .collect()
}

/// A field reached through the structs that hold it.
struct ReachedField<'a> {
    /// Every name on the way, joined as a read spells them.
    name: String,
    field: &'a HirField,
}

/// The field `inner` leads to from `field`, whose type is a struct at each step.
fn innermost_field<'a>(
    program: &'a HirProgram,
    field: &'a HirField,
    inner: &FieldPath,
) -> ReachedField<'a> {
    let start = ReachedField {
        name: field.name.clone(),
        field,
    };
    inner.steps.iter().fold(start, |reached, index| {
        let HirType::User(holder) = reached.field.ty else {
            return reached;
        };
        match program
            .type_def(holder)
            .declared_fields()
            .get(index.index())
        {
            Some(next) => ReachedField {
                name: format!("{}.{}", reached.name, next.name),
                field: next,
            },
            None => reached,
        }
    })
}

/// The layout indices of the fields `class` **inherits** from its base.
///
/// A layout is flattened — the base's fields come first — so the inherited
/// slots are the leading `base.fields.len()` of the derived one. They are what
/// a derived constructor has to have written when it completes, by a
/// `super(...)` or by a store of its own; see `completes` in
/// [`super::facts::CtorFieldInit`]'s `AssignmentFacts` implementation.
pub(super) fn inherited_field_indices(program: &HirProgram, class: TypeId) -> Vec<FieldIndex> {
    let base = program.class_base(class);
    let Some(base) = base else {
        return Vec::new();
    };
    match program.try_type_def(base) {
        Some(HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. }) => {
            FieldIndex::first(fields.len()).collect()
        }
        Some(
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. },
        )
        | None => Vec::new(),
    }
}
