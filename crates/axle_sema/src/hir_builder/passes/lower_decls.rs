//! Pass 3 — `LowerDeclarationsVisitor`.
//!
//! Walks each top-level declaration, lowers its body to HIR, and
//! overwrites the placeholder slot reserved by Pass 1
//! (`RegisterVisitor::take_fn` / `take_type`). Function bodies land
//! via `program.set_function`; resolved type definitions overwrite
//! their reserved slot via `program.set_type`.
//!
//! Class bodies dispatch each member to the correct convertor:
//! `convert` for free fns, `convert_method` / `convert_constructor` /
//! `convert_destructor` for the class-bound forms. `impl` blocks
//! mix the two — bound methods route through `convert_method` when
//! the target type is known, fall back to free conversion
//! otherwise.

use crate::error::msg::internal::pre_pass_label;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::declaration_visitor;
use crate::hir_builder::{function, type_def};
use axle_ast::declaration::ClassMember;
use axle_diagnostics::Span;
use axle_hir::naming;

pub(super) struct LowerDeclarationsVisitor;

impl declaration_visitor::DeclarationVisitor for LowerDeclarationsVisitor {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        decl: &axle_ast::Declaration,
        f: &axle_ast::declaration::FunctionDecl,
        span: Span,
    ) {
        // Overwrite the placeholder slot reserved by `RegisterVisitor`.
        // `push_function` here would append a fresh slot past any
        // nested fns that were pushed during the body walk. A missing
        // registration is a compiler-bug, not a user-facing one, but
        // we emit it as a diagnostic and skip the body instead of
        // panicking.
        let Some(reserved) = ctx.naming.ids.lookup_function(&f.name) else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::function(&f.name),
                span,
            ));
            return;
        };
        let hf = function::convert(ctx, f, &decl.annotations, span);
        ctx.program.set_function(reserved, hf);
    }

    fn on_struct(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        s: &axle_ast::declaration::StructDecl,
        span: Span,
    ) {
        let Some(id) = ctx.naming.ids.lookup_type(&s.name) else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::struct_decl(&s.name),
                span,
            ));
            return;
        };
        let def = type_def::struct_def(ctx, id, s, span);
        ctx.program.set_type(id, def);
    }

    fn on_class(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        c: &axle_ast::declaration::ClassDecl,
        span: Span,
    ) {
        let Some(id) = ctx.naming.ids.lookup_type(&c.name) else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::class(&c.name),
                span,
            ));
            return;
        };
        // Push the class's type-parameter scope before lowering
        // any member: field types, method sigs, ctor params,
        // method bodies. Without this, `T` inside `class Box<T>`
        // would silently resolve to `Unit` (stdlib-mode fallback)
        // or `E0014` (user-mode), silently breaking generic
        // typechecking.
        let type_params: Vec<String> = c.generic_params.iter().map(|p| p.name.clone()).collect();
        ctx.with_type_param_scope(&type_params, |ctx| {
            let def = type_def::class_def(ctx, id, c, span);
            ctx.program.set_type(id, def);
            lower_class_members(ctx, c, id, span);
        });
    }

    fn on_interface(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        i: &axle_ast::declaration::InterfaceDecl,
        span: Span,
    ) {
        let Some(id) = ctx.naming.ids.lookup_type(&i.name) else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::interface(&i.name),
                span,
            ));
            return;
        };
        let def = type_def::interface_def(ctx, i, span);
        ctx.program.set_type(id, def);
    }

    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        e: &axle_ast::declaration::EnumDecl,
        span: Span,
    ) {
        let Some(id) = ctx.naming.ids.lookup_type(&e.name) else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::enum_decl(&e.name),
                span,
            ));
            return;
        };
        let def = type_def::enum_def(ctx, e, span);
        ctx.program.set_type(id, def);
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        a: &axle_ast::declaration::TypeAliasDecl,
        span: Span,
    ) {
        let Some(id) = ctx.naming.ids.lookup_type(&a.name) else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::type_alias(&a.name),
                span,
            ));
            return;
        };
        let def = type_def::alias_def(ctx, a, span);
        ctx.program.set_type(id, def);
    }

    fn on_impl_block(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        b: &axle_ast::declaration::ImplBlockDecl,
        span: Span,
    ) {
        // Diagnose an unknown impl target type once, then lower the
        // bodies as free fns to keep collecting downstream errors, and
        // skip the method-table extension below (no class to attach
        // to). The explicit `undefined_type` diagnostic names the
        // missing type; without it the lookup miss would lower the impl
        // methods as free fns and surface a misleading E0002 at every
        // call site instead.
        let class_type_id = ctx.naming.ids.lookup_type(&b.type_name);
        if class_type_id.is_none() {
            ctx.err(SemanticError::undefined_type(&b.type_name, span));
        }
        for m in &b.methods {
            let key = naming::qualify(&b.type_name, &m.name);
            let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
                ctx.err(SemanticError::pre_pass_missing(
                    &pre_pass_label::impl_method(&key),
                    span,
                ));
                continue;
            };
            let hf = if let Some(id) = class_type_id {
                function::convert_method(
                    ctx,
                    &function::MethodCtx {
                        class_name: &b.type_name,
                        class_type_id: id,
                    },
                    m,
                    span,
                )
            } else {
                function::convert(ctx, m, &[], span)
            };
            ctx.program.set_function(reserved, hf);
        }
        // `method_tables` is populated up-front by
        // `preregister_ids::on_class`, with one `MethodEntry` per
        // declared overload — the only place that sees each
        // overload's distinct `FunctionId` before the IdTable
        // collapses same-name methods onto a single entry.
        // Re-populating here would round-trip through
        // `lookup_function` (last-write-wins) and double every
        // entry with the wrong fid.
        let _ = class_type_id;
    }
}

