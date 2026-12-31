//! One statement per way of releasing a value, and what each of them must carry.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::ArraySize;

use super::*;
use crate::expr::HirFieldExpr;
use crate::program::NodeIdAllocator;
use crate::visitor::{walk_hir_expr, HirVisit};

const CLASS: TypeId = TypeId::new(6);
const HOLDER: TypeId = TypeId::new(8);
const NAME: LocalId = LocalId::new(4);

fn sp() -> Span {
    Span::new(1, 2)
}

/// `release` over `read`, of which nothing is known.
fn over(release: Release, read: HirExpr, ids: &mut NodeIdAllocator) -> HirStmt {
    release.statement_over(HeldValue::unproven(read), ids, sp())
}

/// A value read from a name.
fn named(ty: HirType, ids: &mut NodeIdAllocator) -> HirExpr {
    ids.build_expr(sp(), ty, HirExprKind::Local(NAME))
}

/// A value read from a field: it has no name of its own.
fn in_a_field(ty: HirType, ids: &mut NodeIdAllocator) -> HirExpr {
    let this = HirExprKind::Param(ParamId::new(0));
    let receiver = ids.build_expr(sp(), HirType::heap_owned_class(HOLDER), this);
    let field = HirFieldExpr::new(Box::new(receiver), FieldIndex::new(0), HOLDER);
    ids.build_expr(sp(), ty, HirExprKind::Field(field))
}

/// Every release a value can be owed, one of each.
fn every_release() -> Vec<Release> {
    let one_slot = InlineSlots {
        element: HirType::String,
        count: 1,
        content: SlotContent::Value(ArrayElementCleanup::FreeString),
    };
    let shapes = [
        ReleaseShape::String,
        ReleaseShape::Object(Some(CLASS)),
        ReleaseShape::Object(None),
        ReleaseShape::Shared(Some(CLASS)),
        ReleaseShape::Weak,
        ReleaseShape::Array(ArrayElementCleanup::None),
        ReleaseShape::Slots(one_slot),
        ReleaseShape::Value(CLASS),
        ReleaseShape::Enum(CLASS),
    ];
    let others = [
        Release::Slot(ArrayElementCleanup::None),
        Release::Pointer,
        Release::TraitObject(CLASS),
        Release::ObjectInPlace(CLASS),
        Release::Buffer {
            has_header: true,
            mapped_size: None,
        },
        Release::Environment {
            field_tys: Vec::new(),
            owned_fields: Vec::new(),
        },
        Release::Task,
        Release::StdlibHandle {
            teardown: FunctionId::new(3),
        },
    ];
    let mut every: Vec<Release> = shapes.into_iter().map(Release::Owned).collect();
    every.extend(others);
    every
}

/// Counts the reads of [`NAME`] in a statement, as an operand or as a storage.
#[derive(Default)]
struct NameReads {
    count: usize,
}

impl NameReads {
    fn of(stmt: &HirStmt) -> usize {
        let mut reads = Self::default();
        reads.visit_stmt(stmt);
        reads.count
    }
}

impl HirVisit for NameReads {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::DropEnumPayload { storage, .. }
        | HirStmtKind::DropClosureEnv { storage, .. } = &stmt.kind
        {
            self.count += usize::from(*storage == ReleasedStorage::Local(NAME));
        }
        crate::visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.count += usize::from(expr.reads_local() == Some(NAME));
        walk_hir_expr(self, expr);
    }
}

#[test]
fn test_release_statement_every_release_reads_the_value_once() {
    for release in every_release() {
        let mut ids = NodeIdAllocator::new(0);
        let read = named(HirType::Ptr(None), &mut ids);
        let stmt = over(release.clone(), read, &mut ids);
        assert_eq!(NameReads::of(&stmt), 1, "{release:?} wrote {stmt:?}");
    }
}

#[test]
fn test_release_statement_is_never_an_error_and_keeps_its_span() {
    let span = Span::new(12, 19);
    for release in every_release() {
        let mut ids = NodeIdAllocator::new(0);
        let read = named(HirType::Ptr(None), &mut ids);
        let stmt = release
            .clone()
            .statement_over(HeldValue::unproven(read), &mut ids, span);
        assert!(!matches!(stmt.kind, HirStmtKind::Error), "{release:?}");
        assert_eq!(stmt.span, span, "{release:?}");
    }
}

