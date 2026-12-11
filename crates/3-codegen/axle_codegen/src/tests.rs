//! Crate-root tests for `axle_codegen`: the tests sit in the sibling modules by
//! subject, and this file holds the HIR builder they share.

mod emission;
mod linkage;
mod linking;
mod target;

use axle_diagnostics::Span;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ParamAbiAttrs, SlotClass};

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirBlock;

use axle_codegen_llvm_kernel::machine;
use axle_codegen_llvm_kernel::machine::Reloc;

use super::*;

/// A minimal `fn(name) -> i32 { return 0 }` HIR function, for the tests that
/// care about the declaration shape (linkage, target attrs) and not the body.
fn trivial_int_return_fn(name: &str, id: u32, is_native: bool) -> axle_hir::program::HirFunction {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    let sp = Span::dummy();
    HirFunction {
        id: FunctionId::new(id),
        name: name.into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp,
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                ))),
                sp,
            )],
            sp,
        ),
        is_native,
        ..Default::default()
    }
}
