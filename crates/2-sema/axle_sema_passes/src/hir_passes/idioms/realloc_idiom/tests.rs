//! Recognition and — more importantly — refusal.
//!
//! Every refusal asserts the block is left *exactly* as it was, because half a
//! rewrite (the deletion without the stamp) is the silent miscompile this pass
//! exists to avoid and is invisible from the stamp alone.

use axle_common::lang::Mutability;
use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::ops::{ArithOp, CmpOp};
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    AccessBytes, ArrayBulkMode, ArrayCountCheck, ArrayCountProof, ArrayElementCleanup,
    BoundsCheckPolicy, BulkBounds, CopyBounds, HirAllocStrategy, HirFunctionKind, HirLenSource,
    IndexSignedness, RefcountAtomicity,
};

use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirCmpBinary, HirExpr, HirExprKind,
    HirFieldExpr, HirIndexExpr, HirLValue, HirNewArray, HirRangeBinary,
};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::stmt::{
    HirArrayCopyStmt, HirBlock, HirBoundsPrecheck, HirForOfStmt, HirForPattern, HirLoopMeta,
    HirStmt, HirStmtKind, HirVariableDecl, HirWhileStmt,
};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::rewrite::{rewrite_block, run};

fn sp() -> Span {
    Span::new(0, 1)
}

/// The buffer's element type — `i64[]`, the array type the decl's
/// `init` must carry for the recogniser to consider it at all.
fn arr_ty() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I64),
        size: ArraySize::Dynamic,
    }
}

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
}

fn local(id: u32) -> HirExpr {
    expr(arr_ty(), HirExprKind::Local(LocalId::new(id)))
}

fn int(v: i128) -> HirExpr {
    expr(HirType::I64, HirExprKind::IntLiteral(v))
}

/// `self.data` — the place the allocation overwrites.
fn self_data() -> HirExpr {
    expr(
        arr_ty(),
        HirExprKind::Field(HirFieldExpr::new(
            Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
            0,
            TypeId::new(1),
        )),
    )
}

fn self_data_lvalue() -> HirLValue {
    HirLValue::Field {
        receiver: Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
        index: 0,
        origin: TypeId::new(1),
        bytes: AccessBytes::default(),
    }
}

/// `let old = self.data;`
fn decl_old() -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "old".into(),
            ty: arr_ty(),
            init: Some(self_data()),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

/// The allocation payload both spellings share.
fn new_array_expr(strategy: HirAllocStrategy, data_init: DataInit) -> HirExpr {
    expr(
        arr_ty(),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I64,
            count: Box::new(int(16)),
            strategy,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init,
            supersedes: None,
            confinement: Default::default(),
        }),
    )
}

/// `self.data = new i64[n]` in the tier and shape the recogniser accepts.
fn alloc_stmt(strategy: HirAllocStrategy, data_init: DataInit) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(
            arr_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target: self_data_lvalue(),
                value: Box::new(new_array_expr(strategy, data_init)),
            }),
        )),
        sp(),
    )
}

/// `let bigger = new i64[n]` — the publishing spelling's allocation.
fn bind_alloc_stmt(strategy: HirAllocStrategy, data_init: DataInit) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(2),
            name: "bigger".into(),
            ty: arr_ty(),
            init: Some(new_array_expr(strategy, data_init)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

/// The bulk spelling — `arraycopy(self.data, old, ..n)`.
fn bulk_copy() -> HirStmt {
    array_copy(self_data(), local(0))
}

/// The publishing spelling's copy — `arraycopy(bigger, self.data, ..n)`.
fn bulk_copy_into_temp() -> HirStmt {
    array_copy(local(2), self_data())
}

fn array_copy(dst: HirExpr, src: HirExpr) -> HirStmt {
    array_copy_from(0, dst, src)
}

/// The bulk copy with an explicit lower bound — an offset copy is not the
/// prefix a `realloc` carries across.
fn array_copy_from(lo: i128, dst: HirExpr, src: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::ArrayCopy(HirArrayCopyStmt {
            dst,
            src,
            elem_ty: HirType::I64,
            range: HirRangeBinary {
                inclusive: false,
                lo: Box::new(int(lo)),
                hi: Box::new(int(8)),
                signedness: Default::default(),
            },
            lower_mode: ArrayBulkMode::RuntimeIntrinsic,
            bounds: BulkBounds::Proven,
        }),
        sp(),
    )
}

/// The two accesses of a copy loop's store: the write into the new buffer
/// and the read out of the old one.
#[derive(Clone, Copy)]
struct CopyChecks {
    write: BoundsCheckPolicy,
    read: BoundsCheckPolicy,
}

/// Both accesses proven in bounds — the copy a `realloc` subsumes.
const PROVEN: CopyChecks = CopyChecks {
    write: BoundsCheckPolicy::Elided,
    read: BoundsCheckPolicy::Elided,
};

/// `dst[i] = src[i]` — the loop body's single store.
fn copy_store(dst: HirExpr, src: HirExpr, checks: CopyChecks) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(dst),
                    idx: Box::new(counter()),
                    idx_signedness: IndexSignedness::default(),
                    check: Stamped::new(
                        checks.write,
                        PassId::Lowering,
                        Reason::SynthesisedInBounds,
                    ),
                    len_source: HirLenSource::Unknown,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(expr(
                    HirType::I64,
                    HirExprKind::Index(HirIndexExpr {
                        receiver: Box::new(src),
                        idx: Box::new(counter()),
                        idx_signedness: IndexSignedness::default(),
                        check: Stamped::new(
                            checks.read,
                            PassId::Lowering,
                            Reason::SynthesisedInBounds,
                        ),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    }),
                )),
            }),
        )),
        sp(),
    )
}

fn counter() -> HirExpr {
    expr(HirType::I64, HirExprKind::Local(LocalId::new(1)))
}

/// `i = i + 1`.
fn bump() -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(1)),
            value: Box::new(expr(
                HirType::I64,
                HirExprKind::ArithBinary(HirArithBinary {
                    div: Default::default(),
                    op: ArithOp::Add,
                    lhs: Box::new(counter()),
                    rhs: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(1))),
                    unified_ty: HirType::I64,
                    signedness: Default::default(),
                    exactness: Default::default(),
                }),
            )),
        }),
    )
}

/// `while (i < n) { dst[i] = src[i]; <bump> }` — `tail_bump` selects whether
/// the increment is the block's trailing expression (how a bump without a
/// semicolon lowers) or a statement.
fn copy_while_between(dst: HirExpr, src: HirExpr, tail_bump: bool) -> HirStmt {
    copy_while_checked(dst, src, tail_bump, PROVEN)
}

/// [`copy_while_between`] with the store's two accesses under `checks`.
fn copy_while_checked(dst: HirExpr, src: HirExpr, tail_bump: bool, checks: CopyChecks) -> HirStmt {
    let body = if tail_bump {
        HirBlock::with_result(vec![copy_store(dst, src, checks)], bump(), sp())
    } else {
        HirBlock::new(
            vec![
                copy_store(dst, src, checks),
                HirStmt::new(HirStmtKind::Expression(bump()), sp()),
            ],
            sp(),
        )
    };
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: expr(
                HirType::Bool,
                HirExprKind::CmpBinary(HirCmpBinary {
                    op: CmpOp::Less,
                    lhs: Box::new(counter()),
                    rhs: Box::new(int(8)),
                    unified_ty: HirType::I64,
                    signedness: Default::default(),
                }),
            ),
            body,
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        }),
        sp(),
    )
}