#[test]
fn test_release_statement_every_node_has_an_id_of_its_own() {
    for release in every_release() {
        let mut ids = NodeIdAllocator::new(0);
        let read = in_a_field(HirType::Ptr(None), &mut ids);
        let stmt = over(release.clone(), read, &mut ids);
        let mut nodes = Ids::default();
        nodes.visit_stmt(&stmt);
        let distinct: HashSet<HirNodeId> = nodes.seen.iter().copied().collect();
        assert_eq!(distinct.len(), nodes.seen.len(), "{release:?}");
    }
}

/// The null guard of a statement, for the ones that have one.
fn guard_of(stmt: &HirStmt) -> Option<bool> {
    if let HirStmtKind::DropOwnedObject { nullable, .. }
    | HirStmtKind::DropTraitObject { nullable, .. } = &stmt.kind
    {
        return Some(*nullable);
    }
    let HirStmtKind::Expression(value) = &stmt.kind else {
        return None;
    };
    let HirExprKind::RefcountDec { nullability, .. } = &value.kind else {
        return None;
    };
    Some(nullability.emits_null_guard())
}

/// A zeroed field holds a null its type denies: unless somebody proved the pointer, the
/// release tests it.
#[test]
fn test_release_statement_an_unproven_pointer_is_tested_and_a_proven_one_is_not() {
    let guarded = [
        Release::Owned(ReleaseShape::Object(Some(CLASS))),
        Release::Owned(ReleaseShape::Object(None)),
        Release::Owned(ReleaseShape::Shared(Some(CLASS))),
        Release::TraitObject(CLASS),
    ];
    for release in guarded {
        let mut ids = NodeIdAllocator::new(0);
        let read = in_a_field(HirType::heap_owned_class(CLASS), &mut ids);
        let unproven = over(release.clone(), read.clone(), &mut ids);
        assert_eq!(guard_of(&unproven), Some(true), "{release:?}");

        let proven = HeldValue {
            nullability: PointerNullability::NonNull,
            ..HeldValue::unproven(read)
        };
        let stmt = release.clone().statement_over(proven, &mut ids, sp());
        assert_eq!(guard_of(&stmt), Some(false), "{release:?}");
    }
}

/// Codegen picks the free that matches the allocation by the class, so one that has no
/// destructor is named too, and an object of no class is still an object.
#[test]
fn test_release_statement_an_object_keeps_the_class_it_is_held_under() {
    for class in [Some(CLASS), None] {
        let mut ids = NodeIdAllocator::new(0);
        let read = named(HirType::heap_owned_class(CLASS), &mut ids);
        let stmt = over(Release::Owned(ReleaseShape::Object(class)), read, &mut ids);
        let HirStmtKind::DropOwnedObject { class_id, .. } = stmt.kind else {
            panic!("an object is torn down, then freed: {stmt:?}");
        };
        assert_eq!(class_id, class);
    }
}

/// `drop x` written by the program is the only bare free: a reader of `Free` may take it
/// for one.
#[test]
fn test_release_statement_only_a_pointer_is_freed_with_nothing_run_first() {
    for release in every_release() {
        let mut ids = NodeIdAllocator::new(0);
        let read = named(HirType::Ptr(None), &mut ids);
        let stmt = over(release.clone(), read, &mut ids);
        let is_bare_free = matches!(stmt.kind, HirStmtKind::Free(_));
        assert_eq!(is_bare_free, release == Release::Pointer, "{release:?}");
    }
}

