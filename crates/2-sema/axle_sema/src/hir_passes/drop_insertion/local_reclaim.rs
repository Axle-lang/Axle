//! Eligibility for reclaiming the old value of a reassigned owned local.
//!
//! A local of a single-owner owned heap type (a dynamic `T[]` buffer or a
//! `HeapOwned<T>`) that is *reassigned* leaks its previous value unless it
//! is freed before the overwrite. The reclaim itself reuses
//! `Walker::mk_dec_stmt` (the exact origin-aware cleanup drop-insertion
//! already emits at scope exit — `DropArray` for a header-prefixed
//! `malloc<T>(n)` buffer, `FreeArray` for a `T[]` value, `DropOwnedObject`
//! for an object), so the free shape can never diverge from the binding's
//! real teardown.
//!
//! A local is eligible only when — conservatively, dropping to "not
//! eligible" (leak) on any doubt — freeing its previous value can neither
//! double-free nor dangle:
//!
//! 1. its type is a reclaimable single-owner slot (`T[]` / `HeapOwned<T>`;
//!    refcounted `HeapShared`/`HeapWeak` and owning enums are left to their
//!    own balance);
//! 2. it is never *moved or aliased out* — never read into a binding, a
//!    return, any lvalue/aggregate, or an `own`/unresolved call argument
//!    (reads of values *out of* it — `s[i]`, a borrow argument — do not
//!    disqualify);
//! 3. **every** value assigned to it (its initialiser and every
//!    reassignment) is a **direct fresh allocation**. Unlike a field store
//!    (where a moved-in temp becomes the field's sole owner), a
//!    local-to-local `s = c` makes `s` *alias* `c` (drop-insertion's defuse
//!    keeps `c` as the owner), so a later reclaim of `s` would double-free
//!    `c` — only a fresh allocation guarantees `s` uniquely owns its value.
//!
//! Under 1–3 the local is the sole reference to every value it holds; the
//! reclaim releases each superseded buffer and scope-exit releases the
//! final one, a disjoint set.

use std::collections::HashSet;

use crate::hir_shared::ownership_facts::OwnershipFacts;
use crate::hir_shared::reclaim_facts::{
    arg_is_moved, ctor_alloc_args, is_fresh_owned_alloc, is_huge_tier_alloc,
};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArraySize, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirNodeId, HirStmt,
    HirStmtKind, HirType, LocalId,
};

/// `true` for a local type whose teardown frees a single-owner allocation
/// outright — the shapes `mk_dec_stmt` releases with `DropArray` /
/// `FreeArray` / `DropOwnedObject`. Refcounted / weak / enum locals are
/// excluded.
fn is_reclaimable_local_ty(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::Array {
            size: ArraySize::Dynamic,
            ..
        } | HirType::HeapOwned(_)
    )
}

/// Run the per-local scan over `f`'s body (empty when nothing is
/// reclaimable-typed), returning the reclaimable-typed local ids and the
/// gathered facts.
fn run_scan<'a>(f: &HirFunction, facts: &'a OwnershipFacts) -> (HashSet<u32>, Scan<'a>) {
    let reclaimable: HashSet<u32> = f
        .locals
        .iter()
        .filter(|l| is_reclaimable_local_ty(&l.ty))
        .map(|l| l.id.0)
        .collect();
    let mut scan = Scan {
        facts,
        reassigned: HashSet::new(),
        fresh_init: HashSet::new(),
        non_fresh_def: HashSet::new(),
        escaped: HashSet::new(),
    };
    if !reclaimable.is_empty() {
        walk_hir_block(&mut scan, &f.body);
    }
    (reclaimable, scan)
}

/// The reassigned owned locals of `f` whose superseded value is safe to
/// reclaim before **every** overwrite — the flow-insensitive floor. Keyed by
/// `LocalId`: a local never aliased-out anywhere uniquely owns each value it
/// holds, so all its reassignment stores are reclaim sites.
pub(super) fn eligible_reassigned_locals(
    f: &HirFunction,
    facts: &OwnershipFacts,
) -> HashSet<LocalId> {
    let (reclaimable, scan) = run_scan(f, facts);
    reclaimable
        .iter()
        .filter(|id| {
            // `fresh_init` is load-bearing for safety, not just precision: a
            // local declared without a fresh-alloc initialiser (no `init`, or
            // a param — which has no `VariableDecl` here at all) holds an
            // unowned / undefined value before its first reassignment;
            // reclaiming that would free storage the local never owned.
            scan.fresh_init.contains(id)
                && scan.reassigned.contains(id)
                && !scan.escaped.contains(id)
                && !scan.non_fresh_def.contains(id)
        })
        .map(|id| LocalId::new(*id))
        .collect()
}

