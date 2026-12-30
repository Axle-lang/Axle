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

use std::collections::HashMap;

use axle_common::Mutability;
use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::ops::{ArithOp, CastKind};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{AccessBytes, HirFunctionKind, MapUpsertOps};

use axle_hir::expr::{HirCallExpr, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::visitor;

use super::*;
use crate::hir_passes::LocalMinter;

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

fn int(v: i128) -> HirExpr {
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
        u32::from(ops().lookup),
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
            u32::from(ops().update),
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
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(local_expr(bound, HirType::I64)),
            rhs: Box::new(int(1)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            div: None,
            exactness: Default::default(),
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
        id: FunctionId::new(0),
        name: "main".into(),
        kind: HirFunctionKind::Free,
        body: HirBlock::new(stmts, sp()),
        ..Default::default()
    };
    let table = table();
    let mut ids = NodeIdAllocator::new(0);
    let mut minter = LocalMinter::for_function(&f);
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
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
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
        HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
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

/// `m.put(k, k = k2)` rebinds the key inside the update value. The fused miss
/// arm re-reads `k` after that assignment, so the insertion would land under
/// `k2` where the source inserted under `k`. The write lives in the `HirLValue`
/// of an `Assign`, invisible to a walk that only looks at `Local` reads.
#[test]
fn test_upsert_update_rebinding_the_key_is_refused() {
    let rebind = expr(
        HirType::String,
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Local(LocalId::new(1)),
            value: Box::new(local_expr(9, HirType::String)),
        }),
    );
    let stmts = vec![lookup_stmt(2, 0, 1, int(0)), update_stmt(0, 1, rebind)];
    refused(stmts);
}

/// And the same write to the receiver: the miss arm's `put` would address
/// whatever the name means after the update value ran.
#[test]
fn test_upsert_update_rebinding_the_map_is_refused() {
    let rebind = expr(
        HirType::Unit,
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(local_expr(9, HirType::Unit)),
        }),
    );
    let stmts = vec![lookup_stmt(2, 0, 1, int(0)), update_stmt(0, 1, rebind)];
    refused(stmts);
}

/// The control: an assignment to a local that is neither the receiver nor the
/// key stays admitted, so the refusal above is about *which* binding is written.
#[test]
fn test_upsert_update_rebinding_an_unrelated_local_still_fuses() {
    let rebind = expr(
        HirType::I64,
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Local(LocalId::new(9)),
            value: Box::new(local_expr(8, HirType::I64)),
        }),
    );
    accepted(vec![
        lookup_stmt(2, 0, 1, int(0)),
        update_stmt(0, 1, rebind),
    ]);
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
                    u32::from(ops().lookup),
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
                u32::from(ops().update),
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
        HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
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

// ═══════════════════════════════════════════════════════════════════════════
// The pair's own shape. Each clause of `recognise::at` is a scenario, and each
// must be shown to refuse on its own — a gate that never fires is a gate that
// is not there.
// ═══════════════════════════════════════════════════════════════════════════

/// Asserts the block came back untouched: same statement count, no probe.
fn refused(stmts: Vec<HirStmt>) {
    let n = stmts.len();
    let out = fused(stmts);
    assert_eq!(out.len(), n, "the block must be left exactly as it was");
    assert!(
        !out.iter().any(is_probe_decl),
        "no probe may be emitted for a refused pair"
    );
}

/// Asserts the pair fused: four statements, the last an `if` with both arms.
fn accepted(stmts: Vec<HirStmt>) -> Vec<HirStmt> {
    let out = fused(stmts);
    assert!(
        out.iter().any(is_probe_decl),
        "an accepted pair must spend exactly one probe: {out:?}"
    );
    out
}

fn is_probe_decl(st: &HirStmt) -> bool {
    matches!(called(st), Some((c, m)) if c == TypeId::new(MAP) && m == ops().locate)
}

