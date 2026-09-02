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

use crate::ownership::retention::OwnershipFacts;
use axle_common::limits::HUGE_PAGE_MIN_BYTES;
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind,
    LocalId,
};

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
    matches!(
        expr.kind,
        HirExprKind::HeapAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::StructInit(_)
    )
}

/// `true` when storing `value` into an owned slot moves in a unique owner:
/// a fresh allocation, or a clean single-owner temp local.
pub fn is_safe_move_in(value: &HirExpr, clean: &HashSet<u32>) -> bool {
    match &value.kind {
        HirExprKind::Local(LocalId(id)) => clean.contains(id),
        _ => is_fresh_owned_alloc(value),
    }
}

/// `true` when passing a candidate as argument `i` of `target` moves it out
/// (an `own` parameter, or an unresolved / method callee that may retain
/// it) — the same policy `ffi_string_ownership` applies. A resolved borrow
/// argument does not move.
pub fn arg_is_moved(ownership: &OwnershipFacts, target: &HirCallTarget, i: usize) -> bool {
    matches!(target, HirCallTarget::Method { .. }) || ownership.retains_arg(target, i)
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
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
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
