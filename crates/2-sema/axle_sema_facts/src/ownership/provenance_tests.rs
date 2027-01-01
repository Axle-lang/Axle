//! The provenance walk over hand-built expressions: which shapes a reader that
//! knows nothing of the body may release, and what each premise adds.

use axle_common::{DataInit, Mutability};
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, StringId, TypeId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, HirAllocStrategy};

use axle_hir::expr::{
    CallEffect, HirAllocation, HirAssignExpr, HirCallExpr, HirCallTarget, HirConditional, HirExpr,
    HirExprKind, HirFieldInit, HirLValue, HirMatch, HirMatchArm, HirNewArray, HirNullCoalesce,
    HirStructInit,
};
use axle_hir::pattern::HirPattern;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_ownership::provenance::{StorageProvenance, UnprovenStorage};

use super::{LiteralTakeover, NoPremises, Premises};

/// Whether a reader holding only `expr` may release what it yields.
fn is_made_here(expr: &HirExpr) -> bool {
    NoPremises.provenance_of(expr).made_here()
}

fn taken(takeover: &LiteralTakeover) -> Vec<u32> {
    takeover.taken().map(u32::from).collect()
}

fn carried(takeover: &LiteralTakeover) -> Vec<u32> {
    takeover.carried().map(u32::from).collect()
}

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I8, kind)
}

fn new_array(count: HirExpr) -> HirExpr {
    expr(HirExprKind::NewArray(HirNewArray {
        elem: HirType::I8,
        count: Box::new(count),
        strategy: HirAllocStrategy::LibcUnzeroed,
        count_proof: Box::new(ArrayCountProof {
            check: ArrayCountCheck::None,
            ..Default::default()
        }),
        data_init: DataInit::default(),
        supersedes: None,
        confinement: Default::default(),
    }))
}

// -- A struct literal's freshness -------------------------------
//
// The one question that decides whether a caller may release what a
// struct value holds, and the one whose wrong answer is a **double
// free** rather than a leak. A struct has no header and no counter, so
// nothing about the value says who owns its buffers; the answer is
// whether every pointer inside it was obtained at this expression.
//
// These stress the boundary from both sides deliberately: a shape that
// must stay fresh keeps its release, and a shape that must not is a
// buffer released twice. Answering by the expression's *kind* alone --
// "a `StructInit` is an allocation" -- passed every accepting case below
// and every refusing one too.

/// A dynamic `T[]`, the shape a struct field holds.
fn dyn_array_ty() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

