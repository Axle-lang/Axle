//! Reference rewrite — every `Local` / `Param` becomes a frame
//! field access, every `VariableDecl` a field store, and every
//! `Return` is prefixed with the `__state = DONE` store.
//!
//! Runs on the *original* (post-drop-insertion) body BEFORE the
//! segmenter splits it: the cleanup statements inserted by
//! drop_insertion all carry `HirExpr` operands, so this uniform
//! expression rewrite transports them onto the frame for free.

use std::collections::HashSet;

use axle_common::abi::ASYNC_STATE_DONE;
use axle_diagnostics::Span;
use axle_hir::naming::ASYNC_STATE_FIELD_INDEX;
use axle_hir::visitor::{
    walk_hir_catch_clause_mut, walk_hir_expr_mut, walk_hir_lvalue_mut, walk_hir_stmt_mut,
    HirVisitMut,
};
use axle_hir::{
    AccessBytes, HirAssignExpr, HirBlock, HirCatchClause, HirExpr, HirExprKind, HirFieldExpr,
    HirLValue, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, NodeBuilder, NodeIdAllocator,
};

use axle_hir_facts::cfg::unwind;

use crate::hir_passes::async_lowering::frame::FrameLayout;
use crate::hir_passes::async_lowering::{synth, FRAME_PARAM};

/// Rewrite `block` in place against `layout`. `ids` mints node ids
/// for the synthesised frame accesses.
pub(super) struct RefRewriter<'a> {
    pub(super) layout: &'a FrameLayout,
    pub(super) ids: &'a mut NodeIdAllocator,
    /// Source span of the statement currently being rewritten —
    /// inherited by synthesised nodes that have no span of their
    /// own (lvalue receivers).
    pub(super) current_span: Span,
}

impl NodeBuilder for RefRewriter<'_> {
    fn node_ids(&mut self) -> &mut axle_hir::NodeIdAllocator {
        self.ids
    }
}

