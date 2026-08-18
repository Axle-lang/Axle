//! Recognition and — more importantly — refusal.
//!
//! Each refusal asserts the block is left **exactly** as it was: the two
//! statements it went in with, in that order. A gate that half-fires — probing
//! once but still calling `put` unconditionally — double-counts, and the
//! statement count is what separates that from a rewrite that never happened.
//!
//! The recognition half is asserted on shape, not on a flag: four statements,
//! the last an `if` with both arms. The pass has no stamp to check, so the
//! emitted HIR is the only witness there is.

use super::*;

use axle_common::Mutability;
use axle_hir::{HirCallExpr, HirFunction, HirFunctionKind, HirNodeId, MapUpsertOps};
use std::collections::HashMap;

/// The nominated map instantiation every test builds against.
const MAP: u32 = 7;

/// The five slots nominated for [`MAP`], distinct so a mixed-up pair cannot
/// accidentally match.
fn ops() -> MapUpsertOps {
    MapUpsertOps {
        lookup: MethodId::new(1),
        update: MethodId::new(2),
        locate: MethodId::new(3),
        value_at: MethodId::new(4),
        set_value_at: MethodId::new(5),
    }
}

fn table() -> UpsertOps {
    let mut t = HashMap::new();
    t.insert(TypeId::new(MAP), ops());
    t
}

fn sp() -> Span {
    Span::new(0, 1)
}

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
}

fn local_expr(id: u32, ty: HirType) -> HirExpr {
    expr(ty, HirExprKind::Local(LocalId::new(id)))
}

fn int(v: i64) -> HirExpr {
    expr(HirType::I64, HirExprKind::IntLiteral(v))
}

/// A call to `class`'s method slot `slot`, with `args` already carrying the
/// receiver first — the shape `hir_builder` produces for `m.f(…)`.
fn call(class: u32, slot: u32, ty: HirType, args: Vec<HirExpr>) -> HirExpr {
    expr(
        ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Method {
                class: TypeId::new(class),
                method: MethodId::new(slot),
            },
            args,
            callee_span: sp(),
            effect: Default::default(),
        }),
    )
}

/// `let <bound> : i64 = <map>.getOrDefault(<key>, <default>);`
fn lookup_stmt(bound: u32, map: u32, key: u32, default: HirExpr) -> HirStmt {
    lookup_stmt_typed(bound, map, key, default, HirType::I64)
}

fn lookup_stmt_typed(bound: u32, map: u32, key: u32, default: HirExpr, ty: HirType) -> HirStmt {
    let init = call(
        MAP,
        ops().lookup.0,
        ty.clone(),
        vec![
            local_expr(map, HirType::Unit),
            local_expr(key, HirType::String),
            default,
        ],
    );
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(bound),
            name: "c".into(),
            ty,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

/// `<map>.put(<key>, <value>);`
fn update_stmt(map: u32, key: u32, value: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(call(
            MAP,
            ops().update.0,
            HirType::Unit,
            vec![
                local_expr(map, HirType::Unit),
                local_expr(key, HirType::String),
                value,
            ],
        )),
        sp(),
    )
}

/// `<bound> + 1` — the update expression of the counting idiom.
fn incremented(bound: u32) -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            op: axle_hir::ArithOp::Add,
            lhs: Box::new(local_expr(bound, HirType::I64)),
            rhs: Box::new(int(1)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            div: None,
        }),
    )
}

/// `if (c == 0) { }` — a branch on the looked-up value that mentions neither
/// the map nor the key and calls nothing: inert by [`super::inert::between`].
fn inert_between() -> HirStmt {
    let cond = expr(
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Eq,
            lhs: Box::new(local_expr(2, HirType::I64)),
            rhs: Box::new(int(0)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
        }),
    );
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: cond,
            then_block: HirBlock::new(Vec::new(), sp()),
            else_arm: None,
        }),
        sp(),
    )
}

/// The counting idiom: `let c = m.getOrDefault(k, 0); m.put(k, c + 1);`
fn counting_pair() -> Vec<HirStmt> {
    vec![
        lookup_stmt(2, 0, 1, int(0)),
        update_stmt(0, 1, incremented(2)),
    ]
}

/// Run the pass over a function body holding `stmts`, and answer what it left.
fn fused(stmts: Vec<HirStmt>) -> Vec<HirStmt> {
    let mut f = HirFunction {
        id: axle_hir::FunctionId::new(0),
        name: "main".into(),
        kind: HirFunctionKind::Free,
        body: HirBlock::new(stmts, sp()),
        ..Default::default()
    };
    let table = table();
    let mut ids = NodeIdAllocator::new(0);
    let mut minter = super::super::LocalMinter::for_function(&f);
    let mut fuser = Fuser {
        ops: &table,
        ids: &mut ids,
        minter: &mut minter,
    };
    fuser.visit_block(&mut f.body);
    f.body.stmts
}