/// An expression of a chosen type, so the field filter sees the type the
/// value really has rather than the helper's default.
fn typed(kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

/// A fresh dynamic array -- the value a field must hold to be releasable.
fn fresh_array() -> HirExpr {
    typed(HirExprKind::ArrayInit(vec![]), dyn_array_ty())
}

/// A struct literal over the given field values, in order.
fn struct_lit(values: Vec<HirExpr>) -> HirExpr {
    typed(
        HirExprKind::StructInit(HirStructInit {
            ty: TypeId::new(1),
            name_span: Span::dummy(),
            fields: values
                .into_iter()
                .enumerate()
                .map(|(i, value)| HirFieldInit {
                    index: FieldIndex::at(i),
                    value,
                    span: Span::dummy(),
                })
                .collect(),
        }),
        HirType::User(TypeId::new(1)),
    )
}

/// A read of a local, at a chosen type -- the canonical *borrowed* value.
fn read_local(ty: HirType) -> HirExpr {
    typed(HirExprKind::Local(LocalId::new(3)), ty)
}

/// An enum value built from `payload`.
fn enum_ctor(payload: Vec<HirExpr>) -> HirExpr {
    typed(
        HirExprKind::EnumCtor {
            enum_ty: TypeId::new(1),
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            payload,
        },
        HirType::User(TypeId::new(1)),
    )
}

#[test]
fn test_an_enum_ctor_over_a_fresh_object_is_fresh() {
    let object = heap_object();
    assert!(is_made_here(&enum_ctor(vec![object])));
}

#[test]
fn test_an_enum_ctor_without_an_owning_operand_is_fresh() {
    assert!(is_made_here(&enum_ctor(vec![])));
    let scalar = typed(HirExprKind::IntLiteral(1), HirType::I32);
    assert!(is_made_here(&enum_ctor(vec![scalar])));
}

#[test]
fn test_an_enum_ctor_over_a_borrowed_object_is_not_fresh() {
    assert!(!is_made_here(&enum_ctor(vec![read_local(object_ty())])));
}

#[test]
fn test_an_enum_ctor_with_one_borrowed_operand_among_fresh_ones_is_not_fresh() {
    let object = heap_object();
    assert!(!is_made_here(&enum_ctor(vec![
        object,
        read_local(HirType::String),
    ])));
}

#[test]
fn test_an_enum_ctor_over_a_shared_read_is_fresh_because_the_count_is_balanced() {
    let shared = HirType::HeapShared(Box::new(HirType::User(TypeId::new(2))));
    assert!(is_made_here(&enum_ctor(vec![read_local(shared)])));
}

#[test]
fn test_a_string_concat_is_a_fresh_allocation() {
    // It mints a new `AxleString` buffer exactly as an array concat mints
    // an array one. Read as not fresh, a value holding one stated no
    // origin and its whole teardown was refused — not only the string's.
    let concat = typed(
        HirExprKind::StringConcat { parts: Vec::new() },
        HirType::String,
    );
    assert!(is_made_here(&concat));
    assert!(is_made_here(&struct_lit(vec![concat])));
}

#[test]
fn test_a_read_string_field_still_disqualifies_a_literal() {
    // The other direction of the same arm: a `string` a literal was handed
    // is somebody else's, and adding the producer must not have widened
    // that.
    assert!(!is_made_here(&struct_lit(vec![read_local(
        HirType::String
    )])));
}

#[test]
fn test_struct_literal_with_no_fields_is_fresh() {
    // Nothing to own, so nothing can have come from elsewhere. The empty
    // literal is what a struct whose fields all default is written as.
    assert!(is_made_here(&struct_lit(vec![])));
}

#[test]
fn test_struct_literal_of_scalars_only_is_fresh() {
    let lit = struct_lit(vec![
        typed(HirExprKind::IntLiteral(1), HirType::I32),
        typed(HirExprKind::BoolLiteral(true), HirType::Bool),
        typed(HirExprKind::FloatLiteral(1.5), HirType::F64),
    ]);
    assert!(is_made_here(&lit), "no field names heap storage");
}

#[test]
fn test_struct_literal_over_a_fresh_array_is_fresh() {
    assert!(is_made_here(&struct_lit(vec![fresh_array()])));
}

#[test]
fn test_struct_literal_over_a_read_local_is_not_fresh() {
    // The buffer belongs to whoever the local got it from. Releasing it
    // here frees what that owner frees again.
    assert!(!is_made_here(&struct_lit(vec![read_local(dyn_array_ty())])));
}

#[test]
fn test_struct_literal_over_a_call_result_is_not_fresh() {
    // A call is where `returns_fresh` has a verdict; this predicate has
    // none, and the direction to be wrong in is towards leaking.
    let call = typed(
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }),
        dyn_array_ty(),
    );
    assert!(!is_made_here(&struct_lit(vec![call])));
}

#[test]
fn test_one_borrowed_field_disqualifies_the_whole_literal() {
    // Freshness is asked of the whole value: a literal that carries one
    // field for another owner is not storage obtained here, whatever it
    // takes over beside it. The per-field split is `LiteralTakeover`'s.
    let lit = struct_lit(vec![
        fresh_array(),
        fresh_array(),
        read_local(dyn_array_ty()),
    ]);
    assert!(!is_made_here(&lit));
}

/// The literal of `struct_lit`, which every test builds as a `StructInit`.
fn literal_of(lit: &HirExpr) -> &HirStructInit {
    match &lit.kind {
        HirExprKind::StructInit(literal) => literal,
        _ => panic!("struct_lit builds a struct literal"),
    }
}

#[test]
fn test_a_literal_taking_one_field_and_carrying_another_splits_its_fields() {
    let lit = struct_lit(vec![fresh_array(), read_local(dyn_array_ty())]);
    let takeover = NoPremises.takeover_of(literal_of(&lit));
    assert_eq!(
        taken(&takeover),
        vec![0],
        "the fresh buffer is the literal's"
    );
    assert_eq!(
        carried(&takeover),
        vec![1],
        "the read buffer stays its owner's"
    );
    assert!(!is_made_here(&lit));
}

