//! Per-function termination / forward-progress analysis.
//!
//! Targets `willreturn` / `mustprogress`. Populates
//! [`HirProgram::termination`] with a [`TerminationInfo`] per
//! function so codegen can attach the matching LLVM attribute.
//!
//! ## `will_return`
//!
//! Conservative — `true` iff the body contains:
//!
//!   * no `while` / `do-while` / `for-loop` / `for-of` statement (any
//!     loop is potentially infinite without a trip-count proof), and
//!   * no direct recursive call to its own `FunctionId` (direct
//!     recursion can be unbounded; mutual recursion is conservatively
//!     accepted, as proving it bounded needs a fixed-point pass).
//!
//! ## `must_progress` — decoupled from `will_return`
//!
//! LLVM `mustprogress` is sound on a function whose every loop makes
//! forward progress, **even when the function is not proven to return**.
//! A wrong `mustprogress` lets the optimiser DELETE a genuinely
//! infinite, side-effect-free loop and fall through — a miscompile — so
//! the flag is set only when EVERY loop in the body is a
//! **proven-bounded counted `for`** and there is no self-recursion:
//!
//!   * counted `for (let i = init; i < bound; i = i + 1)` — the
//!     induction is loop-owned (declared in `init`), advances by exactly
//!     ±1 toward a loop-invariant `bound` with a **strict** comparison.
//!     `i` therefore reaches `bound` before the type width can wrap
//!     (`bound` is representable, so `i == bound` never overflows), and
//!     the loop terminates.
//!   * strictly `<` paired with `+1`, or strictly `>` paired with `-1`,
//!     only — `<=` is rejected (a bound at the type maximum would let
//!     `i` wrap past it and spin forever, the wrapping-arithmetic hazard
//!     the value-range analyses guard against). The unit step may be
//!     written `i++`, `i += 1`, or `i = i + 1` (and the `--` / `-1`
//!     mirrors).
//!
//! Any `while` / `do-while` / `for-of`, any `for` that fails the counted
//! proof, any direct self-call, or **any call inside a loop body** keeps
//! `must_progress` at the safe default (`= will_return`). The call clause
//! matters: this pass does not prove callees return, so a bounded loop
//! whose body calls a function that never returns would hang without
//! progress — claiming `mustprogress` there is UB (the optimiser may
//! delete the "terminating" loop). Pure counted loops (no calls — exactly
//! the vectorisable ones) keep the attribute; loops carrying a call drop
//! it (they don't vectorise, so the loss costs nothing).

use std::collections::HashSet;

use axle_hir::analysis::TerminationInfo;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, CmpOp, CompoundOp, FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind,
    HirForLoopStmt, HirFunction, HirLValue, HirProgram, HirStmt, HirStmtKind, IncDecOp, LocalId,
    ParamId,
};

pub(crate) fn compute(program: &mut HirProgram) {
    let mut entries = Vec::new();
    for f in program.iter_user_functions() {
        let info = classify(f);
        if info != TerminationInfo::default() {
            entries.push((f.id, info));
        }
    }
    for (id, info) in entries {
        program.termination.insert(id, info);
    }
}

fn classify(f: &HirFunction) -> TerminationInfo {
    let addr_taken = collect_addr_taken(&f.body);
    let mut walker = TerminationWalker {
        own_id: f.id,
        addr_taken: &addr_taken,
        has_loop: false,
        has_self_call: false,
        has_unproven_loop: false,
        loop_depth: 0,
        call_in_loop: false,
    };
    walker.visit_block(&f.body);
    let will_return = !walker.has_loop && !walker.has_self_call;
    // `must_progress` is allowed to exceed `will_return`: a bounded
    // counted loop makes forward progress even though the function is not
    // proven to return. It stays conservative — any unproven loop, any
    // direct self-recursion, or any call inside a loop body pins it back
    // to the safe default (which for a loop-free / non-recursive body
    // coincides with `will_return`). The call clause is load-bearing: a
    // callee that never returns would hang a bounded loop, and this pass
    // does not prove callees return, so a loop containing a call is not
    // provably progressing.
    let must_progress = !walker.has_self_call && !walker.has_unproven_loop && !walker.call_in_loop;
    TerminationInfo {
        will_return,
        must_progress,
    }
}