/// Which class/slot a statement's call names, for asserting on the emitted
/// form without matching on its whole shape.
fn called(stmt: &HirStmt) -> Option<(TypeId, MethodId)> {
    let call = match &stmt.kind {
        HirStmtKind::VariableDecl(d) => d.init.as_ref()?,
        HirStmtKind::Expression(e) => e,
        _ => return None,
    };
    match &call.kind {
        HirExprKind::Call(c) => match c.target {
            HirCallTarget::Method { class, method } => Some((class, method)),
            _ => None,
        },
        _ => None,
    }
}

#[test]
fn test_upsert_counting_idiom_is_fused_into_one_probe() {
    let out = fused(counting_pair());
    assert_eq!(out.len(), 4, "expected slot / value / update / branch");

    // Exactly one probe, and it is `__locate`.
    assert_eq!(called(&out[0]), Some((TypeId::new(MAP), ops().locate)));
    assert_eq!(called(&out[1]), Some((TypeId::new(MAP), ops().value_at)));
    assert!(
        out.iter()
            .all(|s| called(s) != Some((TypeId::new(MAP), ops().lookup))),
        "the second probe is the whole point — no `getOrDefault` may survive"
    );

    // The looked-up value keeps the binding the source gave it, so any later
    // read of `c` is already correct without this pass finding it.
    match &out[1].kind {
        HirStmtKind::VariableDecl(d) => assert_eq!(d.local, LocalId::new(2)),
        other => panic!("expected the value binding, got {other:?}"),
    }
}

#[test]
fn test_upsert_both_arms_are_emitted() {
    let out = fused(counting_pair());
    let HirStmtKind::If(branch) = &out[3].kind else {
        panic!("expected the hit/miss branch, got {:?}", out[3].kind);
    };
    assert_eq!(
        called(&branch.then_block.stmts[0]),
        Some((TypeId::new(MAP), ops().set_value_at)),
        "the hit arm must write through the slot it already has"
    );
    let Some(HirElse::Block(miss)) = &branch.else_arm else {
        panic!("a fused pair without a miss arm loses every insertion");
    };
    assert_eq!(
        called(&miss.stmts[0]),
        Some((TypeId::new(MAP), ops().update)),
        "the miss arm must still insert, key and all"
    );
}

#[test]
fn test_upsert_an_inert_statement_between_the_two_still_fuses() {
    // The shape the pass was written for: `word_freq_topk` branches on the
    // looked-up value between its lookup and its update. The branch mentions
    // neither the map nor the key and can transfer control nowhere, so the slot
    // it straddles is still the right one.
    let mut stmts = counting_pair();
    stmts.insert(1, inert_between());
    let out = fused(stmts);
    assert_eq!(
        out.len(),
        5,
        "slot / value / the straddled statement / update / branch"
    );
    assert_eq!(called(&out[0]), Some((TypeId::new(MAP), ops().locate)));
    // And it is re-emitted where it was: after the value it may read is bound,
    // before the update it precedes.
    assert!(
        matches!(out[2].kind, HirStmtKind::If(_)),
        "the straddled statement must keep its position — got {:?}",
        out[2].kind
    );
}

#[test]
fn test_upsert_a_call_between_the_two_is_refused() {
    // A call can reach the container through an alias this pass never sees, and
    // an insertion through that alias rehashes — leaving the carried slot
    // pointing at the wrong entry. Nothing here proves the call does not, so
    // nothing here fuses.
    let mut stmts = counting_pair();
    let opaque = call(MAP + 1, 0, HirType::Unit, vec![]);
    stmts.insert(1, HirStmt::new(HirStmtKind::Expression(opaque), sp()));
    assert_eq!(fused(stmts).len(), 3);
}

#[test]
fn test_upsert_a_statement_touching_the_map_between_the_two_is_refused() {
    // No call, but it rebinds the receiver: the write would land on whatever the
    // name means now, not on the container that was probed.
    let mut stmts = counting_pair();
    let rebind = expr(
        HirType::Unit,
        HirExprKind::Assign(axle_hir::HirAssignExpr {
            target: axle_hir::HirLValue::Local(LocalId::new(0)),
            value: Box::new(local_expr(9, HirType::Unit)),
        }),
    );
    stmts.insert(1, HirStmt::new(HirStmtKind::Expression(rebind), sp()));
    assert_eq!(fused(stmts).len(), 3);
}

