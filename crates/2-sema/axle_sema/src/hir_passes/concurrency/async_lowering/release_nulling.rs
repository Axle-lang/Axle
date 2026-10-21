//! Which frame fields a coroutine owns, and the null that pairs with each
//! release.
//!
//! Runs after the local→frame rewrite and before the segmenter, over the body
//! `drop_insertion` already wrote its cleanups into. Two outputs from one
//! walk: the fields a teardown must release — a field is on the list *because*
//! the body releases it, which is `drop_insertion`'s verdict that this scope
//! is the last owner — and a null store spliced after each release.
//!
//! The walk reaches a release wherever it lives: in the statement stream, and in
//! the unwind-cleanup list a raising node carries, which the body never lists
//! because the throw path runs it instead. A release in either place frees the
//! same frame field, so both need the null.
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

use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::naming::async_throw_temp_name;
use axle_hir::visitor::{self, HirVisit, HirVisitMut};
use axle_hir::{
    AsyncFrameArrayDrop, AsyncFrameDrop, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue,
    HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, NodeBuilder, NodeIdAllocator,
};

use axle_hir_facts::cfg::unwind;

use super::frame_release::{FrameSlots, ReleasedSlot};
use crate::hir_passes::LocalMinter;

/// The frame fields a body releases: the ones a runtime primitive frees, and the
/// owned arrays whose release codegen emits.
#[derive(Debug, Default)]
pub(super) struct ReleasedFields {
    pub(super) values: Vec<AsyncFrameDrop>,
    pub(super) arrays: Vec<AsyncFrameArrayDrop>,
}

impl ReleasedFields {
    /// Keep only the fields `kept` admits.
    pub(super) fn retain_fields(&mut self, kept: impl Fn(u32) -> bool) {
        self.values.retain(|drop| kept(drop.field));
        self.arrays.retain(|drop| kept(drop.field));
    }

    /// File `slot` under the list its release belongs to.
    fn record(&mut self, slot: ReleasedSlot) {
        match slot {
            ReleasedSlot::Value(drop) => self.values.push(drop),
            ReleasedSlot::Array(drop) => self.arrays.push(drop),
        }
    }
}

/// Record every owned frame field and null it where the body releases it.
///
/// A field the body releases from several places is recorded once per release;
/// the caller names each field once.
pub(super) fn run(
    body: &mut HirBlock,
    slots: FrameSlots,
    ids: &mut NodeIdAllocator,
) -> ReleasedFields {
    let mut walk = Nuller {
        slots,
        ids,
        released: ReleasedFields::default(),
    };
    walk.visit_block(body);
    walk.released
}

/// The frame fields `body` reads as a whole value outside their own releases —
/// a `return p`, a `q = p`, an argument.
///
/// Any of them may hand the payload on along a path that runs no release, and
/// that path leaves the pointer in the slot: an entry would have the teardown
/// release a value its new owner still holds. Which way it errs: towards a leak
/// on cancel. A projection (`p.a`, `p[i]`) reads through the payload and hands
/// nothing on, so it does not count.
pub(super) fn handed_on_fields(body: &HirBlock, slots: FrameSlots) -> HashSet<u32> {
    let mut walk = HandedOn {
        slots,
        fields: HashSet::new(),
    };
    walk.visit_block(body);
    walk.fields
}

struct Nuller<'a> {
    slots: FrameSlots,
    ids: &'a mut NodeIdAllocator,
    released: ReleasedFields,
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
            let nulled = self.slots.released_slot(&stmt);
            let span = stmt.span;
            out.push(stmt);
            if let Some(slot) = nulled {
                out.push(self.slots.null_store(self, slot.field(), span));
                self.released.record(slot);
            }
        }
        block.stmts = out;
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // A raising node's own unwind edge replays the same scope-exit cleanups
        // the body runs. A release inside it frees the very frame field the
        // fall-through frees, so it needs the same null — a null missing there
        // lets the frame teardown free the payload a second time.
        let span = expr.span;
        if let Some(cleanups) = unwind::node_unwind_cleanups_mut_keeping_set(expr) {
            let mut block = HirBlock::new(mem::take(cleanups), span);
            self.visit_block(&mut block);
            *cleanups = block.stmts;
        }
        visitor::walk_hir_expr_mut(self, expr);
    }
}

