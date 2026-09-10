//! Unique-owner move predicates shared by the reassignment-reclaim
//! analyses (the field pass `hir_passes::field_reclaim` and the local
//! reclaim inside `hir_passes::drop_insertion`).
//!
//! Both must answer the same questions to prove that freeing the value a
//! slot currently holds is safe: is a right-hand side a **unique fresh
//! owner** (so overwriting the slot displaces a distinct allocation), and
//! is a local a **clean single-owner temp** (so a move of it into a slot
//! transfers sole ownership)? Keeping the predicates here keeps the two
//! analyses in lock-step — a divergence would leak in one and risk a
//! double free in the other.

use std::collections::{HashMap, HashSet};

use axle_common::limits::HUGE_PAGE_MIN_BYTES;
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind,
    HirType, LocalId,
};

use crate::ownership::retention::OwnershipFacts;

/// `true` when `expr` is an array allocation `alloc_routing` will route to
/// the **huge (mmap) tier** — a `malloc<T>(N)` / `T[N](v)` whose
/// *statically-constant* total byte size is `>= HUGE_PAGE_MIN_BYTES`. Such a
/// buffer is released by `__axle_runtime_huge_free` (munmap), not `libc
/// free`. The **local** reclaim (`drop_insertion`) frees through the
/// declaration-derived `DropArray` plan, whose tier is fixed at the local's
/// first allocation — so a local reassigned across the 2 MiB boundary would
/// free an mmap buffer with the wrong (libc) plan (heap corruption). A slot
/// with any statically-huge assigned value is therefore disqualified. (The
/// field reclaim's `FreeArray` cleanup reads the buffer header and dispatches
/// per value at runtime, so it does not need this gate.)
///
/// Mirrors `alloc_routing::strategy::decide_malloc_array`'s huge condition
/// (`const_count × elem_size >= HUGE_PAGE_MIN_BYTES`, the SSOT threshold): a
/// *variable* count routes to `LibcMalloc` (freed by libc, matching the
/// reclaim), so it is correctly NOT flagged. The safety-critical direction
/// is "never under-report huge" — the mirror is exact and the threshold is
/// the shared constant, so it cannot silently drift into a missed huge
/// buffer.
pub fn is_huge_tier_alloc(expr: &HirExpr) -> bool {
    let total = match &expr.kind {
        HirExprKind::MallocArray(m) => const_total_bytes(&m.count, m.elem.storage_size_bytes()),
        HirExprKind::ArrayRepeat { value, count, .. } => {
            const_total_bytes(count, value.ty.storage_size_bytes())
        }
        _ => None,
    };
    total.is_some_and(|t| t >= HUGE_PAGE_MIN_BYTES)
}

/// `count * elem_size` when `count` is a non-negative integer literal and
/// the element size is known; `None` (⇒ not the huge tier) otherwise — the
/// same shape as `alloc_routing::strategy::const_count`.
fn const_total_bytes(count: &HirExpr, elem_size: Option<u64>) -> Option<u64> {
    let c = count
        .as_int_literal()
        .filter(|n| *n >= 0)
        .map(|n| n as u64)?;
    elem_size?.checked_mul(c)
}

/// `true` when `expr` produces a fresh, singly-owned heap value — the safe
/// right-hand side of a move-in store, and the storage a binding initialised
/// with it acquired here. A call result (no owned-array producer analysis
/// exists) and a bare read are excluded.
///
/// `ArrayConcat` belongs here for the same reason the others do, and its
/// absence is what a missing entry costs: a concat allocates a new
/// header-bearing buffer through the same path `malloc<T>(n)` uses, and the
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
    fn is_sole_use_fresh(&self, local: u32) -> bool;
}

/// The answer of a caller that holds no function: nothing is known, so nothing
/// is followed. Every reading through [`is_fresh_owned_alloc`] gets this, which
/// is why adding the local arm changed no existing verdict.
pub struct NoTemps;

impl FreshTemps for NoTemps {
    fn is_sole_use_fresh(&self, _local: u32) -> bool {
        false
    }
}