/// A scalar binding root — the only lvalues whose whole value a plain
/// `x = …` / `x++` rebinds. `Field` / `Index` / `Deref` writes reach
/// *through* a pointer and never rebind an integer induction / bound, so
/// they are irrelevant to the counted-loop proof.
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
enum Root {
    Local(LocalId),
    Param(ParamId),
}

fn lvalue_root(lv: &HirLValue) -> Option<Root> {
    match lv {
        HirLValue::Local(id) => Some(Root::Local(*id)),
        HirLValue::Param(id) => Some(Root::Param(*id)),
        _ => None,
    }
}

struct TerminationWalker<'a> {
    own_id: FunctionId,
    addr_taken: &'a HashSet<Root>,
    has_loop: bool,
    has_self_call: bool,
    has_unproven_loop: bool,
    /// Nesting depth of the loops currently being descended (0 outside any
    /// loop). A call reached at depth > 0 sits inside a loop body.
    loop_depth: u32,
    /// A call appears inside some loop body. This analysis cannot prove
    /// the callee returns, so a bounded counted `for` whose body calls
    /// anything might never make progress (the callee could loop forever)
    /// — it must not lift `must_progress` above `will_return`.
    call_in_loop: bool,
}

impl TerminationWalker<'_> {
    /// Record loop presence, and whether this specific loop is proven to
    /// make forward progress (a bounded counted `for`); every other loop
    /// kind is unproven and pins `must_progress` to the safe default.
    fn classify_loop(&mut self, kind: &HirStmtKind) {
        let is_loop = matches!(
            kind,
            HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
        );
        if !is_loop {
            return;
        }
        self.has_loop = true;
        let proven = matches!(
            kind,
            HirStmtKind::ForLoop(fl) if is_bounded_counted_for(fl, self.addr_taken)
        );
        if !proven {
            self.has_unproven_loop = true;
        }
    }
}

impl HirVisit for TerminationWalker<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.classify_loop(&stmt.kind);
        // Descend through the canonical walker so a nested loop (e.g. a
        // `while (true)` inside an otherwise-bounded `for`) is seen too —
        // it flips `has_unproven_loop` and the whole function stays safe.
        // Track loop nesting so a call anywhere inside a loop body (or its
        // header) is seen as a progress hazard.
        let is_loop = matches!(
            stmt.kind,
            HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
        );
        if is_loop {
            self.loop_depth += 1;
            walk_hir_stmt(self, stmt);
            self.loop_depth -= 1;
        } else {
            walk_hir_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::Function(fid) = &c.target {
                if *fid == self.own_id {
                    self.has_self_call = true;
                }
            }
            // A call inside a loop is a progress hazard: the callee may
            // never return, hanging the loop. We cannot prove otherwise,
            // so it bars `must_progress` from exceeding `will_return`.
            if self.loop_depth > 0 {
                self.call_in_loop = true;
            }
        }
        // Recurse into every operand-bearing variant (Field / Index /
        // StructInit / ArrayInit / Cast / NullCoalesce / …) so a self-call
        // buried in `a[f()]` or `MyStruct { x: f() }` is still seen — missing
        // it would wrongly stamp `willreturn` on a recursive function.
        walk_hir_expr(self, expr);
    }
}

/// Loop-direction of a counted `for`: the sign of its unit step.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Dir {
    Up,
    Down,
}

/// `true` when `fl` is a counted `for` proven to terminate: a loop-owned
/// induction stepped by exactly ±1 toward a loop-invariant bound under a
/// strict comparison. See the module `//!` for the soundness argument.
fn is_bounded_counted_for(fl: &HirForLoopStmt, addr_taken: &HashSet<Root>) -> bool {
    let Some(iv) = induction_local(fl) else {
        return false;
    };
    // A taken address opens a store channel this structural check cannot
    // follow — a body call could rebind `i` through the pointer.
    if addr_taken.contains(&Root::Local(iv)) {
        return false;
    }
    let Some((dir, bound)) = condition_dir_and_bound(fl, iv) else {
        return false;
    };
    if !update_is_unit_step(fl, iv, dir) {
        return false;
    }
    let written = collect_written_roots(&fl.body);
    // The induction must advance only through the header update, and the
    // bound must not move under the loop, or monotone progress is lost.
    !written.contains(&Root::Local(iv)) && bound_is_invariant(bound, addr_taken, &written)
}

