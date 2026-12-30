//! Strided-scatter detector.
//!
//! Identifies `arr[i] = c; i = i + s;` loop bodies where the stride
//! `s` is a non-constant local. LLVM's LoopVectorize mis-judges the
//! cost on x86-64, so this stamps the unroll directive accordingly.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ops::ArithOp;

use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirExpr, HirExprKind, HirLValue, PlaceRef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

#[derive(Clone, Copy, PartialEq, Eq)]
enum IdxVar {
    Local(LocalId),
    Param(ParamId),
}

/// The statements of a strided scatter body: one indexed store and one index
/// bump.
const SCATTER_BODY_STATEMENTS: usize = 2;

pub(super) fn is_strided_scatter(body: &HirBlock) -> bool {
    // A match consumes exactly one `IndexedStoreOfConst` and one
    // `IndexBumpByLocal` (two statements). Any third statement is an
    // `Other`, which `absorb` rejects — so only a body of exactly two
    // statements can match. A wider window would be dead.
    let total = body.stmts.len() + body.result.is_some() as usize;
    if total != SCATTER_BODY_STATEMENTS {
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
    IndexedStoreOfConst(IdxVar),
    IndexBumpByLocal { target: IdxVar, by_const: bool },
    Other,
}

fn classify(stmt: &HirStmt) -> StmtClass {
    let HirStmtKind::Expression(e) = &stmt.kind else {
        return StmtClass::Other;
    };
    classify_expr(e)
}

fn classify_expr(e: &HirExpr) -> StmtClass {
    let HirExprKind::Assign(HirAssignExpr { target, value }) = &e.kind else {
        return StmtClass::Other;
    };
    if let HirLValue::Index { receiver, idx, .. } = target {
        let receiver_is_simple =
            matches!(receiver.kind, HirExprKind::Local(_) | HirExprKind::Param(_));
        let idx_var = match &idx.kind {
            HirExprKind::Local(id) => IdxVar::Local(*id),
            HirExprKind::Param(id) => IdxVar::Param(*id),
            _ => return StmtClass::Other,
        };
        if receiver_is_simple && value.is_plain_literal() {
            return StmtClass::IndexedStoreOfConst(idx_var);
        }
        return StmtClass::Other;
    }
    let target_var = match target {
        HirLValue::Local(id) => IdxVar::Local(*id),
        HirLValue::Param(id) => IdxVar::Param(*id),
        _ => return StmtClass::Other,
    };
    let HirExprKind::ArithBinary(HirArithBinary { op, lhs, rhs, .. }) = &value.kind else {
        return StmtClass::Other;
    };
    if !matches!(op, ArithOp::Add) {
        return StmtClass::Other;
    }
    let lhs_var = lhs.as_place().and_then(leaf_var);
    let rhs_var = rhs.as_place().and_then(leaf_var);
    let lhs_const = lhs.is_plain_literal();
    let rhs_const = rhs.is_plain_literal();
    match (lhs_var, rhs_var, lhs_const, rhs_const) {
        (Some(a), _, _, true) if a == target_var => StmtClass::IndexBumpByLocal {
            target: target_var,
            by_const: true,
        },
        (_, Some(b), true, _) if b == target_var => StmtClass::IndexBumpByLocal {
            target: target_var,
            by_const: true,
        },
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

fn leaf_var(place: PlaceRef) -> Option<IdxVar> {
    match place {
        PlaceRef::Local(id) => Some(IdxVar::Local(*id)),
        PlaceRef::Param(p) => Some(IdxVar::Param(*p)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn int(n: i128) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    /// `arr[idx_local] = <value>;`
    fn indexed_store(arr: u32, idx_local: u32, value: HirExpr) -> HirStmt {
        let assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Index {
                receiver: Box::new(local(arr)),
                idx: Box::new(local(idx_local)),
                idx_signedness: IndexSignedness::Signed,
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            },
            value: Box::new(value),
        }));
        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
    }

    /// `target = target + by;`
    fn bump(target: u32, by: HirExpr) -> HirStmt {
        let add = expr(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(local(target)),
            rhs: Box::new(by),
            unified_ty: HirType::I64,
            exactness: Default::default(),
        }));
        let assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(target)),
            value: Box::new(add),
        }));
        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    #[test]
    fn test_is_strided_scatter_local_stride_is_true() {
        // `arr[i] = 7; i = i + s;` with `s` a local stride → scatter.
        let body = block(vec![indexed_store(2, 0, int(7)), bump(0, local(1))]);
        assert!(is_strided_scatter(&body));
    }

    #[test]
    fn test_is_strided_scatter_const_stride_is_false() {
        // `arr[i] = 7; i = i + 1;` — constant stride, not a scatter.
        let body = block(vec![indexed_store(2, 0, int(7)), bump(0, int(1))]);
        assert!(!is_strided_scatter(&body));
    }

    #[test]
    fn test_is_strided_scatter_single_statement_is_false() {
        let body = block(vec![indexed_store(2, 0, int(7))]);
        assert!(!is_strided_scatter(&body));
    }

    #[test]
    fn test_is_strided_scatter_three_statements_is_false() {
        // A third (Other) statement defeats the two-statement match.
        let other = HirStmt::new(HirStmtKind::Break, Span::dummy());
        let body = block(vec![indexed_store(2, 0, int(7)), bump(0, local(1)), other]);
        assert!(!is_strided_scatter(&body));
    }
}
