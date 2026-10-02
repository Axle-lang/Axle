//! A field projection spelled as the source wrote it — `self.store`,
//! `m.inner.buf` — for the ownership diagnostics that name one.
//!
//! The field expression carries an index into its class's field list, not a
//! name, so the name is read back from the type table. The root is the
//! caller's to name: `borrow_escape` names a tracked borrow, `receiver_move`
//! names the receiver, and a projection off any other root is not theirs.

use axle_hir::{HirExpr, HirProgram, PlaceRef, TypeId};

/// The path of `expr` when it is a field projection whose root `root_name`
/// names: every field of the chain, dotted after the root. `None` when `expr`
/// is not a field projection, or its root is not one `root_name` names.
pub(super) fn field_path(
    program: &HirProgram,
    expr: &HirExpr,
    root_name: &dyn Fn(PlaceRef<'_>) -> Option<String>,
) -> Option<String> {
    match expr.as_place()? {
        PlaceRef::Field(f) | PlaceRef::SafeField(f) => {
            let receiver = match f.receiver.as_place()? {
                PlaceRef::Field(_) | PlaceRef::SafeField(_) => {
                    field_path(program, &f.receiver, root_name)?
                }
                root => root_name(root)?,
            };
            Some(format!(
                "{receiver}.{}",
                declared_field_name(program, f.origin, f.index)?
            ))
        }
        PlaceRef::Local(_)
        | PlaceRef::Param(_)
        | PlaceRef::Global(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::Index(_)
        | PlaceRef::TupleAccess { .. } => None,
    }
}

/// The name `owner` declares for the field at `index` — the field expression
/// carries the index, the type table holds the name.
///
/// `None` for an index the type does not declare: no path is better than an
/// invented one in a diagnostic, and a caller that must name the field anyway
/// has a fallback label for exactly that case.
pub(super) fn declared_field_name(program: &HirProgram, owner: TypeId, index: u32) -> Option<&str> {
    program
        .type_def(owner)
        .declared_fields()
        .get(index as usize)
        .map(|field| field.name.as_str())
}
