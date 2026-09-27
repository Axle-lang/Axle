//! The `: Base, TraitA` clause — what it resolves to, and what the base
//! contributes to the layout.
//!
//! Split from the body grammar in [`super::class`] because it answers a
//! different question. That module walks the members a class *declares*; this
//! one resolves the names it *inherits from* and folds the base's recorded
//! layout under the class's own fields. The two meet at one call each, and
//! neither reads the other's intermediate state.
//!
//! Entry invariant: `passes::preregister_field_layouts` has recorded every
//! user class's layout in base-first order, so a base's layout is present here
//! whatever the source declaration order. Exit: a resolved
//! `(base, traits)` pair, and a field list in base-first offset order.

use axle_ast::declaration::ClassBody;
use axle_diagnostics::Span;
use axle_hir::{HirField, TypeId};

use super::{as_named, layout};
use crate::error::SemanticError;
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx};
use crate::hir_builder::stdlib_class;

/// Prepend the immediate base-class fields to `own_fields`/`own_layout`
/// so a derived-class instance can read/write inherited fields (e.g.
/// `self.message` on a subclass of `Exception`). The base's layout is
/// itself already composed with *its* base, so the chain is covered
/// transitively — and `passes::preregister_field_layouts` records every
/// user class's layout in base-first order before any body lowers, so
/// the base layout is present here regardless of source declaration
/// order.
///
/// Delegates the own-shadows-inherited dedup to
/// [`super::layout::flatten_inherited_layout`]; inherited fields are
/// attributed to the subclass declaration `span`. Returns the inputs
/// unmodified only if the base genuinely carries no fields.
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
    let Some(base_layout) = ctx.naming.sigs.field_layouts.get(&base_id).cloned() else {
        let base = decl.base.and_then(as_named).unwrap_or_default();
        ctx.err(SemanticError::base_layout_unavailable(
            decl.name, base, span,
        ));
        return (own_fields, own_layout);
    };
    if base_layout.is_empty() {
        return (own_fields, own_layout);
    }
    layout::flatten_inherited_layout(&base_layout, own_fields, own_layout, span)
}

/// Resolve `decl.base_class` and `decl.traits` to concrete
/// `TypeId`s via the `IdTable`. Unknown names silently drop —
/// the duplicate diagnostic would have already fired during
/// preregister; emitting again here would double-report.
pub(super) fn lower_class_inheritance(
    ctx: &mut LowerCtx,
    decl: ClassBody<'_>,
    span: Span,
) -> (Option<TypeId>, Vec<TypeId>) {
    // An `exception` states its base — the parser injects the implicit
    // `Exception` where the source wrote none — while a `class`'s `: …` clause
    // leaves the base unset and lists every supertype in `traits`. In the
    // latter case we classify each: an id flagged a class in `class_type_ids`
    // (stamped at preregister, so reliable here even for a forward reference)
    // is the base, everything else is a trait.
    if let Some(base_ty) = decl.base {
        let base = resolve_inherited_type(ctx, base_ty, span);
        let traits = decl
            .traits
            .iter()
            .filter_map(|t| resolve_inherited_type(ctx, t, span))
            .collect();
        // The `extends Exception` (E0001) and cycle (E0032) rejections need
        // the complete base chain (a forward-referenced base is still a
        // placeholder here in pass 3), so they live in
        // `passes::check_inheritance`, order-independent.
        return (base, traits);
    }

    let mut base: Option<TypeId> = None;
    let mut traits: Vec<TypeId> = Vec::new();
    for t in decl.traits {
        let Some(id) = resolve_inherited_type(ctx, t, span) else {
            continue;
        };
        if ctx.naming.sigs.class_type_ids.contains(&id) {
            if base.is_some() {
                ctx.err(SemanticError::multiple_base_classes(decl.name, span));
            } else {
                base = Some(id);
            }
        } else {
            traits.push(id);
        }
    }
    (base, traits)
}

/// Resolve a base-class / trait reference to a registered
/// `TypeId`. An unnamed (e.g. structural / tuple / function) base
/// pushes E0001 and an unknown named base pushes E0014; both return
/// `None` so the caller keeps walking the rest of the inheritance
/// list without poisoning the HIR.
fn resolve_inherited_type(
    ctx: &mut LowerCtx,
    ty: &axle_ast::AxleType,
    span: Span,
) -> Option<TypeId> {
    let Some(name) = as_named(ty) else {
        ctx.err(SemanticError::class_base_not_named(span));
        return None;
    };
    if let Some(id) = ctx.naming.ids.lookup_type(name) {
        return Some(id);
    }
    // Stdlib `.axle` sources can extend classes that live in sibling
    // modules — `class IOException extends Exception`, where `Exception` is
    // declared in `runtime/lang` — and each stdlib file is analysed in
    // isolation, so such a base does not resolve here. That is the case the
    // silence exists for, and it is bounded by `may_drop_unresolved_name`:
    // only where the metadata names no module at all is there provably no
    // table to ask. The stdlib's own build is handed the pre-discovery view
    // of every sibling, so a base that still fails there is a base that does
    // not exist — and absorbing it is not "a base with no fields": it moves
    // every own field of this class down by the number of inherited ones, and
    // codegen transcribes those positions into GEP offsets with nothing red.
    if ctx.may_drop_unresolved_name() {
        return None;
    }
    // User code path: lazy-synthesise the stdlib class so a user
    // declaration like `exception MyError { … }` (which derives
    // `Exception`) resolves without an explicit `use std::lang::Exception;`.
    // `find_class_any_module` is the gate — traits / enums
    // fall through silently and the E0014 below fires.
    if ctx.stdlib_meta.find_class_any_module(name).is_some() {
        stdlib_class::synthesize(ctx, name, span);
        if let Some(id) = ctx.naming.ids.lookup_type(name) {
            return Some(id);
        }
    }
    // A stdlib *trait* named in the clause (`implements Eq`, pushed by
    // `@derive`, or a hand-written `class C : Closeable`) must also be
    // lazy-synthesised — otherwise the reference resolves to nothing and
    // E0014 fires even though the trait exists in the stdlib metadata.
    if ctx.stdlib_meta.find_trait_any_module(name).is_some() {
        if let Some(id) = stdlib_class::synthesize_trait(ctx, name, span) {
            return Some(id);
        }
    }
    ctx.err(SemanticError::undefined_type(name, span));
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axle_ast::AxleType;
    use axle_hir::stdlib_metadata::StdlibModule;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn named(name: &str) -> axle_ast::AxleType {
        AxleType::Named {
            name: name.to_string(),
            generic_args: Vec::new(),
            is_dyn: false,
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

    /// With the pre-discovery view of every sibling in hand — which is what
    /// the stdlib's own build is handed — a base that still fails is a base
    /// that does not exist. This is the probe that used to build green:
    /// absorbing it is not "a base with no fields", it moves every own field
    /// of the class down by the number of inherited ones, and codegen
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
