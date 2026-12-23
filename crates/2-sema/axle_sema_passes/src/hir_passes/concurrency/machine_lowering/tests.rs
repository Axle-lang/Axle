//! Unit tests of the machine lowering: hand-built programs run through [`super::run`],
//! and front-end samples read back after the pass.

use std::collections::HashSet;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
use axle_hir_core::naming::{self, MACHINE_FRAME_PARAM_ID};
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{MachineForm, SlotDropKind};

use axle_hir::expr::{HirAwait, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{pretty, visitor};

use axle_sema_facts::cfg::unwind;

use super::*;
use crate::tests::{analyze_code, user_fn};

fn sp() -> Span {
    Span::new(0, 1)
}

fn node() -> axle_hir_core::ids::HirNodeId {
    HirNodeId::new(0)
}

/// `machine f(x: i32): i32 { let r = await g(); return r + x; }`
/// plus the machine callee `g(): i32`.
fn two_fn_program() -> HirProgram {
    let mut p = HirProgram::new();
    let g_call = HirExpr::new(
        node(),
        sp(),
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let awaited = HirExpr::new(
        node(),
        sp(),
        HirType::I32,
        HirExprKind::Await(HirAwait {
            future: Box::new(g_call),
            unwind: Default::default(),
        }),
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "r".to_string(),
            ty: HirType::I32,
            init: Some(awaited),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let sum = HirExpr::new(
        node(),
        sp(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::Local(LocalId::new(0)),
            )),
            rhs: Box::new(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::Param(ParamId::new(0)),
            )),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(sum)), sp());
    p.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "f".to_string(),
        machine: MachineForm::Unlowered,
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "x".to_string(),
            ty: HirType::I32,
            ..HirParameter::default()
        }],
        return_type: HirType::I32,
        locals: vec![axle_hir::program::HirLocal {
            id: LocalId::new(0),
            name: "r".to_string(),
            ty: HirType::I32,
            span: sp(),
            ..axle_hir::program::HirLocal::default()
        }],
        body: HirBlock::new(vec![decl, ret], sp()),
        span: sp(),
        ..Default::default()
    });
    p.push_function(HirFunction {
        id: FunctionId::new(1),
        name: "g".to_string(),
        machine: MachineForm::Unlowered,
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    node(),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(7),
                ))),
                sp(),
            )],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    p
}

struct RefScan {
    locals: usize,
    foreign_params: usize,
    awaits: usize,
    coro_creates: usize,
}
impl HirVisit for RefScan {
    fn visit_expr(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Local(_) => self.locals += 1,
            HirExprKind::Param(id) if *id != MACHINE_FRAME_PARAM_ID => self.foreign_params += 1,
            HirExprKind::Await(_) => self.awaits += 1,
            HirExprKind::CoroCreate(_) => self.coro_creates += 1,
            _ => {}
        }
        visitor::walk_hir_expr(self, e);
    }
}

fn scan(body: &HirBlock) -> RefScan {
    let mut s = RefScan {
        locals: 0,
        foreign_params: 0,
        awaits: 0,
        coro_creates: 0,
    };
    walk_hir_block(&mut s, body);
    s
}

#[test]
fn test_machine_lowering_machine_shape_and_signature() {
    let mut p = two_fn_program();
    run(&mut p, &mut Vec::new());
    let f = &p.functions[0];
    assert!(f.machine_frame().is_some(), "frame stamped");
    assert_eq!(f.effective_return_type, HirType::I64);
    assert_eq!(f.params.len(), 1, "sole frame param");
    assert_eq!(f.body.stmts.len(), 1, "one while(true)");
    assert!(matches!(f.body.stmts[0].kind, HirStmtKind::While(_)));
}

#[test]
fn test_machine_lowering_no_original_refs_survive() {
    let mut p = two_fn_program();
    run(&mut p, &mut Vec::new());
    let s = scan(&p.functions[0].body);
    assert_eq!(s.locals, 0, "all locals rewritten to frame fields");
    assert_eq!(s.foreign_params, 0, "all params rewritten");
}

#[test]
fn test_machine_lowering_call_site_becomes_coro_create() {
    let mut p = two_fn_program();
    run(&mut p, &mut Vec::new());
    let s = scan(&p.functions[0].body);
    assert_eq!(s.coro_creates, 1, "g() rewritten to CoroCreate");
    // The single await survives, re-pointed at the pend slot.
    assert_eq!(s.awaits, 1);
}

