//! The `match` binders whose storage the scrutinee still releases, and the
//! ones the payload-move model took over.
//!
//! A pattern binding is a **projection**, not an owned copy: the arm
//! `Slot::Full(g)` loads the payload pointer out of the scrutinee's inline
//! union into `g`'s slot, and the scrutinee keeps its own tag-keyed
//! `DropEnumPayload` at scope exit. Handing `g` to a new owner therefore gives
//! one allocation two releasers — the callee, and the enum — which the flow
//! lattice cannot see as a field charge because the binder is a local, not a
//! projection expression.
//!
//! A binder `hir_passes::payload_binder_move` stamped
//! [`HirLocal::binder_owns_payload`] is the exception: sema moved the payload
//! out of the scrutinee's union for that arm, so the binder is the one owner
//! and a transfer is the whole release. Only the remaining binders — a root
//! binding, a struct sub-pattern, a scrutinee the pass could not prove it
//! filed — are collected here, and one of those handed on is still E0502.
//!
//! Entry: one function's body, its local table, and the program type table (a
//! root binding's type is a `User` id whose owning variants live there). Exit:
//! the `match`-bound locals a second owner must not receive, plus every owning
//! binder so a transfer leaves a `Consumed` state behind. The set is
//! function-scoped rather than per arm: a binder's type is what decides
//! membership, and the arm that binds it is the only place it is live.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::pattern::HirPattern;
use axle_hir::program::{HirLocal, HirProgram, HirTypeDef};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::state::BindingKey;

/// The `match` binders the scrutinee still releases, the ones the payload-move
/// model took over, and the enum locals those moves leave partially dead.
#[derive(Default)]
pub(super) struct ScrutineeOwnedBinders {
    /// Every binder whose declared type carries a scope-exit release.
    binders: HashSet<LocalId>,
    /// The ones the payload-move model took over: their union slot is cleared
    /// and the binder owns the release, so a transfer is not a second one.
    taken_over: HashSet<LocalId>,
    /// The enum locals a stamped binder moves a payload out of
    /// ([`HirLocal::payload_moved_out`]): after the moving arm, the slot behind
    /// the value's tag is cleared and any later read of the local is refused.
    moved_scrutinees: HashSet<LocalId>,
}

impl ScrutineeOwnedBinders {
    /// Collect every pattern binder reachable from `body` whose declared type
    /// carries a scope-exit release, split by the payload-move stamp.
    ///
    /// The binder's declared type is its projection's type — the variant field's
    /// for a payload binder, the field's for a struct sub-pattern, the
    /// scrutinee's for a root binding — so one lookup on the local table answers
    /// for every pattern shape.
    pub(super) fn collect(program: &HirProgram, body: &HirBlock, locals: &[HirLocal]) -> Self {
        let types: HashMap<LocalId, &HirType> = locals.iter().map(|l| (l.id, &l.ty)).collect();
        let mut collector = Collector {
            program,
            types: &types,
            out: Self {
                binders: HashSet::new(),
                taken_over: locals
                    .iter()
                    .filter(|l| l.binder_owns_payload)
                    .map(|l| l.id)
                    .collect(),
                moved_scrutinees: locals
                    .iter()
                    .filter(|l| l.payload_moved_out)
                    .map(|l| l.id)
                    .collect(),
            },
        };
        collector.visit_block(body);
        collector.out
    }

    /// `true` when `key` names a binder whose payload the scrutinee still
    /// releases.
    pub(super) fn contains(&self, key: BindingKey) -> bool {
        matches!(
            key,
            BindingKey::Local(id) if self.binders.contains(&id) && !self.taken_over.contains(&id)
        )
    }

    /// `true` when `key` names any owning binder, taken over or not. Used to
    /// give a binder the `LiveOwned` entry a `let` would have seeded, so the
    /// first transfer can be charged and the next read is E0501.
    pub(super) fn is_binder(&self, key: BindingKey) -> bool {
        matches!(key, BindingKey::Local(id) if self.binders.contains(&id))
    }

