//! The `: Base, TraitA` clause — what it resolves to, and what the base
//! contributes to the layout.
//!
//! Split from the body grammar in [`super::class`] because it answers a
//! different question. That module walks the members a class *declares*; this
//! one resolves the names it *inherits from* and folds the base's recorded
//! layout under the class's own fields. The two meet at one call each, and
//! neither reads the other's intermediate state.
//!
//! Entry invariant: `pre_passes::preregister_field_layouts` has recorded every
//! user class's layout in base-first order, so a base's layout is present here
//! whatever the source declaration order. Exit: a resolved
//! [`InheritanceClause`], and a field list in base-first offset order.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::ClassBody;
use axle_ast::types::AxleType;
use axle_hir::program::{HirField, TraitEdgeArgs};

use super::as_named;
use super::layout::BaseLayout;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx};
use crate::hir_builder::stdlib_class;
use crate::hir_builder::tables::InheritanceClause;
use crate::hir_builder::types::resolve_type;

/// Prepend the immediate base-class fields to `own_fields`/`own_layout`
/// so a derived-class instance can read/write inherited fields (e.g.
/// `self.message` on a subclass of `Exception`). The base's layout is
/// itself already composed with *its* base, so the chain is covered
/// transitively — and `pre_passes::preregister_field_layouts` records every
/// user class's layout in base-first order before any body lowers, so
/// the base layout is present here regardless of source declaration
/// order.
///
/// The order is [`BaseLayout`]'s; inherited fields are attributed to the subclass
/// declaration `span`. A field re-declared with another type is refused: it holds
/// the slot the base's methods read as the type the base gave it.
///
/// A base with **no recorded layout at all** is a different situation and
/// is not absorbed: the chain could not be flattened (depth bound, cycle,
/// or an unsynthesised stdlib base), and composing without it would place
/// every own field at the offset of an inherited one — a wrong GEP in
/// every access, with no diagnostic. It is reported as E0742 and the
/// class keeps its own fields only, so the rest of the compilation still
/// reports what it can.
pub(super) fn prepend_base_fields(
    ctx: &mut LowerCtx,
    decl: ClassBody<'_>,
    base_id: TypeId,
    own: (Vec<HirField>, Vec<FieldLayoutEntry>),
    span: Span,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let (own_fields, own_layout) = own;
    let Some(slots) = ctx.naming.sigs.field_layouts.get(&base_id).cloned() else {
        let base = decl.base.and_then(as_named).unwrap_or_default();
        ctx.err(SemanticError::base_layout_unavailable(
            decl.name, base, span,
        ));
        return (own_fields, own_layout);
    };
    let base = BaseLayout {
        class: base_id,
        slots: &slots,
    };
    for field in &own_fields {
        refuse_changed_type(ctx, base, field);
    }
    base.flattened(own_fields, &own_layout, span)
}

/// Report `field` when it re-declares a field of `base` with another type.
fn refuse_changed_type(ctx: &mut LowerCtx, base: BaseLayout<'_>, field: &HirField) {
    let Some(inherited) = base.slots.iter().find(|slot| slot.name == field.name) else {
        return;
    };
    if inherited.ty == field.ty
        || matches!(inherited.ty, HirType::Error)
        || matches!(field.ty, HirType::Error)
    {
        return;
    }
    let owner = ctx.pretty_type_id(inherited.owner_in(base.class));
    let expected = ctx.pretty_type(&inherited.ty);
    let found = ctx.pretty_type(&field.ty);
    ctx.err(SemanticError::inherited_field_changes_type(
        &field.name,
        &owner,
        &expected,
        &found,
        field.span,
    ));
}