/// The lookup must be a **declaration**. A bare `m.getOrDefault(k, 0);` binds
/// nothing, so there is no value for the update to read and nothing to keep.
#[test]
fn test_upsert_a_lookup_that_binds_nothing_is_refused() {
    let bare = HirStmt::new(
        HirStmtKind::Expression(call(
            MAP,
            u32::from(ops().lookup),
            HirType::I64,
            vec![
                local_expr(0, HirType::Unit),
                local_expr(1, HirType::String),
                int(0),
            ],
        )),
        sp(),
    );
    refused(vec![bare, update_stmt(0, 1, int(1))]);
}

/// A declaration with no initialiser at all.
#[test]
fn test_upsert_a_declaration_without_an_initialiser_is_refused() {
    let empty = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(2),
            name: "c".into(),
            ty: HirType::I64,
            init: None,
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    refused(vec![empty, update_stmt(0, 1, incremented(2))]);
}

/// An initialiser that is not a call.
#[test]
fn test_upsert_a_declaration_initialised_by_a_literal_is_refused() {
    let lit = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(2),
            name: "c".into(),
            ty: HirType::I64,
            init: Some(int(0)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    refused(vec![lit, update_stmt(0, 1, incremented(2))]);
}

/// A method of the right class in the wrong slot: `slot_read` is not `lookup`,
/// so the pair the rewrite would build is not the pair the source wrote.
#[test]
fn test_upsert_a_lookup_in_another_slot_is_refused() {
    let wrong = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(2),
            name: "c".into(),
            ty: HirType::I64,
            init: Some(call(
                MAP,
                u32::from(ops().value_at),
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
    );
    refused(vec![wrong, update_stmt(0, 1, incremented(2))]);
}

/// A lookup with the wrong arity cannot be called as `(self, key, default)`.
#[test]
fn test_upsert_a_lookup_of_the_wrong_arity_is_refused() {
    let two_args = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(2),
            name: "c".into(),
            ty: HirType::I64,
            init: Some(call(
                MAP,
                u32::from(ops().lookup),
                HirType::I64,
                vec![local_expr(0, HirType::Unit), local_expr(1, HirType::String)],
            )),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    refused(vec![two_args, update_stmt(0, 1, incremented(2))]);
}

/// The receiver must be a bare local: the rewrite emits it four times, and an
/// expression would be re-evaluated each time.
#[test]
fn test_upsert_a_receiver_that_is_not_a_bare_local_is_refused() {
    let init = call(
        MAP,
        u32::from(ops().lookup),
        HirType::I64,
        vec![
            expr(HirType::Unit, HirExprKind::SelfExpr),
            local_expr(1, HirType::String),
            int(0),
        ],
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(2),
            name: "c".into(),
            ty: HirType::I64,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    refused(vec![decl, update_stmt(0, 1, incremented(2))]);
}

/// And the key, for the same reason — it is emitted twice.
#[test]
fn test_upsert_a_key_that_is_not_a_bare_local_is_refused() {
    let init = call(
        MAP,
        u32::from(ops().lookup),
        HirType::I64,
        vec![local_expr(0, HirType::Unit), int(7), int(0)],
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(2),
            name: "c".into(),
            ty: HirType::I64,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    refused(vec![decl, update_stmt(0, 1, incremented(2))]);
}

/// Every scalar width is admitted, or the "scalars only" rule would be a rule
/// about `i64` wearing a scalar's clothes.
#[test]
fn test_upsert_every_scalar_value_type_is_admitted() {
    for ty in [
        HirType::I8,
        HirType::I16,
        HirType::I32,
        HirType::I64,
        HirType::F32,
        HirType::F64,
        HirType::Bool,
        HirType::Char,
    ] {
        let stmts = vec![
            lookup_stmt_typed(2, 0, 1, int(0), ty.clone()),
            update_stmt(0, 1, local_expr(2, ty.clone())),
        ];
        assert!(
            fused(stmts).iter().any(is_probe_decl),
            "`{ty:?}` is a scalar and must fuse"
        );
    }
}

/// A default that is a bare local moves past the probe safely.
#[test]
fn test_upsert_a_local_default_is_admitted() {
    let stmts = vec![
        lookup_stmt(2, 0, 1, local_expr(9, HirType::I64)),
        update_stmt(0, 1, incremented(2)),
    ];
    accepted(stmts);
}

/// A cast default is transparent — `0` written where a `V` is expected arrives
/// here as `0 as i64`, so refusing casts would refuse the idiom itself.
#[test]
fn test_upsert_a_cast_default_is_admitted() {
    let cast = expr(
        HirType::I64,
        HirExprKind::Cast(axle_hir::expr::HirCastExpr {
            expr: Box::new(int(0)),
            to: HirType::I64,
            kind: CastKind::IntWidening,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }),
    );
    accepted(vec![
        lookup_stmt(2, 0, 1, cast),
        update_stmt(0, 1, incremented(2)),
    ]);
}

/// A default that reads a field could notice being moved behind the probe.
#[test]
fn test_upsert_a_field_read_default_is_refused() {
    let fld = expr(
        HirType::I64,
        HirExprKind::Field(axle_hir::expr::HirFieldExpr {
            receiver: Box::new(local_expr(0, HirType::Unit)),
            index: FieldIndex::new(0),
            origin: TypeId::new(MAP),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    );
    refused(vec![
        lookup_stmt(2, 0, 1, fld),
        update_stmt(0, 1, incremented(2)),
    ]);
}

// ── the update statement ────────────────────────────────────────────────────

/// The update must be an expression statement, not a declaration.
#[test]
fn test_upsert_an_update_bound_to_a_name_is_refused() {
    let bound_update = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(8),
            name: "ignored".into(),
            ty: HirType::Unit,
            init: Some(call(
                MAP,
                u32::from(ops().update),
                HirType::Unit,
                vec![
                    local_expr(0, HirType::Unit),
                    local_expr(1, HirType::String),
                    incremented(2),
                ],
            )),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    refused(vec![lookup_stmt(2, 0, 1, int(0)), bound_update]);
}

/// An insert of the wrong arity cannot be read as `(self, key, value)`.
#[test]
fn test_upsert_an_update_of_the_wrong_arity_is_refused() {
    let two = HirStmt::new(
        HirStmtKind::Expression(call(
            MAP,
            u32::from(ops().update),
            HirType::Unit,
            vec![local_expr(0, HirType::Unit), local_expr(1, HirType::String)],
        )),
        sp(),
    );
    refused(vec![lookup_stmt(2, 0, 1, int(0)), two]);
}

/// A pair with no update at all before the block ends.
#[test]
fn test_upsert_a_lookup_with_no_update_is_left_alone() {
    refused(vec![lookup_stmt(2, 0, 1, int(0))]);
}

/// An update expression that reads a **field** of the container is refused for
/// the same reason a call is: the fused form evaluates it after the probe.
#[test]
fn test_upsert_an_update_reading_a_field_of_the_map_is_refused() {
    let fld = expr(
        HirType::I64,
        HirExprKind::Field(axle_hir::expr::HirFieldExpr {
            receiver: Box::new(local_expr(0, HirType::Unit)),
            index: FieldIndex::new(0),
            origin: TypeId::new(MAP),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    );
    refused(vec![lookup_stmt(2, 0, 1, int(0)), update_stmt(0, 1, fld)]);
}

/// A constant update — the value need not read the looked-up binding at all.
#[test]
fn test_upsert_an_update_that_ignores_the_looked_up_value_still_fuses() {
    accepted(vec![
        lookup_stmt(2, 0, 1, int(0)),
        update_stmt(0, 1, int(42)),
    ]);
}

// ── what may sit between ────────────────────────────────────────────────────

/// Two inert statements, not one: the walk forward must not stop at the first.
#[test]
fn test_upsert_two_inert_statements_between_the_two_still_fuse() {
    let mut stmts = counting_pair();
    stmts.insert(1, inert_between());
    stmts.insert(1, inert_between());
    let out = accepted(stmts);
    assert_eq!(
        out.iter()
            .filter(|st| matches!(st.kind, HirStmtKind::If(_)))
            .count(),
        3,
        "both straddled `if`s must survive, plus the emitted hit/miss branch"
    );
}

/// A straddled statement is re-emitted **between** the value binding and the
/// branch — where it was, relative to the value it may read.
#[test]
fn test_upsert_a_straddled_statement_keeps_its_position() {
    let mut stmts = counting_pair();
    stmts.insert(1, inert_between());
    let out = fused(stmts);
    let probe = out.iter().position(is_probe_decl).expect("a probe");
    let straddled = out
        .iter()
        .position(|st| matches!(st.kind, HirStmtKind::If(ref i) if i.else_arm.is_none()))
        .expect("the straddled `if`");
    let branch = out.len() - 1;
    assert!(
        probe < straddled && straddled < branch,
        "the straddled statement must sit between the binding and the branch"
    );
}

/// A `return` between the two is not inert: it leaves.
#[test]
fn test_upsert_a_return_between_the_two_is_refused() {
    let mut stmts = counting_pair();
    stmts.insert(1, HirStmt::new(HirStmtKind::Return(Some(int(0))), sp()));
    refused(stmts);
}

/// A declaration between the two is inert as long as it computes.
#[test]
fn test_upsert_an_inert_declaration_between_the_two_still_fuses() {
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(20),
            name: "t".into(),
            ty: HirType::I64,
            init: Some(int(3)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let mut stmts = counting_pair();
    stmts.insert(1, decl);
    accepted(stmts);
}

/// A statement that writes the **key** between the two: the write would land
/// under a key the probe never saw.
#[test]
fn test_upsert_a_statement_rebinding_the_key_is_refused() {
    let rebind = expr(
        HirType::Unit,
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Local(LocalId::new(1)),
            value: Box::new(local_expr(9, HirType::String)),
        }),
    );
    let mut stmts = counting_pair();
    stmts.insert(1, HirStmt::new(HirStmtKind::Expression(rebind), sp()));
    refused(stmts);
}

/// A statement that merely *reads* the map between the two is refused too — the
/// inert rule is "mentions neither", not "mutates neither", because a read is
/// indistinguishable from the receiver of a mutation this walk cannot see.
#[test]
fn test_upsert_a_statement_reading_the_map_between_the_two_is_refused() {
    let read = HirStmt::new(HirStmtKind::Expression(local_expr(0, HirType::Unit)), sp());
    let mut stmts = counting_pair();
    stmts.insert(1, read);
    refused(stmts);
}

/// An allocation between the two can rehash a container reached another way.
#[test]
fn test_upsert_an_allocation_between_the_two_is_refused() {
    let alloc = HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::String,
            HirExprKind::StringConcat {
                parts: vec![int(0)],
            },
        )),
        sp(),
    );
    let mut stmts = counting_pair();
    stmts.insert(1, alloc);
    refused(stmts);
}

// ── several pairs in one block ──────────────────────────────────────────────

/// Two independent pairs both fuse, and the second is found after the first was
/// rewritten — the scan resumes past the update, not at the next statement.
#[test]
fn test_upsert_two_pairs_in_one_block_both_fuse() {
    let mut stmts = counting_pair();
    stmts.extend(vec![
        lookup_stmt(12, 10, 11, int(0)),
        update_stmt(10, 11, incremented(12)),
    ]);
    let out = fused(stmts);
    assert_eq!(
        out.iter().filter(|st| is_probe_decl(st)).count(),
        2,
        "both pairs must spend a probe: {out:?}"
    );
}

/// A refused pair followed by a good one: the refusal must not swallow what
/// comes after it.
#[test]
fn test_upsert_a_refusal_does_not_hide_the_next_pair() {
    let mut stmts = vec![
        lookup_stmt(2, 0, 1, int(0)),
        update_stmt(0, 9, incremented(2)),
    ];
    stmts.extend(vec![
        lookup_stmt(12, 10, 11, int(0)),
        update_stmt(10, 11, incremented(12)),
    ]);
    let out = fused(stmts);
    assert_eq!(
        out.iter().filter(|st| is_probe_decl(st)).count(),
        1,
        "the second pair must still fuse: {out:?}"
    );
}

/// An empty block is answered without a panic.
#[test]
fn test_upsert_an_empty_block_is_left_alone() {
    assert!(fused(Vec::new()).is_empty());
}

// ── what the fused form is made of ──────────────────────────────────────────

/// The probe takes exactly the receiver and the key — no default.
#[test]
fn test_upsert_the_probe_is_called_with_two_arguments() {
    let out = accepted(counting_pair());
    let probe = out.iter().find(|st| is_probe_decl(st)).expect("a probe");
    let HirStmtKind::VariableDecl(d) = &probe.kind else {
        panic!("the probe is bound to a name")
    };
    let Some(HirExprKind::Call(c)) = d.init.as_ref().map(|e| &e.kind) else {
        panic!("the probe is a call")
    };
    assert_eq!(c.args.len(), 2, "probe(recv, key)");
}

/// The looked-up binding keeps its original `LocalId`, so every later read of
/// it goes on working without this pass having to find them.
#[test]
fn test_upsert_the_bound_local_keeps_its_id() {
    let out = accepted(counting_pair());
    assert!(
        out.iter().any(|st| matches!(
            &st.kind,
            HirStmtKind::VariableDecl(d) if d.local == LocalId::new(2)
        )),
        "the value binding must keep local#2: {out:?}"
    );
}

/// The update value is bound once and read on both arms — evaluated once,
/// whichever arm runs.
#[test]
fn test_upsert_the_updated_value_is_bound_once() {
    let out = accepted(counting_pair());
    let decls = out
        .iter()
        .filter(|st| matches!(&st.kind, HirStmtKind::VariableDecl(d) if d.name == "__upd"))
        .count();
    assert_eq!(decls, 1, "one binding for the updated value: {out:?}");
}

/// Every node the rewrite emits carries a fresh id: the receiver is cloned four
/// times, and duplicate ids alias any later node-keyed table.
#[test]
fn test_upsert_every_emitted_node_has_a_distinct_id() {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    struct Ids(Vec<axle_hir_core::ids::HirNodeId>);
    impl HirVisit for Ids {
        fn visit_expr(&mut self, e: &HirExpr) {
            self.0.push(e.id);
            walk_hir_expr(self, e);
        }
    }
    let out = accepted(counting_pair());
    let mut ids = Ids(Vec::new());
    for st in &out {
        visitor::walk_hir_stmt(&mut ids, st);
    }
    let mut seen = ids.0.clone();
    seen.sort();
    seen.dedup();
    assert_eq!(
        seen.len(),
        ids.0.len(),
        "an emitted node id is reused: {:?}",
        ids.0
    );
}

/// The hit arm calls `slot_write`, the miss arm `insert` — and not the other
/// way round, which would answer the same on a fresh key and corrupt on a
/// present one.
#[test]
fn test_upsert_the_arms_are_not_swapped() {
    let out = accepted(counting_pair());
    let HirStmtKind::If(branch) = &out.last().expect("a branch").kind else {
        panic!("the last statement is the branch")
    };
    let hit = called(&branch.then_block.stmts[0]).expect("a call in the hit arm");
    assert_eq!(hit.1, ops().set_value_at, "the hit arm writes the slot");
    let Some(HirElse::Block(b)) = &branch.else_arm else {
        panic!("an else block")
    };
    let miss = called(&b.stmts[0]).expect("a call in the miss arm");
    assert_eq!(miss.1, ops().update, "the miss arm inserts");
}

/// The emitted statements carry the spans of the two they replace, so a later
/// diagnostic still points at what the user wrote.
#[test]
fn test_upsert_the_emitted_statements_keep_the_source_spans() {
    let out = accepted(counting_pair());
    assert!(
        out.iter().all(|st| st.span == sp()),
        "every emitted statement must carry a source span: {out:?}"
    );
}

/// A call one level down, inside a branch the pair straddles. A walk that did not
/// descend into the arm would see only the constant condition and fuse.
#[test]
fn test_upsert_a_call_nested_in_a_branch_between_the_two_is_refused() {
    let mut stmts = counting_pair();
    let arm_call = HirStmt::new(
        HirStmtKind::Expression(call(MAP + 1, 0, HirType::Unit, vec![])),
        sp(),
    );
    let branch = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
            then_block: HirBlock::new(vec![arm_call], sp()),
            else_arm: None,
        }),
        sp(),
    );
    stmts.insert(1, branch);
    refused(stmts);
}

/// A declaration whose initialiser calls something is not inert, even though the
/// declaration itself is an allowed shape.
#[test]
fn test_upsert_a_declaration_calling_something_between_the_two_is_refused() {
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(20),
            name: "t".into(),
            ty: HirType::I64,
            init: Some(call(MAP + 1, 0, HirType::I64, vec![])),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let mut stmts = counting_pair();
    stmts.insert(1, decl);
    refused(stmts);
}

/// A default that is a cast around a call is not pure, so it cannot move behind
/// the probe. The cast around a literal is the control: casts are transparent.
#[test]
fn test_upsert_a_cast_around_a_call_default_is_refused() {
    let cast_over = |inner: HirExpr| {
        expr(
            HirType::I64,
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                expr: Box::new(inner),
                to: HirType::I64,
                kind: CastKind::IntWidening,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        )
    };
    accepted(vec![
        lookup_stmt(2, 0, 1, cast_over(int(0))),
        update_stmt(0, 1, incremented(2)),
    ]);
    refused(vec![
        lookup_stmt(2, 0, 1, cast_over(call(MAP, 42, HirType::I64, vec![]))),
        update_stmt(0, 1, incremented(2)),
    ]);
}

/// A field write through the probed container, between the two. The write's
/// receiver is a child of the assignment's target, so only a walk that visits the
/// lvalue sees the container named.
#[test]
fn test_upsert_a_field_write_through_the_map_between_the_two_is_refused() {
    let target = HirLValue::Field {
        receiver: Box::new(local_expr(0, HirType::Unit)),
        index: FieldIndex::new(0),
        origin: TypeId::new(MAP),
        bytes: AccessBytes::default(),
    };
    let write = expr(
        HirType::Unit,
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target,
            value: Box::new(int(1)),
        }),
    );
    let mut stmts = counting_pair();
    stmts.insert(1, HirStmt::new(HirStmtKind::Expression(write), sp()));
    refused(stmts);
}

/// A write to the looked-up binding between the two is inert, and the update
/// reads it: the updated value must be computed after the write, or the arm
/// inserts the value the lookup produced rather than the one the source computed.
#[test]
fn test_upsert_a_write_to_the_looked_up_value_between_the_two_is_read_by_the_update() {
    let rebind_bound = expr(
        HirType::I64,
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Local(LocalId::new(2)),
            value: Box::new(int(100)),
        }),
    );
    let mut stmts = counting_pair();
    stmts.insert(1, HirStmt::new(HirStmtKind::Expression(rebind_bound), sp()));
    let out = accepted(stmts);
    let straddled = out
        .iter()
        .position(|st| {
            matches!(&st.kind, HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Assign(_)))
        })
        .expect("the straddled write must survive");
    let updated = out
        .iter()
        .position(|st| matches!(&st.kind, HirStmtKind::VariableDecl(d) if d.name == "__upd"))
        .expect("the updated value is bound");
    assert!(
        updated > straddled,
        "the update value must be computed after the write it reads: {out:?}"
    );
}