#[test]
fn test_a_literal_split_neither_takes_nor_carries_a_scalar_or_a_counted_handle() {
    // A scalar copies a number and a `Shared<T>` is balanced by its count.
    let lit = struct_lit(vec![
        read_local(HirType::I32),
        fresh_array(),
        read_local(HirType::HeapShared(Box::new(HirType::I32))),
        read_local(HirType::String),
    ]);
    let takeover = NoPremises.takeover_of(literal_of(&lit));
    assert_eq!(taken(&takeover), vec![1]);
    assert_eq!(carried(&takeover), vec![3]);
}

#[test]
fn test_a_literal_carrying_beside_a_counted_handle_owes_the_count() {
    let shared = || HirType::HeapShared(Box::new(HirType::I32));
    let handles = [
        shared(),
        HirType::HeapWeak(Box::new(HirType::I32)),
        HirType::Nullable(Box::new(shared())),
    ];
    for handle in handles {
        let lit = struct_lit(vec![read_local(dyn_array_ty()), read_local(handle.clone())]);
        let takeover = NoPremises.takeover_of(literal_of(&lit));
        assert_eq!(carried(&takeover), vec![0], "beside {handle:?}");
        assert!(taken(&takeover).is_empty(), "beside {handle:?}");
        assert!(takeover.owes_a_release(), "beside {handle:?}");
    }
}

#[test]
fn test_a_literal_that_only_carries_owes_no_release() {
    let lit = struct_lit(vec![read_local(dyn_array_ty()), read_local(HirType::I32)]);
    assert!(!NoPremises.takeover_of(literal_of(&lit)).owes_a_release());
    assert!(!LiteralTakeover::default().owes_a_release());
}

#[test]
fn test_a_literal_of_fresh_fields_carries_nothing() {
    let lit = struct_lit(vec![fresh_array(), fresh_array()]);
    let takeover = NoPremises.takeover_of(literal_of(&lit));
    assert_eq!(taken(&takeover), vec![0, 1]);
    assert!(carried(&takeover).is_empty());
}

#[test]
fn test_the_borrowed_field_is_found_wherever_it_sits() {
    // First, middle and last -- a scan that stopped early would pass two
    // of these three.
    for position in 0..3usize {
        let mut values = vec![fresh_array(), fresh_array(), fresh_array()];
        values[position] = read_local(dyn_array_ty());
        assert!(
            !is_made_here(&struct_lit(values)),
            "a borrowed field at index {position} must disqualify"
        );
    }
}

#[test]
fn test_a_scalar_read_does_not_disqualify() {
    // Only fields that *name heap storage* are asked. An `i32` read is a
    // copy of a number and owns nothing, so the literal is still fresh.
    let lit = struct_lit(vec![
        fresh_array(),
        read_local(HirType::I32),
        read_local(HirType::Bool),
    ]);
    assert!(is_made_here(&lit));
}

/// A caller that vouches for one type as owning nothing.
struct OwnsNothing {
    vouched_for: HirType,
}

impl Premises for OwnsNothing {
    fn owns_nothing(&self, ty: &HirType) -> bool {
        *ty == self.vouched_for
    }
}

#[test]
fn test_a_read_of_a_value_owning_nothing_does_not_disqualify() {
    // An enum without a payload, or a struct of numbers, is spelled
    // `User(id)` like a struct holding a buffer. Read out of a place it
    // copies nothing anyone releases, so a caller that knows the type
    // keeps the literal fresh: the buffer beside it is released.
    let tag_only = HirType::User(TypeId::new(7));
    let lit = struct_lit(vec![fresh_array(), read_local(tag_only.clone())]);
    let knows_the_type = OwnsNothing {
        vouched_for: tag_only,
    };
    assert!(knows_the_type.provenance_of(&lit).made_here());
}

#[test]
fn test_a_read_of_an_unvouched_user_value_still_disqualifies() {
    // The control: with no caller vouching for the type, a `User` read may
    // be a struct naming somebody else's buffer.
    let unknown = HirType::User(TypeId::new(7));
    let lit = struct_lit(vec![fresh_array(), read_local(unknown)]);
    assert!(!is_made_here(&lit));
}

#[test]
fn test_vouching_for_one_type_does_not_cover_a_borrowed_buffer() {
    let tag_only = HirType::User(TypeId::new(7));
    let lit = struct_lit(vec![
        read_local(tag_only.clone()),
        read_local(dyn_array_ty()),
    ]);
    let knows_the_type = OwnsNothing {
        vouched_for: tag_only,
    };
    assert!(!knows_the_type.provenance_of(&lit).made_here());
}