struct HandedOn {
    slots: FrameSlots,
    fields: HashSet<u32>,
}

impl HirVisit for HandedOn {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // A release's operand is the release, not a hand-off.
        if self.slots.released_slot(stmt).is_none() {
            visitor::walk_hir_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(field) = self.slots.field_of(expr) {
            self.fields.insert(field);
            return;
        }
        if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &expr.kind {
            if self.slots.is_field(&f.receiver) {
                return;
            }
        }
        if let HirExprKind::Index(i) = &expr.kind {
            if self.slots.is_field(&i.receiver) {
                self.visit_expr(&i.idx);
                return;
            }
        }
        // The count of an array field is read off its header; the pointer goes
        // nowhere.
        if let HirExprKind::ArrayLen(len) = &expr.kind {
            if self.slots.is_field(&len.receiver) {
                return;
            }
        }
        visitor::walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Field { receiver, .. } if self.slots.is_field(receiver) => {}
            HirLValue::Index { receiver, idx, .. } if self.slots.is_field(receiver) => {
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

/// The frame fields a `throw` hands to its exception, and the frame they live in.
///
/// `owned` is the set the descriptor frees unconditionally (the
/// `owns_ffi_string` fields of the layout); a field with a release statement is
/// left to [`handed_on_fields`], which keeps it off the descriptor.
pub(super) struct ThrownFields<'a> {
    pub(super) owned: &'a HashSet<u32>,
    pub(super) slots: FrameSlots,
}

impl ThrownFields<'_> {
    /// Hoist every direct read of an owned frame field out of a `throw`'s value
    /// and null the slot before the exception leaves, so the teardown descriptor
    /// that frees the field on the paths that do not throw — and on a cancel —
    /// cannot also free, in the exception's hands, the buffer the exception now
    /// owns.
    ///
    /// The read is hoisted, not dropped: `throw E(field)` must still build the
    /// exception from the buffer, and the null lands after it does. The minted
    /// temps are plain locals — they never cross a suspension — appended to
    /// `f.locals`.
    pub(super) fn null_in(
        &self,
        body: &mut HirBlock,
        ids: &mut NodeIdAllocator,
        f: &mut HirFunction,
    ) {
        let mut hoist = ThrowHoist {
            thrown: self,
            ids,
            minter: LocalMinter::for_function(f),
            capturing: false,
            caps: Vec::new(),
        };
        hoist.visit_block(body);
        hoist.minter.commit_to(f);
    }
}

/// A frame-field read lifted out of a `throw`'s value, with the slot it names.
struct Handoff {
    index: u32,
    local: LocalId,
    read: HirExpr,
    ty: HirType,
    span: Span,
}

struct ThrowHoist<'a> {
    thrown: &'a ThrownFields<'a>,
    ids: &'a mut NodeIdAllocator,
    minter: LocalMinter,
    /// Set while walking a `throw`'s value, so only its reads are captured.
    capturing: bool,
    caps: Vec<Handoff>,
}

impl NodeBuilder for ThrowHoist<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for ThrowHoist<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        let mut out: Vec<HirStmt> = Vec::with_capacity(block.stmts.len());
        for mut stmt in block.stmts.drain(..) {
            if let HirStmtKind::Throw(t) = &mut stmt.kind {
                self.capturing = true;
                self.caps.clear();
                visitor::walk_hir_expr_mut(self, &mut t.value);
                self.capturing = false;
                let caps = mem::take(&mut self.caps);
                out.extend(self.handoff_stmts(caps));
            }
            visitor::walk_hir_stmt_mut(self, &mut stmt);
            out.push(stmt);
        }
        block.stmts = out;
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if self.capturing {
            if let Some(index) = self.thrown.slots.field_of(expr) {
                if self.thrown.owned.contains(&index) {
                    let ty = expr.ty.clone();
                    let span = expr.span;
                    let local =
                        self.minter
                            .fresh(|id| async_throw_temp_name(id.0), ty.clone(), span);
                    let read = mem::replace(
                        expr,
                        self.build_expr(span, ty.clone(), HirExprKind::Local(local)),
                    );
                    self.caps.push(Handoff {
                        index,
                        local,
                        read,
                        ty,
                        span,
                    });
                    return;
                }
            }
        }
        visitor::walk_hir_expr_mut(self, expr);
    }
}

