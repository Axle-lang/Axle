//! Which local names storage another local owns.
//!
//! `let d = h.field();` binds `d` to the buffer `h`'s field already holds, not
//! to a new one. `return d` then hands that buffer to the caller while `h`'s
//! scope-exit teardown frees it on the way out, and the caller reads — and
//! writes — a block the allocator has since handed to the next `malloc`.
//! Nothing goes red: the exit's "what may alias the result" set reads the
//! *returned expression*, finds `d`, and cannot see `h`. The relation is in
//! `d`'s declaration, one statement earlier.
//!
//! Written `return h.field();` the same program is safe, because that set sees
//! `h` in the expression it is handed. So the two spellings of one intent fell
//! on opposite sides — one leaked the receiver, the other corrupted the heap.
//! Recording the relation at the `let` makes them agree, and agreeing costs
//! what the safe spelling already costs: `h` is not released, so it leaks
//! until the callee's return is *proven* fresh (`program::returns_fresh`) or
//! the escape itself is refused. Every other conservatism in this pass errs in
//! that direction; the one it replaces did not.
//!
//! A `match` states the same relation without a `let`. A pattern binder is a
//! projection of the scrutinee: `Slot::Full(g)` reads the payload out of the
//! scrutinee's storage, so a value read through `g` may be that payload. It names
//! what a `let` of the scrutinee would:
//!
//! ```text
//!  let o = items[0];  return twin(o);           o names `items`
//!  return match items[0] { o => twin(o), };     o names `items`
//! ```
//!
//! The one binder for which it is not is a payload binder the partial move gave
//! the payload to (`HirLocal::binder_owns_payload`): the scrutinee's slot is
//! cleared for it, and what it names is no longer the scrutinee's. Seeding the
//! relation from the patterns is what lets an exit stop keeping a scrutinee
//! alive for having been scrutinised, and keep it exactly when a value still
//! names its storage.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirMatch};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_ownership::reach::Reach;

/// The walk that seeds the relation from a body's `match` patterns.
struct PatternBinders<'a> {
    aliases: Reach<LocalId>,
    /// The locals whose storage a value may name.
    named_by: &'a dyn Fn(&HirExpr) -> HashSet<LocalId>,
    /// The payload binders a partial move made the owner of what they bind.
    payload_owners: &'a HashSet<LocalId>,
}

impl PatternBinders<'_> {
    /// Record each read-only binder of `matched` as naming the storage its scrutinee
    /// names. One that is a fresh value names none.
    fn note(&mut self, matched: &HirMatch) {
        let owners = (self.named_by)(&matched.scrutinee);
        for arm in &matched.arms {
            for binder in arm.pattern.bound_locals() {
                if self.payload_owners.contains(&binder) {
                    continue;
                }
                self.aliases.record(binder, owners.iter().copied());
            }
        }
    }
}

impl HirVisit for PatternBinders<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Match(matched) = &expr.kind {
            self.note(matched);
        }
        walk_hir_expr(self, expr);
    }
}