#[test]
fn test_upsert_a_loop_between_the_two_is_refused() {
    // A loop is not on the inert allowlist. Its body could hold anything, and
    // the pass has no reason to reason about it — the idiom never puts one here.
    let mut stmts = counting_pair();
    let spin = HirStmt::new(
        HirStmtKind::While(axle_hir::HirWhileStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(false)),
            body: HirBlock::new(Vec::new(), sp()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    stmts.insert(1, spin);
    assert_eq!(fused(stmts).len(), 3);
}

#[test]
fn test_upsert_different_maps_is_refused() {
    // `let c = a.getOrDefault(k, 0); b.put(k, c + 1);` — probing `a` says
    // nothing about where `b` would put.
    let stmts = vec![
        lookup_stmt(2, 0, 1, int(0)),
        update_stmt(9, 1, incremented(2)),
    ];
    assert_eq!(fused(stmts).len(), 2);
}

#[test]
fn test_upsert_different_keys_is_refused() {
    let stmts = vec![
        lookup_stmt(2, 0, 1, int(0)),
        update_stmt(0, 8, incremented(2)),
    ];
    assert_eq!(fused(stmts).len(), 2);
}

#[test]
fn test_upsert_update_reading_the_map_is_refused() {
    // `m.put(k, m.size())` observes the map, and the fused form observes it
    // after a probe rather than before.
    let reads_map = call(MAP, 42, HirType::I64, vec![local_expr(0, HirType::Unit)]);
    let stmts = vec![lookup_stmt(2, 0, 1, int(0)), update_stmt(0, 1, reads_map)];
    assert_eq!(fused(stmts).len(), 2);
}

#[test]
fn test_upsert_update_calling_anything_is_refused() {
    // The update value is computed with the slot already taken. This call names
    // no container the pass can see — which is exactly the case the "does it
    // mention the map" question cannot answer, because an alias reaches the
    // probed container without naming it.
    let elsewhere = call(MAP + 1, 0, HirType::I64, vec![]);
    let stmts = vec![lookup_stmt(2, 0, 1, int(0)), update_stmt(0, 1, elsewhere)];
    assert_eq!(fused(stmts).len(), 2);
}

#[test]
fn test_upsert_effectful_default_is_refused() {
    // The default moves behind the probe, so a default that can notice when it
    // runs must not move.
    let effectful = call(MAP, 42, HirType::I64, vec![local_expr(3, HirType::Unit)]);
    let stmts = vec![
        lookup_stmt(2, 0, 1, effectful),
        update_stmt(0, 1, incremented(2)),
    ];
    assert_eq!(fused(stmts).len(), 2);
}

#[test]
fn test_upsert_owning_value_type_is_refused() {
    // A `string` value would be one binding consumed on two exclusive paths.
    let stmts = vec![
        lookup_stmt_typed(2, 0, 1, local_expr(4, HirType::String), HirType::String),
        update_stmt(0, 1, local_expr(2, HirType::String)),
    ];
    assert_eq!(fused(stmts).len(), 2);
}

#[test]
fn test_upsert_undeclared_class_is_refused() {
    // The same shape on a class that declared no roles: a class whose methods
    // happen to sit in slots 1 and 2 has claimed nothing.
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(2),
                name: "c".into(),
                ty: HirType::I64,
                init: Some(call(
                    MAP + 1,
                    ops().lookup.0,
                    HirType::I64,
                    vec![
                        local_expr(0, HirType::Unit),
                        local_expr(1, HirType::String),
                        int(0),
                    ],
                )),
                mutability: Mutability::Mutable,
            }),
            sp(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(call(
                MAP + 1,
                ops().update.0,
                HirType::Unit,
                vec![
                    local_expr(0, HirType::Unit),
                    local_expr(1, HirType::String),
                    incremented(2),
                ],
            )),
            sp(),
        ),
    ];
    assert_eq!(fused(stmts).len(), 2);
}

#[test]
fn test_upsert_inside_a_loop_body_is_fused() {
    // The idiom is written in a loop, which is the only place it costs
    // anything — a pass that only reached top-level statements would be green
    // on every test above and do nothing at all.
    let body = HirBlock::new(counting_pair(), sp());
    let loop_stmt = HirStmt::new(
        HirStmtKind::While(axle_hir::HirWhileStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
            body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let out = fused(vec![loop_stmt]);
    let HirStmtKind::While(w) = &out[0].kind else {
        panic!("the loop must survive its body being rewritten");
    };
    assert_eq!(w.body.stmts.len(), 4);
}