fn copy_while(tail_bump: bool) -> HirStmt {
    copy_while_between(self_data(), local(0), tail_bump)
}

/// Where the range loop's single store sits in its body.
#[derive(Clone, Copy)]
enum StorePosition {
    /// A statement of the body.
    Statement,
    /// The body's value — how a body of type `Unit` parks its last statement.
    Tail,
}

/// The shape of a `for (i of lo..hi) { dst[i] = src[i]; }` loop.
struct RangeCopy {
    inclusive: bool,
    lo: i128,
    checks: CopyChecks,
    store: StorePosition,
    prechecks: Vec<HirBoundsPrecheck>,
}

/// `for (i of 0..8) { dst[i] = src[i]; }` with both accesses proven.
fn range_copy() -> RangeCopy {
    RangeCopy {
        inclusive: false,
        lo: 0,
        checks: PROVEN,
        store: StorePosition::Statement,
        prechecks: Vec::new(),
    }
}

/// The range spelling of the copy: `for (i of lo..8) { dst[i] = src[i]; }`.
fn copy_for_of_between(dst: HirExpr, src: HirExpr, shape: RangeCopy) -> HirStmt {
    let store = copy_store(dst, src, shape.checks);
    let body = match shape.store {
        StorePosition::Statement => HirBlock::new(vec![store], sp()),
        StorePosition::Tail => {
            let HirStmtKind::Expression(tail) = store.kind else {
                unreachable!("copy_store builds an expression statement");
            };
            HirBlock::with_result(Vec::new(), tail, sp())
        }
    };
    HirStmt::new(
        HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(1)),
            iterable: expr(
                HirType::I64,
                HirExprKind::RangeBinary(HirRangeBinary {
                    inclusive: shape.inclusive,
                    lo: Box::new(int(shape.lo)),
                    hi: Box::new(int(8)),
                    signedness: Default::default(),
                }),
            ),
            body,
            bounds_prechecks: shape.prechecks,
            has_outer_continue: false,
            meta: HirLoopMeta::default(),
        }),
        sp(),
    )
}

fn copy_for_of(shape: RangeCopy) -> HirStmt {
    copy_for_of_between(self_data(), local(0), shape)
}

/// A hoisted guard in front of a loop — the reason its accesses read `Elided`.
fn precheck() -> HirBoundsPrecheck {
    HirBoundsPrecheck {
        receiver: local(0),
        len_source: HirLenSource::Unknown,
        levels: Vec::new(),
        base: int(0),
        window: Default::default(),
        extent: 1,
        index_limit: None,
        width: Default::default(),
    }
}

/// `free_array(old)` releasing the block only.
fn free_old(cleanup: ArrayElementCleanup) -> HirStmt {
    free_of(local(0), cleanup)
}

/// The compiler-spliced reclaim of the field itself — `free_array(self.data)`.
fn free_field() -> HirStmt {
    free_of(self_data(), ArrayElementCleanup::None)
}

fn free_of(ptr: HirExpr, cleanup: ArrayElementCleanup) -> HirStmt {
    HirStmt::new(
        HirStmtKind::FreeArray {
            ptr,
            element_cleanup: cleanup,
        },
        sp(),
    )
}

/// `self.data = bigger;` — the publication.
fn publish() -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(
            arr_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target: self_data_lvalue(),
                value: Box::new(local(2)),
            }),
        )),
        sp(),
    )
}

/// The value a copy loop's counter is declared with when the copy is the
/// leading prefix.
const COUNTER_START: i128 = 0;

/// A starting index that leaves leading slots outside the copy.
const COUNTER_ABOVE_ZERO: i128 = 2;

/// `var i : i64 = <start>;` — the declaration a `while` copy reads its
/// first index from.
fn counter_at(start: i128) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(1),
            name: "i".into(),
            ty: HirType::I64,
            init: Some(int(start)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

/// `copy` preceded by what it needs to be a whole statement sequence: a
/// `while` loop reads a counter it does not declare, so its declaration at
/// zero comes first, as the front end lowers it.
fn copy_statements(copy: HirStmt) -> Vec<HirStmt> {
    match &copy.kind {
        HirStmtKind::While(_) => vec![counter_at(COUNTER_START), copy],
        _ => vec![copy],
    }
}

/// The accepted shape, with the copy spelled `copy`: four statements, and the
/// counter's declaration ahead of a `while` copy.
fn idiom(copy: HirStmt) -> HirBlock {
    let mut stmts = vec![
        decl_old(),
        alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
    ];
    stmts.extend(copy_statements(copy));
    stmts.push(free_old(ArrayElementCleanup::None));
    HirBlock::new(stmts, sp())
}

/// The publishing four-statement shape: bind the replacement, copy into it,
/// release the old block, publish.
fn published_idiom(copy: HirStmt) -> HirBlock {
    let mut stmts = vec![bind_alloc_stmt(
        HirAllocStrategy::LibcMalloc,
        DataInit::Unzeroed,
    )];
    stmts.extend(copy_statements(copy));
    stmts.push(free_field());
    stmts.push(publish());
    HirBlock::new(stmts, sp())
}

/// The local a store's displaced value is snapshotted into.
const SNAPSHOT: u32 = 3;

/// `let snap = self.data;` — the snapshot a store taken before it releases from.
fn snapshot_field() -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(SNAPSHOT),
            name: "snap".into(),
            ty: arr_ty(),
            init: Some(self_data()),
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

/// The publishing shape with the release after the store: bind the
/// replacement, copy into it, snapshot the field, publish, release the
/// snapshot.
fn published_after_idiom(copy: HirStmt) -> HirBlock {
    let mut stmts = vec![bind_alloc_stmt(
        HirAllocStrategy::LibcMalloc,
        DataInit::Unzeroed,
    )];
    stmts.extend(copy_statements(copy));
    stmts.push(snapshot_field());
    stmts.push(publish());
    stmts.push(free_of(local(SNAPSHOT), ArrayElementCleanup::None));
    HirBlock::new(stmts, sp())
}

/// The stamp on the block's allocation, wherever the allocation sits.
fn stamp_of(block: &HirBlock) -> Option<&axle_hir::expr::HirReallocSource> {
    block.stmts.iter().find_map(|st| match &st.kind {
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::Assign(a) => realloc_stamp(&a.value),
            _ => None,
        },
        HirStmtKind::VariableDecl(d) => d.init.as_ref().and_then(realloc_stamp),
        _ => None,
    })
}

fn realloc_stamp(e: &HirExpr) -> Option<&axle_hir::expr::HirReallocSource> {
    match &e.kind {
        HirExprKind::NewArray(m) => m.supersedes.as_deref(),
        _ => None,
    }
}

/// Whether the block still holds a copy statement, in any of the three
/// spellings the recogniser reads.
fn holds_a_copy(block: &HirBlock) -> bool {
    block.stmts.iter().any(|s| {
        matches!(
            &s.kind,
            HirStmtKind::While(_) | HirStmtKind::ForOf(_) | HirStmtKind::ArrayCopy(_)
        )
    })
}