#[test]
fn test_machine_lowering_frame_struct_layout() {
    let mut p = two_fn_program();
    run(&mut p, &mut Vec::new());
    let tid = p.functions[0].machine_frame().expect("frame");
    let HirTypeDef::Struct { name, fields, .. } = p.type_def(tid) else {
        panic!("frame must be a struct");
    };
    assert!(name.starts_with("__MachineFrame$"));
    // __state + x + r + one pend slot.
    assert_eq!(fields.len(), 4, "{:?}", fields);
    assert_eq!(fields[0].name, "__state");
    assert_eq!(fields[0].ty, HirType::I64);
}

#[test]
fn test_machine_lowering_if_await_branches_survive() {
    use axle_hir::expr::{HirAssignExpr, HirLValue};
    use axle_hir::stmt::HirIfStmt;
    let mut p = two_fn_program();
    // Rebuild f's body: let r=0; if (x>0) { r = await g(); } else { r = 99; } return r;
    let cond = HirExpr::new(node(), sp(), HirType::Bool, HirExprKind::BoolLiteral(true));
    let g_call = HirExpr::new(
        node(),
        sp(),
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let awaited = HirExpr::new(
        node(),
        sp(),
        HirType::I32,
        HirExprKind::Await(HirAwait {
            future: Box::new(g_call),
            unwind: Default::default(),
        }),
    );
    let assign_await = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            node(),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(awaited),
            }),
        )),
        sp(),
    );
    let assign_99 = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            node(),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    node(),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(99),
                )),
            }),
        )),
        sp(),
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "r".to_string(),
            ty: HirType::I32,
            init: Some(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let if_stmt = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: cond,
            then_block: HirBlock::new(vec![assign_await], sp()),
            else_arm: Some(HirElse::Block(HirBlock::new(vec![assign_99], sp()))),
        }),
        sp(),
    );
    let ret = HirStmt::new(
        HirStmtKind::Return(Some(HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        ))),
        sp(),
    );
    p.functions[0].body = HirBlock::new(vec![decl, if_stmt, ret], sp());
    run(&mut p, &mut Vec::new());
    let dump = pretty::pretty_hir(&p);
    // The pend slot must exist and the branches must keep their stores.
    assert!(dump.contains("__pend"), "pend slot missing:\n{}", dump);
    assert!(dump.contains("99"), "else-branch store lost:\n{}", dump);
}

/// Full-pipeline regression for the `block.result` shape: the body
/// builder parks a block's trailing expression in `result`, so an
/// if-branch whose only statement lands there must not lower as
/// an EMPTY branch (no pend slot, contents dropped). Goes through
/// `analyze_code` because the synthetic-HIR tests build branch
/// statements in `stmts` and can't reproduce it.
#[test]
fn test_machine_lowering_real_pipeline_keeps_branch_results() {
    let src = r#"
fn double(x : i32) : i32 {
sleep(0);
return x * 2;
}

fn pick(flag : bool, x : i32) : i32 {
var r : i32 = 0;
if (flag) {
    r = double(x);
} else {
    r = 99;
}
return r + 1;
}

fn main() : i32 {
var a : i32 = await spawn pick(true, 10);
return a;
}
"#;
    let p = analyze_code(src).expect("must analyze");
    let dump = pretty::pretty_hir(&p);
    assert!(dump.contains("__pend"), "pend slot missing:\n{}", dump);
    assert!(dump.contains("99"), "else-branch store lost:\n{}", dump);
}

#[test]
fn test_machine_lowering_sync_fn_untouched() {
    let mut p = two_fn_program();
    p.functions[0].set_machine(MachineForm::Plain);
    // Only g is machine now; f's body keeps its Call → CoroCreate
    // rewrite (it calls g) but is not itself a machine.
    run(&mut p, &mut Vec::new());
    assert!(p.functions[0].machine_frame().is_none());
    let s = scan(&p.functions[0].body);
    assert_eq!(s.coro_creates, 1);
    assert!(s.locals > 0, "sync body keeps its locals");
}

/// `add_pend_slot` must push the field into the frame struct for each
/// await site. After lowering a machine with one suspension the frame
/// has exactly the expected number of fields: __state + param + local +
/// one pend slot = 4.
///
/// The invariant being tested: `next_index` increments only AFTER the
/// field is successfully pushed. A prior `if let` that silently no-oped
/// on a missing Struct would have returned an index for a non-existent
/// field, causing a `struct_gep` OOB in codegen.
#[test]
fn test_machine_lowering_add_pend_slot_pushes_field() {
    // `two_fn_program` produces `machine f(x: i32): i32 { let r = await g(); ... }`.
    // After lowering, the frame must contain exactly 4 fields:
    //   [0] __state (i64)
    //   [1] x      (param, i32)
    //   [2] r      (local, i32)
    //   [3] __pend_0 (Future<i32> — the single pend slot)
    let mut p = two_fn_program();
    run(&mut p, &mut Vec::new());
    let tid = p.functions[0]
        .machine_frame()
        .expect("machine frame must be stamped");
    let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
        panic!("frame must be a Struct")
    };
    // __state + param + local + one pend slot = 4.
    assert_eq!(
        fields.len(),
        4,
        "frame must have exactly 4 fields after one suspension: {:?}",
        fields
    );
    // Field 3 is the pend slot (the handle type of g()'s Future<i32>).
    assert!(
        fields[3].name.starts_with("__pend"),
        "field 3 must be a __pend slot, got {:?}",
        fields[3]
    );
    assert_eq!(
        fields[3].ty,
        HirType::Future(Box::new(HirType::I32)),
        "pend slot must carry the awaited Future<i32> type"
    );
}

