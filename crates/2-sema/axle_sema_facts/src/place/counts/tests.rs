//! The door is a soundness gate, so most tests here are rejection tests: a count
//! that survives a re-binding is an unguarded access past the end of an
//! allocation, in every consumer that reads it.

use std::collections::BTreeMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirLocal};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirWhileStmt};

use super::{BufferCount, BufferCounts};
use crate::test_support::analyze_code;

/// The count the buffer fixtures are declared with.
const DECLARED: u64 = 64;

/// The count of the second buffer in the per-local fixture.
const NEIGHBOUR: u64 = 8;

fn buffer_local(id: u32, count: u64) -> HirLocal {
    HirLocal {
        id: LocalId::new(id),
        name: format!("b{id}"),
        ty: HirType::HeapOwned(Box::new(HirType::I32)),
        span: Span::dummy(),
        static_buf_count: Some(count),
        ..Default::default()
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

/// A local whose type says its length: a `T[N]`.
fn fixed_array_local(id: u32, count: u64) -> HirLocal {
    HirLocal {
        ty: HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(count),
        },
        ..buffer_local(id, count)
    }
}

fn door(locals: &[HirLocal], stmts: Vec<HirStmt>) -> BufferCounts {
    BufferCounts::of(&HirBlock::new(stmts, Span::dummy()), locals)
}

#[test]
fn test_buffer_counts_trust_a_local_the_body_never_writes() {
    let counts = door(&[buffer_local(0, DECLARED)], vec![]);
    assert_eq!(
        counts.count(LocalId::new(0)),
        Some(BufferCount::Trusted(DECLARED))
    );
}

/// `k = g` over an `i32[64]` gives it another `i32[64]`. The refusal would send the
/// guard to a header, which an array laid out in place does not have.
#[test]
fn test_buffer_counts_trust_a_fixed_array_the_body_rebinds() {
    let locals = [fixed_array_local(0, DECLARED), buffer_local(1, NEIGHBOUR)];
    let counts = door(&locals, vec![rebind(0), rebind(1)]);
    assert_eq!(
        counts.len_source_of(&HirExprKind::Local(LocalId::new(0))),
        Some(HirLenSource::Const(DECLARED))
    );
    assert_eq!(
        counts.count(LocalId::new(1)),
        Some(BufferCount::Rebound),
        "the buffer beside it may have shrunk"
    );
}

/// `a = new i32[4]` after `let a = new i32[64]` leaves the 64 behind. Answering
/// it lets a loop store past the 4-element buffer with every guard elided — the
/// count is *larger* than the length, the direction that admits an overrun.
#[test]
fn test_buffer_counts_refuse_the_count_of_a_rebound_local() {
    let locals = [buffer_local(0, DECLARED)];
    let counts = door(&locals, vec![rebind(0)]);
    assert_eq!(counts.count(LocalId::new(0)), Some(BufferCount::Rebound));
    assert!(counts.trusted().is_empty());
    assert!(
        BufferCounts::of(&HirBlock::new(vec![rebind(0)], Span::dummy()), &locals)
            .trusted()
            .is_empty()
    );
}

/// A write to one buffer must not cost its neighbour its count.
#[test]
fn test_buffer_counts_refuse_per_local() {
    let counts = door(
        &[buffer_local(0, DECLARED), buffer_local(1, NEIGHBOUR)],
        vec![rebind(1)],
    );
    assert_eq!(
        counts.count(LocalId::new(0)),
        Some(BufferCount::Trusted(DECLARED))
    );
    assert_eq!(counts.count(LocalId::new(1)), Some(BufferCount::Rebound));
}

/// A re-binding anywhere in the body counts — a door that only looked at
/// top-level statements would miss a buffer swapped inside the loop that
/// indexes it.
#[test]
fn test_buffer_counts_see_a_rebinding_nested_in_a_loop() {
    let loop_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: lit(1),
            body: HirBlock::new(vec![rebind(0)], Span::dummy()),
            meta: Default::default(),
            bounds_prechecks: Vec::new(),
        }),
        Span::dummy(),
    );
    let counts = door(&[buffer_local(0, DECLARED)], vec![loop_stmt]);
    assert_eq!(counts.count(LocalId::new(0)), Some(BufferCount::Rebound));
}

/// A count read off a declaration by the caller joins the field's, and a
/// re-binding refuses it the same way.
#[test]
fn test_buffer_counts_read_extra_declarations_against_the_same_writes() {
    let counts = BufferCounts::with_declarations(
        &HirBlock::new(vec![rebind(1)], Span::dummy()),
        &[],
        [(LocalId::new(0), DECLARED), (LocalId::new(1), NEIGHBOUR)],
    );
    assert_eq!(
        counts.count(LocalId::new(0)),
        Some(BufferCount::Trusted(DECLARED))
    );
    assert_eq!(counts.count(LocalId::new(1)), Some(BufferCount::Rebound));
    assert_eq!(counts.count(LocalId::new(2)), None);
}

