//! End-to-end guards for the whole pass: a body in, the cleanup statements
//! it must and must not carry out.
//!
//! These run [`driver::run`] (or the block walk under it) over
//! hand-built HIR, so what they lock is the *pass*, not one module's reading
//! of it. Counting rules that keep them honest:
//!
//! * a release is counted **per backing**, never as a total — one free is what
//!   a leak and a correct single release look like from a tally, so an
//!   assertion on a total certifies neither;
//! * a hand-built body only proves agreement with this file's model of sema,
//!   so a shape that matters end to end is paired with a sample under
//!   `tests/samples/`.

use std::collections::HashMap;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{CleanupSetId, FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::ops::UnaryOp;
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    AccessBytes, AllocEscape, ArrayElementCleanup, HirAllocStrategy, MachineForm,
};

use axle_hir::expr::{
    HirAllocation, HirAssignExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirMatch,
    HirMatchArm, UnwindCleanups,
};
use axle_hir::pattern::HirPattern;
use axle_hir::program::{HirEnumVariant, HirFunction, HirLocal, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_ownership::decide::Refusal;

use super::driver::run;
use super::unwind::unwind_stamp::stamp_node_unwind_cleanups;
use crate::error::SemanticError;

fn sp() -> Span {
    Span::new(0, 1)
}

fn array_dyn_ty() -> HirType {
    HirType::Array {
        size: ArraySize::Dynamic,
        elem: Box::new(HirType::I32),
    }
}

fn array_local(id: u32) -> HirLocal {
    HirLocal {
        id: LocalId::new(id),
        name: format!("a{id}"),
        ty: array_dyn_ty(),
        span: sp(),
        ..Default::default()
    }
}

/// A tail-**result** re-aliasing assign `{ let a = A; let b = B; a = b }`
/// frees **each** buffer exactly once — `A` at the store that displaces
/// it, `B` once at scope exit through the name that ends up holding it.
///
/// The count is per buffer and not a total, and that distinction is the
/// whole point of this test. A total of one reads as "the shared buffer is
/// not freed twice" and is equally "`A` is never freed at all": one free
/// is what a leak and a correct single release look like from a tally, so
/// an assertion on the total certifies neither. A guard written that way
/// keeps a restriction in place — `flow_extra_sites` declining every
/// non-struct local whose stores are not all fresh — and locks in the leak
/// it was meant to prevent.
///
/// The emitted order: the reclaim lands in the statement
/// list, before `finalize_block_tail` hoists the result, so the free of
/// `A` precedes the store that overwrites it. The escaping half is
/// unchanged — `value_then_releases` still skips the binding the result
/// reads (`ExitRetention::locals_kept_by`), which is what keeps `B` from
/// being released under a caller.
#[test]
fn test_free_array_reassign_as_block_result_frees_each_buffer_once() {
    let (a, b) = (LocalId::new(0), LocalId::new(1));
    let assign = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        array_dyn_ty(),
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(a),
            value: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                array_dyn_ty(),
                HirExprKind::Local(b),
            )),
        }),
    );
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::with_result(vec![seed_array(0), seed_array(1)], assign, sp()),
        locals: vec![array_local(0), array_local(1)],
        span: sp(),
        ..Default::default()
    };
    let mut prog = HirProgram::new();
    prog.push_function(f);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    let freed = freed_pointers(&prog.functions[0].body);
    assert_eq!(
        freed,
        vec![a, a],
        "each of the two buffers is freed once, and both releases are \
         addressed through `a`: the first before the store that displaces \
         `a`'s own buffer, the second at scope exit on the buffer `a` then \
         holds. `b` is not released here — the result reads it, so \
         `value_then_releases` skips it."
    );
    assert_eq!(count_free_arrays(&prog.functions[0].body), 2);
    let _ = b;
}

fn shared_ty() -> HirType {
    HirType::HeapShared(Box::new(HirType::I32))
}

/// `fn f() : Shared<i32> { let s : Shared<i32> = SharedAlloc; s }`
/// — the trailing `s` is the implicit return, so `s`'s ownership
/// flows out to the caller. Codegen must NOT decrement its refcount
/// at scope exit: the value the caller receives would then carry a
/// count one too low, freeing it under the caller (use-after-free).
fn function_yielding_owned_local() -> HirFunction {
    let s = LocalId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        shared_ty(),
        HirExprKind::SharedAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: s,
            name: "s".into(),
            ty: shared_ty(),
            init: Some(alloc),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let tail = HirExpr::new(HirNodeId::new(0), sp(), shared_ty(), HirExprKind::Local(s));
    HirFunction {
        name: "f".into(),
        return_type: shared_ty(),
        body: HirBlock::with_result(vec![decl], tail, sp()),
        locals: vec![HirLocal {
            id: s,
            name: "s".into(),
            ty: shared_ty(),
            span: sp(),
            ..Default::default()
        }],
        span: sp(),
        ..Default::default()
    }
}

/// Count the `RefcountDec` statements emitted in `block` (the shape
/// `mk_dec_stmt` produces for a `Shared<T>` binding at scope exit).
fn count_refcount_decs(block: &HirBlock) -> usize {
    block
        .stmts
        .iter()
        .filter(|s| match &s.kind {
            HirStmtKind::Expression(e) => {
                matches!(e.kind, HirExprKind::RefcountDec { .. })
            }
            _ => false,
        })
        .count()
}

/// A block whose tail result *is* an owned local must transfer that
/// binding to the caller, not free it under the hoisted temp.
#[test]
fn test_block_yielding_owned_local_emits_no_dec() {
    let mut prog = HirProgram::new();
    prog.push_function(function_yielding_owned_local());
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_refcount_decs(&prog.functions[0].body),
        0,
        "the returned owned local must not be decremented at scope exit"
    );
}

/// Count `RefcountDec` expressions anywhere in `block`, descending into
/// value-position `Block` expressions (where a flattened arm body's dec
/// lands).
fn count_decs_deep(block: &HirBlock) -> usize {
    fn in_expr(e: &HirExpr) -> usize {
        match &e.kind {
            HirExprKind::RefcountDec { .. } => 1,
            HirExprKind::Block(b) => count_decs_deep(b),
            _ => 0,
        }
    }
    let stmt_decs: usize = block
        .stmts
        .iter()
        .map(|s| match &s.kind {
            HirStmtKind::Expression(e) => in_expr(e),
            HirStmtKind::VariableDecl(d) => d.init.as_ref().map_or(0, in_expr),
            _ => 0,
        })
        .sum();
    stmt_decs + block.result.as_ref().map_or(0, |r| in_expr(r))
}

