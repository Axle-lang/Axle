//! Prove the alignment of an address a body's bindings hold, so a raw index
//! access can state it.
//!
//! An address is a multiple of a power of two when the storage it names starts
//! on that boundary and every offset added to it is one too. Three sources sema
//! can see start on one: a `malloc`-family allocation
//! ([`allocation_is_aligned`] names the tiers, which align to
//! `limits::ALLOCATION_ALIGN`), a `Shared<T>` handle (its payload follows a
//! header in a block the shared allocator aligns), and the slot of a scalar
//! binding (laid out at that scalar's own width).
//!
//! A pointer reinterpretation carries the proof unchanged — under opaque
//! pointers it is the same address — and `&x` is the address of `x`'s slot.
//!
//! An index adds `i·sizeof(T)`, a multiple of `T`'s alignment, so `base +
//! i·stride` is a multiple of `gcd(align(base), stride)` whatever `i` is.
//!
//! A pointer that arrives as a parameter, a field, a call result or an `i64`
//! carries no such proof: nothing in the function bounds its low bits. An access
//! this module cannot prove keeps the default byte alignment — every shape it
//! does not recognise costs an optimisation and claims nothing false.
//!
//! Entry: [`AlignedBases::of`] reads a body once.
//!
//! Exit: [`AlignedBases::index_alignment`] answers the alignment proven for one
//! index access, or `None`. The consumer is `hir_analyses::access_bytes`, which
//! stamps `AccessBytes::ReinterpretedAligned` from it.

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ProvenAlign};
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{ExprWrite, HirExpr, HirExprKind, HirLValue, RootBinding};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

/// What one body's declarations prove about the alignment of its bindings.
#[derive(Debug, Default)]
pub(super) struct AlignedBases {
    /// The declared type of each local, so the width of a slot whose address is
    /// taken, and the stride an index steps by, can be answered.
    types: HashMap<LocalId, HirType>,
    /// The alignment proven for each binding that holds an address.
    aligns: HashMap<LocalId, ProvenAlign>,
    /// Bindings the body writes after their declaration, or whose address it
    /// hands out: their value is not the initialiser's.
    rebound: HashSet<LocalId>,
}

impl AlignedBases {
    /// Read `body` once: its declarations' types, the bindings it rebinds or
    /// whose address it takes, and the alignment each remaining address-binding
    /// holds.
    pub(super) fn of(body: &HirBlock) -> Self {
        let mut bases = Self::default();
        bases.begin_body(body);
        walk_hir_block(&mut bases, body);
        bases
    }

    /// Open `body`: forget the previous body's bindings (a local id means
    /// nothing in another) and find which bindings of this one are rebound.
    pub(super) fn begin_body(&mut self, body: &HirBlock) {
        let mut writes = SlotWrites::default();
        writes.visit_block(body);
        self.types.clear();
        self.aligns.clear();
        self.rebound = writes.rebound;
    }

    /// Record `decl`'s type, and note it when it binds an address this function
    /// proved aligned.
    ///
    /// A binding the body never rebinds holds its initialiser's value for as
    /// long as it lives, which is what lets a later use inherit the
    /// initialiser's alignment. An element write through a pointer (`p[i] = v`)
    /// is not a rebinding: the slot still holds the same address.
    pub(super) fn record_decl(&mut self, decl: &HirVariableDecl) {
        self.types.insert(decl.local, decl.ty.clone());
        if self.rebound.contains(&decl.local) {
            return;
        }
        let Some(init) = &decl.init else {
            return;
        };
        let holds_an_address = decl.ty.is_dynamic_array() || decl.ty.is_raw_pointer();
        if holds_an_address {
            if let Some(align) = self.pointer_align(init) {
                self.aligns.insert(decl.local, align);
            }
        }
    }