/// The loop-owned induction local: `for (let i = …; …)`. A header that
/// reuses an enclosing binding (`for (i = 0; …)`) or omits `init` is
/// refused — its induction is not provably confined to the loop.
fn induction_local(fl: &HirForLoopStmt) -> Option<LocalId> {
    let init = fl.init.as_ref()?;
    match &init.kind {
        HirStmtKind::VariableDecl(vd) => Some(vd.local),
        _ => None,
    }
}

/// The loop direction and bound expression when the condition is a strict
/// `i < bound` (`Up`) or `i > bound` (`Down`) with `i` the induction on
/// the left. `<=` / `>=` are refused: a bound at the type extremum would
/// wrap past it and never falsify the guard.
fn condition_dir_and_bound(fl: &HirForLoopStmt, iv: LocalId) -> Option<(Dir, &HirExpr)> {
    let cond = fl.condition.as_ref()?;
    let HirExprKind::CmpBinary(cb) = &cond.kind else {
        return None;
    };
    if !matches!(&cb.lhs.kind, HirExprKind::Local(l) if *l == iv) {
        return None;
    }
    match cb.op {
        CmpOp::Less => Some((Dir::Up, &cb.rhs)),
        CmpOp::Greater => Some((Dir::Down, &cb.rhs)),
        _ => None,
    }
}

/// `true` when the header update advances `iv` by exactly +1 (`Up`) or
/// −1 (`Down`) and touches nothing else. Accepts `i++` / `i += 1` /
/// `i = i + 1` (and the decrement mirrors).
fn update_is_unit_step(fl: &HirForLoopStmt, iv: LocalId, dir: Dir) -> bool {
    let Some(update) = fl.update.as_ref() else {
        return false;
    };
    match &update.kind {
        HirExprKind::IncDec(d) => targets_local(&d.target, iv) && incdec_matches(d.op, dir),
        HirExprKind::Compound(c) => {
            targets_local(&c.target, iv)
                && matches!(
                    (c.op, dir),
                    (CompoundOp::Arith(ArithOp::Add), Dir::Up)
                        | (CompoundOp::Arith(ArithOp::Sub), Dir::Down)
                )
                && is_int_one(&c.value)
        }
        HirExprKind::Assign(a) => {
            targets_local(&a.target, iv) && assign_is_unit_step(&a.value, iv, dir)
        }
        _ => false,
    }
}

fn targets_local(lv: &HirLValue, iv: LocalId) -> bool {
    matches!(lv, HirLValue::Local(l) if *l == iv)
}

fn incdec_matches(op: IncDecOp, dir: Dir) -> bool {
    match dir {
        Dir::Up => matches!(op, IncDecOp::PreInc | IncDecOp::PostInc),
        Dir::Down => matches!(op, IncDecOp::PreDec | IncDecOp::PostDec),
    }
}

fn is_int_one(e: &HirExpr) -> bool {
    e.as_int_literal() == Some(1)
}

/// `i = i + 1` (`Up`) or `i = i - 1` (`Down`), with `i` the induction.
/// `Add` is commutative so `1 + i` is accepted; `Sub` is not, so only
/// `i - 1` counts (`1 - i` would flip direction).
fn assign_is_unit_step(value: &HirExpr, iv: LocalId, dir: Dir) -> bool {
    let HirExprKind::ArithBinary(b) = &value.kind else {
        return false;
    };
    let lhs_iv = matches!(&b.lhs.kind, HirExprKind::Local(l) if *l == iv);
    let rhs_iv = matches!(&b.rhs.kind, HirExprKind::Local(l) if *l == iv);
    match (b.op, dir) {
        (ArithOp::Add, Dir::Up) => (lhs_iv && is_int_one(&b.rhs)) || (rhs_iv && is_int_one(&b.lhs)),
        (ArithOp::Sub, Dir::Down) => lhs_iv && is_int_one(&b.rhs),
        _ => false,
    }
}