/// A fold stamps the allocation and deletes the copy and the free it
/// subsumes; every other statement of the block stays.
fn assert_folded(block: &HirBlock, statements_before: usize, why: &str) {
    assert_folded_deleting(block, statements_before, SUBSUMED_STATEMENTS, why);
}

/// A fold that also takes the snapshot `let` of a release after the store: the
/// stamp reuses its initialiser, so a surviving `let` would repeat a node id.
fn assert_folded_with_snapshot(block: &HirBlock, statements_before: usize, why: &str) {
    assert_folded_deleting(block, statements_before, SUBSUMED_STATEMENTS + 1, why);
    assert!(
        !block.stmts.iter().any(|st| matches!(
            &st.kind,
            HirStmtKind::VariableDecl(d) if d.local == LocalId::new(SNAPSHOT)
        )),
        "{why}: the snapshot is deleted with the free"
    );
}

fn assert_folded_deleting(block: &HirBlock, statements_before: usize, deleted: usize, why: &str) {
    assert!(stamp_of(block).is_some(), "{why}");
    assert!(!holds_a_copy(block), "{why}: the copy is subsumed");
    assert_eq!(
        block.stmts.len(),
        statements_before - deleted,
        "{why}: exactly the subsumed statements are deleted"
    );
}

/// The statements a fold deletes: the copy and the free.
const SUBSUMED_STATEMENTS: usize = 2;

/// A refusal must leave the block *exactly* as it was: no stamp, and
/// both the copy and the free still standing. Half a rewrite — the
/// deletion without the stamp — is the silent miscompile this pass
/// exists to avoid, and it is invisible from the stamp alone.
fn assert_untouched(block: &HirBlock, why: &str) {
    assert!(stamp_of(block).is_none(), "{why}: must not stamp");
    assert!(holds_a_copy(block), "{why}: the copy must survive");
    assert!(
        block
            .stmts
            .iter()
            .any(|s| matches!(&s.kind, HirStmtKind::FreeArray { .. })),
        "{why}: the free must survive"
    );
}

/// A class with no type parameters — the one kind of owner whose method body
/// this compilation is the last to lower.
fn concrete_class(program: &mut HirProgram, name: &str, type_params: Vec<String>) -> TypeId {
    program.push_type(HirTypeDef::Class {
        name: name.to_string(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params,
        type_args: Vec::new(),
        template_id: None,
        span: sp(),
        facts: Default::default(),
    })
}

fn method_of(class: TypeId, name: &str, body: HirBlock) -> axle_hir::program::HirFunction {
    axle_hir::program::HirFunction {
        name: name.into(),
        kind: HirFunctionKind::Method {
            class,
            self_param: ParamId::new(0),
        },
        body,
        span: sp(),
        ..Default::default()
    }
}

// ── The overwritten-place spelling ──────────────────────────────────

#[test]
fn test_realloc_idiom_bulk_array_copy_is_stamped_and_folded() {
    let mut block = idiom(bulk_copy());
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_some(),
        "the bulk copy shape is accepted"
    );
    assert_eq!(block.stmts.len(), 2, "the copy and the free are subsumed");
}

#[test]
fn test_realloc_idiom_bulk_copy_that_starts_at_an_offset_is_refused() {
    // `dst[2..8] = src[2..8]` keeps six elements, and `[0..2]` is whatever the
    // allocator returned. The stamp's `preserved` is the preserved *count*, so a
    // copy with a non-zero `lo` is not the prefix `realloc` carries across.
    let mut block = idiom(array_copy_from(2, self_data(), local(0)));
    rewrite_block(&mut block);
    assert_untouched(
        &block,
        "a copy that starts at an offset preserves no prefix",
    );
}

#[test]
fn test_realloc_idiom_copy_loop_with_tail_bump_is_stamped_and_folded() {
    let mut block = idiom(copy_while(true));
    let statements = block.stmts.len();
    rewrite_block(&mut block);
    assert_folded(
        &block,
        statements,
        "a bump in block-tail position is accepted",
    );
}

#[test]
fn test_realloc_idiom_copy_loop_with_statement_bump_is_stamped_and_folded() {
    let mut block = idiom(copy_while(false));
    let statements = block.stmts.len();
    rewrite_block(&mut block);
    assert_folded(
        &block,
        statements,
        "a bump in statement position is accepted",
    );
}

#[test]
fn test_realloc_idiom_range_loop_copy_is_stamped_and_folded() {
    for store in [StorePosition::Statement, StorePosition::Tail] {
        let mut block = idiom(copy_for_of(RangeCopy {
            store,
            ..range_copy()
        }));
        rewrite_block(&mut block);
        let stamp = stamp_of(&block).expect("a `for (i of 0..n)` copy folds");
        assert_eq!(stamp.copy_bounds, CopyBounds::Proven);
        assert_eq!(
            block.stmts.len(),
            2,
            "the loop and the free are deleted, whichever way the store is parked"
        );
    }
}

/// `n` of `0..n` is the count the deleted copy preserved: the stamp must carry
/// that expression, or the `realloc` keeps the wrong number of bytes.
#[test]
fn test_realloc_idiom_range_loop_copy_preserves_the_range_end() {
    let mut block = idiom(copy_for_of(range_copy()));
    rewrite_block(&mut block);
    let stamp = stamp_of(&block).expect("the copy folds");
    assert!(
        matches!(stamp.preserved.kind, HirExprKind::IntLiteral(8)),
        "the preserved count is the range's end, got {:?}",
        stamp.preserved.kind
    );
}

/// A guard on either access, or a hoisted precheck standing in for the guards
/// of the whole loop, is a bounds obligation the folded copy still owes: the
/// fold keeps it as one comparison ahead of the `realloc`.
#[test]
fn test_realloc_idiom_range_loop_copy_keeps_the_guard_it_carried() {
    let checked = BoundsCheckPolicy::Checked;
    let shapes = [
        RangeCopy {
            checks: CopyChecks {
                write: checked,
                ..PROVEN
            },
            ..range_copy()
        },
        RangeCopy {
            checks: CopyChecks {
                read: checked,
                ..PROVEN
            },
            ..range_copy()
        },
        RangeCopy {
            prechecks: vec![precheck()],
            ..range_copy()
        },
    ];
    for shape in shapes {
        let mut block = idiom(copy_for_of(shape));
        rewrite_block(&mut block);
        let stamp = stamp_of(&block).expect("a guarded range copy still folds");
        assert_eq!(stamp.copy_bounds, CopyBounds::Checked);
    }
}

/// `for (i of 2..8)` keeps six elements and leaves `[0..2]` as the allocator
/// returned it, and `0..=8` keeps nine: neither is the leading prefix whose
/// count a `realloc` preserves.
#[test]
fn test_realloc_idiom_range_loop_that_is_not_a_leading_prefix_is_refused() {
    for shape in [
        RangeCopy {
            lo: 2,
            ..range_copy()
        },
        RangeCopy {
            inclusive: true,
            ..range_copy()
        },
    ] {
        let mut block = idiom(copy_for_of(shape));
        rewrite_block(&mut block);
        assert_untouched(&block, "a range that is not `0..n` preserves no prefix");
    }
}