/// Resolve `decl.base_class` and `decl.traits` to concrete
/// `TypeId`s via the `IdTable`. Unknown names silently drop —
/// the duplicate diagnostic would have already fired during
/// preregister; emitting again here would double-report.
pub(in crate::hir_builder) fn lower_class_inheritance(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    decl: ClassBody<'_>,
    span: Span,
) -> InheritanceClause {
    let edges = ClassEdges { class_id, span };
    // The base is the one `extends` names. The `extends Exception` (E0001) and
    // cycle (E0032) rejections need the complete base chain (a
    // forward-referenced base is still a placeholder here in pass 3), so they
    // live in `pre_passes::check_inheritance`, order-independent.
    let base = decl
        .base
        .and_then(|base_ty| resolve_inherited_type(ctx, base_ty, span));
    // `:` means "declares": every entry must be a trait. A class there is
    // refused and pointed at `extends`; it is told from a trait by the
    // `class_type_ids` flag stamped at preregister (reliable for a forward
    // reference).
    let mut traits: Vec<TypeId> = Vec::new();
    for t in decl.traits {
        let Some(supertype) = edges.resolve(ctx, t) else {
            continue;
        };
        match supertype.kind {
            SupertypeKind::Trait => traits.push(supertype.id),
            SupertypeKind::Class => {
                let named = ctx.pretty_type_id(supertype.id);
                ctx.err(SemanticError::class_in_trait_list(decl.name, &named, span));
            }
        }
    }
    InheritanceClause { base, traits }
}

/// The clause `pre_passes::preregister_inheritance` resolved for `class_id`, or a
/// resolution here when that pass did not reach the declaration.
///
/// Taken rather than read: the entry exists to be consumed by the one lowering
/// of its declaration, and resolving a second time would report the clause's
/// diagnostics twice.
pub(super) fn inheritance_of(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    decl: ClassBody<'_>,
    span: Span,
) -> InheritanceClause {
    match ctx.naming.sigs.inheritance.remove(&class_id) {
        Some(clause) => clause,
        None => lower_class_inheritance(ctx, class_id, decl, span),
    }
}

/// The class whose `:` clause is being lowered: the edges it writes to the
/// traits it lists.
struct ClassEdges {
    class_id: TypeId,
    span: Span,
}

/// One resolved entry of a `:` clause, classified by what it names.
struct Supertype {
    id: TypeId,
    kind: SupertypeKind,
}

/// What a `:` clause entry names.
#[derive(Clone, Copy)]
enum SupertypeKind {
    /// A class: the base.
    Class,
    /// A trait.
    Trait,
}

impl ClassEdges {
    /// Resolve one entry of the clause. A trait's edge is recorded here, with
    /// the type arguments the entry wrote, so the class and the `exception`
    /// branch share one path.
    fn resolve(&self, ctx: &mut LowerCtx, ty: &AxleType) -> Option<Supertype> {
        let id = resolve_inherited_type(ctx, ty, self.span)?;
        let kind = if ctx.naming.sigs.class_type_ids.contains(&id) {
            SupertypeKind::Class
        } else {
            SupertypeKind::Trait
        };
        if matches!(kind, SupertypeKind::Trait) {
            self.record_args(ctx, id, ty);
        }
        Some(Supertype { id, kind })
    }

    /// Record the type arguments the clause entry `ty` wrote for `trait_id`
    /// (`Iterator<i32>` records `[i32]`, a bare `Iterator` records none), so
    /// conformance can bind the trait's parameters and the arity check can
    /// count them.
    ///
    /// The arguments resolve in the class's own parameter scope, so
    /// `class Box<T> : Iterator<T>` records `TypeParam(0)`, which an
    /// instantiation substitutes.
    fn record_args(&self, ctx: &mut LowerCtx, trait_id: TypeId, ty: &AxleType) {
        let AxleType::Named { generic_args, .. } = ty else {
            return;
        };
        let args = generic_args
            .iter()
            .map(|arg| resolve_type(ctx, arg, self.span))
            .collect();
        ctx.program.record_trait_edge_args(TraitEdgeArgs {
            class: self.class_id,
            trait_id,
            args,
        });
    }
}

