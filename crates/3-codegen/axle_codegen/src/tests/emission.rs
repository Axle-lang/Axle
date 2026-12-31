//! Emission through the `Compiler` entry points — IR text, bitcode and the optimiser smoke test, driven from hand-built HIR.

use super::*;

/// `compile_hir_to_ir_str` turns a hand-built `HirProgram` into valid IR.
///
/// The HIR is synthesised so `axle_codegen` needs no dev-dependency on the
/// front end; AST → sema → codegen coverage lives in
/// `crates/6-tools/axle_cli/tests/integration.rs::compile_pass_*`.
#[test]
fn compile_hir_to_ir_roundtrips_for_minimal_program() {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    let sp = Span::dummy();
    let main = HirFunction {
        name: "main".into(),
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
    hir.push_function(main);

    let ir = Compiler::new("hir_smoke")
        .compile_hir_to_ir_str(&hir)
        .expect("the lowering must produce IR");
    assert!(
        ir.contains("define"),
        "IR must define at least one function"
    );
    assert!(ir.contains("@main"), "IR must contain main");
}

/// End-to-end wiring for return-position `noalias`: a `HirFunction` whose
/// sema stamp `returned_storage` is fresh emits `noalias` (plus
/// `nonnull` / `noundef`) on its owned-pointer return slot through the
/// real `declare` path, and the module verifies. Proves `declare.rs`
/// reads the field, not just the isolated `return_attrs::plan`. External
/// linkage (the internal-linkage default is off) keeps `@make` out of line
/// through the inliner, so the attribute is observable.
#[test]
fn fresh_returned_storage_stamps_return_noalias_end_to_end() {
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ReturnPointerClaim, ReturnedStorage};

    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::HirBlock;

    let sp = Span::dummy();
    let mut make = HirFunction {
        name: "make".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I64)),
        returned_storage: Stamped::conservative(ReturnedStorage::FreshAlloc),
        body: HirBlock::new(vec![], sp),
        span: sp,
        ..Default::default()
    };
    make.set_return_pointer_claim(ReturnPointerClaim::NonNull);
    let mut hir = HirProgram::new();
    hir.push_function(make);

    let ir = Compiler::new("fresh_noalias")
        .compile_hir_to_ir_str(&hir)
        .expect("the lowering must produce IR");
    // The `malloc` declaration carries its own `noalias`, so only the `@make`
    // define line proves anything.
    let make_def = ir
        .lines()
        .find(|l| l.trim_start().starts_with("define") && l.contains("@make"))
        .expect("IR must define @make out of line");
    assert!(
        make_def.contains("noalias")
            && make_def.contains("nonnull")
            && make_def.contains("noundef"),
        "a fresh factory must carry noalias/nonnull/noundef; got:\n{make_def}"
    );
}

/// The negative half: an owned-pointer return whose `returned_storage`
/// stamp is not fresh (an `own` parameter handed back) keeps the nullness
/// attributes but must NOT carry `noalias` — the returned pointer may
/// alias the caller's storage, so a `noalias` there would miscompile.
#[test]
fn no_fresh_alloc_stamp_omits_return_noalias_end_to_end() {
    use axle_hir_core::verdict::{ReturnPointerClaim, ReturnedStorage};

    let sp = Span::dummy();
    let mut identity = HirFunction {
        name: "identity".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I64)),
        returned_storage: Stamped::conservative(ReturnedStorage::SoleOwner),
        body: HirBlock::new(vec![], sp),
        span: sp,
        ..Default::default()
    };
    identity.set_return_pointer_claim(ReturnPointerClaim::NonNull);
    let mut hir = HirProgram::new();
    hir.push_function(identity);

    let ir = Compiler::new("no_fresh_noalias")
        .compile_hir_to_ir_str(&hir)
        .expect("the lowering must produce IR");
    // The `malloc` declaration carries an unrelated `noalias`.
    let id_def = ir
        .lines()
        .find(|l| l.trim_start().starts_with("define") && l.contains("@identity"))
        .expect("IR must define @identity out of line");
    assert!(
        !id_def.contains("noalias"),
        "a non-fresh owned-pointer return must not carry noalias; got:\n{id_def}"
    );
    assert!(
        id_def.contains("nonnull"),
        "expected nonnull; got:\n{id_def}"
    );
}