    /// The alignment proven for an element access `receiver[idx]`.
    ///
    /// The index never narrows the answer by more than the step it takes: the
    /// address is a multiple of the greatest divisor the base and the step
    /// share, so every `base + i·stride` lands on it whatever `i` is.
    pub(super) fn index_alignment(&self, receiver: &HirExpr) -> Option<ProvenAlign> {
        let base = self.pointer_align(receiver)?;
        let step = receiver
            .ty
            .peel_pointer()
            .and_then(scalar_bytes)
            .unwrap_or(1);
        ProvenAlign::from_bytes(gcd(base.bytes(), step))
    }

    /// The alignment proven for the address the pointer value `expr` holds, or
    /// `None` when nothing in the expression proves one.
    fn pointer_align(&self, expr: &HirExpr) -> Option<ProvenAlign> {
        // The one alignment a *type* states: a `Shared<T>` handle points into a
        // block the shared allocator aligns, whatever the payload type asks for.
        if let Some(align) = expr.ty.loaded_pointer_alignment() {
            return Some(align);
        }
        match &expr.kind {
            // A `malloc`-family buffer starts on the allocation boundary.
            HirExprKind::NewArray(alloc) if allocation_is_aligned(alloc.strategy) => {
                ProvenAlign::from_bytes(limits::ALLOCATION_ALIGN)
            }

            // A pointer reinterpretation under opaque pointers is the same
            // address, so whatever proved the operand's alignment proves this
            // one's.
            HirExprKind::Cast(c) if c.kind == CastKind::Reinterpret => self.pointer_align(&c.expr),

            // `&x` is the address of `x`'s storage.
            HirExprKind::AddrOf(place) => self.place_align(place),

            // `*q` names a place whose address IS the value of `q`, so
            // re-addressing it asks the same question of the pointer.
            HirExprKind::Deref(inner) => self.pointer_align(inner),
            HirExprKind::Local(id) => self.aligns.get(id).copied(),
            _ => None,
        }
    }

    /// The alignment of the storage `place` names.
    fn place_align(&self, place: &HirExpr) -> Option<ProvenAlign> {
        match &place.kind {
            // A scalar binding is laid out at its own width, so the address of
            // its slot is a multiple of that width. A record's fields are
            // addressed through the target's layout, which sema does not own, so
            // nothing is stated for them.
            HirExprKind::Local(id) => self
                .types
                .get(id)
                .and_then(scalar_bytes)
                .and_then(ProvenAlign::from_bytes),
            HirExprKind::Deref(inner) => self.pointer_align(inner),
            _ => None,
        }
    }
}

