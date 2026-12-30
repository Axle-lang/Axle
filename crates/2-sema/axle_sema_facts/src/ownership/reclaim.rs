//! Unique-owner move predicates shared by the two reassignment-reclaim
//! analyses inside `hir_passes::drop_insertion` (`field_plan` for fields,
//! `local_reclaim` for locals).
//!
//! Both must answer the same questions to prove that freeing the value a
//! slot currently holds is safe: is a right-hand side a **unique fresh
//! owner** (so overwriting the slot displaces a distinct allocation), and
//! is a local a **clean single-owner temp** (so a move of it into a slot
//! transfers sole ownership; that proof is `clean_move_ins`)?
//!
//! Keeping the predicates here keeps the two analyses in lock-step — a
//! divergence would leak in one and risk a double free in the other.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{EnumPayloadDrop, HirType};

use axle_hir::expr::{
    HirCallTarget, HirExpr, HirExprKind, HirFieldInit, HirStructInit, StorageOrigin,
};

pub use crate::ownership::clean_move_ins::{clean_move_in_locals, CleanMoveIns};
use crate::ownership::huge_tier;
use crate::ownership::literal_block::fills_a_buffer_it_allocated;

/// `true` when `expr` is an array allocation `alloc_routing` will route to
/// the **huge (mmap) tier** — a `new T[N]` / `T[N](v)` whose
/// *statically-constant* total byte size reaches the threshold. Such a
/// buffer is released by `__axle_runtime_huge_free` (munmap), not `libc
/// free`.
///
/// The **local** reclaim (`drop_insertion`) frees through the
/// declaration-derived `DropArray` plan, whose tier is fixed at the local's
/// first allocation — so a local reassigned across the threshold would free an
/// mmap buffer with the wrong (libc) plan (heap corruption). A slot with any
/// statically-huge assigned value is therefore disqualified.
///
/// (The field reclaim's `FreeArray` cleanup reads the buffer header and
/// dispatches per value at runtime, so it does not need this gate.)
///
/// The condition is [`huge_tier::constant_payload_is_huge`], the same function
/// `alloc_routing` routes by, so the two cannot drift. A *variable* count
/// routes to libc and is correctly NOT flagged.
pub fn is_huge_tier_alloc(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::NewArray(m) => huge_tier::new_array_routes_to_huge_tier(m),
        // A headered repeat is always the libc heap: the router never sends it
        // to the huge tier, so the reclaim must not refuse its free.
        HirExprKind::ArrayRepeat {
            value,
            count,
            headered,
            ..
        } => {
            !*headered && huge_tier::constant_payload_is_huge(count, value.ty.storage_size_bytes())
        }
        _ => false,
    }
}

/// `true` when `expr` produces a fresh, singly-owned heap value — the safe
/// right-hand side of a move-in store, and the storage a binding initialised
/// with it acquired here. A call result (no owned-array producer analysis
/// exists) and a bare read are excluded.
///
/// A `?:`, `match` or `??` of fresh objects is one too, when no arm is anything
/// else than `null` or a fresh object: see `branch_yields_fresh_objects`.
///
/// `ArrayConcat` belongs here for the same reason the others do, and its
/// absence is what a missing entry costs: a concat allocates a new
/// header-bearing buffer through the same path `new T[n]` uses, and the
/// binding it initialises owns it. Left out, that binding stated no origin,
/// its claim came back `Claim::Unproven`, and neither the array nor the
/// per-element refcount decrements at its teardown were ever emitted — a leak
/// no exit code can see.
pub fn is_fresh_owned_alloc(expr: &HirExpr) -> bool {
    is_fresh_owned_alloc_with(expr, &NoTemps)
}

/// What a caller knows about the locals of the function it is asking about.
///
/// Lowering does not hand a producer straight to the place that will own it:
/// it parks the value in a temp first (`let t = concat(a, b); S { t: t }`), so
/// a literal's field reads a **local** and the expression alone no longer says
/// the buffer was fresh. A caller holding the function can say; one holding
/// only the expression cannot, and answers [`NoTemps`].
pub trait FreshTemps {
    /// `true` when `local` is a binding this body initialised with a fresh
    /// owned allocation, that nothing else reads, and that owes no release of
    /// its own — so the value it holds is free to be taken over.
    fn is_sole_use_fresh(&self, local: LocalId) -> bool;

    /// `true` when a value of type `ty` holds no storage anyone releases: an
    /// enum without a payload, a struct of plain data.
    ///
    /// `User(id)` spells those and a struct holding a buffer alike, so an
    /// expression alone cannot tell them apart and the default is `false`:
    /// the read is taken for a borrowed resource and the literal around it
    /// states no origin. That direction costs the release of the literal's
    /// other fields; a wrong `true` would release storage its owner releases
    /// again.
    fn owns_nothing(&self, _ty: &HirType) -> bool {
        false
    }

    /// `true` when a call to `target` is proven to hand its caller a value
    /// nothing else names.
    ///
    /// Asked of a call sitting in a literal's field: the result has no name of
    /// its own, so the literal is its only holder. The default is `false`,
    /// which leaves the literal with no origin and its fields unreleased.
    fn call_hands_over(&self, _target: &HirCallTarget) -> bool {
        false
    }
}

/// The answer of a caller that holds no function: nothing is known, so nothing
/// is followed. Every reading through [`is_fresh_owned_alloc`] gets this, so the
/// `Local` arm of [`is_fresh_owned_alloc_with`] is inert for it.
pub struct NoTemps;