impl ThrowHoist<'_> {
    /// The `let __thwN = <field read>;` declarations, then the null stores that
    /// clear the slots — the throw that follows reads the temps, so clearing
    /// the frame after the reads is what keeps the exception whole.
    fn handoff_stmts(&mut self, caps: Vec<Handoff>) -> Vec<HirStmt> {
        let mut out = Vec::with_capacity(caps.len() * 2);
        let mut nulls = Vec::with_capacity(caps.len());
        for cap in caps {
            let Handoff {
                index,
                local,
                read,
                ty,
                span,
            } = cap;
            out.push(HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local,
                    name: async_throw_temp_name(local.0),
                    ty,
                    init: Some(read),
                    mutability: Mutability::Mutable,
                }),
                span,
            ));
            nulls.push(self.thrown.slots.null_store(self, index, span));
        }
        out.extend(nulls);
        out
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{
        AccessBytes, ArrayRelease, HirAwait, HirFieldExpr, HirNodeId, RefcountAtomicity, TypeId,
    };

    use super::*;
    use crate::hir_passes::concurrency::async_lowering::FRAME_PARAM;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `frame.<index>` — the operand a release names when it frees a frame
    /// field, the shape `drop_insertion` writes into an unwind-cleanup list.
    fn frame_field_read(index: u32, frame_ty: TypeId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(frame_ty))),
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(HirExpr::new(
                    HirNodeId::new(3),
                    sp(),
                    HirType::HeapOwned(Box::new(HirType::User(frame_ty))),
                    HirExprKind::Param(FRAME_PARAM),
                )),
                index,
                origin: frame_ty,
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// The scope-exit release `drop_insertion` puts in a raising node's unwind
    /// list: a `RefcountDec` on a frame field.
    fn release_stmt(index: u32, frame_ty: TypeId) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(1),
                sp(),
                HirType::HeapShared(Box::new(HirType::User(frame_ty))),
                HirExprKind::RefcountDec {
                    class_id: Some(frame_ty),
                    atomicity: RefcountAtomicity::default(),
                    nullability: Default::default(),
                    inner: Box::new(frame_field_read(index, frame_ty)),
                    last_drop: Default::default(),
                },
            )),
            sp(),
        )
    }

    /// A body holding one `await` whose unwind edge replays a release of frame
    /// field `3`. The release is reachable from no statement of the body, so
    /// only the node-carrying walk finds it.
    fn body_with_an_await_unwind_release(frame_ty: TypeId) -> HirBlock {
        let mut awaited = HirExpr::new(
            HirNodeId::new(4),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(HirExpr::new(
                    HirNodeId::new(5),
                    sp(),
                    HirType::Future(Box::new(HirType::I32)),
                    HirExprKind::NullLiteral,
                )),
                unwind: Default::default(),
            }),
        );
        unwind::set_node_unwind_cleanups(
            &mut awaited,
            &[release_stmt(3, frame_ty)],
            axle_hir::CleanupSetId::UNSHAREABLE,
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(awaited), sp())],
            sp(),
        )
    }

    /// A release living in a raising node's unwind edge must be nulled exactly
    /// like one in the statement stream: the throw path frees the frame field,
    /// and without the null the frame teardown frees it again — a double free.
    /// The release is in no body statement, so this reddens as soon as the walk
    /// stops reaching the node-borne list.
    #[test]
    fn test_run_nulls_a_release_in_a_node_unwind_edge() {
        let frame_ty = TypeId::new(9);
        let mut body = body_with_an_await_unwind_release(frame_ty);
        let mut ids = NodeIdAllocator::new(0);

        let drops = run(&mut body, FrameSlots::of(frame_ty), &mut ids);

        assert!(
            drops.values.iter().any(|d| d.field == 3),
            "the frame field the unwind release frees must be recorded: {drops:?}"
        );
        let HirStmtKind::Expression(e) = &body.stmts[0].kind else {
            panic!("the body holds one expression statement");
        };
        let cleanups =
            unwind::node_unwind_cleanups(e).expect("the edge still carries its replay list");
        assert_eq!(
            cleanups.len(),
            2,
            "the release and the null store spliced after it: {cleanups:?}"
        );
        let HirStmtKind::Expression(after) = &cleanups[1].kind else {
            panic!("the spliced statement is an expression");
        };
        let HirExprKind::Assign(assign) = &after.kind else {
            panic!("the spliced statement is the null store");
        };
        assert!(
            matches!(&assign.target, HirLValue::Field { index, .. } if *index == 3),
            "the null store targets the released frame field: {:?}",
            assign.target
        );
        assert!(
            matches!(assign.value.kind, HirExprKind::NullLiteral),
            "the store writes null into the slot"
        );
    }

    /// `frame.<index>` typed as a dynamic `i64[]`.
    fn array_field_read(index: u32, frame_ty: TypeId) -> HirExpr {
        let mut read = frame_field_read(index, frame_ty);
        read.ty = HirType::Array {
            elem: Box::new(HirType::I64),
            size: axle_hir::ArraySize::Dynamic,
        };
        read
    }

    fn body_of(stmt: HirStmt) -> HirBlock {
        HirBlock::new(vec![stmt], sp())
    }

    /// The frame struct of the array fixtures, and the fields they release.
    const ARRAY_FRAME_TYPE: u32 = 9;
    const BUFFER_FIELD: u32 = 4;
    const WALKED_FIELD: u32 = 2;

    /// A buffer-only release of an array field is a frame entry that carries the
    /// release the body chose, and the slot is nulled where it runs.
    #[test]
    fn test_run_records_a_drop_array_release_as_an_array_entry() {
        let frame_ty = TypeId::new(ARRAY_FRAME_TYPE);
        let mut body = body_of(HirStmt::new(
            HirStmtKind::DropArray {
                ptr: array_field_read(BUFFER_FIELD, frame_ty),
                has_header: true,
                free_size: None,
            },
            sp(),
        ));
        let mut ids = NodeIdAllocator::new(0);

        let released = run(&mut body, FrameSlots::of(frame_ty), &mut ids);

        assert_eq!(
            released.arrays,
            vec![AsyncFrameArrayDrop {
                field: BUFFER_FIELD,
                release: ArrayRelease::Buffer {
                    has_header: true,
                    free_size: None,
                },
            }]
        );
        assert!(released.values.is_empty());
        assert_eq!(body.stmts.len(), 2, "the release and the null after it");
    }

    /// A walked release keeps the element cleanup and the array's type: the
    /// function codegen emits needs both, and neither is recoverable from the
    /// frame.
    #[test]
    fn test_run_records_a_free_array_release_with_its_cleanup_and_type() {
        let frame_ty = TypeId::new(ARRAY_FRAME_TYPE);
        let read = array_field_read(WALKED_FIELD, frame_ty);
        let array = read.ty.clone();
        let mut body = body_of(HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: read,
                element_cleanup: axle_hir::ArrayElementCleanup::FreeString,
            },
            sp(),
        ));
        let mut ids = NodeIdAllocator::new(0);

        let released = run(&mut body, FrameSlots::of(frame_ty), &mut ids);

        assert_eq!(
            released.arrays,
            vec![AsyncFrameArrayDrop {
                field: WALKED_FIELD,
                release: ArrayRelease::Walked {
                    array,
                    element_cleanup: axle_hir::ArrayElementCleanup::FreeString,
                },
            }]
        );
    }

    /// Reading the length of an array field hands nothing on; reading the field
    /// whole does.
    #[test]
    fn test_handed_on_fields_treats_an_array_length_as_a_projection() {
        let frame_ty = TypeId::new(ARRAY_FRAME_TYPE);
        let length = HirExpr::new(
            HirNodeId::new(6),
            sp(),
            HirType::I64,
            HirExprKind::ArrayLen(axle_hir::HirArrayLen {
                receiver: Box::new(array_field_read(BUFFER_FIELD, frame_ty)),
                len_source: Default::default(),
            }),
        );
        let len_only = body_of(HirStmt::new(HirStmtKind::Expression(length), sp()));
        let slots = FrameSlots::of(frame_ty);
        assert!(handed_on_fields(&len_only, slots).is_empty());

        let whole = body_of(HirStmt::new(
            HirStmtKind::Expression(array_field_read(BUFFER_FIELD, frame_ty)),
            sp(),
        ));
        assert!(handed_on_fields(&whole, slots).contains(&BUFFER_FIELD));
    }
}
