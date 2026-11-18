//! Which allocations the escape pass may still place in the arena.
//!
//! [`HirExpr::allocates_in_arena`] reads a tier once it is stamped. A reader that
//! runs ahead of `escape_promote` and `alloc_routing` asks this question instead:
//! the set it names holds every allocation those two passes can send to the
//! arena, so a body that keeps all of them to itself keeps its arena storage to
//! itself whatever the two passes later decide.

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
    /// `true` when `self` is arena storage or may become it: an arena object, a
    /// `new T[n]` already routed there, a `new T()` object (`escape_promote`
    /// rewrites one that stays in its frame to an arena object), or a `new T[n]`
    /// of the shape the arena holds ([`crate::HirNewArray::fits_the_arena`]),
    /// whatever its confinement verdict says yet.
    ///
    /// Errs towards `true`: a reader keying a refusal on it refuses more, never
    /// less, than the stamped tiers would.
    pub fn may_be_placed_in_arena(&self) -> bool {
        let promotable_object = matches!(self.kind, HirExprKind::HeapAlloc(_));
        let arena_shaped_buffer =
            matches!(&self.kind, HirExprKind::NewArray(buffer) if buffer.fits_the_arena());
        promotable_object || arena_shaped_buffer || self.allocates_in_arena()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use crate::expr::{HirExpr, HirExprKind, HirNewArray};
    use crate::ids::{HirNodeId, LocalId};
    use crate::program::{ArrayCountCheck, DataInit, HirAllocStrategy};
    use crate::ty::HirType;
    use crate::verdict::FrameConfinement;

    /// The element count of the frame-slot fixture.
    const SLOTS: i128 = 16;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn buffer(elem: HirType, count: HirExprKind) -> HirExpr {
        expr(
            HirType::Unit,
            HirExprKind::NewArray(HirNewArray {
                elem,
                count: Box::new(expr(HirType::I64, count)),
                strategy: HirAllocStrategy::default(),
                runtime_check: ArrayCountCheck::default(),
                count_ceiling: Default::default(),
                data_init: DataInit::default(),
                supersedes: None,
                confinement: FrameConfinement::default(),
            }),
        )
    }

    #[test]
    fn test_may_be_placed_in_arena_counts_an_unstamped_buffer_of_the_arena_shape() {
        let dynamic = buffer(HirType::I64, HirExprKind::Local(LocalId::new(0)));
        assert!(dynamic.may_be_placed_in_arena());
        assert!(!dynamic.allocates_in_arena(), "no tier is stamped yet");
    }

    #[test]
    fn test_may_be_placed_in_arena_refuses_a_frame_slot_and_an_owning_element() {
        let slot = buffer(HirType::I64, HirExprKind::IntLiteral(SLOTS));
        assert!(!slot.may_be_placed_in_arena());
        let owning = buffer(HirType::String, HirExprKind::Local(LocalId::new(0)));
        assert!(!owning.may_be_placed_in_arena());
    }

    #[test]
    fn test_may_be_placed_in_arena_refuses_what_allocates_nothing() {
        let read = expr(HirType::I64, HirExprKind::Local(LocalId::new(0)));
        assert!(!read.may_be_placed_in_arena());
    }
}