impl FreshTemps for NoTemps {
    fn is_sole_use_fresh(&self, _local: LocalId) -> bool {
        false
    }
}

/// [`is_fresh_owned_alloc`], with what the caller knows about the temps a
/// lowering introduced between a producer and the place that takes it over.
pub fn is_fresh_owned_alloc_with(expr: &HirExpr, temps: &dyn FreshTemps) -> bool {
    // A cast over a producer is the same storage under another type: the
    // widening to `T | null` that a nullable slot's initialiser carries.
    let expr = expr.peel_casts();
    match expr.storage_origin() {
        StorageOrigin::Object(_)
        | StorageOrigin::ZeroedBuffer
        | StorageOrigin::ArrayLiteral(_)
        | StorageOrigin::ArrayRepeat
        | StorageOrigin::ArrayConcat
        | StorageOrigin::StringConcat => true,
        StorageOrigin::Branch => branch_yields_fresh_objects(expr, temps),
        // A struct literal is fresh only when the storage its fields hold was
        // allocated here too: the value itself has no header and no counter, so
        // "fresh" can only mean every pointer inside it was obtained at this
        // expression. Judged here rather than at each reader — `returns_fresh`
        // asks it of a return path, `origin_of` of a `let`,
        // `is_safe_move_in` of a store — because a literal built over a
        // **borrowed** buffer is not fresh for any of them, and answering by the
        // shape alone made it fresh for all three: the caller then released a
        // buffer its real owner released again.
        StorageOrigin::StructLiteral(literal) => {
            LiteralTakeover::of(literal, temps).takes_every_field()
        }

        // An enum value is inline, so it is fresh when every payload operand it
        // takes over is: a scalar owns nothing and is not asked, a `Shared<T>`
        // payload is a counted reference `refcount_balance` pairs with the
        // enum's release, and every other owning operand must be storage this
        // expression obtained. One borrowed operand refuses the whole value,
        // because releasing the enum would free what its real owner frees.
        StorageOrigin::EnumLiteral(payload) => payload
            .iter()
            .filter(|operand| operand.ty.enum_payload_owns_resource())
            .all(|operand| enum_payload_operand_is_fresh(operand, temps)),

        // The temp between the producer and its taker. `NoTemps` answers
        // `false`, so this arm is inert for every caller that holds only an
        // expression — and it is the whole reason a struct literal built the
        // ordinary way could not state an origin.
        StorageOrigin::LocalRead(id) => temps.is_sole_use_fresh(id),
        StorageOrigin::FrameObject
        | StorageOrigin::SharedObject
        | StorageOrigin::ShareOfOwned
        | StorageOrigin::Environment
        | StorageOrigin::Call(_)
        | StorageOrigin::Awaited
        | StorageOrigin::Launch
        | StorageOrigin::TupleLiteral
        | StorageOrigin::Block(_)
        | StorageOrigin::Cast
        | StorageOrigin::Null
        | StorageOrigin::StringLiteral
        | StorageOrigin::ParamRead(_)
        | StorageOrigin::Projection
        | StorageOrigin::Unshared
        | StorageOrigin::WeakShare
        | StorageOrigin::OtherRead
        | StorageOrigin::NoStorage => false,
    }
}

/// Which owning fields of a struct literal it takes over and which it only
/// carries, by flattened field index.
///
/// The one per-field answer the readers of a literal share: the release of a
/// `let` (a literal that carries nothing is fresh), the value positions (a
/// taken field leaves by the field door, a carried one goes where the literal
/// goes) and the field plan (a carried field holds a value its own owner
/// releases, so a store into it must not release what it displaces).
///
/// A field that can hold no storage anyone releases (a scalar, a `Shared<T>`,
/// a value the caller vouches owns nothing) is in neither list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiteralTakeover {
    /// The fields whose value the literal is the only holder of.
    pub taken: Vec<FieldIndex>,
    /// The fields whose value another owner keeps releasing.
    pub carried: Vec<FieldIndex>,
}

impl LiteralTakeover {
    /// Split `literal`'s owning fields by [`field_value_is_fresh`], asked with
    /// what the caller knows about its temps.
    pub fn of(literal: &HirStructInit, temps: &dyn FreshTemps) -> LiteralTakeover {
        let (taken, carried): (Vec<&HirFieldInit>, Vec<&HirFieldInit>) = literal
            .fields
            .iter()
            .filter(|f| f.value.ty.can_carry_storage() && !temps.owns_nothing(&f.value.ty))
            .partition(|f| field_value_is_fresh(&f.value, temps));
        LiteralTakeover {
            taken: taken.iter().map(|f| f.index).collect(),
            carried: carried.iter().map(|f| f.index).collect(),
        }
    }

    /// `true` when the literal carries no field for another owner: what it
    /// holds was all obtained at it.
    pub fn takes_every_field(&self) -> bool {
        self.carried.is_empty()
    }
}

/// `true` when an owning payload operand of an enum constructor leaves the enum
/// its only holder.
pub fn enum_payload_operand_is_fresh(operand: &HirExpr, temps: &dyn FreshTemps) -> bool {
    match operand.ty.enum_payload_drop() {
        // The constructor takes a strong reference of its own (`refcount_balance`
        // co-owns a read, a fresh `share new` starts the count at one), and the
        // enum's release gives exactly that one back.
        EnumPayloadDrop::SharedDec => true,
        EnumPayloadDrop::StringFree
        | EnumPayloadDrop::Object(_)
        | EnumPayloadDrop::WeakDec
        | EnumPayloadDrop::DynArray
        | EnumPayloadDrop::None => field_value_is_fresh(operand, temps),
    }
}

