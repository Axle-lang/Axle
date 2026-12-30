//! What a `new T[k]` node says about placing its buffer for the life of its frame.
//!
//! Two questions, kept apart because two passes own them: which frame-bounded
//! placement the buffer's *shape* admits (a pure reading of the node), and
//! whether the buffer is *confined* to the frame (a verdict `hir_passes::escape`
//! stamps). Both must hold, and the pass that stamps the verdict asks the first
//! question too, so a node is never marked confined for a shape no placement
//! would then take.
//!
//! The shape admits one of two placements, never both:
//!
//! | Shape | Placement | Reclaimed by |
//! |---|---|---|
//! | a literal count of plain scalars whose region fits [`STACK_ALLOC_BYTES_MAX`] | a frame slot ([`HirNewArray::lives_in_frame`]) | the frame popping |
//! | any other count of plain scalars, never grown | the frame's arena ([`HirNewArray::lives_in_arena`]) | the rewind of the function, or of the loop iteration that declares it |
//!
//! An element that owns something is refused by both: neither reclaim walks the
//! slots, so a string or an object in one would never be released.

use axle_common::limits::{ARRAY_HEADER_SIZE, STACK_ALLOC_BYTES_MAX};
use axle_common::DataInit;
use axle_hir_core::verdict::FrameConfinement;

use crate::expr::HirNewArray;

/// The frame-bounded placement a buffer's shape admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePlacement {
    /// A literal count of plain scalars whose region fits a frame slot.
    Slot,
    /// Any other count of plain scalars, never grown: the frame's arena.
    Arena,
    /// No frame placement takes this shape, whatever the buffer's reach.
    Refused(FrameRefusal),
}

/// Why a buffer's shape fits neither frame placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameRefusal {
    /// An element owns something: neither reclaim walks the slots, so it would
    /// never be released.
    ElementsOwnResources,
    /// A `realloc` grows the block, and `realloc` knows no arena chunk.
    GrownByRealloc,
}

impl HirNewArray {
    /// The byte size of the `[capacity|length]` header plus data region this
    /// buffer would occupy in a frame, or `None` when its shape does not fit one.
    ///
    /// A frame slot needs a size known at compile time and small enough for the
    /// stack: a non-negative literal count, an element with a static byte width,
    /// and a total within [`STACK_ALLOC_BYTES_MAX`]. The element must be a plain
    /// scalar — it has no per-slot teardown and holds no reference, so nothing
    /// in the region needs releasing when the frame pops.
    pub fn frame_region_bytes(&self) -> Option<u64> {
        let count = self.literal_count()?;
        if !self.elements_own_nothing() {
            return None;
        }
        let payload = self.elem.storage_size_bytes()?.checked_mul(count)?;
        let total = payload.checked_add(ARRAY_HEADER_SIZE)?;
        (total <= STACK_ALLOC_BYTES_MAX).then_some(total)
    }

    /// `true` when the buffer lives in its frame: proven confined to it, and of a
    /// shape a frame slot holds. The one question `alloc_routing` (the tier) and
    /// `drop_insertion` (the release) both put to the node.
    pub fn lives_in_frame(&self) -> bool {
        match self.frame_placement() {
            FramePlacement::Slot => self.confinement.is_confined(),
            FramePlacement::Arena | FramePlacement::Refused(_) => false,
        }
    }

    /// Where the frame can hold this buffer, by its shape alone: the one answer
    /// [`Self::lives_in_frame`], [`Self::lives_in_arena`] and the journal's
    /// account of a buffer left on the heap all read.
    ///
    /// The order is the order a reader would have to change things in: a region
    /// a slot holds is a slot; an element that owns something is refused before
    /// the buffer's growth, since no edit to the program makes a string a
    /// scalar. A grown block is never a slot either: `realloc` takes a heap
    /// block, and a slot is not one.
    pub fn frame_placement(&self) -> FramePlacement {
        if self.frame_region_bytes().is_some() && self.supersedes.is_none() {
            return FramePlacement::Slot;
        }
        if !self.elements_own_nothing() {
            return FramePlacement::Refused(FrameRefusal::ElementsOwnResources);
        }
        if self.supersedes.is_some() {
            return FramePlacement::Refused(FrameRefusal::GrownByRealloc);
        }
        FramePlacement::Arena
    }

