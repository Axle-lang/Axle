//! Trait + generic walker shared by `preregister_ids` and
//! `lower_declarations`. Audit v5 Phase I / §16 R-08.
//!
//! Both passes used to open-code the same `match &decl.kind { … }`
//! cascade plus the `decl.id.is_synthetic()` filter (synthetic
//! class-method decls must be skipped because HIR lowers class
//! methods directly from `ClassMember::Method`). Factoring the
//! dispatch into [`walk_declarations`] gives one place where adding
//! a new `DeclarationKind` variant fails to compile until every
//! visitor picks it up — no more silently-ignored declarations in
//! one of the two passes.
//!
//! Each pass implements [`DeclarationVisitor`]; the shared walker
//! runs the loop and routes each decl to the matching method.

use super::ctx::SemaCtx;
use axle_ast::declaration::{
    ClassDecl, EnumDecl, FunctionDecl, ImplBlockDecl, ImportDecl, InterfaceDecl, StructDecl,
    TypeAliasDecl, VariableDecl,
};
use axle_ast::{Declaration, DeclarationKind, Program};
use axle_common::Span;

/// Visitor interface consumed by [`walk_declarations`]. Each method
/// handles one `DeclarationKind` variant; defaults are no-ops so a
/// visitor that only cares about functions can leave the rest alone.
pub(super) trait DeclarationVisitor {
    fn on_function(&mut self, _ctx: &mut SemaCtx, _decl: &Declaration, _f: &FunctionDecl, _span: Span) {}
    fn on_struct(&mut self, _ctx: &mut SemaCtx, _decl: &Declaration, _s: &StructDecl, _span: Span) {}
    fn on_class(&mut self, _ctx: &mut SemaCtx, _decl: &Declaration, _c: &ClassDecl, _span: Span) {}
    fn on_interface(
        &mut self,
        _ctx: &mut SemaCtx,
        _decl: &Declaration,
        _i: &InterfaceDecl,
        _span: Span,
    ) {
    }
    fn on_enum(&mut self, _ctx: &mut SemaCtx, _decl: &Declaration, _e: &EnumDecl, _span: Span) {}
    fn on_type_alias(
        &mut self,
        _ctx: &mut SemaCtx,
        _decl: &Declaration,
        _a: &TypeAliasDecl,
        _span: Span,
    ) {
    }
    fn on_impl_block(
        &mut self,
        _ctx: &mut SemaCtx,
        _decl: &Declaration,
        _b: &ImplBlockDecl,
        _span: Span,
    ) {
    }
    fn on_import(&mut self, _ctx: &mut SemaCtx, _decl: &Declaration, _i: &ImportDecl, _span: Span) {
    }
    fn on_variable(
        &mut self,
        _ctx: &mut SemaCtx,
        _decl: &Declaration,
        _v: &VariableDecl,
        _span: Span,
    ) {
    }
}

/// Walk `ast.declarations`, skipping synthetic class-method decls
/// (legacy `synthesize_class_members` re-injection), and dispatch
/// each to the appropriate `DeclarationVisitor` method.
pub(super) fn walk_declarations<V: DeclarationVisitor>(
    ctx: &mut SemaCtx,
    ast: &Program,
    visitor: &mut V,
) {
    for decl in &ast.declarations {
        if decl.id.is_synthetic() {
            continue;
        }
        match &decl.kind {
            DeclarationKind::Function(f) => visitor.on_function(ctx, decl, f, decl.span),
            DeclarationKind::Struct(s) => visitor.on_struct(ctx, decl, s, decl.span),
            DeclarationKind::Class(c) => visitor.on_class(ctx, decl, c, decl.span),
            DeclarationKind::Interface(i) => visitor.on_interface(ctx, decl, i, decl.span),
            DeclarationKind::Enum(e) => visitor.on_enum(ctx, decl, e, decl.span),
            DeclarationKind::TypeAlias(a) => visitor.on_type_alias(ctx, decl, a, decl.span),
            DeclarationKind::ImplBlock(b) => visitor.on_impl_block(ctx, decl, b, decl.span),
            DeclarationKind::Import(i) => visitor.on_import(ctx, decl, i, decl.span),
            DeclarationKind::Variable(v) => visitor.on_variable(ctx, decl, v, decl.span),
            // Exported names don't introduce new ids at HIR level.
            DeclarationKind::ExportList(_) => {}
            // `use` is parsed but not yet consumed by sema — the
            // migration stays behind the legacy `import` path until
            // a follow-up phase wires `on_use` into each visitor
            // (AXLE_IMPORTS_MIGRATION_ROADMAP.md Phase 3).
            DeclarationKind::Use(_) => {}
        }
    }
}