/// A body that does anything besides the one store has an effect the fold
/// would delete with the loop.
#[test]
fn test_realloc_idiom_range_loop_with_extra_work_is_refused() {
    let mut loop_stmt = copy_for_of(range_copy());
    let HirStmtKind::ForOf(fo) = &mut loop_stmt.kind else {
        unreachable!("copy_for_of builds a range loop");
    };
    fo.body
        .stmts
        .push(HirStmt::new(HirStmtKind::Expression(bump()), sp()));
    let mut block = idiom(loop_stmt);
    rewrite_block(&mut block);
    assert_untouched(&block, "a range loop with a second statement is not a copy");
}

/// The loop must copy the old buffer into the new one: a copy between other
/// places is not the idiom.
#[test]
fn test_realloc_idiom_range_loop_between_other_places_is_refused() {
    let mut block = idiom(copy_for_of_between(local(2), local(0), range_copy()));
    rewrite_block(&mut block);
    assert_untouched(&block, "the loop does not fill the new allocation");
}

/// A checked access aborts when the count passes a buffer's length, and
/// `realloc` aborts on nothing: the fold keeps the guard by stamping the copy
/// `Checked`, for codegen to compare the count before the `realloc`. Either
/// access checked is enough; a waived one carried no guard.
#[test]
fn test_realloc_idiom_copy_loop_with_a_checked_access_keeps_its_guard() {
    let checked = BoundsCheckPolicy::Checked;
    for checks in [
        CopyChecks {
            write: checked,
            ..PROVEN
        },
        CopyChecks {
            read: checked,
            ..PROVEN
        },
    ] {
        let mut block = idiom(copy_while_checked(self_data(), local(0), false, checks));
        rewrite_block(&mut block);
        let stamp = stamp_of(&block).expect("a checked copy with a literal count folds");
        assert_eq!(stamp.copy_bounds, CopyBounds::Checked);
    }
    let waived = CopyChecks {
        write: BoundsCheckPolicy::Waived,
        read: BoundsCheckPolicy::Waived,
    };
    let mut block = idiom(copy_while_checked(self_data(), local(0), false, waived));
    rewrite_block(&mut block);
    let stamp = stamp_of(&block).expect("a waived copy folds");
    assert_eq!(stamp.copy_bounds, CopyBounds::Proven);
}

/// The guard reads the count at the allocation, so a count the window between
/// the allocation and the copy writes would be read before it changes: such a
/// checked copy is left as it is.
#[test]
fn test_realloc_idiom_checked_copy_whose_count_changes_before_it_is_refused() {
    let checks = CopyChecks {
        read: BoundsCheckPolicy::Checked,
        ..PROVEN
    };
    let count = expr(HirType::I64, HirExprKind::Local(LocalId::new(5)));
    let mut copy = copy_while_checked(self_data(), local(0), false, checks);
    if let HirStmtKind::While(w) = &mut copy.kind {
        if let HirExprKind::CmpBinary(c) = &mut w.condition.kind {
            *c.rhs = count;
        }
    }
    let bump_count = HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(5)),
                value: Box::new(int(16)),
            }),
        )),
        sp(),
    );
    let mut block = idiom(copy);
    block.stmts.insert(2, bump_count);
    let statements = block.stmts.len();
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_none(),
        "a count written after the allocation cannot be read there"
    );
    assert_eq!(block.stmts.len(), statements, "nothing is deleted");
}

/// The count's own binding between the allocation and the copy: the guard
/// evaluates the count at the allocation, where that local is not bound yet.
#[test]
fn test_realloc_idiom_checked_copy_whose_count_is_declared_after_the_allocation_is_refused() {
    let checks = CopyChecks {
        read: BoundsCheckPolicy::Checked,
        ..PROVEN
    };
    let count = expr(HirType::I64, HirExprKind::Local(LocalId::new(5)));
    let mut copy = copy_while_checked(self_data(), local(0), false, checks);
    if let HirStmtKind::While(w) = &mut copy.kind {
        if let HirExprKind::CmpBinary(c) = &mut w.condition.kind {
            *c.rhs = count;
        }
    }
    let declare_count = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(5),
            name: "n".to_string(),
            ty: HirType::I64,
            init: Some(int(16)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let mut block = idiom(copy);
    block.stmts.insert(2, declare_count);
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_none(),
        "a count bound after the allocation cannot be read there"
    );
}

#[test]
fn test_realloc_idiom_element_cleanup_free_is_refused() {
    // A free that tears elements down is not a `realloc`: `realloc`
    // moves those elements into the new block rather than destroying
    // them, so folding it would run every element's destructor and
    // then keep using the results.
    let mut block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            bulk_copy(),
            free_old(ArrayElementCleanup::RefcountDec(
                None,
                RefcountAtomicity::Atomic,
            )),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert_untouched(&block, "a per-element cleanup free");
}

#[test]
fn test_realloc_idiom_non_libc_tier_is_refused() {
    // No other tier's deallocator pairs with `realloc`.
    let mut block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::HugeAlloc, DataInit::Unzeroed),
            bulk_copy(),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert_untouched(&block, "the huge-alloc tier");
}

#[test]
fn test_realloc_idiom_frame_reclaimed_tiers_are_refused() {
    // A block bumped in the arena or held in a frame slot is handed back by
    // the frame, never by `realloc`, which knows neither.
    for tier in [HirAllocStrategy::ArenaBump, HirAllocStrategy::StackAlloca] {
        let mut block = HirBlock::new(
            vec![
                decl_old(),
                alloc_stmt(tier, DataInit::Unzeroed),
                bulk_copy(),
                free_old(ArrayElementCleanup::None),
            ],
            sp(),
        );
        rewrite_block(&mut block);
        assert_untouched(&block, "a frame-reclaimed tier");
    }
}

/// The allocation `stmt` assigns, retyped to hold `elem`.
fn with_element(mut stmt: HirStmt, elem: HirType) -> HirStmt {
    if let HirStmtKind::Expression(e) = &mut stmt.kind {
        if let HirExprKind::Assign(assign) = &mut e.kind {
            if let HirExprKind::NewArray(array) = &mut assign.value.kind {
                array.elem = elem;
            }
        }
    }
    stmt
}

#[test]
fn test_realloc_idiom_zeroed_scalar_allocation_is_stamped() {
    // The grown allocation clears the tail it adds, so a zeroed buffer of plain
    // scalars ends in the state allocate + copy would have left.
    let mut block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Zeroed),
            bulk_copy(),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_some(),
        "a zeroed scalar buffer must be rewritten"
    );
}

#[test]
fn test_realloc_idiom_zeroed_owning_allocation_is_refused() {
    // The old block's per-element teardown is not the grown block's: an owning
    // element zeroed for that walk cannot be carried through `realloc`.
    let mut block = HirBlock::new(
        vec![
            decl_old(),
            with_element(
                alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Zeroed),
                HirType::String,
            ),
            bulk_copy(),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert_untouched(&block, "a zeroed owning-element allocation");
}

#[test]
fn test_realloc_idiom_old_buffer_read_elsewhere_is_refused() {
    // After the rewrite the old buffer names memory the allocator may
    // have moved, and the free that bounded its life is gone.
    let mut block = idiom(bulk_copy());
    block.stmts.push(HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(local(0)),
                idx: Box::new(int(0)),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        )),
        sp(),
    ));
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_none(),
        "a later read of the old buffer must refuse the fold"
    );
    assert_eq!(block.stmts.len(), 5, "nothing is deleted");
}