    /// `true` when the buffer's shape is one the frame's arena holds and a frame
    /// slot does not: a count unknown until run time or a region past the stack
    /// cap, of elements that own nothing, and an allocation no `realloc` grows.
    ///
    /// The element rule is the reclaim's: a rewind walks no slot, so an owning
    /// element would never be released. The growth rule is the allocator's: a
    /// grown block is handed to `realloc`, which knows no arena chunk.
    pub fn fits_the_arena(&self) -> bool {
        match self.frame_placement() {
            FramePlacement::Arena => true,
            FramePlacement::Slot | FramePlacement::Refused(_) => false,
        }
    }

    /// `true` when the buffer lives in its frame's arena: proven confined to the
    /// frame, and of a shape the arena holds ([`Self::fits_the_arena`]). Exclusive
    /// with [`Self::lives_in_frame`] by construction, since the two shapes are.
    ///
    /// No statement releases the bump: a rewind reclaims it. `hir_passes::escape`
    /// confines this shape outside every loop, where the function's rewind does,
    /// or in a loop body whose iteration keeps its arena storage to itself, where
    /// the per-iteration rewind `loop_arena_scope` stamps on that loop does. A
    /// loop that does not rewind keeps the shape on the heap, which frees it each
    /// iteration, rather than piling up one bump per iteration until the function
    /// returns. The one question `alloc_routing` (the tier), `drop_insertion` (the
    /// release withheld) and `arena_usage` (the mark and the rewind) put to the
    /// node, so the three cannot disagree.
    pub fn lives_in_arena(&self) -> bool {
        self.confinement.is_confined() && self.fits_the_arena()
    }

    /// A plain scalar element owns nothing and needs no per-slot teardown.
    fn elements_own_nothing(&self) -> bool {
        self.elem.is_value_primitive()
    }

    /// The element count of a buffer that lives in its frame, or `None` for any
    /// other. A frame slot is never re-bound, so this is also its length.
    pub fn frame_slots(&self) -> Option<u64> {
        self.lives_in_frame()
            .then(|| self.literal_count())
            .flatten()
    }

    /// The count when it is a non-negative literal.
    fn literal_count(&self) -> Option<u64> {
        u64::try_from(self.count.as_int_literal()?).ok()
    }

    /// Conclude whether the buffer is confined to its frame — the one write door
    /// of [`Self::confinement`] (CONV-040), called by `hir_passes::escape`.
    pub fn set_confinement(&mut self, confinement: FrameConfinement) {
        self.confinement = confinement;
    }

    /// Conclude what the data region holds on return — the one write door of
    /// [`Self::data_init`] (CONV-040); the callers are listed on the field.
    pub fn set_data_init(&mut self, data_init: DataInit) {
        self.data_init = data_init;
    }

    /// Whether the element can be left unwritten without a stale slot doing harm
    /// at teardown or on overwrite: a plain scalar owns nothing, whereas an
    /// owning element's store releases the previous occupant of its slot.
    pub fn may_start_unzeroed(&self) -> bool {
        self.elements_own_nothing()
    }

    /// Settle a written `new unzeroed T[n]` against what `T` turned out to be.
    ///
    /// An element that owns something is zeroed anyway, so the scope-exit walk
    /// never meets a stale slot. A generic body still names `T` as a parameter
    /// and keeps the request: only its instances know whether `T` owns, and each
    /// is settled when it is routed.
    pub fn settle_unzeroed_request(&mut self) {
        if self.data_init == DataInit::Unzeroed
            && !self.elem.contains_type_param()
            && !self.may_start_unzeroed()
        {
            self.set_data_init(DataInit::Zeroed);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::positions::TypeParamIndex;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::HirAllocStrategy;

    use super::*;
    use crate::expr::{HirExpr, HirExprKind};

    /// The element count the fixtures allocate.
    const SLOTS: u64 = 16;
    /// The byte width of an `i64` element.
    const ELEMENT_BYTES: u64 = 8;
    /// Width of a `char` slot.
    const CHAR_BYTES: u64 = 4;
    /// A `bool` count well inside the frame slot cap.
    const SMALL_BOOL_COUNT: u64 = 8188;

    fn slots() -> HirExprKind {
        HirExprKind::IntLiteral(i128::from(SLOTS))
    }

    fn buffer(elem: HirType, count: HirExprKind) -> HirNewArray {
        HirNewArray {
            elem,
            count: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                count,
            )),
            strategy: HirAllocStrategy::default(),
            count_proof: Box::default(),
            data_init: DataInit::default(),
            supersedes: None,
            confinement: FrameConfinement::default(),
        }
    }

