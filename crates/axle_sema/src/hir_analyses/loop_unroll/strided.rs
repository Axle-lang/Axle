//! Strided-scatter detector — moved from
//! `axle_codegen::hir_codegen::loops::auto_hint::strided`.
//!
//! Identifies `arr[i] = c; i = i + s;` loop bodies where the stride
//! `s` is a non-constant local. LLVM's LoopVectorize mis-judges the
//! cost on x86-64, so we stamp the unroll directive accordingly.

use axle_hir::{
    ArithOp, HirArithBinary, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt,
    HirStmtKind, LocalId, PlaceRef,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum IdxVar {
    Local(u32),
    Param(u32),
}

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
            HirExprKind::Local(LocalId(id)) => IdxVar::Local(*id),
            HirExprKind::Param(p) => IdxVar::Param(p.0),
            _ => return StmtClass::Other,
        };
        if receiver_is_simple && is_const_literal(value) {
            return StmtClass::IndexedStoreOfConst(idx_var);
        }
        return StmtClass::Other;
    }
    let target_var = match target {
        HirLValue::Local(LocalId(id)) => IdxVar::Local(*id),
        HirLValue::Param(p) => IdxVar::Param(p.0),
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
    let lhs_const = is_const_literal(lhs);
    let rhs_const = is_const_literal(rhs);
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
        PlaceRef::Local(id) => Some(IdxVar::Local(id.0)),
        PlaceRef::Param(p) => Some(IdxVar::Param(p.0)),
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