/// `compile_hir_to_bitcode` returns LLVM bitcode, which starts with the
/// bitcode magic.
#[test]
fn compile_hir_to_bitcode_emits_bitcode_magic() {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    let sp = Span::dummy();
    let main = HirFunction {
        name: "main".into(),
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
    hir.push_function(main);

    let bytes = Compiler::new("bc_smoke")
        .compile_hir_to_bitcode(&hir)
        .expect("bitcode emission must succeed");
    assert!(bytes.len() > 4);
    assert_eq!(
        &bytes[..4],
        &[0x42, 0x43, 0xC0, 0xDE],
        "bytes must start with LLVM bitcode magic `BC\\xc0\\xde`"
    );
}

/// `merge_bitcodes` folds several precompiled blobs into one.
#[test]
fn merge_bitcodes_folds_multiple_blobs() {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn bc_for(fn_name: &str) -> Vec<u8> {
        let sp = Span::dummy();
        let f = HirFunction {
            name: fn_name.into(),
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
        Compiler::new("one").compile_hir_to_bitcode(&hir).unwrap()
    }

    let a = bc_for("alpha");
    let b = bc_for("beta");
    let c = bc_for("gamma");
    let merged = Compiler::new("merged")
        .merge_bitcodes(&[&a, &b, &c])
        .expect("merge must succeed");
    assert_eq!(&merged[..4], &[0x42, 0x43, 0xC0, 0xDE]);

    let empty = Compiler::new("empty")
        .merge_bitcodes(&[])
        .expect("empty merge must succeed");
    assert_eq!(&empty[..4], &[0x42, 0x43, 0xC0, 0xDE]);
}

/// `with_opt_level(O2)` runs the `default<O2>` pipeline: a parameter bound to
/// an entry-block alloca (`slot_class` `Alloca`) keeps it at `-O0` and has it
/// promoted by mem2reg at `-O2`.
///
/// The two levels must answer differently: an alloca absent at both would not
/// tell a real promotion from a pipeline that never ran.
#[test]
fn with_opt_level_o2_strips_redundant_alloca() {
    use axle_common::OwnershipKind;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    let sp = Span::dummy();
    let echo = HirFunction {
        name: "echo".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            ownership: OwnershipKind::Borrowed,
            span: sp,
            // Sema would stamp `Alloca` for a mutable or address-taken param;
            // this fixture bypasses sema and sets it.
            slot_class: SlotClass::Alloca,
            abi_attrs: ParamAbiAttrs::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            ..Default::default()
        }],
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp,
                    HirType::I32,
                    HirExprKind::Param(ParamId::new(0)),
                ))),
                sp,
            )],
            sp,
        ),
        span: sp,
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(echo);

    let unopt = Compiler::new("opt_smoke")
        .with_opt_level(OptLevel::O0)
        .compile_hir_to_ir_str(&hir)
        .expect("O0 IR must emit");
    let opt = Compiler::new("opt_smoke")
        .with_opt_level(OptLevel::O2)
        .compile_hir_to_ir_str(&hir)
        .expect("O2 IR must emit");

    // An alloca missing at `-O0` means the fixture never forced one; one
    // left at `-O2` means the optimiser never ran.
    assert!(
        unopt.contains("alloca"),
        "O0 IR must keep the entry-block alloca for an Alloca param; got:\n{}",
        unopt
    );
    assert!(
        !opt.contains("alloca"),
        "O2 IR must promote the alloca away for echo(x); got:\n{}",
        opt
    );
}
