//! What a block does that could change a value read from memory, summarised
//! once so a consumer deciding "is this read still the same after that code?"
//! does not re-declare a visitor that sorts stores its own way.
//!
//! Entry: any [`HirBlock`]. Exit: a [`MemoryEffects`] naming the channels
//! through which a load can go stale. The summary is a fact about the shape of
//! the code; whether a particular read is affected is the caller's decision.
//!
//! Which nodes run code the block does not show is read off the two shared
//! classifications, [`HirExprKind::effect`] and
//! [`HirStmtKind::side_effect`](crate::stmt::HirStmtKind::side_effect),
//! never listed here: a third list is the one that forgets a constructor or a
//! release.

use crate::expr::{ExprWrite, HirExpr, HirExprKind, HirLValue, NodeEffect};
use crate::stmt::{HirBlock, HirStmt, StmtSideEffect};
use crate::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

/// The channels through which a block may change what a memory read answers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MemoryEffects {
    /// Code the block does not show runs here — a call, a constructor, a
    /// release that may run a destructor, a task-runtime entry, a base
    /// constructor, a monitor — or an address is taken: anything may change
    /// after it.
    pub opaque: bool,
    /// A store into a field.
    pub field_stores: bool,
    /// A store into an array element (`a[i] = v`): it can change an element
    /// read, never a field, since an array holds no object's fields.
    pub element_stores: bool,
    /// A store through a pointer (`*p = v`): `p` may point anywhere a field or
    /// an element sits, so it can change either.
    pub pointer_stores: bool,
}

impl MemoryEffects {
    /// Whether the block may change a field read.
    pub fn may_rewrite_a_field(&self) -> bool {
        self.opaque || self.field_stores || self.pointer_stores
    }

    /// Whether the block may change an element read.
    pub fn may_rewrite_an_element(&self) -> bool {
        self.opaque || self.element_stores || self.pointer_stores
    }

    /// Whether the block may change a binding whose address the function hands
    /// out, with no write to its name: a store through a pointer may land on
    /// it, and code the block does not show may hold such a pointer.
    pub fn may_rewrite_an_addressed_binding(&self) -> bool {
        self.opaque || self.pointer_stores
    }
}

impl HirBlock {
    /// The [`MemoryEffects`] of this block, nested expressions included.
    pub fn memory_effects(&self) -> MemoryEffects {
        let mut effects = MemoryEffects::default();
        walk_hir_block(&mut effects, self);
        effects
    }
}

impl HirExpr {
    /// Whether this expression's subtree reads an array element or loads through
    /// a pointer (`a[i]`, `*p`).
    pub fn reads_an_element(&self) -> bool {
        let mut reads = ElementReads { found: false };
        reads.visit_expr(self);
        reads.found
    }
}

/// The walk behind [`HirExpr::reads_an_element`].
struct ElementReads {
    found: bool,
}

impl HirVisit for ElementReads {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Index(_) | HirExprKind::Deref(_) = expr.kind {
            self.found = true;
        }
        walk_hir_expr(self, expr);
    }
}

impl MemoryEffects {
    /// Record a store into `place` on the channel it can change.
    fn note_store(&mut self, place: &HirLValue) {
        match place {
            HirLValue::Field { .. } => self.field_stores = true,
            HirLValue::Index { .. } => self.element_stores = true,
            HirLValue::Deref(_) => self.pointer_stores = true,
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        }
    }
}

impl HirVisit for MemoryEffects {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match stmt.kind.side_effect() {
            StmtSideEffect::Releases(_)
            | StmtSideEffect::RunsBaseConstructor
            | StmtSideEffect::Synchronizes => self.opaque = true,
            StmtSideEffect::WritesElements { .. } => self.element_stores = true,
            StmtSideEffect::ThroughItsExpressions => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr.kind.effect() {
            NodeEffect::Call(_)
            | NodeEffect::Construct
            | NodeEffect::Release
            | NodeEffect::TaskRuntime
            | NodeEffect::AddressOf(_) => self.opaque = true,
            NodeEffect::Write => match expr.kind.write() {
                Some(ExprWrite::Place(place)) => self.note_store(place),
                Some(ExprWrite::AddrOf(_)) | None => {}
            },
            NodeEffect::ReadIndirect | NodeEffect::ReadField | NodeEffect::Pure => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::LentArguments;

    use super::*;
    use crate::expr::{HirAssignExpr, HirCallExpr, HirCallTarget};
    use crate::stmt::{HirStmt, HirStmtKind};

    const OBJECT: LocalId = LocalId::new(3);
    const OWNER: TypeId = TypeId::new(1);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn object() -> Box<HirExpr> {
        Box::new(expr(HirExprKind::Local(OBJECT)))
    }

    fn block_of(e: HirExpr) -> HirBlock {
        HirBlock {
            stmts: vec![HirStmt::new(HirStmtKind::Expression(e), Span::dummy())],
            result: None,
            span: Span::dummy(),
        }
    }

    fn store_to(target: HirLValue) -> HirExpr {
        expr(HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(expr(HirExprKind::IntLiteral(0))),
        }))
    }

