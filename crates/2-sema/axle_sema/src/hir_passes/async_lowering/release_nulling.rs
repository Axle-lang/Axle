//! Which frame fields a coroutine owns, and the null that pairs with each
//! release.
//!
//! Runs after the local→frame rewrite and before the segmenter, over the body
//! `drop_insertion` already wrote its cleanups into. Two outputs from one
//! walk: the fields a teardown must release — a field is on the list *because*
//! the body releases it, which is `drop_insertion`'s verdict that this scope
//! is the last owner — and a null store spliced after each release.
//!
//! Both, because the same descriptor is walked on every teardown path. On a
//! cancel the body never ran its releases and the payloads are still there; on
//! a completion it did, and the null is what stops the walk freeing them
//! twice. Every runtime release primitive is null-safe, so neither path has to
//! say which it is.
//!
//! A release is evidence for the paths that run it, not for every path: a
//! field the body also hands on as a whole value (`return p`) leaves the frame
//! on a path with no release and no null. [`handed_on_fields`] names those, and
//! the caller keeps them off the descriptor.
//!
//! Entry: the body is frame-rewritten and unsegmented, so a release and its
//! null are still adjacent. Exit: every recorded field is nulled at each of
//! its releases, and every nulled field is recorded.

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::Span;
use axle_hir::visitor::{self, HirVisit, HirVisitMut};
use axle_hir::{
    AccessBytes, AsyncDropKind, AsyncFrameDrop, HirAssignExpr, HirBlock, HirExpr, HirExprKind,
    HirLValue, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, NodeBuilder, NodeIdAllocator,
    ParamId, TypeId,
};

/// Record every owned frame field and null it where the body releases it.
///
/// `frame_param` is the rewritten body's sole parameter — the frame pointer
/// every field read is rooted at.
pub(super) fn run(
    body: &mut HirBlock,
    frame_param: ParamId,
    frame_ty: TypeId,
    ids: &mut NodeIdAllocator,
) -> Vec<AsyncFrameDrop> {
    let mut walk = Nuller {
        frame_param,
        frame_ty,
        ids,
        drops: Vec::new(),
    };
    walk.visit_block(body);
    walk.finish()
}

/// The same discipline for the releases that are not in the body: the unwind
/// cleanups `drop_insertion` snapshotted, which release the same fields the
/// fall-through does. Left out, the throw path frees the payload and leaves
/// the pointer in the slot for the teardown to free again.
///
/// `sites` scopes the sweep to this function's own throwing sites, for the
/// reason `rewrite_unwind_cleanups` states: a `LocalId` is unique per function.
pub(super) fn run_unwind_cleanups(
    program: &mut HirProgram,
    sites: &HashSet<HirNodeId>,
    frame_param: ParamId,
    frame_ty: TypeId,
    ids: &mut NodeIdAllocator,
    span: Span,
) -> Vec<AsyncFrameDrop> {
    let mut walk = Nuller {
        frame_param,
        frame_ty,
        ids,
        drops: Vec::new(),
    };
    for (site, stmts) in program.call_site_unwind_cleanups.iter_mut() {
        if !sites.contains(site) {
            continue;
        }
        let mut block = HirBlock::new(mem::take(stmts), span);
        walk.visit_block(&mut block);
        *stmts = block.stmts;
    }
    walk.finish()
}

/// The frame fields `body` reads as a whole value outside their own releases —
/// a `return p`, a `q = p`, an argument.
///
/// Any of them may hand the payload on along a path that runs no release, and
/// that path leaves the pointer in the slot: an entry would have the teardown
/// release a value its new owner still holds. Which way it errs: towards a leak
/// on cancel. A projection (`p.a`, `p[i]`) reads through the payload and hands
/// nothing on, so it does not count.
pub(super) fn handed_on_fields(body: &HirBlock, frame_param: ParamId) -> HashSet<u32> {
    let mut walk = HandedOn {
        frame_param,
        fields: HashSet::new(),
    };
    walk.visit_block(body);
    walk.fields
}

impl Nuller<'_> {
    /// The fields this walk found, each named once.
    fn finish(mut self) -> Vec<AsyncFrameDrop> {
        self.drops.sort_by_key(|d| d.field);
        self.drops.dedup();
        self.drops
    }
}

