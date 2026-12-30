//! Which frame field a body statement releases, how, and the store that clears it.
//!
//! Read by [`super::release_nulling`], whose evidence for "this frame owns the
//! field" *is* a release statement: the statement `drop_insertion` chose names the
//! field (a direct read of it off the frame pointer) and the release the teardown
//! has to repeat when the body never reached it.
//!
//! Entry: a statement of the frame-rewritten body. Exit: the entry the
//! descriptor files for it, or nothing — a leak on cancel, never a release the
//! body did not choose.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId, TypeId};
use axle_hir_core::naming::MACHINE_FRAME_PARAM_ID;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    AccessBytes, ArrayRelease, FrameArrayDrop, FrameFieldDrop, SlotClaim, SlotDropKind,
};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

/// The coroutine frame a rewritten body reads and writes: the type its fields
/// belong to, and the sole parameter every field access is rooted at.
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct FrameSlots {
    param: ParamId,
    ty: TypeId,
}

/// What a release statement files on the descriptor: a value the runtime has a
/// primitive for, or an array codegen emits the release of.
#[derive(Debug)]
pub(super) enum ReleasedSlot {
    Value(FrameFieldDrop),
    Array(FrameArrayDrop),
}

/// A release the descriptor files against one frame field.
pub(in super::super) trait FieldRelease: Sized {
    /// The frame field the release frees.
    fn field(&self) -> FieldIndex;

    /// The one of two releases of the same field that the descriptor keeps, or
    /// `None` when neither is proven to free what the other does. The field is
    /// one payload, so filing both is a double free; filing neither is a leak on
    /// cancel, which is the safe side.
    fn preferred(self, other: Self) -> Option<Self>;

    /// `releases` ordered by field, each field named once.
    ///
    /// The stable sort keeps the entries in the order they were gathered: the
    /// layout's, then the body's, then the own-parameter drops pushed after
    /// them. [`Self::preferred`] settles two entries for one field as data — a
    /// body may release the same field through different statements on different
    /// paths. A field whose entries have no preferred one is dropped whole, so a
    /// third entry never revives it.
    fn one_per_field(mut releases: Vec<Self>) -> Vec<Self> {
        releases.sort_by_key(Self::field);
        let mut settled: Vec<FieldVerdict<Self>> = Vec::with_capacity(releases.len());
        for release in releases {
            let field = release.field();
            let same_field = settled.last().is_some_and(|verdict| verdict.field == field);
            let verdict = settled.last_mut().filter(|_| same_field);
            match verdict {
                Some(verdict) => {
                    verdict.release = verdict
                        .release
                        .take()
                        .and_then(|previous| previous.preferred(release));
                }
                None => settled.push(FieldVerdict {
                    field,
                    release: Some(release),
                }),
            }
        }
        settled
            .into_iter()
            .filter_map(|verdict| verdict.release)
            .collect()
    }
}

/// What [`FieldRelease::one_per_field`] has settled for one field so far.
struct FieldVerdict<R> {
    field: FieldIndex,
    /// `None` once two entries of the field could not be reconciled.
    release: Option<R>,
}

impl FieldRelease for FrameFieldDrop {
    fn field(&self) -> FieldIndex {
        self.field
    }

    /// The first when both name the same kind. Two different kinds on one field
    /// are two disagreeing releases of one payload, and neither is trusted.
    fn preferred(self, other: Self) -> Option<Self> {
        (self.kind == other.kind).then_some(self)
    }
}

impl FieldRelease for FrameArrayDrop {
    fn field(&self) -> FieldIndex {
        self.field
    }

    /// The slot walk over the bare buffer free, when the free is one the walk
    /// repeats: a buffer with a header and no tracked size. The walk frees from
    /// the header pointer on the array's own tier; a headerless or size-tracked
    /// buffer is freed from a different pointer or size, so the two are not the
    /// same release and neither is kept. Between two of the same kind the first
    /// is kept.
    fn preferred(self, other: Self) -> Option<Self> {
        match (self.release.walks_slots(), other.release.walks_slots()) {
            (true, true) | (false, false) => Some(self),
            (true, false) => other.release.is_covered_by_walk().then_some(self),
            (false, true) => self.release.is_covered_by_walk().then_some(other),
        }
    }
}

impl ReleasedSlot {
    /// The frame field the release frees.
    pub(super) fn field(&self) -> FieldIndex {
        match self {
            Self::Value(drop) => drop.field(),
            Self::Array(drop) => drop.field(),
        }
    }
}

impl FrameSlots {
    /// The frame of type `ty`, as the rewritten body names it.
    pub(in super::super) fn of(ty: TypeId) -> Self {
        Self {
            param: MACHINE_FRAME_PARAM_ID,
            ty,
        }
    }

