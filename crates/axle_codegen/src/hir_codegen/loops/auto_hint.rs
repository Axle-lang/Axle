//! Heuristic vectorize-hint inference for loop bodies.
//!
//! LLVM's LoopVectorize cost model on x86-64 (even with AVX-512)
//! mis-judges *strided-store* loops of the form
//!
//! ```text
//!     while (cond) {
//!         arr[i] = c;       // store at non-contiguous stride
//!         i = i + s;        // stride `s` is a non-constant local
//!     }
//! ```
//!
//! The vectoriser accepts because the lane-permute cost model treats
//! AVX-512 scatter as "1 instruction", but the scatter scalarises to
//! 16-64 micro-ops in microcode — slower than the simple scalar loop.
//! clang and rustc both reject the same pattern because their
//! frontends emit i64-typed inductions + typed-array GEPs, which
//! widen IndVarSimplify's reasoning enough for the cost model to
//! reject.
//!
//! We detect the shape at codegen time and stamp
//! `@vectorize(disable)` on the loop's latch so LLVM never even
//! tries. The check is intentionally narrow:
//!
//! * Body has at most 2 statements.
//! * One is `Assign` of a constant into `arr[idx]` where `arr` and
//!   `idx` are simple locals/params.
//! * The other is `idx = idx + stride` where `stride` is a
//!   non-constant local/param (a literal stride means contiguous
//!   fill if `stride == 1`, vectorisable; we don't want to disable
//!   those).
//!
//! Anything else falls through and the source / sema-supplied hint
//! takes precedence.

use axle_hir::{
    ArithOp, HirArithBinary, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt,
    HirStmtKind, LocalId,
};

/// Index-variable identity.
#[derive(Clone, Copy, PartialEq, Eq)]
enum IdxVar {
    Local(u32),
    Param(u32),
}

/// `true` when `body` matches the strided-scatter anti-pattern that
/// trips LLVM's vectoriser cost model.
///
/// Walks `body.stmts` plus the optional trailing `body.result`
/// expression — sema lifts a final assignment-expression
/// (`sj = sj + si` as the last form in the block) onto `result`,
/// not `stmts`, so a check that only inspects `stmts` would miss
/// the inner sieve-fill loop entirely.
pub(super) fn is_strided_scatter(body: &HirBlock) -> bool {
    let total = body.stmts.len() + body.result.is_some() as usize;
    if !(2..=3).contains(&total) {
        return false;
    }
    let mut indexed_store: Option<IdxVar> = None;
    let mut index_update: Option<IdxVar> = None;
    let mut stride_is_const = false;
    let mut absorb = |class: StmtClass| -> bool {
        match class {
            StmtClass::IndexedStoreOfConst(idx) => {
                if indexed_store.is_some() {
                    return false;
                }
                indexed_store = Some(idx);
            }
            StmtClass::IndexBumpByLocal { target, by_const } => {
                if index_update.is_some() {
                    return false;
                }
                index_update = Some(target);
                stride_is_const = by_const;
            }
            StmtClass::Other => return false,
        }
        true
    };
    for stmt in &body.stmts {
        if !absorb(classify(stmt)) {
            return false;
        }
    }
    if let Some(tail) = &body.result {
        if !absorb(classify_expr(tail)) {
            return false;
        }
    }
    matches!(
        (indexed_store, index_update),
        (Some(a), Some(b)) if a == b && !stride_is_const
    )
}

enum StmtClass {
    /// `arr[idx] = <const>` — strided store of a constant.
    IndexedStoreOfConst(IdxVar),
    /// `idx = idx + stride` (or `stride + idx`).
    IndexBumpByLocal { target: IdxVar, by_const: bool },
    /// Anything else — disqualifies the loop from auto-disable.
    Other,
}

fn classify(stmt: &HirStmt) -> StmtClass {
    let HirStmtKind::Expression(e) = &stmt.kind else {
        return StmtClass::Other;
    };
    classify_expr(e)
}