/// A `Shared` binding declared inside a value-position block — the shape a
/// `match` arm body `=> { let s = …; s.n }` lowers to — must be
/// decremented exactly once. The rewriter must descend into the block and
/// clean the inner `s`, which is otherwise invisible to `drop_insertion`
/// (a silent leak).
#[test]
fn test_value_block_owning_binding_gets_one_dec() {
    use axle_hir::expr::HirFieldExpr;
    let s = LocalId::new(0);
    let n = LocalId::new(1);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        shared_ty(),
        HirExprKind::SharedAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    );
    let inner_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: s,
            name: "s".into(),
            ty: shared_ty(),
            init: Some(alloc),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let field = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I32,
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                shared_ty(),
                HirExprKind::Local(s),
            )),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    );
    let value_block = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I32,
        HirExprKind::Block(Box::new(HirBlock::with_result(
            vec![inner_decl],
            field,
            sp(),
        ))),
    );
    let n_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: n,
            name: "n".into(),
            ty: HirType::I32,
            init: Some(value_block),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );

    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![n_decl], sp()),
        locals: vec![
            HirLocal {
                id: s,
                name: "s".into(),
                ty: shared_ty(),
                span: sp(),
                ..Default::default()
            },
            HirLocal {
                id: n,
                name: "n".into(),
                ty: HirType::I32,
                span: sp(),
                ..Default::default()
            },
        ],
        span: sp(),
        ..Default::default()
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_decs_deep(&prog.functions[0].body),
        1,
        "the owning binding inside the value-block must be decremented once"
    );
}

fn dyn_array_ty() -> HirType {
    HirType::Array {
        size: ArraySize::Dynamic,
        elem: Box::new(HirType::I32),
    }
}

fn dyn_array_decl(local_id: u32, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(local_id),
            name: format!("a{local_id}"),
            ty: dyn_array_ty(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

fn dyn_array_local_expr(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        dyn_array_ty(),
        HirExprKind::Local(LocalId::new(id)),
    )
}

fn dyn_array_hir_local(id: u32) -> HirLocal {
    HirLocal {
        id: LocalId::new(id),
        name: format!("a{id}"),
        ty: dyn_array_ty(),
        span: sp(),
        ..Default::default()
    }
}

/// `let a<id> = [..];` — a local holding a buffer this body obtained, so
/// the aliases the tests below declare have a backing with a stated
/// origin to collapse onto. A local read from nowhere has none, and the
/// ledger grants it no release.
fn seed_array(id: u32) -> HirStmt {
    dyn_array_decl(
        id,
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            dyn_array_ty(),
            HirExprKind::ArrayInit(Vec::new()),
        ),
    )
}

/// Which local each `FreeArray` in `block` releases, in emission order.
///
/// The companion to `count_free_arrays`, and the one to reach for when the
/// question is whether a *buffer* is freed twice. A tally cannot tell two
/// buffers freed once each from one buffer freed twice, and reading it as
/// if it could is how a leak got pinned as a safety property.
fn freed_pointers(block: &HirBlock) -> Vec<LocalId> {
    block
        .stmts
        .iter()
        .filter_map(|s| match &s.kind {
            HirStmtKind::FreeArray { ptr, .. } => match &ptr.kind {
                HirExprKind::Local(id) => Some(*id),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn count_free_arrays(block: &HirBlock) -> usize {
    block
        .stmts
        .iter()
        .filter(|s| matches!(s.kind, HirStmtKind::FreeArray { .. }))
        .count()
}

/// A dynamic `T[]` buffer (`FreeArray` path) aliased at the
/// declaration (`let b = a`) must be freed exactly once: `b`'s init is
/// a bare `Local`, so `peel_to_local` recognises it as an alias of the
/// already-owned `a` and registers no second `FreeArray`. A path that
/// consulted only `OriginMap` (blind to array buffers) would register
/// both → double-free.
#[test]
fn test_free_array_declaration_alias_freed_once() {
    // `a` is declared from a seeded local (id 9) and `b` from `a`: three
    // names, one buffer this body obtained.
    let a_decl = dyn_array_decl(0, dyn_array_local_expr(9));
    let b_decl = dyn_array_decl(1, dyn_array_local_expr(0));
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![seed_array(9), a_decl, b_decl], sp()),
        locals: vec![
            dyn_array_hir_local(0),
            dyn_array_hir_local(1),
            dyn_array_hir_local(9),
        ],
        span: sp(),
        ..Default::default()
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_free_arrays(&prog.functions[0].body),
        1,
        "a declaration-aliased T[] buffer must be freed exactly once"
    );
}

/// The same aliasing declaration written `let b = *&a`. The two extra
/// wrappers name the identical place, which
/// [`axle_hir::expr::HirExpr::peel_transparent`] looks through. Read without it,
/// `b` is a fresh owner and the one buffer gets a second `FreeArray` — a
/// double free.
#[test]
fn test_free_array_declaration_alias_through_deref_of_addr_of_freed_once() {
    let a_decl = dyn_array_decl(0, dyn_array_local_expr(9));
    let addr_of = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        dyn_array_ty(),
        HirExprKind::AddrOf(Box::new(dyn_array_local_expr(0))),
    );
    let deref = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        dyn_array_ty(),
        HirExprKind::Deref(Box::new(addr_of)),
    );
    let b_decl = dyn_array_decl(1, deref);
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![seed_array(9), a_decl, b_decl], sp()),
        locals: vec![
            dyn_array_hir_local(0),
            dyn_array_hir_local(1),
            dyn_array_hir_local(9),
        ],
        span: sp(),
        ..Default::default()
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_free_arrays(&prog.functions[0].body),
        1,
        "`var b = *&a` names one buffer and must free it exactly once"
    );
}

/// Two distinct dynamic `T[]` buffers each get their own `FreeArray`
/// (the alias collapse must not over-merge unrelated buffers).
#[test]
fn test_free_array_distinct_buffers_each_freed() {
    let a_decl = dyn_array_decl(0, dyn_array_local_expr(8));
    let b_decl = dyn_array_decl(1, dyn_array_local_expr(9));
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![seed_array(8), seed_array(9), a_decl, b_decl], sp()),
        locals: vec![
            dyn_array_hir_local(0),
            dyn_array_hir_local(1),
            dyn_array_hir_local(8),
            dyn_array_hir_local(9),
        ],
        span: sp(),
        ..Default::default()
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_free_arrays(&prog.functions[0].body),
        2,
        "two distinct T[] buffers must each be freed once"
    );
}

fn weak_ty() -> HirType {
    HirType::HeapWeak(Box::new(HirType::I32))
}