#[test]
fn test_a_string_literal_field_does_not_disqualify() {
    // Static storage beside a fresh buffer: the buffer is still this
    // literal's to release.
    let text = typed(
        HirExprKind::StringLiteral(StringId::new(0)),
        HirType::String,
    );
    assert!(is_made_here(&struct_lit(vec![fresh_array(), text])));
}

/// `{ let t = <init>; t }` — what an array literal of pointers lowers to
/// when `init` allocates the buffer.
fn block_yielding_a_temp(init: HirExpr) -> HirExpr {
    block_carrying(init, Vec::new())
}

/// The binding [`block_carrying`] yields.
const CARRIER: LocalId = LocalId::new(9);

/// `{ let t = <init>; <between>; t }`.
fn block_carrying(init: HirExpr, between: Vec<HirStmt>) -> HirExpr {
    let ty = init.ty.clone();
    let declaration = HirStmtKind::VariableDecl(HirVariableDecl {
        local: CARRIER,
        name: "t".to_string(),
        ty: ty.clone(),
        init: Some(init),
        mutability: Mutability::Immutable,
    });
    let mut stmts = vec![HirStmt::new(declaration, Span::dummy())];
    stmts.extend(between);
    let tail = typed(HirExprKind::Local(CARRIER), ty.clone());
    let block = HirBlock::with_result(stmts, tail, Span::dummy());
    typed(HirExprKind::Block(Box::new(block)), ty)
}

/// A statement that hands the binding [`block_carrying`] yields to somebody.
fn read_of_the_carrier() -> HirStmt {
    let read = typed(HirExprKind::Local(CARRIER), object_ty());
    HirStmt::new(HirStmtKind::Expression(read), Span::dummy())
}

#[test]
fn test_a_field_built_by_a_literal_block_does_not_disqualify() {
    let literal = block_yielding_a_temp(fresh_array());
    assert!(is_made_here(&struct_lit(vec![literal])));
}

#[test]
fn test_a_block_yielding_a_borrowed_buffer_disqualifies() {
    // The control: the block's value is a temp over somebody else's
    // buffer, so the literal holding it obtained nothing.
    let alias = block_yielding_a_temp(read_local(dyn_array_ty()));
    assert!(!is_made_here(&struct_lit(vec![alias])));
}

#[test]
fn test_a_block_that_also_parks_its_buffer_disqualifies() {
    // The shape of a literal with one statement more: the buffer is stored
    // somewhere besides the slots it fills, so the block's value has a
    // second holder.
    let parked = block_carrying(fresh_array(), vec![read_of_the_carrier()]);
    assert!(!is_made_here(&struct_lit(vec![parked])));
}

#[test]
fn test_a_field_chosen_between_null_and_a_fresh_buffer_does_not_disqualify() {
    let choice = |otherwise: HirExpr| {
        typed(
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(typed(HirExprKind::BoolLiteral(true), HirType::Bool)),
                then_expr: Box::new(typed(HirExprKind::NullLiteral, dyn_array_ty())),
                else_expr: Box::new(otherwise),
            }),
            dyn_array_ty(),
        )
    };
    assert!(is_made_here(&struct_lit(vec![choice(fresh_array())])));
    assert!(!is_made_here(&struct_lit(vec![choice(read_local(
        dyn_array_ty()
    ))])));
}

#[test]
fn test_nested_struct_literal_is_asked_of_its_own_fields() {
    let inner_fresh = struct_lit(vec![fresh_array()]);
    assert!(is_made_here(&struct_lit(vec![inner_fresh])));
}

#[test]
fn test_a_borrowed_buffer_two_levels_down_is_found() {
    // The recursion is the point: a nested literal is judged by the same
    // rule, so a borrowed leaf cannot hide behind a fresh-looking shell.
    let inner_borrowed = struct_lit(vec![read_local(dyn_array_ty())]);
    assert!(!is_made_here(&struct_lit(vec![inner_borrowed])));
}

#[test]
fn test_a_borrowed_buffer_three_levels_down_is_found() {
    let leaf = struct_lit(vec![read_local(dyn_array_ty())]);
    let mid = struct_lit(vec![leaf]);
    let outer = struct_lit(vec![fresh_array(), mid]);
    assert!(!is_made_here(&outer));
}

