//! Declarations that appear as a statement of a function body.
//!
//! Entry: a `StatementKind::Declaration`. Exit: a nested `fn` becomes a fresh
//! top-level function plus a `NestedItem(Function)` marker; every other
//! declaration is refused with E0705 at the statement's span and leaves the
//! `Error` placeholder, so the enclosing block can still be walked and report
//! its own faults.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::{Declaration, DeclarationKind, FunctionDecl};
use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirStmt, HirStmtKind, NestedItemRef};

use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, LowerFnCtx};
use crate::hir_builder::function;
use crate::hir_builder::pre_passes::reject_reserved_fn_name;

/// Lower one declaration found in statement position.
pub(super) fn lower(ctx: &mut LowerCtx, decl: &Declaration, span: Span) -> HirStmt {
    let error = match &decl.kind {
        DeclarationKind::Function(f) => return lower_function(ctx, f, span),
        DeclarationKind::Class(_) => SemanticError::nested_type_not_implemented("class", span),
        DeclarationKind::Exception(_) => {
            SemanticError::nested_type_not_implemented("exception", span)
        }
        DeclarationKind::Struct(_) => SemanticError::nested_type_not_implemented("struct", span),
        DeclarationKind::Enum(_) => SemanticError::nested_type_not_implemented("enum", span),
        DeclarationKind::Trait(_) => SemanticError::nested_type_not_implemented("trait", span),
        DeclarationKind::Impl(_) => {
            SemanticError::declaration_not_allowed_here("`impl` block", span)
        }
        DeclarationKind::TypeAlias(_) => {
            SemanticError::nested_type_not_implemented("type alias", span)
        }
        DeclarationKind::Variable(_) => {
            SemanticError::declaration_not_allowed_here("variable declaration", span)
        }
        DeclarationKind::Use(_) => SemanticError::declaration_not_allowed_here("`use`", span),
    };
    refuse(ctx, error, span)
}

/// Report `error` and stand in for the refused statement with an `Error`
/// expression, which stops the pipeline before codegen can meet it.
pub(super) fn refuse(ctx: &mut LowerCtx, error: SemanticError, span: Span) -> HirStmt {
    ctx.err(error);
    let placeholder = HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
    HirStmt::new(HirStmtKind::Expression(placeholder), span)
}

/// Lower a nested `fn` to a top-level function registered by name.
///
/// The parent's scope, locals and id counters are parked by the
/// [`LowerFnCtx`] guard while the nested body is built in a fresh context, then
/// restored when the guard drops. The body sees none of the parent's locals; a
/// bare reference to one is E0002.
///
/// `insert_function` is last-wins: a nested `fn` sharing a name with a
/// top-level one takes over bare-name resolution of that name for the crate.
/// Function symbols are not lexically scoped, so the collision is accepted
/// rather than diagnosed.
fn lower_function(ctx: &mut LowerCtx, fdecl: &FunctionDecl, span: Span) -> HirStmt {
    reject_reserved_fn_name(ctx, &fdecl.name, span);
    let mut nested = LowerFnCtx::new(ctx);
    let function = function::convert(&mut nested, fdecl, &[], span);
    let fid = nested.program.push_function(function);
    nested.naming.ids.insert_function(fdecl.name.clone(), fid);
    drop(nested);
    HirStmt::new(HirStmtKind::NestedItem(NestedItemRef::Function(fid)), span)
}