/// Resolve a base-class / trait reference to a registered
/// `TypeId`. An unnamed (e.g. structural / tuple / function) base
/// pushes E0001 and an unknown named base pushes E0014; both return
/// `None` so the caller keeps walking the rest of the inheritance
/// list without poisoning the HIR.
fn resolve_inherited_type(ctx: &mut LowerCtx, ty: &AxleType, span: Span) -> Option<TypeId> {
    let Some(name) = as_named(ty) else {
        ctx.err(SemanticError::class_base_not_named(span));
        return None;
    };
    if let Some(id) = ctx.naming.ids.lookup_type(name) {
        return Some(id);
    }
    // A stdlib `.axle` source may extend a class declared in a sibling module
    // (`IOException extends Exception`), each file analysed in isolation — the case the
    // silence exists for, bounded by `may_drop_unresolved_name`. Absorbing a real failure
    // would move every own field down by the inherited count, shifting every GEP.
    if ctx.may_drop_unresolved_name() {
        return None;
    }
    // User code path: lazy-synthesise the stdlib class so `exception MyError { … }`
    // (which derives `Exception`) resolves without an explicit `use`. `find_class_any_module`
    // is the gate — traits / enums fall through silently and the E0014 below fires.
    if ctx.stdlib_meta.find_class_any_module(name).is_some() {
        stdlib_class::synthesize(ctx, name, span);
        if let Some(id) = ctx.naming.ids.lookup_type(name) {
            return Some(id);
        }
    }
    // A stdlib *trait* named in the clause (`: Eq`, pushed by
    // `@derive`, or a hand-written `class C : Closeable`) must also be
    // lazy-synthesised — otherwise the reference resolves to nothing and
    // E0014 fires even though the trait exists in the stdlib metadata.
    if ctx.stdlib_meta.find_trait_any_module(name).is_some() {
        if let Some(id) = stdlib_class::synthesize_trait(ctx, name, span) {
            return Some(id);
        }
    }
    let unknown = ctx.naming.ids.undefined_type(name, span);
    ctx.err(unknown);
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axle_hir_exports::StdlibModule;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn named(name: &str) -> AxleType {
        AxleType::Named {
            name: name.to_string(),
            generic_args: Vec::new(),
        }
    }

    fn with_sibling_view(ctx: &mut LowerCtx) {
        Arc::make_mut(&mut ctx.stdlib_meta)
            .modules
            .push(StdlibModule {
                path: "std/lang".into(),
                hir: Default::default(),
            });
    }

    /// A stdlib module analysed in isolation genuinely cannot see a base
    /// declared by a sibling — `class IOException extends Exception` — so the
    /// silence is warranted and nothing is reported.
    #[test]
    fn test_resolve_inherited_type_stdlib_without_sibling_view_stays_silent() {
        let mut ctx = LowerCtx::new();
        ctx.opts.is_stdlib_module = true;
        assert_eq!(
            resolve_inherited_type(&mut ctx, &named("Exception"), sp()),
            None
        );
        assert!(
            ctx.errors.is_empty(),
            "no table exists to resolve against, so there is nothing to report"
        );
    }

    /// With the pre-discovery view of every sibling in hand — which is what the
    /// stdlib's own build is handed — a base that still fails is a base that does
    /// not exist. Absorbing it is not "a base with no fields": it moves every own
    /// field of the class down by the number of inherited ones, and codegen
    /// transcribes those positions into GEP offsets with nothing red.
    #[test]
    fn test_resolve_inherited_type_stdlib_with_sibling_view_reports_the_missing_base() {
        let mut ctx = LowerCtx::new();
        ctx.opts.is_stdlib_module = true;
        with_sibling_view(&mut ctx);
        assert_eq!(
            resolve_inherited_type(&mut ctx, &named("NoSuchBaseAnywhere"), sp()),
            None
        );
        assert_eq!(
            ctx.errors
                .iter()
                .filter(|e| e.code == ErrorCode::E0014)
                .count(),
            1,
            "an unresolvable base in a module that CAN see its siblings is E0014"
        );
    }

    /// The user path never had the dispensation and must be unaffected.
    #[test]
    fn test_resolve_inherited_type_user_code_reports_the_missing_base() {
        let mut ctx = LowerCtx::new();
        assert_eq!(
            resolve_inherited_type(&mut ctx, &named("NoSuchBaseAnywhere"), sp()),
            None
        );
        assert_eq!(
            ctx.errors
                .iter()
                .filter(|e| e.code == ErrorCode::E0014)
                .count(),
            1
        );
    }
}
