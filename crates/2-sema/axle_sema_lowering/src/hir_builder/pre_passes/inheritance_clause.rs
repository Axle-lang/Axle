//! Pass 2.7 — every class's and exception's `: Base, Trait` clause, resolved
//! before any body lowers.
//!
//! Pass 3 lowers each class's members right after installing its definition,
//! so a body checks a coercion against whatever the type table holds at that
//! moment. A class declared further down is still a reservation there, with no
//! base and no traits: `Shared<Sum>` handed to a `Shared<Kern>` parameter, or a
//! `Der` handed to a `Base`, was refused when `Sum` or `Der` came later in the
//! file. Declaration order must not decide what a program means.
//!
//! This pass resolves each clause once, writes `base` and `traits` onto the
//! reserved slot, records each trait edge's arguments, and leaves the result in
//! [`SignatureTable::inheritance`](crate::hir_builder::tables::SignatureTable)
//! for the declaration's own lowering to take, so nothing is resolved twice.
//!
//! Entry: every class id registered (`preregister_ids`), the inheritance graph
//! validated (`check_inheritance`). Exit: every reachable class and exception
//! slot carries its supertypes.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_ast::declaration::{ClassDecl, Declaration, ExceptionDecl, HasGenericParams};
use axle_hir::program::ClauseInstalled;

use crate::hir_builder::ctx::{GenericOwner, LowerCtx};
use crate::hir_builder::declaration_visitor::DeclarationVisitor;
use crate::hir_builder::tables::InheritanceClause;
use crate::hir_builder::type_def::{self, lower_class_inheritance};
use crate::SemanticError;

pub(super) struct InheritanceClauseVisitor;

impl DeclarationVisitor for InheritanceClauseVisitor {
    fn on_class(&mut self, ctx: &mut LowerCtx, _decl: &Declaration, c: &ClassDecl, span: Span) {
        // `None` for a declaration pass 1 refused: the name resolves to the
        // library's class, whose clause is not this declaration's.
        let Some(id) = ctx.naming.ids.declared_type(&c.name) else {
            return;
        };
        // The scopes pass 3 lowers the clause in: `class Box<T> : Iterator<T>`
        // records `TypeParam(0)` as the edge's argument.
        let type_params = c.generic_param_names();
        let clause = ctx.with_type_param_scope(&type_params, |ctx| {
            ctx.with_template_in_progress(GenericOwner::Class(id), |ctx| {
                lower_class_inheritance(ctx, id, type_def::class_body(c), span)
            })
        });
        install(ctx, id, &c.name, clause, span);
    }

    fn on_exception(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &Declaration,
        e: &ExceptionDecl,
        span: Span,
    ) {
        let Some(id) = ctx.naming.ids.declared_type(&e.name) else {
            return;
        };
        // An exception declares no type parameters, so its clause is lowered in
        // the enclosing scope as it stands.
        let clause = lower_class_inheritance(ctx, id, type_def::exception_body(e), span);
        install(ctx, id, &e.name, clause, span);
    }
}

/// Install `clause` as the reserved type's inheritance and record it for the
/// later passes that read the signatures.
///
/// A slot that is not a class or exception reservation refuses the clause, and
/// the signature table is left without it so the two tables never disagree.
fn install(ctx: &mut LowerCtx, id: TypeId, name: &str, clause: InheritanceClause, span: Span) {
    let installed = ctx
        .program
        .set_reserved_inheritance(id, clause.base, clause.traits.clone());
    match installed {
        ClauseInstalled::Yes => {
            ctx.naming.sigs.inheritance.insert(id, clause);
        }
        ClauseInstalled::No => {
            ctx.err(SemanticError::inheritance_clause_refused(name, span));
        }
    }
}