impl HirVisit for AlignedBases {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.record_decl(decl);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The locals a body writes as a whole — assigned, compounded, stepped, or
/// whose address is taken (the root of an `&` operand, conservatively).
///
/// The classification is [`HirExprKind::write`]'s, exhaustive over expression
/// kinds, so a new kind that writes a binding cannot be missed here.
#[derive(Default)]
struct SlotWrites {
    rebound: HashSet<LocalId>,
}

impl HirVisit for SlotWrites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr.kind.write() {
            Some(ExprWrite::Place(HirLValue::Local(id))) => {
                self.rebound.insert(*id);
            }
            Some(ExprWrite::AddrOf(inner)) => {
                if let Some(RootBinding::Local(id)) = inner.root_binding() {
                    self.rebound.insert(id);
                }
            }
            Some(ExprWrite::Place(_)) | None => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The byte width of a scalar type — the stride a pointer to it steps by, and
/// the alignment a slot of it is laid out at.
///
/// `None` for a type whose width is the target's record layout to decide, which
/// is not sema's to own. A one-byte scalar is answered `Some(1)` rather than
/// dropped: it is a real step, and it is the step that leaves an index aligned
/// to nothing.
fn scalar_bytes(ty: &HirType) -> Option<u32> {
    if let Some(bytes) = ty.storage_size_bytes() {
        return u32::try_from(bytes).ok();
    }
    match ty {
        // A handle and a borrow are one word on every target this back end
        // emits for.
        HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_) => Some(POINTER_BYTES),
        // The primitives were answered by `storage_size_bytes` above; the
        // `Bounded` arm only serves exhaustiveness, a bounded type being answered
        // there through its base integer.
        HirType::Bounded { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Ptr(_)
        | HirType::Unit
        | HirType::Array { .. }
        | HirType::Nullable(_)
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }
}

/// What a pointer-shaped handle occupies.
const POINTER_BYTES: u32 = 8;

/// The greatest divisor two byte counts share.
///
/// The divisor is the fact, not the base alignment: `p[i]` is `p + i·step`, so
/// its address is a multiple of `gcd(align(p), step)` at every `i`, and `i = 1`
/// attains exactly that divisor — a proof written as the base alignment alone
/// would overstate every access the step does not preserve.
fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Whether an array allocated under `strategy` starts at a multiple of
/// [`limits::ALLOCATION_ALIGN`]. Only the `malloc` family carries that
/// guarantee. The stack tier is excluded: an alloca is aligned to its element
/// type. So is the arena bump: it rounds the cursor to the object's own ABI
/// alignment so small leaves pack at their natural stride, which is not 16. The
/// shared allocator aligns its payload block too, but that proof travels the
/// `Shared<T>` type ([`HirType::loaded_pointer_alignment`]), not an allocation
/// node.
fn allocation_is_aligned(strategy: HirAllocStrategy) -> bool {
    match strategy {
        HirAllocStrategy::LibcUnzeroed
        | HirAllocStrategy::LibcZeroed
        | HirAllocStrategy::HugeUnzeroed
        | HirAllocStrategy::HugeZeroed => true,
        HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StackAlloca
        | HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::StdlibFfiHandle => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{DataInit, Mutability};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::ArraySize;

    use axle_hir::expr::{HirAssignExpr, HirCallExpr, HirCallTarget, HirCastExpr, HirNewArray};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use super::*;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), ty, kind)
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        expr(ty, HirExprKind::Local(LocalId::new(id)))
    }

    fn literal(value: i128) -> HirExpr {
        expr(HirType::I32, HirExprKind::IntLiteral(value))
    }

    fn pointer_to(elem: HirType) -> HirType {
        HirType::Ptr(Some(Box::new(elem)))
    }

