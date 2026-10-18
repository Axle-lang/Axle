//! Install every type's method table before any body is lowered.
//!
//! A call written **above** the declaration it names would otherwise find no
//! table and be refused: `E0015 Method `m` not found on type `C`` for a class,
//! whose signature the pre-pass had recorded but whose table appeared only
//! while the class itself was lowered. The three bodies that declare methods —
//! a class or exception, a struct, an enum — share one job here; each is asked
//! through the builder its own lowering uses, so the table a call resolves
//! against and the one pass 3 installs cannot differ.

use axle_ast::declaration::DeclarationKind;
use axle_ast::Program;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::type_def::{
    build_enum_method_table, build_struct_method_table, class_methods, Diagnostics,
};

/// Install the method table of every user type in `ast` that declares methods.
pub(in crate::hir_builder) fn preregister_method_tables(ctx: &mut LowerCtx, ast: &Program) {
    for decl in &ast.declarations {
        // Each body that declares methods is asked through the builder its own
        // lowering uses, so the table a call resolves against and the one pass 3
        // installs cannot differ. Every builder keys its entries on the type's
        // id, so that is resolved first.
        let entry = match &decl.kind {
            DeclarationKind::Struct(s) => ctx
                .naming
                .ids
                .declared_type(&s.name)
                .map(|id| (id, build_struct_method_table(ctx, id, s).1)),
            DeclarationKind::Enum(e) => ctx
                .naming
                .ids
                .declared_type(&e.name)
                .map(|id| (id, build_enum_method_table(ctx, id, e).1)),
            // A class and an exception share the body grammar, so both are read
            // through the one `ClassBody` view.
            _ => decl.class_body().and_then(|body| {
                let id = ctx.naming.ids.declared_type(body.name)?;
                let table = class_methods(ctx, body, decl.span, Diagnostics::Silent).method_table;
                Some((id, table))
            }),
        };
        if let Some((id, table)) = entry {
            ctx.naming.sigs.method_tables.insert(id, table);
        }
    }
}
