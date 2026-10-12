//! Pass 1 — `RegisterVisitor`.
//!
//! Reserves `FunctionId` / `TypeId` slots for every top-level
//! declaration so subsequent passes can reference forward-declared
//! and mutually-recursive items by id rather than declaration
//! order. Each function gets a placeholder `HirFunction` pushed onto
//! `program.functions`; pass 3 (`LowerDeclarationsVisitor`) overwrites it.

use std::collections::HashMap;

use axle_ast::declaration::{
    ClassDecl, ClassMember, EnumDecl, ExceptionDecl, FunctionDecl, ImplSelfBody, StructDecl,
    TraitDecl, TypeAliasDecl, TypePattern, UseDecl, VariableDecl,
};
use axle_diagnostics::Span;
use axle_hir::{naming, DeclaredKind, FunctionId, GlobalId, HirFunction, TypeId};

use super::global_const_eval::eval_global_const;
use super::register_refusals::{reject_reserved_fn_name, stdlib_path_holds};
use super::{
    class_statics, classify_use_bindings, reg_fn, reg_type, register_import_binding, xcrate,
    SymbolImport,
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
}

impl RegisterVisitor<'_> {
    /// Reserve a `TypeId` for a declaration of `kind` (a real slot up-front, so
    /// a lazily-synthesised type can't `push_type` onto this id);
    /// `LowerDeclarationsVisitor` overwrites it via `set_type`.
    ///
    /// The reservation carries the **declared kind**, and that is load-bearing:
    /// pass 3 walks declarations in source order, so while declaration *k* is
    /// lowered every type declared after it is still a reservation, and a rule
    /// that asks "is this an enum / a class / a trait" gets its answer from
    /// here. A kind-blind reservation made `b as i32` on an enum declared below
    /// a hard "invalid cast", and let a brace-initialised class declared below
    /// past the refusal that keeps an object from being built without its
    /// runtime type tag.
    ///
    /// What the reservation does **not** carry is contents, and
    /// `HirProgram::resolved_def` is what stops those being read off it.
    fn take_type(
        &mut self,
        ctx: &mut LowerCtx,
        kind: DeclaredKind,
        name: &str,
        span: Span,
    ) -> TypeId {
        ctx.program.reserve_type(kind, name, span)
    }

    /// Reserve the `TypeId` of a declaration with a class body and bind its
    /// name. `kind` is what puts the name on the class circuit or the
    /// throwable one, and it is settled here because a later pass reads the
    /// answer for a type declared below its use.
    fn reserve_body_type(
        &mut self,
        ctx: &mut LowerCtx,
        kind: DeclaredKind,
        name: &str,
        span: Span,
    ) -> TypeId {
        let id = self.take_type(ctx, kind, name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            name.to_string(),
            id,
            span,
        );
        // Flag it a reference type now so a later signature sees
        // `HeapOwned<User>` even for a forward-referenced return type.
        ctx.naming.sigs.class_type_ids.insert(id);
        id
    }

    /// Reserve the ids a single member needs. The bodies live as top-level
    /// functions, so each one takes a `FunctionId` here and the lowering pass
    /// fills exactly the slot reserved.
    fn reserve_member(
        &mut self,
        ctx: &mut LowerCtx,
        owner: &str,
        id: TypeId,
        member: &ClassMember,
        span: Span,
        ctor_index: &mut usize,
    ) {
        match member {
            ClassMember::Method(meth) => {
                let qualified = naming::qualify(owner, &meth.name);
                let fid = self.take_fn(ctx, &qualified, span);
                // Methods can overload: the IdTable maps `owner::method` to one
                // fid (last write wins), but the dispatch source of truth is
                // `class_method_decl_fids`, which keeps each overload's own
                // per-declaration-position fid.
                ctx.naming.ids.insert_function(qualified, fid);
                ctx.naming
                    .sigs
                    .class_method_decl_fids
                    .entry(id)
                    .or_default()
                    .push(fid);
            }
            ClassMember::Constructor(_) => {
                // A class may declare several constructors, so each is reserved
                // under its own declaration-indexed key — the canonical
                // `Class::__ctor` for the first, a suffixed one for the rest.
                // The IdTable would otherwise reject the second on the first
                // key as a duplicate (E0003). They still group under
                // `naming::CTOR_NAME` in the method table, which the call-site
                // resolution reads.
                let key = naming::ctor_of_indexed(owner, *ctor_index);
                *ctor_index += 1;
                let fid = self.take_fn(ctx, &key, span);
                reg_fn(&mut ctx.naming.ids, &mut ctx.errors, key, fid, span);
                ctx.naming
                    .sigs
                    .class_ctor_decl_fids
                    .entry(id)
                    .or_default()
                    .push(fid);
            }
            ClassMember::Destructor(_) => {
                let dtor = naming::dtor_of(owner);
                let fid = self.take_fn(ctx, &dtor, span);
                reg_fn(&mut ctx.naming.ids, &mut ctx.errors, dtor, fid, span);
            }
            ClassMember::Field(f) if f.is_static => {
                class_statics::register(ctx, owner, f);
            }
            ClassMember::Field(_) => {}
        }
    }

    /// The constructor a declaration with a defaulted field and none of its own
    /// gets, so the initialiser has a body to run in. Reserved here because ids
    /// are write-once and frozen before the lowering pass, which asks the same
    /// predicate and fills this slot.
    fn reserve_synthetic_ctor(
        &mut self,
        ctx: &mut LowerCtx,
        owner: &str,
        members: &[ClassMember],
        span: Span,
    ) {
        if !function::needs_synthetic_constructor(members) {
            return;
        }
        let ctor = naming::ctor_of(owner);
        let fid = self.take_fn(ctx, &ctor, span);
        reg_fn(&mut ctx.naming.ids, &mut ctx.errors, ctor, fid, span);
    }

    /// Reserve a `TypeId` and bind the name — shared pre-registration of
    /// the simple type declarations (enum / trait / type-alias).
    fn register_type_name(
        &mut self,
        ctx: &mut LowerCtx,
        kind: DeclaredKind,
        name: &str,
        span: Span,
    ) {
        let id = self.take_type(ctx, kind, name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            name.to_string(),
            id,
            span,
        );
    }

    /// Reserve a `FunctionId` by pushing a placeholder `HirFunction` onto
    /// `program.functions`, overwritten by `LowerDeclarationsVisitor` (via
    /// `set_function`) once the real body is ready. The slot is allocated
    /// up-front, not as a deferred counter bump: otherwise a nested-fn push
    /// during the outer body walk would land at the outer's reserved slot
    /// and swap the two (a real miscompile — `outer()` and `another()` got
    /// each other's bodies).
    fn take_fn(&mut self, ctx: &mut LowerCtx, name: &str, span: Span) -> FunctionId {
        // `id` is left at its `Default`; `push_function` assigns the real
        // id (the vector length at push time), so a placeholder would mislead.
        let placeholder = HirFunction::placeholder(name.to_string(), span);
        ctx.program.push_function(placeholder)
    }
}

