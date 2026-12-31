//! The one writer of release statements.
//!
//! Many passes conclude that a value is owed a release. None of them spells the statement:
//! each names a [`Release`], and [`Release::statement_over`] spells it.
//!
//! ```text
//!  who concludes                 how it is released         the statement
//!  ─────────────                 ──────────────────         ─────────────
//!  exit of a scope   ─┐
//!  destructor        ─┤          Owned(shape)               StringFree, FreeArray,
//!  `drop x`          ─┤                                     DropOwnedObject, StackDtor,
//!  a displaced value ─┼─► Release ─► statement   DropEnumPayload, a count given back
//!  a rebound name    ─┤
//!  a task handle     ─┘          Slot, Pointer,             ReclaimSlot, Free,
//!                                TraitObject, Buffer,       DropTraitObject, DropArray,
//!                                ObjectInPlace,             StackDtor,
//!                                Environment,               DropClosureEnv,
//!                                Task, StdlibHandle         CancelFutureHandle, CloseStdlibHandle
//! ```
//!
//! Entry: a value somebody proved is owed one release. Exit: one statement that performs
//! it. Whether it is owed, and on which path, is settled before.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    AccessBytes, ArrayElementCleanup, BoundsCheckPolicy, HirLenSource, IndexSignedness,
    InlineSlots, LastDrop, PointerNullability, ReleaseShape, SlotContent,
};

use super::id_refresh::refresh_subtree_ids;
use super::NodeBuilder;
use crate::expr::{EnvTier, HirExpr, HirExprKind, HirIndexExpr, OwnedEnvField};
use crate::stmt::{HirBlock, HirStmt, HirStmtKind, ReleasedStorage};

/// How one value is released.
#[derive(Debug, Clone, PartialEq)]
pub enum Release {
    /// A value any holder may own: a field, a payload, a name.
    Owned(ReleaseShape),
    /// What one slot of an array holds.
    Slot(ArrayElementCleanup),
    /// The block a pointer names, found by the type of the pointer alone. Nothing runs
    /// before it goes: no type says what a raw pointer holds.
    Pointer,
    /// A value held under a trait: its class, read at run time, picks the destructor.
    TraitObject(TypeId),
    /// An object whose block goes back with somebody else: its destructor runs over the
    /// pointer that names it, and nothing is freed.
    ObjectInPlace(TypeId),
    /// An array buffer whose allocation said how it is freed. Its slots are owed nothing.
    Buffer {
        /// A header lies ahead of the slots, and the block starts there.
        has_header: bool,
        /// The size of a buffer mapped on its own, which is unmapped at that size.
        mapped_size: Option<u64>,
    },
    /// The environment of a closure, on the heap.
    Environment {
        field_tys: Vec<HirType>,
        owned_fields: Vec<OwnedEnvField>,
    },
    /// The handle of a task: the task is given up, and gives back what it returns.
    Task,
    /// A handle of the standard library, given back through its class's teardown.
    StdlibHandle { teardown: FunctionId },
}

/// The value a release runs over, and what is known of it there.
#[derive(Debug, Clone)]
pub struct HeldValue {
    pub read: HirExpr,
    /// Whether an object, a trait value or a count is tested for null first.
    pub nullability: PointerNullability,
    /// Whether a count given back can be the last one.
    pub last_drop: LastDrop,
}

impl HeldValue {
    /// A value nothing is known of beyond its type.
    ///
    /// A field or a slot is one, whatever its type says: both start zeroed, and a
    /// constructor that raised or never wrote it leaves a null there.
    pub fn unproven(read: HirExpr) -> Self {
        Self {
            read,
            nullability: PointerNullability::MaybeNull,
            last_drop: LastDrop::default(),
        }
    }

    /// The statement `release` builds over the name this value is read from.
    ///
    /// The payload of an enum and the environment of a closure are reached through a name.
    /// Any other value is evaluated and left: that leaks, and never releases twice.
    fn through_its_name(self, release: impl FnOnce(ReleasedStorage) -> HirStmtKind) -> HirStmtKind {
        match self.read.reads_local() {
            Some(local) => release(ReleasedStorage::Local(local)),
            None => HirStmtKind::Expression(self.read),
        }
    }
}