impl RefRewriter<'_> {
    pub(super) fn run(&mut self, block: &mut HirBlock) {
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
                    let recv = self.frame_receiver(span);
                    let origin = self.layout.type_id;
                    let assign = self.build_expr(
                        span,
                        HirType::Unit,
                        HirExprKind::Assign(HirAssignExpr {
                            target: HirLValue::Field {
                                receiver: Box::new(recv),
                                index,
                                origin,
                                bytes: AccessBytes::default(),
                            },
                            value: Box::new(init),
                        }),
                    );
                    stmt.kind = HirStmtKind::Expression(assign);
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
            let done = self.state_store(i128::from(ASYNC_STATE_DONE), span);
            let ret = HirStmt::new(HirStmtKind::Return(value), span);
            stmt.kind = HirStmtKind::Block(HirBlock::new(vec![done, ret], span));
            return;
        }
        walk_hir_stmt_mut(self, stmt);
    }

    /// `frame.__state = <state>;` — the `ASYNC_STATE_FIELD_INDEX` store,
    /// the word the runtime pump reads.
    pub(super) fn state_store(&mut self, state: i128, span: Span) -> HirStmt {
        let value = self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(state));
        self.field_store(ASYNC_STATE_FIELD_INDEX, value, span)
    }

    /// `frame.<index> = <value>;` — the generic frame-field store, mirror
    /// of [`Self::field_read`]. Centralises the `Param(FRAME_PARAM)`
    /// receiver + `origin = layout.type_id` construction so every frame
    /// write (state word, pend slot) goes through one place.
    pub(super) fn field_store(&mut self, index: u32, value: HirExpr, span: Span) -> HirStmt {
        let recv = self.frame_receiver(span);
        let origin = self.layout.type_id;
        let assign = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(recv),
                    index,
                    origin,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }

    /// The frame pointer — the rewritten function's sole parameter.
    pub(super) fn frame_receiver(&mut self, span: Span) -> HirExpr {
        let ty = HirType::HeapOwned(Box::new(HirType::User(self.layout.type_id)));
        self.build_expr(span, ty, HirExprKind::Param(FRAME_PARAM))
    }

    pub(super) fn field_read(&mut self, index: u32, ty: HirType, span: Span) -> HirExpr {
        let receiver = self.frame_receiver(span);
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
            // The replacement reads through `Param(FRAME_PARAM)` —
            // deliberately NOT revisited.
            return;
        }
        // A raising node's own unwind-cleanup list holds the same cloned
        // scope-exit statements as this function's entries of
        // `HirProgram::call_site_unwind_cleanups`, and needs the same
        // redirection: a `Local` read left behind names storage the frame
        // rewrite dissolved, so the edge would tear down whatever now occupies
        // that slot. Reached only through this function's body, so it is scoped
        // to this frame by construction — unlike the side table, which
        // [`rewrite_unwind_cleanups`] must filter by node id.
        if let Some(cleanups) = unwind::node_unwind_cleanups_mut(expr) {
            for stmt in cleanups.iter_mut() {
                self.rewrite_stmt(stmt);
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_catch_clause(&mut self, clause: &mut HirCatchClause) {
        // The catch binding is a body local, so `build_for` promoted it to a
        // frame field and the body walk below redirects every read of it to
        // that field. Codegen synthesises the binding *store* (the unwound
        // exception pointer) itself, outside the HIR, so this rewrite can't
        // reach it — stamp the field index instead, and codegen stores there
        // rather than into a per-resume entry alloca a suspension would drop.
        clause.frame_field = self.layout.locals.get(&clause.variable).copied();
        walk_hir_catch_clause_mut(self, clause);
    }

    fn visit_lvalue(&mut self, lv: &mut HirLValue) {
        let index = match lv {
            HirLValue::Local(id) => self.layout.locals.get(id).copied(),
            HirLValue::Param(id) => self.layout.params.get(id).copied(),
            _ => None,
        };
        if let Some(index) = index {
            *lv = HirLValue::Field {
                receiver: Box::new(self.frame_receiver(synth(self.current_span))),
                index,
                origin: self.layout.type_id,
                bytes: AccessBytes::default(),
            };
            return;
        }
        walk_hir_lvalue_mut(self, lv);
    }
}

/// Rewrite every `Local` / `Param` reference living inside this function's
/// own entries of the program-wide `HirProgram::call_site_unwind_cleanups`
/// snapshots against `layout`, in place.
///
/// `drop_insertion::stamp_throwing_calls` populates that side table BEFORE
/// async lowering runs — it clones the scope-exit cleanups active at every
/// throwing call / ctor-alloc / `Await` / `AwaitTimeout` site, keyed by that
/// site's `HirNodeId`. Those cloned statements still read the *original*
/// `Local` / `Param` bindings; once this pass promotes a live local onto the
/// frame, a stale `Local` reference in a stamped statement names storage
/// that no longer exists (the decl dissolved into an empty block — see
/// `RefRewriter::rewrite_stmt`), so codegen resolving it against a reused
/// `LocalId` would tear down the wrong value. Precedent:
/// `thread_locality::stamp::stamp_atomicity`, which walks the same side
/// table's `values_mut()` to keep a different per-node fact in sync — but
/// that pass stamps a scalar `atomicity` flag, keyed off a resolved
/// `TypeId` (globally unique), so it is sound to sweep the whole table
/// unconditionally.
///
/// This rewrite is NOT safe to run unconditionally against the whole
/// table: `HirNodeId` is unique program-wide, but `LocalId` is scoped
/// **per function** (`LocalMinter::for_function` seeds every function's
/// counter back at 0), so `layout.locals` / `layout.params` can hold a
/// `LocalId` that also names a completely unrelated local in some OTHER
/// function's own stamped cleanup. Sweeping the whole table against one
/// function's `layout` would then misidentify that other function's local
/// as this frame's and rewrite its cleanup onto a foreign frame pointer.
/// `call_site_ids` — the throwing-site node ids collected from THIS
/// function's own body (`drop_insertion::collect_throwing_site_ids`, the
/// exact predicate `stamp_throwing_calls` keys by) — scopes the sweep to
/// entries that can only ever belong to this function.
///
/// Node ids that are re-keyed after this runs (the segmenter's fresh
/// re-entry `Await`, `segments::emit_suspension`) still get the correctly
/// rewritten statements, since re-keying only moves the already-rewritten
/// `Vec<HirStmt>` to its new key.
pub(super) fn rewrite_unwind_cleanups(
    program: &mut HirProgram,
    layout: &FrameLayout,
    ids: &mut NodeIdAllocator,
    span: Span,
    call_site_ids: &HashSet<HirNodeId>,
) {
    let mut rw = RefRewriter {
        layout,
        ids,
        current_span: span,
    };
    for (call_id, stmts) in program.call_site_unwind_cleanups.iter_mut() {
        if !call_site_ids.contains(call_id) {
            continue;
        }
        for stmt in stmts.iter_mut() {
            rw.visit_stmt(stmt);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirFunction, HirNodeId, HirProgram, LocalId};

    use super::*;
    use crate::hir_passes::async_lowering::frame::build_for;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A minimal async fn plus its synthesised frame layout — a real
    /// `build_for` result (its private field counter cannot be constructed
    /// by hand from this sibling module).
    fn async_frame() -> (HirProgram, FrameLayout) {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".to_string(),
            is_async: true,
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
        let (_p, layout) = async_frame();
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = RefRewriter {
            layout: &layout,
            ids: &mut ids,
            current_span: sp(),
        };
        let read = rw.field_read(ASYNC_STATE_FIELD_INDEX, HirType::I64, sp());
        let HirExprKind::Field(fe) = &read.kind else {
            panic!("field_read must build a Field access");
        };
        assert_eq!(
            fe.index, ASYNC_STATE_FIELD_INDEX,
            "reads the state word slot"
        );
        assert_eq!(fe.origin, layout.type_id, "origin is the frame struct");
        assert!(
            matches!(fe.receiver.kind, HirExprKind::Param(p) if p == FRAME_PARAM),
            "the receiver is the sole frame parameter"
        );
    }

    #[test]
    fn test_field_store_targets_the_named_frame_index() {
        let (_p, layout) = async_frame();
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = RefRewriter {
            layout: &layout,
            ids: &mut ids,
            current_span: sp(),
        };
        let store = rw.field_store(3, i64_literal(), sp());
        let HirStmtKind::Expression(e) = &store.kind else {
            panic!("field_store must build an expression statement");
        };
        let HirExprKind::Assign(a) = &e.kind else {
            panic!("the statement must be an assignment");
        };
        let HirLValue::Field { index, origin, .. } = &a.target else {
            panic!("the assignment target must be a frame field");
        };
        assert_eq!(*index, 3, "stores into the named frame field");
        assert_eq!(*origin, layout.type_id);
    }

    #[test]
    fn test_state_store_writes_the_state_word_slot() {
        let (_p, layout) = async_frame();
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = RefRewriter {
            layout: &layout,
            ids: &mut ids,
            current_span: sp(),
        };
        let store = rw.state_store(i128::from(ASYNC_STATE_DONE), sp());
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
            *index, ASYNC_STATE_FIELD_INDEX,
            "the state store targets word 0"
        );
        let HirExprKind::IntLiteral(v) = a.value.kind else {
            panic!("the stored value must be the state literal");
        };
        assert_eq!(
            v,
            i128::from(ASYNC_STATE_DONE),
            "the DONE state is written verbatim"
        );
    }

    /// A minimal async fn with one local (`LocalId(0)`), plus its
    /// synthesised frame layout — for `rewrite_unwind_cleanups`'s tests.
    fn async_frame_with_one_local() -> (HirProgram, FrameLayout) {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".to_string(),
            is_async: true,
            locals: vec![axle_hir::HirLocal {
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

    fn local_read_stmt(id: u32, local: axle_hir::LocalId) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(id),
                sp(),
                HirType::I32,
                HirExprKind::Local(local),
            )),
            sp(),
        )
    }

    /// `rewrite_unwind_cleanups` must rewrite a `Local` read inside a
    /// stamped cleanup that belongs to THIS function's own throwing sites
    /// (`call_site_ids`), and must NOT touch an entry outside that set —
    /// even when it names the exact same `LocalId` value, as another
    /// function's own (unrelated) local would (`LocalId` is scoped per
    /// function, not globally unique, per `LocalMinter::for_function`).
    /// Locks the cross-function-corruption guard the function documents:
    /// without the `call_site_ids` filter, the foreign entry below would be
    /// misread as this frame's own `LocalId(0)` and rewritten onto a frame
    /// pointer that has nothing to do with it.
    #[test]
    fn test_rewrite_unwind_cleanups_scopes_to_call_site_ids() {
        let (mut p, layout) = async_frame_with_one_local();
        let local = LocalId::new(0);
        let owned_call = HirNodeId::new(100);
        let foreign_call = HirNodeId::new(200);
        p.call_site_unwind_cleanups
            .insert(owned_call, vec![local_read_stmt(1, local)]);
        p.call_site_unwind_cleanups
            .insert(foreign_call, vec![local_read_stmt(2, local)]);

        let mut ids = NodeIdAllocator::new(1000);
        let scope: HashSet<HirNodeId> = [owned_call].into_iter().collect();
        rewrite_unwind_cleanups(&mut p, &layout, &mut ids, sp(), &scope);

        let owned_stmt = &p.call_site_unwind_cleanups[&owned_call][0];
        let HirStmtKind::Expression(e) = &owned_stmt.kind else {
            panic!("expected an Expression statement");
        };
        assert!(
            matches!(e.kind, HirExprKind::Field(_)),
            "the in-scope entry's Local must become a frame-field read: {:?}",
            e.kind
        );

        let foreign_stmt = &p.call_site_unwind_cleanups[&foreign_call][0];
        let HirStmtKind::Expression(e) = &foreign_stmt.kind else {
            panic!("expected an Expression statement");
        };
        assert!(
            matches!(e.kind, HirExprKind::Local(id) if id == local),
            "an out-of-scope entry (a foreign function's own LocalId(0)) \
             must be left untouched: {:?}",
            e.kind
        );
    }
}
