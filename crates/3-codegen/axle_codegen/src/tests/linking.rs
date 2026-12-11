//! Folding precompiled modules into the user module, and the typed refusal of a corrupt blob.

use super::*;

/// `link_with_stdlib` merges the user module with precompiled stdlib bitcode.
#[test]
fn link_with_stdlib_merges_two_modules() {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn one_fn_hir(name: &str) -> HirProgram {
        let sp = Span::dummy();
        let f = HirFunction {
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
            span: sp,
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        hir
    }

    let stdlib_hir = one_fn_hir("stdlib_helper");
    let stdlib_bc = Compiler::new("stdlib")
        .compile_hir_to_bitcode(&stdlib_hir)
        .expect("stdlib bitcode must emit");

    let user_hir = one_fn_hir("main");
    let merged = Compiler::new("main")
        .link_with_stdlib(&user_hir, &stdlib_bc)
        .expect("linker must succeed");

    assert_eq!(&merged[..4], &[0x42, 0x43, 0xC0, 0xDE]);
    assert!(merged.len() > 4);
}

/// A corrupt blob handed to `merge_bitcodes` is a typed parse error, not a
/// panic; the error-path counterpart of `merge_bitcodes_folds_multiple_blobs`.
#[test]
fn test_merge_bitcodes_corrupt_blob_returns_parse_error() {
    // Nul-terminated so the buffer constructor accepts it and the bitcode
    // parser — not the constructor — is what rejects it.
    let garbage: &[u8] = &[0, 1, 2, 3, 0];
    let result = Compiler::new("corrupt").merge_bitcodes(&[garbage]);
    assert!(
        result.is_err(),
        "a corrupt bitcode blob must fail to parse, not panic"
    );
}

/// A corrupt stdlib blob handed to `link_with_stdlib` is a typed parse error.
#[test]
fn test_link_with_stdlib_corrupt_bitcode_returns_parse_error() {
    let mut hir = HirProgram::new();
    hir.push_function(trivial_int_return_fn("main", 0, false));
    let garbage: &[u8] = &[0, 1, 2, 3, 0];
    let result = Compiler::new("corrupt_stdlib").link_with_stdlib(&hir, garbage);
    assert!(
        result.is_err(),
        "a corrupt stdlib bitcode blob must fail to parse, not panic"
    );
}