#[test]
fn test_release_statement_a_count_carries_whether_it_can_be_the_last() {
    for last_drop in [LastDrop::Possible, LastDrop::RuledOut] {
        let mut ids = NodeIdAllocator::new(0);
        let held = HeldValue {
            last_drop,
            ..HeldValue::unproven(named(HirType::Ptr(None), &mut ids))
        };
        let count =
            Release::Owned(ReleaseShape::Shared(Some(CLASS))).statement_over(held, &mut ids, sp());
        let HirStmtKind::Expression(HirExpr {
            kind:
                HirExprKind::RefcountDec {
                    last_drop: written,
                    class_id,
                    ..
                },
            ty: HirType::Unit,
            ..
        }) = count.kind
        else {
            panic!("a count is given back: {count:?}");
        };
        assert_eq!((written, class_id), (last_drop, Some(CLASS)));
    }
}

/// The destructor writes through its `self`: handed a copy, it would empty the copy.
#[test]
fn test_release_statement_a_value_is_torn_down_where_it_lies() {
    let mut ids = NodeIdAllocator::new(0);
    let read = in_a_field(HirType::User(CLASS), &mut ids);
    let stmt = over(Release::Owned(ReleaseShape::Value(CLASS)), read, &mut ids);
    let HirStmtKind::StackDtor { class, ptr } = stmt.kind else {
        panic!("a destructor runs and nothing is freed: {stmt:?}");
    };
    assert_eq!(class, CLASS);
    assert_eq!(ptr.ty, HirType::heap_owned_class(CLASS));
    assert!(matches!(ptr.kind, HirExprKind::AddrOf(_)), "{ptr:?}");
}

#[test]
fn test_release_statement_an_object_in_place_is_reached_through_its_pointer() {
    let mut ids = NodeIdAllocator::new(0);
    let read = named(HirType::heap_owned_class(CLASS), &mut ids);
    let stmt = over(Release::ObjectInPlace(CLASS), read, &mut ids);
    let HirStmtKind::StackDtor { ptr, .. } = stmt.kind else {
        panic!("a destructor runs and nothing is freed: {stmt:?}");
    };
    assert_eq!(ptr.reads_local(), Some(NAME));
}

/// A tag and an environment are read through a name. Anything else is left: a leak, where
/// a guess would release twice.
#[test]
fn test_release_statement_what_is_reached_through_a_name_is_left_without_one() {
    let environment = Release::Environment {
        field_tys: vec![HirType::I64],
        owned_fields: Vec::new(),
    };
    for release in [Release::Owned(ReleaseShape::Enum(CLASS)), environment] {
        let mut ids = NodeIdAllocator::new(0);
        let read = in_a_field(HirType::User(CLASS), &mut ids);
        let stmt = over(release.clone(), read.clone(), &mut ids);
        let left = stmt.as_expression().map(|value| value.id);
        assert_eq!(left, Some(read.id), "{release:?}");
    }
}

#[test]
fn test_release_statement_a_buffer_is_freed_the_way_it_was_allocated() {
    const MAPPED: u64 = 1 << 24;
    for (has_header, mapped_size) in [(true, None), (false, None), (true, Some(MAPPED))] {
        let mut ids = NodeIdAllocator::new(0);
        let read = named(HirType::Ptr(None), &mut ids);
        let buffer = Release::Buffer {
            has_header,
            mapped_size,
        };
        let stmt = over(buffer, read, &mut ids);
        let HirStmtKind::DropArray {
            has_header: header,
            free_size,
            ..
        } = stmt.kind
        else {
            panic!("a buffer is freed whole: {stmt:?}");
        };
        assert_eq!((header, free_size), (has_header, mapped_size));
    }
}

#[test]
fn test_release_statement_an_array_of_no_slot_releases_nothing() {
    let empty = InlineSlots {
        element: HirType::String,
        count: 0,
        content: SlotContent::Value(ArrayElementCleanup::FreeString),
    };
    let mut ids = NodeIdAllocator::new(0);
    let read = named(HirType::Ptr(None), &mut ids);
    let stmt = over(Release::Owned(ReleaseShape::Slots(empty)), read, &mut ids);
    assert!(block_of(&stmt).stmts.is_empty());
}

/// Every node of a subtree, by id.
#[derive(Default)]
struct Ids {
    seen: Vec<HirNodeId>,
}

impl HirVisit for Ids {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.seen.push(expr.id);
        walk_hir_expr(self, expr);
    }
}