/// Two suspension sites must produce two contiguous pend fields in
/// the frame. Verifies the sequential invariant that `next_index`
/// increments strictly after each successful push.
#[test]
fn test_machine_lowering_add_pend_slot_contiguous_indices() {
    use axle_hir::expr::{HirCallExpr, HirCallTarget};
    use axle_hir::stmt::{HirStmtKind, HirVariableDecl};
    // Build a program with TWO awaits in sequence.
    let mut p = two_fn_program();
    // Replace f's body with: let r0 = await g(); let r1 = await g(); return r0 + r1;
    let make_await = |id_offset: u32| {
        let g_call = HirExpr::new(
            HirNodeId::new(id_offset),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        HirExpr::new(
            HirNodeId::new(id_offset + 1),
            sp(),
            HirType::I32,
            HirExprKind::Await(axle_hir::expr::HirAwait {
                future: Box::new(g_call),
                unwind: Default::default(),
            }),
        )
    };
    let decl0 = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "r0".to_string(),
            ty: HirType::I32,
            init: Some(make_await(10)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let decl1 = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(1),
            name: "r1".to_string(),
            ty: HirType::I32,
            init: Some(make_await(20)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let ret = HirStmt::new(
        HirStmtKind::Return(Some(HirExpr::new(
            HirNodeId::new(30),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        ))),
        sp(),
    );
    // Add a second local to the function.
    p.functions[0].locals.push(axle_hir::program::HirLocal {
        id: LocalId::new(1),
        name: "r1".to_string(),
        ty: HirType::I32,
        span: sp(),
        ..axle_hir::program::HirLocal::default()
    });
    p.functions[0].body = HirBlock::new(vec![decl0, decl1, ret], sp());
    run(&mut p, &mut Vec::new());
    let tid = p.functions[0]
        .machine_frame()
        .expect("machine frame must be stamped");
    let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
        panic!("frame must be a Struct")
    };
    // __state + x (param) + r0 + r1 (locals) + __pend_0 + __pend_1 = 6.
    let pend_fields: Vec<_> = fields
        .iter()
        .filter(|f| f.name.starts_with("__pend"))
        .collect();
    assert_eq!(
        pend_fields.len(),
        2,
        "two suspensions must produce two contiguous pend slots; all fields: {:?}",
        fields
    );
    // The pend field names must be __pend_N and __pend_N+1 (contiguous).
    let idx0 = pend_fields[0]
        .name
        .trim_start_matches("__pend_")
        .parse::<u32>()
        .unwrap();
    let idx1 = pend_fields[1]
        .name
        .trim_start_matches("__pend_")
        .parse::<u32>()
        .unwrap();
    assert_eq!(idx1, idx0 + 1, "pend slots must be contiguous");
}

/// An `await` in a value position — here a ternary branch — is NOT
/// hoisted by `normalize` (it would break short-circuit / evaluation
/// order). It stays inline, reaches `lower_compound::other =>`, and is
/// kept verbatim. It therefore creates NO `__pend` slot: only
/// segmented (statement-position) awaits do.
#[test]
fn test_machine_lowering_await_in_ternary_stays_inline() {
    // `cond ? (await fetch(3)) : 0` is the only await in `pick` — it is
    // in value position, so it must remain an inline `Await` with no
    // pend slot allocated for it.
    let src = r#"
fn fetch(k : i32) : i32 {
sleep(0);
return k * 2;
}

fn pick(flag : bool) : i32 {
var r : i32 = flag ? fetch(3) : 0;
return r;
}

fn main() : i32 {
return await spawn pick(true);
}
"#;
    let p = analyze_code(src).expect("must analyze");
    let dump = pretty::pretty_hir(&p);
    // The inline await survives in `pick`.
    assert!(dump.contains("await"), "inline await lost:\n{}", dump);
    // No machine frame in the program carries a __pend slot — the only
    // awaits are `pick`'s inline ternary await and `fetch`'s segmented
    // `sleep`. `fetch` segments its sleep (one pend), but
    // `pick`'s ternary await must NOT add one of its own.
    let pick = user_fn(&p, &naming::machine_clone_name("pick"));
    let tid = pick.machine_frame().expect("the clone is a machine");
    let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
        panic!("frame must be a Struct");
    };
    let pend_in_pick = fields
        .iter()
        .filter(|f| f.name.starts_with("__pend"))
        .count();
    assert_eq!(
        pend_in_pick, 0,
        "ternary inline await must NOT allocate a pend slot in pick: {:?}",
        fields
    );
}

/// `await f(await g())` — the nested inner await is hoisted *before*
/// the outer one (`normalize::hoist_in_expr` recurses into the future
/// expression first), so the inner `__aw` temp gets the lower id and
/// its declaration lands ahead of the outer's. This locks the
/// documented innermost-first evaluation order.
#[test]
fn test_machine_lowering_nested_await_hoist_order() {
    let mut ids = NodeIdAllocator::new(0);
    // `f`'s body is `return await wrap(await g());` — a nested await in
    // the future expression of an outer await:
    //   Return( Await( Call(wrap, [ Await(Call(g)) ]) ) )
    use axle_hir::expr::{HirAwait, HirCallExpr};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    let inner_g = HirExpr::new(
        node(),
        sp(),
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let inner_await = HirExpr::new(
        node(),
        sp(),
        HirType::I32,
        HirExprKind::Await(HirAwait {
            future: Box::new(inner_g),
            unwind: Default::default(),
        }),
    );
    // wrap(inner_await) — wrap is machine id 2, returns Future<i32>.
    let wrap_call = HirExpr::new(
        node(),
        sp(),
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(2)),
            args: vec![inner_await],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let outer_await = HirExpr::new(
        node(),
        sp(),
        HirType::I32,
        HirExprKind::Await(HirAwait {
            future: Box::new(wrap_call),
            unwind: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(outer_await)), sp());

    let mut p = HirProgram::new();
    p.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "f".to_string(),
        machine: MachineForm::Unlowered,
        return_type: HirType::I32,
        body: HirBlock::new(vec![ret], sp()),
        span: sp(),
        ..Default::default()
    });
    p.push_function(HirFunction {
        id: FunctionId::new(1),
        name: "g".to_string(),
        machine: MachineForm::Unlowered,
        return_type: HirType::I32,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });
    p.push_function(HirFunction {
        id: FunctionId::new(2),
        name: "wrap".to_string(),
        machine: MachineForm::Unlowered,
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "x".to_string(),
            ty: HirType::I32,
            ..HirParameter::default()
        }],
        return_type: HirType::I32,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });
    // Drive only the normalize step on f so we can read the hoisted
    // `__aw` declaration order directly off the body.
    normalize::run(&mut p.functions[0], &mut ids);

    // Collect the `__aw` temp declarations in body order.
    let mut aw_ids: Vec<u32> = Vec::new();
    for stmt in &p.functions[0].body.stmts {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if d.name.starts_with("__aw") {
                aw_ids.push(d.local.0);
            }
        }
    }
    assert_eq!(
        aw_ids.len(),
        2,
        "two awaits must each hoist into their own __aw decl: {:?}",
        p.functions[0].body.stmts
    );
    // Innermost (g) hoists first → lower id, declared before the outer.
    assert!(
        aw_ids[0] < aw_ids[1],
        "inner await must hoist before outer (innermost-first): {:?}",
        aw_ids
    );
}