fn weak_decl(local_id: u32, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(local_id),
            name: format!("w{local_id}"),
            ty: weak_ty(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

fn weak_local_expr(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        weak_ty(),
        HirExprKind::Local(LocalId::new(id)),
    )
}

fn weak_hir_local(id: u32) -> HirLocal {
    HirLocal {
        id: LocalId::new(id),
        name: format!("w{id}"),
        ty: weak_ty(),
        span: sp(),
        ..Default::default()
    }
}

/// `let w<id> = downgrade(s);` — a weak reference this body minted.
fn seed_weak(id: u32) -> HirStmt {
    let shared = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        shared_ty(),
        HirExprKind::Local(LocalId::new(100)),
    );
    weak_decl(
        id,
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            weak_ty(),
            HirExprKind::Downgrade(Box::new(shared)),
        ),
    )
}

fn count_weak_decs(block: &HirBlock) -> usize {
    block
        .stmts
        .iter()
        .filter(|s| match &s.kind {
            HirStmtKind::Expression(e) => matches!(e.kind, HirExprKind::WeakDec(_)),
            _ => false,
        })
        .count()
}

/// `let w2 = w1;` between two `Weak<T>` locals must emit exactly one
/// `WeakDec` — a weak reference has no `WeakInc` to balance an alias,
/// so a per-alias dec would decrement the weak count `downgrade`
/// raised only once, underflowing it (release: wrap-to-`u32::MAX`
/// leak; debug: runtime tripwire abort). The weak slot is collapsed
/// like an array buffer. Guards the weak-alias double-decrement.
#[test]
fn test_weak_declaration_alias_decremented_once() {
    // `w0` is declared from a seeded weak (id 9); `w1` aliases `w0`.
    let w0_decl = weak_decl(0, weak_local_expr(9));
    let w1_decl = weak_decl(1, weak_local_expr(0));
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![seed_weak(9), w0_decl, w1_decl], sp()),
        locals: vec![weak_hir_local(0), weak_hir_local(1), weak_hir_local(9)],
        span: sp(),
        ..Default::default()
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_weak_decs(&prog.functions[0].body),
        1,
        "a declaration-aliased Weak slot must be decremented exactly once"
    );
}

/// Two distinct `Weak<T>` slots each get their own `WeakDec` (the weak
/// collapse must not over-merge unrelated slots).
#[test]
fn test_weak_distinct_slots_each_decremented() {
    let w0_decl = weak_decl(0, weak_local_expr(8));
    let w1_decl = weak_decl(1, weak_local_expr(9));
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![seed_weak(8), seed_weak(9), w0_decl, w1_decl], sp()),
        locals: vec![
            weak_hir_local(0),
            weak_hir_local(1),
            weak_hir_local(8),
            weak_hir_local(9),
        ],
        span: sp(),
        ..Default::default()
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_weak_decs(&prog.functions[0].body),
        2,
        "two distinct Weak slots must each be decremented once"
    );
}

/// Build `-(w<target> = w<src>)` — a reassignment nested inside a larger
/// expression statement, so only the nested-`Assign` walk can reach it. A
/// value-position block is unavailable at the statement level, which is why
/// the wrapper is a unary.
fn nested_weak_reassign(target: u32, src: u32) -> HirStmt {
    use axle_hir::expr::{HirAssignExpr, HirLValue};
    let assign = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        weak_ty(),
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(target)),
            value: Box::new(weak_local_expr(src)),
        }),
    );
    HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::Neg,
                operand: Box::new(assign),
            }),
        )),
        sp(),
    )
}

/// A nested reassignment is reached by the walk.
///
/// `w0` and `w1` each name their own weak slot and each hold its dec. The
/// store makes `w0` name `w1`'s, and nothing is left naming the slot `w0`
/// held — abandoned, so its dec cannot be emitted by anyone and the weak
/// count stays raised. A leak, and the side to be wrong on: a dec too many
/// underflows a count `downgrade` raised once (release: wrap to `u32::MAX`;
/// debug: a runtime tripwire).
///
/// The count is what makes this test say something. An assign the nested
/// walk never reached would leave both decs standing, so **2** is the
/// failure this pins and **1** is the walk having seen the store.
#[test]
fn test_weak_nested_reassignment_is_reached_by_the_walk() {
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![seed_weak(0), seed_weak(1), nested_weak_reassign(0, 1)],
            sp(),
        ),
        locals: vec![weak_hir_local(0), weak_hir_local(1)],
        span: sp(),
        ..Default::default()
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_weak_decs(&prog.functions[0].body),
        1,
        "the store was seen: the slot the moved name left has no name to dec it"
    );
}

/// A reassignment does not take an unrelated slot's dec with it.
///
/// `w0` reads slot 8 and `w1` reads slot 9; `w0 = w1` moves *one name*. In
/// machine terms slot 8 is untouched — local 8 still holds its handle — so
/// its dec is still owed, and this is the same program as
/// [`test_weak_distinct_slots_each_decremented`] with one store added. A
/// store cannot remove a dec from a slot it never wrote.
///
/// Merging the two names, which is what a *declaration* calls for, would
/// absorb slot 8's whole backing into slot 9's and supersede slot 8's dec:
/// the weak count it raised would never be lowered.
/// [`test_weak_declaration_alias_decremented_once`] is the other half of the
/// pair, and the two must not answer the same way.
#[test]
fn test_weak_reassignment_leaves_an_unrelated_slot_decremented() {
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![
                seed_weak(8),
                seed_weak(9),
                weak_decl(0, weak_local_expr(8)),
                weak_decl(1, weak_local_expr(9)),
                nested_weak_reassign(0, 1),
            ],
            sp(),
        ),
        locals: vec![
            weak_hir_local(0),
            weak_hir_local(1),
            weak_hir_local(8),
            weak_hir_local(9),
        ],
        span: sp(),
        ..Default::default()
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_weak_decs(&prog.functions[0].body),
        2,
        "each weak slot keeps the dec it is owed; the store moved a name, not a slot"
    );
}

/// A stdlib handle-class type (`HirType::User`); `TypeId(5)` is
/// registered as a handle class with a `close` teardown in the tests
/// below, so a `let` of it collapses aliases onto a single owner.
fn handle_ty() -> HirType {
    HirType::User(TypeId::new(5))
}

fn handle_decl(local_id: u32, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(local_id),
            name: format!("h{local_id}"),
            ty: handle_ty(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

fn handle_local_expr(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        handle_ty(),
        HirExprKind::Local(LocalId::new(id)),
    )
}

fn handle_hir_local(id: u32) -> HirLocal {
    HirLocal {
        id: LocalId::new(id),
        name: format!("h{id}"),
        ty: handle_ty(),
        span: sp(),
        ..Default::default()
    }
}

/// `let h<id> = new Handle(..);` — a registry index the runtime minted
/// for this body, the shape `new Pattern(..)` lowers to.
fn seed_handle(id: u32) -> HirStmt {
    handle_decl(
        id,
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            handle_ty(),
            HirExprKind::HeapAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(5),
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        ),
    )
}