#[test]
fn test_every_allocating_field_shape_keeps_a_literal_fresh() {
    // Each producer that allocates a buffer here, as a field value. One
    // missing entry is a binding that states no origin and leaks.
    let shapes = [
        HirExprKind::ArrayInit(vec![]),
        HirExprKind::ArrayConcat {
            segments: Vec::new(),
            strategy: HirAllocStrategy::LibcUnzeroed,
            copy_inc: None,
            atomicity: Default::default(),
        },
    ];
    for kind in shapes {
        let lit = struct_lit(vec![typed(kind, dyn_array_ty())]);
        assert!(
            is_made_here(&lit),
            "an allocating field value keeps the literal fresh"
        );
    }
}

#[test]
fn test_a_new_array_field_keeps_a_literal_fresh() {
    let field = typed(
        new_array(expr(HirExprKind::IntLiteral(4))).kind,
        dyn_array_ty(),
    );
    assert!(is_made_here(&struct_lit(vec![field])));
}

#[test]
fn test_a_string_field_is_asked_like_any_other_owner() {
    // `string` names heap storage, so a literal holding one is fresh only
    // when that string was produced here. A read is somebody else's.
    assert!(!is_made_here(&struct_lit(vec![read_local(
        HirType::String
    )])));
}

#[test]
fn test_a_nullable_owner_is_seen_through() {
    // `names_heap_storage` peels `Nullable`: a nullable owner still owns
    // what it holds when it holds something, so the field is asked.
    let borrowed = read_local(HirType::Nullable(Box::new(dyn_array_ty())));
    assert!(!is_made_here(&struct_lit(vec![borrowed])));
}

#[test]
fn test_a_refcounted_field_does_not_disqualify() {
    // A `Shared<T>` is off the release ledger -- its aliases are balanced
    // one-for-one by `refcount_balance`, not released once -- so a literal
    // holding one is not made unfresh by it.
    let shared = read_local(HirType::HeapShared(Box::new(HirType::I32)));
    assert!(is_made_here(&struct_lit(vec![shared])));
}

#[test]
fn test_a_static_size_array_field_does_not_disqualify() {
    // A static array is stored inline: the parent's storage is its
    // storage, and there is no separate buffer to have come from anywhere.
    let inline = read_local(HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    });
    assert!(is_made_here(&struct_lit(vec![inline])));
}

#[test]
fn test_a_wide_literal_scans_every_field() {
    // Sixteen fresh fields and one read, last. A predicate that sampled
    // rather than scanned would pass this.
    let mut values: Vec<HirExpr> = (0..16).map(|_| fresh_array()).collect();
    values.push(read_local(dyn_array_ty()));
    assert!(!is_made_here(&struct_lit(values)));
}

#[test]
fn test_a_wide_literal_of_owners_stays_fresh() {
    let values: Vec<HirExpr> = (0..16).map(|_| fresh_array()).collect();
    assert!(is_made_here(&struct_lit(values)));
}

#[test]
fn test_an_allocation_is_made_here_and_a_read_or_a_call_is_not() {
    // An allocation expression is a fresh unique owner.
    assert!(is_made_here(&expr(HirExprKind::ArrayInit(vec![]))));
    // A bare read and a call result are not provably fresh/unique.
    assert!(!is_made_here(&expr(HirExprKind::Local(LocalId::new(0)))));
    assert!(!is_made_here(&expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(0)),
        args: vec![],
        callee_span: Span::dummy(),
        effect: Default::default(),
    }))));
}

// -- A branching value's freshness -----------------------------
//
// `c ? new A() : new B()`, a `match`, a `??`: one release is owed for
// whichever arm ran, so every arm must be storage obtained at the value, or
// `null`. One borrowed arm makes the whole value a second holder of its
// real owner's storage.

fn object_ty() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
}

/// `new T()` on the heap, typed as the owned object it yields.
fn heap_object() -> HirExpr {
    typed(
        HirExprKind::HeapAlloc(HirAllocation {
            ty: TypeId::new(1),
            args: vec![],
            strategy: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            escape: Default::default(),
            unwind: Default::default(),
        }),
        object_ty(),
    )
}

fn null_object() -> HirExpr {
    typed(HirExprKind::NullLiteral, object_ty())
}

/// A read of a binding somebody else owns.
fn borrowed_object() -> HirExpr {
    read_local(object_ty())
}

