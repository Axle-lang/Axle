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

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming::async_throw_temp_name;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AsyncFrameArrayDrop, AsyncFrameDrop};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor;
use axle_hir::visitor::{HirVisit, HirVisitMut};

use axle_sema_facts::cfg::unwind;

use super::departure_hoist::PlacedDepartures;
use super::flag_classes::{CopyComponents, FieldCopy, FlagClasses};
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

/// The frame fields `body` hands on: read as a whole value outside their own
/// releases and outside the departures [`super::departure_hoist`] placed — a
/// `return p`, an argument, a store into anything but a frame field — with
/// every field one payload may share with them.
///
/// Any of them may hand the payload on along a path that runs no release, and
/// that path leaves the pointer in the slot: an entry would have the teardown
/// release a value its new owner still holds. Which way it errs: towards a leak
/// on cancel. A projection (`p.a`, `p[i]`) reads through the payload and hands
/// nothing on, so it does not count; neither does a copy `q = p` between two
/// frame fields, which only widens the payload's component.
///
/// Beside the hand-ons, a component two of whose fields are released under one
/// guard stays off whole (one payload, two entries) unless neither field can be
/// an entry (`FlagClasses::share_a_guard_among_entries`), the unreleased members of a
/// component the body releases stay off (a moved-in parameter copied into a
/// binding would file the payload a second time), and so does a field a flag
/// guards whose sets do not all mark a departure: a set may leave a value the
/// name does not own in the slot.
pub(super) fn handed_on_fields(
    body: &HirBlock,
    slots: FrameSlots,
    flags: &FlagClasses,
    copies: &CopyComponents,
    departures: &PlacedDepartures,
) -> HashSet<u32> {
    let mut handed: HashSet<u32> = departures.unplaced.clone();
    for field in WholeReads::of_block(body, slots, &departures.temps) {
        handed.extend(copies.component_of(field));
    }
    for component in copies.linked() {
        if flags.share_a_guard_among_entries(component) {
            handed.extend(component.iter().copied());
        }
        // The released member is the payload's entry; a moved-in parameter
        // the payload was copied from must not file a second one.
        if component.iter().any(|field| flags.is_released(*field)) {
            handed.extend(component.iter().filter(|field| !flags.is_released(**field)));
        }
    }
    handed.extend(flags.foreign_guarded().iter().copied());
    handed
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

/// The frame fields a statement, an expression or a block reads as a whole
/// value; releases, copies between frame fields and the declarations of the
/// `departed` temporaries excepted.
pub(super) struct WholeReads<'a> {
    slots: FrameSlots,
    departed: &'a HashSet<LocalId>,
    fields: HashSet<u32>,
}

impl<'a> WholeReads<'a> {
    fn new(slots: FrameSlots, departed: &'a HashSet<LocalId>) -> Self {
        Self {
            slots,
            departed,
            fields: HashSet::new(),
        }
    }

    pub(super) fn of_block(
        body: &HirBlock,
        slots: FrameSlots,
        departed: &'a HashSet<LocalId>,
    ) -> HashSet<u32> {
        let mut walk = Self::new(slots, departed);
        walk.visit_block(body);
        walk.fields
    }

    pub(super) fn of_stmt(
        stmt: &HirStmt,
        slots: FrameSlots,
        departed: &'a HashSet<LocalId>,
    ) -> HashSet<u32> {
        let mut walk = Self::new(slots, departed);
        walk.visit_stmt(stmt);
        walk.fields
    }

    pub(super) fn of_expr(
        expr: &HirExpr,
        slots: FrameSlots,
        departed: &'a HashSet<LocalId>,
    ) -> HashSet<u32> {
        let mut walk = Self::new(slots, departed);
        walk.visit_expr(expr);
        walk.fields
    }

    /// `true` for the declaration of a temporary a departure lifted a slot
    /// read into.
    fn declares_a_departure(&self, stmt: &HirStmt) -> bool {
        matches!(&stmt.kind, HirStmtKind::VariableDecl(decl) if self.departed.contains(&decl.local))
    }
}