/// A `string` local handed to a `throw`'s exception on one path is still
/// the coroutine frame's to release on the path that does not throw.
///
/// The FFI-string analysis keeps the flag for a machine — the frame
/// teardown owns the release, and `machine_lowering` clears the slot as the
/// throw hands the buffer on — so the local reaches `frame_drops`.
/// Without that relaxation the analysis reads the exception allocation as
/// an ordinary escape and drops the flag, and the descriptor names only the
/// object field: the buffer leaks on every call.
///
/// `safe` (same local, no `throw`) is the control — the entry it has always
/// had must survive, or a fix that merely dropped every handed-on field
/// would pass `outer` and leak `safe`.
#[test]
fn test_machine_lowering_string_handed_to_throw_is_recorded() {
    // A stdlib exception, not a user `exception`: the `analyze_code`
    // harness carries the stdlib metadata but not the CLI's prelude that
    // registers the base `Exception` a user declaration would extend, so a
    // declared `exception Boom` fails E0014 here. `RuntimeException` is
    // resolved by name, exactly as `tests::same_frame_try_release` does.
    let src = r#"
fn outer(fail : bool, tag : string) : i32 ! RuntimeException {
let label : string = tag + "!";
sleep(1);
if (fail) {
    throw RuntimeException(label);
}
return label.length;
}

fn safe(tag : string) : i32 {
let label : string = tag + "!";
sleep(1);
return label.length;
}

fn main() : i32 {
var f : Future<i32> = spawn outer(false, "x");
let g : Future<i32> = spawn safe("y");
try {
    var a : i32 = await f;
    var b : i32 = await g;
    return a + b - 4;
} catch e : RuntimeException {
    return 7;
}
}
"#;
    let p = analyze_code(src).expect("must analyze");
    for name in ["outer", "safe"] {
        let f = user_fn(&p, &naming::machine_clone_name(name));
        let tid = f
            .machine_frame()
            .unwrap_or_else(|| panic!("{name} is machine"));
        let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
            panic!("frame must be a Struct");
        };
        // The `label` local, by name: `tag` is also a `String` frame field
        // (the moved-in parameter), so the first `String` field is the
        // parameter, not the local the test is about.
        let label_field = fields
            .iter()
            .position(|field| field.name == "label")
            .unwrap_or_else(|| panic!("{name}'s frame must hold the `label` local"));
        assert_eq!(
            fields[label_field].ty,
            HirType::String,
            "{name}: `label` must be the String local",
        );
        assert!(
            f.frame_drops
                .iter()
                .any(|d| d.field == label_field as u32 && d.kind == SlotDropKind::String),
            "{name}: the owned string local must reach the teardown descriptor: {:?}",
            f.frame_drops
        );
    }
}

