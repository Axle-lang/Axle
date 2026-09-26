//! Counted-loop early-exit recognition for monotonic-flag patterns.
//!
//! The Mandelbrot inner kernel — and any escape-style fixed-trip
//! loop — produces this shape:
//!
//! ```text
//! let escaped : bool = false;
//! for (iter of 0..N) {
//!     if (!escaped) {
//!         …
//!         if (cond) { escaped = true; }
//!         …
//!     }
//! }
//! ```
//!
//! Once `escaped` flips to `true` the loop body becomes a no-op, but
//! the loop still spends `N - escape_iter` iterations propagating
//! identical phi values through the back-edge. Modern OoO cores
//! pipeline these "shuffle iters" cheaply, but they are still wasted
//! cycles, and they scale with the trip count rather than with the work: a
//! kernel like `mandelbrot.axle` escapes early on most pixels and then spins
//! the remainder of every row's iteration space for nothing.
//!
//! LLVM doesn't transform `for { if !flag: … }` to its `break`-form
//! equivalent because the bodies have different semantics in the
//! general case (a body holding side effects *outside* the
//! `if (!flag)` guard would observe different behaviour after the
//! flag flips). The transform is sound only when the body is
//! **wholly** wrapped in the `if (!flag) { … }` guard, which
//! recognising that requires a HIR-level pattern match.
//!
//! ## Soundness gates
//!
//! The loop must be a `for-of`, or a C-style `for` whose header owns its
//! induction (`header_owns_its_induction`) — a `while` / `do-while` keeps
//! its induction update in the body, outside the `if (!flag)` guard, so
//! the body is never wholly the guard. Then, for each candidate:
//!
//!   1. Body has exactly one statement: an `if (Unary(LogicalNot,
//!      Local(flag))) { then } else <none>`. No `else` / `else_if`.
//!      No trailing `result` expression.
//!   2. `flag` is a local of type `Bool`.
//!   3. `flag` is **never** assigned `BoolLiteral(false)` anywhere in
//!      the function — once `true`, stays `true` (monotonic). The
//!      initial `let flag = false` is a `VariableDecl`, not an
//!      `Assign`, and is therefore exempt from the scan.
//!   4. `flag` is not address-of'd (`AddrOf(Local(flag))`) anywhere.
//!      Without this guard a foreign function could observe the
//!      flag mid-mutation.
//!
//! ## Rewrite
//!
//! When the gates pass, the body becomes:
//!
//! ```text
//! for (iter of 0..N) {
//!     if (flag) { break; }
//!     <inner stmts hoisted out of the if(!flag) wrapper>
//! }
//! ```
//!
//! The inner statements run identically up to and including the
//! iteration that flips the flag — every variable they assign keeps
//! its final value. Subsequent iterations exit at the new top check
//! instead of cycling through the wasted phi shuffle.
//!
//! ## Pass ordering
//!
//! Runs **before** `slot_class` so the rewritten body has its phi
//! shape settled before the slot annotator looks at it. Runs after
//! the existing peephole / DCE / inline_trivial passes so a
//! constant-folded predicate isn't visible as `Unary(LogicalNot, …)`
//! at this stage.

mod pattern;
mod rewrite;

use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    HirExprKind, HirFunction, HirLValue, HirProgram, HirStmt, HirStmtKind, NodeIdAllocator,
};

use pattern::{detect_monotonic_flag_pattern, ForbiddenLocals};
use rewrite::rewrite_body_with_break;

/// Public entry: walk every function in `program` and apply the
/// monotonic-flag → break transform in place.
pub(super) fn run(program: &mut HirProgram) {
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

pub(super) struct Rewriter<'a> {
    forbidden: &'a ForbiddenLocals,
    pub(super) ids: &'a mut NodeIdAllocator,
}

impl<'a> HirVisitMut for Rewriter<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Recurse first (post-order) so nested for-ofs — Mandelbrot has
        // three levels: y / x / iter — are rewritten before the outer
        // loop. The canonical walk reaches every nested loop, including
        // those inside switch / try / synchronized bodies.
        walk_hir_stmt_mut(self, stmt);

        // A `for-of` always owns its induction, so an early `break` leaves
        // nothing observable behind. A C-style `for` qualifies only when
        // its header owns the induction too (see `header_owns_its_induction`).
        // `while` / `do-while` never qualify: their induction update sits
        // in the body, outside the `if (!flag)` guard, so the body is never
        // wholly the guard and the detector refuses them anyway.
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
fn header_owns_its_induction(fl: &axle_hir::HirForLoopStmt) -> bool {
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
fn update_writes_only(update: &axle_hir::HirExpr, induction: axle_hir::LocalId) -> bool {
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
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::visitor::HirVisitMut;
    use axle_hir::{
        HirAssignExpr, HirBlock, HirCallTarget, HirElse, HirExpr, HirExprKind, HirForLoopStmt,
        HirIfStmt, HirLValue, HirNodeId, HirStmt, HirStmtKind, HirType, HirUnaryExpr,
        HirVariableDecl, LambdaId, LocalId, NodeIdAllocator, UnaryOp,
    };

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
    /// forbidden set (only `flag = true` is monotone). Guards LOOP_MISC F1.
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
    /// would otherwise hoist. Guards LOOP_MISC F3.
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
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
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
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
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
    /// Guards LOOP_MISC F6.
    #[test]
    fn rewrite_monotonic_produces_break_then_hoisted_stmts() {
        use axle_hir::NodeIdAllocator;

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
        use axle_hir::{Capture, CaptureMode, CaptureSource, EnvTier, FunctionId, HirClosure};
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
    /// function (the precision over the old blanket lambda bail).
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
}