/// Flow-sensitive **extra** reclaim sites the floor misses: for a local
/// aliased *somewhere* (so excluded from [`eligible_reassigned_locals`]) but
/// freshly reassigned since, the specific stores where it is uniquely owned.
/// Keyed by the store's assignment-expression id. Empty when the function's
/// control flow is not modellable (the floor still applies).
///
/// Candidates are the value-gated locals (reclaimable type, fresh
/// initialiser, every assigned value a non-huge fresh allocation) —
/// *including* aliased ones, which the flow analysis refines per store.
pub(super) fn flow_extra_sites(f: &HirFunction, facts: &OwnershipFacts) -> HashSet<HirNodeId> {
    let (reclaimable, scan) = run_scan(f, facts);
    let candidates: HashSet<u32> = reclaimable
        .into_iter()
        .filter(|id| scan.fresh_init.contains(id) && !scan.non_fresh_def.contains(id))
        .collect();
    super::local_flow::flow_sensitive_sites(f, facts, &candidates).unwrap_or_default()
}

/// One walk gathering, per local: whether it has a fresh-alloc initialiser
/// (`fresh_init`), whether it is reassigned, whether any value assigned to
/// it is not a direct fresh allocation (`non_fresh_def`), and whether it is
/// moved or aliased out (`escaped`).
struct Scan<'a> {
    facts: &'a OwnershipFacts,
    reassigned: HashSet<u32>,
    fresh_init: HashSet<u32>,
    non_fresh_def: HashSet<u32>,
    escaped: HashSet<u32>,
}