#[test]
fn test_realloc_idiom_old_buffer_read_by_the_block_tail_is_refused() {
    // The tail is an expression of this block like any statement: after
    // the rewrite it would read a buffer the allocator may have moved,
    // with the free that bounded its life gone.
    let mut block = idiom(bulk_copy());
    block.result = Some(Box::new(expr(
        HirType::I64,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(0)),
            idx: Box::new(int(0)),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    )));
    rewrite_block(&mut block);
    assert_untouched(&block, "a tail read of the old buffer");
}

#[test]
fn test_realloc_idiom_old_buffer_rebound_before_the_free_is_refused() {
    // The recogniser's proof is that the old buffer survives only in the local
    // it was bound to, so the block the free releases is the block the stamp
    // hands `realloc`. A store into that local breaks that: the stamp lowers the
    // name at the *allocation* site while the deleted free would have released
    // what the store put there — one block leaked, the other released twice.
    //
    // A write target is an `HirLValue` the expression walk never reaches, so
    // this is refused only because the mention scan reads write targets too.
    let mut block = idiom(bulk_copy());
    block.stmts.insert(
        3,
        HirStmt::new(
            HirStmtKind::Expression(expr(
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(local(9)),
                }),
            )),
            sp(),
        ),
    );
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_none(),
        "a rebinding of the old buffer must refuse the fold"
    );
    assert_eq!(block.stmts.len(), 5, "nothing is deleted");
}

#[test]
fn test_realloc_idiom_without_a_free_is_refused() {
    // The free is what makes the pair a `realloc` rather than two
    // independent buffers, one of which happens to be copied.
    let mut block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            bulk_copy(),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert!(stamp_of(&block).is_none(), "no free: no realloc");
    assert_eq!(block.stmts.len(), 3, "nothing is deleted");
}

#[test]
fn test_realloc_idiom_without_a_copy_is_refused() {
    // Nothing carried the old contents across, so the allocation does
    // not supersede the buffer — it replaces it.
    let mut block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert!(stamp_of(&block).is_none(), "no copy: no realloc");
    assert_eq!(block.stmts.len(), 3, "nothing is deleted");
}

// ── The publishing spelling ─────────────────────────────────────────

#[test]
fn test_realloc_idiom_published_temp_bulk_copy_is_stamped_and_folded() {
    // `let bigger = malloc(n); copy bigger ← self.data; drop self.data;
    //  self.data = bigger` — the same one `realloc`, with the place
    // re-pointed after the copy instead of before it.
    let mut block = published_idiom(bulk_copy_into_temp());
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_some(),
        "the publishing shape is accepted"
    );
    assert_eq!(
        block.stmts.len(),
        2,
        "the copy and the reclaim are subsumed; the allocation and the \
         publication remain"
    );
    assert!(
        matches!(&block.stmts[1].kind, HirStmtKind::Expression(_)),
        "the publication must survive — without it the place keeps naming \
         the block `realloc` moved"
    );
}

#[test]
fn test_realloc_idiom_published_temp_copy_loop_is_stamped_and_folded() {
    let mut block = published_idiom(copy_while_between(local(2), self_data(), false));
    let statements = block.stmts.len();
    rewrite_block(&mut block);
    assert_folded(
        &block,
        statements,
        "a hand-written copy loop into the temp is accepted",
    );
}

/// The field store releases what it displaced after the store, from a
/// snapshot: still one `realloc`, and the stamp names the field, which the
/// snapshot (declared after the allocation) does not reach there.
#[test]
fn test_realloc_idiom_published_temp_released_after_the_store_is_folded() {
    let mut block = published_after_idiom(bulk_copy_into_temp());
    let statements = block.stmts.len();
    rewrite_block(&mut block);
    assert_folded_with_snapshot(
        &block,
        statements,
        "the snapshot-after spelling is accepted",
    );
    let old = &stamp_of(&block).expect("the allocation is stamped").old;
    assert!(
        matches!(old.kind, HirExprKind::Field(_)),
        "the stamp reads the field, not the snapshot: {:?}",
        old.kind
    );
}

/// The local a published buffer is stored into, instead of a field.
const PUBLISHED_LOCAL: u32 = 5;

/// A local store releases what it displaced the way a field store does: copy
/// into the replacement, snapshot the local, store, release the snapshot.
#[test]
fn test_realloc_idiom_local_place_released_after_the_store_is_folded() {
    let mut stmts = vec![bind_alloc_stmt(
        HirAllocStrategy::LibcMalloc,
        DataInit::Unzeroed,
    )];
    stmts.extend(copy_statements(array_copy(
        local(2),
        local(PUBLISHED_LOCAL),
    )));
    stmts.push(HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(SNAPSHOT),
            name: "snap".into(),
            ty: arr_ty(),
            init: Some(local(PUBLISHED_LOCAL)),
            mutability: Mutability::Mutable,
        }),
        sp(),
    ));
    stmts.push(HirStmt::new(
        HirStmtKind::Expression(expr(
            arr_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(PUBLISHED_LOCAL)),
                value: Box::new(local(2)),
            }),
        )),
        sp(),
    ));
    stmts.push(free_of(local(SNAPSHOT), ArrayElementCleanup::None));
    let mut block = HirBlock::new(stmts, sp());
    let statements = block.stmts.len();
    rewrite_block(&mut block);
    assert_folded_with_snapshot(
        &block,
        statements,
        "the snapshot-after spelling over a local is accepted",
    );
}

/// A snapshot read after the release would read the pointer `realloc` moved.
#[test]
fn test_realloc_idiom_published_temp_snapshot_read_elsewhere_is_refused() {
    let mut block = published_after_idiom(bulk_copy_into_temp());
    let read = HirStmt::new(HirStmtKind::Expression(local(SNAPSHOT)), sp());
    block.stmts.push(read);
    rewrite_block(&mut block);
    assert_untouched(&block, "a snapshot read after the release");
}

/// The release after the store must free the snapshot of the published place,
/// not some other local.
#[test]
fn test_realloc_idiom_published_temp_release_of_another_local_is_refused() {
    let mut block = published_after_idiom(bulk_copy_into_temp());
    let last = block.stmts.len() - 1;
    block.stmts[last] = free_of(local(SNAPSHOT + 1), ArrayElementCleanup::None);
    rewrite_block(&mut block);
    assert_untouched(&block, "a release that is not the snapshot's");
}

#[test]
fn test_realloc_idiom_published_temp_tolerates_an_inert_binding_before_the_copy() {
    // `let i = 0;` between the allocation and the copy cannot observe the
    // old buffer, cannot reach it through a callee, and cannot leave the
    // block — the three things the window forbids.
    let mut block = HirBlock::new(
        vec![
            bind_alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: LocalId::new(1),
                    name: "i".into(),
                    ty: HirType::I64,
                    init: Some(int(0)),
                    mutability: Mutability::Mutable,
                }),
                sp(),
            ),
            bulk_copy_into_temp(),
            free_field(),
            publish(),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert!(stamp_of(&block).is_some(), "an inert binding is tolerated");
    assert_eq!(block.stmts.len(), 3);
}