/// [`is_fresh_owned_alloc`], with what the caller knows about the temps a
/// lowering introduced between a producer and the place that takes it over.
pub fn is_fresh_owned_alloc_with(expr: &HirExpr, temps: &dyn FreshTemps) -> bool {
    match &expr.kind {
        HirExprKind::HeapAlloc(_)
        | HirExprKind::MallocArray(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        // A concatenation mints a new `AxleString` buffer, exactly as an
        // array concat mints a new array one. Its absence read as "not
        // fresh", so a struct literal holding one stated no origin and the
        // value's whole teardown was refused — the field it was written into
        // was not the only thing that leaked.
        | HirExprKind::StringConcat { .. } => true,
        // A struct literal is fresh only when the storage its fields hold was
        // allocated here too. The value itself is not an allocation — a struct
        // has no header and no counter — so "fresh" can only mean that every
        // pointer inside it was obtained at this expression.
        //
        // Judged here rather than at each reader, because the readers disagree
        // about nothing else: `returns_fresh` asks it of a return path,
        // `acquisition_of` of a `let`, `is_safe_move_in` of a store, and a
        // literal built over a **borrowed** buffer is not fresh for any of
        // them. Answered by the shape alone, it was fresh for all three — and
        // a caller binding the result then released a buffer its real owner
        // released again.
        HirExprKind::StructInit(literal) => literal
            .fields
            .iter()
            .filter(|f| field_can_carry_storage(&f.value.ty))
            .all(|f| is_fresh_owned_alloc_with(&f.value, temps)),
        // The temp between the producer and its taker. `NoTemps` answers
        // `false`, so this arm is inert for every caller that holds only an
        // expression — and it is the whole reason a struct literal built the
        // ordinary way could not state an origin.
        HirExprKind::Local(LocalId(id)) => temps.is_sole_use_fresh(*id),
        _ => false,
    }
}

/// Whether a field of this type can carry storage the enclosing value would
/// come to hold — the fields [`is_fresh_owned_alloc`] has to ask about.
///
/// Two shapes, and the second is the one a type-only reading misses. A
/// `T[]`, a `string`, an owned object **name** heap storage, so
/// [`HirType::names_heap_storage`] finds them. A nested **struct** names none
/// — it is a value — and yet it carries every pointer its own fields hold, so
/// a literal built over one obtained those pointers from wherever that value
/// came from. Asked only about the first kind, `Outer { inner: someStruct }`
/// read as fresh and its teardown released buffers `someStruct` released
/// again.
///
/// `User` covers an enum and a class-by-value as well as a struct, and asking
/// about them costs a teardown this pass then declines to file — a leak, which
/// is the direction the whole module errs in.
fn field_can_carry_storage(ty: &HirType) -> bool {
    ty.names_heap_storage() || matches!(ty, HirType::User(_))
}

/// `true` when storing `value` into an owned slot moves in a unique owner:
/// a fresh allocation, or a clean single-owner temp local.
pub fn is_safe_move_in(value: &HirExpr, clean: &HashSet<u32>) -> bool {
    match &value.kind {
        HirExprKind::Local(LocalId(id)) => clean.contains(id),
        _ => is_fresh_owned_alloc(value),
    }
}

/// `true` when passing a candidate as argument `i` of `target` moves it out —
/// an `own` parameter, a parameter the callee parks somewhere that outlives
/// the call, or a callee that cannot be resolved. A resolved borrow argument
/// does not move, whether it is spelled as a method or as a free function.
///
/// **The question is what the callee does with the argument, not how the call
/// reads.** Disqualifying every `HirCallTarget::Method` looks conservative and
/// is a leak: a buffer both rebound from a producer and handed to an ordinary
/// method — `out = grow(out, …)` beside `inp.readBytes(out, …)`, the shape
/// every HTTP reader in the stdlib has — never released the copy it
/// superseded, once per growth, for the life of the process.
///
/// [`OwnershipFacts::retains_arg`] already answers the real question and
/// already errs the safe way: it resolves a method through `method_fids`,
/// reads `store_away` before the declared convention, and answers `true` for
/// a callee it cannot resolve or an index out of range. Which way that runs
/// matters and is why it is the whole test — an unknown answering `true`
/// costs a leak, and answering `false` would cost a release of storage
/// something else still holds.
pub fn arg_is_moved(ownership: &OwnershipFacts, target: &HirCallTarget, i: usize) -> bool {
    ownership.retains_arg(target, i)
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

/// Locals that are clean single-owner move-in temps: a single fresh
/// allocation definition, never reassigned, and read only as call arguments
/// or moved (once) into a field / index / deref. Anything else — a
/// `let a = b` alias, a return, an aggregate operand, an `own`-arg move-out
/// — disqualifies the local (it is not the sole owner of its value).
pub fn clean_move_in_locals(f: &HirFunction, ownership: &OwnershipFacts) -> HashSet<u32> {
    let mut c = CleanCollect {
        ownership,
        def_alloc: HashMap::new(),
        multi_def: HashSet::new(),
        bad: HashSet::new(),
        moved_in: HashMap::new(),
    };
    walk_hir_function(&mut c, f);
    c.def_alloc
        .iter()
        .filter(|(id, is_alloc)| {
            **is_alloc
                && !c.multi_def.contains(id)
                && !c.bad.contains(id)
                && c.moved_in.get(id).copied().unwrap_or(0) <= 1
        })
        .map(|(id, _)| *id)
        .collect()
}

/// Per-local bookkeeping for [`clean_move_in_locals`].
struct CleanCollect<'a> {
    ownership: &'a OwnershipFacts,
    /// `local -> its (single) definition is a fresh alloc`.
    def_alloc: HashMap<u32, bool>,
    /// Locals with more than one definition (a reassignment).
    multi_def: HashSet<u32>,
    /// Locals in a disqualifying (aliasing / escaping) position.
    bad: HashSet<u32>,
    /// Count of moves into a container slot (a second move shares the value).
    moved_in: HashMap<u32, u32>,
}

impl CleanCollect<'_> {
    fn note_def(&mut self, local: u32, init: Option<&HirExpr>) {
        if self.def_alloc.contains_key(&local) {
            self.multi_def.insert(local);
        }
        self.def_alloc
            .insert(local, init.is_some_and(is_fresh_owned_alloc));
    }
}