/// Same as [`classify`] but accepts the bare expression — used for
/// the block's trailing-result form where sema didn't wrap it in an
/// `Expression` statement.
fn classify_expr(e: &HirExpr) -> StmtClass {
    let HirExprKind::Assign(HirAssignExpr { target, value }) = &e.kind else {
        return StmtClass::Other;
    };
    // Case 1: `arr[idx] = const` — receiver and idx are simple locals.
    if let HirLValue::Index { receiver, idx } = target {
        let receiver_is_simple =
            matches!(receiver.kind, HirExprKind::Local(_) | HirExprKind::Param(_));
        let idx_var = match &idx.kind {
            HirExprKind::Local(LocalId(id)) => IdxVar::Local(*id),
            HirExprKind::Param(p) => IdxVar::Param(p.0),
            _ => return StmtClass::Other,
        };
        if receiver_is_simple && is_const_literal(value) {
            return StmtClass::IndexedStoreOfConst(idx_var);
        }
        return StmtClass::Other;
    }
    // Case 2: `idx = idx + stride` (or `stride + idx`).
    let target_var = match target {
        HirLValue::Local(LocalId(id)) => IdxVar::Local(*id),
        HirLValue::Param(p) => IdxVar::Param(p.0),
        _ => return StmtClass::Other,
    };
    let HirExprKind::ArithBinary(HirArithBinary { op, lhs, rhs }) = &value.kind else {
        return StmtClass::Other;
    };
    if !matches!(op, ArithOp::Add) {
        return StmtClass::Other;
    }
    let lhs_var = leaf_var(lhs);
    let rhs_var = leaf_var(rhs);
    let lhs_const = is_const_literal(lhs);
    let rhs_const = is_const_literal(rhs);
    match (lhs_var, rhs_var, lhs_const, rhs_const) {
        // `idx = idx + literal` — contiguous-fill stride (literal
        // stride is vectorisable). Keep auto-disable off.
        (Some(a), _, _, true) if a == target_var => StmtClass::IndexBumpByLocal {
            target: target_var,
            by_const: true,
        },
        (_, Some(b), true, _) if b == target_var => StmtClass::IndexBumpByLocal {
            target: target_var,
            by_const: true,
        },
        // `idx = idx + stride_local` — variable stride.
        (Some(a), Some(_), false, false) if a == target_var => StmtClass::IndexBumpByLocal {
            target: target_var,
            by_const: false,
        },
        (Some(_), Some(b), false, false) if b == target_var => StmtClass::IndexBumpByLocal {
            target: target_var,
            by_const: false,
        },
        _ => StmtClass::Other,
    }
}

/// Strip the `IdxVar` identity off a leaf expression, if any.
fn leaf_var(e: &HirExpr) -> Option<IdxVar> {
    match &e.kind {
        HirExprKind::Local(LocalId(id)) => Some(IdxVar::Local(*id)),
        HirExprKind::Param(p) => Some(IdxVar::Param(p.0)),
        _ => None,
    }
}

fn is_const_literal(e: &HirExpr) -> bool {
    matches!(
        e.kind,
        HirExprKind::IntLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::NullLiteral
    )
}

/// `true` when `body` contains any nested loop. The threshold is
/// deliberately lax: even a single-statement inner loop replicated
/// `K` times for a `K`-trip outer loop is wasted IR on a memory-
/// bound workload (the dominant cost is the inner loop's DRAM
/// traffic, not the outer branch).
///
/// Walks recursively into `if` / `while` / `do-while` / nested
/// blocks so `for pass { if cond { for i { … } } }` still triggers.
/// Loop-as-expression is rare (Block-expressions host loops via
/// statements, which `stmt` already covers); the recursive `expr`
/// arm stays a conservative `false` — false negatives just leave a
/// heavy outer-loop fully unrolled, no soundness impact.
pub(in crate::hir_codegen) fn contains_heavy_inner_loop(body: &HirBlock) -> bool {
    fn block(b: &HirBlock) -> bool {
        for s in &b.stmts {
            if stmt(s) {
                return true;
            }
        }
        false
    }
    fn stmt(s: &HirStmt) -> bool {
        match &s.kind {
            HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::ForIn(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_) => true,
            HirStmtKind::If(i) => {
                block(&i.then_block)
                    || i.else_block.as_ref().map(block).unwrap_or(false)
                    || i.else_if.as_deref().map(stmt).unwrap_or(false)
            }
            HirStmtKind::Block(b) => block(b),
            _ => false,
        }
    }
    block(body)
}

