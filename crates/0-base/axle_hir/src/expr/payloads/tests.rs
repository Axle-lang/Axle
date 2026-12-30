//! Tests for the payload carriers: unwind cleanups travel with a node, and the
//! spawn result fate is seeded and serialised.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    DiscardedRelease, HirAllocStrategy, SlotDropKind, SpawnResult, SpawnRuntime,
};

use super::*;
use crate::expr::HirExpr;

mod unwind_carrier_tests {
    use axle_hir_core::ids::{ArenaId, HirNodeId};

    use super::*;
    use crate::expr::HirExprKind;
    use crate::stmt::{HirStmt, HirStmtKind};

    fn a_cleanup() -> HirStmt {
        HirStmt::new(HirStmtKind::Break, Span::dummy())
    }

    fn an_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        )
    }

    fn an_allocation() -> HirAllocation {
        HirAllocation {
            ty: TypeId::new(1),
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            ctor: Default::default(),
            unwind: Default::default(),
            escape: Default::default(),
            ctor_fid: None,
        }
    }

    #[test]
    fn test_raising_payload_defaults_replay_no_cleanup() {
        // The conservative direction on every carrier: a leak on the throwing path,
        // never a second release of a binding the normal path already dropped.
        let arena = HirArenaAllocation {
            ty: TypeId::new(1),
            args: Vec::new(),
            arena: ArenaId::new(0),
            strategy: HirAllocStrategy::ArenaBump,
            unwind: Default::default(),
            finalizer: None,
            ctor_fid: None,
            ctor: Default::default(),
        };
        let await_expr = HirAwait {
            future: Box::new(an_expr()),
            unwind: Default::default(),
        };
        let timeout = HirAwaitTimeout {
            future: Box::new(an_expr()),
            deadline: Box::new(an_expr()),
            unwind: Default::default(),
        };
        assert!(an_allocation().unwind.is_empty());
        assert!(arena.unwind.is_empty());
        assert!(await_expr.unwind.is_empty());
        assert!(timeout.unwind.is_empty());
        assert!(HirSpawn::task(Box::new(an_expr())).unwind.is_empty());
    }

    #[test]
    fn test_unwind_cleanups_travel_with_a_cloned_node() {
        // Inlining and instantiation renumber what they clone, so a
        // `HirNodeId`-keyed table would orphan the entry; a field travels.
        let mut alloc = an_allocation();
        alloc.unwind.set(
            vec![a_cleanup()],
            axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
        );
        let clone = alloc.clone();
        assert_eq!(clone.unwind.cleanups().len(), 1);
    }

    #[test]
    fn test_unwind_cleanups_are_not_carried_across_a_serialisation() {
        // The mirror property: the list names one frame's owned locals in one
        // build, so a body re-lowered into another compilation must start at
        // the conservative default rather than replay a stranger's bindings.
        let mut alloc = an_allocation();
        alloc.unwind.set(
            vec![a_cleanup()],
            axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
        );

        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&alloc, cfg).expect("encode");
        let (back, _): (HirAllocation, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");

        assert_eq!(back.ty, TypeId::new(1));
        assert!(back.unwind.is_empty());
    }
}

mod spawn_result_tests {
    use axle_hir_core::ids::HirNodeId;

    use super::*;
    use crate::expr::HirExprKind;

    fn a_call() -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        ))
    }

    /// A task hands its value on; a thread has no consumer, so its launch starts
    /// out discarding with nothing released — a leak until sema names the
    /// release, never a value widened into a slot no one narrows.
    #[test]
    fn test_launch_seeds_the_result_fate_from_the_runtime() {
        assert_eq!(
            HirSpawn::task(a_call()).result,
            SpawnResult::Handed { unclaimed: None }
        );
        for runtime in [SpawnRuntime::OsThread, SpawnRuntime::OsThreadCreated] {
            assert_eq!(
                HirSpawn::launch(a_call(), runtime).result,
                SpawnResult::Discarded(None),
                "{runtime:?} has no consumer for its value"
            );
        }
    }

    /// The release sema names travels with the node through a serialisation, so a
    /// launch in a body carried across compilations keeps it.
    #[test]
    fn test_set_result_is_carried_across_a_serialisation() {
        let mut spawn = HirSpawn::launch(a_call(), SpawnRuntime::OsThread);
        let release = SpawnResult::Discarded(Some(DiscardedRelease::Slot(SlotDropKind::String)));
        spawn.set_result(release.clone());

        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&spawn, cfg).expect("encode");
        let (back, _): (HirSpawn, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");

        assert_eq!(back.result, release);
        assert_eq!(back.runtime, SpawnRuntime::OsThread);
    }
}

mod packed_receiver_tests {
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ops::CastKind;

    use super::*;
    use crate::expr::{HirCallTarget, HirCastExpr, HirExprKind};

    const CLASS: TypeId = TypeId::new(1);
    const HANDLE: LocalId = LocalId::new(3);

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn handle_type() -> HirType {
        HirType::HeapShared(Box::new(HirType::User(CLASS)))
    }

    /// `handle` read through a cast of kind `kind`.
    fn viewed(kind: CastKind) -> HirExpr {
        let handle = node(handle_type(), HirExprKind::Local(HANDLE));
        let object = HirType::User(CLASS);
        node(
            object.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(handle),
                to: object,
                kind,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        )
    }

    /// The one argument of a launched call that takes `receiver`.
    fn packed(receiver: HirExpr) -> HirExpr {
        let call = HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![receiver],
            callee_span: Span::dummy(),
            effect: Default::default(),
        };
        let spawn = HirSpawn::task(Box::new(node(HirType::Unit, HirExprKind::Call(call))));
        spawn.launch_args()[0].clone()
    }

    #[test]
    fn test_launch_receiver_seen_through_a_shared_handle_is_the_handle() {
        let arg = packed(viewed(CastKind::SharedPayload));
        assert!(matches!(arg.kind, HirExprKind::Local(HANDLE)));
        assert_eq!(arg.ty, handle_type());
    }

    /// Another cast changes the value, so the launch packs its result.
    #[test]
    fn test_launch_argument_behind_another_cast_stays_as_written() {
        let arg = packed(viewed(CastKind::NullableUnwrap));
        assert!(matches!(arg.kind, HirExprKind::Cast(_)));
    }
}
