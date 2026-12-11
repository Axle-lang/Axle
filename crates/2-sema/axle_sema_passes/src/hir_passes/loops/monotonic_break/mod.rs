//! Counted-loop early-exit recognition for monotonic-flag patterns.
//!
//! A body wholly wrapped in `if (!flag) { … }` is rewritten to a leading
//! `if (flag) { break; }` with the inner statements hoisted out of the wrapper,
//! so LLVM sees an explicit early-exit edge instead of a predicate it must
//! re-test every turn. LLVM has no monotonicity information: at the IR level
//! `flag` is a normal mutable variable it must assume can fall back to `false`.
//!
//! ```text
//! for (i of 0..n) { if (!converged) { …; converged = true; iter = i; } }
//! =>
//! for (i of 0..n) { if (converged) break; …; converged = true; iter = i; }
//! ```
//!
//! Entry: [`run`], every function of the program. Exit: the rewritten body, the
//! synthesised guard stamped `SyntheticReason::MonotonicBreak`. The shape gates
//! live in `pattern.rs`.
//!
//! Ordering: before `slot_class`, so the rewritten body's phi shape is settled
//! before the slot annotator looks at it, and after peephole / DCE /
//! `inline_trivial`, so a constant-folded predicate is not yet visible as
//! `Unary(LogicalNot, …)`.
//!
//! # Which loops qualify
//!
//! A `for-of` always owns its induction, so an early `break` leaves nothing
//! observable behind. A C-style `for` qualifies only when
//! [`header_owns_its_induction`] holds: `init` declares the induction
//! (`for (let i = 0; …)`), and `update` writes that same local and nothing else
//! with a read-only right-hand side, so no enclosing binding survives holding a
//! different final count. A header that reuses an enclosing `i`, or whose
//! condition or update has an observable side effect, is refused — the break
//! stops the loop the iteration after the flag flips, so those would run
//! **fewer** times.
//!
//! A `while` / `do-while` never qualifies: its induction update sits in the
//! body, outside the guard, so the body is never wholly the guard.
//!
//! # Soundness
//!
//! The body must be wholly the guard, with no side effect outside it, and the
//! flag must be provably monotonic: flipped to `true` once and never back to
//! `false`. That is what [`pattern::ForbiddenLocals`] checks — refusing any
//! local assigned a dynamic boolean or `&`-taken, and disqualifying the locals
//! a closure captures, since its out-of-line body could reset the flag unseen.
//! Any condition failing skips the rewrite, leaving the loop element by
//! element.

mod pattern;
mod rewrite;

use axle_hir::expr::{HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};

use pattern::{detect_monotonic_flag_pattern, ForbiddenLocals};
use rewrite::rewrite_body_with_break;

/// Public entry: walk every function in `program` and apply the
/// monotonic-flag → break transform in place.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        process_function(f, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

fn process_function(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    // First scan: collect every local that is assigned `false` or
    // `&`-taken anywhere in the function. Those are *non*-monotonic
    // and disqualified.
    let scanner = ForbiddenLocals::scan(&f.body);
    let mut rewriter = Rewriter {
        forbidden: &scanner,
        ids,
    };
    rewriter.visit_block(&mut f.body);
}

pub(in crate::hir_passes) struct Rewriter<'a> {
    forbidden: &'a ForbiddenLocals,
    pub(in crate::hir_passes) ids: &'a mut NodeIdAllocator,
}

impl<'a> HirVisitMut for Rewriter<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Recurse first (post-order) so nested for-ofs — Mandelbrot has
        // three levels: y / x / iter — are rewritten before the outer
        // loop. The canonical walk reaches every nested loop, including
        // those inside switch / try / synchronized bodies.
        walk_hir_stmt_mut(self, stmt);

        // A `for-of` always owns its induction, so an early `break` leaves
        // nothing observable behind. A C-style `for` qualifies only when its
        // header owns the induction too (see `header_owns_its_induction`).
        // `while` / `do-while` never qualify: their induction update sits in the
        // body, outside the `if (!flag)` guard, so the detector refuses them.
        let body = match &mut stmt.kind {
            HirStmtKind::ForOf(f) => &mut f.body,
            HirStmtKind::ForLoop(fl) if header_owns_its_induction(fl) => &mut fl.body,
            _ => return,
        };
        let Some(flag_id) = detect_monotonic_flag_pattern(body, self.forbidden) else {
            return;
        };
        rewrite_body_with_break(body, flag_id, self);
    }
}