impl Scan<'_> {
    fn note_assigned(&mut self, local: u32, value: &HirExpr) {
        // Not a unique fresh owner, OR a huge-tier (mmap) allocation the
        // reclaim's libc-tier free would corrupt: either disqualifies the
        // local. The huge case is the load-bearing one — `mk_dec_stmt` reuses
        // the declaration's `array_drops` tier plan, so a reassignment that
        // crosses the huge boundary would be freed with the wrong allocator.
        if !is_fresh_owned_alloc(value) || is_huge_tier_alloc(value) {
            self.non_fresh_def.insert(local);
        }
    }
    fn note_escape(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(LocalId(id)) = expr.kind {
            self.escaped.insert(id);
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = block.result.as_ref() {
            self.note_escape(tail);
        }
        walk_hir_block(self, block);
    }
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = decl.init.as_ref() {
                    if is_fresh_owned_alloc(init) {
                        self.fresh_init.insert(decl.local.0);
                    }
                    self.note_assigned(decl.local.0, init);
                    self.note_escape(init);
                }
            }
            HirStmtKind::Return(Some(e)) => self.note_escape(e),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => {
                if let HirLValue::Local(LocalId(id)) = &a.target {
                    self.reassigned.insert(*id);
                    self.note_assigned(*id, &a.value);
                }
                // A local moved into ANY lvalue (a field/index/deref, or an
                // aliasing `b = s`) escapes: the destination now shares its
                // value, so freeing it on a later reassignment would double
                // free.
                self.note_escape(&a.value);
            }
            HirExprKind::Compound(c) => self.note_escape(&c.value),
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    if arg_is_moved(self.facts, &call.target, i) {
                        self.note_escape(arg);
                    }
                }
            }
            HirExprKind::StructInit(init) => {
                for fld in &init.fields {
                    self.note_escape(&fld.value);
                }
            }
            HirExprKind::ArrayInit(elems) => {
                for el in elems {
                    self.note_escape(el);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => self.note_escape(value),
            HirExprKind::EnumCtor { payload, .. } => {
                for p in payload {
                    self.note_escape(p);
                }
            }
            _ => {}
        }
        // `new C(s)` retains s in the new object (an `own` ctor param stored
        // into a field) — a move-out, so s is not a sole owner.
        if let Some(args) = ctor_alloc_args(expr) {
            for a in args {
                self.note_escape(a);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_shared::ownership_facts::OwnershipFacts;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArraySize, HirAllocStrategy, HirAllocation, HirAssignExpr, HirBlock, HirFunction, HirLocal,
        HirMallocArray, HirNodeId, HirProgram, HirVariableDecl, MallocRuntimeCheck, TypeId,
    };

    fn sp() -> Span {
        Span::dummy()
    }
    /// A reclaimable owned-array type (`T[]`).
    fn arr_ty() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I8),
        }
    }
    fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }
    /// A fresh single-owner allocation (`ArrayInit` — the simplest
    /// `is_fresh_owned_alloc` shape).
    fn fresh() -> HirExpr {
        expr(HirExprKind::ArrayInit(vec![]), arr_ty())
    }
    /// A statically-huge (≥ 2 MiB) `malloc<i8>(n)` — the mmap tier.
    fn huge() -> HirExpr {
        expr(
            HirExprKind::MallocArray(HirMallocArray {
                elem: HirType::I8,
                count: Box::new(expr(HirExprKind::IntLiteral(3_000_000), HirType::I64)),
                strategy: HirAllocStrategy::LibcMalloc,
                runtime_check: MallocRuntimeCheck::None,
                zero_data: false,
                supersedes: None,
            }),
            arr_ty(),
        )
    }
    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)), arr_ty())
    }
    fn decl(id: u32, init: HirExpr) -> HirStmt {
        decl_opt(id, Some(init))
    }
    fn decl_opt(id: u32, init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("l{id}"),
                ty: arr_ty(),
                init,
                mutability: Default::default(),
            }),
            sp(),
        )
    }
    fn reassign(id: u32, value: HirExpr) -> HirStmt {
        let assign = expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
            arr_ty(),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }
    fn func(local_tys: &[(u32, HirType)], stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            locals: local_tys
                .iter()
                .map(|(id, ty)| HirLocal {
                    id: LocalId::new(*id),
                    name: format!("l{id}"),
                    ty: ty.clone(),
                    span: sp(),
                    ..Default::default()
                })
                .collect(),
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        }
    }
    fn eligible(f: HirFunction) -> HashSet<LocalId> {
        let mut p = HirProgram::new();
        p.push_function(f);
        let facts = OwnershipFacts::build(&p);
        eligible_reassigned_locals(&p.functions[0], &facts)
    }

    #[test]
    fn test_eligible_locals_fresh_reassigned_array_is_reclaimed() {
        // `let s = fresh(); s = fresh();` — reassigned, never aliased, every
        // value a fresh alloc → eligible.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign(0, fresh())],
        );
        assert_eq!(eligible(f), HashSet::from([LocalId::new(0)]));
    }

    #[test]
    fn test_eligible_locals_never_reassigned_is_not_reclaimed() {
        // Only declared, never reassigned — scope-exit already frees it; no
        // superseded value to reclaim.
        let f = func(&[(0, arr_ty())], vec![decl(0, fresh())]);
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_non_fresh_reassignment_is_not_reclaimed() {
        // `s = other` (a bare local) makes `s` alias `other`; freeing it on a
        // later reassignment would double-free. Not a fresh alloc → excluded.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign(0, local(1))],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_aliased_out_is_not_reclaimed() {
        // `let a = s;` aliases s's buffer; reclaiming s later would dangle a.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), decl(1, local(0)), reassign(0, fresh())],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_self_capturing_ctor_reassign_is_not_reclaimed() {
        // `s = new C(s)` — the new object retains the old `s` (an `own` ctor
        // parameter stored into a field), so reclaiming old `s` before the
        // store would free a value the RHS moves in (double-free / UAF). The
        // constructor-argument escape scan excludes `s`.
        let capturing = expr(
            HirExprKind::HeapAlloc(HirAllocation {
                ty: TypeId::new(1),
                args: vec![local(0)],
                strategy: HirAllocStrategy::LibcMalloc,
            }),
            arr_ty(),
        );
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign(0, capturing)],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_without_fresh_initializer_is_not_reclaimed() {
        // `let s;` (no fresh-alloc init) then `s = fresh()`: before the first
        // reassignment `s` holds no owned value, so reclaiming it would free
        // storage it never owned. The fresh-init requirement excludes it.
        let f = func(
            &[(0, arr_ty())],
            vec![decl_opt(0, None), reassign(0, fresh())],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_huge_tier_reassignment_is_not_reclaimed() {
        // `let s = fresh(); s = malloc(3_000_000);` — the huge (mmap) value
        // would be freed with the decl's libc-tier plan (heap corruption), so
        // the local is disqualified. Safety-critical, not just precision.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign(0, huge())],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_non_owned_type_is_not_reclaimed() {
        // A scalar local is not a reclaimable owned slot.
        let f = func(
            &[(0, HirType::I32)],
            vec![
                decl(0, expr(HirExprKind::ArrayInit(vec![]), HirType::I32)),
                reassign(0, expr(HirExprKind::ArrayInit(vec![]), HirType::I32)),
            ],
        );
        assert!(eligible(f).is_empty());
    }
}
