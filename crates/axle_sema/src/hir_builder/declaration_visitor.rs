//! Trait + generic walker shared by `preregister_ids` and
//! `lower_declarations`.
//!
//! The walker applies the `decl.id.is_synthetic()` filter (synthetic
//! class-method decls must be skipped because HIR lowers class
//! methods directly from `ClassMember::Method`) and dispatches each
//! `DeclarationKind` variant to the matching method. Adding a new
//! variant fails to compile until every visitor picks it up.

use super::ctx::LowerCtx;
use axle_ast::declaration::{
    ClassDecl, EnumDecl, FunctionDecl, InterfaceDecl, StructDecl, TypeAliasDecl, UseDecl,
    VariableDecl,
};
use axle_ast::{Declaration, DeclarationKind, Program};
use axle_diagnostics::Span;

/// Visitor interface consumed by [`walk_declarations`]. Each method
/// handles one `DeclarationKind` variant; defaults are no-ops so a
/// visitor that only cares about functions can leave the rest alone.
pub(super) trait DeclarationVisitor {
    fn on_function(
        &mut self,
        _ctx: &mut LowerCtx,
        _decl: &Declaration,
        _f: &FunctionDecl,
        _span: Span,
    ) {
    }
    fn on_struct(
        &mut self,
        _ctx: &mut LowerCtx,
        _decl: &Declaration,
        _s: &StructDecl,
        _span: Span,
    ) {
    }
    fn on_class(&mut self, _ctx: &mut LowerCtx, _decl: &Declaration, _c: &ClassDecl, _span: Span) {}
    fn on_interface(
        &mut self,
        _ctx: &mut LowerCtx,
        _decl: &Declaration,
        _i: &InterfaceDecl,
        _span: Span,
    ) {
    }
    fn on_enum(&mut self, _ctx: &mut LowerCtx, _decl: &Declaration, _e: &EnumDecl, _span: Span) {}
    fn on_type_alias(
        &mut self,
        _ctx: &mut LowerCtx,
        _decl: &Declaration,
        _a: &TypeAliasDecl,
        _span: Span,
    ) {
    }
    fn on_use(&mut self, _ctx: &mut LowerCtx, _decl: &Declaration, _u: &UseDecl, _span: Span) {}
    fn on_variable(
        &mut self,
        _ctx: &mut LowerCtx,
        _decl: &Declaration,
        _v: &VariableDecl,
        _span: Span,
    ) {
    }
}

/// Iterate `ast.declarations` with the synthetic-decl filter applied —
/// the single selection criterion shared by [`walk_declarations`] and
/// the free synthesis / export passes (`synthesize_user_class_bases`,
/// `collect_referenced_types`, `record_exports`). Centralising it means
/// a re-introduced synthetic-decl mechanism cannot have one pass skip a
/// decl the others still process (re-exporting a class method as a
/// top-level function, or re-triggering a materialisation).
pub(super) fn non_synthetic_declarations(ast: &Program) -> impl Iterator<Item = &Declaration> {
    ast.declarations
        .iter()
        .filter(|decl| !decl.id.is_synthetic())
}

/// Walk `ast.declarations`, skipping synthetic class-member decls
/// (they are re-injected siblings of their parent class and lowering
/// them again would double-register the member), and dispatch each
/// to the appropriate `DeclarationVisitor` method.
pub(super) fn walk_declarations<V: DeclarationVisitor>(
    ctx: &mut LowerCtx,
    ast: &Program,
    visitor: &mut V,
) {
    for decl in non_synthetic_declarations(ast) {
        match &decl.kind {
            DeclarationKind::Function(f) => visitor.on_function(ctx, decl, f, decl.span),
            DeclarationKind::Struct(s) => visitor.on_struct(ctx, decl, s, decl.span),
            DeclarationKind::Class(c) => visitor.on_class(ctx, decl, c, decl.span),
            DeclarationKind::Interface(i) => visitor.on_interface(ctx, decl, i, decl.span),
            DeclarationKind::Enum(e) => visitor.on_enum(ctx, decl, e, decl.span),
            DeclarationKind::TypeAlias(a) => visitor.on_type_alias(ctx, decl, a, decl.span),
            DeclarationKind::Variable(v) => visitor.on_variable(ctx, decl, v, decl.span),
            DeclarationKind::Use(u) => visitor.on_use(ctx, decl, u, decl.span),
        }
    }
}
