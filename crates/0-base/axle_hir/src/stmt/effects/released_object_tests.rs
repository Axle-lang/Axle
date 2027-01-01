//! Tests for `HirStmtKind::freed_array_block`: the pointer of a plain array free, and
//! nothing for a free that also releases the elements it holds.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ArrayElementCleanup;

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirStmt, HirStmtKind};

const BUFFER: LocalId = LocalId::new(1);

fn buffer() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::Local(BUFFER),
    )
}

fn free_with(element_cleanup: ArrayElementCleanup) -> HirStmtKind {
    HirStmtKind::FreeArray {
        ptr: buffer(),
        element_cleanup,
    }
}

#[test]
fn test_freed_array_block_a_plain_free_gives_the_freed_pointer() {
    let kind = free_with(ArrayElementCleanup::None);
    let freed = kind
        .freed_array_block()
        .expect("a plain free names its pointer");
    assert!(matches!(freed.kind, HirExprKind::Local(local) if local == BUFFER));
}

/// Elements owing a release are released by the free too, so it is not a plain one.
#[test]
fn test_freed_array_block_a_free_that_releases_its_elements_is_none() {
    let kind = free_with(ArrayElementCleanup::FreeString);
    assert!(kind.freed_array_block().is_none());
}

#[test]
fn test_freed_array_block_an_expression_statement_is_none() {
    let kind = HirStmtKind::Expression(buffer());
    assert!(kind.freed_array_block().is_none());
}

#[test]
fn test_freed_array_block_a_free_inside_a_statement_is_found_through_its_kind() {
    let stmt = HirStmt::new(free_with(ArrayElementCleanup::None), Span::dummy());
    assert!(stmt.kind.freed_array_block().is_some());
}
