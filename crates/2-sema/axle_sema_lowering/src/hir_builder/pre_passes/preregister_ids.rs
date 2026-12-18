//! Pass 1 — `RegisterVisitor`.
//!
//! Reserves `FunctionId` / `TypeId` slots for every top-level
//! declaration so subsequent passes can reference forward-declared
//! and mutually-recursive items by id rather than declaration
//! order. Each function gets a placeholder `HirFunction` pushed onto
//! `program.functions`; pass 3 (`LowerDeclarationsVisitor`) overwrites it.

use std::collections::HashMap;

use axle_common::abi::stdlib_naming;
use axle_diagnostics::Span;
use axle_hir_core::ids::GlobalId;
use axle_hir_core::naming;

use axle_ast::declaration::{
    ClassDecl, EnumDecl, ExceptionDecl, FunctionDecl, StructDecl, TraitDecl, TypeAliasDecl,
    UseDecl, VariableDecl,
};
use axle_hir::program::DeclaredKind;

use super::folded_const::FoldedConst;
use super::global_constants::GlobalConstants;
use super::impl_index::ImplIndex;
use super::preregister_reserve::MemberOwner;
use super::register_refusals::{reject_reserved_fn_name, stdlib_path_holds};
use super::{
    classify_use_bindings, reg_fn, register_import_binding, xcrate, ImportBinding, SymbolImport,
};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::{declaration_visitor, function, type_def};

/// Pushes a placeholder `HirTypeDef` / `HirFunction` for every reserved
/// slot as it walks the AST. The slot is allocated up-front (not a bumped
/// counter) so a nested fn pushed during the same walk can't land at the
/// outer's reserved index; the reserved id is always the table length at
/// push time (`push_*` assigns it), so the visitor carries no id counter.
///
/// Carries the AST trait + class maps (indexed by name over the whole unit,
/// not declaration order) so [`on_class`](RegisterVisitor::on_class) can
/// reserve a `FunctionId` for every defaulted trait method the class omits —
/// the graft *decision* is taken here so a call lowered before the class is
/// declared still resolves the default (pass 3 fills the body).
pub(super) struct RegisterVisitor<'a> {
    pub(super) traits: HashMap<&'a str, &'a TraitDecl>,
    pub(super) classes: HashMap<&'a str, &'a ClassDecl>,
    /// The unit's constants, so an initialiser may name one declared anywhere.
    pub(super) constants: GlobalConstants<'a>,
    /// The unit's impl blocks by the trait they name, so a trait reserves a
    /// slot for every method of every block giving it.
    pub(super) impls: ImplIndex<'a>,
}