fn count_close_handles(block: &HirBlock) -> usize {
    block
        .stmts
        .iter()
        .filter(|s| matches!(s.kind, HirStmtKind::CloseStdlibHandle { .. }))
        .count()
}

/// Register `TypeId(5)` as a handle class with a `close` teardown so the
/// handle branch of `handle_variable_decl` fires for `handle_ty()` locals.
fn prog_with_handle_class(f: HirFunction) -> HirProgram {
    let mut prog = HirProgram::new();
    prog.add_stdlib_handle_class(TypeId::new(5));
    prog.add_stdlib_handle_teardown(TypeId::new(5), FunctionId::new(0));
    prog.push_function(f);
    prog
}

/// `let h1 = h0;` between two handle-class locals emits exactly one
/// `CloseStdlibHandle` — a handle is a shared scalar `i64` registry
/// index, so a per-alias `close` would release the same slot twice
/// (`handles::release` = `Box::from_raw`, a double-free). `h1`'s init is
/// a bare `Local` read of the already-owned `h0`, so `peel_to_local`
/// recognises the alias and registers no second teardown. Guards the
/// handle-alias double-free (the SIGSEGV family).
#[test]
fn test_handle_declaration_alias_closed_once() {
    // `h0` is declared from a seeded handle (id 9); `h1` aliases `h0`.
    let h0_decl = handle_decl(0, handle_local_expr(9));
    let h1_decl = handle_decl(1, handle_local_expr(0));
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![seed_handle(9), h0_decl, h1_decl], sp()),
        locals: vec![
            handle_hir_local(0),
            handle_hir_local(1),
            handle_hir_local(9),
        ],
        span: sp(),
        ..Default::default()
    };
    let mut prog = prog_with_handle_class(f);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_close_handles(&prog.functions[0].body),
        1,
        "a declaration-aliased handle must be closed exactly once, not once per alias"
    );
}

/// A three-deep chain `let h1 = h0; let h2 = h1;` still collapses to a
/// single `CloseStdlibHandle`: every alias claims the backing slot, so
/// the chain never re-registers a second close however long it grows.
#[test]
fn test_handle_alias_chain_closed_once() {
    let h0_decl = handle_decl(0, handle_local_expr(9));
    let h1_decl = handle_decl(1, handle_local_expr(0));
    let h2_decl = handle_decl(2, handle_local_expr(1));
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![seed_handle(9), h0_decl, h1_decl, h2_decl], sp()),
        locals: vec![
            handle_hir_local(0),
            handle_hir_local(1),
            handle_hir_local(2),
            handle_hir_local(9),
        ],
        span: sp(),
        ..Default::default()
    };
    let mut prog = prog_with_handle_class(f);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_close_handles(&prog.functions[0].body),
        1,
        "an aliasing chain of handle locals must collapse to one close"
    );
}

/// Two distinct handles each get their own `CloseStdlibHandle` — the
/// collapse must not over-merge unrelated registry slots.
#[test]
fn test_handle_distinct_slots_each_closed() {
    let h0_decl = handle_decl(0, handle_local_expr(8));
    let h1_decl = handle_decl(1, handle_local_expr(9));
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![seed_handle(8), seed_handle(9), h0_decl, h1_decl], sp()),
        locals: vec![
            handle_hir_local(0),
            handle_hir_local(1),
            handle_hir_local(8),
            handle_hir_local(9),
        ],
        span: sp(),
        ..Default::default()
    };
    let mut prog = prog_with_handle_class(f);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_close_handles(&prog.functions[0].body),
        2,
        "two distinct handles must each be closed once"
    );
}

/// A handle class with NO registered `close` teardown is never
/// auto-closed (a leak, the memory-safe direction) — no
/// `CloseStdlibHandle` is emitted, so a naive per-local teardown can
/// never double-free it.
#[test]
fn test_handle_without_teardown_is_not_closed() {
    let h0_decl = handle_decl(0, handle_local_expr(9));
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![h0_decl], sp()),
        locals: vec![handle_hir_local(0), handle_hir_local(9)],
        span: sp(),
        ..Default::default()
    };
    // Register the class as a handle class but with NO teardown.
    let mut prog = HirProgram::new();
    prog.add_stdlib_handle_class(TypeId::new(5));
    prog.push_function(f);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert_eq!(
        count_close_handles(&prog.functions[0].body),
        0,
        "a handle class with no close teardown must not be auto-closed"
    );
}

fn box_owned_ty() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
}

/// `fn make() : own T { return new T(); }` — the sole return is a
/// fresh `new T()`, so `run` stamps `returns_fresh_alloc = true`, the
/// signal codegen reads to emit return-position `noalias`.
#[test]
fn test_returns_fresh_alloc_factory_is_stamped_true() {
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        box_owned_ty(),
        HirExprKind::HeapAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "make".into(),
        return_type: box_owned_ty(),
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(alloc)), sp())],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    };
    let mut prog = HirProgram::new();
    prog.push_function(f);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert!(
        *prog.functions[0].returns_fresh_alloc,
        "a factory returning `new T()` must be stamped returns_fresh_alloc"
    );
    // The provenance is what decides the invalidation group: a claim
    // resting on where the returns sit must fall back to `false` when a
    // transformation re-routes them, and only a named rule does that.
    assert_eq!(
        prog.functions[0].returns_fresh_alloc,
        Stamped::new(
            true,
            PassId::DropInsertion,
            Reason::EveryReturnPathFreshAlloc
        ),
        "a proven freshness must name the rule it was proved under"
    );
}

/// `fn id(p : own T) : own T { return p; }` — a move-through return
/// aliases the caller's pointer, so `run` must leave
/// `returns_fresh_alloc = false`: stamping `noalias` there would
/// miscompile.
#[test]
fn test_returns_fresh_alloc_move_through_is_stamped_false() {
    let param_read = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        box_owned_ty(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let f = HirFunction {
        name: "id".into(),
        return_type: box_owned_ty(),
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(param_read)), sp())],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    };
    let mut prog = HirProgram::new();
    prog.push_function(f);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert!(
        !*prog.functions[0].returns_fresh_alloc,
        "a move-through return must not be stamped returns_fresh_alloc"
    );
    assert_eq!(
        prog.functions[0].returns_fresh_alloc,
        Stamped::conservative(false),
        "an unproven freshness reads as the default, under no rule"
    );
}

