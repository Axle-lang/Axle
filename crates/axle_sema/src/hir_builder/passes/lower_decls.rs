//! Pass 3 — `LowerDeclarationsVisitor`.
//!
//! Walks each top-level declaration, lowers its body to HIR, and
//! overwrites the placeholder pushed by Pass 1
//! (`RegisterVisitor::take_fn`). Type definitions push their
//! `HirTypeDef` directly into `program.types` via [`super::push_type`].
//!
//! Class bodies dispatch each member to the correct convertor:
//! `convert` for free fns, `convert_method` / `convert_constructor` /
//! `convert_destructor` for the class-bound forms. `impl` blocks
//! mix the two — bound methods route through `convert_method` when
//! the target type is known, fall back to free conversion
//! otherwise.

use super::super::ctx::LowerCtx;
use super::super::declaration_visitor;
use super::super::{function, type_def};
use super::push_type;
use crate::error::SemanticError;
use axle_ast::declaration::ClassMember;
use axle_diagnostics::Span;
use axle_hir::naming;

pub(super) struct LowerDeclarationsVisitor;

impl declaration_visitor::DeclarationVisitor for LowerDeclarationsVisitor {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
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
                &crate::error::msg::internal::pre_pass_label::function(&f.name),
                span,
            ));
            return;
        };
        let hf = function::convert(ctx, f, span);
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
                &crate::error::msg::internal::pre_pass_label::struct_decl(&s.name),
                span,
            ));
            return;
        };
        let def = type_def::struct_def(ctx, id, s, span);
        push_type(&mut ctx.program, def);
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
                &crate::error::msg::internal::pre_pass_label::class(&c.name),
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
            push_type(&mut ctx.program, def);
            for m in &c.members {
                match m {
                    ClassMember::Method(fd) => {
                        let key = naming::qualify(&c.name, &fd.name);
                        let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
                            ctx.err(SemanticError::pre_pass_missing(
                                &crate::error::msg::internal::pre_pass_label::method(&key),
                                span,
                            ));
                            continue;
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
                    ClassMember::Constructor(ctor) => {
                        let key = naming::ctor_of(&c.name);
                        let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
                            ctx.err(SemanticError::pre_pass_missing(
                                &crate::error::msg::internal::pre_pass_label::constructor(&key),
                                span,
                            ));
                            continue;
                        };
                        let hf = function::convert_constructor(ctx, &c.name, ctor, span);
                        ctx.program.set_function(reserved, hf);
                    }
                    ClassMember::Destructor(body) => {
                        let key = naming::dtor_of(&c.name);
                        let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
                            ctx.err(SemanticError::pre_pass_missing(
                                &crate::error::msg::internal::pre_pass_label::destructor(&key),
                                span,
                            ));
                            continue;
                        };
                        let hf = function::convert_destructor(ctx, &c.name, body, span);
                        ctx.program.set_function(reserved, hf);
                    }
                    ClassMember::Field(_) => {}
                }
            }
        });
    }

    fn on_impl_block(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        b: &axle_ast::declaration::ImplBlockDecl,
        span: Span,
    ) {
        // Diagnose an unknown impl target type once, then lower the
        // bodies as free fns to keep collecting downstream errors,
        // and skip the method-table extension below (no class to
        // attach to). Without this, the lookup miss fell through to
        // `function::convert` which lowered the impl methods as free
        // fns — producing a misleading E0002 at every call site
        // instead of naming the missing type.
        let class_type_id = ctx.naming.ids.lookup_type(&b.type_name);
        if class_type_id.is_none() {
            ctx.err(SemanticError::undefined_type(&b.type_name, span));
        }
        for m in &b.methods {
            let key = naming::qualify(&b.type_name, &m.name);
            let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
                ctx.err(SemanticError::pre_pass_missing(
                    &crate::error::msg::internal::pre_pass_label::impl_method(&key),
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
                function::convert(ctx, m, span)
            };
            ctx.program.set_function(reserved, hf);
        }
        // Reuse the lookup result captured above instead of querying
        // the IdTable a second time. Extend the method_table only
        // when the class actually resolved.
        if let Some(type_id) = class_type_id {
            let table = ctx.naming.sigs.method_tables.entry(type_id).or_default();
            for m in &b.methods {
                let key = naming::qualify(&b.type_name, &m.name);
                let Some(fn_id) = ctx.naming.ids.lookup_function(&key) else {
                    // Skip silently here — the diagnostic already
                    // fired in the loop above when we tried to
                    // convert the body. Adding a second error would
                    // only duplicate noise.
                    continue;
                };
                let meth_id = axle_hir::MethodId::new(table.len() as u32);
                table
                    .entry(m.name.clone())
                    .or_default()
                    .push(super::super::ctx::MethodEntry {
                        method: meth_id,
                        function: fn_id,
                    });
            }
        }
    }

    fn on_interface(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        i: &axle_ast::declaration::InterfaceDecl,
        span: Span,
    ) {
        let def = type_def::interface_def(ctx, i, span);
        push_type(&mut ctx.program, def);
    }

    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        e: &axle_ast::declaration::EnumDecl,
        span: Span,
    ) {
        let def = type_def::enum_def(ctx, e, span);
        push_type(&mut ctx.program, def);
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        a: &axle_ast::declaration::TypeAliasDecl,
        span: Span,
    ) {
        let def = type_def::alias_def(ctx, a, span);
        push_type(&mut ctx.program, def);
    }
}
