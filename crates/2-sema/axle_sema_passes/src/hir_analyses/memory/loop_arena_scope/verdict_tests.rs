//! The shared verdict under its two readings: the early one the escape pass
//! takes to bump a loop buffer, and the late one this pass stamps the rewind
//! from. Each case states what the early reading refuses that the late one may
//! accept, and that it never accepts what the late one refuses.

use std::collections::HashSet;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{FrameConfinement, HirAllocStrategy};

use axle_hir::expr::{HirAllocation, HirAssignExpr, HirExpr, HirExprKind, HirLValue, HirNewArray};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::*;

/// The buffer every fixture declares in the body.
const BUFFER: u32 = 0;
/// The object a fixture allocates beside it.
const OBJECT: u32 = 1;
/// A local declared outside the body.
const OUTER: u32 = 2;
/// The local holding the buffer's run-time count.
const COUNT: u32 = 3;
/// The class the object fixtures allocate.
const OBJECT_CLASS: u32 = 0;

fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::new(0, 1), ty, kind)
}

fn array_ty() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I64),
        size: ArraySize::Dynamic,
    }
}

fn object_ty() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(TypeId::new(OBJECT_CLASS))))
}

/// `new i64[k]` with a run-time count, routed `strategy` and confined or not.
fn buffer(strategy: HirAllocStrategy, confinement: FrameConfinement) -> HirExpr {
    expr(
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I64,
            count: Box::new(expr(HirExprKind::Local(LocalId::new(COUNT)), HirType::I64)),
            strategy,
            count_proof: Box::default(),
            data_init: Default::default(),
            supersedes: None,
            confinement,
        }),
        array_ty(),
    )
}

/// `new T()` as the front end leaves it, before `escape_promote` decides.
fn object() -> HirExpr {
    expr(
        HirExprKind::HeapAlloc(HirAllocation {
            ty: TypeId::new(OBJECT_CLASS),
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            ctor: Default::default(),
            escape: Default::default(),
            unwind: Default::default(),
            ctor_fid: None,
        }),
        object_ty(),
    )
}

fn decl(id: u32, ty: HirType, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(id),
            name: format!("l{id}"),
            ty,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        Span::new(0, 1),
    )
}

/// `outer = l<id>;` — the value leaves the body for a local declared outside it.
fn store_outside(id: u32, ty: HirType) -> HirStmt {
    let assign = expr(
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(OUTER)),
            value: Box::new(expr(HirExprKind::Local(LocalId::new(id)), ty)),
        }),
        HirType::Unit,
    );
    HirStmt::new(HirStmtKind::Expression(assign), Span::new(0, 1))
}

/// The verdict on `stmts` as a loop body, under `storage`.
fn verdict(stmts: Vec<HirStmt>, storage: ArenaStorage) -> IterationArena {
    let body = HirBlock::new(stmts, Span::new(0, 1));
    let facts = OwnershipFacts::build(&HirProgram::new());
    let outer = HashSet::from([LocalId::new(OUTER)]);
    IterationArena::of(&body, &outer, &facts, storage)
}

/// Before any tier is stamped, a buffer of the arena's shape is arena storage
/// to the early reading and nothing to the late one, which sees its tier only
/// once `alloc_routing` has run.
#[test]
fn test_verdict_counts_an_unrouted_buffer_only_under_the_early_reading() {
    let body = || {
        vec![decl(
            BUFFER,
            array_ty(),
            buffer(HirAllocStrategy::default(), FrameConfinement::Escapes),
        )]
    };
    assert_eq!(
        verdict(body(), ArenaStorage::Placeable),
        IterationArena::Confined
    );
    assert_eq!(
        verdict(body(), ArenaStorage::Placed),
        IterationArena::Untouched
    );
}

/// Once routed to the arena, the buffer the early reading confined is one the
/// late reading confines too: the loop rewinds what the buffer bumps.
#[test]
fn test_verdict_late_reading_confines_the_routed_buffer() {
    let routed = vec![decl(
        BUFFER,
        array_ty(),
        buffer(HirAllocStrategy::ArenaBump, FrameConfinement::Confined),
    )];
    assert!(verdict(routed, ArenaStorage::Placed).rewinds());
}

/// An object stored outside the body may still become an arena object, so the
/// early reading refuses the iteration; the late reading sees it on the heap,
/// where it outlives nothing it should not.
#[test]
fn test_verdict_early_reading_refuses_an_object_that_may_still_reach_the_arena() {
    let body = || {
        vec![
            decl(OBJECT, object_ty(), object()),
            store_outside(OBJECT, object_ty()),
        ]
    };
    assert_eq!(
        verdict(body(), ArenaStorage::Placeable),
        IterationArena::Escapes
    );
    assert_eq!(
        verdict(body(), ArenaStorage::Placed),
        IterationArena::Untouched
    );
}

/// A buffer stored outside the body escapes under both readings: no rewind may
/// reclaim what the next iteration still reads.
#[test]
fn test_verdict_buffer_stored_outside_escapes_under_both_readings() {
    let unrouted = vec![
        decl(
            BUFFER,
            array_ty(),
            buffer(HirAllocStrategy::default(), FrameConfinement::Escapes),
        ),
        store_outside(BUFFER, array_ty()),
    ];
    assert_eq!(
        verdict(unrouted, ArenaStorage::Placeable),
        IterationArena::Escapes
    );
    let routed = vec![
        decl(
            BUFFER,
            array_ty(),
            buffer(HirAllocStrategy::ArenaBump, FrameConfinement::Confined),
        ),
        store_outside(BUFFER, array_ty()),
    ];
    assert_eq!(
        verdict(routed, ArenaStorage::Placed),
        IterationArena::Escapes
    );
}

/// A body that allocates nothing gives a rewind nothing to reclaim.
#[test]
fn test_verdict_body_without_allocation_is_untouched_under_both_readings() {
    let scalar = || {
        vec![decl(
            COUNT,
            HirType::I64,
            expr(HirExprKind::IntLiteral(1), HirType::I64),
        )]
    };
    for storage in [ArenaStorage::Placeable, ArenaStorage::Placed] {
        let found = verdict(scalar(), storage);
        assert_eq!(found, IterationArena::Untouched);
        assert!(!found.rewinds());
    }
}