#[test]
fn test_realloc_idiom_published_temp_with_a_call_before_the_copy_is_refused() {
    // A call between the allocation and the copy can reach the receiver the
    // place hangs off and read a buffer `realloc` has already moved.
    let mut block = HirBlock::new(
        vec![
            bind_alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: LocalId::new(1),
                    name: "n".into(),
                    ty: HirType::I64,
                    init: Some(expr(
                        HirType::I64,
                        HirExprKind::Call(HirCallExpr {
                            target: HirCallTarget::Function(FunctionId::new(9)),
                            args: Vec::new(),
                            callee_span: sp(),
                            effect: Default::default(),
                        }),
                    )),
                    mutability: Mutability::Mutable,
                }),
                sp(),
            ),
            bulk_copy_into_temp(),
            free_field(),
            publish(),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert!(stamp_of(&block).is_none(), "a call in the window refuses");
    assert_eq!(block.stmts.len(), 5, "nothing is deleted");
}

#[test]
fn test_realloc_idiom_published_temp_without_the_publication_is_refused() {
    // Without the store the place keeps naming the released block: folding
    // here would hand the freed pointer to `realloc` and never record where
    // the replacement went.
    let mut block = HirBlock::new(
        vec![
            bind_alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            bulk_copy_into_temp(),
            free_field(),
            free_field(),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert_untouched(&block, "no publication of the replacement");
}

#[test]
fn test_realloc_idiom_published_temp_copy_from_another_buffer_is_refused() {
    // The copy carries a *third* buffer across, so the released one is not
    // the one whose contents survive — `realloc` would preserve the wrong
    // bytes and the copy could not be deleted.
    let mut block = HirBlock::new(
        vec![
            bind_alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            array_copy(local(2), local(7)),
            free_field(),
            publish(),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert_untouched(&block, "a copy from a buffer other than the freed one");
}

// ── Which compilation may rewrite ───────────────────────────────────

#[test]
fn test_realloc_idiom_generic_template_body_is_left_whole() {
    // A template answers every gate off `TypeParam` — the free reads
    // block-only and the allocation not-zero-filled for *every* element
    // type at once, including the `Shared<U>` and owned-class ones whose
    // substituted clone this pass refuses. And it is never emitted, so
    // folding it can only consume the shape its clones are recognised by.
    let mut program = HirProgram::new();
    program.push_function(axle_hir::program::HirFunction {
        name: "ArrayList.__growTo".into(),
        body: idiom(bulk_copy()),
        is_template_body: true,
        span: sp(),
        ..Default::default()
    });
    run(&mut program);
    assert_untouched(&program.functions[0].body, "a generic template body");
}

#[test]
fn test_realloc_idiom_stdlib_build_generic_class_method_is_left_whole() {
    // The body travels to every user compile as a serialised `generic_body`
    // and is monomorphised there; the stamp cannot follow it, so a fold here
    // would ship an allocation nothing fills and a shape no later run can
    // recognise again.
    let mut program = HirProgram::new();
    program.is_stdlib_build = true;
    let class = concrete_class(&mut program, "ArrayList", vec!["T".into()]);
    program.push_function(method_of(class, "ArrayList.__growTo", idiom(bulk_copy())));
    run(&mut program);
    assert_untouched(&program.functions[0].body, "a generic class's method");
}

#[test]
fn test_realloc_idiom_stdlib_build_free_function_is_left_whole() {
    // Nothing proves a free function's body stays in this compilation, and
    // the gate demands the proof rather than the absence of a counter-example.
    let mut program = HirProgram::new();
    program.is_stdlib_build = true;
    program.push_function(axle_hir::program::HirFunction {
        name: "grow".into(),
        body: idiom(bulk_copy()),
        span: sp(),
        ..Default::default()
    });
    run(&mut program);
    assert_untouched(&program.functions[0].body, "a stdlib free function");
}

#[test]
fn test_realloc_idiom_stdlib_build_concrete_class_method_is_folded() {
    // A concrete class's method is lowered once — here — and reaches user
    // programs as bitcode no later pass reads, so the destructive rewrite
    // has nowhere to leak to. This is the only body the stdlib build folds.
    let mut program = HirProgram::new();
    program.is_stdlib_build = true;
    let class = concrete_class(&mut program, "StringBuilder", Vec::new());
    program.push_function(method_of(
        class,
        "StringBuilder._reserve",
        published_idiom(bulk_copy_into_temp()),
    ));
    run(&mut program);
    assert!(
        stamp_of(&program.functions[0].body).is_some(),
        "a concrete stdlib class's grow is folded in the build that lowers it"
    );
}

#[test]
fn test_realloc_idiom_user_build_stamps_the_carried_body() {
    // The mirror of the generic case above: the same body in a user compile
    // is exactly where the idiom must be recognised.
    let mut program = HirProgram::new();
    program.push_function(axle_hir::program::HirFunction {
        name: "ArrayList<i64>.__growTo".into(),
        body: idiom(bulk_copy()),
        span: sp(),
        ..Default::default()
    });
    run(&mut program);
    assert!(
        stamp_of(&program.functions[0].body).is_some(),
        "a user compile recognises the carried body"
    );
}

/// A `while` copy whose counter starts above zero copies `[k..n)`, leaving
/// `[0..k)` as the allocator returned it. A zeroed grown block must keep those
/// slots zero, but `realloc` preserves the old contents there. The counter-zero
/// twin is the control: that copy is the prefix the stamp preserves.
#[test]
fn test_realloc_idiom_copy_loop_counter_starting_above_zero_is_refused() {
    let block_starting_at = |start: i128| {
        HirBlock::new(
            vec![
                decl_old(),
                counter_at(start),
                alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Zeroed),
                copy_while(false),
                free_old(ArrayElementCleanup::None),
            ],
            sp(),
        )
    };
    let mut from_zero = block_starting_at(COUNTER_START);
    rewrite_block(&mut from_zero);
    assert!(
        stamp_of(&from_zero).is_some(),
        "a counter starting at zero copies the whole prefix"
    );
    let mut from_two = block_starting_at(COUNTER_ABOVE_ZERO);
    rewrite_block(&mut from_two);
    assert!(
        stamp_of(&from_two).is_none(),
        "a counter starting at 2 leaves slots 0 and 1 outside the copy"
    );
    assert_eq!(from_two.stmts.len(), 5, "nothing is deleted");
}

/// `i = <value>;` as a statement.
fn set_counter(value: i128) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(int(value)),
            }),
        )),
        sp(),
    )
}

/// The counter's value on entry is what the **last** statement naming it
/// says: declared at zero and then moved, the copy is a slice again.
#[test]
fn test_realloc_idiom_copy_loop_counter_moved_after_its_declaration_is_refused() {
    let mut block = idiom(copy_while(false));
    let copy_at = block.stmts.len() - 2;
    block.stmts.insert(copy_at, set_counter(COUNTER_ABOVE_ZERO));
    let statements = block.stmts.len();
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_none(),
        "the counter enters the loop at the value it was last given"
    );
    assert_eq!(block.stmts.len(), statements, "nothing is deleted");
}