/// The relations `body`'s patterns state before any declaration is read:
/// every pattern binder names what its scrutinee does, as `named_by` tells it, except
/// a payload binder in `payload_owners`.
pub(in super::super) fn of_pattern_binders(
    body: &HirBlock,
    payload_owners: &HashSet<LocalId>,
    named_by: &dyn Fn(&HirExpr) -> HashSet<LocalId>,
) -> Reach<LocalId> {
    let mut binders = PatternBinders {
        aliases: Reach::new(),
        named_by,
        payload_owners,
    };
    binders.visit_block(body);
    binders.aliases
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirMatchArm;
    use axle_hir::pattern::HirPattern;
    use axle_hir::stmt::{HirIfStmt, HirStmt, HirStmtKind};

    use super::*;

    const SCRUTINEE: LocalId = LocalId::new(0);
    const READER: LocalId = LocalId::new(1);
    const OWNER: LocalId = LocalId::new(2);
    const OTHER_SCRUTINEE: LocalId = LocalId::new(3);
    const NESTED_SCRUTINEE: LocalId = LocalId::new(4);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn arm_binding(binder: LocalId) -> HirMatchArm {
        HirMatchArm {
            pattern: HirPattern::Binding(binder),
            guard: None,
            body: expr(HirExprKind::IntLiteral(0)),
            span: Span::dummy(),
        }
    }

    /// `match <scrutinee> { reader => 0, owner => 0 }` as a block's value.
    fn body_matching(scrutinee: HirExprKind) -> HirBlock {
        let matched = expr(HirExprKind::Match(HirMatch {
            scrutinee: Box::new(expr(scrutinee)),
            arms: vec![arm_binding(READER), arm_binding(OWNER)],
        }));
        let mut body = HirBlock::new(Vec::new(), Span::dummy());
        body.result = Some(Box::new(matched));
        body
    }

    #[test]
    fn test_of_pattern_binders_a_reading_binder_reaches_the_scrutinee() {
        let body = body_matching(HirExprKind::Local(SCRUTINEE));
        let reach = of_pattern_binders(&body, &HashSet::from([OWNER]), &HirExpr::local_reads);
        assert_eq!(
            reach.closure_of([READER]),
            HashSet::from([READER, SCRUTINEE])
        );
    }

    #[test]
    fn test_of_pattern_binders_a_payload_owner_reaches_nothing() {
        let body = body_matching(HirExprKind::Local(SCRUTINEE));
        let reach = of_pattern_binders(&body, &HashSet::from([OWNER]), &HirExpr::local_reads);
        assert_eq!(reach.closure_of([OWNER]), HashSet::from([OWNER]));
    }

    /// A scrutinee read out of no local names no binding to keep alive.
    #[test]
    fn test_of_pattern_binders_says_nothing_of_a_computed_scrutinee() {
        let body = body_matching(HirExprKind::IntLiteral(7));
        assert!(of_pattern_binders(&body, &HashSet::new(), &HirExpr::local_reads).is_empty());
    }

    /// `match <scrutinee> { <arm> }` as an expression.
    fn match_on(scrutinee: LocalId, arms: Vec<HirMatchArm>) -> HirExpr {
        expr(HirExprKind::Match(HirMatch {
            scrutinee: Box::new(expr(HirExprKind::Local(scrutinee))),
            arms,
        }))
    }

    fn arm_matching(pattern: HirPattern) -> HirMatchArm {
        HirMatchArm {
            pattern,
            guard: None,
            body: expr(HirExprKind::IntLiteral(0)),
            span: Span::dummy(),
        }
    }

    /// A payload binder of variant 0 of an enum, as a `match` arm states it.
    fn enum_payload(binder: LocalId) -> HirPattern {
        HirPattern::EnumVariant {
            enum_ty: TypeId::new(0),
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            bindings: vec![(FieldIndex::new(0), binder)],
        }
    }

    fn statement_of(value: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(value), Span::dummy())
    }

    /// A binder inside an enum payload reads the scrutinee's storage just as a
    /// bare binder does, so it names the scrutinee.
    #[test]
    fn test_of_pattern_binders_an_enum_payload_binder_reaches_the_scrutinee() {
        let mut body = HirBlock::new(Vec::new(), Span::dummy());
        body.result = Some(Box::new(match_on(
            SCRUTINEE,
            vec![arm_matching(enum_payload(READER))],
        )));
        let reach = of_pattern_binders(&body, &HashSet::new(), &HirExpr::local_reads);
        assert_eq!(
            reach.closure_of([READER]),
            HashSet::from([READER, SCRUTINEE])
        );
    }

    /// A binder that is the scrutinee itself names nothing: a name is not its own
    /// alias, and an edge onto itself would hold an entry no exit can act on.
    #[test]
    fn test_of_pattern_binders_a_binder_of_the_scrutinee_itself_records_nothing() {
        let mut body = HirBlock::new(Vec::new(), Span::dummy());
        body.result = Some(Box::new(match_on(
            SCRUTINEE,
            vec![arm_matching(HirPattern::Binding(SCRUTINEE))],
        )));
        assert!(of_pattern_binders(&body, &HashSet::new(), &HirExpr::local_reads).is_empty());
    }

    /// Two matches over two scrutinees: each binder names the scrutinee of its own
    /// match, and never the other one.
    #[test]
    fn test_of_pattern_binders_each_match_reaches_only_its_own_scrutinee() {
        let mut body = HirBlock::new(
            vec![statement_of(match_on(
                SCRUTINEE,
                vec![arm_matching(HirPattern::Binding(READER))],
            ))],
            Span::dummy(),
        );
        body.result = Some(Box::new(match_on(
            OTHER_SCRUTINEE,
            vec![arm_matching(HirPattern::Binding(OWNER))],
        )));
        let reach = of_pattern_binders(&body, &HashSet::new(), &HirExpr::local_reads);
        assert_eq!(
            reach.closure_of([READER]),
            HashSet::from([READER, SCRUTINEE])
        );
        assert_eq!(
            reach.closure_of([OWNER]),
            HashSet::from([OWNER, OTHER_SCRUTINEE])
        );
    }

    /// A `match` nested in an arm body is a match of its own, and its binders
    /// name its scrutinee.
    #[test]
    fn test_of_pattern_binders_a_match_nested_in_an_arm_body_is_read_too() {
        let nested = match_on(
            NESTED_SCRUTINEE,
            vec![arm_matching(HirPattern::Binding(READER))],
        );
        let outer_arm = HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body: nested,
            span: Span::dummy(),
        };
        let mut body = HirBlock::new(Vec::new(), Span::dummy());
        body.result = Some(Box::new(match_on(SCRUTINEE, vec![outer_arm])));
        assert_eq!(
            of_pattern_binders(&body, &HashSet::new(), &HirExpr::local_reads).closure_of([READER]),
            HashSet::from([READER, NESTED_SCRUTINEE])
        );
    }

    /// A `match` inside a statement-position `if` is walked, so its binder is read.
    #[test]
    fn test_of_pattern_binders_a_match_inside_a_statement_if_is_read() {
        let condition = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let branch = HirIfStmt {
            condition,
            then_block: HirBlock::new(
                vec![statement_of(match_on(
                    SCRUTINEE,
                    vec![arm_matching(HirPattern::Binding(READER))],
                ))],
                Span::dummy(),
            ),
            else_arm: None,
        };
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::If(branch), Span::dummy())],
            Span::dummy(),
        );
        assert_eq!(
            of_pattern_binders(&body, &HashSet::new(), &HirExpr::local_reads).closure_of([READER]),
            HashSet::from([READER, SCRUTINEE])
        );
    }
}