struct Nuller<'a> {
    frame_param: ParamId,
    frame_ty: TypeId,
    ids: &'a mut NodeIdAllocator,
    drops: Vec<AsyncFrameDrop>,
}

impl NodeBuilder for Nuller<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Nuller<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        visitor::walk_hir_block_mut(self, block);
        // Splice after the descent, so a release nested in an inner block is
        // already nulled by the time this level re-indexes around its own.
        let mut out: Vec<HirStmt> = Vec::with_capacity(block.stmts.len());
        for stmt in block.stmts.drain(..) {
            let nulled = released_field(&stmt, self.frame_param);
            let span = stmt.span;
            out.push(stmt);
            if let Some(drop) = nulled {
                out.push(self.null_store(drop.field, span));
                self.drops.push(drop);
            }
        }
        block.stmts = out;
    }
}

impl Nuller<'_> {
    /// `frame.field#idx = null` — the store that makes the teardown's walk a
    /// no-op for a payload the body already released.
    fn null_store(&mut self, idx: u32, span: Span) -> HirStmt {
        let null = self.build_expr(span, HirType::Ptr(None), HirExprKind::NullLiteral);
        let frame_ty = HirType::HeapOwned(Box::new(HirType::User(self.frame_ty)));
        let frame = self.build_expr(span, frame_ty, HirExprKind::Param(self.frame_param));
        let origin = self.frame_ty;
        let assign = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(frame),
                    index: idx,
                    origin,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(null),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }
}

struct HandedOn {
    frame_param: ParamId,
    fields: HashSet<u32>,
}

impl HirVisit for HandedOn {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // A release's operand is the release, not a hand-off.
        if released_field(stmt, self.frame_param).is_none() {
            visitor::walk_hir_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(field) = frame_field_of(expr, self.frame_param) {
            self.fields.insert(field);
            return;
        }
        if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &expr.kind {
            if frame_field_of(&f.receiver, self.frame_param).is_some() {
                return;
            }
        }
        if let HirExprKind::Index(i) = &expr.kind {
            if frame_field_of(&i.receiver, self.frame_param).is_some() {
                self.visit_expr(&i.idx);
                return;
            }
        }
        visitor::walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Field { receiver, .. }
                if frame_field_of(receiver, self.frame_param).is_some() => {}
            HirLValue::Index { receiver, idx, .. }
                if frame_field_of(receiver, self.frame_param).is_some() =>
            {
                self.visit_expr(idx);
            }
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => visitor::walk_hir_lvalue(self, lvalue),
        }
    }
}

/// The frame field `stmt` releases, for the three releases the runtime can
/// perform on its own.
///
/// The kind is read off the **statement** — the release `drop_insertion`
/// chose — not re-derived from the field's type (CONV-001). A shape with no
/// runtime counterpart (a `T[]`'s header-bearing buffer, an enum payload)
/// gets no entry: a leak on cancel, never a double free.
fn released_field(stmt: &HirStmt, frame_param: ParamId) -> Option<AsyncFrameDrop> {
    let (operand, kind) = match &stmt.kind {
        HirStmtKind::StringFree(e) => (e, AsyncDropKind::String),
        HirStmtKind::DropOwnedObject {
            class_id: Some(class),
            ptr,
            ..
        } => (ptr, AsyncDropKind::Owned(*class)),
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::RefcountDec {
                class_id: Some(class),
                inner,
                ..
            } => (inner.as_ref(), AsyncDropKind::Shared(*class)),
            _ => return None,
        },
        _ => return None,
    };
    Some(AsyncFrameDrop {
        field: frame_field_of(operand, frame_param)?,
        kind,
    })
}

/// The frame-field index `expr` reads, when it is a direct read of one.
///
/// Deliberately not peeled through a projection: `frame.obj.inner` names a
/// field of the *object*, which that object's own teardown releases, and
/// nulling the frame slot for it would both mis-record the descriptor and
/// leave the real owner's field dangling.
fn frame_field_of(expr: &HirExpr, frame_param: ParamId) -> Option<u32> {
    let HirExprKind::Field(f) = &expr.kind else {
        return None;
    };
    match &f.receiver.kind {
        HirExprKind::Param(p) if *p == frame_param => Some(f.index),
        _ => None,
    }
}
