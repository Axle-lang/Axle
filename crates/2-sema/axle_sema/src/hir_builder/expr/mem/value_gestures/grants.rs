//! The right a call site grants: `mut x` for a `mut` parameter, `own x` for an
//! `own` one.
//!
//! A parameter claims a right and the caller grants exactly that one, in front
//! of the argument, when the argument is a place the caller still holds. The
//! marker is syntax only: the callee's contract already says what happens to
//! the value, so a grant lowers to the operand itself and the written marker is
//! kept here, keyed by the operand's span, until the call that receives the
//! argument judges it.
//!
//! Entry: a marker's operand at lowering, and each argument of a call whose
//! callee is declared. Exit: a refusal as data (E0798 for a grant owed and not
//! written, E0795 for one written and not claimed). A struct's `own` and `copy`
//! are the gestures of `lower`, not grants, and are read here only to be held to
//! the parameter too.
//!
//! A call through a function value, or to a trait method, has no contract the
//! caller can be held to: its arguments are neither required to carry a marker
//! nor refused one.

use std::collections::HashMap;
use std::mem;

use axle_ast::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::{ArraySize, HirExpr, HirProgram, HirType, HirTypeDef};

use super::contract::{self, DeclaredParameter};
use super::lower::ValueGesture;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// A right a caller grants at the call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgumentGrant {
    /// `mut x` — the callee may write the caller's value.
    Mutable,
    /// `own x` — the callee keeps the value and the caller stops using it.
    Owned,
}

impl ArgumentGrant {
    /// The marker as its author spells it.
    pub(crate) fn keyword(self) -> &'static str {
        match self {
            ArgumentGrant::Mutable => "mut",
            ArgumentGrant::Owned => "own",
        }
    }

    /// What a callee does with the argument it was granted this right over.
    fn verb(self) -> &'static str {
        match self {
            ArgumentGrant::Mutable => "writes",
            ArgumentGrant::Owned => "takes",
        }
    }

    /// Whether a value of type `ty` has anything this right is a right over.
    ///
    /// `mut` is asked what a `mut` parameter is: the same answer as E0797, so a
    /// type that cannot be declared `mut` cannot be granted. `own` is asked of
    /// what is handed over by a handle: an object, an array, a `Shared<T>`, a
    /// `dyn Trait`. A struct is not one of them: its `own` is a gesture with a
    /// transfer of its own, and a plain-data struct is copied by the call.
    pub(crate) fn applies_to(self, program: &HirProgram, ty: &HirType) -> bool {
        match self {
            ArgumentGrant::Mutable => {
                let enum_value = matches!(ty, HirType::User(id) if program.is_enum(*id));
                !(ty.holds_no_pointer() || ty.is_string() || enum_value)
            }
            ArgumentGrant::Owned => carries_a_handle(program, ty),
        }
    }

    /// Whether the call owes this grant for an argument of type `ty`. A type
    /// not known yet (a generic body's parameter) owes none, so the answer
    /// leans toward accepting what it cannot see.
    fn is_owed_for(self, program: &HirProgram, ty: &HirType) -> bool {
        match ty {
            HirType::TypeParam(_) | HirType::Error => false,
            _ => self.applies_to(program, ty),
        }
    }

    /// Lower the operand of `mut x` or `own x` that is not a struct's gesture.
    ///
    /// The operand is returned as it is, and the marker is noted for the call
    /// that receives it. A marker on a value with no such right, or on a
    /// temporary, is refused here.
    pub(super) fn admit(self, ctx: &mut LowerCtx, value: HirExpr, span: Span) -> HirExpr {
        if matches!(value.ty, HirType::Error) {
            return value;
        }
        if !self.applies_to(&ctx.program, &value.ty) {
            let found = ctx.pretty_type(&value.ty);
            ctx.err(SemanticError::value_gesture_on_non_struct(
                self.keyword(),
                &found,
                span,
            ));
            return value;
        }
        if !value.is_held_place() {
            ctx.err(SemanticError::call_grant_on_a_temporary(
                self.keyword(),
                span,
            ));
            return value;
        }
        match self {
            // The callee writes the value: a `let` keeps it whole, and a
            // silent copy keeps it apart from its place.
            ArgumentGrant::Mutable => ctx.refuse_write_into_a_held_value(&value, span),
            ArgumentGrant::Owned => {}
        }
        ctx.value_gestures.grants.note(value.span, self);
        value
    }
}

/// Whether a value of type `ty` is handed over by a handle that `own` names.
fn carries_a_handle(program: &HirProgram, ty: &HirType) -> bool {
    match ty {
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::Ptr(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::TypeParam(_)
        | HirType::Error => false,
        HirType::Nullable(inner) => carries_a_handle(program, inner),
        HirType::Tuple(shape) => shape.elems.iter().any(|e| carries_a_handle(program, e)),
        HirType::Array { elem, size } => match size {
            ArraySize::Dynamic => true,
            ArraySize::Static(_) => carries_a_handle(program, elem),
        },
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::TraitObject { .. } => true,
        HirType::User(id) => match program.is_inert_value_type(*id) {
            true => false,
            false => matches!(
                program.resolved_def(*id),
                Some(
                    HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } | HirTypeDef::Trait { .. }
                )
            ),
        },
    }
}

/// What the author wrote in front of one argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    Nothing,
    /// A struct's `copy a` or `own a`.
    Gesture(ValueGesture),
    Grant(ArgumentGrant),
}

impl Written {
    fn of(ctx: &LowerCtx, arg: &HirExpr) -> Self {
        if let Some(gesture) = contract::gesture_of(&ctx.value_gestures, arg) {
            return Written::Gesture(gesture);
        }
        match ctx.value_gestures.grants.grant_at(arg.span) {
            Some(grant) => Written::Grant(grant),
            None => Written::Nothing,
        }
    }