impl HirVisit for CleanCollect<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = block.result.as_ref() {
            if let HirExprKind::Local(LocalId(id)) = tail.kind {
                self.bad.insert(id);
            }
        }
        walk_hir_block(self, block);
    }
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.note_def(decl.local.0, decl.init.as_ref());
                // `let a = b` — a aliases b's buffer.
                if let Some(HirExprKind::Local(LocalId(id))) = decl.init.as_ref().map(|e| &e.kind) {
                    self.bad.insert(*id);
                }
            }
            HirStmtKind::Return(Some(e)) => {
                if let HirExprKind::Local(LocalId(id)) = e.kind {
                    self.bad.insert(id);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &HirExpr) {
        // A reassignment `b = …` gives b a second definition.
        if let Some(LocalId(id)) = expr.lvalue_write_target().and_then(HirLValue::as_local) {
            self.multi_def.insert(id);
        }
        match &expr.kind {
            HirExprKind::Assign(a) => match &a.target {
                // Move into a container slot — allowed once.
                HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => {
                    if let HirExprKind::Local(LocalId(id)) = a.value.kind {
                        *self.moved_in.entry(id).or_insert(0) += 1;
                    }
                }
                // `a = b` between locals/params — a competing alias.
                HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {
                    if let HirExprKind::Local(LocalId(id)) = a.value.kind {
                        self.bad.insert(id);
                    }
                }
            },
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    if let HirExprKind::Local(LocalId(id)) = arg.kind {
                        if arg_is_moved(self.ownership, &call.target, i) {
                            self.bad.insert(id);
                        }
                    }
                }
            }
            HirExprKind::StructInit(init) => {
                for fld in &init.fields {
                    if let HirExprKind::Local(LocalId(id)) = fld.value.kind {
                        self.bad.insert(id);
                    }
                }
            }
            HirExprKind::ArrayInit(elems) => {
                for el in elems {
                    if let HirExprKind::Local(LocalId(id)) = el.kind {
                        self.bad.insert(id);
                    }
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => {
                if let HirExprKind::Local(LocalId(id)) = value.kind {
                    self.bad.insert(id);
                }
            }
            HirExprKind::EnumCtor { payload, .. } => {
                for p in payload {
                    if let HirExprKind::Local(LocalId(id)) = p.kind {
                        self.bad.insert(id);
                    }
                }
            }
            _ => {}
        }
        // A candidate moved into a constructor (`new C(s)`) is retained by
        // the new object — an aliasing position the aggregate arms mirror.
        if let Some(args) = ctor_alloc_args(expr) {
            for a in args {
                if let HirExprKind::Local(LocalId(id)) = a.kind {
                    self.bad.insert(id);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::ArraySize;
    use axle_hir::CallEffect;
    use axle_hir::FunctionId;
    use axle_hir::TypeId;

    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirAllocStrategy, HirCallExpr, HirMallocArray, HirNodeId, HirType, MallocRuntimeCheck,
    };

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I8, kind)
    }

    fn malloc_array(count: HirExpr) -> HirExpr {
        expr(HirExprKind::MallocArray(HirMallocArray {
            elem: HirType::I8,
            count: Box::new(count),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: MallocRuntimeCheck::None,
            zero_data: false,
            supersedes: None,
        }))
    }

    #[test]
    fn test_is_huge_tier_alloc_flags_only_constant_huge_arrays() {
        // 3 MB of i8 (constant) → huge (mmap) tier → flagged (must never be
        // reclaimed by the libc-tier free).
        assert!(is_huge_tier_alloc(&malloc_array(expr(
            HirExprKind::IntLiteral(3_000_000)
        ))));
        // 16 bytes → libc tier → not flagged.
        assert!(!is_huge_tier_alloc(&malloc_array(expr(
            HirExprKind::IntLiteral(16)
        ))));
        // A dynamic count routes to LibcMalloc (freed by libc), never huge.
        assert!(!is_huge_tier_alloc(&malloc_array(expr(
            HirExprKind::Local(LocalId::new(0))
        ))));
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
            HirExprKind::StructInit(axle_hir::HirStructInit {
                ty: TypeId::new(1),
                name_span: Span::dummy(),
                fields: values
                    .into_iter()
                    .enumerate()
                    .map(|(i, value)| axle_hir::HirFieldInit {
                        index: i as u32,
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
        // The release is filed against the value, not per field: a teardown
        // that ran over some fields and not others is a verdict the
        // `StackDtor` shape cannot carry.
        let lit = struct_lit(vec![
            fresh_array(),
            fresh_array(),
            read_local(dyn_array_ty()),
        ]);
        assert!(!is_fresh_owned_alloc(&lit));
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
                strategy: HirAllocStrategy::LibcMalloc,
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
    fn test_a_malloc_array_field_keeps_a_literal_fresh() {
        let field = typed(
            malloc_array(expr(HirExprKind::IntLiteral(4))).kind,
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
        let clean = HashSet::from([7u32]);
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
}