/// A local sema flagged `owns_ffi_string` in a machine must reach
/// `frame_drops` at its frame-field index. The frame teardown is its
/// *sole* releaser — nothing in the body frees it — so a missed entry
/// leaks and a drifted index releases a non-pointer field (corruption).
///
/// It is also the half `release_nulling` cannot find: that walker's
/// evidence is a release statement in the body, and this field has none.
///
/// The `ffi_string_ownership` row of the blocking table sets
/// `HirLocal::owns_ffi_string` before `machine_lowering`, so by frame
/// synthesis the flag is already on the local. This unit test models
/// that ordering by stamping the flag on the local directly, then
/// drives `machine_lowering::run` and checks the frame records the field.
#[test]
fn test_machine_lowering_owned_string_field_recorded() {
    use axle_hir_core::ids::LocalId;

    use axle_hir::expr::{HirAwait, HirCallExpr};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    let mut p = HirProgram::new();

    // Machine `f` with a String local `s` that owns its FFI buffer and
    // lives across an `await g()`:
    //   let s : string = <owned>;   (owns_ffi_string = true)
    //   let r : i32 = await g();
    //   return r;
    let owned_init = HirExpr::new(
        node(),
        sp(),
        HirType::String,
        // A native String-returning call — the shape ffi_string_ownership
        // would have flagged; here the flag is set on the local directly.
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(2)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let decl_s = HirStmt::new(
        HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
            local: LocalId::new(0),
            name: "s".to_string(),
            ty: HirType::String,
            init: Some(owned_init),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let g_call = HirExpr::new(
        node(),
        sp(),
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let awaited = HirExpr::new(
        node(),
        sp(),
        HirType::I32,
        HirExprKind::Await(HirAwait {
            future: Box::new(g_call),
            unwind: Default::default(),
        }),
    );
    let decl_r = HirStmt::new(
        HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
            local: LocalId::new(1),
            name: "r".to_string(),
            ty: HirType::I32,
            init: Some(awaited),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let ret = HirStmt::new(
        HirStmtKind::Return(Some(HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        ))),
        sp(),
    );
    p.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "f".to_string(),
        machine: MachineForm::Unlowered,
        return_type: HirType::I32,
        locals: vec![
            axle_hir::program::HirLocal {
                id: LocalId::new(0),
                name: "s".to_string(),
                ty: HirType::String,
                span: sp(),
                // The fact the `ffi_string_ownership` row stamps before
                // `machine_lowering` reads it.
                owns_ffi_string: true,
                ..axle_hir::program::HirLocal::default()
            },
            axle_hir::program::HirLocal {
                id: LocalId::new(1),
                name: "r".to_string(),
                ty: HirType::I32,
                span: sp(),
                ..axle_hir::program::HirLocal::default()
            },
        ],
        body: HirBlock::new(vec![decl_s, decl_r, ret], sp()),
        span: sp(),
        ..Default::default()
    });
    // Machine callee `g`.
    p.push_function(HirFunction {
        id: FunctionId::new(1),
        name: "g".to_string(),
        machine: MachineForm::Unlowered,
        return_type: HirType::I32,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });
    // Native String source `cwd` (id 2) — never lowered (native).
    p.push_function(HirFunction {
        id: FunctionId::new(2),
        name: "cwd".to_string(),
        is_native: true,
        return_type: HirType::String,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });

    run(&mut p, &mut Vec::new());

    let f = &p.functions[0];
    // The frame records exactly the `s` local's field index.
    assert_eq!(
        f.frame_drops.len(),
        1,
        "the one owned-string local must be recorded: {:?}",
        f.frame_drops
    );
    let tid = f.machine_frame().expect("f is machine");
    let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
        panic!("frame must be a Struct");
    };
    let idx = f.frame_drops[0].field;
    let field = fields
        .get(idx as usize)
        .expect("recorded owned-string field index must be in range");
    // Frame layout: [0]=__state, [1]=s (String, the owned local).
    assert_eq!(
        field.ty,
        HirType::String,
        "recorded field {idx} must be the String local: {:?}",
        field
    );
    assert_eq!(field.name, "s", "recorded field must be the `s` local");
}