impl declaration_visitor::DeclarationVisitor for RegisterVisitor<'_> {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        f: &FunctionDecl,
        span: Span,
    ) {
        reject_reserved_fn_name(ctx, &f.name, span);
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
        s: &StructDecl,
        span: Span,
    ) {
        self.register_type_name(ctx, DeclaredKind::Struct, &s.name, span);
        // Reserve a `FunctionId` for every inherent struct method, mirroring `on_class`.
        // The per-declaration-position fids (`class_method_decl_fids`) are the dispatch
        // source of truth, so an overload set does not collapse onto the last IdTable
        // write. A struct method is a static free function at the LLVM level.
        let Some(id) = ctx.naming.ids.lookup_type(&s.name) else {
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
        _decl: &axle_ast::Declaration,
        c: &ClassDecl,
        span: Span,
    ) {
        let id = self.reserve_body_type(ctx, DeclaredKind::Class, &c.name, span);
        let mut ctor_index = 0usize;
        for m in &c.members {
            self.reserve_member(ctx, &c.name, id, m, span, &mut ctor_index);
        }
        self.reserve_synthetic_ctor(ctx, &c.name, &c.members, span);
        type_def::reserve_trait_default_grafts(ctx, c, id, &self.traits, &self.classes, span);
    }

    fn on_exception(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        e: &ExceptionDecl,
        span: Span,
    ) {
        // The reservation is what says which circuit the name is on, so
        // `class_is_throwable` answers for a throwable declared below its use.
        // No trait grafts: an exception implements none (E0609).
        let id = self.reserve_body_type(ctx, DeclaredKind::Exception, &e.name, span);
        let mut ctor_index = 0usize;
        for m in &e.members {
            self.reserve_member(ctx, &e.name, id, m, span, &mut ctor_index);
        }
        self.reserve_synthetic_ctor(ctx, &e.name, &e.members, span);
    }

    fn on_trait(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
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
        self.register_type_name(ctx, DeclaredKind::Trait, &t.name, span);
        // Reserve a slot per lowerable `impl Self` branch (pass 3 fills it),
        // keyed by branch index so the two stay aligned. Single-method
        // traits only; an `Expr`/`Block`/`Delegate` branch becomes a
        // dispatchable method, an `unsupported` body is skipped.
        if t.methods.len() != 1 {
            return;
        }
        for (idx, branch) in t.impl_self.iter().enumerate() {
            let lowerable = matches!(branch.pattern, TypePattern::Type(_))
                && matches!(
                    branch.body,
                    ImplSelfBody::Expr(_) | ImplSelfBody::Block(_) | ImplSelfBody::Delegate(_)
                );
            if !lowerable {
                continue;
            }
            let key = naming::impl_self_fn(&t.name, idx);
            let fid = self.take_fn(ctx, &key, branch.span);
            ctx.naming.ids.insert_function(key, fid);
        }
    }

    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        e: &EnumDecl,
        span: Span,
    ) {
        self.register_type_name(ctx, DeclaredKind::Enum, &e.name, span);
        // Reserve a `FunctionId` for every inherent enum method, mirroring
        // `on_struct`. The per-declaration-position fids are the dispatch
        // source of truth (`class_method_decl_fids`); pass 3's `on_enum`
        // body lowering fills each reserved slot.
        let Some(id) = ctx.naming.ids.lookup_type(&e.name) else {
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
        _decl: &axle_ast::Declaration,
        a: &TypeAliasDecl,
        span: Span,
    ) {
        self.register_type_name(ctx, DeclaredKind::Alias, &a.name, span);
    }

    fn on_use(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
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
                && (alias.starts_with(naming::INTERNAL_PREFIX)
                    || name.starts_with(naming::INTERNAL_PREFIX))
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
                &alias,
                &name,
                span,
            );
        }
    }

    fn on_variable(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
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
        let (ty, init) = eval_global_const(ctx, v, span);
        // `push_global` mints the id from `globals.len()` in its home,
        // so the id↔slot mapping stays a single source of truth.
        let id = ctx.program.push_global(axle_hir::HirGlobal {
            id: GlobalId::default(),
            name: v.name.clone(),
            ty: ty.clone(),
            init,
            span,
        });
        ctx.naming.ids.insert_global(v.name.clone(), id, ty);
    }
}