impl HirVisit for WholeReads<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // A release's operand is the release, not a hand-off.
        if self.slots.released_slot(stmt).is_none() && !self.declares_a_departure(stmt) {
            visitor::walk_hir_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if FieldCopy::of(expr, self.slots).is_some() {
            return;
        }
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
    use std::collections::{HashMap, HashSet};

    use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId, TypeId};
    use axle_hir_core::naming::ASYNC_FRAME_PARAM_ID;
    use axle_hir_core::ops::UnaryOp;
    use axle_hir_core::verdict::{
        AccessBytes, ArrayRelease, AsyncDropKind, LocalRole, RefcountAtomicity, SlotClaim,
    };

    use axle_hir::expr::{
        HirAssignExpr, HirAwait, HirCallExpr, HirCallTarget, HirFieldExpr, HirIndexExpr,
        HirUnaryExpr,
    };
    use axle_hir::program::HirLocal;
    use axle_hir::stmt::{HirIfStmt, HirThrowStmt};

    use super::*;

    const SCRATCH_FRAME: u32 = 9;
    const STRING_FIELD: u32 = 2;
    const UNOWNED_FIELD: u32 = 3;
    const READ_FIELD: u32 = 5;
    const FOREIGN_PARAM: u32 = 5;
    const SINK_FN: u32 = 3;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// [`handed_on_fields`] of a body with no drop flag and no departure.
    fn handed_on(body: &HirBlock, slots: FrameSlots) -> HashSet<u32> {
        let flags = FlagClasses::of(body, slots, &[], &HashMap::new());
        let copies = CopyComponents::of(body, slots);
        handed_on_fields(body, slots, &flags, &copies, &PlacedDepartures::default())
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
                    HirExprKind::Param(ASYNC_FRAME_PARAM_ID),
                )),
                index,
                origin: frame_ty,
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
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
            axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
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
            size: axle_hir_core::ty::ArraySize::Dynamic,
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
                element_cleanup: axle_hir_core::verdict::ArrayElementCleanup::FreeString,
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
                    element_cleanup: axle_hir_core::verdict::ArrayElementCleanup::FreeString,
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
            HirExprKind::ArrayLen(axle_hir::expr::HirArrayLen {
                receiver: Box::new(array_field_read(BUFFER_FIELD, frame_ty)),
                len_source: Default::default(),
            }),
        );
        let len_only = body_of(HirStmt::new(HirStmtKind::Expression(length), sp()));
        let slots = FrameSlots::of(frame_ty);
        assert!(handed_on(&len_only, slots).is_empty());

        let whole = body_of(HirStmt::new(
            HirStmtKind::Expression(array_field_read(BUFFER_FIELD, frame_ty)),
            sp(),
        ));
        assert!(handed_on(&whole, slots).contains(&BUFFER_FIELD));
    }

    fn bool_lit() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn int_lit(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    fn expr_stmt(expr: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(expr), sp())
    }

    fn call_of(fid: u32, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(fid)),
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn throw_of(value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value,
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        )
    }

    /// `frame.<index> = null` — the store a release is paired with.
    fn is_null_store_of(stmt: &HirStmt, index: u32) -> bool {
        let HirStmtKind::Expression(e) = &stmt.kind else {
            return false;
        };
        let HirExprKind::Assign(a) = &e.kind else {
            return false;
        };
        matches!(&a.target, HirLValue::Field { index: i, .. } if *i == index)
            && matches!(a.value.kind, HirExprKind::NullLiteral)
    }

    /// `frame.<index>`, read through a parameter other than the frame pointer.
    fn foreign_field_read(index: u32, frame_ty: TypeId) -> HirExpr {
        let mut read = frame_field_read(index, frame_ty);
        if let HirExprKind::Field(field) = &mut read.kind {
            *field.receiver = HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(frame_ty))),
                HirExprKind::Param(ParamId::new(FOREIGN_PARAM)),
            );
        }
        read
    }

    /// A release the body makes on a frame field is nulled right after it: the
    /// teardown that runs later must find the slot cleared, so the store cannot
    /// precede the release it pairs with.
    #[test]
    fn test_run_splices_the_null_store_right_after_the_release() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let mut body = body_of(HirStmt::new(
            HirStmtKind::StringFree(frame_field_read(STRING_FIELD, frame_ty)),
            sp(),
        ));
        run(
            &mut body,
            FrameSlots::of(frame_ty),
            &mut NodeIdAllocator::new(0),
        );
        assert_eq!(body.stmts.len(), 2, "{:?}", body.stmts);
        assert!(matches!(body.stmts[0].kind, HirStmtKind::StringFree(_)));
        assert!(
            is_null_store_of(&body.stmts[1], STRING_FIELD),
            "the null store follows the release: {:?}",
            body.stmts[1].kind
        );
    }

    /// A decrement with no class to name is not filed: the descriptor would have
    /// no destructor to call, so the field is left to leak on cancel.
    #[test]
    fn test_run_files_nothing_for_a_refcount_dec_without_a_class() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let dec = expr_stmt(HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::RefcountDec {
                class_id: None,
                inner: Box::new(frame_field_read(UNOWNED_FIELD, frame_ty)),
                atomicity: RefcountAtomicity::default(),
                nullability: Default::default(),
                last_drop: Default::default(),
            },
        ));
        let mut body = body_of(dec);
        let released = run(
            &mut body,
            FrameSlots::of(frame_ty),
            &mut NodeIdAllocator::new(0),
        );
        assert!(
            released.values.is_empty() && released.arrays.is_empty(),
            "{released:?}"
        );
        assert_eq!(body.stmts.len(), 1, "no null store is spliced");
    }

    /// An owned-object release without a class is not filed for the same reason:
    /// the class is what sizes and destroys the object.
    #[test]
    fn test_run_files_nothing_for_an_owned_object_release_without_a_class() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let release = HirStmt::new(
            HirStmtKind::DropOwnedObject {
                class_id: None,
                ptr: frame_field_read(UNOWNED_FIELD, frame_ty),
                nullable: false,
            },
            sp(),
        );
        let mut body = body_of(release);
        let released = run(
            &mut body,
            FrameSlots::of(frame_ty),
            &mut NodeIdAllocator::new(0),
        );
        assert!(released.values.is_empty(), "{released:?}");
        assert_eq!(body.stmts.len(), 1, "no null store is spliced");
    }

    /// A string free of a frame field is filed as a string entry for the
    /// descriptor, under that field's index.
    #[test]
    fn test_run_files_a_string_free_of_a_frame_field_as_a_string_entry() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let mut body = body_of(HirStmt::new(
            HirStmtKind::StringFree(frame_field_read(STRING_FIELD, frame_ty)),
            sp(),
        ));
        let released = run(
            &mut body,
            FrameSlots::of(frame_ty),
            &mut NodeIdAllocator::new(0),
        );
        assert_eq!(
            released.values,
            vec![AsyncFrameDrop {
                field: STRING_FIELD,
                kind: AsyncDropKind::String,
                claim: SlotClaim::Always,
            }]
        );
        assert!(released.arrays.is_empty());
    }

    /// A release of a plain local names no frame field, so nothing is filed and
    /// nothing is nulled: the local is not the frame's to clear.
    #[test]
    fn test_run_files_nothing_for_a_release_of_a_plain_local() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let local = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::String,
            HirExprKind::Local(LocalId::new(0)),
        );
        let mut body = body_of(HirStmt::new(HirStmtKind::StringFree(local), sp()));
        let released = run(
            &mut body,
            FrameSlots::of(frame_ty),
            &mut NodeIdAllocator::new(0),
        );
        assert!(released.values.is_empty(), "{released:?}");
        assert_eq!(body.stmts.len(), 1);
    }

    /// A field of another parameter shares an index with a frame field but is
    /// not one: filing it would null a slot the frame does not own.
    #[test]
    fn test_run_files_nothing_for_a_field_of_another_parameter() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let mut body = body_of(HirStmt::new(
            HirStmtKind::StringFree(foreign_field_read(STRING_FIELD, frame_ty)),
            sp(),
        ));
        let released = run(
            &mut body,
            FrameSlots::of(frame_ty),
            &mut NodeIdAllocator::new(0),
        );
        assert!(released.values.is_empty(), "{released:?}");
        assert_eq!(body.stmts.len(), 1);
    }

    /// A release inside an `if` arm is nulled on that arm's path: the teardown
    /// must see the slot cleared only where the release ran.
    #[test]
    fn test_run_nulls_a_release_inside_a_nested_block() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: HirBlock::new(
                    vec![HirStmt::new(
                        HirStmtKind::StringFree(frame_field_read(STRING_FIELD, frame_ty)),
                        sp(),
                    )],
                    sp(),
                ),
                else_arm: None,
            }),
            sp(),
        );
        let mut body = body_of(branch);
        let released = run(
            &mut body,
            FrameSlots::of(frame_ty),
            &mut NodeIdAllocator::new(0),
        );
        assert_eq!(released.values.len(), 1, "{released:?}");
        let HirStmtKind::If(ifs) = &body.stmts[0].kind else {
            panic!("the branch stays an if");
        };
        assert_eq!(ifs.then_block.stmts.len(), 2, "{:?}", ifs.then_block.stmts);
        assert!(is_null_store_of(&ifs.then_block.stmts[1], STRING_FIELD));
    }

    /// The operand of a release is the release itself, not a hand-off of the
    /// payload: a body that only frees a field hands nothing on.
    #[test]
    fn test_handed_on_fields_ignores_the_operand_of_a_release() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let body = body_of(HirStmt::new(
            HirStmtKind::StringFree(frame_field_read(STRING_FIELD, frame_ty)),
            sp(),
        ));
        assert!(handed_on(&body, FrameSlots::of(frame_ty)).is_empty());
    }

    /// `return p` hands the whole payload to the caller, so the frame must not
    /// file a release for it.
    #[test]
    fn test_handed_on_fields_records_a_whole_field_read_in_a_return() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let body = body_of(HirStmt::new(
            HirStmtKind::Return(Some(frame_field_read(STRING_FIELD, frame_ty))),
            sp(),
        ));
        assert!(handed_on(&body, FrameSlots::of(frame_ty)).contains(&STRING_FIELD));
    }

    /// A read of one member of a field reads through the payload and hands
    /// nothing on: the member's own owner releases it.
    #[test]
    fn test_handed_on_fields_treats_a_field_of_a_field_as_a_projection() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let projection = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I32,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(frame_field_read(STRING_FIELD, frame_ty)),
                index: 0,
                origin: frame_ty,
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        );
        let handed = handed_on(&body_of(expr_stmt(projection)), FrameSlots::of(frame_ty));
        assert!(!handed.contains(&STRING_FIELD), "{handed:?}");
    }

    /// Indexing a frame array reads through it, so the array field is not handed
    /// on; the index expression is an ordinary read, so a field used as the index
    /// is.
    #[test]
    fn test_handed_on_fields_reads_an_index_into_a_field_only_through_its_index() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let indexed = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(frame_field_read(STRING_FIELD, frame_ty)),
                idx: Box::new(frame_field_read(READ_FIELD, frame_ty)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: Default::default(),
            }),
        );
        let handed = handed_on(&body_of(expr_stmt(indexed)), FrameSlots::of(frame_ty));
        assert!(!handed.contains(&STRING_FIELD), "{handed:?}");
        assert!(handed.contains(&READ_FIELD), "{handed:?}");
    }

    /// `frame.<target> = frame.<source>`.
    fn field_copy_stmt(source: u32, target: u32, frame_ty: TypeId) -> HirStmt {
        let frame = frame_field_read(source, frame_ty);
        let HirExprKind::Field(read) = &frame.kind else {
            panic!("a frame field read is a field expression");
        };
        expr_stmt(HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: read.receiver.clone(),
                    index: target,
                    origin: frame_ty,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(frame.clone()),
            }),
        ))
    }

    /// A copy between two frame fields hands nothing on by itself: the payload
    /// sits in both slots, and only a whole read of one hands it on.
    #[test]
    fn test_handed_on_fields_a_bare_copy_between_frame_fields_hands_nothing_on() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let body = body_of(field_copy_stmt(STRING_FIELD, READ_FIELD, frame_ty));
        let handed = handed_on(&body, FrameSlots::of(frame_ty));
        assert!(handed.is_empty(), "{handed:?}");
    }

    /// When the body releases the copy's source, the source stays on the
    /// descriptor and the copy it was stored into is kept off: one payload,
    /// one entry.
    #[test]
    fn test_handed_on_fields_a_released_copy_source_stays_and_its_copy_is_kept_off() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let body = HirBlock::new(
            vec![
                field_copy_stmt(STRING_FIELD, READ_FIELD, frame_ty),
                release_stmt(STRING_FIELD, frame_ty),
            ],
            sp(),
        );
        let handed = handed_on(&body, FrameSlots::of(frame_ty));
        assert!(!handed.contains(&STRING_FIELD), "{handed:?}");
        assert!(handed.contains(&READ_FIELD), "{handed:?}");
    }

    /// A whole read of the copy hands on the payload, and with it every slot
    /// of the payload's component, the released source included.
    #[test]
    fn test_handed_on_fields_a_whole_read_of_a_copy_hands_on_its_source() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let body = HirBlock::new(
            vec![
                field_copy_stmt(STRING_FIELD, READ_FIELD, frame_ty),
                release_stmt(STRING_FIELD, frame_ty),
                HirStmt::new(
                    HirStmtKind::Return(Some(frame_field_read(READ_FIELD, frame_ty))),
                    sp(),
                ),
            ],
            sp(),
        );
        let handed = handed_on(&body, FrameSlots::of(frame_ty));
        assert!(handed.contains(&STRING_FIELD), "{handed:?}");
        assert!(handed.contains(&READ_FIELD), "{handed:?}");
    }

    /// A store into a projection of a frame field writes through the payload and
    /// hands nothing on.
    #[test]
    fn test_handed_on_fields_a_store_into_a_field_projection_hands_nothing_on() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let store = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(frame_field_read(STRING_FIELD, frame_ty)),
                    index: 0,
                    origin: frame_ty,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(int_lit(1)),
            }),
        );
        let handed = handed_on(&body_of(expr_stmt(store)), FrameSlots::of(frame_ty));
        assert!(!handed.contains(&STRING_FIELD), "{handed:?}");
    }

    /// The frame fields of the parted-member case below: the member's slot
    /// and the snapshot a store into it takes, both under the member's own
    /// flag, and the hidden name holding the shared value under the flag a
    /// departure sets.
    const MEMBER: u32 = 2;
    const MEMBER_SNAPSHOT: u32 = 3;
    const HELD: u32 = 5;
    const OWN_FLAG: u32 = 6;
    const DEPARTURE_FLAG: u32 = 7;

    /// `if (!frame.<flag>) { release(frame.<index>) }`.
    fn guarded_release(flag: u32, index: u32, frame_ty: TypeId) -> HirStmt {
        let condition = HirExpr::new(
            HirNodeId::new(6),
            sp(),
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::LogicalNot,
                operand: Box::new(frame_field_read(flag, frame_ty)),
            }),
        );
        let guard = HirIfStmt {
            condition,
            then_block: HirBlock::new(vec![release_stmt(index, frame_ty)], sp()),
            else_arm: None,
        };
        HirStmt::new(HirStmtKind::If(guard), sp())
    }

    /// One payload component in which two fields are released under the one
    /// flag of a value that is not the component's entry: neither of them
    /// reaches the descriptor, so the field released under the departure flag
    /// stays its one entry.
    #[test]
    fn test_handed_on_fields_two_foreign_fields_under_one_flag_keep_the_entry_of_their_component() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let body = HirBlock::new(
            vec![
                field_copy_stmt(HELD, MEMBER, frame_ty),
                field_copy_stmt(MEMBER, MEMBER_SNAPSHOT, frame_ty),
                guarded_release(OWN_FLAG, MEMBER, frame_ty),
                guarded_release(OWN_FLAG, MEMBER_SNAPSHOT, frame_ty),
                guarded_release(DEPARTURE_FLAG, HELD, frame_ty),
            ],
            sp(),
        );
        let slots = FrameSlots::of(frame_ty);
        let (own, departure) = (LocalId::new(OWN_FLAG), LocalId::new(DEPARTURE_FLAG));
        let mut own_local = HirLocal {
            id: own,
            ..HirLocal::default()
        };
        own_local.set_role(LocalRole::DropFlag);
        let mut departure_local = HirLocal {
            id: departure,
            ..HirLocal::default()
        };
        departure_local.set_role(LocalRole::DepartureFlag);
        let fields = HashMap::from([(own, OWN_FLAG), (departure, DEPARTURE_FLAG)]);
        let flags = FlagClasses::of(&body, slots, &[own_local, departure_local], &fields);
        let copies = CopyComponents::of(&body, slots);
        let handed = handed_on_fields(&body, slots, &flags, &copies, &PlacedDepartures::default());
        assert!(!handed.contains(&HELD), "{handed:?}");
        assert!(handed.contains(&MEMBER), "{handed:?}");
        assert!(handed.contains(&MEMBER_SNAPSHOT), "{handed:?}");
    }

    /// A throw that carries an owned field's value hoists the read into a
    /// temporary, then nulls the slot, then throws: the exception must keep the
    /// buffer, and the teardown must not free it a second time.
    #[test]
    fn test_throw_hoist_reads_an_owned_field_then_nulls_it_before_the_throw() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let mut body = body_of(throw_of(call_of(
            SINK_FN,
            vec![frame_field_read(STRING_FIELD, frame_ty)],
        )));
        let owned: HashSet<u32> = [STRING_FIELD].into_iter().collect();
        let mut f = HirFunction {
            name: "f".to_string(),
            ..Default::default()
        };
        ThrownFields {
            owned: &owned,
            slots: FrameSlots::of(frame_ty),
        }
        .null_in(&mut body, &mut NodeIdAllocator::new(0), &mut f);

        assert_eq!(body.stmts.len(), 3, "{:?}", body.stmts);
        let HirStmtKind::VariableDecl(temp) = &body.stmts[0].kind else {
            panic!("the read is hoisted into a temporary first");
        };
        assert!(matches!(
            temp.init.as_ref().map(|init| &init.kind),
            Some(HirExprKind::Field(read)) if read.index == STRING_FIELD
        ));
        assert!(is_null_store_of(&body.stmts[1], STRING_FIELD));
        let HirStmtKind::Throw(thrown) = &body.stmts[2].kind else {
            panic!("the throw comes last");
        };
        let HirExprKind::Call(call) = &thrown.value.kind else {
            panic!("the thrown value is still the constructor call");
        };
        assert!(
            matches!(call.args[0].kind, HirExprKind::Local(_)),
            "the throw reads the temporary"
        );
    }

    /// A throw reading a field the frame does not treat as owned is left alone:
    /// nulling it would drop a value the teardown still releases.
    #[test]
    fn test_throw_hoist_leaves_a_read_of_an_unowned_field_in_the_throw() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let mut body = body_of(throw_of(call_of(
            SINK_FN,
            vec![frame_field_read(UNOWNED_FIELD, frame_ty)],
        )));
        let owned: HashSet<u32> = HashSet::new();
        let mut f = HirFunction {
            name: "f".to_string(),
            ..Default::default()
        };
        ThrownFields {
            owned: &owned,
            slots: FrameSlots::of(frame_ty),
        }
        .null_in(&mut body, &mut NodeIdAllocator::new(0), &mut f);

        assert_eq!(body.stmts.len(), 1, "{:?}", body.stmts);
        let HirStmtKind::Throw(thrown) = &body.stmts[0].kind else {
            panic!("the throw stays");
        };
        let HirExprKind::Call(call) = &thrown.value.kind else {
            panic!("the thrown value stays a call");
        };
        assert!(matches!(call.args[0].kind, HirExprKind::Field(_)));
    }

    /// A throw inside an `if` arm is handled on that arm's path, like one at the
    /// top of the body.
    #[test]
    fn test_throw_hoist_reaches_a_throw_in_a_nested_block() {
        let frame_ty = TypeId::new(SCRATCH_FRAME);
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: HirBlock::new(
                    vec![throw_of(call_of(
                        SINK_FN,
                        vec![frame_field_read(STRING_FIELD, frame_ty)],
                    ))],
                    sp(),
                ),
                else_arm: None,
            }),
            sp(),
        );
        let mut body = body_of(branch);
        let owned: HashSet<u32> = [STRING_FIELD].into_iter().collect();
        let mut f = HirFunction {
            name: "f".to_string(),
            ..Default::default()
        };
        ThrownFields {
            owned: &owned,
            slots: FrameSlots::of(frame_ty),
        }
        .null_in(&mut body, &mut NodeIdAllocator::new(0), &mut f);

        let HirStmtKind::If(ifs) = &body.stmts[0].kind else {
            panic!("the branch stays an if");
        };
        assert_eq!(ifs.then_block.stmts.len(), 3, "{:?}", ifs.then_block.stmts);
        assert!(is_null_store_of(&ifs.then_block.stmts[1], STRING_FIELD));
    }
}