/// An unwind list is replayed on the exception path, where a plain call to a
/// resume machine (`i64 resume(frame*)`) receives the user arguments and
/// fails LLVM's call verification. The canonical walker does not descend the
/// lists a raising node carries, so this reads them explicitly and asserts
/// none still names a machine. `defer spawn work()` is the vehicle: the defer's statement lands in the call's replay list.
#[test]
fn test_machine_lowering_unwind_lists_hold_no_plain_call_to_a_machine() {
    let src = r#"
fn work() : i32 {
sleep(0);
return 1;
}
fn trigger(x : i32) : void ! RuntimeException {
if (x > 0) { throw RuntimeException("x"); }
}
fn f(x : i32) : i32 ! RuntimeException {
defer spawn work();
trigger(x);
return 0;
}
fn main() : i32 {
return 0;
}
"#;
    let p = analyze_code(src).expect("must analyze");
    let machine_ids: HashSet<FunctionId> = p
        .functions
        .iter()
        .filter(|f| f.is_machine())
        .map(|f| f.id)
        .collect();
    assert!(!machine_ids.is_empty(), "the fixture must hold a machine");

    /// A plain `Call` to one of `machine_ids` anywhere in `block`.
    struct PlainCall<'a> {
        machine_ids: &'a HashSet<FunctionId>,
        found: bool,
    }
    impl HirVisit for PlainCall<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(c) = &e.kind {
                if let HirCallTarget::Function(fid) = c.target {
                    if self.machine_ids.contains(&fid) {
                        self.found = true;
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    fn names_a_machine(stmts: &[HirStmt], span: Span, machine_ids: &HashSet<FunctionId>) -> bool {
        let block = HirBlock::new(stmts.to_vec(), span);
        let mut scan = PlainCall {
            machine_ids,
            found: false,
        };
        walk_hir_block(&mut scan, &block);
        scan.found
    }

    struct Lists<'a> {
        machine_ids: &'a HashSet<FunctionId>,
        found: bool,
        /// How many stamped lists the walk visited — a fixture with none
        /// proves nothing about the descent.
        visited: usize,
    }
    impl HirVisit for Lists<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let Some(stmts) = unwind::node_unwind_cleanups(e) {
                self.visited += 1;
                if names_a_machine(stmts, e.span, self.machine_ids) {
                    self.found = true;
                }
            }
            if let HirExprKind::Call(c) = &e.kind {
                let withheld = c.effect.unwind_replay().withheld;
                if !withheld.is_empty() {
                    self.visited += 1;
                    let levels_name_a_machine = withheld
                        .iter()
                        .any(|level| names_a_machine(&level.stmts, e.span, self.machine_ids));
                    if levels_name_a_machine {
                        self.found = true;
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Lists {
        machine_ids: &machine_ids,
        found: false,
        visited: 0,
    };
    for f in &p.functions {
        walk_hir_block(&mut scan, &f.body);
    }
    assert!(
        scan.visited > 0,
        "the fixture must stamp at least one unwind list, or the descent is untested"
    );
    assert!(
        !scan.found,
        "an unwind list still holds a plain call to a machine"
    );
}

/// The `__pend` slot names of the named function's machine's frame, in layout order.
fn pend_slot_names(p: &HirProgram, function: &str) -> Vec<String> {
    let frame_ty = user_fn(p, &naming::machine_clone_name(function))
        .machine_frame()
        .expect("the function is lowered to a machine");
    let HirTypeDef::Struct { fields, .. } = p.type_def(frame_ty) else {
        panic!("a coroutine frame is a struct");
    };
    fields
        .iter()
        .filter(|field| field.name.starts_with("__pend"))
        .map(|field| field.name.clone())
        .collect()
}

/// An `else if` whose condition awaits is a suspension in the else arm. The
/// normaliser hoists that await ahead of the `else if`, and the `else if`
/// statement itself must come through the hoist whole, with its body.
#[test]
fn test_machine_lowering_else_if_await_condition_keeps_its_branch_body() {
    let src = r#"
fn truthy() : bool {
sleep(0);
return true;
}

fn pick(a : bool) : i32 {
var r : i32 = 0;
if (a) {
    r = 11;
} else if (truthy()) {
    r = 77;
}
return r;
}

fn main() : i32 {
return await spawn pick(false);
}
"#;
    let p = analyze_code(src).expect("must analyze");
    let dump = pretty::pretty_hir(&p);
    assert!(dump.contains("77"), "the else-if body was lost:\n{dump}");
    assert_eq!(
        pend_slot_names(&p, "pick").len(),
        1,
        "the else-if's await is one suspension"
    );
}

/// The control for the test above: an `else if` whose condition is await-free
/// and whose body awaits already segments, and is the only suspension in
/// `pick`.
#[test]
fn test_machine_lowering_else_if_await_body_segments_with_one_pend_slot() {
    let src = r#"
fn double(x : i32) : i32 {
sleep(0);
return x * 2;
}

fn pick(a : bool, x : i32) : i32 {
var r : i32 = 0;
if (a) {
    r = 1;
} else if (a) {
    r = double(x);
}
return r;
}

fn main() : i32 {
return await spawn pick(false, 3);
}
"#;
    let p = analyze_code(src).expect("must analyze");
    assert_eq!(pend_slot_names(&p, "pick").len(), 1);
}

/// Awaits on both arms of an `if` each get their own pend slot: the two
/// suspensions resume in different arms, so their slots must not share a name.
#[test]
fn test_machine_lowering_two_branch_awaits_allocate_distinct_pend_slots() {
    let src = r#"
fn double(x : i32) : i32 {
sleep(0);
return x * 2;
}

fn triple(x : i32) : i32 {
sleep(0);
return x * 3;
}

fn pick(flag : bool, x : i32) : i32 {
var r : i32 = 0;
if (flag) {
    r = double(x);
} else {
    r = triple(x);
}
return r + 1;
}

fn main() : i32 {
return await spawn pick(true, 10);
}
"#;
    let p = analyze_code(src).expect("must analyze");
    const BRANCH_AWAITS: usize = 2;
    let names = pend_slot_names(&p, "pick");
    let mut distinct = names.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        names.len(),
        BRANCH_AWAITS,
        "one pend slot per branch await: {names:?}"
    );
    assert_eq!(
        distinct.len(),
        BRANCH_AWAITS,
        "the slots carry distinct names: {names:?}"
    );
}

/// The machine of `probe`, declared as `body`, once the whole pipeline ran.
fn machine_of_probe(body: &str) -> HirFunction {
    let source = format!(
        "fn tick(n : i32) : i32 {{ sleep(1); return n; }}
fn probe(n : i32) : i32 {{
{body}
}}
fn main() : i32 {{ return await spawn probe(3); }}"
    );
    let hir = analyze_code(&source).expect("the fixture compiles");
    let machine = user_fn(&hir, &naming::machine_clone_name("probe"));
    assert!(machine.machine_frame().is_some(), "probe is cut");
    machine.clone()
}

/// Counts the string releases of a body, and those whose slot the very next
/// statement writes.
#[derive(Default)]
struct StringReleases {
    count: usize,
    cleared: usize,
}

impl HirVisit for StringReleases {
    fn visit_block(&mut self, block: &HirBlock) {
        let is_release = |stmt: &HirStmt| matches!(stmt.kind, HirStmtKind::StringFree(_));
        self.count += block.stmts.iter().filter(|stmt| is_release(stmt)).count();
        self.cleared += block
            .stmts
            .windows(2)
            .filter(|pair| is_release(&pair[0]) && clears_a_slot(&pair[1]))
            .count();
        walk_hir_block(self, block);
    }
}

fn clears_a_slot(stmt: &HirStmt) -> bool {
    let HirStmtKind::Expression(store) = &stmt.kind else {
        return false;
    };
    let HirExprKind::Assign(assign) = &store.kind else {
        return false;
    };
    matches!(assign.value.kind, HirExprKind::NullLiteral)
}

fn string_releases(machine: &HirFunction) -> StringReleases {
    let mut releases = StringReleases::default();
    releases.visit_block(&machine.body);
    releases
}

/// The entries of the teardown that release a string.
fn strings_the_teardown_frees(machine: &HirFunction) -> usize {
    machine
        .frame_drops
        .iter()
        .filter(|drop| drop.kind == SlotDropKind::String)
        .count()
}

/// Each turn frees and clears the slot before it binds, and the teardown still
/// frees the last turn's: once each.
#[test]
fn test_machine_lowering_a_string_bound_each_turn_is_released_each_turn() {
    let machine = machine_of_probe(
        "var s : i32 = tick(1);
         for (i of 0..n) { let t : string = i.toString(); s = s + t.length; }
         return s;",
    );
    let releases = string_releases(&machine);
    assert_eq!((releases.count, releases.cleared), (1, 1));
    assert_eq!(strings_the_teardown_frees(&machine), 1);
}

/// Two strings of one turn, one of them in an inner loop: each has its own slot.
#[test]
fn test_machine_lowering_each_string_of_a_turn_has_its_own_release() {
    let machine = machine_of_probe(
        "var s : i32 = tick(1);
         for (i of 0..n) {
             let t : string = i.toString();
             for (j of 0..n) { let u : string = j.toString(); s = s + u.length; }
             s = s + t.length;
         }
         return s;",
    );
    let releases = string_releases(&machine);
    assert_eq!((releases.count, releases.cleared), (2, 2));
    assert_eq!(strings_the_teardown_frees(&machine), 2);
}

/// Bound once, the string is the teardown's alone.
#[test]
fn test_machine_lowering_a_string_bound_once_has_no_release_in_the_body() {
    let machine = machine_of_probe(
        "let t : string = n.toString();
         return t.length + tick(1);",
    );
    assert_eq!(string_releases(&machine).count, 0);
    assert_eq!(strings_the_teardown_frees(&machine), 1);
}

/// What is left of `probe`'s jumps once its machine is cut, for a loop `body`.
struct Jumps {
    breaks: usize,
    whiles: usize,
}

impl HirVisit for Jumps {
    #[allow(clippy::wildcard_enum_match_arm)]
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Break => self.breaks += 1,
            HirStmtKind::While(_) => self.whiles += 1,
            _ => {}
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

fn jumps_of_machine(body: &str) -> Jumps {
    let mut jumps = Jumps {
        breaks: 0,
        whiles: 0,
    };
    jumps.visit_block(&machine_of_probe(body).body);
    jumps
}

/// The dispatch loop is the only one left, and a `break` would leave it: every
/// one the loop had is a move of the machine.
#[test]
fn test_machine_lowering_a_waiting_loop_dissolves_into_the_dispatch() {
    for body in [
        "var i : i32 = 0; while (i < n) { i = i + tick(1); if (i == 2) { break; } } return i;",
        "var i : i32 = 0; do { i = i + tick(1); } while (i < n); return i;",
        "var s : i32 = 0;
         for (var i : i32 = 0; i < n; i = i + 1) { if (i == 1) { continue; } s = s + tick(i); }
         return s;",
        "var i : i32 = 0; while (i < tick(n)) { i = i + 1; } return i;",
    ] {
        let jumps = jumps_of_machine(body);
        assert_eq!((jumps.whiles, jumps.breaks), (1, 0), "{body}");
    }
}

/// A string bound on each turn of a loop that waits is given back by the next
/// one, wherever in the turn the machine was cut.
#[test]
fn test_machine_lowering_a_waiting_loop_releases_the_string_of_each_turn() {
    for body in [
        "var i : i32 = 0;
         while (i < n) { let t : string = i.toString(); i = i + tick(1) + t.length - t.length; }
         return i;",
        "var i : i32 = 0;
         while (i < n) { i = i + tick(1); let t : string = i.toString(); if (t.length > 9) { continue; } }
         return i;",
        "var s : i32 = 0;
         for (var i : i32 = 0; i < n; i = i + 1) {
             if (i > 0) { let t : string = i.toString(); s = s + tick(t.length); }
         }
         return s;",
    ] {
        let machine = machine_of_probe(body);
        let releases = string_releases(&machine);
        assert_eq!((releases.count, releases.cleared), (1, 1), "{body}");
        assert_eq!(strings_the_teardown_frees(&machine), 1, "{body}");
    }
}

/// A loop that does not wait keeps its shape, and its `break`, inside the turn
/// of one that does.
#[test]
fn test_machine_lowering_an_inner_loop_keeps_its_own_break() {
    let jumps = jumps_of_machine(
        "var s : i32 = 0;
         while (s < n) {
             var j : i32 = 0;
             while (true) { j = j + 1; if (j == 2) { break; } }
             s = s + tick(j);
         }
         return s;",
    );
    assert_eq!((jumps.whiles, jumps.breaks), (2, 1));
}