fn ternary_of(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
    typed(
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(typed(HirExprKind::BoolLiteral(true), HirType::Bool)),
            then_expr: Box::new(then_expr),
            else_expr: Box::new(else_expr),
        }),
        object_ty(),
    )
}

fn coalesce_of(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    typed(
        HirExprKind::NullCoalesce(HirNullCoalesce {
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            branchless: false,
        }),
        object_ty(),
    )
}

fn match_of(bodies: Vec<HirExpr>) -> HirExpr {
    let arms = bodies
        .into_iter()
        .map(|body| HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body,
            span: Span::dummy(),
        })
        .collect();
    typed(
        HirExprKind::Match(HirMatch {
            scrutinee: Box::new(typed(HirExprKind::IntLiteral(1), HirType::I32)),
            arms,
        }),
        object_ty(),
    )
}

#[test]
fn test_a_ternary_of_two_fresh_objects_is_fresh() {
    assert!(is_made_here(&ternary_of(heap_object(), heap_object())));
}

#[test]
fn test_a_ternary_between_null_and_a_fresh_object_is_fresh() {
    assert!(is_made_here(&ternary_of(null_object(), heap_object())));
}

#[test]
fn test_a_ternary_with_a_borrowed_arm_is_not_fresh() {
    assert!(!is_made_here(&ternary_of(heap_object(), borrowed_object())));
    assert!(!is_made_here(&ternary_of(borrowed_object(), heap_object())));
}

#[test]
fn test_a_ternary_of_only_null_yields_no_storage() {
    assert!(!is_made_here(&ternary_of(null_object(), null_object())));
}

#[test]
fn test_a_nested_branch_is_asked_arm_by_arm() {
    let nested = ternary_of(heap_object(), ternary_of(null_object(), heap_object()));
    assert!(is_made_here(&nested));
    let leaking = ternary_of(heap_object(), ternary_of(null_object(), borrowed_object()));
    assert!(!is_made_here(&leaking));
}

#[test]
fn test_a_match_is_fresh_only_when_every_arm_is() {
    assert!(is_made_here(&match_of(vec![
        heap_object(),
        heap_object(),
        null_object(),
    ])));
    assert!(!is_made_here(&match_of(vec![
        heap_object(),
        borrowed_object(),
    ])));
}

#[test]
fn test_a_null_coalesce_over_a_borrowed_place_is_not_fresh() {
    // The left side is read, not made: when it is non-null the coalesce
    // yields the place's own storage.
    assert!(!is_made_here(&coalesce_of(
        borrowed_object(),
        heap_object()
    )));
    assert!(is_made_here(&coalesce_of(null_object(), heap_object())));
    assert!(is_made_here(&coalesce_of(heap_object(), heap_object())));
}

#[test]
fn test_a_block_arm_is_judged_by_its_tail() {
    let block = |tail: HirExpr| {
        let mut body = HirBlock::new(Vec::new(), Span::dummy());
        body.result = Some(Box::new(tail));
        typed(HirExprKind::Block(Box::new(body)), object_ty())
    };
    assert!(is_made_here(&ternary_of(
        block(heap_object()),
        heap_object()
    )));
    assert!(!is_made_here(&ternary_of(
        block(borrowed_object()),
        heap_object()
    )));
}

#[test]
fn test_a_branch_of_array_literals_is_released_by_a_slot_and_by_no_name() {
    // An array's tier is routed per site, so no release filed ahead of time fits
    // arms that may differ in it.
    let nested = ternary_of(fresh_array(), ternary_of(null_object(), fresh_array()));
    for choice in [ternary_of(fresh_array(), fresh_array()), nested] {
        assert!(!is_made_here(&choice));
        assert!(NoPremises.provenance_of(&choice).moves_in());
    }
}

#[test]
fn test_a_branch_between_a_new_array_and_a_read_one_moves_nowhere() {
    let read = || read_local(dyn_array_ty());
    let choices = [
        ternary_of(fresh_array(), read()),
        ternary_of(read(), fresh_array()),
        match_of(vec![fresh_array(), fresh_array(), read()]),
        coalesce_of(read(), fresh_array()),
    ];
    for choice in choices {
        assert!(!NoPremises.provenance_of(&choice).moves_in());
    }
}