    #[test]
    fn test_memory_effects_a_field_store_is_only_a_field_store() {
        let target = HirLValue::Field {
            receiver: object(),
            index: FieldIndex::new(0),
            origin: OWNER,
            bytes: Default::default(),
        };
        let effects = block_of(store_to(target)).memory_effects();
        assert_eq!(
            effects,
            MemoryEffects {
                field_stores: true,
                ..MemoryEffects::default()
            }
        );
    }

    #[test]
    fn test_memory_effects_a_store_through_a_pointer_may_rewrite_a_field_and_an_element() {
        let effects = block_of(store_to(HirLValue::Deref(object()))).memory_effects();
        assert_eq!(
            effects,
            MemoryEffects {
                pointer_stores: true,
                ..MemoryEffects::default()
            }
        );
        assert!(effects.may_rewrite_a_field());
        assert!(effects.may_rewrite_an_element());
    }

    #[test]
    fn test_memory_effects_an_element_store_cannot_rewrite_a_field() {
        let target = HirLValue::Index {
            receiver: object(),
            idx: Box::new(expr(HirExprKind::IntLiteral(0))),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: Default::default(),
        };
        let effects = block_of(store_to(target)).memory_effects();
        assert!(effects.element_stores && !effects.pointer_stores);
        assert!(!effects.may_rewrite_a_field());
        assert!(effects.may_rewrite_an_element());
        assert!(!effects.may_rewrite_an_addressed_binding());
    }

    /// A field store names its receiver's storage, never a scalar binding; a
    /// store through a pointer may land on one.
    #[test]
    fn test_memory_effects_only_a_pointer_store_or_unseen_code_rewrites_an_addressed_binding() {
        let field = HirLValue::Field {
            receiver: object(),
            index: FieldIndex::new(0),
            origin: OWNER,
            bytes: Default::default(),
        };
        assert!(!block_of(store_to(field))
            .memory_effects()
            .may_rewrite_an_addressed_binding());
        assert!(block_of(store_to(HirLValue::Deref(object())))
            .memory_effects()
            .may_rewrite_an_addressed_binding());
        let call = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }));
        assert!(block_of(call)
            .memory_effects()
            .may_rewrite_an_addressed_binding());
    }

    #[test]
    fn test_memory_effects_a_call_and_an_address_taken_are_opaque() {
        let call = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }));
        let address = expr(HirExprKind::AddrOf(object()));
        assert!(block_of(call).memory_effects().opaque);
        assert!(block_of(address).memory_effects().opaque);
    }

    /// A teardown statement has no `Call` node, yet it can run a destructor
    /// that stores anywhere.
    #[test]
    fn test_memory_effects_a_release_statement_is_opaque() {
        let release = HirBlock {
            stmts: vec![HirStmt::new(HirStmtKind::Free(*object()), Span::dummy())],
            result: None,
            span: Span::dummy(),
        };
        assert!(release.memory_effects().opaque);
    }

    #[test]
    fn test_memory_effects_a_task_registration_is_opaque() {
        let registration = expr(HirExprKind::CoroCreate(crate::expr::HirCoroCreate {
            resume: FunctionId::new(0),
            frame_type: OWNER,
            args: Vec::new(),
            lent_arguments: LentArguments::default(),
        }));
        assert!(block_of(registration).memory_effects().opaque);
    }

    #[test]
    fn test_memory_effects_a_local_store_and_a_read_change_no_memory() {
        let to_local = store_to(HirLValue::Local(OBJECT));
        assert_eq!(
            block_of(to_local).memory_effects(),
            MemoryEffects::default()
        );
        assert_eq!(
            block_of(*object()).memory_effects(),
            MemoryEffects::default()
        );
    }

    #[test]
    fn test_reads_an_element_finds_a_nested_load_and_refuses_a_name() {
        let load = expr(HirExprKind::Deref(object()));
        let nested = expr(HirExprKind::Unary(crate::expr::HirUnaryExpr {
            op: axle_hir_core::ops::UnaryOp::Neg,
            operand: Box::new(load),
            exactness: Default::default(),
        }));
        assert!(nested.reads_an_element());
        assert!(!object().reads_an_element());
    }
}
