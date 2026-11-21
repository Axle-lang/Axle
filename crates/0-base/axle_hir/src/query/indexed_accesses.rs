//! Every indexed access of a program and the bounds-guard policy sema left on
//! it — the inventory `axle build --emit=checks` prints.
//!
//! A read (`a[i]`) carries its policy on [`HirIndexExpr::check`]. A store
//! (`a[i] = v`, `a[i] += v`, `a[i]++`) carries it on its [`HirLValue::Index`]
//! target, which has no node of its own, so it is placed at the store
//! expression, the node that owns the span.
//!
//! Read-only, and asked of the final program: an access sema duplicated
//! (an inlined body) is listed once per copy, since each copy is a guard
//! codegen emits.
//!
//! Each access carries what a reader needs to place it and to start a proof:
//! the receiver's and the index's own nodes (an analysis may file its verdict
//! under either), the length source and index signedness stamped beside the
//! policy, how many loops enclose it, and the caller's description of the
//! node, taken while the walk holds it.

use axle_diagnostics::Span;

use crate::expr::{
    BoundsCheckPolicy, ExprWrite, HirExpr, HirExprKind, HirIndexExpr, HirLValue, HirLenSource,
    IndexSignedness,
};
use crate::ids::{FunctionId, HirNodeId};
use crate::program::HirProgram;
use crate::stamp::Stamped;
use crate::stmt::HirStmt;
use crate::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

/// Whether an access loads an element or stores one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessKind {
    /// `a[i]` read as a value.
    Read,
    /// `a[i]` as the target of a store.
    Store,
}

/// One indexed access and the guard policy stamped on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedAccess {
    /// The function whose body holds the access.
    pub function: FunctionId,
    /// The access, or the store whose target it is.
    pub node: HirNodeId,
    /// The node of the indexed value.
    pub receiver: HirNodeId,
    /// The node of the index.
    pub index: HirNodeId,
    /// Where the access is written.
    pub span: Span,
    /// Load or store.
    pub kind: AccessKind,
    /// The policy and the pass that concluded it.
    pub check: Stamped<BoundsCheckPolicy>,
    /// Where the receiver's element count comes from.
    pub len_source: HirLenSource,
    /// Whether the index was proven non-negative.
    pub signedness: IndexSignedness,
    /// How many loops enclose the access in its function body: zero runs once
    /// per call, every level above multiplies.
    pub loop_depth: u32,
    /// What the caller's `describe` made of the node.
    pub description: String,
}

impl IndexedAccess {
    /// Every node an analysis may have filed its verdict about this access
    /// under: the access itself, its receiver and its index.
    pub fn nodes(&self) -> [HirNodeId; 3] {
        [self.node, self.receiver, self.index]
    }
}

impl HirProgram {
    /// Every indexed access of every function body codegen emits (a generic
    /// template body is not one), in function order and, within a body, in walk
    /// order. `describe` is asked once per access, about
    /// the access node or the store holding it.
    pub fn indexed_accesses(&self, describe: impl FnMut(&HirExpr) -> String) -> Vec<IndexedAccess> {
        let mut collect = Collect {
            function: FunctionId::new(0),
            loop_depth: 0,
            describe,
            found: Vec::new(),
        };
        let emitted = self.functions.iter().filter(|f| !f.is_template_body);
        for function in emitted {
            collect.function = function.id;
            collect.visit_function(function);
        }
        collect.found
    }
}

/// The parts of an access its read and store forms share.
struct Parts<'a> {
    receiver: &'a HirExpr,
    index: &'a HirExpr,
    check: Stamped<BoundsCheckPolicy>,
    len_source: HirLenSource,
    signedness: IndexSignedness,
}