    fn unzeroed(elem: HirType) -> HirNewArray {
        HirNewArray {
            data_init: DataInit::Unzeroed,
            ..buffer(elem, slots())
        }
    }

    #[test]
    fn test_settle_unzeroed_request_keeps_a_scalar_element_unzeroed() {
        let mut m = unzeroed(HirType::I64);
        m.settle_unzeroed_request();
        assert_eq!(m.data_init, DataInit::Unzeroed);
    }

    #[test]
    fn test_settle_unzeroed_request_zeroes_an_owning_element() {
        let mut m = unzeroed(HirType::String);
        m.settle_unzeroed_request();
        assert_eq!(m.data_init, DataInit::Zeroed);
    }

    #[test]
    fn test_settle_unzeroed_request_waits_for_a_generic_element() {
        let mut m = unzeroed(HirType::TypeParam(TypeParamIndex::new(0)));
        m.settle_unzeroed_request();
        assert_eq!(m.data_init, DataInit::Unzeroed);
    }

    #[test]
    fn test_settle_unzeroed_request_leaves_a_zeroed_buffer_zeroed() {
        let mut m = buffer(HirType::I64, slots());
        m.settle_unzeroed_request();
        assert_eq!(m.data_init, DataInit::Zeroed);
    }

    #[test]
    fn test_frame_region_bytes_counts_the_header_and_the_payload() {
        let m = buffer(HirType::I64, slots());
        assert_eq!(
            m.frame_region_bytes(),
            Some(ARRAY_HEADER_SIZE + ELEMENT_BYTES * SLOTS)
        );
    }