/// Lower each member of a class body into its reserved function slot.
///
/// Methods resolve their `FunctionId` positionally against the
/// declaration-order table populated by `preregister_ids`, since the
/// IdTable's `lookup_function(class::name)` only sees the last-inserted
/// overload — relying on it would write every overload's body to the
/// same slot. Constructors / destructors have a single name, so they
/// resolve through the IdTable directly. Fields carry no body.
fn lower_class_members(
    ctx: &mut LowerCtx,
    c: &axle_ast::declaration::ClassDecl,
    id: axle_hir::TypeId,
    span: Span,
) {
    let method_fids: Vec<axle_hir::FunctionId> = ctx
        .naming
        .sigs
        .class_method_decl_fids
        .get(&id)
        .cloned()
        .unwrap_or_default();
    let mut method_pos: usize = 0;
    for m in &c.members {
        match m {
            ClassMember::Method(fd) => {
                lower_method(ctx, c, id, &method_fids, &mut method_pos, fd, span);
            }
            ClassMember::Constructor(ctor) => lower_constructor(ctx, &c.name, ctor, span),
            ClassMember::Destructor(body) => lower_destructor(ctx, &c.name, body, span),
            ClassMember::Field(_) => {}
        }
    }
}

/// Lower one class method into the `FunctionId` reserved for its
/// declaration position. `method_pos` advances on every method member
/// (including the unresolved case) so it stays in lock-step with the
/// declaration-order `method_fids` table.
fn lower_method(
    ctx: &mut LowerCtx,
    c: &axle_ast::declaration::ClassDecl,
    id: axle_hir::TypeId,
    method_fids: &[axle_hir::FunctionId],
    method_pos: &mut usize,
    fd: &axle_ast::declaration::FunctionDecl,
    span: Span,
) {
    let reserved = method_fids.get(*method_pos).copied();
    *method_pos += 1;
    let Some(reserved) = reserved else {
        let key = naming::qualify(&c.name, &fd.name);
        ctx.err(SemanticError::pre_pass_missing(
            &pre_pass_label::method(&key),
            span,
        ));
        return;
    };
    let hf = function::convert_method(
        ctx,
        &function::MethodCtx {
            class_name: &c.name,
            class_type_id: id,
        },
        fd,
        span,
    );
    ctx.program.set_function(reserved, hf);
}

/// Lower a class constructor into its reserved slot, resolved through
/// the IdTable by its single canonical name (`naming::ctor_of`).
fn lower_constructor(
    ctx: &mut LowerCtx,
    class_name: &str,
    ctor: &axle_ast::declaration::ConstructorDecl,
    span: Span,
) {
    let key = naming::ctor_of(class_name);
    let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
        ctx.err(SemanticError::pre_pass_missing(
            &pre_pass_label::constructor(&key),
            span,
        ));
        return;
    };
    let hf = function::convert_constructor(ctx, class_name, ctor, span);
    ctx.program.set_function(reserved, hf);
}

/// Lower a class destructor into its reserved slot, resolved through the
/// IdTable by its single canonical name (`naming::dtor_of`).
fn lower_destructor(
    ctx: &mut LowerCtx,
    class_name: &str,
    body: &axle_ast::statement::Block,
    span: Span,
) {
    let key = naming::dtor_of(class_name);
    let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
        ctx.err(SemanticError::pre_pass_missing(
            &pre_pass_label::destructor(&key),
            span,
        ));
        return;
    };
    let hf = function::convert_destructor(ctx, class_name, body, span);
    ctx.program.set_function(reserved, hf);
}
