//! Resolving a bounded integer type — `i32<0..28>` — into its slot type.
//!
//! Entry: the written base and bounds, with every named constant already
//! replaced by its value ([`settle_bound_constants`]) where the program holds
//! one. Exit: [`HirType::Bounded`] over the base integer with an inclusive
//! window, or the plain base after one diagnostic.
//!
//! The three refusals are the three ways a window fails to be a set of values of
//! the base: the base is not an integer, a bound is not a number the base can
//! hold, and the two bounds leave nothing between them. Each is reported once,
//! against the type as written, so the author sees the spelling they typed.

use std::borrow::Cow;

use axle_common::IntKind;
use axle_hir_core::ty::{BoundedWindow, HirType};

use axle_ast::types::{AxleType, TypeBound};
use axle_hir::program::HirConstValue;

use super::resolve_ctx::ResolveCtx;
use super::TypePosition;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// The window as the author wrote it, kept for the diagnostics.
pub(super) struct WrittenWindow<'a> {
    pub(super) base: &'a AxleType,
    pub(super) lo: &'a TypeBound,
    pub(super) hi: &'a TypeBound,
    pub(super) inclusive: bool,
}

impl ResolveCtx<'_> {
    /// The type of a part that holds a value of its own: an element, the payload of a
    /// nullable. `void` is refused there, and a bounded integer as in
    /// [`Self::resolve_unstored`].
    pub(super) fn resolve_nested(&mut self, ty: &AxleType) -> HirType {
        self.resolve_part(ty, TypePosition::Slot)
    }

    /// The type of what a function, a task or a raw pointer hands back, `void` included.
    pub(super) fn resolve_unstored(&mut self, ty: &AxleType) -> HirType {
        self.resolve_part(ty, TypePosition::Result)
    }

    /// `ty` in a position where nothing stores into it: a bounded integer there
    /// is refused, and the base it names stands in so the tree stays walkable.
    fn resolve_part(&mut self, ty: &AxleType, position: TypePosition) -> HirType {
        let resolved = self.resolve_in(ty, position);
        if matches!(resolved, HirType::Bounded { .. }) {
            self.errors
                .push(SemanticError::window_where_nothing_checks_it(
                    &ty.to_string(),
                    self.span,
                ));
            return resolved.into_peeled_bounds();
        }
        resolved
    }

    /// The slot type `written` declares.
    pub(super) fn resolve_bounded(&mut self, written: &WrittenWindow<'_>) -> HirType {
        let base = self.resolve_nested(written.base);
        let Some(kind) = base.int_kind() else {
            self.errors.push(SemanticError::window_on_non_integer(
                &written.base.to_string(),
                self.span,
            ));
            return base;
        };
        let lo = self.bound_value(written.lo);
        let hi = self.bound_value(written.hi);
        let (Some(lo), Some(hi)) = (lo, hi) else {
            return base;
        };
        match self.window_of(written, kind, (lo, hi)) {
            Some(window) => HirType::bounded(base, window),
            None => base,
        }
    }

    /// One bound's value. A constant still named here is one the program does not
    /// hold as an integer.
    fn bound_value(&mut self, bound: &TypeBound) -> Option<i128> {
        match bound {
            TypeBound::Literal(value) => Some(*value),
            TypeBound::Constant(name) => {
                self.errors
                    .push(SemanticError::bound_not_an_integer_constant(
                        name, self.span,
                    ));
                None
            }
        }
    }

    /// The inclusive window `(lo, hi)` makes over `kind`, or `None` after the
    /// diagnostic that says why it is not one.
    fn window_of(
        &mut self,
        written: &WrittenWindow<'_>,
        kind: IntKind,
        (lo, hi): (i128, i128),
    ) -> Option<BoundedWindow> {
        let last = match written.inclusive {
            true => Some(hi),
            false => hi.checked_sub(1),
        };
        let base_name = written.base.to_string();
        let held = |value: i128| kind.contains(value);
        if !held(lo) {
            self.refuse_bound(lo, &base_name, kind);
            return None;
        }
        let Some(last) = last.filter(|value| held(*value)) else {
            self.refuse_bound(hi, &base_name, kind);
            return None;
        };
        if lo > last {
            let dots = if written.inclusive { "..=" } else { ".." };
            let rendered = format!("{}<{}{}{}>", base_name, written.lo, dots, written.hi);
            self.errors
                .push(SemanticError::empty_bounded_window(&rendered, self.span));
            return None;
        }
        Some(BoundedWindow { lo, hi: last })
    }

    fn refuse_bound(&mut self, bound: i128, base_name: &str, kind: IntKind) {
        self.errors.push(SemanticError::bound_outside_base(
            bound,
            base_name,
            kind.min(),
            kind.max(),
            self.span,
        ));
    }
}

/// `ty` with every named bound the program holds as an integer constant
/// replaced by its value, so the read-only resolver — which sees no globals —
/// decides on numbers. A name the program does not hold stays a name, and the
/// resolver refuses it.
///
/// Only a slot's own type is walked (the type itself, or the payload of a
/// nullable): a window anywhere deeper is refused by position, whatever its
/// bounds are.
pub(super) fn settle_bound_constants<'a>(ctx: &LowerCtx, ty: &'a AxleType) -> Cow<'a, AxleType> {
    match ty {
        AxleType::Bounded {
            base,
            lo,
            hi,
            inclusive,
        } if names_a_constant(lo) || names_a_constant(hi) => Cow::Owned(AxleType::Bounded {
            base: base.clone(),
            lo: Box::new(settled(ctx, lo)),
            hi: Box::new(settled(ctx, hi)),
            inclusive: *inclusive,
        }),
        AxleType::Nullable(inner) => match settle_bound_constants(ctx, inner) {
            Cow::Owned(inner) => Cow::Owned(AxleType::Nullable(Box::new(inner))),
            Cow::Borrowed(_) => Cow::Borrowed(ty),
        },
        _ => Cow::Borrowed(ty),
    }
}

fn names_a_constant(bound: &TypeBound) -> bool {
    matches!(bound, TypeBound::Constant(_))
}

/// `bound` as a literal when it names a global holding an integer.
fn settled(ctx: &LowerCtx, bound: &TypeBound) -> TypeBound {
    let TypeBound::Constant(name) = bound else {
        return bound.clone();
    };
    let held = ctx
        .naming
        .ids
        .lookup_global(name)
        .and_then(|(id, _)| ctx.program.globals.get(id.index()))
        .and_then(|global| match global.init {
            HirConstValue::Int(value) if global.ty.is_integer() => Some(value),
            HirConstValue::Int(_)
            | HirConstValue::Float(_)
            | HirConstValue::Bool(_)
            | HirConstValue::Char(_)
            | HirConstValue::Str(_) => None,
        });
    match held {
        Some(value) => TypeBound::Literal(value),
        None => bound.clone(),
    }
}