/// A counter declared above zero and reset to zero ahead of the loop copies
/// the prefix: the reset is the statement that speaks for it.
#[test]
fn test_realloc_idiom_copy_loop_counter_reset_to_zero_is_folded() {
    let mut block = HirBlock::new(
        vec![
            decl_old(),
            counter_at(COUNTER_ABOVE_ZERO),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            set_counter(COUNTER_START),
            copy_while(false),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_some(),
        "a counter reset to zero just before the loop starts at slot zero"
    );
}

/// A counter the block neither declares nor sets holds whatever the code
/// around the block left in it: nothing here proves zero.
#[test]
fn test_realloc_idiom_copy_loop_counter_set_outside_the_block_is_refused() {
    let mut block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            copy_while(false),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    let statements = block.stmts.len();
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_none(),
        "no statement of the block states the counter's first value"
    );
    assert_eq!(block.stmts.len(), statements, "nothing is deleted");
}

/// `i <= n` copies one element more than the count the stamp preserves; the
/// strict `i < n` loop is the control.
#[test]
fn test_realloc_idiom_copy_loop_with_an_inclusive_bound_is_refused() {
    let mut inclusive = copy_while(false);
    if let HirStmtKind::While(w) = &mut inclusive.kind {
        if let HirExprKind::CmpBinary(c) = &mut w.condition.kind {
            c.op = CmpOp::LessEq;
        }
    }
    let mut block = idiom(inclusive);
    rewrite_block(&mut block);
    assert_untouched(&block, "`i <= n` copies one element past the count");

    let mut exclusive = idiom(copy_while(false));
    rewrite_block(&mut exclusive);
    assert!(
        stamp_of(&exclusive).is_some(),
        "the strict loop is the control"
    );
}

/// `i = i + 2` skips every other slot, so the copy is not a prefix at all; the
/// unit stride is the control.
#[test]
fn test_realloc_idiom_copy_loop_with_a_stride_other_than_one_is_refused() {
    let mut strided = copy_while(false);
    if let HirStmtKind::While(w) = &mut strided.kind {
        if let HirStmtKind::Expression(bump_expr) = &mut w.body.stmts[1].kind {
            if let HirExprKind::Assign(assign) = &mut bump_expr.kind {
                if let HirExprKind::ArithBinary(add) = &mut assign.value.kind {
                    *add.rhs = int(2);
                }
            }
        }
    }
    let mut block = idiom(strided);
    rewrite_block(&mut block);
    assert_untouched(&block, "`i = i + 2` skips every other slot");

    let mut unit = idiom(copy_while(false));
    rewrite_block(&mut unit);
    assert!(stamp_of(&unit).is_some(), "the unit stride is the control");
}

/// `dst[i + 1] = src[i]` writes one slot ahead of the counter, so the copy does
/// not carry the prefix `realloc` keeps; `dst[i] = src[i]` is the control.
#[test]
fn test_realloc_idiom_copy_loop_storing_one_slot_ahead_is_refused() {
    let succ = expr(
        HirType::I64,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Add,
            lhs: Box::new(counter()),
            rhs: Box::new(int(1)),
            unified_ty: HirType::I64,
            signedness: Default::default(),
            exactness: Default::default(),
        }),
    );
    let mut ahead = copy_while(false);
    if let HirStmtKind::While(w) = &mut ahead.kind {
        if let HirStmtKind::Expression(store) = &mut w.body.stmts[0].kind {
            if let HirExprKind::Assign(assign) = &mut store.kind {
                if let HirLValue::Index { idx, .. } = &mut assign.target {
                    **idx = succ;
                }
            }
        }
    }
    let mut block = idiom(ahead);
    rewrite_block(&mut block);
    assert_untouched(&block, "the store lands one slot past the counter");

    let mut aligned = idiom(copy_while(false));
    rewrite_block(&mut aligned);
    assert!(
        stamp_of(&aligned).is_some(),
        "the aligned store is the control"
    );
}

/// The `while` copy reads from a buffer other than the one freed, so the bytes
/// `realloc` keeps are not the bytes the loop carried; the copy from the freed
/// buffer is the control.
#[test]
fn test_realloc_idiom_copy_loop_reading_another_buffer_is_refused() {
    let mut other = idiom(copy_while_between(self_data(), local(7), false));
    rewrite_block(&mut other);
    assert_untouched(&other, "the loop reads a buffer that is not the one freed");

    let mut freed = idiom(copy_while(false));
    rewrite_block(&mut freed);
    assert!(
        stamp_of(&freed).is_some(),
        "the copy of the freed buffer is the control"
    );
}

/// `let t = new; copy t <- t; free t; t = t`: the place is re-pointed at the
/// buffer it already holds, so there is no second block for `realloc` to move and
/// the free that the fold deletes would release the only copy. The distinct-place
/// publication is the control.
#[test]
fn test_realloc_idiom_publishing_a_buffer_over_itself_is_refused() {
    let self_publish = HirStmt::new(
        HirStmtKind::Expression(expr(
            arr_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(2)),
                value: Box::new(local(2)),
            }),
        )),
        sp(),
    );
    let mut block = HirBlock::new(
        vec![
            bind_alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            array_copy(local(2), local(2)),
            free_of(local(2), ArrayElementCleanup::None),
            self_publish,
        ],
        sp(),
    );
    rewrite_block(&mut block);
    assert!(
        stamp_of(&block).is_none(),
        "a place re-pointed to the buffer it holds names one block, not two"
    );
    assert_eq!(block.stmts.len(), 4, "nothing is deleted");

    let mut distinct = published_idiom(bulk_copy_into_temp());
    rewrite_block(&mut distinct);
    assert!(
        stamp_of(&distinct).is_some(),
        "publishing a distinct buffer is the control"
    );
}

// ── The decision journal ────────────────────────────────────────────

/// The id the first allocation of a fixture carries, so a line can be told to
/// name it.
const ALLOC_NODE: u32 = 5;

/// Give the allocation of `block` the id [`ALLOC_NODE`].
fn name_allocation(block: &mut HirBlock) {
    for st in &mut block.stmts {
        let value = match &mut st.kind {
            HirStmtKind::Expression(e) => match &mut e.kind {
                HirExprKind::Assign(a) => Some(&mut *a.value),
                _ => None,
            },
            HirStmtKind::VariableDecl(d) => d.init.as_mut(),
            _ => None,
        };
        if let Some(value) = value {
            if matches!(value.kind, HirExprKind::NewArray(_)) {
                value.id = HirNodeId::new(ALLOC_NODE);
            }
        }
    }
}

/// Rewrite `block` with a recorder live and hand back what was filed.
fn journalled(block: &mut HirBlock) -> Vec<Decision> {
    name_allocation(block);
    let recording = recorder().expect("a fresh thread is not recording");
    rewrite_block(block);
    recording.take()
}

/// The one line a candidate block files.
fn the_line(mut log: Vec<Decision>) -> Decision {
    assert_eq!(log.len(), 1, "one block, one line: {log:?}");
    log.remove(0)
}

