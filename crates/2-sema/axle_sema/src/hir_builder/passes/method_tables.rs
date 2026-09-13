//! Pass 2.6 — order-independent method tables.
//!
//! Pass 3 (`lower_declarations`) records a class's method table while lowering
//! that class, immediately before its own bodies. A call written *above* the
//! declaration it names therefore resolved against a table that did not exist
//! yet, and `resolve_method`'s `None` reached the user as
//! `E0015 Method \`m\` not found on type \`C\`` — a diagnostic that names the
//! type it just resolved and denies the method beside it. It struck any use
//! site above any declaration: a static body, an instance body, a free
//! function; a static callee or an instance one.
//!
//! This pass installs every user class's table before any body lowers, so
//! resolution is a question about the program rather than about the reading
//! order. `class_def` still rebuilds and overwrites the same entries from the
//! same walk ([`crate::hir_builder::type_def::class_methods`]) — the copy this
//! pass installs only guarantees availability, exactly as
//! [`super::field_layouts`] does for inherited fields.
//!
//! The walk runs [`Diagnostics::Silent`] here: it covers the same members on
//! the same spans as pass 3, which owns those diagnostics.

use axle_ast::declaration::DeclarationKind;
use axle_ast::Program;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::type_def::{class_methods, Diagnostics};

/// Install the method table of every user class declared in `ast`.
pub(in crate::hir_builder) fn preregister_method_tables(ctx: &mut LowerCtx, ast: &Program) {
    // Collected before the loop: `class_methods` takes `&mut ctx`, and the
    // declarations are borrowed from `ast`, which it does not touch.
    let classes: Vec<_> = ast
        .declarations
        .iter()
        .filter_map(|d| match &d.kind {
            DeclarationKind::Class(c) => ctx
                .naming
                .ids
                .lookup_type(&c.name)
                .map(|id| (id, c, d.span)),
            _ => None,
        })
        .collect();

    for (id, decl, span) in classes {
        let methods = class_methods(ctx, decl, span, Diagnostics::Silent);
        ctx.naming
            .sigs
            .method_tables
            .insert(id, methods.method_table);
    }
}
