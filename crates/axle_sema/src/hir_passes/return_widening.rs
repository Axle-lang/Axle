//! Wrap return expressions in an implicit-widening `Cast` when the
//! return value's numeric type differs from the enclosing function's
//! declared return type.
//!
//! Runs after [`crate::hir_checks::return_type::check`] so diagnostics
//! already fired for non-assignable shapes (E0001). Acts only on
//! pairs the assignability rule accepted but didn't normalise — i.e.
//! widening / narrowing across `i8 / i16 / i32 / i64 / f32 / f64`.
//!
//! Without this pass, codegen would receive `return i32_val;` against
//! an `i64` return slot and emit `ret i32 %x` inside an `i64 @f`
//! body, which the LLVM verifier rejects. Normalising the tree in sema
//! keeps codegen a transcriber that emits the return value verbatim.
//!
//! Both shapes are covered:
//!   - explicit `HirStmtKind::Return(Some(e))`
//!   - tail-expression body (`HirBlock::result`) when the function
//!     is tail-returning (`!Unit` declared return + non-Unit tail)
//!
//! `f.return_type` (the user-declared shape) drives the widening
//! target — never `effective_return_type`. The `void main → i32 main`
//! promotion is a codegen-only zero substitution; sema-side return
//! statements compare against the source-declared type.

use crate::hir_builder::expr::dispatch::calls::wrap_implicit_widening;
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{HirBlock, HirProgram, HirStmt, HirStmtKind, HirType};

/// Insert implicit-widening casts on every return path whose value type
/// differs from the declared return type.
pub fn run(program: &mut HirProgram) {
    for f in &mut program.functions {
        // Native FFI shims have no body to rewrite.
        if f.is_native {
            continue;
        }
        // `Unit` returns can't widen — nothing to do.
        if matches!(f.return_type, HirType::Unit) {
            continue;
        }
        let return_ty = f.return_type.clone();
        let mut walker = ReturnWidener {
            return_ty: &return_ty,
        };
        walker.visit_block(&mut f.body);
        if let Some(tail) = f.body.result.as_mut() {
            wrap_implicit_widening(tail, &return_ty);
        }
    }
}

struct ReturnWidener<'a> {
    return_ty: &'a HirType,
}

impl<'a> HirVisitMut for ReturnWidener<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &mut stmt.kind {
            wrap_implicit_widening(e, self.return_ty);
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
    }
}