    /// `true` when `local` is a binder the payload-move model took over — the
    /// arm hands it to a new owner, so the match over its scrutinee performs
    /// the move.
    pub(super) fn is_taken_over(&self, local: LocalId) -> bool {
        self.taken_over.contains(&local)
    }

    /// `true` when `local` is an enum local a stamped binder moves a payload
    /// out of, so later uses read a cleared slot.
    pub(super) fn scrutinee_moved(&self, local: LocalId) -> bool {
        self.moved_scrutinees.contains(&local)
    }
}

/// Walks every expression, collecting the bindings of each `match` pattern it
/// meets. `HirVisit` is what makes a match nested in any expression reachable
/// without a second hand-rolled traversal.
struct Collector<'a> {
    program: &'a HirProgram,
    types: &'a HashMap<LocalId, &'a HirType>,
    out: ScrutineeOwnedBinders,
}

impl Collector<'_> {
    fn pattern(&mut self, pattern: &HirPattern) {
        match pattern {
            HirPattern::Binding(local) => self.note(*local),
            HirPattern::EnumVariant { bindings, .. } => {
                for (_, local) in bindings {
                    self.note(*local);
                }
            }
            HirPattern::Struct { fields, .. } => {
                for (_, sub) in fields {
                    self.pattern(sub);
                }
            }
            HirPattern::Or(branches) => {
                for branch in branches {
                    self.pattern(branch);
                }
            }
            // Enumerated, no wildcard: a pattern shape that grows a binder
            // must be routed here before it can slip past the projection rule.
            HirPattern::Wildcard
            | HirPattern::IntLiteral(_)
            | HirPattern::BoolLiteral(_)
            | HirPattern::CharLiteral(_)
            | HirPattern::StringLiteral { .. }
            | HirPattern::NullLiteral
            | HirPattern::IntRange { .. }
            | HirPattern::ConstEq { .. }
            | HirPattern::Unsupported(_) => {}
        }
    }

    fn note(&mut self, local: LocalId) {
        let Some(ty) = self.types.get(&local) else {
            return;
        };
        if binder_owns_released_storage(ty, self.program) {
            self.out.binders.insert(local);
        }
    }
}

impl HirVisit for Collector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Match(m) = &expr.kind {
            for arm in &m.arms {
                self.pattern(&arm.pattern);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// `true` for a type whose binding gets a scope-exit release.
///
/// The union of the release predicates rather than one of them: a payload
/// binder is classified by [`HirType::enum_payload_owns_resource`], while a
/// root or struct binder carries the scrutinee / field type and can be any
/// shape `drop_insertion` releases. A binder absent from this predicate is one
/// whose second owner frees nothing the scrutinee also frees.
fn binder_owns_released_storage(ty: &HirType, program: &HirProgram) -> bool {
    ty.enum_payload_owns_resource()
        || ty.names_heap_storage()
        || ty.is_strong_refcounted()
        || matches!(ty, HirType::HeapWeak(_))
        || owning_enum_value(ty, program)
}

/// `true` when `ty` is an enum value with at least one owning payload variant —
/// the `binder_owns_released_storage` answer for a root binding, whose declared
/// type is the scrutinee's and therefore not a payload field type.
fn owning_enum_value(ty: &HirType, program: &HirProgram) -> bool {
    let ty = match ty {
        HirType::Nullable(inner) => inner.as_ref(),
        other => other,
    };
    let HirType::User(id) = ty else {
        return false;
    };
    // `program.types` is ordered by `TypeId` (`push_type` mints ids in
    // registration order), the lookup `pattern_variant::enum_def` makes.
    program
        .types
        .get(id.0 as usize)
        .is_some_and(|(_, def)| match def {
            HirTypeDef::Enum { variants, .. } => variants
                .iter()
                .any(|v| v.fields.iter().any(|t| t.enum_payload_owns_resource())),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => false,
        })
}
