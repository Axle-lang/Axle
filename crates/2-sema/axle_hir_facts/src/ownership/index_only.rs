//! The locals a body reaches only by indexing or measuring them.
//!
//! A buffer named only that way is read and written through and never handed to
//! another name, so nothing can outlive the frame that owns it: its release is
//! the one fact its initialiser states, and it may live in that frame. Two
//! consumers ask the same question of the same body and must read one answer —
//! the stamp that confines a `malloc<T>(k)` buffer to its frame
//! (`hir_passes::escape`) and the scope-exit release that withholds a free for
//! it (`drop_insertion`) — which is why it lives here and not in either.
//!
//! Entry: a function body. Exit: [`IndexOnlyLocals::holds`] answers per local.
//!
//! # Which way it errs
//!
//! Towards **no**. Every appearance this walk does not recognise as an index or
//! a measurement names the local, and a named local keeps the heap tier and the
//! header-reading release: the cost is the heap round trip, never a pointer that
//! outlives its frame or a free of a stack address.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{
    collect_binding_writes, CaptureSource, HirBlock, HirExpr, HirExprKind, HirLValue, HirType,
    LocalId,
};

use crate::place::root::{root_binding_of_expr, RootBinding};

/// Which locals of one body are never re-bound and never named outside an index
/// or a `.length` receiver.
#[derive(Debug, Default)]
pub struct IndexOnlyLocals {
    /// Locals the body names anywhere but as the receiver of an element access or
    /// of `.length`.
    named: HashSet<LocalId>,
    /// Locals the body assigns after their declaration, or whose address it
    /// takes.
    rebound: HashSet<LocalId>,
}

impl IndexOnlyLocals {
    /// Read `body` once.
    pub fn of(body: &HirBlock) -> Self {
        let mut walk = NamedLocals::default();
        walk.visit_block(body);
        let rebound = collect_binding_writes(body).locals;
        Self {
            named: walk.named,
            rebound,
        }
    }

    /// `true` when `local` is never re-bound and only ever indexed or measured:
    /// it holds the value its declaration gave it, and no other name, argument,
    /// return, store, capture or address can reach what that value points at.
    pub fn holds(&self, local: LocalId) -> bool {
        !self.rebound.contains(&local) && !self.named.contains(&local)
    }
}

/// The walk that collects [`IndexOnlyLocals::named`].
#[derive(Default)]
struct NamedLocals {
    named: HashSet<LocalId>,
}

impl NamedLocals {
    fn is_local(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Local(_))
    }
}

impl HirVisit for NamedLocals {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.named.insert(*id);
            }
            // A range index yields a view of the buffer rather than an element,
            // so it hands the storage on like any other read of the local.
            HirExprKind::Index(index)
                if Self::is_local(&index.receiver)
                    && !matches!(index.idx.ty, HirType::Range(_)) =>
            {
                self.visit_expr(&index.idx);
            }
            HirExprKind::ArrayLen(len) if Self::is_local(&len.receiver) => {}
            // `&buf[i]` is a pointer into the buffer: the root is named even
            // though the operand is an element access.
            HirExprKind::AddrOf(place) => {
                if let Some(RootBinding::Local(id)) = root_binding_of_expr(place) {
                    self.named.insert(LocalId::new(id));
                }
                walk_hir_expr(self, expr);
            }
            _ => walk_hir_expr(self, expr),
        }
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Index { receiver, idx, .. } if Self::is_local(receiver) => {
                self.visit_expr(idx);
            }
            _ => walk_hir_lvalue(self, lvalue),
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            self.named.insert(*id);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirArrayLen, HirAssignExpr, HirIndexExpr, HirLenSource, HirNodeId, HirStmt, HirStmtKind,
    };

    use super::*;

    /// The buffer under test.
    const BUFFER: LocalId = LocalId(0);

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn buffer() -> HirExpr {
        expr(HirType::I64, HirExprKind::Local(BUFFER))
    }

    fn literal(value: i128) -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(value))
    }

    fn element() -> HirExpr {
        expr(
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(buffer()),
                idx: Box::new(literal(0)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: HirLenSource::default(),
                bytes: Default::default(),
            }),
        )
    }

    fn body_of(expression: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(expression),
                Span::dummy(),
            )],
            Span::dummy(),
        )
    }

    #[test]
    fn test_holds_a_buffer_that_is_only_indexed_and_measured() {
        let measured = expr(
            HirType::I64,
            HirExprKind::ArrayLen(HirArrayLen {
                receiver: Box::new(buffer()),
                len_source: HirLenSource::default(),
            }),
        );
        assert!(IndexOnlyLocals::of(&body_of(element())).holds(BUFFER));
        assert!(IndexOnlyLocals::of(&body_of(measured)).holds(BUFFER));
    }

    #[test]
    fn test_refuses_a_buffer_read_as_a_whole_value() {
        assert!(!IndexOnlyLocals::of(&body_of(buffer())).holds(BUFFER));
    }

    #[test]
    fn test_refuses_a_buffer_whose_element_address_is_taken() {
        let address = expr(HirType::Ptr(None), HirExprKind::AddrOf(Box::new(element())));
        assert!(!IndexOnlyLocals::of(&body_of(address)).holds(BUFFER));
    }

    #[test]
    fn test_refuses_a_rebound_buffer() {
        let rebind = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(BUFFER),
                value: Box::new(literal(0)),
            }),
        );
        assert!(!IndexOnlyLocals::of(&body_of(rebind)).holds(BUFFER));
    }
}