/// A program holding one call (node 10) and one allocation (node 20), each
/// a throwing site the table can key.
fn program_with_two_throwing_sites() -> HirProgram {
    let call = HirExpr::new(
        HirNodeId::new(10),
        sp(),
        HirType::I32,
        HirExprKind::Call(axle_hir::expr::HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let alloc = HirExpr::new(
        HirNodeId::new(20),
        sp(),
        box_owned_ty(),
        HirExprKind::HeapAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    );
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        body: HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(call), sp()),
                HirStmt::new(HirStmtKind::Expression(alloc), sp()),
            ],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    prog
}

/// A one-statement cleanup list, standing in for a scope-exit release.
fn one_cleanup() -> Vec<HirStmt> {
    vec![HirStmt::new(HirStmtKind::Break, sp())]
}

/// A `Call` node must come out carrying the list the walk's working set holds
/// for it — that equality is what lets a reader consult the node alone. An
/// unwind edge replaying a different list leaks the frame's owned locals.
#[test]
fn test_stamp_node_unwind_cleanups_copies_a_stamp_onto_a_call() {
    let mut prog = program_with_two_throwing_sites();
    let mut stamps: HashMap<HirNodeId, UnwindCleanups> = HashMap::new();
    stamps.insert(
        HirNodeId::new(10),
        UnwindCleanups {
            stmts: one_cleanup(),
            id: CleanupSetId::UNSHAREABLE,
            ..Default::default()
        },
    );
    stamp_node_unwind_cleanups(&mut prog, &stamps);
    let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
        unreachable!("the fixture's first statement is the call");
    };
    let HirExprKind::Call(c) = &e.kind else {
        unreachable!("the fixture's first expression is a call");
    };
    assert_eq!(c.effect.unwind_cleanups().len(), 1);
}

/// A call the walk named nothing for keeps an empty list and allocates no
/// site summary — the shape a frame with no live owned local produces.
#[test]
fn test_stamp_node_unwind_cleanups_leaves_an_unnamed_call_empty() {
    let mut prog = program_with_two_throwing_sites();
    stamp_node_unwind_cleanups(&mut prog, &HashMap::new());
    let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
        unreachable!("the fixture's first statement is the call");
    };
    let HirExprKind::Call(c) = &e.kind else {
        unreachable!("the fixture's first expression is a call");
    };
    assert!(c.effect.unwind_cleanups().is_empty());
    assert!(
        c.effect.site.is_none(),
        "an unstamped call allocates nothing"
    );
}

/// A constructor allocation is a throwing site the walk names, and it carries
/// the same list on the node. A node carrying a shorter list would replay
/// fewer cleanups on the post-ctor unwind edge and leak the frame's owned
/// locals.
#[test]
fn test_stamp_node_unwind_cleanups_reaches_an_allocation_site() {
    let mut prog = program_with_two_throwing_sites();
    let mut stamps: HashMap<HirNodeId, UnwindCleanups> = HashMap::new();
    stamps.insert(
        HirNodeId::new(20),
        UnwindCleanups {
            stmts: one_cleanup(),
            id: CleanupSetId::UNSHAREABLE,
            ..Default::default()
        },
    );
    stamp_node_unwind_cleanups(&mut prog, &stamps);
    let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[1].kind else {
        unreachable!("the fixture's second statement is the allocation");
    };
    let HirExprKind::HeapAlloc(a) = &e.kind else {
        unreachable!("the fixture's second expression is a heap allocation");
    };
    assert_eq!(
        a.unwind.cleanups().len(),
        stamps[&HirNodeId::new(20)].stmts.len(),
        "the allocation node must carry exactly the walk's list"
    );
}

/// An allocation the walk names nothing for stays unstamped, so its unwind
/// edge replays nothing — the conservative direction (a leak on the
/// throwing path, never a second release).
#[test]
fn test_stamp_node_unwind_cleanups_leaves_an_unnamed_allocation_unstamped() {
    let mut prog = program_with_two_throwing_sites();
    stamp_node_unwind_cleanups(&mut prog, &HashMap::new());
    let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[1].kind else {
        unreachable!("the fixture's second statement is the allocation");
    };
    let HirExprKind::HeapAlloc(a) = &e.kind else {
        unreachable!("the fixture's second expression is a heap allocation");
    };
    assert!(a.unwind.is_empty());
}