/// `true` when `body` contains an indexed read `arr[v]` where `v` is
/// a local that is **not** the for-of loop induction variable —
/// signalling random / non-affine access. LLVM's default unroll
/// factor (2×) under-saturates the OoO core's load buffer for these,
/// since each load is likely to miss cache (~150 cycles on x86-64).
/// Bumping to 8× lets ~8 outstanding loads hide the DRAM latency.
///
/// The detector is intentionally narrow: the index must be a bare
/// `Local(_)`. False negatives just leave the default unroll factor;
/// false positives only cost a bit of code size at no perf risk
/// (LLVM's UnrollPass still respects legality).
pub(in crate::hir_codegen) fn has_non_affine_indexed_read(
    body: &HirBlock,
    induction: LocalId,
) -> bool {
    let mut indexed_locals: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut written_locals: std::collections::HashSet<u32> = std::collections::HashSet::new();
    collect_block(body, &mut indexed_locals, &mut written_locals);
    // Affine = the index is exactly the for-of induction. Anything
    // else (a different local — including one initialised from
    // `bigArr[i] % K` or any other compute) is treated as random.
    indexed_locals.iter().any(|id| *id != induction.0)
}

fn collect_block(
    b: &HirBlock,
    indexed: &mut std::collections::HashSet<u32>,
    written: &mut std::collections::HashSet<u32>,
) {
    for s in &b.stmts {
        collect_stmt(s, indexed, written);
    }
    if let Some(tail) = &b.result {
        collect_expr(tail, indexed, written);
    }
}

fn collect_stmt(
    s: &HirStmt,
    indexed: &mut std::collections::HashSet<u32>,
    written: &mut std::collections::HashSet<u32>,
) {
    match &s.kind {
        HirStmtKind::Expression(e) => {
            // Expression-position assigns: track lvalue write side
            // separately so `arr[v] = …` registers the *write* on the
            // lvalue local rather than treating its sub-receiver as a
            // value read.
            if let HirExprKind::Assign(a) = &e.kind {
                collect_lvalue_write(&a.target, indexed, written);
                collect_expr(&a.value, indexed, written);
                return;
            }
            if let HirExprKind::Compound(c) = &e.kind {
                collect_lvalue_write(&c.target, indexed, written);
                collect_expr(&c.value, indexed, written);
                return;
            }
            if let HirExprKind::IncDec(d) = &e.kind {
                collect_lvalue_write(&d.target, indexed, written);
                return;
            }
            collect_expr(e, indexed, written);
        }
        HirStmtKind::VariableDecl(d) => {
            // `let v = init` — the binding itself isn't a "write" in
            // the random-access sense (it's the initial bind). Walk
            // the init for nested reads.
            if let Some(init) = &d.init {
                collect_expr(init, indexed, written);
            }
        }
        HirStmtKind::If(s) => {
            collect_expr(&s.condition, indexed, written);
            collect_block(&s.then_block, indexed, written);
            if let Some(eb) = &s.else_block {
                collect_block(eb, indexed, written);
            }
            if let Some(elif) = &s.else_if {
                collect_stmt(elif, indexed, written);
            }
        }
        HirStmtKind::While(w) => {
            collect_expr(&w.condition, indexed, written);
            collect_block(&w.body, indexed, written);
        }
        HirStmtKind::DoWhile(d) => {
            collect_block(&d.body, indexed, written);
            collect_expr(&d.condition, indexed, written);
        }
        HirStmtKind::ForOf(f) => collect_block(&f.body, indexed, written),
        HirStmtKind::ForIn(f) => collect_block(&f.body, indexed, written),
        HirStmtKind::ForLoop(f) => collect_block(&f.body, indexed, written),
        HirStmtKind::Switch(s) => {
            collect_expr(&s.value, indexed, written);
            for case in &s.cases {
                collect_block(&case.body, indexed, written);
            }
            if let Some(d) = &s.default {
                collect_block(d, indexed, written);
            }
        }
        HirStmtKind::Block(b) => collect_block(b, indexed, written),
        HirStmtKind::Return(Some(e)) => collect_expr(e, indexed, written),
        HirStmtKind::Throw(e) | HirStmtKind::Free(e) => collect_expr(e, indexed, written),
        _ => {}
    }
}