    #[test]
    fn test_frame_region_bytes_refuses_a_dynamic_or_negative_count() {
        let dynamic = buffer(
            HirType::I64,
            HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)),
        );
        assert_eq!(dynamic.frame_region_bytes(), None);
        let negative = buffer(HirType::I64, HirExprKind::IntLiteral(-1));
        assert_eq!(negative.frame_region_bytes(), None);
    }

    #[test]
    fn test_frame_region_bytes_refuses_a_total_past_the_stack_cap() {
        let slots = i128::from(STACK_ALLOC_BYTES_MAX / ELEMENT_BYTES);
        let m = buffer(HirType::I64, HirExprKind::IntLiteral(slots));
        assert_eq!(m.frame_region_bytes(), None);
    }

    #[test]
    fn test_frame_region_bytes_refuses_an_element_that_owns_storage() {
        let m = buffer(HirType::String, slots());
        assert_eq!(m.frame_region_bytes(), None);
    }

    fn confined(mut m: HirNewArray) -> HirNewArray {
        m.set_confinement(FrameConfinement::Confined);
        m
    }

    fn dynamic_count() -> HirExprKind {
        HirExprKind::Local(axle_hir_core::ids::LocalId::new(0))
    }

    #[test]
    fn test_lives_in_arena_takes_a_confined_dynamic_count_of_scalars() {
        let m = confined(buffer(HirType::I64, dynamic_count()));
        assert!(m.lives_in_arena());
        assert!(!m.lives_in_frame(), "the two placements are exclusive");
    }

    #[test]
    fn test_lives_in_arena_takes_a_confined_constant_past_the_stack_cap() {
        let slots = i128::from(STACK_ALLOC_BYTES_MAX / ELEMENT_BYTES);
        let m = confined(buffer(HirType::I64, HirExprKind::IntLiteral(slots)));
        assert!(m.lives_in_arena());
    }

    /// A region a frame slot holds goes to the slot: the arena is the placement
    /// for what the stack cannot take, never a second answer for the same shape.
    #[test]
    fn test_lives_in_arena_leaves_a_frame_slot_shape_to_the_frame() {
        let m = confined(buffer(HirType::I64, slots()));
        assert!(m.lives_in_frame());
        assert!(!m.lives_in_arena());
    }

    #[test]
    fn test_lives_in_arena_needs_the_verdict() {
        let m = buffer(HirType::I64, dynamic_count());
        assert!(m.fits_the_arena());
        assert!(!m.lives_in_arena(), "an unstamped buffer stays on the heap");
    }

    /// A rewind walks no slot, so a string in one would never be released.
    #[test]
    fn test_lives_in_arena_refuses_an_element_that_owns_storage() {
        let m = confined(buffer(HirType::String, dynamic_count()));
        assert!(!m.lives_in_arena());
        let generic = confined(buffer(
            HirType::TypeParam(TypeParamIndex::new(0)),
            dynamic_count(),
        ));
        assert!(!generic.lives_in_arena());
    }

    /// A grown block is handed to `realloc`, which knows no arena chunk.
    #[test]
    fn test_lives_in_arena_refuses_a_grown_buffer() {
        let local = || {
            Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                dynamic_count(),
            ))
        };
        let mut m = confined(buffer(HirType::I64, dynamic_count()));
        m.supersedes = Some(Box::new(crate::expr::HirReallocSource {
            old: local(),
            preserved: local(),
            copy_bounds: axle_hir_core::verdict::CopyBounds::Proven,
        }));
        assert!(!m.lives_in_arena());
    }

    #[test]
    fn test_lives_in_frame_needs_both_the_shape_and_the_verdict() {
        let mut m = buffer(HirType::I64, slots());
        assert!(!m.lives_in_frame(), "an unstamped buffer stays on the heap");
        m.set_confinement(FrameConfinement::Confined);
        assert!(m.lives_in_frame());
        let mut oversize = buffer(
            HirType::I64,
            HirExprKind::IntLiteral(i128::from(STACK_ALLOC_BYTES_MAX)),
        );
        oversize.set_confinement(FrameConfinement::Confined);
        assert!(
            !oversize.lives_in_frame(),
            "the shape still gates a verdict"
        );
    }

    fn non_scalar_elements() -> Vec<HirType> {
        vec![
            HirType::String,
            HirType::User(TypeId::new(1)),
            HirType::HeapShared(Box::new(HirType::I64)),
            HirType::TypeParam(TypeParamIndex::new(0)),
            HirType::Nullable(Box::new(HirType::I64)),
            HirType::Array {
                elem: Box::new(HirType::I64),
                size: ArraySize::Dynamic,
            },
            HirType::Ptr(None),
            HirType::Unit,
        ]
    }

    fn count_kind(n: Option<i128>) -> HirExprKind {
        match n {
            Some(literal) => HirExprKind::IntLiteral(literal),
            None => dynamic_count(),
        }
    }

    /// The largest `i64` slot: its header takes the cap's last eight bytes, so
    /// `(cap - header) / 8` elements fill the cap exactly and one more leaves it.
    #[test]
    fn test_frame_region_bytes_header_share_sets_the_largest_i64_slot() {
        let largest = (STACK_ALLOC_BYTES_MAX - ARRAY_HEADER_SIZE) / ELEMENT_BYTES;
        let fits = buffer(HirType::I64, HirExprKind::IntLiteral(i128::from(largest)));
        assert_eq!(fits.frame_region_bytes(), Some(STACK_ALLOC_BYTES_MAX));
        let past = buffer(
            HirType::I64,
            HirExprKind::IntLiteral(i128::from(largest + 1)),
        );
        assert_eq!(past.frame_region_bytes(), None);
        assert_eq!(past.frame_placement(), FramePlacement::Arena);
    }

    #[test]
    fn test_frame_region_bytes_one_byte_elements_fill_the_cap_exactly() {
        let region = STACK_ALLOC_BYTES_MAX - ARRAY_HEADER_SIZE;
        let fits = buffer(HirType::I8, HirExprKind::IntLiteral(i128::from(region)));
        let past = buffer(HirType::I8, HirExprKind::IntLiteral(i128::from(region + 1)));
        assert_eq!(fits.frame_region_bytes(), Some(STACK_ALLOC_BYTES_MAX));
        assert_eq!(past.frame_region_bytes(), None);
    }

    #[test]
    fn test_frame_region_bytes_char_elements_count_four_bytes_and_bool_one() {
        let region = STACK_ALLOC_BYTES_MAX - ARRAY_HEADER_SIZE;
        let char_fits = buffer(
            HirType::Char,
            HirExprKind::IntLiteral(i128::from(region / CHAR_BYTES)),
        );
        let char_past = buffer(
            HirType::Char,
            HirExprKind::IntLiteral(i128::from(region / CHAR_BYTES + 1)),
        );
        let bool_small = buffer(
            HirType::Bool,
            HirExprKind::IntLiteral(i128::from(SMALL_BOOL_COUNT)),
        );
        assert_eq!(char_fits.frame_region_bytes(), Some(STACK_ALLOC_BYTES_MAX));
        assert_eq!(char_past.frame_region_bytes(), None);
        assert_eq!(
            bool_small.frame_region_bytes(),
            Some(SMALL_BOOL_COUNT + ARRAY_HEADER_SIZE)
        );
    }

    #[test]
    fn test_frame_region_bytes_zero_count_is_the_bare_header_and_a_zero_slot() {
        let mut m = buffer(HirType::I64, HirExprKind::IntLiteral(0));
        assert_eq!(m.frame_region_bytes(), Some(ARRAY_HEADER_SIZE));
        m.set_confinement(FrameConfinement::Confined);
        assert_eq!(m.frame_slots(), Some(0));
    }

    /// A count the `u64` cannot hold is no literal count at all: the frame
    /// refuses it, and so does the slot count read back from the node.
    #[test]
    fn test_frame_region_bytes_count_above_u64_max_is_none() {
        let above = i128::from(u64::MAX) + 1;
        let mut m = buffer(HirType::I8, HirExprKind::IntLiteral(above));
        assert_eq!(m.frame_region_bytes(), None);
        m.set_confinement(FrameConfinement::Confined);
        assert_eq!(m.frame_slots(), None);
    }

    #[test]
    fn test_frame_region_bytes_overflowing_payload_is_none() {
        let m = buffer(HirType::I64, HirExprKind::IntLiteral(i128::from(u64::MAX)));
        assert_eq!(m.frame_region_bytes(), None);
    }

    #[test]
    fn test_frame_region_bytes_non_scalar_elements_are_refused_as_owning() {
        for elem in non_scalar_elements() {
            let mut m = buffer(elem.clone(), HirExprKind::IntLiteral(4));
            assert_eq!(m.frame_region_bytes(), None, "{elem:?}");
            assert_eq!(
                m.frame_placement(),
                FramePlacement::Refused(FrameRefusal::ElementsOwnResources),
                "{elem:?}"
            );
            m.set_confinement(FrameConfinement::Confined);
            assert!(!m.lives_in_frame(), "{elem:?}");
        }
    }

    #[test]
    fn test_frame_placement_names_owning_elements_before_growth() {
        let mut m = buffer(HirType::String, dynamic_count());
        m.supersedes = Some(Box::new(crate::expr::HirReallocSource {
            old: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                dynamic_count(),
            )),
            preserved: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                dynamic_count(),
            )),
            copy_bounds: axle_hir_core::verdict::CopyBounds::Proven,
        }));
        assert_eq!(
            m.frame_placement(),
            FramePlacement::Refused(FrameRefusal::ElementsOwnResources)
        );
    }

    #[test]
    fn test_frame_placement_names_growth_for_a_scalar_arena_shape() {
        let mut m = buffer(HirType::I64, dynamic_count());
        m.supersedes = Some(Box::new(crate::expr::HirReallocSource {
            old: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                dynamic_count(),
            )),
            preserved: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                dynamic_count(),
            )),
            copy_bounds: axle_hir_core::verdict::CopyBounds::Proven,
        }));
        assert_eq!(
            m.frame_placement(),
            FramePlacement::Refused(FrameRefusal::GrownByRealloc)
        );
    }

    #[test]
    fn test_frame_slots_is_the_count_only_for_a_confined_slot() {
        let mut slot = buffer(HirType::I64, HirExprKind::IntLiteral(16));
        assert_eq!(slot.frame_slots(), None, "an unstamped slot is on the heap");
        slot.set_confinement(FrameConfinement::Confined);
        assert_eq!(slot.frame_slots(), Some(16));
        let arena = confined(buffer(HirType::I64, dynamic_count()));
        assert_eq!(arena.frame_slots(), None);
    }

    #[test]
    fn test_may_start_unzeroed_follows_the_scalar_rule() {
        for elem in [
            HirType::Bool,
            HirType::Char,
            HirType::I8,
            HirType::I64,
            HirType::F32,
            HirType::F64,
        ] {
            assert!(
                buffer(elem.clone(), slots()).may_start_unzeroed(),
                "{elem:?}"
            );
        }
        for elem in non_scalar_elements() {
            assert!(
                !buffer(elem.clone(), slots()).may_start_unzeroed(),
                "{elem:?}"
            );
        }
    }

    #[test]
    fn test_settle_unzeroed_request_zeroes_a_nullable_element() {
        let mut m = unzeroed(HirType::Nullable(Box::new(HirType::I64)));
        m.settle_unzeroed_request();
        assert_eq!(m.data_init, DataInit::Zeroed);
    }

    /// SUSPECTED BUG (latent): `lives_in_frame` checks the shape and the verdict
    /// but not `supersedes`, while `fits_the_arena` refuses a grown block. A grown
    /// buffer the escape stamp confined to a literal slot would reach
    /// `StackAlloca`, and codegen refuses a superseded stack slot. A grown block
    /// is a `realloc` target, which a frame slot cannot be.
    /// Roots: `frame_region_bytes` / `lives_in_frame` (this file) against
    /// `mem/new_array.rs` `new_array_core_with` (`NEW_ARRAY_FRAME_SLOT_NEEDS_HEAP`).
    #[test]
    fn test_lives_in_frame_refuses_a_grown_buffer() {
        let mut m = buffer(HirType::I64, HirExprKind::IntLiteral(16));
        m.set_confinement(FrameConfinement::Confined);
        m.supersedes = Some(Box::new(crate::expr::HirReallocSource {
            old: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                dynamic_count(),
            )),
            preserved: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                dynamic_count(),
            )),
            copy_bounds: axle_hir_core::verdict::CopyBounds::Proven,
        }));
        assert!(!m.lives_in_frame());
    }

    /// Frame, arena and slot answers stay apart over every element, count and
    /// verdict: the two placements are exclusive, the slot answer is the region
    /// answer, and the arena fit is the arena placement.
    #[test]
    fn test_placement_grid_keeps_frame_and_arena_answers_apart() {
        let mut elements = non_scalar_elements();
        elements.extend([
            HirType::Bool,
            HirType::Char,
            HirType::I8,
            HirType::I64,
            HirType::F64,
        ]);
        let counts = [
            Some(0),
            Some(1),
            Some(-1),
            Some(i128::from(u64::MAX) + 1),
            Some(16),
            Some(i128::from(STACK_ALLOC_BYTES_MAX)),
            Some(i128::from(STACK_ALLOC_BYTES_MAX) / 8 - 2),
            None,
        ];
        for elem in elements {
            for n in counts {
                for confined in [false, true] {
                    for grown in [false, true] {
                        let mut m = buffer(elem.clone(), count_kind(n));
                        if confined {
                            m.set_confinement(FrameConfinement::Confined);
                        }
                        if grown {
                            m.supersedes = Some(Box::new(crate::expr::HirReallocSource {
                                old: Box::new(HirExpr::new(
                                    HirNodeId::new(0),
                                    Span::dummy(),
                                    HirType::I64,
                                    dynamic_count(),
                                )),
                                preserved: Box::new(HirExpr::new(
                                    HirNodeId::new(0),
                                    Span::dummy(),
                                    HirType::I64,
                                    dynamic_count(),
                                )),
                                copy_bounds: axle_hir_core::verdict::CopyBounds::Proven,
                            }));
                        }
                        let cell = format!(
                            "elem {elem:?}, count {n:?}, confined {confined}, grown {grown}"
                        );
                        assert!(!(m.lives_in_frame() && m.lives_in_arena()), "{cell}");
                        assert_eq!(
                            m.frame_placement() == FramePlacement::Slot,
                            m.frame_region_bytes().is_some() && m.supersedes.is_none(),
                            "{cell}"
                        );
                        assert_eq!(
                            m.fits_the_arena(),
                            m.frame_placement() == FramePlacement::Arena,
                            "{cell}"
                        );
                    }
                }
            }
        }
    }
}