    /// The frame-field index `expr` reads, when it is a direct read of one.
    ///
    /// Deliberately not peeled through a projection: `frame.obj.inner` names a
    /// field of the *object*, which that object's own teardown releases, and
    /// nulling the frame slot for it would both mis-record the descriptor and
    /// leave the real owner's field dangling.
    pub(super) fn field_of(self, expr: &HirExpr) -> Option<FieldIndex> {
        let HirExprKind::Field(f) = &expr.kind else {
            return None;
        };
        f.receiver
            .reads_param()
            .filter(|param| *param == self.param)
            .map(|_| f.index)
    }

    /// `true` when `expr` is the frame pointer itself.
    pub(super) fn is_frame(self, expr: &HirExpr) -> bool {
        expr.reads_param().is_some_and(|param| param == self.param)
    }

    /// `true` when `expr` is a direct read of a frame field.
    pub(super) fn is_field(self, expr: &HirExpr) -> bool {
        self.field_of(expr).is_some()
    }

    /// The slot `stmt` releases, for the releases the teardown can perform: the
    /// three the runtime has a primitive for, and an owned `T[]`, whose release
    /// codegen emits as a function the descriptor names.
    ///
    /// The release is read off the **statement** — the one `drop_insertion`
    /// chose — not re-derived from the field's type (CONV-001). A shape with
    /// neither (an enum payload) gets no entry: a leak on cancel, never a double
    /// free.
    pub(super) fn released_slot(self, stmt: &HirStmt) -> Option<ReleasedSlot> {
        match &stmt.kind {
            HirStmtKind::StringFree(operand) => self.field_release(operand, |field| {
                ReleasedSlot::Value(FrameFieldDrop {
                    field,
                    kind: SlotDropKind::String,
                    claim: SlotClaim::Always,
                })
            }),
            HirStmtKind::DropOwnedObject {
                class_id: Some(class),
                ptr,
                ..
            } => self.field_release(ptr, |field| {
                ReleasedSlot::Value(FrameFieldDrop {
                    field,
                    kind: SlotDropKind::Owned(Some(*class)),
                    claim: SlotClaim::Always,
                })
            }),
            HirStmtKind::FreeArray {
                ptr,
                element_cleanup,
            } => self.field_release(ptr, |field| {
                ReleasedSlot::Array(FrameArrayDrop {
                    field,
                    release: ArrayRelease::Walked {
                        array: ptr.ty.clone(),
                        element_cleanup: element_cleanup.clone(),
                    },
                })
            }),
            HirStmtKind::DropArray {
                ptr,
                has_header,
                free_size,
            } => self.field_release(ptr, |field| {
                ReleasedSlot::Array(FrameArrayDrop {
                    field,
                    release: ArrayRelease::Buffer {
                        has_header: *has_header,
                        free_size: *free_size,
                    },
                })
            }),
            HirStmtKind::Expression(e) => self.strong_release_slot(e),
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::Free(_)
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => None,
        }
    }

    /// The slot a strong `RefcountDec` expression releases, when it names the
    /// class and reads a frame field.
    fn strong_release_slot(self, expr: &HirExpr) -> Option<ReleasedSlot> {
        let HirExprKind::RefcountDec {
            class_id: Some(class),
            inner,
            ..
        } = &expr.kind
        else {
            return None;
        };
        self.field_release(inner, |field| {
            ReleasedSlot::Value(FrameFieldDrop {
                field,
                kind: SlotDropKind::Shared(Some(*class)),
                claim: SlotClaim::Always,
            })
        })
    }

    /// The release of the frame field `operand` reads, built by `released` once
    /// the field is known; nothing when `operand` is not a frame field.
    fn field_release(
        self,
        operand: &HirExpr,
        released: impl FnOnce(FieldIndex) -> ReleasedSlot,
    ) -> Option<ReleasedSlot> {
        self.field_of(operand).map(released)
    }

    /// The frame pointer: the rewritten function's sole parameter.
    pub(super) fn receiver(self, builder: &mut impl NodeBuilder, span: Span) -> HirExpr {
        let ty = HirType::HeapOwned(Box::new(HirType::User(self.ty)));
        builder.build_expr(span, ty, HirExprKind::Param(self.param))
    }

    /// `frame.field#index` as the target of a store.
    pub(super) fn target(
        self,
        builder: &mut impl NodeBuilder,
        index: FieldIndex,
        span: Span,
    ) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(self.receiver(builder, span)),
            index,
            origin: self.ty,
            bytes: AccessBytes::default(),
        }
    }

    /// `frame.field#index = value;`
    pub(super) fn store(
        self,
        builder: &mut impl NodeBuilder,
        index: FieldIndex,
        value: HirExpr,
        span: Span,
    ) -> HirStmt {
        let target = self.target(builder, index, span);
        let assign = builder.build_expr(
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }

    /// `frame.field#index = null` — the store that makes the teardown's walk a
    /// no-op for a payload the body already released or handed to its exception.
    pub(super) fn null_store(
        self,
        builder: &mut impl NodeBuilder,
        index: FieldIndex,
        span: Span,
    ) -> HirStmt {
        let null = builder.build_expr(span, HirType::Ptr(None), HirExprKind::NullLiteral);
        self.store(builder, index, null, span)
    }
}