fn collect_lvalue_write(
    lv: &HirLValue,
    indexed: &mut std::collections::HashSet<u32>,
    written: &mut std::collections::HashSet<u32>,
) {
    match lv {
        HirLValue::Local(LocalId(id)) => {
            written.insert(*id);
        }
        HirLValue::Index { receiver, idx } => {
            // `arr[i] = …` — the local being written is whatever
            // backs `arr` (if any); idx itself is *read*. Walk both
            // sides for nested reads.
            collect_expr(receiver, indexed, written);
            collect_expr(idx, indexed, written);
        }
        HirLValue::Field { receiver, .. } => collect_expr(receiver, indexed, written),
        HirLValue::Deref(e) => collect_expr(e, indexed, written),
        HirLValue::Param(_) | HirLValue::Error => {}
    }
}

fn collect_expr(
    e: &HirExpr,
    indexed: &mut std::collections::HashSet<u32>,
    written: &mut std::collections::HashSet<u32>,
) {
    use axle_hir::HirIndexExpr;
    match &e.kind {
        HirExprKind::Index(HirIndexExpr { receiver, idx }) => {
            // The index local — that's the one we care about. Only
            // count bare `Local(_)` indices; computed indices have
            // a more complex update profile we don't model.
            if let HirExprKind::Local(LocalId(id)) = &idx.kind {
                indexed.insert(*id);
            }
            collect_expr(receiver, indexed, written);
            collect_expr(idx, indexed, written);
        }
        HirExprKind::Assign(a) => {
            collect_lvalue_write(&a.target, indexed, written);
            collect_expr(&a.value, indexed, written);
        }
        HirExprKind::Compound(c) => {
            collect_lvalue_write(&c.target, indexed, written);
            collect_expr(&c.value, indexed, written);
        }
        HirExprKind::IncDec(d) => collect_lvalue_write(&d.target, indexed, written),
        _ => {
            // Generic recursive walk via the visitor would re-emit
            // this whole match; keep the leaf cases in-line and
            // recurse only into the sub-shapes that can host nested
            // expressions.
            walk_expr_children(e, &mut |sub| collect_expr(sub, indexed, written));
        }
    }
}