impl declaration_visitor::DeclarationVisitor for RegisterVisitor<'_> {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        decl: &axle_ast::declaration::Declaration,
        f: &FunctionDecl,
        span: Span,
    ) {
        reject_reserved_fn_name(ctx, &f.name, span);
        let reserved = function::reserve_free(ctx, f, &decl.annotations, span);
        let id = ctx.program.push_function(reserved);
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
        _decl: &axle_ast::declaration::Declaration,
        s: &StructDecl,
        span: Span,
    ) {
        // Reserve a `FunctionId` for every inherent struct method, mirroring `on_class`.
        // The per-declaration-position fids (`class_method_decl_fids`) are the dispatch
        // source of truth, so an overload set does not collapse onto the last IdTable
        // write. A struct method is a static free function at the LLVM level.
        let Some(id) = self.register_type_name(ctx, DeclaredKind::Struct, &s.name, span) else {
            return;
        };
        for m in &s.methods {
            let qualified = naming::qualify(&s.name, &m.name);
            let fid = self.take_fn(ctx, &qualified, span);
            ctx.naming.ids.insert_function(qualified, fid);
            ctx.naming
                .sigs
                .class_method_decl_fids
                .entry(id)
                .or_default()
                .push(fid);
        }
        // A defaulted trait method the struct omits is grafted as its own
        // (pointer-receiver) body — the value-type mirror of the class graft.
        type_def::reserve_struct_default_grafts(ctx, s, id, &self.traits, span);
    }

    fn on_class(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        c: &ClassDecl,
        span: Span,
    ) {
        let Some(id) = self.reserve_body_type(ctx, DeclaredKind::Class, &c.name, span) else {
            return;
        };
        let mut owner = MemberOwner {
            name: &c.name,
            id,
            span,
            ctor_count: 0,
        };
        for m in &c.members {
            self.reserve_member(ctx, &mut owner, m);
        }
        self.reserve_synthetic_ctor(ctx, &c.name, &c.members, span);
        type_def::reserve_trait_default_grafts(ctx, c, id, &self.traits, &self.classes, span);
    }

    fn on_exception(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        e: &ExceptionDecl,
        span: Span,
    ) {
        // The reservation is what says which circuit the name is on, so
        // `class_is_throwable` answers for a throwable declared below its use.
        // No trait grafts: an exception implements none (E0609).
        let Some(id) = self.reserve_body_type(ctx, DeclaredKind::Exception, &e.name, span) else {
            return;
        };
        let mut owner = MemberOwner {
            name: &e.name,
            id,
            span,
            ctor_count: 0,
        };
        for m in &e.members {
            self.reserve_member(ctx, &mut owner, m);
        }
        self.reserve_synthetic_ctor(ctx, &e.name, &e.members, span);
    }

    fn on_trait(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        t: &TraitDecl,
        span: Span,
    ) {
        // A stdlib trait may already be synthesised from metadata (a class
        // that names it as a `: Trait` supertype pulled in
        // `synthesize_trait`). Re-registering would hit E0003; reuse the
        // existing TypeId, which `lower_declarations::on_trait` overwrites.
        if ctx.opts.is_stdlib_module && ctx.naming.ids.lookup_type(&t.name).is_some() {
            return;
        }
        if self
            .register_type_name(ctx, DeclaredKind::Trait, &t.name, span)
            .is_none()
        {
            return;
        }
        // Reserve one slot per impl-block method and per omitted default, so a
        // call lowered before the trait's body can find the body it will run.
        let blocks = self.impls.blocks_of(&t.name).to_vec();
        for (block_idx, block) in blocks.iter().enumerate() {
            for slot in block.reserved_methods(&t.methods) {
                let key = naming::impl_method_fn(&t.name, slot.name, block_idx);
                if ctx.naming.ids.lookup_function(&key).is_some() {
                    continue;
                }
                let fid = self.take_fn(ctx, &key, slot.span);
                ctx.naming.ids.insert_function(key, fid);
            }
        }
    }

    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        e: &EnumDecl,
        span: Span,
    ) {
        // Reserve a `FunctionId` for every inherent enum method, mirroring
        // `on_struct`. The per-declaration-position fids are the dispatch
        // source of truth (`class_method_decl_fids`); pass 3's `on_enum`
        // body lowering fills each reserved slot.
        let Some(id) = self.register_type_name(ctx, DeclaredKind::Enum, &e.name, span) else {
            return;
        };
        for m in &e.methods {
            let qualified = naming::qualify(&e.name, &m.name);
            let fid = self.take_fn(ctx, &qualified, span);
            ctx.naming.ids.insert_function(qualified, fid);
            ctx.naming
                .sigs
                .class_method_decl_fids
                .entry(id)
                .or_default()
                .push(fid);
        }
        // A defaulted trait method the enum omits is grafted as its own
        // (by-value-receiver) body — the enum mirror of the struct graft.
        type_def::reserve_enum_default_grafts(ctx, e, id, &self.traits, span);
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        a: &TypeAliasDecl,
        span: Span,
    ) {
        let _ = self.register_type_name(ctx, DeclaredKind::Alias, &a.name, span);
    }

    fn on_use(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        u: &UseDecl,
        span: Span,
    ) {
        // Cross-crate `use <dep>::Item;` — the path root names a declared
        // dependency. Resolve each leaf against that crate's exports and
        // bind it for the call/type resolvers, instead of the stdlib
        // import path.
        if let Some(root) = u.path.first().map(|s| s.name.clone()) {
            if ctx.crate_ctx.dep_aliases.contains_key(&root) {
                xcrate::register_xcrate_use(ctx, &root, &u.tree, span);
                return;
            }
        }

        // Module-form `use` aliases are already registered in `IdTable::module_aliases`
        // by `synthesize_module_namespace`; only symbol-form leaves (`use std::math::sqrt;`)
        // flow through the regular import-binding path.
        let (symbols, _modules) = classify_use_bindings(&u.path, &u.tree, &ctx.stdlib_meta);
        for import in symbols {
            let SymbolImport {
                alias,
                name,
                written_module,
            } = import;
            // `__`-prefixed symbols are stdlib-internal — reject any
            // `use` that names one as alias or target.
            if !ctx.opts.is_stdlib_module
                && (alias.starts_with(stdlib_naming::INTERNAL_PREFIX)
                    || name.starts_with(stdlib_naming::INTERNAL_PREFIX))
            {
                ctx.errors
                    .push(SemanticError::reserved_internal_identifier(&name, span));
                continue;
            }
            if !stdlib_path_holds(ctx, &written_module, &name, span) {
                continue;
            }
            register_import_binding(
                &mut ctx.naming.ids,
                &ctx.stdlib_meta,
                &mut ctx.errors,
                ImportBinding {
                    alias: &alias,
                    original_name: &name,
                    span,
                },
            );
        }
    }

    fn on_variable(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        v: &VariableDecl,
        span: Span,
    ) {
        // Reject a name already claimed in any namespace. `insert_global`
        // is a raw last-write-wins `HashMap::insert`, so without this guard
        // a redeclared global would compile, orphan a `HirGlobal`, and bias
        // resolution to the last declaration — the E0003 `reg_fn` raise.
        if ctx.naming.ids.is_name_taken(&v.name).is_some() {
            ctx.err(SemanticError::duplicate_declaration(&v.name, span));
            return;
        }
        let FoldedConst { ty, value: init } = self.constants.value_for_registration(ctx, v);
        // `push_global` mints the id from `globals.len()` in its home,
        // so the id↔slot mapping stays a single source of truth.
        let id = ctx.program.push_global(axle_hir::program::HirGlobal {
            id: GlobalId::default(),
            name: v.name.clone(),
            ty: ty.clone(),
            init,
            span,
        });
        ctx.naming.ids.insert_global(v.name.clone(), id, ty);
    }
}
