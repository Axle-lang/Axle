//! Reference rewrite — every `Local` / `Param` becomes a frame
//! field access, every `VariableDecl` a field store, and every
//! `Return` is prefixed with the `__state = DONE` store.
//!
//! Runs on the *original* (post-drop-insertion) body BEFORE the
//! segmenter splits it: the cleanup statements inserted by
//! drop_insertion carry `HirExpr` operands, so this uniform expression
//! rewrite transports them onto the frame for free. The two that release a
//! value in place carry a `ReleasedStorage`, renamed beside it.

use axle_common::abi::MACHINE_STATE_DONE;
use axle_diagnostics::Span;
use axle_hir_core::naming::MACHINE_STATE_FIELD_INDEX;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::AccessBytes;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr, HirLValue};
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::{HirBlock, HirCatchClause, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_catch_clause_mut, walk_hir_expr_mut, walk_hir_lvalue_mut, walk_hir_stmt_mut,
    HirVisitMut,
};

use axle_sema_facts::cfg::unwind;

use crate::hir_passes::concurrency::machine_lowering::frame::layout::FrameLayout;
use crate::hir_passes::concurrency::machine_lowering::frame::release::FrameSlots;
use crate::hir_passes::concurrency::machine_lowering::synth;

/// Rewrite `block` in place against `layout`. `ids` mints node ids
/// for the synthesised frame accesses.
pub(in super::super) struct RefRewriter<'a> {
    pub(in super::super) layout: &'a FrameLayout,
    pub(in super::super) ids: &'a mut NodeIdAllocator,
    /// Source span of the statement currently being rewritten —
    /// inherited by synthesised nodes that have no span of their
    /// own (lvalue receivers).
    pub(in super::super) current_span: Span,
}

impl NodeBuilder for RefRewriter<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl RefRewriter<'_> {
    pub(in super::super) fn run(&mut self, block: &mut HirBlock) {
        self.rewrite_block(block);
    }

    fn rewrite_block(&mut self, block: &mut HirBlock) {
        for stmt in &mut block.stmts {
            self.rewrite_stmt(stmt);
        }
        if let Some(result) = block.result.as_mut() {
            self.visit_expr(result);
        }
    }

    fn rewrite_stmt(&mut self, stmt: &mut HirStmt) {
        self.current_span = stmt.span;
        // `let x = init` → `frame.x = init` (the local now lives on
        // the frame). A decl with no initialiser vanishes — the
        // frame field is its storage.
        if let HirStmtKind::VariableDecl(d) = &mut stmt.kind {
            let Some(&index) = self.layout.locals.get(&d.local) else {
                walk_hir_stmt_mut(self, stmt);
                return;
            };
            let span = synth(stmt.span);
            match d.init.take() {
                Some(mut init) => {
                    self.visit_expr(&mut init);
                    stmt.kind = self.field_store(index, init, span).kind;
                }
                None => {
                    // The frame field IS the storage — the decl
                    // dissolves into an empty block.
                    stmt.kind = HirStmtKind::Block(HirBlock::new(Vec::new(), span));
                }
            }
            return;
        }
        // `return e` → `{ frame.__state = DONE; return e; }` so the
        // pump reads completion off word 0.
        if let HirStmtKind::Return(value) = &mut stmt.kind {
            let span = synth(stmt.span);
            let mut value = value.take();
            if let Some(v) = value.as_mut() {
                self.visit_expr(v);
            }
            let done = self.state_store(i128::from(MACHINE_STATE_DONE), span);
            let ret = HirStmt::new(HirStmtKind::Return(value), span);
            stmt.kind = HirStmtKind::Block(HirBlock::new(vec![done, ret], span));
            return;
        }
        // A release in place names its storage and no expression, so the walk
        // below would leave it on the local the frame replaced.
        if let HirStmtKind::DropEnumPayload { storage, .. }
        | HirStmtKind::DropClosureEnv { storage, .. } = &mut stmt.kind
        {
            *storage = self.layout.storage_of(*storage);
        }
        walk_hir_stmt_mut(self, stmt);
    }

    /// `frame.__state = <state>;` — the `MACHINE_STATE_FIELD_INDEX` store,
    /// the word the runtime pump reads.
    pub(in super::super) fn state_store(&mut self, state: i128, span: Span) -> HirStmt {
        let value = self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(state));
        self.field_store(MACHINE_STATE_FIELD_INDEX, value, span)
    }

    fn slots(&self) -> FrameSlots {
        FrameSlots::of(self.layout.type_id)
    }

    /// `frame.<index> = <value>;`
    pub(in super::super) fn field_store(
        &mut self,
        index: FieldIndex,
        value: HirExpr,
        span: Span,
    ) -> HirStmt {
        self.slots().store(self, index, value, span)
    }

    /// `frame.<index>`
    pub(in super::super) fn field_read(
        &mut self,
        index: FieldIndex,
        ty: HirType,
        span: Span,
    ) -> HirExpr {
        let receiver = self.slots().receiver(self, span);
        let origin = self.layout.type_id;
        self.build_expr(
            span,
            ty,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(receiver),
                index,
                origin,
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    }
}