/// The parameter the caller grants a count in the fixtures below.
const GRANTED_PARAM: u32 = 0;

/// `param = <expr>;` — the re-binding that stales a grant.
fn rebind_param(id: u32) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(id)),
                value: Box::new(lit(0)),
            }),
        )),
        Span::dummy(),
    )
}

/// A function whose caller grants parameter [`GRANTED_PARAM`] [`DECLARED`] elements.
fn granted(stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        body: HirBlock::new(stmts, Span::dummy()),
        entry_buffer_counts: BTreeMap::from([(ParamId::new(GRANTED_PARAM), DECLARED)]),
        ..Default::default()
    }
}

#[test]
fn test_buffer_counts_trust_a_granted_param_the_body_never_writes() {
    let counts = BufferCounts::of_function(&granted(vec![]));
    assert_eq!(
        counts.param_count(ParamId::new(GRANTED_PARAM)),
        Some(BufferCount::Trusted(DECLARED))
    );
    assert_eq!(counts.param_count(ParamId::new(GRANTED_PARAM + 1)), None);
}

/// The grant is what the caller passed at entry, so a body that re-binds the
/// parameter holds another buffer by the time it reads it.
#[test]
fn test_buffer_counts_refuse_the_grant_of_a_rebound_param() {
    let counts = BufferCounts::of_function(&granted(vec![rebind_param(GRANTED_PARAM)]));
    assert_eq!(
        counts.param_count(ParamId::new(GRANTED_PARAM)),
        Some(BufferCount::Rebound)
    );
}

/// A write to another parameter leaves the grant alone, and a function nobody
/// granted anything answers nothing.
#[test]
fn test_buffer_counts_refuse_a_grant_per_param() {
    let counts = BufferCounts::of_function(&granted(vec![rebind_param(GRANTED_PARAM + 1)]));
    assert_eq!(
        counts.param_count(ParamId::new(GRANTED_PARAM)),
        Some(BufferCount::Trusted(DECLARED))
    );
    let ungranted = BufferCounts::of_function(&HirFunction::default());
    assert_eq!(ungranted.param_count(ParamId::new(GRANTED_PARAM)), None);
}

/// A receiver read names its count through the one door, local or parameter.
#[test]
fn test_buffer_counts_answer_a_receiver_read_of_a_local_or_a_param() {
    let mut function = granted(vec![]);
    function.locals = vec![buffer_local(1, NEIGHBOUR)];
    let counts = BufferCounts::of_function(&function);
    assert_eq!(
        counts.receiver_count(&HirExprKind::Param(ParamId::new(GRANTED_PARAM))),
        Some(BufferCount::Trusted(DECLARED))
    );
    assert_eq!(
        counts.receiver_count(&HirExprKind::Local(LocalId::new(1))),
        Some(BufferCount::Trusted(NEIGHBOUR))
    );
    assert_eq!(counts.receiver_count(&HirExprKind::NullLiteral), None);
}

/// Through the real front end and the whole pipeline, because the fixtures
/// above only prove the door agrees with *a model* of what a re-binding lowers
/// to. The field itself keeps the first buffer's count to the end; the door is
/// what refuses it.
///
/// The control half is what makes it a test: the same program **without** the
/// re-binding must answer its count, or "every count is refused" would pass on
/// a compiler that never stamped one.
#[test]
fn test_buffer_counts_refuse_a_rebound_count_through_the_front_end() {
    let count_of_a = |src: &str| -> Option<BufferCount> {
        let program = analyze_code(src).expect("fixture must analyse");
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("main is lowered");
        let a = main
            .locals
            .iter()
            .find(|l| l.name == "a")
            .expect("`a` is a local of main");
        BufferCounts::of(&main.body, &main.locals).count(a.id)
    };

    const STABLE: &str = r#"
fn main() : i32 {
    var a : i32[] = new i32[64];
    return a[0];
}
"#;
    const REBOUND: &str = r#"
fn main() : i32 {
    var a : i32[] = new i32[64];
    a = new i32[4];
    return a[0];
}
"#;

    assert_eq!(
        count_of_a(STABLE),
        Some(BufferCount::Trusted(DECLARED)),
        "the control must carry its count, else the assertion below is vacuous"
    );
    assert_eq!(
        count_of_a(REBOUND),
        Some(BufferCount::Rebound),
        "a re-bound buffer must not answer its first buffer's count — 64 outliving \
         the 4-element buffer un-guards every access built on it"
    );
}