/// `block` is refused for `blocker`, filed under its allocation.
fn assert_refused_for(mut block: HirBlock, blocker: Blocker) {
    let line = the_line(journalled(&mut block));
    assert_eq!(line.outcome, Outcome::Declined(blocker), "{line:?}");
    assert_eq!(line.subject, Subject::ReallocFusion);
    assert_eq!(line.node, Some(HirNodeId::new(ALLOC_NODE)));
    assert_eq!(line.pass, "realloc_idiom");
    assert!(stamp_of(&block).is_none(), "a refusal stamps nothing");
}

/// The overwritten spelling whose checked copy counts to a local the window
/// between the allocation and the copy writes.
fn checked_copy_whose_count_moves() -> HirBlock {
    let checks = CopyChecks {
        read: BoundsCheckPolicy::Checked,
        ..PROVEN
    };
    let count = expr(HirType::I64, HirExprKind::Local(LocalId::new(5)));
    let mut copy = copy_while_checked(self_data(), local(0), false, checks);
    if let HirStmtKind::While(w) = &mut copy.kind {
        if let HirExprKind::CmpBinary(c) = &mut w.condition.kind {
            *c.rhs = count;
        }
    }
    let write_count = HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(5)),
                value: Box::new(int(16)),
            }),
        )),
        sp(),
    );
    let mut block = idiom(copy);
    block.stmts.insert(2, write_count);
    block
}

#[test]
fn test_journal_overwritten_grow_files_the_fold_rule() {
    let mut block = idiom(bulk_copy());
    let line = the_line(journalled(&mut block));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::GrowCopyFoldedIntoRealloc)
    );
    assert_eq!(line.subject, Subject::ReallocFusion);
    assert_eq!(line.node, Some(HirNodeId::new(ALLOC_NODE)));
    assert_eq!(line.pass, "realloc_idiom");
    assert!(line.detail.contains("proven"), "{}", line.detail);
    assert!(stamp_of(&block).is_some());
}

#[test]
fn test_journal_published_grow_files_the_fold_rule() {
    let mut block = published_idiom(bulk_copy_into_temp());
    let line = the_line(journalled(&mut block));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::GrowCopyFoldedIntoRealloc)
    );
    assert_eq!(line.node, Some(HirNodeId::new(ALLOC_NODE)));
}

#[test]
fn test_journal_guarded_copy_says_one_comparison_stands_in_front() {
    let guarded = RangeCopy {
        checks: CopyChecks {
            write: BoundsCheckPolicy::Checked,
            ..PROVEN
        },
        ..range_copy()
    };
    let mut block = idiom(copy_for_of(guarded));
    let line = the_line(journalled(&mut block));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::GrowCopyFoldedIntoRealloc)
    );
    assert!(line.detail.contains("guarded"), "{}", line.detail);
}

#[test]
fn test_journal_block_without_a_grow_shape_names_both_spellings() {
    let block = HirBlock::new(
        vec![
            bind_alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            free_field(),
        ],
        sp(),
    );
    assert_refused_for(block, Blocker::NoRecognisedGrowShape);
}

#[test]
fn test_journal_release_that_tears_down_elements_names_the_cleanup() {
    let block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            bulk_copy(),
            free_old(ArrayElementCleanup::RefcountDec(
                None,
                RefcountAtomicity::Atomic,
            )),
        ],
        sp(),
    );
    assert_refused_for(block, Blocker::ReleaseCarriesElementCleanup);
}

#[test]
fn test_journal_overwritten_allocation_in_another_tier_names_the_tier() {
    let block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::HugeAlloc, DataInit::Unzeroed),
            bulk_copy(),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    assert_refused_for(block, Blocker::AllocationTierCannotRealloc);
}

#[test]
fn test_journal_published_allocation_in_another_tier_names_the_tier() {
    let block = HirBlock::new(
        vec![
            bind_alloc_stmt(HirAllocStrategy::HugeAlloc, DataInit::Unzeroed),
            bulk_copy_into_temp(),
            free_field(),
            publish(),
        ],
        sp(),
    );
    assert_refused_for(block, Blocker::AllocationTierCannotRealloc);
}

#[test]
fn test_journal_copy_that_starts_at_an_offset_names_the_prefix_premise() {
    let block = idiom(array_copy_from(2, self_data(), local(0)));
    assert_refused_for(block, Blocker::CopyNotALeadingPrefix);
}

#[test]
fn test_journal_grow_without_a_copy_names_the_prefix_premise() {
    let block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    assert_refused_for(block, Blocker::CopyNotALeadingPrefix);
}

#[test]
fn test_journal_copy_loop_with_an_unproven_counter_names_the_counter() {
    let block = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            copy_while(false),
            free_old(ArrayElementCleanup::None),
        ],
        sp(),
    );
    assert_refused_for(block, Blocker::CopyCounterNotProvenZero);
}

#[test]
fn test_journal_call_between_allocation_and_copy_names_the_adjacency() {
    let call = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(1),
            name: "n".into(),
            ty: HirType::I64,
            init: Some(expr(
                HirType::I64,
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(FunctionId::new(9)),
                    args: Vec::new(),
                    callee_span: sp(),
                    effect: Default::default(),
                }),
            )),
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let block = HirBlock::new(
        vec![
            bind_alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            call,
            bulk_copy_into_temp(),
            free_field(),
            publish(),
        ],
        sp(),
    );
    assert_refused_for(block, Blocker::ReplacementAllocationNotAdjacent);
}

#[test]
fn test_journal_checked_copy_with_a_moving_count_names_the_count() {
    assert_refused_for(
        checked_copy_whose_count_moves(),
        Blocker::CheckedCountMovesBeforeTheAllocation,
    );
}

#[test]
fn test_journal_old_buffer_named_after_the_release_names_the_buffer() {
    let mut block = idiom(bulk_copy());
    block
        .stmts
        .push(HirStmt::new(HirStmtKind::Expression(local(0)), sp()));
    assert_refused_for(block, Blocker::OldBufferStillNamed);
}

/// A block that never allocated an array, or never released one, was no
/// candidate: nothing is filed for it.
#[test]
fn test_journal_block_that_does_not_both_allocate_and_release_files_nothing() {
    let mut without_release = HirBlock::new(
        vec![
            decl_old(),
            alloc_stmt(HirAllocStrategy::LibcMalloc, DataInit::Unzeroed),
            bulk_copy(),
        ],
        sp(),
    );
    assert!(journalled(&mut without_release).is_empty());

    let mut without_allocation =
        HirBlock::new(vec![decl_old(), free_old(ArrayElementCleanup::None)], sp());
    assert!(journalled(&mut without_allocation).is_empty());
}

/// The journal reads the finding the rewrite is taken from: the same fixtures
/// fold, or stay whole, with a recorder open or not.
#[test]
fn test_journal_rewrite_is_unchanged_by_recording() {
    let fixtures: [fn() -> HirBlock; 4] = [
        || idiom(bulk_copy()),
        || published_idiom(bulk_copy_into_temp()),
        || idiom(array_copy_from(2, self_data(), local(0))),
        checked_copy_whose_count_moves,
    ];
    for fixture in fixtures {
        let mut quiet = fixture();
        rewrite_block(&mut quiet);
        let mut noisy = fixture();
        let _log = journalled(&mut noisy);
        assert_eq!(stamp_of(&quiet).is_some(), stamp_of(&noisy).is_some());
        assert_eq!(quiet.stmts.len(), noisy.stmts.len());
    }
}
