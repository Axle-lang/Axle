//! Pass 1's reservation helpers: the ids a declaration and each of its
//! members take, as methods of [`RegisterVisitor`].
//!
//! Entry: a declaration the visitor is walking. Exit: its `TypeId` /
//! `FunctionId` slots hold placeholders pass 3 overwrites, and its names are
//! registered.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;

use axle_ast::declaration::ClassMember;
use axle_hir::program::{DeclaredKind, HirFunction};

use super::preregister_ids::RegisterVisitor;
use super::{class_statics, reg_fn, reg_type};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function;

/// The class or exception whose members are being reserved.
#[derive(Clone, Copy)]
pub(super) struct MemberOwner<'a> {
    pub(super) name: &'a str,
    pub(super) id: TypeId,
    pub(super) span: Span,
    /// Constructors reserved so far; each takes the next declaration index.
    pub(super) ctor_count: usize,
}

impl RegisterVisitor<'_> {
    /// Reserve the `TypeId` of a declaration with a class body and bind its
    /// name. `kind` is what puts the name on the class circuit or the
    /// throwable one, and it is settled here because a later pass reads the
    /// answer for a type declared below its use.
    pub(super) fn reserve_body_type(
        &mut self,
        ctx: &mut LowerCtx,
        kind: DeclaredKind,
        name: &str,
        span: Span,
    ) -> Option<TypeId> {
        let id = ctx.reserve_declared_type(kind, name, span)?;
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
        Some(id)
    }

    /// Reserve the ids a single member needs. The bodies live as top-level
    /// functions, so each one takes a `FunctionId` here and the lowering pass
    /// fills exactly the slot reserved.
    pub(super) fn reserve_member(
        &mut self,
        ctx: &mut LowerCtx,
        body: &mut MemberOwner<'_>,
        member: &ClassMember,
    ) {
        let MemberOwner {
            name: owner,
            id,
            span,
            ..
        } = *body;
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
                // Several constructors reserve under declaration-indexed keys
                // (`Class::__ctor` for the first, a suffixed one after), else
                // the IdTable rejects the second as a duplicate (E0003). They
                // still group under `naming::CTOR_NAME` in the method table.
                let key = naming::ctor_of_indexed(owner, body.ctor_count);
                body.ctor_count += 1;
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
                class_statics::register(ctx, &mut self.constants, owner, f);
            }
            ClassMember::Field(_) => {}
        }
    }

    /// The constructor a declaration with a defaulted field and none of its own
    /// gets, so the initialiser has a body to run in. Reserved here because ids
    /// are write-once and frozen before the lowering pass, which asks the same
    /// predicate and fills this slot.
    pub(super) fn reserve_synthetic_ctor(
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
    pub(super) fn register_type_name(
        &mut self,
        ctx: &mut LowerCtx,
        kind: DeclaredKind,
        name: &str,
        span: Span,
    ) -> Option<TypeId> {
        let id = ctx.reserve_declared_type(kind, name, span)?;
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            name.to_string(),
            id,
            span,
        );
        if matches!(kind, DeclaredKind::Trait) {
            // Flag it a trait now, so a later signature knows the name denotes
            // one: an application (`Source<i32>`) resolves to the declaration's
            // own id, and the resolver has to recognise the kind to build it.
            ctx.naming.sigs.trait_type_ids.insert(id);
        }
        Some(id)
    }

    /// Reserve a `FunctionId` by pushing a placeholder `HirFunction` onto
    /// `program.functions`, overwritten by `LowerDeclarationsVisitor` (via
    /// `set_function`) once the real body is ready. The slot is allocated
    /// up-front, not as a deferred counter bump: a nested-fn push during the
    /// outer body walk would otherwise land at the outer's reserved slot and
    /// swap the two bodies.
    pub(super) fn take_fn(&mut self, ctx: &mut LowerCtx, name: &str, span: Span) -> FunctionId {
        // `id` is left at its `Default`; `push_function` assigns the real
        // id (the vector length at push time), so a placeholder would mislead.
        let placeholder = HirFunction::placeholder(name.to_string(), span);
        ctx.program.push_function(placeholder)
    }
}