fn walk_expr_children<'a>(e: &'a HirExpr, f: &mut dyn FnMut(&'a HirExpr)) {
    match &e.kind {
        HirExprKind::Field(fd) | HirExprKind::SafeField(fd) => f(&fd.receiver),
        HirExprKind::ArithBinary(b) => {
            f(&b.lhs);
            f(&b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            f(&b.lhs);
            f(&b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            f(&b.lhs);
            f(&b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            f(&b.lhs);
            f(&b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            f(&r.lo);
            f(&r.hi);
        }
        HirExprKind::Unary(u) => f(&u.operand),
        HirExprKind::Cast(c) => f(&c.expr),
        HirExprKind::TypeCheck(t) => f(&t.expr),
        HirExprKind::Call(c) => {
            for a in &c.args {
                f(a);
            }
        }
        HirExprKind::NullCoalesce(n) => {
            f(&n.lhs);
            f(&n.rhs);
        }
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            f(&c.cond);
            f(&c.then_expr);
            f(&c.else_expr);
        }
        HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
            for x in elems {
                f(x);
            }
        }
        HirExprKind::ArrayRepeat { value, count, .. } => {
            f(value);
            f(count);
        }
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::RefcountInc(inner)
        | HirExprKind::RefcountDec(inner)
        | HirExprKind::Spawn(inner) => f(inner),
        HirExprKind::Await(a) => {
            f(&a.future);
            if let Some(t) = &a.timeout {
                f(t);
            }
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                f(p);
            }
        }
        _ => {}
    }
}

/// `true` when an outer loop's iterable is `0..K` for a small literal
/// `K` (≤ 8) — a trip count where LLVM's UnrollPass is most likely to
/// fully unroll the body and bloat the IR. Returns the trip count for
/// caller-side logging / metadata.
pub(in crate::hir_codegen) fn small_const_zero_to_n(iter: &HirExpr) -> Option<u32> {
    use axle_hir::HirRangeBinary;
    let HirExprKind::RangeBinary(HirRangeBinary {
        inclusive: false,
        lo,
        hi,
    }) = &iter.kind
    else {
        return None;
    };
    let HirExprKind::IntLiteral(0) = lo.kind else {
        return None;
    };
    let HirExprKind::IntLiteral(n) = hi.kind else {
        return None;
    };
    if (1..=8).contains(&n) {
        Some(n as u32)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirArithBinary, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId,
        HirStmt, HirStmtKind, HirType, LocalId, ParamId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn int_lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn bool_lit(b: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(b),
        )
    }

    fn assign_idx_const(arr: u32, idx: u32, value: HirExpr) -> HirStmt {
        let target = HirLValue::Index {
            receiver: Box::new(local(arr, HirType::HeapOwned(Box::new(HirType::Bool)))),
            idx: Box::new(local(idx, HirType::I32)),
        };
        let assign = HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(value),
        });
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(HirNodeId::new(0), sp(), HirType::Unit, assign)),
            sp(),
        )
    }

    fn assign_local_add(target: u32, lhs: u32, rhs: HirExpr) -> HirStmt {
        let arith = HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(local(lhs, HirType::I32)),
            rhs: Box::new(rhs),
        });
        let assign = HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(target)),
            value: Box::new(HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, arith)),
        });
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(HirNodeId::new(0), sp(), HirType::Unit, assign)),
            sp(),
        )
    }

    /// `arr[i] = true; i = i + s;` (variable stride) → matches.
    #[test]
    fn matches_strided_scatter_with_local_stride() {
        let body = HirBlock::new(
            vec![
                assign_idx_const(0, 1, bool_lit(true)),
                assign_local_add(1, 1, local(2, HirType::I32)),
            ],
            sp(),
        );
        assert!(is_strided_scatter(&body));
    }

    /// `arr[i] = true; i = i + 1;` (literal stride 1) → does NOT match
    /// — the contiguous fill is profitable to vectorise.
    #[test]
    fn skips_contiguous_fill() {
        let body = HirBlock::new(
            vec![
                assign_idx_const(0, 1, bool_lit(true)),
                assign_local_add(1, 1, int_lit(1)),
            ],
            sp(),
        );
        assert!(!is_strided_scatter(&body));
    }

    /// Body with a third unrelated statement → does NOT match.
    #[test]
    fn skips_complex_body() {
        let body = HirBlock::new(
            vec![
                assign_idx_const(0, 1, bool_lit(true)),
                assign_local_add(1, 1, local(2, HirType::I32)),
                assign_local_add(3, 3, int_lit(1)),
                // 4th stmt over the size cap.
                assign_local_add(4, 4, int_lit(1)),
            ],
            sp(),
        );
        assert!(!is_strided_scatter(&body));
    }

    /// Single-stmt body → does NOT match (need both store + bump).
    #[test]
    fn skips_one_stmt_body() {
        let body = HirBlock::new(vec![assign_idx_const(0, 1, bool_lit(true))], sp());
        assert!(!is_strided_scatter(&body));
    }

    /// Index update of a different variable than the one indexed →
    /// does NOT match.
    #[test]
    fn skips_unrelated_update() {
        let body = HirBlock::new(
            vec![
                assign_idx_const(0, 1, bool_lit(true)),
                // Updates local 5, not 1.
                assign_local_add(5, 5, local(2, HirType::I32)),
            ],
            sp(),
        );
        assert!(!is_strided_scatter(&body));
    }

    /// `Param`-typed index also matches.
    #[test]
    fn matches_param_index() {
        let target = HirLValue::Index {
            receiver: Box::new(local(0, HirType::HeapOwned(Box::new(HirType::Bool)))),
            idx: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::Param(ParamId::new(7)),
            )),
        };
        let store = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target,
                    value: Box::new(bool_lit(true)),
                }),
            )),
            sp(),
        );
        let arith = HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::Param(ParamId::new(7)),
            )),
            rhs: Box::new(local(2, HirType::I32)),
        });
        let bump = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Param(ParamId::new(7)),
                    value: Box::new(HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, arith)),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![store, bump], sp());
        assert!(is_strided_scatter(&body));
    }
}