impl HirVisitMut for RefRewriter<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        self.rewrite_stmt(stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let index = match &expr.kind {
            HirExprKind::Local(id) => self.layout.locals.get(id).copied(),
            HirExprKind::Param(id) => self.layout.params.get(id).copied(),
            HirExprKind::SelfExpr => self
                .layout
                .self_param
                .and_then(|p| self.layout.params.get(&p).copied()),
            _ => None,
        };
        if let Some(index) = index {
            *expr = self.field_read(index, expr.ty.clone(), synth(expr.span));
            // The replacement reads through `Param(MACHINE_FRAME_PARAM_ID)` —
            // deliberately NOT revisited.
            return;
        }
        // A raising node's own unwind-cleanup list holds clone-time copies of
        // the scope-exit statements and needs the same redirection: a `Local`
        // read left behind names storage the frame rewrite dissolved, so the
        // edge would tear down whatever now occupies that slot. Scoped to this
        // frame by construction.
        if let Some(cleanups) = unwind::node_unwind_cleanups_mut_keeping_set(expr) {
            for stmt in cleanups.iter_mut() {
                self.rewrite_stmt(stmt);
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_catch_clause(&mut self, clause: &mut HirCatchClause) {
        // The catch binding is a body local, so `build_for` promoted it to a
        // frame field and the body walk redirects every read of it there.
        // Codegen synthesises the binding *store* outside the HIR, so this
        // rewrite cannot reach it — stamp the field index instead, and codegen
        // stores there rather than into a per-resume entry alloca a suspension
        // would drop.
        clause.frame_field = self.layout.locals.get(&clause.variable).copied();
        walk_hir_catch_clause_mut(self, clause);
    }

    fn visit_lvalue(&mut self, lv: &mut HirLValue) {
        let index = match lv {
            HirLValue::Local(id) => self.layout.locals.get(id).copied(),
            HirLValue::Param(id) => self.layout.params.get(id).copied(),
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        };
        if let Some(index) = index {
            *lv = self.slots().target(self, index, synth(self.current_span));
            return;
        }
        walk_hir_lvalue_mut(self, lv);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::naming::MACHINE_FRAME_PARAM_ID;
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::ReleasedStorage;

    use super::*;
    use crate::hir_passes::concurrency::machine_lowering::frame::layout::build_for;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A minimal machine plus its synthesised frame layout — a real
    /// `build_for` result (its private field counter cannot be constructed
    /// by hand from this sibling module).
    fn machine_frame() -> (HirProgram, FrameLayout) {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".to_string(),
            machine: MachineForm::Unlowered,
            body: HirBlock::new(Vec::new(), sp()),
            span: sp(),
            ..Default::default()
        });
        let layout = build_for(&mut p, 0, sp());
        (p, layout)
    }

    fn i64_literal() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(0),
        )
    }

    #[test]
    fn test_field_read_projects_from_the_frame_param() {
        let (_p, layout) = machine_frame();
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = RefRewriter {
            layout: &layout,
            ids: &mut ids,
            current_span: sp(),
        };
        let read = rw.field_read(MACHINE_STATE_FIELD_INDEX, HirType::I64, sp());
        let HirExprKind::Field(fe) = &read.kind else {
            panic!("field_read must build a Field access");
        };
        assert_eq!(
            fe.index, MACHINE_STATE_FIELD_INDEX,
            "reads the state word slot"
        );
        assert_eq!(fe.origin, layout.type_id, "origin is the frame struct");
        assert!(
            matches!(fe.receiver.kind, HirExprKind::Param(p) if p == MACHINE_FRAME_PARAM_ID),
            "the receiver is the sole frame parameter"
        );
    }

    #[test]
    fn test_field_store_targets_the_named_frame_index() {
        let (_p, layout) = machine_frame();
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = RefRewriter {
            layout: &layout,
            ids: &mut ids,
            current_span: sp(),
        };
        let store = rw.field_store(FieldIndex::new(3), i64_literal(), sp());
        let HirStmtKind::Expression(e) = &store.kind else {
            panic!("field_store must build an expression statement");
        };
        let HirExprKind::Assign(a) = &e.kind else {
            panic!("the statement must be an assignment");
        };
        let HirLValue::Field { index, origin, .. } = &a.target else {
            panic!("the assignment target must be a frame field");
        };
        assert_eq!(
            *index,
            FieldIndex::new(3),
            "stores into the named frame field"
        );
        assert_eq!(*origin, layout.type_id);
    }

    #[test]
    fn test_state_store_writes_the_state_word_slot() {
        let (_p, layout) = machine_frame();
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = RefRewriter {
            layout: &layout,
            ids: &mut ids,
            current_span: sp(),
        };
        let store = rw.state_store(i128::from(MACHINE_STATE_DONE), sp());
        let HirStmtKind::Expression(e) = &store.kind else {
            panic!("state_store must build an expression statement");
        };
        let HirExprKind::Assign(a) = &e.kind else {
            panic!("the statement must be an assignment");
        };
        let HirLValue::Field { index, .. } = &a.target else {
            panic!("the target must be a frame field");
        };
        assert_eq!(
            *index, MACHINE_STATE_FIELD_INDEX,
            "the state store targets word 0"
        );
        let HirExprKind::IntLiteral(v) = a.value.kind else {
            panic!("the stored value must be the state literal");
        };
        assert_eq!(
            v,
            i128::from(MACHINE_STATE_DONE),
            "the DONE state is written verbatim"
        );
    }

    /// A minimal machine with one local (`LocalId(0)`), plus its
    /// synthesised frame layout.
    fn machine_frame_with_one_local() -> (HirProgram, FrameLayout) {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".to_string(),
            machine: MachineForm::Unlowered,
            locals: vec![axle_hir::program::HirLocal {
                id: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                span: sp(),
                ..Default::default()
            }],
            body: HirBlock::new(Vec::new(), sp()),
            span: sp(),
            ..Default::default()
        });
        let layout = build_for(&mut p, 0, sp());
        (p, layout)
    }

    /// A release in place names no expression, so the walk that redirects the
    /// reads leaves it on a slot the frame replaced.
    #[test]
    fn test_a_release_in_place_follows_its_local_onto_the_frame() {
        const HELD: LocalId = LocalId::new(0);
        const ENUM: TypeId = TypeId::new(1);
        let (_p, layout) = machine_frame_with_one_local();
        let release = HirStmtKind::DropEnumPayload {
            storage: ReleasedStorage::Local(HELD),
            enum_ty: ENUM,
        };
        let mut body = HirBlock::new(vec![HirStmt::new(release, sp())], sp());
        let mut ids = NodeIdAllocator::new(0);
        RefRewriter {
            layout: &layout,
            ids: &mut ids,
            current_span: sp(),
        }
        .run(&mut body);

        let HirStmtKind::DropEnumPayload { storage, .. } = &body.stmts[0].kind else {
            panic!("the release is still an enum release");
        };
        assert_eq!(*storage, ReleasedStorage::FrameField(layout.locals[&HELD]));
    }

    #[test]
    fn test_a_release_in_place_of_a_pattern_binder_keeps_its_slot() {
        const BINDER: LocalId = LocalId::new(9);
        let (_p, layout) = machine_frame_with_one_local();
        let slot = ReleasedStorage::Local(BINDER);
        assert_eq!(layout.storage_of(slot), slot);
    }

    /// An `await` whose unwind edge replays a read of `local` — the shape
    /// `drop_insertion` stamps, holding the original `Local` binding.
    fn await_with_a_local_unwind_read(local: axle_hir_core::ids::LocalId) -> HirExpr {
        let mut awaited = HirExpr::new(
            HirNodeId::new(100),
            sp(),
            HirType::I32,
            HirExprKind::Await(axle_hir::expr::HirAwait {
                future: Box::new(HirExpr::new(
                    HirNodeId::new(101),
                    sp(),
                    HirType::Future(Box::new(HirType::I32)),
                    HirExprKind::NullLiteral,
                )),
                unwind: Default::default(),
            }),
        );
        unwind::set_node_unwind_cleanups(
            &mut awaited,
            &[HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(102),
                    sp(),
                    HirType::I32,
                    HirExprKind::Local(local),
                )),
                sp(),
            )],
            axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
        );
        awaited
    }

    /// A `Local` read living in a raising node's own unwind edge must be
    /// redirected onto the frame field the frame rewrite promoted it to. Left
    /// as a `Local`, the edge would resolve the id against storage the decl
    /// dissolved and tear down the wrong value.
    #[test]
    fn test_ref_rewriter_redirects_a_local_read_in_a_node_unwind_edge() {
        let (_p, layout) = machine_frame_with_one_local();
        let mut ids = NodeIdAllocator::new(1000);
        let mut body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(await_with_a_local_unwind_read(LocalId::new(0))),
                sp(),
            )],
            sp(),
        );

        RefRewriter {
            layout: &layout,
            ids: &mut ids,
            current_span: sp(),
        }
        .run(&mut body);

        let HirStmtKind::Expression(awaited) = &body.stmts[0].kind else {
            panic!("expected the await expression statement");
        };
        let cleanups = unwind::node_unwind_cleanups(awaited).expect("the edge keeps its list");
        let HirStmtKind::Expression(read) = &cleanups[0].kind else {
            panic!("expected an Expression statement");
        };
        assert!(
            matches!(read.kind, HirExprKind::Field(_)),
            "the edge's Local read must become a frame-field read: {:?}",
            read.kind
        );
    }
}