impl Release {
    /// The statement that releases `held` this way.
    pub fn statement_over(
        self,
        held: HeldValue,
        nodes: &mut impl NodeBuilder,
        span: Span,
    ) -> HirStmt {
        let nullable = held.nullability.emits_null_guard();
        let kind = match self {
            Release::Owned(shape) => owned_kind(shape, held, nodes, span),
            Release::Slot(cleanup) => HirStmtKind::ReclaimSlot {
                place: held.read,
                cleanup,
            },
            Release::Pointer => HirStmtKind::Free(held.read),
            Release::TraitObject(trait_id) => HirStmtKind::DropTraitObject {
                trait_id,
                ptr: held.read,
                nullable,
            },
            Release::ObjectInPlace(class) => HirStmtKind::StackDtor {
                class,
                ptr: held.read,
            },
            Release::Buffer {
                has_header,
                mapped_size,
            } => HirStmtKind::DropArray {
                ptr: held.read,
                has_header,
                free_size: mapped_size,
            },
            Release::Environment {
                field_tys,
                owned_fields,
            } => held.through_its_name(|storage| HirStmtKind::DropClosureEnv {
                storage,
                tier: EnvTier::Heap,
                field_tys,
                owned_fields,
            }),
            Release::Task => HirStmtKind::CancelFutureHandle { handle: held.read },
            Release::StdlibHandle { teardown } => HirStmtKind::CloseStdlibHandle {
                handle: held.read,
                teardown,
            },
        };
        HirStmt::new(kind, span)
    }
}

/// The release of an owned value of this `shape`.
fn owned_kind(
    shape: ReleaseShape,
    held: HeldValue,
    nodes: &mut impl NodeBuilder,
    span: Span,
) -> HirStmtKind {
    match shape {
        ReleaseShape::String => HirStmtKind::StringFree(held.read),
        ReleaseShape::Object(class_id) => HirStmtKind::DropOwnedObject {
            class_id,
            nullable: held.nullability.emits_null_guard(),
            ptr: held.read,
        },
        ReleaseShape::Shared(class_id) => {
            let count = HirExprKind::RefcountDec {
                nullability: held.nullability,
                class_id,
                inner: Box::new(held.read),
                atomicity: Default::default(),
                last_drop: held.last_drop,
            };
            HirStmtKind::Expression(nodes.build_expr(span, HirType::Unit, count))
        }
        ReleaseShape::Weak => {
            let count = HirExprKind::WeakDec(Box::new(held.read));
            HirStmtKind::Expression(nodes.build_expr(span, HirType::Unit, count))
        }
        ReleaseShape::Array(element_cleanup) => HirStmtKind::FreeArray {
            ptr: held.read,
            element_cleanup,
        },
        ReleaseShape::Slots(slots) => each_slot_kind(&held.read, &slots, nodes, span),
        // A destructor's `self` is a pointer, and this value lies in its holder: read, it
        // would hand the destructor a copy.
        ReleaseShape::Value(class) => {
            let address = HirExprKind::AddrOf(Box::new(held.read));
            HirStmtKind::StackDtor {
                class,
                ptr: nodes.build_expr(span, HirType::heap_owned_class(class), address),
            }
        }
        ReleaseShape::Enum(enum_ty) => {
            held.through_its_name(|storage| HirStmtKind::DropEnumPayload { storage, enum_ty })
        }
    }
}

/// `{ ReclaimSlot(array[0]); ReclaimSlot(array[1]); … }`, the first slot first.
///
/// A slot holding a row gives the block of its own slots, `array[0][0]` first. `array` is
/// read once per slot, so it names a place and calls nothing.
fn each_slot_kind(
    array: &HirExpr,
    slots: &InlineSlots,
    nodes: &mut impl NodeBuilder,
    span: Span,
) -> HirStmtKind {
    let mut releases = Vec::new();
    for slot in 0..slots.count {
        let place = read_of_slot(array, slots, slot, nodes, span);
        let release = match &slots.content {
            SlotContent::Row(row) => HirStmt::new(each_slot_kind(&place, row, nodes, span), span),
            SlotContent::Value(cleanup) => Release::Slot(cleanup.clone()).statement_over(
                HeldValue::unproven(place),
                nodes,
                span,
            ),
        };
        releases.push(release);
    }
    let block = HirExprKind::Block(Box::new(HirBlock::new(releases, span)));
    HirStmtKind::Expression(nodes.build_expr(span, HirType::Unit, block))
}

/// `array[slot]`, a slot `slots` lays out, over a copy of `array`.
fn read_of_slot(
    array: &HirExpr,
    slots: &InlineSlots,
    slot: u64,
    nodes: &mut impl NodeBuilder,
    span: Span,
) -> HirExpr {
    let mut receiver = array.clone();
    refresh_subtree_ids(&mut receiver, nodes.node_ids());
    let idx = HirExprKind::IntLiteral(i128::from(slot));
    let read = HirIndexExpr {
        receiver: Box::new(receiver),
        idx: Box::new(nodes.build_expr(span, HirType::I64, idx)),
        idx_signedness: IndexSignedness::KnownNonNeg,
        check: Stamped::conservative(BoundsCheckPolicy::Checked),
        len_source: HirLenSource::Const(slots.count),
        bytes: AccessBytes::default(),
    };
    nodes.build_expr(span, slots.element.clone(), HirExprKind::Index(read))
}

#[cfg(test)]
#[path = "release_tests.rs"]
mod tests;