    fn bytes_array() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Dynamic,
        }
    }

    fn malloc(strategy: HirAllocStrategy) -> HirExpr {
        expr(
            bytes_array(),
            HirExprKind::NewArray(HirNewArray {
                elem: HirType::I8,
                count: Box::new(literal(64)),
                strategy,
                count_proof: Box::default(),
                data_init: DataInit::default(),
                supersedes: None,
                confinement: Default::default(),
            }),
        )
    }

    fn reinterpret_as(to: HirType, operand: HirExpr) -> HirExpr {
        expr(
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                signedness: Default::default(),
                expr: Box::new(operand),
                to,
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        )
    }

    fn decl(local: u32, ty: HirType, mutability: Mutability, init: HirExpr) -> HirVariableDecl {
        HirVariableDecl {
            local: LocalId::new(local),
            name: format!("v{local}"),
            ty,
            init: Some(init),
            mutability,
        }
    }

    /// `let buf = new i8[64]; let words : ptr<elem> = buf as ptr<elem>;` —
    /// local 0 is the buffer and local 1 the typed pointer.
    fn bases_with_words(elem: HirType) -> AlignedBases {
        let mut bases = AlignedBases::default();
        bases.record_decl(&decl(
            0,
            bytes_array(),
            Mutability::Immutable,
            malloc(HirAllocStrategy::LibcUnzeroed),
        ));
        bases.record_decl(&decl(
            1,
            pointer_to(elem.clone()),
            Mutability::Immutable,
            reinterpret_as(pointer_to(elem), local(0, bytes_array())),
        ));
        bases
    }

    fn words(elem: HirType) -> HirExpr {
        local(1, pointer_to(elem))
    }

    /// The claim is the element size and takes no index: every `base + i·size`
    /// is a multiple of it, for a literal, an unknown local or `i * 3 + 1`.
    #[test]
    fn test_index_alignment_is_the_element_size() {
        let narrow = bases_with_words(HirType::U32);
        assert_eq!(
            narrow.index_alignment(&words(HirType::U32)),
            Some(ProvenAlign::Four)
        );
        let wide = bases_with_words(HirType::U64);
        assert_eq!(
            wide.index_alignment(&words(HirType::U64)),
            Some(ProvenAlign::Eight)
        );
    }

    /// An element of one byte has nothing to claim, and neither has a pointer
    /// whose buffer this function did not allocate.
    #[test]
    fn test_index_alignment_claims_nothing_without_a_proof() {
        let bytes = bases_with_words(HirType::I8);
        assert_eq!(bytes.index_alignment(&words(HirType::I8)), None);

        let unseen = AlignedBases::default();
        assert_eq!(unseen.index_alignment(&words(HirType::U32)), None);

        let untyped = bases_with_words(HirType::U32);
        let bare = local(1, HirType::Ptr(None));
        assert_eq!(untyped.index_alignment(&bare), None);
    }

    /// A body that rebinds a pointer binding, or hands out its address, loses
    /// the proof for it; a binding it only writes *through* keeps it.
    #[test]
    fn test_begin_body_withdraws_rebound_bindings() {
        let words_ty = pointer_to(HirType::U32);
        let stamp = |statement: HirExpr| {
            let body = HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Expression(statement),
                    Span::dummy(),
                )],
                Span::dummy(),
            );
            let mut bases = AlignedBases::default();
            bases.begin_body(&body);
            bases.record_decl(&decl(
                1,
                words_ty.clone(),
                Mutability::Mutable,
                reinterpret_as(words_ty.clone(), malloc(HirAllocStrategy::LibcUnzeroed)),
            ));
            bases.index_alignment(&words(HirType::U32))
        };

        let reassign = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(local(7, words_ty.clone())),
            }),
        );
        assert_eq!(stamp(reassign), None, "a rebound pointer states nothing");

        let address_taken = expr(
            HirType::Unit,
            HirExprKind::AddrOf(Box::new(local(1, words_ty.clone()))),
        );
        assert_eq!(stamp(address_taken), None, "an escaped slot states nothing");

        let element_write = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(words(HirType::U32)),
                    idx: Box::new(literal(0)),
                    idx_signedness: Default::default(),
                    check: Default::default(),
                    len_source: Default::default(),
                    bytes: Default::default(),
                },
                value: Box::new(literal(5)),
            }),
        );
        assert_eq!(
            stamp(element_write),
            Some(ProvenAlign::Four),
            "writing through the pointer leaves the pointer itself alone"
        );
    }

    /// The stack tier and a binding that merely names a pointer-shaped value
    /// fail to establish a base.
    #[test]
    fn test_record_decl_refuses_what_it_cannot_prove() {
        let words_ty = pointer_to(HirType::U32);

        let mut stack = AlignedBases::default();
        stack.record_decl(&decl(
            0,
            bytes_array(),
            Mutability::Immutable,
            malloc(HirAllocStrategy::StackAlloca),
        ));
        stack.record_decl(&decl(
            1,
            words_ty.clone(),
            Mutability::Immutable,
            reinterpret_as(words_ty.clone(), local(0, bytes_array())),
        ));
        assert_eq!(stack.index_alignment(&words(HirType::U32)), None);

        let mut copy = AlignedBases::default();
        copy.record_decl(&decl(
            1,
            words_ty.clone(),
            Mutability::Immutable,
            local(7, words_ty),
        ));
        assert_eq!(copy.index_alignment(&words(HirType::U32)), None);
    }

    /// Exactly the `malloc`-family tiers promise the allocation alignment: the
    /// arena bump packs at the object's own alignment, so a base from it must
    /// not carry the claim. The `malloc` arm is the non-vacuity half.
    #[test]
    fn test_allocation_is_aligned_only_for_the_malloc_family() {
        for aligned in [
            HirAllocStrategy::LibcUnzeroed,
            HirAllocStrategy::LibcZeroed,
            HirAllocStrategy::HugeUnzeroed,
            HirAllocStrategy::HugeZeroed,
        ] {
            assert!(allocation_is_aligned(aligned), "{aligned:?}");
        }
        for unaligned in [
            HirAllocStrategy::ArenaBump,
            HirAllocStrategy::StackAlloca,
            HirAllocStrategy::SharedAlloc,
            HirAllocStrategy::StdlibFfiHandle,
        ] {
            assert!(!allocation_is_aligned(unaligned), "{unaligned:?}");
        }
    }

    /// A pointer derived from an arena allocation proves nothing, where the
    /// same derivation from `malloc` proves the element size.
    #[test]
    fn test_arena_bump_base_states_no_alignment() {
        let words_ty = pointer_to(HirType::U32);
        let mut arena = AlignedBases::default();
        arena.record_decl(&decl(
            0,
            bytes_array(),
            Mutability::Immutable,
            malloc(HirAllocStrategy::ArenaBump),
        ));
        arena.record_decl(&decl(
            1,
            words_ty.clone(),
            Mutability::Immutable,
            reinterpret_as(words_ty, local(0, bytes_array())),
        ));
        assert_eq!(arena.index_alignment(&words(HirType::U32)), None);
    }

    /// A pointer reinterpretation of a `Shared<T>` handle carries the shared
    /// allocator's alignment — the type states it, no allocation node is needed.
    #[test]
    fn test_shared_handle_carries_the_shared_allocation_alignment() {
        let shared = HirType::HeapShared(Box::new(HirType::U32));
        let words_ty = pointer_to(HirType::U32);
        let mut bases = AlignedBases::default();
        bases.record_decl(&decl(
            0,
            words_ty.clone(),
            Mutability::Immutable,
            reinterpret_as(words_ty.clone(), local(1, shared)),
        ));
        assert_eq!(
            bases.index_alignment(&local(0, words_ty)),
            Some(ProvenAlign::Four)
        );
    }

    /// A pointer built from the address of a scalar slot inherits that slot's
    /// width, and a pointer built from an integer inherits nothing.
    #[test]
    fn test_slot_address_carries_the_scalar_width() {
        let words_ty = pointer_to(HirType::I64);
        let slot_address = expr(
            words_ty.clone(),
            HirExprKind::AddrOf(Box::new(local(0, HirType::I64))),
        );

        let mut bases = AlignedBases::default();
        bases.record_decl(&decl(0, HirType::I64, Mutability::Immutable, literal(0)));
        bases.record_decl(&decl(
            1,
            words_ty.clone(),
            Mutability::Immutable,
            reinterpret_as(words_ty.clone(), slot_address),
        ));
        assert_eq!(
            bases.index_alignment(&local(1, words_ty)),
            Some(ProvenAlign::Eight)
        );
    }

    /// `&*q` names the storage `q` points at, so it is `q`'s address and the
    /// alignment `q` proved carries over to it.
    #[test]
    fn test_index_alignment_follows_a_reborrow_through_a_proven_pointer() {
        let words_ty = pointer_to(HirType::U32);
        let mut bases = bases_with_words(HirType::U32);
        let reborrow = expr(
            words_ty.clone(),
            HirExprKind::AddrOf(Box::new(expr(
                HirType::U32,
                HirExprKind::Deref(Box::new(words(HirType::U32))),
            ))),
        );
        bases.record_decl(&decl(2, words_ty.clone(), Mutability::Immutable, reborrow));
        assert_eq!(
            bases.index_alignment(&local(2, words_ty)),
            Some(ProvenAlign::Four)
        );
    }

    /// A call's result is a pointer this body did not allocate, so nothing about
    /// its low bits is stated.
    #[test]
    fn test_index_alignment_of_a_call_result_states_nothing() {
        let words_ty = pointer_to(HirType::U32);
        let call = expr(
            words_ty.clone(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let mut bases = AlignedBases::default();
        bases.record_decl(&decl(1, words_ty, Mutability::Immutable, call));
        assert_eq!(bases.index_alignment(&words(HirType::U32)), None);
    }
}