/// `true` when breaking out of this C-style `for` early is unobservable.
///
/// The rewrite stops the loop the iteration after the flag flips, where
/// the original ran the header to exhaustion. That is only invisible when
/// the induction dies with the loop and the header touches nothing else:
///
///   * `init` declares the induction (`for (let i = 0; …)`), so no
///     enclosing binding survives holding a different final count;
///   * `update` writes that same local and nothing else — an update
///     assigning some outer variable would run fewer times.
///
/// A header that assigns a pre-existing local (`for (i = 0; …)`), or has
/// no `init` at all, is refused: the loop's exit value of `i` is
/// observable after it.
///
/// The header's `condition` is evaluated once per iteration; the early
/// break stops the loop the iteration after the flag flips, where the
/// original ran the condition to exhaustion. A condition with an observable
/// side effect (a call, a store) would therefore run **fewer** times under
/// the rewrite — a behaviour change — so a non-read-only condition is
/// refused. A read-only condition (or none) is safe: evaluating it fewer
/// times is unobservable.
fn header_owns_its_induction(fl: &axle_hir::stmt::HirForLoopStmt) -> bool {
    let Some(init) = &fl.init else {
        return false;
    };
    let HirStmtKind::VariableDecl(vd) = &init.kind else {
        return false;
    };
    if fl
        .condition
        .as_ref()
        .is_some_and(|c| !c.is_read_only_expr())
    {
        return false;
    }
    match &fl.update {
        None => true,
        Some(u) => update_writes_only(u, vd.local),
    }
}