/// The constant index of the slot `stmt` releases.
fn released_slot(stmt: &HirStmt) -> Option<i128> {
    let HirStmtKind::ReclaimSlot { place, .. } = &stmt.kind else {
        return None;
    };
    let HirExprKind::Index(slot) = &place.kind else {
        return None;
    };
    slot.idx.as_int_literal()
}

/// The block of releases `teardown` is.
fn block_of(teardown: &HirStmt) -> &HirBlock {
    let HirStmtKind::Expression(HirExpr {
        kind: HirExprKind::Block(block),
        ..
    }) = &teardown.kind
    else {
        panic!("the releases sit in one block: {teardown:?}");
    };
    block
}

#[test]
fn test_release_statement_slots_releases_each_slot_once_under_its_own_nodes() {
    const SLOTS: u64 = 3;
    let object = HirType::heap_owned_class(TypeId::new(1));
    let slots = InlineSlots {
        element: object.clone(),
        count: SLOTS,
        content: SlotContent::Value(ArrayElementCleanup::DtorThenFree(TypeId::new(1))),
    };
    let array_ty = HirType::Array {
        elem: Box::new(object),
        size: ArraySize::Static(SLOTS),
    };
    let mut ids = NodeIdAllocator::new(0);
    let array = ids.build_expr(Span::dummy(), array_ty, HirExprKind::Local(LocalId::new(4)));

    let teardown = over(
        Release::Owned(ReleaseShape::Slots(slots)),
        array.clone(),
        &mut ids,
    );

    let released: Vec<Option<i128>> = block_of(&teardown)
        .stmts
        .iter()
        .map(released_slot)
        .collect();
    assert_eq!(released, [Some(0), Some(1), Some(2)]);

    let mut nodes = Ids::default();
    nodes.visit_stmt(&teardown);
    let distinct: HashSet<HirNodeId> = nodes.seen.iter().copied().collect();
    assert_eq!(distinct.len(), nodes.seen.len(), "a node id is minted once");
    assert!(!distinct.contains(&array.id), "the array read is a copy");
}

/// The indices that reach the slot a `ReclaimSlot` releases, outermost first.
fn way_to_slot(stmt: &HirStmt) -> Vec<i128> {
    let HirStmtKind::ReclaimSlot { place, .. } = &stmt.kind else {
        return Vec::new();
    };
    let mut way = Vec::new();
    let mut at = place;
    while let HirExprKind::Index(slot) = &at.kind {
        way.extend(slot.idx.as_int_literal());
        at = &slot.receiver;
    }
    way.reverse();
    way
}

#[test]
fn test_release_statement_rows_release_the_slots_of_each_row_in_order() {
    const SLOTS: u64 = 2;
    let object = HirType::heap_owned_class(TypeId::new(1));
    let array_of = |elem: &HirType| HirType::Array {
        elem: Box::new(elem.clone()),
        size: ArraySize::Static(SLOTS),
    };
    let row = InlineSlots {
        element: object.clone(),
        count: SLOTS,
        content: SlotContent::Value(ArrayElementCleanup::DtorThenFree(TypeId::new(1))),
    };
    let row_ty = array_of(&object);
    let grid = InlineSlots {
        element: row_ty.clone(),
        count: SLOTS,
        content: SlotContent::Row(Box::new(row)),
    };
    let mut ids = NodeIdAllocator::new(0);
    let local = HirExprKind::Local(LocalId::new(4));
    let array = ids.build_expr(Span::dummy(), array_of(&row_ty), local);

    let teardown = over(Release::Owned(ReleaseShape::Slots(grid)), array, &mut ids);

    let released: Vec<Vec<i128>> = block_of(&teardown)
        .stmts
        .iter()
        .flat_map(|row| block_of(row).stmts.iter().map(way_to_slot))
        .collect();
    assert_eq!(released, [[0, 0], [0, 1], [1, 0], [1, 1]]);

    let mut nodes = Ids::default();
    nodes.visit_stmt(&teardown);
    let distinct: HashSet<HirNodeId> = nodes.seen.iter().copied().collect();
    assert_eq!(distinct.len(), nodes.seen.len(), "a node id is minted once");
}
