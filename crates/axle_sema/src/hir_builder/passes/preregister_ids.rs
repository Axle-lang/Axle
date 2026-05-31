//! Pass 1 — `RegisterVisitor`.
//!
//! Reserves `FunctionId` / `TypeId` slots for every top-level
//! declaration so subsequent passes can reference forward-declared
//! and mutually-recursive items by id rather than declaration
//! order. Each function gets a placeholder `HirFunction` pushed
//! onto `program.functions`; pass 3 (`LowerDeclarationsVisitor`) overwrites
//! the slot via `set_function`.

use super::{classify_use_bindings, reg_fn, reg_type, register_import_binding};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::declaration_visitor;
use crate::hir_builder::types;
use axle_ast::declaration::ClassMember;
use axle_diagnostics::Span;
use axle_hir::{naming, FunctionId, TypeId};

/// Bumps `next_type` / `next_fn` as it walks the AST and pushes a
/// placeholder `HirFunction` for every reserved fn slot. Has to
/// allocate the slot up-front (not just bump the counter) so a
/// nested fn pushed during the same walk doesn't land at the
/// outer's reserved index — see `take_fn` for the bug history.
#[derive(Default)]
pub(super) struct RegisterVisitor {
    next_type: u32,
    next_fn: u32,
}

impl RegisterVisitor {
    pub(super) fn new(next_fn: u32, next_type: u32) -> Self {
        Self { next_type, next_fn }
    }

    fn take_type(&mut self) -> TypeId {
        let id = TypeId::new(self.next_type);
        self.next_type += 1;
        id
    }

    /// Reserve a `FunctionId` by pushing a placeholder `HirFunction`
    /// onto `program.functions`. The slot is overwritten by
    /// `LowerDeclarationsVisitor::on_function` (via `set_function`) once the
    /// real body is ready.
    ///
    /// This has to allocate a real slot up-front — if `take_fn`
    /// only bumped the counter and deferred the push to
    /// `LowerDeclarationsVisitor`, a nested-fn push inside the outer body walk
    /// would land at the outer's reserved slot and swap the two.
    /// A sample that actually reached codegen surfaced the bug as
    /// `outer() + another()` returning 199 instead of 102 because
    /// `functions_by_name[another]` pointed at the outer's body
    /// rather than the real `another()`.
    fn take_fn(&mut self, ctx: &mut LowerCtx, name: &str, span: Span) -> FunctionId {
        let placeholder = axle_hir::HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: name.to_string(),
            body: axle_hir::HirBlock::empty(span),
            span,
            ..Default::default()
        };
        let id = ctx.program.push_function(placeholder);
        debug_assert_eq!(id.0, self.next_fn, "placeholder drift");
        self.next_fn += 1;
        id
    }
}

impl declaration_visitor::DeclarationVisitor for RegisterVisitor {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        f: &axle_ast::declaration::FunctionDecl,
        span: Span,
    ) {
        // A top-level user `fn` cannot shadow a prelude name. The
        // stdlib itself is allowed (the prelude lives inside it).
        if !ctx.is_stdlib_module && ctx.prelude_has(&f.name) {
            ctx.err(SemanticError::prelude_name_reserved(&f.name, span));
        }
        let id = self.take_fn(ctx, &f.name, span);
        reg_fn(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            f.name.clone(),
            id,
            span,
        );
    }

    fn on_struct(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        s: &axle_ast::declaration::StructDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            s.name.clone(),
            id,
            span,
        );
    }

    fn on_class(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        c: &axle_ast::declaration::ClassDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            c.name.clone(),
            id,
            span,
        );
        for m in &c.members {
            match m {
                ClassMember::Method(meth) => {
                    let qualified = naming::qualify(&c.name, &meth.name);
                    let fid = self.take_fn(ctx, &qualified, span);
                    // Class methods can be overloaded. The IdTable
                    // maps `class::method` to one fid (last write
                    // wins) — fine for dispatch because the source
                    // of truth lives in `class_method_decl_fids`,
                    // which records the per-declaration-position fid
                    // so `type_def::class::lower_class_members` can
                    // hand each overload its own slot without
                    // rounding through the lossy IdTable lookup.
                    ctx.naming.ids.insert_function(qualified, fid);
                    ctx.naming
                        .sigs
                        .class_method_decl_fids
                        .entry(id)
                        .or_default()
                        .push(fid);
                }
                ClassMember::Constructor(_) => {
                    let ctor = naming::ctor_of(&c.name);
                    let fid = self.take_fn(ctx, &ctor, span);
                    reg_fn(&mut ctx.naming.ids, &mut ctx.errors, ctor, fid, span);
                }
                ClassMember::Destructor(_) => {
                    let dtor = naming::dtor_of(&c.name);
                    let fid = self.take_fn(ctx, &dtor, span);
                    reg_fn(&mut ctx.naming.ids, &mut ctx.errors, dtor, fid, span);
                }
                ClassMember::Field(_) => {}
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
        let id = self.take_type();
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            i.name.clone(),
            id,
            span,
        );
    }

    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        e: &axle_ast::declaration::EnumDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            e.name.clone(),
            id,
            span,
        );
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        a: &axle_ast::declaration::TypeAliasDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            a.name.clone(),
            id,
            span,
        );
    }

    fn on_impl_block(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        b: &axle_ast::declaration::ImplBlockDecl,
        span: Span,
    ) {
        for m in &b.methods {
            let qualified = naming::qualify(&b.type_name, &m.name);
            let fid = self.take_fn(ctx, &qualified, span);
            reg_fn(&mut ctx.naming.ids, &mut ctx.errors, qualified, fid, span);
        }
    }

    fn on_use(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        u: &axle_ast::declaration::UseDecl,
        span: Span,
    ) {
        // Module-form `use` aliases (`use std::math;` / `use std;`)
        // are already registered in `IdTable::module_aliases` by
        // `synthesize_module_namespace`. Only symbol-form leaves
        // (`use std::math::sqrt;`) flow through the regular
        // import-binding path.
        let (symbols, _modules) = classify_use_bindings(&u.path, &u.tree, &ctx.stdlib_meta);
        for (alias, orig) in symbols {
            // `__`-prefixed symbols are stdlib-internal — reject any
            // `use` that names one as alias or target.
            if !ctx.is_stdlib_module
                && (alias.starts_with(naming::INTERNAL_PREFIX)
                    || orig.starts_with(naming::INTERNAL_PREFIX))
            {
                ctx.errors
                    .push(SemanticError::reserved_internal_identifier(&orig, span));
                continue;
            }
            register_import_binding(
                &mut ctx.naming.ids,
                &ctx.stdlib_meta,
                &mut ctx.errors,
                &alias,
                &orig,
                span,
            );
        }
    }

    fn on_variable(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        v: &axle_ast::declaration::VariableDecl,
        span: Span,
    ) {
        let ty = match &v.var_type {
            Some(axle_ast::AxleType::Inferred) | None => axle_hir::HirType::Unit,
            Some(t) => types::resolve_type(ctx, t, span),
        };
        let id = axle_hir::GlobalId::new(
            u32::try_from(ctx.program.globals.len())
                .expect("global count exceeds u32 on this target"),
        );
        ctx.program.globals.push(axle_hir::HirGlobal {
            id,
            name: v.name.clone(),
            ty: ty.clone(),
            span,
        });
        ctx.naming.ids.insert_global(v.name.clone(), id, ty);
    }
}
