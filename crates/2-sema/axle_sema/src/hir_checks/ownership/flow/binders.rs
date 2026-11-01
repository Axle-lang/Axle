//! The `match` binders whose storage the scrutinee still releases.
//!
//! A pattern binding is a **projection**, not an owned copy: the arm
//! `Slot::Full(g)` loads the payload pointer out of the scrutinee's inline
//! union into `g`'s slot, and the scrutinee keeps its own tag-keyed
//! `DropEnumPayload` at scope exit. Handing `g` to a new owner therefore gives
//! one allocation two releasers — the callee, and the enum — which the flow
//! lattice cannot see as a field charge because the binder is a local, not a
//! projection expression. Collecting the binder locals whose declared type owns
//! a released resource makes that question answerable at every transfer site.
//!
//! Entry: one function's body, its local table, and the program type table (a
//! root binding's type is a `User` id whose owning variants live there). Exit:
//! the `match`-bound locals a second owner must not receive. The set is
//! function-scoped rather than per arm: a binder's type is what decides
//! membership, and the arm that binds it is the only place it is live.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLocal, HirPattern, HirProgram, HirType, HirTypeDef, LocalId,
};

use super::state::BindingKey;

/// The `match`-bound locals whose value another owner still releases.
#[derive(Default)]
pub(super) struct ScrutineeOwnedBinders {
    locals: HashSet<u32>,
}

impl ScrutineeOwnedBinders {
    /// Collect every pattern binder reachable from `body` whose declared type
    /// carries a scope-exit release.
    ///
    /// The binder's declared type is its projection's type — the variant field's
    /// for a payload binder, the field's for a struct sub-pattern, the
    /// scrutinee's for a root binding — so one lookup on the local table answers
    /// for every pattern shape.
    pub(super) fn collect(program: &HirProgram, body: &HirBlock, locals: &[HirLocal]) -> Self {
        let types: HashMap<u32, &HirType> = locals.iter().map(|l| (l.id.0, &l.ty)).collect();
        let mut collector = Collector {
            program,
            types: &types,
            out: Self::default(),
        };
        collector.visit_block(body);
        collector.out
    }

    /// `true` when `key` names one of those binders.
    pub(super) fn contains(&self, key: BindingKey) -> bool {
        matches!(key, BindingKey::Local(id) if self.locals.contains(&id))
    }
}

/// Walks every expression, collecting the bindings of each `match` pattern it
/// meets. `HirVisit` is what makes a match nested in any expression reachable
/// without a second hand-rolled traversal.
struct Collector<'a> {
    program: &'a HirProgram,
    types: &'a HashMap<u32, &'a HirType>,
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
        let Some(ty) = self.types.get(&local.0) else {
            return;
        };
        if binder_owns_released_storage(ty, self.program) {
            self.out.locals.insert(local.0);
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
