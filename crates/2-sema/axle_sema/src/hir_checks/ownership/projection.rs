//! A field projection spelled as the source wrote it — `self.store`,
//! `m.inner.buf` — for the ownership diagnostics that name one.
//!
//! The field expression carries an index into its class's field list, not a
//! name, so the name is read back from the type table. The root is the
//! caller's to name: `borrow_escape` names a tracked borrow, `receiver_move`
//! names the receiver, and a projection off any other root is not theirs.

use axle_hir::{HirExpr, HirFieldExpr, HirProgram, PlaceRef};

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
            Some(format!("{receiver}.{}", field_name(program, f)?))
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

/// The field's declared name, or `None` for an index its class does not
/// declare — no path is better than an invented one in a diagnostic.
fn field_name<'p>(program: &'p HirProgram, f: &HirFieldExpr) -> Option<&'p str> {
    program
        .type_def(f.origin)
        .declared_fields()
        .get(f.index as usize)
        .map(|field| field.name.as_str())
}