#[test]
fn test_a_branch_of_texts_moves_nowhere() {
    let joined = || typed(HirExprKind::StringConcat { parts: vec![] }, HirType::String);
    let literal = typed(
        HirExprKind::StringLiteral(StringId::new(0)),
        HirType::String,
    );
    for choice in [
        ternary_of(joined(), joined()),
        ternary_of(joined(), literal),
    ] {
        assert!(!NoPremises.provenance_of(&choice).moves_in());
    }
}

// -- What a premise adds --------------------------------------------
//
// Each premise turns one refusal into a claim, and only the one it is about.

const TEMP: LocalId = LocalId::new(7);
const OWN_PARAM: ParamId = ParamId::new(2);
const MINTING: FunctionId = FunctionId::new(5);

/// A body with one free temp, one `own` parameter and one minting callee.
struct Body;

impl Premises for Body {
    fn of_local(&self, local: LocalId) -> StorageProvenance {
        match local == TEMP {
            true => StorageProvenance::HandedOver,
            false => StorageProvenance::EXISTING,
        }
    }

    fn of_param(&self, param: ParamId) -> StorageProvenance {
        match param == OWN_PARAM {
            true => StorageProvenance::HandedOver,
            false => StorageProvenance::EXISTING,
        }
    }

    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        matches!(target, HirCallTarget::Function(function) if *function == MINTING)
    }
}

fn call_of(function: FunctionId) -> HirExpr {
    typed(
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(function),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }),
        object_ty(),
    )
}

#[test]
fn test_a_premise_turns_one_read_into_a_claim_and_no_other() {
    let temp = typed(HirExprKind::Local(TEMP), object_ty());
    let param = |id| typed(HirExprKind::Param(ParamId::new(id)), object_ty());
    for given_up in [temp, param(u32::from(OWN_PARAM)), call_of(MINTING)] {
        assert_eq!(Body.provenance_of(&given_up), StorageProvenance::HandedOver);
        assert!(!NoPremises.provenance_of(&given_up).moves_in());
    }
    let kept_values = [
        borrowed_object(),
        param(u32::from(OWN_PARAM) + 1),
        call_of(FunctionId::new(6)),
    ];
    for kept in kept_values {
        assert!(!Body.provenance_of(&kept).moves_in());
    }
}

#[test]
fn test_a_choice_between_a_call_and_an_object_is_handed_over() {
    let choice = ternary_of(call_of(MINTING), heap_object());
    assert_eq!(Body.provenance_of(&choice), StorageProvenance::HandedOver);
}

#[test]
fn test_a_literal_built_by_a_call_takes_the_result_over() {
    let literal = struct_lit(vec![call_of(MINTING)]);
    assert!(Body.provenance_of(&literal).moves_in());
    assert!(!NoPremises.provenance_of(&literal).moves_in());
}

#[test]
fn test_a_choice_between_literals_is_a_value_made_here() {
    let literal = || struct_lit(vec![fresh_array()]);
    assert!(is_made_here(&ternary_of(literal(), literal())));
    let carrying = struct_lit(vec![read_local(dyn_array_ty())]);
    assert_eq!(
        NoPremises.provenance_of(&ternary_of(literal(), carrying)),
        StorageProvenance::Unproven(UnprovenStorage::SomeBranchesBorrow)
    );
}

#[test]
fn test_the_block_an_array_literal_lowers_to_is_a_buffer_made_here() {
    assert!(is_made_here(&block_yielding_a_temp(fresh_array())));
    assert!(!is_made_here(&block_yielding_a_temp(read_local(
        dyn_array_ty()
    ))));
}

#[test]
fn test_the_value_of_a_store_already_has_an_owner() {
    // `x = (h.f = new T())`: the slot keeps what it was given.
    let store = typed(
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(heap_object()),
        }),
        object_ty(),
    );
    assert_eq!(Body.provenance_of(&store), StorageProvenance::EXISTING);
}

/// The value is computed ahead of the releases of a block, and a binding carries
/// it past them: it is still what the call handed over.
#[test]
fn test_a_tail_that_only_carries_the_value_is_what_it_was_made_from() {
    let carried = block_carrying(call_of(MINTING), Vec::new());
    assert_eq!(Body.provenance_of(&carried), StorageProvenance::HandedOver);
}

/// A statement that reads the binding may have given it a second holder.
#[test]
fn test_a_tail_another_statement_reads_stays_unproven() {
    let shared = block_carrying(call_of(MINTING), vec![read_of_the_carrier()]);
    assert_eq!(Body.provenance_of(&shared), StorageProvenance::EXISTING);
}