/// `true` when the bound cannot move while the loop runs: a literal, or a
/// scalar binding that is neither address-taken nor rebound in the body.
/// A moving bound (`for (…; i < n; …) { n = n + 1; }`) would outrun the
/// induction and never terminate.
fn bound_is_invariant(
    bound: &HirExpr,
    addr_taken: &HashSet<Root>,
    written: &HashSet<Root>,
) -> bool {
    match &bound.kind {
        HirExprKind::IntLiteral(_) => true,
        HirExprKind::Local(_) | HirExprKind::Param(_) => {
            let root = match &bound.kind {
                HirExprKind::Local(l) => Root::Local(*l),
                HirExprKind::Param(p) => Root::Param(*p),
                _ => return false,
            };
            !addr_taken.contains(&root) && !written.contains(&root)
        }
        _ => false,
    }
}

/// Every scalar binding whose address is taken anywhere in `body`.
fn collect_addr_taken(body: &HirBlock) -> HashSet<Root> {
    let mut c = AddrCollector {
        roots: HashSet::new(),
    };
    c.visit_block(body);
    c.roots
}

struct AddrCollector {
    roots: HashSet<Root>,
}

impl HirVisit for AddrCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            match &inner.kind {
                HirExprKind::Local(id) => {
                    self.roots.insert(Root::Local(*id));
                }
                HirExprKind::Param(id) => {
                    self.roots.insert(Root::Param(*id));
                }
                _ => {}
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Every scalar binding directly rebound (`x = …` / `x += …` / `x++`)
/// anywhere in `body`. Writes *through* a `Field` / `Index` lvalue root
/// are ignored — they cannot rebind an integer induction / bound.
fn collect_written_roots(body: &HirBlock) -> HashSet<Root> {
    let mut c = WriteCollector {
        roots: HashSet::new(),
    };
    c.visit_block(body);
    c.roots
}

struct WriteCollector {
    roots: HashSet<Root>,
}

impl HirVisit for WriteCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(lv) = expr.lvalue_write_target() {
            if let Some(root) = lvalue_root(lv) {
                self.roots.insert(root);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirArithBinary, HirAssignExpr, HirCallExpr, HirCmpBinary, HirIncDecExpr, HirLoopMeta,
        HirNodeId, HirType, HirVariableDecl, HirWhileStmt, ScalarSignedness,
    };

    fn sp() -> Span {
        Span::dummy()
    }

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn int_lit(v: i64) -> HirExpr {
        node(HirExprKind::IntLiteral(v))
    }

    fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
        }))
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
        }))
    }

    fn incdec(id: u32) -> HirExpr {
        node(HirExprKind::IncDec(HirIncDecExpr {
            target: HirLValue::Local(LocalId::new(id)),
            op: IncDecOp::PostInc,
        }))
    }

    fn assign(id: u32, value: HirExpr) -> HirExpr {
        node(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(id)),
            value: Box::new(value),
        }))
    }

    fn decl_i(id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("i{id}"),
                ty: HirType::I32,
                init: Some(int_lit(0)),
                mutability: axle_ast::Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// A counted `for (let i = 0; i < bound; update) { body }`.
    fn counted_for(bound: HirExpr, update: HirExpr, body: Vec<HirStmt>) -> HirForLoopStmt {
        HirForLoopStmt {
            init: Some(Box::new(decl_i(0))),
            condition: Some(cmp(CmpOp::Less, local(0), bound)),
            update: Some(update),
            body: HirBlock::new(body, sp()),
            meta: HirLoopMeta::default(),
        }
    }

    fn func(body: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(body, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, sp())
    }

    /// The full happy path through `classify`: a function whose only loop
    /// is a bounded `for (let i = 0; i < n; i++)` must be stamped
    /// `must_progress = true` even though `will_return` stays false
    /// (the loop denies the will-return proof).
    #[test]
    fn test_classify_bounded_counted_for_progresses_without_will_return() {
        let fl = counted_for(local(5), incdec(0), vec![]);
        let f = func(vec![stmt(HirStmtKind::ForLoop(fl))]);
        let info = classify(&f);
        assert!(!info.will_return, "a loop denies the will-return proof");
        assert!(
            info.must_progress,
            "a bounded counted for makes forward progress"
        );
    }

    /// `i = i + 1` update — the canonical Axle idiom — must also count as
    /// a unit step.
    #[test]
    fn test_classify_counted_for_assign_step_progresses() {
        let fl = counted_for(local(5), assign(0, add(local(0), int_lit(1))), vec![]);
        let f = func(vec![stmt(HirStmtKind::ForLoop(fl))]);
        assert!(classify(&f).must_progress);
    }

    /// `while (true) {}` with no observable effect is genuinely infinite:
    /// `must_progress` MUST stay false, or LLVM would delete the loop.
    #[test]
    fn test_classify_while_true_empty_is_not_progressing() {
        let w = HirWhileStmt {
            condition: node(HirExprKind::BoolLiteral(true)),
            body: HirBlock::new(vec![], sp()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        };
        let f = func(vec![stmt(HirStmtKind::While(w))]);
        let info = classify(&f);
        assert!(!info.will_return);
        assert!(
            !info.must_progress,
            "an infinite side-effect-free loop must never be stamped progressing"
        );
    }

    /// A bounded `for` whose bound is rebound in the body (`n = n + 1`)
    /// can outrun the induction — not provably terminating.
    #[test]
    fn test_classify_counted_for_moving_bound_is_not_progressing() {
        let bump_n = stmt(HirStmtKind::Expression(assign(
            9,
            add(local(9), int_lit(1)),
        )));
        let fl = counted_for(local(9), incdec(0), vec![bump_n]);
        let f = func(vec![stmt(HirStmtKind::ForLoop(fl))]);
        assert!(!classify(&f).must_progress);
    }

    /// `for (let i = 0; i <= n; i++)` — a non-strict bound at the type
    /// maximum wraps past it forever. Rejected.
    #[test]
    fn test_classify_counted_for_non_strict_le_is_not_progressing() {
        let mut fl = counted_for(local(5), incdec(0), vec![]);
        fl.condition = Some(cmp(CmpOp::LessEq, local(0), local(5)));
        let f = func(vec![stmt(HirStmtKind::ForLoop(fl))]);
        assert!(!classify(&f).must_progress);
    }

    /// A bounded outer `for` that nests a `while (true)` must fall back to
    /// the safe default — the inner loop is unproven.
    #[test]
    fn test_classify_bounded_for_nesting_infinite_while_is_not_progressing() {
        let w = HirWhileStmt {
            condition: node(HirExprKind::BoolLiteral(true)),
            body: HirBlock::new(vec![], sp()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        };
        let fl = counted_for(local(5), incdec(0), vec![stmt(HirStmtKind::While(w))]);
        let f = func(vec![stmt(HirStmtKind::ForLoop(fl))]);
        assert!(!classify(&f).must_progress);
    }

    /// A bounded `for` whose body calls another function must NOT be
    /// stamped `must_progress`: the callee could never return, hanging the
    /// loop, and this pass does not prove callees return. Claiming
    /// progress there is UB (LLVM could delete the "terminating" loop).
    #[test]
    fn test_classify_bounded_for_with_call_in_body_is_not_progressing() {
        let call = node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(99)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }));
        let fl = counted_for(
            local(5),
            incdec(0),
            vec![stmt(HirStmtKind::Expression(call))],
        );
        let f = func(vec![stmt(HirStmtKind::ForLoop(fl))]);
        assert!(
            !classify(&f).must_progress,
            "a call inside a bounded loop bars must_progress — the callee may not return"
        );
    }

    /// A loop-free non-recursive body keeps `must_progress == will_return`
    /// (both true) — the decoupling never regresses the base case.
    #[test]
    fn test_classify_loop_free_body_keeps_both_true() {
        let f = func(vec![stmt(HirStmtKind::Return(Some(int_lit(0))))]);
        let info = classify(&f);
        assert!(info.will_return && info.must_progress);
    }

    /// A bound whose address is taken is an untrackable store channel —
    /// the counted proof must refuse it.
    #[test]
    fn test_classify_counted_for_addr_taken_bound_is_not_progressing() {
        let take_addr = stmt(HirStmtKind::Expression(node(HirExprKind::AddrOf(
            Box::new(local(5)),
        ))));
        let fl = counted_for(local(5), incdec(0), vec![]);
        let f = func(vec![take_addr, stmt(HirStmtKind::ForLoop(fl))]);
        assert!(!classify(&f).must_progress);
    }
}
