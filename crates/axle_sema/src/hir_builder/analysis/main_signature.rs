//! Per-function "effective return type" analysis.
//!
//! Materialises [`axle_hir::HirFunction::effective_return_type`] —
//! the LLVM-side return type after target / runtime promotions.
//!
//! Today the only promotion is `fn main() : void` → `i32 main()` so
//! the C runtime sees a well-formed entry point that returns an
//! exit code. Codegen's `emit_default_return` reads the field
//! directly to pick between `ret void`, `ret 0` (main-promoted), and
//! `unreachable` paths.
//!
//! Audit `AXLE_HIR_AUDIT_REPORT.md` §5.1 — the promotion was
//! previously living inside `effective_return_type` in
//! `crates/axle_codegen/src/hir_codegen/functions/return_policy.rs`,
//! a typing rule hidden in codegen. Centralising here keeps codegen
//! a transcriber: it reads the field, never recomputes.

use axle_common::abi::fn_name;
use axle_hir::{HirProgram, HirType};

/// Run the main-signature promotion analysis over every function in
/// `program`, writing the result to each
/// [`axle_hir::HirFunction::effective_return_type`].
pub fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        f.effective_return_type =
            if f.name == fn_name::MAIN && matches!(f.return_type, HirType::Unit) {
                // C entry-point ABI: `int main()`. Promoted from the
                // source-level `void main()`.
                HirType::I32
            } else {
                f.return_type.clone()
            };
    }
}