    /// The word written, when one was.
    fn keyword(self) -> Option<&'static str> {
        match self {
            Written::Nothing => None,
            Written::Gesture(gesture) => Some(gesture.keyword()),
            Written::Grant(grant) => Some(grant.keyword()),
        }
    }
}

impl DeclaredParameter {
    /// Hold what the caller wrote for `arg` to what this parameter claims.
    ///
    /// | Parameter | Nothing written | `mut` | `own` / `copy` of a struct |
    /// |---|---|---|---|
    /// | reads | accepted | E0795 | E0795 |
    /// | `mut` | E0798 for a held place | accepted | E0795 |
    /// | `own` | E0798 for a held place of a handle | E0795 | accepted |
    ///
    /// An `own` written over a handle is accepted by the `own` row.
    pub(super) fn judge(&self, ctx: &mut LowerCtx, arg: &HirExpr, callee: &str) {
        let written = Written::of(ctx, arg);
        match (self.ownership, written) {
            (OwnershipKind::Borrowed, Written::Nothing)
            | (OwnershipKind::Mutable, Written::Grant(ArgumentGrant::Mutable))
            | (OwnershipKind::Owned, Written::Grant(ArgumentGrant::Owned) | Written::Gesture(_)) => {}
            (OwnershipKind::Mutable, Written::Nothing) => {
                self.demand(ctx, ArgumentGrant::Mutable, arg, callee)
            }
            (OwnershipKind::Owned, Written::Nothing) => {
                self.demand(ctx, ArgumentGrant::Owned, arg, callee)
            }
            (
                OwnershipKind::Borrowed | OwnershipKind::Mutable | OwnershipKind::Owned,
                Written::Gesture(_) | Written::Grant(_),
            ) => self.refuse_unclaimed(ctx, written, arg.span),
        }
    }

    /// E0798 when `arg` is a place the caller still holds and carries something
    /// `grant` is a right over; a temporary has no marker to write. The type
    /// asked is the place's, not the slot's: a number boxed into a `dyn Trait`
    /// parameter hands over a fresh box and keeps the number.
    fn demand(&self, ctx: &mut LowerCtx, grant: ArgumentGrant, arg: &HirExpr, callee: &str) {
        let Some(place) = arg.held_place() else {
            return;
        };
        if !grant.is_owed_for(&ctx.program, &place.ty) {
            return;
        }
        ctx.err(SemanticError::call_grant_missing(
            grant.keyword(),
            grant.verb(),
            callee,
            &self.name,
            arg.span,
        ));
    }

    /// E0795 for a marker or gesture the parameter does not claim.
    fn refuse_unclaimed(&self, ctx: &mut LowerCtx, written: Written, at: Span) {
        let Some(word) = written.keyword() else {
            return;
        };
        let refusal = match (self.ownership, written) {
            (OwnershipKind::Borrowed, Written::Grant(ArgumentGrant::Mutable)) => {
                SemanticError::call_mut_for_a_reading_parameter(&self.name, at)
            }
            (OwnershipKind::Borrowed, _) => {
                SemanticError::call_own_for_a_reading_parameter(word, &self.name, at)
            }
            (OwnershipKind::Mutable, _) => {
                SemanticError::call_grant_for_a_mut_parameter(word, &self.name, at)
            }
            (OwnershipKind::Owned, _) => {
                SemanticError::call_grant_for_an_own_parameter(word, &self.name, at)
            }
        };
        ctx.err(refusal);
    }
}

/// The markers written so far, and whether a call has received each.
#[derive(Default)]
pub(crate) struct Grants {
    written: HashMap<Span, WrittenGrant>,
    /// The spans in the order the markers were written, so the markers no call
    /// received are reported in source order.
    order: Vec<Span>,
}

/// One marker and whether an argument list has reached it.
struct WrittenGrant {
    grant: ArgumentGrant,
    reading: Reading,
}

/// Whether a call's argument list contained a marker's operand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    Unreached,
    Reached,
}

impl Grants {
    /// Keep a marker written in front of the operand at `operand`.
    fn note(&mut self, operand: Span, grant: ArgumentGrant) {
        if self
            .written
            .insert(
                operand,
                WrittenGrant {
                    grant,
                    reading: Reading::Unreached,
                },
            )
            .is_none()
        {
            self.order.push(operand);
        }
    }

    /// Record that the argument at `operand` sits in the argument list of a
    /// call, whatever that call's callee is.
    pub(crate) fn reach(&mut self, operand: Span) {
        if let Some(written) = self.written.get_mut(&operand) {
            written.reading = Reading::Reached;
        }
    }

    /// The marker written in front of the operand at `operand`.
    fn grant_at(&self, operand: Span) -> Option<ArgumentGrant> {
        self.written.get(&operand).map(|written| written.grant)
    }

    /// The markers no call's argument list reached, leaving none behind.
    fn take_unreached(&mut self) -> Vec<(Span, ArgumentGrant)> {
        let order = mem::take(&mut self.order);
        let mut written = mem::take(&mut self.written);
        order
            .into_iter()
            .filter_map(|at| {
                let entry = written.remove(&at)?;
                match entry.reading {
                    Reading::Unreached => Some((at, entry.grant)),
                    Reading::Reached => None,
                }
            })
            .collect()
    }
}

/// E0795 for every marker written outside the argument list of a call.
pub(super) fn settle_unreached(ctx: &mut LowerCtx) {
    for (at, grant) in ctx.value_gestures.grants.take_unreached() {
        ctx.err(SemanticError::call_grant_outside_an_argument(
            grant.keyword(),
            at,
        ));
    }
}