/// The one rule for a value that picks among several: it is a fresh owner when
/// every arm yields `null` or storage `arm_is_fresh` vouches for.
///
/// One borrowed arm refuses the whole value, because releasing what the branch
/// yields would free the borrowed arm's real owner a second time. A `??` is the
/// same shape: its left side is a place somebody else holds unless it is fresh
/// itself, and then it is judged like any arm.
fn branch_is_fresh(branch: &HirExpr, arm_is_fresh: impl Fn(&HirExpr) -> bool) -> bool {
    let Some(arms) = branch.value_children() else {
        return false;
    };
    arms.into_iter().all(|arm| {
        let arm = arm.peel_casts();
        matches!(arm.storage_origin(), StorageOrigin::Null) || arm_is_fresh(arm)
    })
}

/// [`branch_is_fresh`] for a value that is itself an owned object: at least one
/// arm is a fresh `new T(..)` (or another branch of the same kind), and none is
/// anything else.
///
/// Arrays, concatenations and strings are left out: their tier is a per-site
/// routing decision (a stack frame, the arena, the libc heap, the huge pages),
/// and a single release plan cannot be right for arms that may differ in it.
fn branch_yields_fresh_objects(branch: &HirExpr, temps: &dyn FreshTemps) -> bool {
    let yields_object = branch.value_children().is_some_and(|arms| {
        arms.into_iter()
            .any(|arm| !matches!(arm.peel_casts().storage_origin(), StorageOrigin::Null))
    });
    yields_object
        && branch_is_fresh(branch, |arm| match arm.storage_origin() {
            StorageOrigin::Object(_) => true,
            StorageOrigin::Block(block) => block.result.as_deref().is_some_and(|tail| {
                let tail = tail.peel_casts();
                let yields_an_object = matches!(
                    tail.storage_origin(),
                    StorageOrigin::Object(_) | StorageOrigin::Branch
                );
                yields_an_object && is_fresh_owned_alloc_with(tail, temps)
            }),
            StorageOrigin::Branch => is_fresh_owned_alloc_with(arm, temps),
            StorageOrigin::ZeroedBuffer
            | StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat
            | StorageOrigin::FrameObject
            | StorageOrigin::SharedObject
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::Environment
            | StorageOrigin::Call(_)
            | StorageOrigin::Awaited
            | StorageOrigin::Launch
            | StorageOrigin::StructLiteral(_)
            | StorageOrigin::EnumLiteral(_)
            | StorageOrigin::TupleLiteral
            | StorageOrigin::Cast
            | StorageOrigin::Null
            | StorageOrigin::StringLiteral
            | StorageOrigin::LocalRead(_)
            | StorageOrigin::ParamRead(_)
            | StorageOrigin::Projection
            | StorageOrigin::Unshared
            | StorageOrigin::WeakShare
            | StorageOrigin::OtherRead
            | StorageOrigin::NoStorage => false,
        })
}

/// `true` when `value`, written into a struct literal's field, is storage the
/// literal is the only holder of: a fresh allocation, the block an array
/// literal lowers to, or the unnamed result of a call proven to hand it over.
///
/// A string literal is static storage: nobody obtained it and nobody releases
/// it, so it says nothing about the literal's other fields. The destructor
/// leaves such a field alone, since a `string` field is released only when
/// every store into it writes an owned producer.
///
/// The one answer to "does the literal take this field over", and to whether a
/// later store into a field the literal carried takes that field over
/// (`drop_insertion::walk::carried_fields`). A field it does
/// not take over is a value it only carries: it goes where the literal goes,
/// and its own owner keeps releasing it. The release side
/// (`drop_insertion::bindings::value_positions`) asks it with the body's
/// temps, the escape walk with [`NoTemps`]; since temps only turn answers to
/// `true`, every field the escape walk pins to the heap is one the release
/// side hands to the literal.
pub fn field_value_is_fresh(value: &HirExpr, temps: &dyn FreshTemps) -> bool {
    let peeled = value.peel_casts();
    match peeled.storage_origin() {
        StorageOrigin::Call(call) => temps.call_hands_over(&call.target),
        StorageOrigin::StringLiteral => true,
        // A value chosen between nothing and storage obtained here, which is
        // how a nullable field is duplicated: every arm leaves the literal the
        // only holder of what it yields.
        StorageOrigin::Branch => branch_is_fresh(peeled, |arm| field_value_is_fresh(arm, temps)),
        StorageOrigin::Block(_) => fills_a_buffer_it_allocated(peeled),
        StorageOrigin::Object(_)
        | StorageOrigin::FrameObject
        | StorageOrigin::SharedObject
        | StorageOrigin::ShareOfOwned
        | StorageOrigin::Environment
        | StorageOrigin::ZeroedBuffer
        | StorageOrigin::ArrayLiteral(_)
        | StorageOrigin::ArrayRepeat
        | StorageOrigin::ArrayConcat
        | StorageOrigin::StringConcat
        | StorageOrigin::Awaited
        | StorageOrigin::Launch
        | StorageOrigin::StructLiteral(_)
        | StorageOrigin::EnumLiteral(_)
        | StorageOrigin::TupleLiteral
        | StorageOrigin::Cast
        | StorageOrigin::Null
        | StorageOrigin::LocalRead(_)
        | StorageOrigin::ParamRead(_)
        | StorageOrigin::Projection
        | StorageOrigin::Unshared
        | StorageOrigin::WeakShare
        | StorageOrigin::OtherRead
        | StorageOrigin::NoStorage => is_fresh_owned_alloc_with(value, temps),
    }
}

