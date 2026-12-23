//! The block an array literal lowers to, and the value such a block yields.
//!
//! A literal whose elements are pointers is not one node: lowering binds the
//! buffer, fills it slot by slot, and yields a binding of it.
//!
//! Entry: a value-position `Block`. Exit: the initialiser its tail resolves to
//! through the block's own bindings, and whether the block does nothing but
//! allocate and fill — the two questions a reader asks before treating the
//! block's value as storage obtained right there.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};

/// `true` when `value` is the block an array literal of pointers lowers to:
/// bindings over a buffer it allocates, statement-position stores into that
/// buffer's slots, and a tail yielding one of those bindings.
///
/// The bindings owe no release of their own, so whoever takes the block's
/// value is the buffer's only holder. Any other statement could hand the
/// buffer to a second one — `{ let t = new T[n]; keep.buf = t; t }` — so a
/// block holding one answers `false`.
pub(crate) fn fills_a_buffer_it_allocated(value: &HirExpr) -> bool {
    let HirExprKind::Block(block) = &value.kind else {
        return false;
    };
    let bound: HashSet<LocalId> = block
        .stmts
        .iter()
        .filter_map(|stmt| {
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                return Some(decl.local);
            }
            None
        })
        .collect();
    let reads_a_binding =
        |expr: &HirExpr| matches!(expr.kind, HirExprKind::Local(id) if bound.contains(&id));
    let binds_or_fills = |stmt: &HirStmt| {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            return decl
                .init
                .as_ref()
                .is_some_and(|init| init.allocation_shape().is_some() || reads_a_binding(init));
        }
        let HirStmtKind::Expression(store) = &stmt.kind else {
            return false;
        };
        let HirExprKind::Assign(assign) = &store.kind else {
            return false;
        };
        matches!(&assign.target, HirLValue::Index { receiver, .. } if reads_a_binding(receiver))
    };
    let only_binds_and_fills = block.stmts.iter().all(binds_or_fills);
    only_binds_and_fills
        && block_tail_binding_init(value)
            .is_some_and(|origin| origin.peel_transparent().allocation_shape().is_some())
}

/// The initialiser a value-position block's tail resolves to, following the
/// block's **own** bindings.
///
/// A block yields a name, and that name may be one hop from the value or
/// several: an array literal binds the buffer, fills it, rebinds it and
/// yields the rebinding. Each hop is a `let` the block itself declared, so
/// each is a name whose value this block produced — following them is the
/// same question asked one level in, not a claim on anything outside.
///
/// The walk stops at the first initialiser that is not one of those hops,
/// and that expression is the answer. A block nested in this one is an answer
/// too: its tail is a name of its own, asked by the same question one level in.
/// Any other name the block did **not** declare ends it with `None`: this
/// body's provenance for such a name is whatever its own declaration stated,
/// and reading it here would claim storage through a tail that merely mentions
/// it.
///
/// Bounded by the statement count, so a cycle — which sema does not build,
/// and which nothing here should hang on — terminates instead of spinning.
pub fn block_tail_binding_init(init: &HirExpr) -> Option<&HirExpr> {
    let HirExprKind::Block(block) = &init.kind else {
        return None;
    };
    let decl_init = |id: &LocalId| {
        block.stmts.iter().find_map(|s| match &s.kind {
            HirStmtKind::VariableDecl(d) if d.local == *id => d.init.as_ref(),
            _ => None,
        })
    };
    let tail = block.result.as_deref()?.peel_transparent();
    let HirExprKind::Local(tail_binding) = &tail.kind else {
        return None;
    };
    let mut cursor = decl_init(tail_binding)?;
    for _ in 0..block.stmts.len() {
        let leaf = cursor.peel_transparent();
        let HirExprKind::Local(id) = &leaf.kind else {
            return Some(cursor);
        };
        let Some(next) = decl_init(id) else {
            return nested_block(cursor);
        };
        cursor = next;
    }
    None
}

/// The block `init` is, under the casts around it.
fn nested_block(init: &HirExpr) -> Option<&HirExpr> {
    let value = init.peel_casts();
    matches!(value.kind, HirExprKind::Block(_)).then_some(value)
}