impl<'a> Parts<'a> {
    fn of_read(read: &'a HirIndexExpr) -> Parts<'a> {
        Parts {
            receiver: &read.receiver,
            index: &read.idx,
            check: read.check,
            len_source: read.len_source,
            signedness: read.idx_signedness,
        }
    }

    /// The parts of a store's target, when the target is an indexed place.
    fn of_store(target: &'a HirLValue) -> Option<Parts<'a>> {
        match target {
            HirLValue::Index {
                receiver,
                idx,
                idx_signedness,
                check,
                len_source,
                ..
            } => Some(Parts {
                receiver,
                index: idx,
                check: *check,
                len_source: *len_source,
                signedness: *idx_signedness,
            }),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        }
    }
}

/// The walk behind [`HirProgram::indexed_accesses`].
struct Collect<D> {
    function: FunctionId,
    loop_depth: u32,
    describe: D,
    found: Vec<IndexedAccess>,
}

impl<D: FnMut(&HirExpr) -> String> Collect<D> {
    fn note(&mut self, at: &HirExpr, kind: AccessKind, parts: Parts<'_>) {
        let description = (self.describe)(at);
        self.found.push(IndexedAccess {
            function: self.function,
            node: at.id,
            receiver: parts.receiver.id,
            index: parts.index.id,
            span: at.span,
            kind,
            check: parts.check,
            len_source: parts.len_source,
            signedness: parts.signedness,
            loop_depth: self.loop_depth,
            description,
        });
    }
}

impl<D: FnMut(&HirExpr) -> String> HirVisit for Collect<D> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let is_loop = u32::from(stmt.kind.as_loop().is_some());
        self.loop_depth += is_loop;
        walk_hir_stmt(self, stmt);
        self.loop_depth -= is_loop;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Index(read) = &expr.kind {
            self.note(expr, AccessKind::Read, Parts::of_read(read));
        }
        let store = match expr.kind.write() {
            Some(ExprWrite::Place(target)) => Parts::of_store(target),
            Some(ExprWrite::AddrOf(_)) | None => None,
        };
        if let Some(parts) = store {
            self.note(expr, AccessKind::Store, parts);
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        HirAssignExpr, HirBlock, HirFunction, HirLoopMeta, HirStmtKind, HirType, HirWhileStmt,
        LocalId, PassId, Reason,
    };

    const ARRAY: u32 = 0;
    const AT: u32 = 1;
    const READ_NODE: u32 = 10;
    const STORE_NODE: u32 = 20;
    const RECEIVER_NODE: u32 = 30;
    const INDEX_NODE: u32 = 31;

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I64, kind)
    }

    fn local(node: u32, id: u32) -> Box<HirExpr> {
        Box::new(expr(node, HirExprKind::Local(LocalId::new(id))))
    }

    fn elided() -> Stamped<BoundsCheckPolicy> {
        Stamped::new(
            BoundsCheckPolicy::Elided,
            PassId::Range,
            Reason::StaticRangeBelowLength,
        )
    }

    /// `array[at]`, guarded.
    fn read() -> HirExpr {
        expr(
            READ_NODE,
            HirExprKind::Index(HirIndexExpr {
                receiver: local(RECEIVER_NODE, ARRAY),
                idx: local(INDEX_NODE, AT),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: HirLenSource::Header,
                bytes: Default::default(),
            }),
        )
    }

    /// `array[at] = <value>`, proven.
    fn store(value: HirExpr) -> HirStmt {
        let target = HirLValue::Index {
            receiver: local(0, ARRAY),
            idx: local(0, AT),
            idx_signedness: Default::default(),
            check: elided(),
            len_source: Default::default(),
            bytes: Default::default(),
        };
        let assign = HirAssignExpr {
            target,
            value: Box::new(value),
        };
        HirStmt::new(
            HirStmtKind::Expression(expr(STORE_NODE, HirExprKind::Assign(assign))),
            Span::dummy(),
        )
    }

    /// `while (true) { array[at]; }`.
    fn looped_read() -> HirStmt {
        let inner = HirStmt::new(HirStmtKind::Expression(read()), Span::dummy());
        let looped = HirWhileStmt {
            condition: expr(0, HirExprKind::BoolLiteral(true)),
            body: HirBlock::new(vec![inner], Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        };
        HirStmt::new(HirStmtKind::While(looped), Span::dummy())
    }

    fn program(body: HirBlock) -> HirProgram {
        let mut program = HirProgram::default();
        program.push_function(HirFunction {
            name: "f".into(),
            body,
            ..Default::default()
        });
        program
    }

    fn describe_node(e: &HirExpr) -> String {
        format!("n{}", e.id.0)
    }

    #[test]
    fn test_indexed_accesses_lists_a_store_and_the_read_inside_it() {
        let found = program(HirBlock::new(vec![store(read())], Span::dummy()))
            .indexed_accesses(describe_node);
        let seen: Vec<_> = found
            .iter()
            .map(|access| (access.description.as_str(), access.kind, access.check.value))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("n20", AccessKind::Store, BoundsCheckPolicy::Elided),
                ("n10", AccessKind::Read, BoundsCheckPolicy::Checked),
            ]
        );
        let read = &found[1];
        assert_eq!(
            read.nodes(),
            [READ_NODE, RECEIVER_NODE, INDEX_NODE].map(HirNodeId::new)
        );
        assert_eq!(read.len_source, HirLenSource::Header);
    }

    #[test]
    fn test_indexed_accesses_counts_the_loops_around_an_access() {
        let body = HirBlock::new(vec![looped_read(), store(read())], Span::dummy());
        let depths: Vec<u32> = program(body)
            .indexed_accesses(describe_node)
            .iter()
            .map(|access| access.loop_depth)
            .collect();
        assert_eq!(depths, vec![1, 0, 0], "the depth falls back after the loop");
    }

    #[test]
    fn test_indexed_accesses_of_a_body_with_no_index_is_empty() {
        let mut body = HirBlock::new(Vec::new(), Span::dummy());
        body.result = Some(Box::new(expr(READ_NODE, HirExprKind::IntLiteral(0))));
        assert!(program(body).indexed_accesses(describe_node).is_empty());
    }
}