/// `true` when `update` is an increment / assignment whose target is
/// exactly `induction` and whose value only reads. Anything else — a
/// foreign target, a call, an update whose right-hand side has an effect —
/// would run fewer times under the early break.
fn update_writes_only(
    update: &axle_hir::expr::HirExpr,
    induction: axle_hir_core::ids::LocalId,
) -> bool {
    let (target, value) = match &update.kind {
        HirExprKind::Assign(a) => (&a.target, Some(&*a.value)),
        HirExprKind::Compound(c) => (&c.target, Some(&*c.value)),
        HirExprKind::IncDec(i) => (&i.target, None),
        _ => return false,
    };
    if value.is_some_and(|v| !v.is_read_only_expr()) {
        return false;
    }
    matches!(target, HirLValue::Local(l) if *l == induction)
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LambdaId, LocalId};
    use axle_hir_core::ops::UnaryOp;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{
        HirAssignExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirUnaryExpr,
    };
    use axle_hir::program::NodeIdAllocator;
    use axle_hir::stmt::{
        HirBlock, HirElse, HirForLoopStmt, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl,
    };
    use axle_hir::visitor::HirVisitMut;

    use super::pattern::{detect_monotonic_flag_pattern, ForbiddenLocals};
    use super::{header_owns_its_induction, Rewriter};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn bool_lit(v: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(v),
        )
    }

    fn assign(target: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(target)),
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn not_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::LogicalNot,
                operand: Box::new(local_expr(id, HirType::Bool)),
            }),
        )
    }

    /// `for-of` body = `if (!flag) { flag = true; }` — canonical
    /// pattern, must trigger.
    #[test]
    fn detects_canonical_pattern() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(
            detect_monotonic_flag_pattern(&body, &f),
            Some(LocalId::new(0))
        );
    }

    /// `for-of` body has an `else` arm — disqualifies (non-monotonic
    /// shape).
    #[test]
    fn rejects_if_with_else() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let else_block = Some(HirBlock::new(vec![], sp()));
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: else_block.map(HirElse::Block),
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// `for-of` body = two statements — disqualifies (extra side
    /// effects after the if-wrapper).
    #[test]
    fn rejects_body_with_extra_stmts() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::If(if_stmt), sp()),
                assign(1, bool_lit(false)),
            ],
            sp(),
        );
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// `flag` is in the forbidden set (assigned `false` somewhere) —
    /// rejected.
    #[test]
    fn rejects_when_flag_reassigned_false() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[0], &[]); // local 0 was assigned false
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// Flag never flipped to `true` inside `then_block` — rejected
    /// (loop wouldn't escape, break is dead).
    #[test]
    fn rejects_when_flag_never_set_true() {
        let then_block = HirBlock::new(vec![assign(1, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// A flag assigned a *dynamic* boolean (`flag = (x > y)`) anywhere is
    /// non-monotonic — the value can fall back to `false`, so the rewrite
    /// would break prematurely. `ForbiddenLocals::scan` must add it to the
    /// forbidden set (only `flag = true` is monotone).
    #[test]
    fn detect_monotonic_rejects_flag_assigned_dynamic_value() {
        // `then` block: `flag = true; flag = <local 5 : bool>;`
        let then_block = HirBlock::new(
            vec![
                assign(0, bool_lit(true)),
                assign(0, local_expr(5, HirType::Bool)),
            ],
            sp(),
        );
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        // The real scan (not `for_tests`) must classify the dynamic
        // assignment as forbidden.
        let scanned = ForbiddenLocals::scan(&body);
        assert_eq!(
            detect_monotonic_flag_pattern(&body, &scanned),
            None,
            "a flag receiving a dynamic boolean must be rejected (non-monotonic)"
        );
    }

    /// A `then_block` carrying a tail `result` expression is off-shape (an
    /// `if` statement yields Unit). The detection refuses the body's own
    /// result already; it must symmetrically refuse a then-block result it
    /// would otherwise hoist.
    #[test]
    fn detect_monotonic_rejects_then_block_with_result() {
        let then_block = HirBlock::with_result(
            vec![assign(0, bool_lit(true))],
            local_expr(0, HirType::Bool),
            sp(),
        );
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(
            detect_monotonic_flag_pattern(&body, &f),
            None,
            "a then-block with a tail result must be rejected"
        );
    }

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn decl_stmt(id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("i{id}"),
                ty: HirType::I32,
                init: Some(int_lit(0)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `i = <expr>` as an update expression, targeting local `id`.
    fn update_assign(id: u32, value: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        )
    }

    fn for_loop(init: Option<HirStmt>, update: Option<HirExpr>) -> HirForLoopStmt {
        HirForLoopStmt {
            init: init.map(Box::new),
            condition: None,
            update,
            body: HirBlock::new(vec![], sp()),
            meta: Default::default(),
            bounds_prechecks: Vec::new(),
        }
    }

    /// `for (let i = 0; …; i = i + 1)` owns its induction: an early break
    /// leaves no binding behind holding a different count.
    #[test]
    fn header_owning_its_induction_qualifies() {
        let fl = for_loop(Some(decl_stmt(3)), Some(update_assign(3, int_lit(1))));
        assert!(header_owns_its_induction(&fl));
    }

    /// `for (i = 0; …)` reuses an enclosing `i`, whose value after the loop
    /// would differ once the rewrite breaks early.
    #[test]
    fn header_assigning_an_outer_local_is_refused() {
        let init = HirStmt::new(HirStmtKind::Expression(update_assign(3, int_lit(0))), sp());
        let fl = for_loop(Some(init), Some(update_assign(3, int_lit(1))));
        assert!(!header_owns_its_induction(&fl));
    }

    #[test]
    fn header_without_init_is_refused() {
        let fl = for_loop(None, Some(update_assign(3, int_lit(1))));
        assert!(!header_owns_its_induction(&fl));
    }

    /// An update writing some *other* local runs fewer times under the
    /// early break, so its effect would differ.
    #[test]
    fn header_whose_update_writes_a_foreign_local_is_refused() {
        let fl = for_loop(Some(decl_stmt(3)), Some(update_assign(9, int_lit(1))));
        assert!(!header_owns_its_induction(&fl));
    }

    /// `for (let i = 0; …; i = f())` — the call would run fewer times.
    #[test]
    fn header_whose_update_value_has_an_effect_is_refused() {
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Function(axle_hir_core::ids::FunctionId::new(0)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let fl = for_loop(Some(decl_stmt(3)), Some(update_assign(3, call)));
        assert!(!header_owns_its_induction(&fl));
    }

    /// `for (let i = 0; f(); i = i+1)` — the condition `f()` has a side
    /// effect and runs fewer times once the early break fires, so the
    /// header is refused.
    #[test]
    fn header_with_side_effecting_condition_is_refused() {
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Function(axle_hir_core::ids::FunctionId::new(0)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let mut fl = for_loop(Some(decl_stmt(3)), Some(update_assign(3, int_lit(1))));
        fl.condition = Some(call);
        assert!(!header_owns_its_induction(&fl));
    }

    /// A read-only `condition` (`!flag`) is safe under the early break —
    /// evaluating it fewer times is unobservable — so the header qualifies.
    #[test]
    fn header_with_read_only_condition_qualifies() {
        let mut fl = for_loop(Some(decl_stmt(3)), Some(update_assign(3, int_lit(1))));
        fl.condition = Some(not_local(0));
        assert!(header_owns_its_induction(&fl));
    }

    /// The whole rewrite through the visitor, on a C-style `for` whose body
    /// is exactly `if (!flag) { flag = true; }`.
    #[test]
    fn c_style_for_body_is_rewritten_with_break() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let mut fl = for_loop(Some(decl_stmt(3)), Some(update_assign(3, int_lit(1))));
        fl.body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let mut stmt = HirStmt::new(HirStmtKind::ForLoop(fl), sp());

        let forbidden = ForbiddenLocals::for_tests(&[], &[]);
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = Rewriter {
            forbidden: &forbidden,
            ids: &mut ids,
        };
        HirVisitMut::visit_stmt(&mut rw, &mut stmt);

        let HirStmtKind::ForLoop(fl) = &stmt.kind else {
            panic!("still a for-loop");
        };
        assert_eq!(fl.body.stmts.len(), 2, "break-check + hoisted assign");
        let HirStmtKind::If(check) = &fl.body.stmts[0].kind else {
            panic!("first stmt must be the break-check");
        };
        assert!(matches!(
            check.then_block.stmts.as_slice(),
            [HirStmt {
                kind: HirStmtKind::Break,
                ..
            }]
        ));
    }

    /// The same body under a header that reuses an outer induction must be
    /// left alone — the break would change `i`'s value after the loop.
    #[test]
    fn c_style_for_with_foreign_induction_is_left_alone() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let init = HirStmt::new(HirStmtKind::Expression(update_assign(3, int_lit(0))), sp());
        let mut fl = for_loop(Some(init), Some(update_assign(3, int_lit(1))));
        fl.body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let mut stmt = HirStmt::new(HirStmtKind::ForLoop(fl), sp());

        let forbidden = ForbiddenLocals::for_tests(&[], &[]);
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = Rewriter {
            forbidden: &forbidden,
            ids: &mut ids,
        };
        HirVisitMut::visit_stmt(&mut rw, &mut stmt);

        let HirStmtKind::ForLoop(fl) = &stmt.kind else {
            panic!("still a for-loop");
        };
        assert_eq!(fl.body.stmts.len(), 1, "body untouched");
        assert!(matches!(fl.body.stmts[0].kind, HirStmtKind::If(_)));
    }

    /// `rewrite_body_with_break` turns `[If(!flag, [flag=true], …)]` into
    /// `[If(flag, [Break]), flag=true]` — the break check first, then the
    /// hoisted then-statements. Exercises the mutation (not just detection).
    #[test]
    fn rewrite_monotonic_produces_break_then_hoisted_stmts() {
        use axle_hir::program::NodeIdAllocator;

        use super::rewrite::rewrite_body_with_break;
        use super::Rewriter;

        let inner_assign = assign(0, bool_lit(true));
        let then_block = HirBlock::new(vec![inner_assign], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let mut body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());

        let forbidden = ForbiddenLocals::for_tests(&[], &[]);
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = Rewriter {
            forbidden: &forbidden,
            ids: &mut ids,
        };
        rewrite_body_with_break(&mut body, LocalId::new(0), &mut rw);

        assert_eq!(body.stmts.len(), 2, "break-check + one hoisted assign");
        // First statement: `if (flag) { break; }` — a plain Local cond,
        // a single Break in its then-block, no else.
        let HirStmtKind::If(check) = &body.stmts[0].kind else {
            panic!("first rewritten stmt must be the break-check `if`");
        };
        assert!(
            matches!(check.condition.kind, HirExprKind::Local(LocalId(_))),
            "break-check condition must be the bare flag local (not negated)"
        );
        assert!(check.else_block().is_none() && check.else_if().is_none());
        assert!(matches!(
            check.then_block.stmts.as_slice(),
            [HirStmt {
                kind: HirStmtKind::Break,
                ..
            }]
        ));
        // Second statement: the hoisted `flag = true`.
        assert!(matches!(
            &body.stmts[1].kind,
            HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Assign(_))
        ));
    }

    /// Build a value-position `Closure` capturing each of `locals` by value.
    fn closure_capturing(locals: &[u32]) -> HirExpr {
        use axle_hir_core::ids::FunctionId;

        use axle_hir::expr::{Capture, CaptureMode, CaptureSource, EnvTier, HirClosure};
        let captures = locals
            .iter()
            .map(|&id| Capture {
                source: CaptureSource::Local(LocalId::new(id)),
                ty: HirType::I32,
                mode: CaptureMode::ByValueCopy,
                refcount_on_capture: false,
                nullability: Default::default(),
            })
            .collect();
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Closure(HirClosure {
                escape: Default::default(),
                fid: FunctionId::new(0),
                captures,
                env_tier: EnvTier::Stack,
            }),
        )
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    /// A closure that captures the monotonic flag's local disqualifies it:
    /// its out-of-line body could reset the flag unseen, so `scan` records
    /// the captured local and `contains` reports it forbidden.
    #[test]
    fn test_forbidden_locals_closure_capturing_flag_breaks_monotonicity() {
        let body = HirBlock::new(vec![expr_stmt(closure_capturing(&[0]))], sp());
        let f = ForbiddenLocals::scan(&body);
        assert!(
            f.contains(LocalId::new(0)),
            "a local captured by a closure must be disqualified"
        );
    }

    /// A closure capturing an *unrelated* local leaves the flag optimisable:
    /// the disqualification is scoped to the captured set, not the whole
    /// function.
    #[test]
    fn test_forbidden_locals_closure_capturing_other_local_keeps_flag_ok() {
        let body = HirBlock::new(vec![expr_stmt(closure_capturing(&[7]))], sp());
        let f = ForbiddenLocals::scan(&body);
        assert!(
            f.contains(LocalId::new(7)),
            "the captured local is itself forbidden"
        );
        assert!(
            !f.contains(LocalId::new(0)),
            "an uncaptured flag stays optimisable despite the closure"
        );
    }

    /// An opaque `Lambda` (no materialised capture set) falls back to the
    /// conservative blanket disqualification: every local is forbidden.
    #[test]
    fn test_forbidden_locals_opaque_lambda_disqualifies_every_local() {
        let lambda = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Lambda(LambdaId::new(0)),
        );
        let body = HirBlock::new(vec![expr_stmt(lambda)], sp());
        let f = ForbiddenLocals::scan(&body);
        assert!(
            f.contains(LocalId::new(0)) && f.contains(LocalId::new(42)),
            "an opaque lambda must fall back to forbidding every local"
        );
    }

    /// A flag written `false` anywhere can fall back, so `scan` must record it.
    /// The `true`-only twin shows the disqualification turns on the value written.
    #[test]
    fn test_forbidden_locals_flag_assigned_false_is_disqualified_and_true_is_not() {
        let false_body = HirBlock::new(vec![assign(0, bool_lit(false))], sp());
        assert!(
            ForbiddenLocals::scan(&false_body).contains(LocalId::new(0)),
            "a flag written `false` can fall back and must be disqualified"
        );
        let true_body = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        assert!(
            !ForbiddenLocals::scan(&true_body).contains(LocalId::new(0)),
            "a flag only ever set to `true` stays monotonic"
        );
    }

    /// `&flag` lets a callee write through a pointer this walk cannot follow, so
    /// the address-of disqualifies that local and no other.
    #[test]
    fn test_forbidden_locals_flag_whose_address_is_taken_is_disqualified() {
        let address = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::AddrOf(Box::new(local_expr(0, HirType::Bool))),
        );
        let body = HirBlock::new(vec![expr_stmt(address)], sp());
        let scanned = ForbiddenLocals::scan(&body);
        assert!(
            scanned.contains(LocalId::new(0)),
            "an address-taken flag must be disqualified"
        );
        assert!(
            !scanned.contains(LocalId::new(5)),
            "an unrelated local stays eligible"
        );
    }

    /// A compound assignment (`flag |= …`) is not a plain `flag = true`, so the
    /// flag it writes is disqualified.
    #[test]
    fn test_forbidden_locals_flag_updated_by_a_compound_is_disqualified() {
        let compound = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
                exactness: Default::default(),
                op: axle_hir_core::ops::CompoundOp::Arith(axle_hir_core::ops::ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(bool_lit(true)),
            }),
        );
        let body = HirBlock::new(vec![expr_stmt(compound)], sp());
        assert!(
            ForbiddenLocals::scan(&body).contains(LocalId::new(0)),
            "a compound write to the flag must disqualify it"
        );
    }

    /// `if (condition) { flag = true; }` as a whole `for-of` body.
    fn flag_guard(condition: HirExpr) -> HirBlock {
        let if_stmt = HirIfStmt {
            condition,
            then_block: HirBlock::new(vec![assign(0, bool_lit(true))], sp()),
            else_arm: None,
        };
        HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp())
    }

    /// A guard negated by something other than logical `!` is not the monotonic
    /// shape; the logical negation is the control.
    #[test]
    fn test_detect_rejects_a_guard_negated_by_a_non_logical_operator() {
        let forbidden = ForbiddenLocals::for_tests(&[], &[]);
        let negated_by_neg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::Neg,
                operand: Box::new(local_expr(0, HirType::Bool)),
            }),
        );
        assert_eq!(
            detect_monotonic_flag_pattern(&flag_guard(negated_by_neg), &forbidden),
            None,
            "a guard that is not a logical negation is not the monotonic shape"
        );
        assert_eq!(
            detect_monotonic_flag_pattern(&flag_guard(not_local(0)), &forbidden),
            Some(LocalId::new(0)),
            "the logical negation is the control"
        );
    }

    /// `!x` over an `i32` operand is not a flag test, whatever the flag's name.
    #[test]
    fn test_detect_rejects_a_guard_whose_operand_is_not_a_bool() {
        let forbidden = ForbiddenLocals::for_tests(&[], &[]);
        let integer_operand = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::LogicalNot,
                operand: Box::new(local_expr(0, HirType::I32)),
            }),
        );
        assert_eq!(
            detect_monotonic_flag_pattern(&flag_guard(integer_operand), &forbidden),
            None,
            "a non-bool operand is not a monotonic flag"
        );
        assert_eq!(
            detect_monotonic_flag_pattern(&flag_guard(not_local(0)), &forbidden),
            Some(LocalId::new(0)),
            "a bool operand is the control"
        );
    }

    /// Every statement of the then-arm is hoisted after the break check, in order.
    /// Dropping any of them changes what the loop does on its first flipping pass.
    #[test]
    fn test_rewrite_hoists_every_then_statement_after_the_break_check_in_order() {
        use super::rewrite::rewrite_body_with_break;

        let then_block = HirBlock::new(
            vec![assign(0, bool_lit(true)), assign(4, bool_lit(true))],
            sp(),
        );
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_arm: None,
        };
        let mut body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let forbidden = ForbiddenLocals::for_tests(&[], &[]);
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = Rewriter {
            forbidden: &forbidden,
            ids: &mut ids,
        };
        rewrite_body_with_break(&mut body, LocalId::new(0), &mut rw);

        assert_eq!(body.stmts.len(), 3, "break-check + both hoisted assigns");
        assert_eq!(
            assigned_local(&body.stmts[1]),
            Some(LocalId::new(0)),
            "the flag assignment comes first"
        );
        assert_eq!(
            assigned_local(&body.stmts[2]),
            Some(LocalId::new(4)),
            "the second then-statement is not dropped"
        );
    }

    /// The local an expression statement assigns, if it is a plain assignment.
    fn assigned_local(stmt: &HirStmt) -> Option<LocalId> {
        let HirStmtKind::Expression(e) = &stmt.kind else {
            return None;
        };
        let HirExprKind::Assign(a) = &e.kind else {
            return None;
        };
        a.target.as_local()
    }

    /// `expr` as the update of a C-style header, incrementing local `id`.
    fn incdec_of(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(id)),
                op: axle_hir_core::ops::IncDecOp::PostInc,
            }),
        )
    }

    /// `i++` is an induction step only when it writes the header's own local; an
    /// increment of an enclosing variable would run fewer times under the break.
    #[test]
    fn test_header_increment_of_a_foreign_local_is_refused() {
        let foreign = for_loop(Some(decl_stmt(3)), Some(incdec_of(9)));
        assert!(
            !header_owns_its_induction(&foreign),
            "an increment of a foreign local must keep the loop"
        );
        let own = for_loop(Some(decl_stmt(3)), Some(incdec_of(3)));
        assert!(
            header_owns_its_induction(&own),
            "an increment of the header's own induction is the control"
        );
    }
}