/// `true` when storing `value` into an owned slot moves in a unique owner:
/// a fresh allocation, a clean single-owner temp local, or `null`, which moves
/// in nothing: the store only empties the slot.
///
/// A widening cast (`T` into a `T | null` slot) is the same storage under
/// another type, so it is read through.
pub fn is_safe_move_in(value: &HirExpr, clean: &HashSet<LocalId>) -> bool {
    let value = value.peel_casts();
    match &value.kind {
        HirExprKind::NullLiteral => true,
        HirExprKind::Local(id) => clean.contains(id),
        _ => is_fresh_owned_alloc(value),
    }
}

/// The argument operands of an allocation-constructor expression — `new C(a)`
/// (`HeapAlloc`), a stack / shared / arena `new` — which the constructed
/// object may retain (an `own` ctor parameter stored into an owned field). A
/// candidate passed here escapes into the new object exactly like an
/// aggregate operand, so every reclaim escape scanner must treat these as
/// aliasing positions. `None` for a non-allocation expression.
pub fn ctor_alloc_args(expr: &HirExpr) -> Option<&[HirExpr]> {
    match &expr.kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            Some(&a.args)
        }
        HirExprKind::ArenaAlloc(a) => Some(&a.args),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::positions::VariantIndex;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, HirAllocStrategy};

    use axle_hir::expr::{CallEffect, HirCallExpr, HirLValue, HirNewArray};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::ownership::retention::OwnershipFacts;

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

    #[test]
    fn test_is_huge_tier_alloc_flags_only_constant_huge_arrays() {
        // 3 MB of i8 (constant) → huge (mmap) tier → flagged (must never be
        // reclaimed by the libc-tier free).
        assert!(is_huge_tier_alloc(&new_array(expr(
            HirExprKind::IntLiteral(3_000_000)
        ))));
        // 16 bytes → libc tier → not flagged.
        assert!(!is_huge_tier_alloc(&new_array(expr(
            HirExprKind::IntLiteral(16)
        ))));
        // A dynamic count routes to LibcUnzeroed (freed by libc), never huge.
        assert!(!is_huge_tier_alloc(&new_array(expr(HirExprKind::Local(
            LocalId::new(0)
        )))));
        // A non-array allocation is never the huge array tier.
        assert!(!is_huge_tier_alloc(&expr(HirExprKind::ArrayInit(vec![]))));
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
            HirExprKind::StructInit(axle_hir::expr::HirStructInit {
                ty: TypeId::new(1),
                name_span: Span::dummy(),
                fields: values
                    .into_iter()
                    .enumerate()
                    .map(|(position, value)| axle_hir::expr::HirFieldInit {
                        index: FieldIndex::at(position),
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
        assert!(is_fresh_owned_alloc(&enum_ctor(vec![object])));
    }

    #[test]
    fn test_an_enum_ctor_without_an_owning_operand_is_fresh() {
        assert!(is_fresh_owned_alloc(&enum_ctor(vec![])));
        let scalar = typed(HirExprKind::IntLiteral(1), HirType::I32);
        assert!(is_fresh_owned_alloc(&enum_ctor(vec![scalar])));
    }

    #[test]
    fn test_an_enum_ctor_over_a_borrowed_object_is_not_fresh() {
        assert!(!is_fresh_owned_alloc(&enum_ctor(vec![read_local(
            object_ty()
        )])));
    }

    #[test]
    fn test_an_enum_ctor_with_one_borrowed_operand_among_fresh_ones_is_not_fresh() {
        let object = heap_object();
        assert!(!is_fresh_owned_alloc(&enum_ctor(vec![
            object,
            read_local(HirType::String),
        ])));
    }

    #[test]
    fn test_an_enum_ctor_over_a_shared_read_is_fresh_because_the_count_is_balanced() {
        let shared = HirType::HeapShared(Box::new(HirType::User(TypeId::new(2))));
        assert!(is_fresh_owned_alloc(&enum_ctor(vec![read_local(shared)])));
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
        assert!(is_fresh_owned_alloc(&concat));
        assert!(is_fresh_owned_alloc(&struct_lit(vec![concat])));
    }

    #[test]
    fn test_a_read_string_field_still_disqualifies_a_literal() {
        // The other direction of the same arm: a `string` a literal was handed
        // is somebody else's, and adding the producer must not have widened
        // that.
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![read_local(
            HirType::String
        )])));
    }

    #[test]
    fn test_struct_literal_with_no_fields_is_fresh() {
        // Nothing to own, so nothing can have come from elsewhere. The empty
        // literal is what a struct whose fields all default is written as.
        assert!(is_fresh_owned_alloc(&struct_lit(vec![])));
    }

    #[test]
    fn test_struct_literal_of_scalars_only_is_fresh() {
        let lit = struct_lit(vec![
            typed(HirExprKind::IntLiteral(1), HirType::I32),
            typed(HirExprKind::BoolLiteral(true), HirType::Bool),
            typed(HirExprKind::FloatLiteral(1.5), HirType::F64),
        ]);
        assert!(is_fresh_owned_alloc(&lit), "no field names heap storage");
    }

    #[test]
    fn test_struct_literal_over_a_fresh_array_is_fresh() {
        assert!(is_fresh_owned_alloc(&struct_lit(vec![fresh_array()])));
    }

    #[test]
    fn test_struct_literal_over_a_read_local_is_not_fresh() {
        // The buffer belongs to whoever the local got it from. Releasing it
        // here frees what that owner frees again.
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![read_local(
            dyn_array_ty()
        )])));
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
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![call])));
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
        assert!(!is_fresh_owned_alloc(&lit));
    }

    /// The literal of `struct_lit`, which every test builds as a `StructInit`.
    fn literal_of(lit: &HirExpr) -> &axle_hir::expr::HirStructInit {
        match &lit.kind {
            HirExprKind::StructInit(literal) => literal,
            _ => panic!("struct_lit builds a struct literal"),
        }
    }

    #[test]
    fn test_a_literal_taking_one_field_and_carrying_another_splits_its_fields() {
        let lit = struct_lit(vec![fresh_array(), read_local(dyn_array_ty())]);
        let takeover = LiteralTakeover::of(literal_of(&lit), &NoTemps);
        assert_eq!(
            takeover.taken,
            [FieldIndex::new(0)],
            "the fresh buffer is the literal's"
        );
        assert_eq!(
            takeover.carried,
            [FieldIndex::new(1)],
            "the read buffer stays its owner's"
        );
        assert!(!takeover.takes_every_field());
    }

    #[test]
    fn test_a_literal_split_leaves_out_the_fields_that_own_nothing() {
        // A scalar copies a number and a `Shared<T>` is balanced by its count:
        // neither is a value the literal takes or carries.
        let lit = struct_lit(vec![
            read_local(HirType::I32),
            fresh_array(),
            read_local(HirType::HeapShared(Box::new(HirType::I32))),
            read_local(HirType::String),
        ]);
        let takeover = LiteralTakeover::of(literal_of(&lit), &NoTemps);
        assert_eq!(takeover.taken, [FieldIndex::new(1)]);
        assert_eq!(takeover.carried, [FieldIndex::new(3)]);
    }

    #[test]
    fn test_a_literal_of_fresh_fields_carries_nothing() {
        let lit = struct_lit(vec![fresh_array(), fresh_array()]);
        let takeover = LiteralTakeover::of(literal_of(&lit), &NoTemps);
        assert_eq!(takeover.taken, [FieldIndex::new(0), FieldIndex::new(1)]);
        assert!(takeover.takes_every_field());
    }

    #[test]
    fn test_the_borrowed_field_is_found_wherever_it_sits() {
        // First, middle and last -- a scan that stopped early would pass two
        // of these three.
        for position in 0..3usize {
            let mut values = vec![fresh_array(), fresh_array(), fresh_array()];
            values[position] = read_local(dyn_array_ty());
            assert!(
                !is_fresh_owned_alloc(&struct_lit(values)),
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
        assert!(is_fresh_owned_alloc(&lit));
    }

    /// A caller that vouches for one type as owning nothing.
    struct OwnsNothing {
        vouched_for: HirType,
    }

    impl FreshTemps for OwnsNothing {
        fn is_sole_use_fresh(&self, _local: LocalId) -> bool {
            false
        }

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
        assert!(is_fresh_owned_alloc_with(&lit, &knows_the_type));
    }

    #[test]
    fn test_a_read_of_an_unvouched_user_value_still_disqualifies() {
        // The control: with no caller vouching for the type, a `User` read may
        // be a struct naming somebody else's buffer.
        let unknown = HirType::User(TypeId::new(7));
        let lit = struct_lit(vec![fresh_array(), read_local(unknown)]);
        assert!(!is_fresh_owned_alloc(&lit));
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
        assert!(!is_fresh_owned_alloc_with(&lit, &knows_the_type));
    }

    #[test]
    fn test_a_string_literal_field_does_not_disqualify() {
        // Static storage beside a fresh buffer: the buffer is still this
        // literal's to release.
        let text = typed(
            HirExprKind::StringLiteral(axle_hir_core::ids::StringId::new(0)),
            HirType::String,
        );
        assert!(is_fresh_owned_alloc(&struct_lit(vec![fresh_array(), text])));
    }

    /// `{ let t = <init>; t }` — what an array literal of pointers lowers to
    /// when `init` allocates the buffer.
    fn block_yielding_a_temp(init: HirExpr) -> HirExpr {
        let temp = LocalId::new(9);
        let ty = dyn_array_ty();
        let declare = HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: temp,
                name: "t".into(),
                ty: ty.clone(),
                init: Some(init),
                mutability: axle_common::Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let mut block = HirBlock::new(vec![declare], Span::dummy());
        block.result = Some(Box::new(typed(HirExprKind::Local(temp), ty.clone())));
        typed(HirExprKind::Block(Box::new(block)), ty)
    }

    #[test]
    fn test_a_field_built_by_a_literal_block_does_not_disqualify() {
        let literal = block_yielding_a_temp(fresh_array());
        assert!(is_fresh_owned_alloc(&struct_lit(vec![literal])));
    }

    #[test]
    fn test_a_block_yielding_a_borrowed_buffer_disqualifies() {
        // The control: the block's value is a temp over somebody else's
        // buffer, so the literal holding it obtained nothing.
        let alias = block_yielding_a_temp(read_local(dyn_array_ty()));
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![alias])));
    }

    #[test]
    fn test_a_block_that_also_parks_its_buffer_disqualifies() {
        // The shape of a literal with one statement more: the buffer is stored
        // somewhere besides the slots it fills, so the block's value has a
        // second holder.
        let HirExprKind::Block(mut block) = block_yielding_a_temp(fresh_array()).kind else {
            panic!("the helper builds a block");
        };
        block
            .stmts
            .push(HirStmt::new(HirStmtKind::Return(None), Span::dummy()));
        let parked = typed(HirExprKind::Block(block), dyn_array_ty());
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![parked])));
    }

    #[test]
    fn test_a_field_chosen_between_null_and_a_fresh_buffer_does_not_disqualify() {
        let choice = |otherwise: HirExpr| {
            typed(
                HirExprKind::Ternary(axle_hir::expr::HirConditional {
                    cond: Box::new(typed(HirExprKind::BoolLiteral(true), HirType::Bool)),
                    then_expr: Box::new(typed(HirExprKind::NullLiteral, dyn_array_ty())),
                    else_expr: Box::new(otherwise),
                }),
                dyn_array_ty(),
            )
        };
        assert!(is_fresh_owned_alloc(&struct_lit(vec![choice(
            fresh_array()
        )])));
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![choice(
            read_local(dyn_array_ty())
        )])));
    }

    #[test]
    fn test_nested_struct_literal_is_asked_of_its_own_fields() {
        let inner_fresh = struct_lit(vec![fresh_array()]);
        assert!(is_fresh_owned_alloc(&struct_lit(vec![inner_fresh])));
    }

    #[test]
    fn test_a_borrowed_buffer_two_levels_down_is_found() {
        // The recursion is the point: a nested literal is judged by the same
        // rule, so a borrowed leaf cannot hide behind a fresh-looking shell.
        let inner_borrowed = struct_lit(vec![read_local(dyn_array_ty())]);
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![inner_borrowed])));
    }

    #[test]
    fn test_a_borrowed_buffer_three_levels_down_is_found() {
        let leaf = struct_lit(vec![read_local(dyn_array_ty())]);
        let mid = struct_lit(vec![leaf]);
        let outer = struct_lit(vec![fresh_array(), mid]);
        assert!(!is_fresh_owned_alloc(&outer));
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
                is_fresh_owned_alloc(&lit),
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
        assert!(is_fresh_owned_alloc(&struct_lit(vec![field])));
    }

    #[test]
    fn test_a_string_field_is_asked_like_any_other_owner() {
        // `string` names heap storage, so a literal holding one is fresh only
        // when that string was produced here. A read is somebody else's.
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![read_local(
            HirType::String
        )])));
    }

    #[test]
    fn test_a_nullable_owner_is_seen_through() {
        // `names_heap_storage` peels `Nullable`: a nullable owner still owns
        // what it holds when it holds something, so the field is asked.
        let borrowed = read_local(HirType::Nullable(Box::new(dyn_array_ty())));
        assert!(!is_fresh_owned_alloc(&struct_lit(vec![borrowed])));
    }

    #[test]
    fn test_a_refcounted_field_does_not_disqualify() {
        // A `Shared<T>` is off the release ledger -- its aliases are balanced
        // one-for-one by `refcount_balance`, not released once -- so a literal
        // holding one is not made unfresh by it.
        let shared = read_local(HirType::HeapShared(Box::new(HirType::I32)));
        assert!(is_fresh_owned_alloc(&struct_lit(vec![shared])));
    }

    #[test]
    fn test_a_static_size_array_field_does_not_disqualify() {
        // A static array is stored inline: the parent's storage is its
        // storage, and there is no separate buffer to have come from anywhere.
        let inline = read_local(HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        });
        assert!(is_fresh_owned_alloc(&struct_lit(vec![inline])));
    }

    #[test]
    fn test_a_wide_literal_scans_every_field() {
        // Sixteen fresh fields and one read, last. A predicate that sampled
        // rather than scanned would pass this.
        let mut values: Vec<HirExpr> = (0..16).map(|_| fresh_array()).collect();
        values.push(read_local(dyn_array_ty()));
        assert!(!is_fresh_owned_alloc(&struct_lit(values)));
    }

    #[test]
    fn test_a_wide_literal_of_owners_stays_fresh() {
        let values: Vec<HirExpr> = (0..16).map(|_| fresh_array()).collect();
        assert!(is_fresh_owned_alloc(&struct_lit(values)));
    }

    #[test]
    fn test_is_fresh_owned_alloc_accepts_allocations_rejects_reads_and_calls() {
        // An allocation expression is a fresh unique owner.
        assert!(is_fresh_owned_alloc(&expr(HirExprKind::ArrayInit(vec![]))));
        // A bare read and a call result are not provably fresh/unique.
        assert!(!is_fresh_owned_alloc(&expr(HirExprKind::Local(
            LocalId::new(0)
        ))));
        assert!(!is_fresh_owned_alloc(&expr(HirExprKind::Call(
            HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }
        ))));
    }

    #[test]
    fn test_is_safe_move_in_local_requires_membership_in_clean_set() {
        let clean = HashSet::from([LocalId::new(7)]);
        // A fresh alloc is always a safe move-in, regardless of the clean set.
        assert!(is_safe_move_in(
            &expr(HirExprKind::ArrayInit(vec![])),
            &clean
        ));
        // A local is a safe move-in only when it is a proven clean temp.
        assert!(is_safe_move_in(
            &expr(HirExprKind::Local(LocalId::new(7))),
            &clean
        ));
        assert!(!is_safe_move_in(
            &expr(HirExprKind::Local(LocalId::new(8))),
            &clean
        ));
    }

    // -- The per-program table of clean move-in temps ------------------

    const FRESH: LocalId = LocalId::new(0);
    const ALIAS: LocalId = LocalId::new(1);

    fn declare(local: LocalId, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: format!("l{}", local),
                ty: HirType::I8,
                init: Some(init),
                mutability: axle_common::Mutability::Immutable,
            }),
            Span::dummy(),
        )
    }

    fn body_of(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        }
    }

    /// `let l0 = new i8[4];` — a fresh allocation nothing else names.
    fn lone_fresh_temp() -> HirFunction {
        body_of(vec![declare(
            FRESH,
            new_array(expr(HirExprKind::IntLiteral(4))),
        )])
    }

    /// `let l0 = new i8[4]; let l1 = l0;` — the second binding aliases the
    /// first, which is therefore no sole owner.
    fn aliased_temp() -> HirFunction {
        body_of(vec![
            declare(FRESH, new_array(expr(HirExprKind::IntLiteral(4)))),
            declare(ALIAS, expr(HirExprKind::Local(FRESH))),
        ])
    }

    fn two_body_program() -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(lone_fresh_temp());
        program.push_function(aliased_temp());
        program
    }

    #[test]
    fn test_clean_move_ins_answers_each_body_as_the_per_body_walk_does() {
        let program = two_body_program();
        let ownership = OwnershipFacts::build(&program);
        let table = CleanMoveIns::of(&program, &ownership);
        for f in &program.functions {
            assert_eq!(
                table.in_body(f),
                &clean_move_in_locals(f, &ownership),
                "function {}",
                f.id
            );
        }
    }

    #[test]
    fn test_clean_move_ins_keeps_two_bodies_apart() {
        // Both bodies declare local 0: only the id of the function tells the
        // clean one from the aliased one.
        let program = two_body_program();
        let ownership = OwnershipFacts::build(&program);
        let table = CleanMoveIns::of(&program, &ownership);
        assert!(table.in_body(&program.functions[0]).contains(&FRESH));
        assert!(!table.in_body(&program.functions[1]).contains(&FRESH));
    }

    #[test]
    fn test_clean_move_ins_of_a_function_outside_the_program_is_empty() {
        let program = two_body_program();
        let ownership = OwnershipFacts::build(&program);
        let table = CleanMoveIns::of(&program, &ownership);
        let stranger = HirFunction {
            id: FunctionId::new(99),
            ..lone_fresh_temp()
        };
        assert!(table.in_body(&stranger).is_empty());
    }

    #[test]
    fn test_clean_move_ins_of_an_empty_program_knows_no_body() {
        let program = HirProgram::new();
        let ownership = OwnershipFacts::build(&program);
        let table = CleanMoveIns::of(&program, &ownership);
        assert!(table.in_body(&lone_fresh_temp()).is_empty());
    }

    // -- A heap array literal takes its elements over ------------------

    const SECOND_LITERAL: LocalId = LocalId::new(2);

    fn heap_literal_over(element: LocalId) -> HirExpr {
        expr(HirExprKind::HeapArrayInit {
            elements: vec![expr(HirExprKind::Local(element))],
            strategy: HirAllocStrategy::LibcUnzeroed,
        })
    }

    #[test]
    fn test_clean_move_ins_keeps_a_local_one_heap_literal_takes() {
        let f = body_of(vec![
            declare(FRESH, new_array(expr(HirExprKind::IntLiteral(4)))),
            declare(ALIAS, heap_literal_over(FRESH)),
        ]);
        let ownership = OwnershipFacts::build(&HirProgram::new());
        assert!(clean_move_in_locals(&f, &ownership).contains(&FRESH));
    }

    #[test]
    fn test_clean_move_ins_refuses_a_local_two_heap_literals_take() {
        let f = body_of(vec![
            declare(FRESH, new_array(expr(HirExprKind::IntLiteral(4)))),
            declare(ALIAS, heap_literal_over(FRESH)),
            declare(SECOND_LITERAL, heap_literal_over(FRESH)),
        ]);
        let ownership = OwnershipFacts::build(&HirProgram::new());
        assert!(!clean_move_in_locals(&f, &ownership).contains(&FRESH));
    }

    // -- A move is counted per execution, not per mention --------------

    const INNER: LocalId = LocalId::new(3);

    fn fresh_buffer() -> HirExpr {
        new_array(expr(HirExprKind::IntLiteral(4)))
    }

    /// `*0 = local;` — the value of `local` parked in a slot.
    fn park(local: LocalId) -> HirStmt {
        let store = HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Deref(Box::new(expr(HirExprKind::IntLiteral(0)))),
            value: Box::new(expr(HirExprKind::Local(local))),
        });
        HirStmt::new(HirStmtKind::Expression(expr(store)), Span::dummy())
    }

    /// `local;` — a read that aliases nothing and moves nothing.
    fn read(local: LocalId) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(expr(HirExprKind::Local(local))),
            Span::dummy(),
        )
    }

    fn while_running(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
                condition: expr(HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(body, Span::dummy()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        )
    }

    fn clean_temps_of(stmts: Vec<HirStmt>) -> HashSet<LocalId> {
        let ownership = OwnershipFacts::build(&HirProgram::new());
        clean_move_in_locals(&body_of(stmts), &ownership)
    }

    #[test]
    fn test_clean_move_ins_keeps_a_temp_moved_once_in_straight_line() {
        let clean = clean_temps_of(vec![declare(FRESH, fresh_buffer()), park(FRESH)]);
        assert!(clean.contains(&FRESH));
    }

    #[test]
    fn test_clean_move_ins_refuses_a_move_under_a_loop_the_definition_is_outside_of() {
        let clean = clean_temps_of(vec![
            declare(FRESH, fresh_buffer()),
            while_running(vec![park(FRESH)]),
        ]);
        assert!(!clean.contains(&FRESH));
    }

    #[test]
    fn test_clean_move_ins_keeps_a_temp_defined_and_moved_inside_the_same_loop() {
        let clean = clean_temps_of(vec![while_running(vec![
            declare(INNER, fresh_buffer()),
            park(INNER),
        ])]);
        assert!(clean.contains(&INNER));
    }

    #[test]
    fn test_clean_move_ins_refuses_a_heap_literal_under_a_loop_the_definition_is_outside_of() {
        let clean = clean_temps_of(vec![
            declare(FRESH, fresh_buffer()),
            while_running(vec![declare(ALIAS, heap_literal_over(FRESH))]),
        ]);
        assert!(!clean.contains(&FRESH));
    }

    #[test]
    fn test_clean_move_ins_refuses_a_read_after_the_move() {
        let clean = clean_temps_of(vec![
            declare(FRESH, fresh_buffer()),
            park(FRESH),
            read(FRESH),
        ]);
        assert!(!clean.contains(&FRESH));
    }

    #[test]
    fn test_clean_move_ins_keeps_a_read_before_the_move() {
        let clean = clean_temps_of(vec![
            declare(FRESH, fresh_buffer()),
            read(FRESH),
            park(FRESH),
        ]);
        assert!(clean.contains(&FRESH));
    }

    #[test]
    fn test_clean_move_ins_refuses_a_read_after_a_heap_literal_took_it() {
        let clean = clean_temps_of(vec![
            declare(FRESH, fresh_buffer()),
            declare(ALIAS, heap_literal_over(FRESH)),
            read(FRESH),
        ]);
        assert!(!clean.contains(&FRESH));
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
            HirExprKind::HeapAlloc(axle_hir::expr::HirAllocation {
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
            HirExprKind::Ternary(axle_hir::expr::HirConditional {
                cond: Box::new(typed(HirExprKind::BoolLiteral(true), HirType::Bool)),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }),
            object_ty(),
        )
    }

    fn coalesce_of(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        typed(
            HirExprKind::NullCoalesce(axle_hir::expr::HirNullCoalesce {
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
            .map(|body| axle_hir::expr::HirMatchArm {
                pattern: axle_hir::pattern::HirPattern::Wildcard,
                guard: None,
                body,
                span: Span::dummy(),
            })
            .collect();
        typed(
            HirExprKind::Match(axle_hir::expr::HirMatch {
                scrutinee: Box::new(typed(HirExprKind::IntLiteral(1), HirType::I32)),
                arms,
            }),
            object_ty(),
        )
    }

    #[test]
    fn test_a_ternary_of_two_fresh_objects_is_fresh() {
        assert!(is_fresh_owned_alloc(&ternary_of(
            heap_object(),
            heap_object()
        )));
    }

    #[test]
    fn test_a_ternary_between_null_and_a_fresh_object_is_fresh() {
        assert!(is_fresh_owned_alloc(&ternary_of(
            null_object(),
            heap_object()
        )));
    }

    #[test]
    fn test_a_ternary_with_a_borrowed_arm_is_not_fresh() {
        assert!(!is_fresh_owned_alloc(&ternary_of(
            heap_object(),
            borrowed_object()
        )));
        assert!(!is_fresh_owned_alloc(&ternary_of(
            borrowed_object(),
            heap_object()
        )));
    }

    #[test]
    fn test_a_ternary_of_only_null_yields_no_storage() {
        assert!(!is_fresh_owned_alloc(&ternary_of(
            null_object(),
            null_object()
        )));
    }

    #[test]
    fn test_a_nested_branch_is_asked_arm_by_arm() {
        let nested = ternary_of(heap_object(), ternary_of(null_object(), heap_object()));
        assert!(is_fresh_owned_alloc(&nested));
        let leaking = ternary_of(heap_object(), ternary_of(null_object(), borrowed_object()));
        assert!(!is_fresh_owned_alloc(&leaking));
    }

    #[test]
    fn test_a_match_is_fresh_only_when_every_arm_is() {
        assert!(is_fresh_owned_alloc(&match_of(vec![
            heap_object(),
            heap_object(),
            null_object(),
        ])));
        assert!(!is_fresh_owned_alloc(&match_of(vec![
            heap_object(),
            borrowed_object(),
        ])));
    }

    #[test]
    fn test_a_null_coalesce_over_a_borrowed_place_is_not_fresh() {
        // The left side is read, not made: when it is non-null the coalesce
        // yields the place's own storage.
        assert!(!is_fresh_owned_alloc(&coalesce_of(
            borrowed_object(),
            heap_object()
        )));
        assert!(is_fresh_owned_alloc(&coalesce_of(
            null_object(),
            heap_object()
        )));
        assert!(is_fresh_owned_alloc(&coalesce_of(
            heap_object(),
            heap_object()
        )));
    }

    #[test]
    fn test_a_block_arm_is_judged_by_its_tail() {
        let block = |tail: HirExpr| {
            let mut body = HirBlock::new(Vec::new(), Span::dummy());
            body.result = Some(Box::new(tail));
            typed(HirExprKind::Block(Box::new(body)), object_ty())
        };
        assert!(is_fresh_owned_alloc(&ternary_of(
            block(heap_object()),
            heap_object()
        )));
        assert!(!is_fresh_owned_alloc(&ternary_of(
            block(borrowed_object()),
            heap_object()
        )));
    }

    #[test]
    fn test_a_branch_of_array_literals_stays_unproven() {
        // An array's tier is routed per site, so no single release fits arms
        // that may differ in it.
        assert!(!is_fresh_owned_alloc(&ternary_of(
            fresh_array(),
            fresh_array()
        )));
    }
}
