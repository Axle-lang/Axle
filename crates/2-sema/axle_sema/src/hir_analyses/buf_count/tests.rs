//! The repair is a soundness gate, so every test here is a rejection test: a
//! count that survives a re-binding is an unguarded access past the end of an
//! allocation, in four separate consumers.

use axle_diagnostics::Span;
use axle_hir::{
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirLocal, HirNodeId,
    HirStmt, HirStmtKind, HirType, LocalId,
};

use super::*;
use crate::tests;

fn buffer_local(id: u32, count: u64) -> HirLocal {
    HirLocal {
        id: LocalId::new(id),
        name: format!("b{id}"),
        ty: HirType::HeapOwned(Box::new(HirType::I32)),
        span: Span::dummy(),
        slot_class: Default::default(),
        owns_ffi_string: false,
        frame_reclaims_owned_graph: false,
        static_buf_count: Some(count),
        load_nonnull: false,
    }
}

fn lit(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::IntLiteral(v),
    )
}

/// `local = <expr>;` — the re-binding that stales the count.
fn rebind(id: u32) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(lit(0)),
            }),
        )),
        Span::dummy(),
    )
}

fn counts_after(locals: Vec<HirLocal>, stmts: Vec<HirStmt>) -> Vec<Option<u64>> {
    let f = HirFunction {
        name: "f".into(),
        locals,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut program = HirProgram::new();
    program.push_function(f);
    run(&mut program);
    program.functions[0]
        .locals
        .iter()
        .map(|l| l.static_buf_count)
        .collect()
}

#[test]
fn test_buf_count_survives_a_local_the_body_never_writes() {
    // The whole point of the field: a single-assignment buffer keeps its count,
    // so the compile-time length still reaches the guard and the typed GEP.
    assert_eq!(
        counts_after(vec![buffer_local(0, 64)], vec![]),
        vec![Some(64)]
    );
}

#[test]
fn test_buf_count_is_dropped_on_a_rebound_local() {
    // `a = malloc<i32>(4)` after `let a = malloc<i32>(64)` leaves the 64 behind.
    // Keeping it lets a loop store 20 elements into a 4-element buffer with
    // every guard elided — the count is *larger* than the length, which is the
    // direction that admits an overrun rather than a redundant check.
    assert_eq!(
        counts_after(vec![buffer_local(0, 64)], vec![rebind(0)]),
        vec![None]
    );
}

#[test]
fn test_buf_count_drop_is_per_local() {
    // A write to one buffer must not cost its neighbour its count — the repair
    // is keyed on the written local, not applied to the function wholesale.
    assert_eq!(
        counts_after(
            vec![buffer_local(0, 64), buffer_local(1, 8)],
            vec![rebind(1)]
        ),
        vec![Some(64), None]
    );
}

#[test]
fn test_buf_count_dropped_when_the_write_is_nested_in_a_loop() {
    // The scan rides `HirVisit`, so a re-binding anywhere in the body counts —
    // a repair that only looked at top-level statements would miss exactly the
    // shape that matters, a buffer swapped inside the loop that indexes it.
    let inner = HirBlock::new(vec![rebind(0)], Span::dummy());
    let loop_stmt = HirStmt::new(
        HirStmtKind::While(axle_hir::HirWhileStmt {
            condition: lit(1),
            body: inner,
            meta: Default::default(),
            bounds_prechecks: Vec::new(),
        }),
        Span::dummy(),
    );
    assert_eq!(
        counts_after(vec![buffer_local(0, 64)], vec![loop_stmt]),
        vec![None]
    );
}

/// Through the real front end, because the hand-built fixtures above only prove
/// the scan agrees with *my model* of what a re-binding lowers to.
///
/// The control half is what makes it a test: the same program **without** the
/// re-binding must still carry its count, or "all counts are `None`" would pass
/// on a compiler that never stamped one, which is how a vacuous assertion
/// certifies the bug it was written to catch.
#[test]
fn test_buf_count_survives_and_is_dropped_through_the_front_end() {
    let counts = |src: &str| -> Vec<Option<u64>> {
        let program = tests::analyze_code(src).expect("fixture must analyse");
        program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("main is lowered")
            .locals
            .iter()
            .filter_map(|l| l.static_buf_count.map(Some))
            .collect()
    };

    const STABLE: &str = r#"
fn main() : i32 {
    let a : i32[] = malloc<i32>(64);
    return a[0];
}
"#;
    const REBOUND: &str = r#"
fn main() : i32 {
    let a : i32[] = malloc<i32>(64);
    a = malloc<i32>(4);
    return a[0];
}
"#;

    let stable = counts(STABLE);
    assert!(
        stable.contains(&Some(64)),
        "the control must carry its count, else the assertion below is vacuous; got {stable:?}"
    );
    assert!(
        counts(REBOUND).is_empty(),
        "a re-bound buffer must carry no count — 64 outliving the 4-element buffer \
         un-guards every access built on it"
    );
}