/// A confined `new T()` local inside a machine gets its scope-exit
/// cleanup.
///
/// The body is the one the promotion always declines — a stack slot dies at
/// every suspend-return — so the local NEVER becomes `StackAlloc`. Reading
/// the surviving shape as "already escaped, some other owner frees it" is
/// therefore a leak here, every time. The stamp is what makes the answer
/// the same in a body the promotion covers and one it does not.
#[test]
fn test_machine_confined_heap_alloc_registers_scope_exit_cleanup() {
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        box_owned_ty(),
        HirExprKind::HeapAlloc(HirAllocation {
            escape: AllocEscape::Confined,
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "r".into(),
            ty: box_owned_ty(),
            init: Some(alloc),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let f = HirFunction {
        name: "f".into(),
        machine: MachineForm::Unlowered,
        return_type: HirType::Unit,
        body: HirBlock::new(vec![decl], sp()),
        locals: vec![HirLocal {
            id: LocalId::new(0),
            name: "r".into(),
            ty: box_owned_ty(),
            span: sp(),
            ..Default::default()
        }],
        span: sp(),
        ..Default::default()
    };
    let mut prog = HirProgram::new();
    prog.push_function(f);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    let has_drop = prog.functions[0]
        .body
        .stmts
        .iter()
        .any(|s| matches!(s.kind, HirStmtKind::DropOwnedObject { .. }));
    assert!(
        has_drop,
        "a machine's bare `new T()` local must get a scope-exit \
         DropOwnedObject, not silently leak: {:?}",
        prog.functions[0].body.stmts
    );
}

/// A **stamped-escaping** allocation is not registered: some other owner
/// frees it, and registering it too would double-free. Here nothing in the
/// body says which owner — the stamp was written by hand onto a binding that
/// goes nowhere — so the site is refused at the allocation rather than read as
/// handed on.
#[test]
fn test_sync_fn_unaccounted_escaping_heap_alloc_is_refused() {
    let mut prog = bare_heap_alloc_program(AllocEscape::Escapes);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert_eq!(
        errors.len(),
        1,
        "the unaccounted escape is refused: {errors:?}"
    );
    let refused = SemanticError::allocation_release_refused(Refusal::NoRuleClaimed, sp());
    assert_eq!(errors[0].message, refused.message);
    assert!(
        !has_drop_owned_object(&prog),
        "an escaping allocation is released by whoever it escaped to: {:?}",
        prog.functions[0].body.stmts
    );
}

/// A **stamped-confined** allocation is registered, in the very same shape.
///
/// The two halves differ in the stamp and in nothing else — same body, same
/// `HeapAlloc`, same optimisation level. That is the whole repair: the shape
/// stopped being the fact. Reading it instead leaks every confined allocation
/// the promotion did not rewrite.
#[test]
fn test_sync_fn_confined_heap_alloc_is_registered() {
    let mut prog = bare_heap_alloc_program(AllocEscape::Confined);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    assert!(
        has_drop_owned_object(&prog),
        "a confined allocation is this scope's to release, promoted or not: {:?}",
        prog.functions[0].body.stmts
    );
}

/// An **unstamped** allocation is refused.
///
/// Both readings are wrong once nothing has answered ("escaped" leaks every
/// confined allocation, "still owned" double-frees every escaping one), so the
/// pass says so instead of picking one. The three tests together carry the reading: the
/// first two alone cannot separate "reads the stamp" from "reads something
/// correlated with it", and this one cannot separate it from "always
/// refuses".
#[test]
fn test_sync_fn_unstamped_heap_alloc_is_refused() {
    let mut prog = bare_heap_alloc_program(AllocEscape::Unproven);
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert_eq!(
        errors.len(),
        1,
        "an allocation nothing answered for must be reported, not compiled: {errors:?}"
    );
    assert!(
        !has_drop_owned_object(&prog),
        "the reported fallback is the leak side, the safer of the two wrongs: {:?}",
        prog.functions[0].body.stmts
    );
}

/// The pass is refused outright when the analysis never ran — a schedule
/// fault, distinct from one allocation nobody answered for.
#[test]
fn test_drop_insertion_is_refused_when_the_escape_analysis_did_not_run() {
    let mut prog = bare_heap_alloc_program(AllocEscape::Confined);
    let mut errors = Vec::new();
    run(&mut prog, &mut errors);
    assert_eq!(
        errors.len(),
        1,
        "a program the analysis never covered must be reported: {errors:?}"
    );
}

/// A sync function whose one local is a bare surviving `new T()` — the shape
/// the tests above are about. Built once and parameterised on the verdict,
/// so they differ in exactly that.
fn bare_heap_alloc_program(escape: axle_hir_core::verdict::AllocEscape) -> HirProgram {
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        box_owned_ty(),
        HirExprKind::HeapAlloc(HirAllocation {
            escape,
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "r".into(),
            ty: box_owned_ty(),
            init: Some(alloc),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(vec![decl], sp()),
        locals: vec![HirLocal {
            id: LocalId::new(0),
            name: "r".into(),
            ty: box_owned_ty(),
            span: sp(),
            ..Default::default()
        }],
        span: sp(),
        ..Default::default()
    };
    let mut prog = HirProgram::new();
    prog.push_function(f);
    prog
}

/// Whether the first function carries a scope-exit `DropOwnedObject`.
/// Run the pass on a fixture that *states* the precondition the real pipeline
/// establishes: `escape_analyse` is mandatory, so every program reaching
/// `drop_insertion` has the bit set. A hand-built one has it false — one of
/// the two configurations the pass refuses — so leaving it implicit tests a
/// pipeline that cannot happen.
fn run_analysed(prog: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    prog.analyses_run.escape_analysis = true;
    run(prog, errors);
}

fn has_drop_owned_object(prog: &HirProgram) -> bool {
    prog.functions[0]
        .body
        .stmts
        .iter()
        .any(|s| matches!(s.kind, HirStmtKind::DropOwnedObject { .. }))
}

fn shared_decl(local: u32, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(local),
            name: format!("s{local}"),
            ty: shared_ty(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

fn shared_local_expr(local: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        shared_ty(),
        HirExprKind::Local(LocalId::new(local)),
    )
}

/// `alias.child`, a `Shared` value read out of a `Shared` receiver.
fn shared_projection_of(local: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        shared_ty(),
        HirExprKind::Field(axle_hir::expr::HirFieldExpr {
            receiver: Box::new(shared_local_expr(local)),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    )
}

/// `let cur = new shared …; let alias = cur;` with `alias` stamped net-zero:
/// the pair `refcount_balance` leaves behind for an alias read once as a
/// projection receiver. The body ends in `exit`.
fn net_zero_alias_function(exit: impl FnOnce(Vec<HirStmt>) -> HirBlock) -> HirProgram {
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        shared_ty(),
        HirExprKind::SharedAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    );
    let mut alias = HirLocal {
        id: LocalId::new(1),
        name: "alias".into(),
        ty: shared_ty(),
        span: sp(),
        ..Default::default()
    };
    alias.set_refcount_pair_is_net_zero(true);
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "pick".into(),
        return_type: shared_ty(),
        body: exit(vec![
            shared_decl(0, alloc),
            shared_decl(1, shared_local_expr(0)),
        ]),
        locals: vec![
            HirLocal {
                id: LocalId::new(0),
                name: "cur".into(),
                ty: shared_ty(),
                span: sp(),
                ..Default::default()
            },
            alias,
        ],
        span: sp(),
        ..Default::default()
    });
    prog
}

/// Where the first statement of `block` satisfying `which` sits.
fn position_of(block: &HirBlock, which: impl Fn(&HirStmt) -> bool) -> Option<usize> {
    block.stmts.iter().position(which)
}

fn is_refcount_dec(stmt: &HirStmt) -> bool {
    matches!(&stmt.kind, HirStmtKind::Expression(e)
        if matches!(e.kind, HirExprKind::RefcountDec { .. }))
}

fn is_projection_decl(stmt: &HirStmt) -> bool {
    matches!(&stmt.kind, HirStmtKind::VariableDecl(d)
        if d.init.as_ref().is_some_and(|i| matches!(i.kind, HirExprKind::Field(_))))
}

/// `return alias.child` reads `cur` through its net-zero alias, so the value
/// is computed into a temp before the `RefcountDec` of `cur` that would free
/// the receiver, and the `return` yields the temp.
#[test]
fn test_return_of_a_projection_of_a_net_zero_alias_is_computed_before_the_release() {
    let mut prog = net_zero_alias_function(|mut stmts| {
        stmts.push(HirStmt::new(
            HirStmtKind::Return(Some(shared_projection_of(1))),
            sp(),
        ));
        HirBlock::new(stmts, sp())
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    let body = &prog.functions[0].body;
    let value = position_of(body, is_projection_decl)
        .expect("the projection is hoisted into a temp declaration");
    let release = position_of(body, is_refcount_dec).expect("`cur` is released at the exit");
    assert!(
        value < release,
        "the projection must be read before `cur` is released: {:?}",
        body.stmts.iter().map(|s| &s.kind).collect::<Vec<_>>()
    );
    assert!(
        matches!(
            body.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Return(Some(e))) if matches!(e.kind, HirExprKind::Local(l) if l != LocalId::new(1))
        ),
        "the `return` yields the temp, not the projection"
    );
}

/// The block-tail spelling of the same read: the result is bound to a temp
/// ahead of the frame's releases.
#[test]
fn test_block_tail_projection_of_a_net_zero_alias_is_computed_before_the_release() {
    let mut prog = net_zero_alias_function(|stmts| {
        HirBlock::with_result(stmts, shared_projection_of(1), sp())
    });
    let mut errors = Vec::new();
    run_analysed(&mut prog, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    let body = &prog.functions[0].body;
    let value = position_of(body, is_projection_decl)
        .expect("the tail value is hoisted into a temp declaration");
    let release = position_of(body, is_refcount_dec).expect("`cur` is released at the exit");
    assert!(
        value < release,
        "the tail must be read before `cur` is released"
    );
    assert!(
        matches!(
            body.result.as_ref().map(|r| &r.kind),
            Some(HirExprKind::Local(_))
        ),
        "the block yields the temp"
    );
}

/// End to end: a trait-typed local whose initialiser a callee proves it hands
/// over is released by the tag dispatch, not abandoned. Paired with the
/// `ALLOC_BALANCED` sample `tests/samples/compile_pass/oop/trait_value_owned_binding_is_released.axle`.
#[test]
fn test_trait_typed_local_gets_a_drop_trait_object() {
    let source = r#"
trait Cell { fn size(self) : i32; }

class Big : Cell {
    pad : i64[];

    Big() {
        self.pad = new i64[4];
    }

    pub fn size(self) : i32 {
        return 1;
    }
}

fn make() : Cell {
    return new Big();
}

fn main() : i32 {
    let c : Cell = make();
    return c.size();
}
"#;
    let program = crate::tests::analyze_code_uninlined(source);
    let cell = program
        .types
        .iter()
        .find(|(_, def)| def.name() == "Cell")
        .map(|(id, _)| *id)
        .expect("the fixture declares Cell");
    // The release site is a call to the trait's one shared function
    // (`shared_trait_destroy`); the switch itself lives in that function.
    let destroy = *program
        .trait_destroy_fns
        .get(&cell)
        .expect("one release function per trait");
    let main = program
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the fixture declares main");
    assert!(
        main.body.stmts.iter().any(|s| matches!(
            &s.kind,
            HirStmtKind::Expression(e)
                if matches!(&e.kind, HirExprKind::Call(c)
                    if matches!(&c.target, HirCallTarget::Function(fid) if *fid == destroy))
        )),
        "a trait-typed local must be released through the shared function"
    );
}

/// The releases a body carries, by the local they name.
#[derive(Default)]
struct ReleaseSites {
    locals: Vec<LocalId>,
    free_arrays: Vec<(LocalId, ArrayElementCleanup)>,
}

impl HirVisit for ReleaseSites {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let ptr = match &stmt.kind {
            HirStmtKind::FreeArray { ptr, .. }
            | HirStmtKind::DropArray { ptr, .. }
            | HirStmtKind::StackDtor { ptr, .. }
            | HirStmtKind::DropOwnedObject { ptr, .. }
            | HirStmtKind::DropTraitObject { ptr, .. } => Some(ptr),
            _ => None,
        };
        if let Some(HirExprKind::Local(local)) = ptr.map(|p| &p.kind) {
            self.locals.push(*local);
        }
        if let HirStmtKind::FreeArray {
            ptr,
            element_cleanup,
        } = &stmt.kind
        {
            if let HirExprKind::Local(local) = &ptr.kind {
                self.free_arrays.push((*local, element_cleanup.clone()));
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

fn release_sites(f: &HirFunction) -> ReleaseSites {
    let mut sites = ReleaseSites::default();
    sites.visit_block(&f.body);
    sites
}

fn local_named(f: &HirFunction, name: &str) -> LocalId {
    f.locals
        .iter()
        .find(|l| l.name == name)
        .map(|l| l.id)
        .unwrap_or_else(|| panic!("`{name}` is a local of `{}`", f.name))
}

fn function_named<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
}

/// A value-less buffer whose first store is conditional starts at null, and the
/// store files the release: the branch that never stored frees nothing.
#[test]
fn test_a_conditional_first_store_starts_null_and_is_released() {
    let source = r#"
fn makeOk(n : i64) : i64[] { return new i64[n]; }

fn branchy(b : bool) : i32 {
    var a : i64[];
    if (b) { a = makeOk(4); } else { a = makeOk(4); }
    return a.length as i32;
}
"#;
    let program = crate::tests::analyze_code_uninlined(source);
    let branchy = function_named(&program, "branchy");
    let a = local_named(branchy, "a");
    let declares_null = branchy.body.stmts.iter().any(|s| {
        matches!(&s.kind, HirStmtKind::VariableDecl(d)
            if d.local == a && matches!(d.init.as_ref().map(|i| &i.kind), Some(HirExprKind::NullLiteral)))
    });
    assert!(declares_null, "the value-less declaration starts at null");
    assert!(
        release_sites(branchy).locals.contains(&a),
        "the store files the release, emitted at the declaring block's exit"
    );
}

/// A `T[]` a proven producer hands back enters the per-slot walk.
#[test]
fn test_a_call_result_array_walks_its_elements() {
    let source = r#"
class Res {
    a : i64[];

    Res(n : i64) {
        self.a = new i64[n];
    }

    drop() {
        drop self.a;
    }
}

fn make(n : i32) : Res[] {
    var out : Res[] = new Res[n as i64];
    for (i of 0..n) { out[i as i64] = new Res(8); }
    return out;
}

fn caller() : i32 {
    let out : Res[] = make(3);
    return out.length as i32;
}
"#;
    let program = crate::tests::analyze_code_uninlined(source);
    let res = program
        .types
        .iter()
        .find(|(_, def)| def.name() == "Res")
        .map(|(id, _)| *id)
        .expect("the fixture declares Res");
    let caller = function_named(&program, "caller");
    let out = local_named(caller, "out");
    let sites = release_sites(caller);
    assert!(
        sites
            .free_arrays
            .iter()
            .any(|(local, cleanup)| *local == out
                && *cleanup == ArrayElementCleanup::DtorThenFree(res)),
        "the caller walks the slots the producer proved it owns"
    );
}

/// The same buffer with one element parked in a field: a second name reaches it,
/// so the walk is refused and only the buffer is freed.
#[test]
fn test_a_call_result_array_with_a_parked_element_is_not_walked() {
    let source = r#"
class Res {
    a : i64[];

    Res(n : i64) {
        self.a = new i64[n];
    }

    drop() {
        drop self.a;
    }
}

class Keeper {
    pub(file) kept : Res;

    Keeper() {
        self.kept = new Res(1);
    }
}

fn make(n : i32) : Res[] {
    var out : Res[] = new Res[n as i64];
    for (i of 0..n) { out[i as i64] = new Res(8); }
    return out;
}

fn caller() : i32 {
    let out : Res[] = make(3);
    var k : Keeper = new Keeper();
    k.kept = out[0];
    return out.length as i32;
}
"#;
    let program = crate::tests::analyze_code_uninlined(source);
    let caller = function_named(&program, "caller");
    let out = local_named(caller, "out");
    let sites = release_sites(caller);
    assert!(
        sites
            .free_arrays
            .iter()
            .any(|(local, cleanup)| *local == out && *cleanup == ArrayElementCleanup::None),
        "an element a field can reach keeps the walk out"
    );
}

/// `return parse(table, …)` where `parse` builds a fresh owned array: the exit
/// releases `table`, whose storage the result cannot name.
#[test]
fn test_an_exit_releases_the_operand_of_an_owned_array_producer() {
    let source = r#"
class Res {
    a : i64[];

    Res(n : i64) {
        self.a = new i64[n];
    }

    drop() {
        drop self.a;
    }
}

class Buf {
    block : i64[];

    Buf(n : i64) {
        self.block = new i64[n];
    }

    drop() {
        drop self.block;
    }
}

fn parse(b : Buf, n : i64) : Res[] {
    var out : Res[] = new Res[n];
    for (i of 0..n) { out[i] = new Res(8); }
    return out;
}

fn exitArray() : Res[] {
    let table : Buf = new Buf(1024);
    return parse(table, 4);
}
"#;
    let program = crate::tests::analyze_code_uninlined(source);
    let exit = function_named(&program, "exitArray");
    let table = local_named(exit, "table");
    assert!(
        release_sites(exit).locals.contains(&table),
        "the exit releases the operand the result cannot name"
    );
}

/// The binder of a payload a `match` arm hands on owns that payload: on the
/// arm's surviving path its release runs at the arm's end, never at the
/// scrutinee's scope exit — the union slot was cleared when the arm body began,
/// so the scrutinee has nothing left to free there.
#[test]
fn test_payload_binder_release_runs_at_the_arm() {
    let enum_ty = TypeId::new(0);
    let scrutinee = LocalId::new(0);
    let binder = LocalId::new(1);
    let ctor = HirExpr::new(
        HirNodeId::new(1),
        sp(),
        HirType::User(enum_ty),
        HirExprKind::EnumCtor {
            enum_ty,
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            payload: vec![HirExpr::new(
                HirNodeId::new(2),
                sp(),
                HirType::String,
                HirExprKind::StringLiteral(axle_hir_core::ids::StringId::new(0)),
            )],
        },
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: scrutinee,
            name: "s".into(),
            ty: HirType::User(enum_ty),
            init: Some(ctor),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let returning = HirIfStmt {
        condition: HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        ),
        then_block: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(4),
                    sp(),
                    HirType::String,
                    HirExprKind::Local(binder),
                ))),
                sp(),
            )],
            sp(),
        ),
        else_arm: None,
    };
    let arm_body = HirExpr::new(
        HirNodeId::new(5),
        sp(),
        HirType::Unit,
        HirExprKind::Block(Box::new(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::If(returning), sp())],
            sp(),
        ))),
    );
    let matched = HirExpr::new(
        HirNodeId::new(6),
        sp(),
        HirType::Unit,
        HirExprKind::Match(HirMatch {
            scrutinee: Box::new(HirExpr::new(
                HirNodeId::new(7),
                sp(),
                HirType::User(enum_ty),
                HirExprKind::Local(scrutinee),
            )),
            arms: vec![
                HirMatchArm {
                    pattern: HirPattern::EnumVariant {
                        enum_ty,
                        variant_index: VariantIndex::new(0),
                        discriminant: 0,
                        bindings: vec![(FieldIndex::new(0), binder)],
                    },
                    guard: None,
                    body: arm_body,
                    span: sp(),
                },
                HirMatchArm {
                    pattern: HirPattern::Wildcard,
                    guard: None,
                    body: HirExpr::new(
                        HirNodeId::new(8),
                        sp(),
                        HirType::Unit,
                        HirExprKind::IntLiteral(0),
                    ),
                    span: sp(),
                },
            ],
        }),
    );
    let mut prog = HirProgram::new();
    prog.push_type(HirTypeDef::Enum {
        name: "Slot".into(),
        backing: HirType::I32,
        variants: vec![
            HirEnumVariant {
                name: "Full".into(),
                fields: vec![HirType::String],
                discriminant: 0,
                span: sp(),
            },
            HirEnumVariant {
                name: "Empty".into(),
                fields: Vec::new(),
                discriminant: 1,
                span: sp(),
            },
        ],
        traits: Vec::new(),
        methods: Vec::new(),
        span: sp(),
    });
    prog.push_function(HirFunction {
        kind: axle_hir_core::verdict::HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: "f".into(),
        params: Vec::new(),
        return_type: HirType::String,
        locals: vec![
            HirLocal {
                id: scrutinee,
                name: "s".into(),
                ty: HirType::User(enum_ty),
                span: sp(),
                ..Default::default()
            },
            HirLocal {
                id: binder,
                name: "g".into(),
                ty: HirType::String,
                span: sp(),
                binder_owns_payload: true,
                ..Default::default()
            },
        ],
        body: HirBlock::new(
            vec![decl, HirStmt::new(HirStmtKind::Expression(matched), sp())],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    prog.analyses_run.escape_analysis = true;
    let mut errors = Vec::new();
    run(&mut prog, &mut errors);

    let f = &prog.functions[0];
    let HirStmtKind::Expression(matched) = &f.body.stmts[1].kind else {
        panic!("the match stays the second statement");
    };
    let HirExprKind::Match(m) = &matched.kind else {
        panic!("the statement is the match");
    };
    let HirExprKind::Block(arm) = &m.arms[0].body.kind else {
        panic!("a stamped binder gives the arm body a block");
    };
    assert!(
        arm.stmts.iter().any(|stmt| matches!(
            &stmt.kind,
            HirStmtKind::StringFree(e)
                if matches!(&e.kind, HirExprKind::Local(id) if *id == binder)
        )),
        "the binder's release must run at the arm's end, on the path that stays \
         live: {:?}",
        arm.stmts,
    );
}
