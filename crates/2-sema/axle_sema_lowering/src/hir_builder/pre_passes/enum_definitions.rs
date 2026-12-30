//! Pass 2.8 — every enum's definition, laid down before any body lowers.
//!
//! A body reads an enum's contents where it names a variant: to build one, to
//! match one, to say that no such variant exists. An enum declared further down
//! would still be an empty reservation there, so the program would be refused or a
//! misspelt variant accepted, depending on the order of the declarations.
//!
//! An enum has no inherited layout and no body to infer from: its variants, their
//! payload types and its tags are all read off the declaration. So the whole
//! definition is written here, once, and pass 3 is left with its methods.
//!
//! Entry: every type id registered (`preregister_ids`) and every class's supertypes
//! known (`preregister_inheritance`), which a generic payload type is checked
//! against. Exit: no enum of the unit is a reservation.

use axle_diagnostics::Span;

use axle_ast::declaration::{Declaration, EnumDecl};
use axle_hir::program::DeclaredKind;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::declaration_visitor::DeclarationVisitor;
use crate::hir_builder::type_def;

pub(super) struct EnumDefinitionVisitor;

impl DeclarationVisitor for EnumDefinitionVisitor {
    fn on_enum(&mut self, ctx: &mut LowerCtx, _decl: &Declaration, e: &EnumDecl, span: Span) {
        let Some(id) = ctx.declared_type_id(&e.name, DeclaredKind::Enum, span) else {
            return;
        };
        let def = type_def::enum_def(ctx, id, e, span);
        ctx.program.set_type(id, def);
        ctx.stamp_type_declared_here(id);
    }
}