/// A frame-slot read lifted into a temporary, so the slot can be nulled before
/// the statement that consumes the value runs.
pub(super) struct Hoisted {
    pub(super) local: LocalId,
    pub(super) read: HirExpr,
}

impl Hoisted {
    /// `let <name(local)> = frame.field;`
    pub(super) fn declaration(self, name: fn(LocalId) -> String) -> HirStmt {
        let span = self.read.span;
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: self.local,
                name: name(self.local),
                ty: self.read.ty.clone(),
                init: Some(self.read),
                mutability: Mutability::Mutable,
            }),
            span,
        )
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::ArrayElementCleanup;

    use super::*;

    const FIELD: u32 = 3;
    const OTHER_FIELD: u32 = 5;

    fn buffer(field: u32) -> FrameArrayDrop {
        FrameArrayDrop {
            field: FieldIndex::new(field),
            release: ArrayRelease::Buffer {
                has_header: true,
                free_size: None,
            },
        }
    }

    fn walked(field: u32) -> FrameArrayDrop {
        FrameArrayDrop {
            field: FieldIndex::new(field),
            release: ArrayRelease::Walked {
                array: HirType::Unit,
                element_cleanup: ArrayElementCleanup::None,
            },
        }
    }

    /// A field released by a bare free on one path and by a slot walk on another
    /// is filed once, as the walk, whichever came first.
    #[test]
    fn test_one_per_field_prefers_the_walked_release_of_one_array_field() {
        for releases in [
            vec![buffer(FIELD), walked(FIELD)],
            vec![walked(FIELD), buffer(FIELD)],
        ] {
            let kept = FrameArrayDrop::one_per_field(releases);
            assert_eq!(kept, vec![walked(FIELD)]);
        }
    }

    /// Two entries of one kind keep the first, and distinct fields are all kept,
    /// ordered by field.
    #[test]
    fn test_one_per_field_keeps_distinct_fields_in_field_order() {
        let kept =
            FrameArrayDrop::one_per_field(vec![buffer(OTHER_FIELD), buffer(FIELD), buffer(FIELD)]);
        assert_eq!(kept, vec![buffer(FIELD), buffer(OTHER_FIELD)]);
    }

    /// A buffer whose pointer is the start of its block.
    fn headerless(field: u32) -> FrameArrayDrop {
        FrameArrayDrop {
            field: FieldIndex::new(field),
            release: ArrayRelease::Buffer {
                has_header: false,
                free_size: None,
            },
        }
    }

    /// A buffer freed with the size its tier tracks.
    fn sized(field: u32) -> FrameArrayDrop {
        FrameArrayDrop {
            field: FieldIndex::new(field),
            release: ArrayRelease::Buffer {
                has_header: true,
                free_size: Some(64),
            },
        }
    }

    /// A buffer the walk would free from another pointer is not the walk's
    /// twin: preferring the walk would free it sixteen bytes too low, so the
    /// field is left unfiled.
    #[test]
    fn test_one_per_field_files_nothing_when_the_buffer_is_headerless() {
        let kept = FrameArrayDrop::one_per_field(vec![headerless(FIELD), walked(FIELD)]);
        assert!(kept.is_empty());
    }

    /// Nor is a buffer whose tier frees with a tracked size.
    #[test]
    fn test_one_per_field_files_nothing_when_the_buffer_tracks_its_size() {
        let kept = FrameArrayDrop::one_per_field(vec![walked(FIELD), sized(FIELD)]);
        assert!(kept.is_empty());
    }

    /// A refused field stays refused when a third entry names it again.
    #[test]
    fn test_one_per_field_does_not_revive_a_refused_array_field() {
        let kept = FrameArrayDrop::one_per_field(vec![
            headerless(FIELD),
            walked(FIELD),
            walked(FIELD),
            buffer(OTHER_FIELD),
        ]);
        assert_eq!(kept, vec![buffer(OTHER_FIELD)]);
    }

    /// Two different kinds of value release on one field are not reconciled:
    /// neither is filed, and the field is not revived by a repeat of the first.
    #[test]
    fn test_one_per_field_files_nothing_for_two_kinds_on_one_value_field() {
        let string = FrameFieldDrop {
            field: FieldIndex::new(FIELD),
            kind: SlotDropKind::String,
            claim: SlotClaim::Always,
        };
        let owned = FrameFieldDrop {
            field: FieldIndex::new(FIELD),
            kind: SlotDropKind::Owned(None),
            claim: SlotClaim::Always,
        };
        let kept = FrameFieldDrop::one_per_field(vec![string.clone(), owned, string]);
        assert!(kept.is_empty());
    }

    /// A value field named twice is filed once.
    #[test]
    fn test_one_per_field_files_a_value_field_once() {
        let string = FrameFieldDrop {
            field: FieldIndex::new(FIELD),
            kind: SlotDropKind::String,
            claim: SlotClaim::Always,
        };
        let kept = FrameFieldDrop::one_per_field(vec![string.clone(), string.clone()]);
        assert_eq!(kept, vec![string]);
    }
}
