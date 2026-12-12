//! Insert `RefcountInc` at every alias site of a `HeapShared` binding, so the
//! strong count stays consistent with the live reference set.
//!
//! `let q = p` on a `Shared<T>` produces two bindings `drop_insertion` will
//! each `RefcountDec` at scope exit; without the matching inc the count drops
//! below the live count and double-frees. The inc is prepended before any
//! `VariableDecl` whose init aliases a live `HeapShared` — a bare local, or a
//! side-effect-free projection chain (`obj.shared`, `arr[i]`, `*p`, `Cast`); a
//! chain that may run a call or a bounds trap gets no inc and is left to the
//! fresh-allocation accounting (a `SharedAlloc` / `Shared`-returning call
//! already starts the count at 1).
//!
//! Reassignment `q = p` balances the same way, inc before dec so a
//! self-assign never frees transiently, and an `EnumCtor` payload or a struct
//! literal field that aliases a strong ref is co-ownership too.
//!
//! A `return` hands its caller a reference of its own — the caller binds a
//! call result as a sole owner and releases it — so a returned parameter or
//! projection is co-owned at the `return`. A returned *local* is not: its
//! scope-exit dec is skipped at that exit, so its count is the one that moves.
//!
//! # Why the verdict is not made here
//!
//! The co-ownership classification lives in [`axle_sema_facts::ownership::rc`],
//! so `drop_insertion` decides the scope-exit dec from the same verdict: an inc
//! this pass cannot justify is not emitted and the matching dec is withheld by
//! the shared classification — were the two made separately, a shape one
//! recognised and the other did not would move the count by one.
//!
//! The incremented set equals the decremented set: a strict `HeapShared<T>` and
//! a `Nullable<HeapShared<T>>` (both lower to the null-safe runtime calls);
//! `HeapWeak<T>` is never incremented here, its alias balancing belongs to
//! `drop_insertion`.
//!
//! `Destructor` functions are skipped on both sides — a synthesised dtor's
//! fields are released by the field plan, not the local scope.
//!
//! Entry: after `ownership::check`, before `drop_insertion`, so the inserted incs
//! pair with the decs that pass emits at scope exit.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirFunctionKind, ParamRcConvention, PointerNullability};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{AggregateFlow, HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    rewrite_value_blocks, rewrite_value_blocks_in_stmt, walk_block_rewrite, walk_stmt_rewrite,
    HirStmtRewrite,
};

use axle_sema_facts::ownership::rc::{
    alias_pair_verdicts, classify_init, is_inc_balanced_shared, RcInitSource,
};

use super::alias_pair_journal::AliasPairJournal;

mod branch_arms;

/// Prepend a `RefcountInc` before every `VariableDecl` whose init aliases
/// a live `HeapShared`, so each alias's scope-exit `RefcountDec` balances.
pub fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in &mut program.functions {
        if matches!(f.kind, HirFunctionKind::Destructor { .. }) {
            continue;
        }
        // A reconstructed generic stdlib body already carries its refcount
        // statements from the stdlib build — see `HirFunction::carried_body`.
        if f.carried_body {
            continue;
        }
        rewrite_function(f, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

fn rewrite_function(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    let local_tys: HashMap<LocalId, HirType> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    let local_nullability: HashMap<LocalId, PointerNullability> =
        f.locals.iter().map(|l| (l.id, l.nullability)).collect();
    let param_nullability: HashMap<ParamId, PointerNullability> =
        f.params.iter().map(|p| (p.id, p.nullability)).collect();

    // Parameters stamped `Borrows` by `param_rc_convention`: proven
    // non-retaining and caller-dominated, so their co-ownership inc is net-zero.
    // This is the one place that elides it; codegen transcribes what is emitted.
    let borrows_params: HashSet<ParamId> = f
        .params
        .iter()
        .filter(|p| p.rc_convention == ParamRcConvention::Borrows)
        .map(|p| p.id)
        .collect();

    // The bindings whose pair is net-zero are stamped here, once, so
    // `drop_insertion` reads the answer rather than recomputing it: that pass
    // folds a first store into a declaration before it walks, so a set computed
    // on each side would see two different bodies — and a declaration that
    // gained an initialiser after the fact would take the dec without the inc.
    let verdicts = alias_pair_verdicts(&f.body, &local_tys);
    let covered: HashSet<LocalId> = verdicts
        .iter()
        .filter(|(_, pair)| pair.is_net_zero())
        .map(|(id, _)| *id)
        .collect();
    for l in f.locals.iter_mut() {
        l.set_refcount_pair_is_net_zero(covered.contains(&l.id));
    }
    AliasPairJournal { function: f }.file(&verdicts);
    let mut walker = Walker {
        ids,
        local_tys: &local_tys,
        local_nullability: &local_nullability,
        param_nullability: &param_nullability,
        borrows_params: &borrows_params,
        covered: &covered,
    };
    walker.rewrite_block(&mut f.body);

    // The body's tail is its implicit return; a nested block's tail is not.
    if let Some(tail) = f.body.result.as_deref_mut() {
        walker.own_branch_arms(tail);
    }
    let tail_inc = f
        .body
        .result
        .as_deref()
        .and_then(|tail| walker.return_co_own_inc(tail));
    f.body.stmts.extend(tail_inc);
}

struct Walker<'a> {
    ids: &'a mut NodeIdAllocator,
    /// `LocalId → type` lookup for the alias/reassign balancing. A map so
    /// the per-`VariableDecl`/`Assign` lookup is O(1), not a linear scan.
    local_tys: &'a HashMap<LocalId, HirType>,
    /// `LocalId → nullability` stamped by `local_nullability`, so an inc and
    /// dec over the same binding agree on the null guard.
    local_nullability: &'a HashMap<LocalId, PointerNullability>,
    /// `ParamId → nullability`, stamped by the same pass from the call sites.
    param_nullability: &'a HashMap<ParamId, PointerNullability>,
    /// Parameters stamped `Borrows` (proven non-retaining + caller-dominated),
    /// whose co-ownership inc is elided. See [`rewrite_function`].
    borrows_params: &'a HashSet<ParamId>,
    /// The bindings stamped `refcount_pair_is_net_zero` — an alias of an
    /// enclosing binding that nothing hands on. See [`alias_pair_verdicts`].
    covered: &'a HashSet<LocalId>,
}

impl axle_hir::build::NodeBuilder for Walker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl<'a> Walker<'a> {
    fn lookup_type(&self, local: LocalId) -> Option<&HirType> {
        self.local_tys.get(&local)
    }

    fn nullability_of(&self, operand: &HirExpr) -> PointerNullability {
        operand.binding_operand_nullability(
            |id| self.local_nullability.get(&id).copied(),
            |id| self.param_nullability.get(&id).copied(),
        )
    }

    /// Build a `RefcountInc` over an aliased `HeapShared` *source
    /// expression* — a bare `Local`, or a pure `Field` / `Index` /
    /// `Deref` projection chain (`obj.shared`, `arr[i]`, `*p`). The
    /// operand is cloned and its node ids refreshed so it does not
    /// collide with the original read.
    fn mk_inc_stmt(&mut self, source: &HirExpr, span: Span) -> HirStmt {
        let class_id = source.ty.peel_class_id();
        let mut inner = source.clone();
        axle_hir::build::refresh_subtree_ids(&mut inner, self.ids);
        let inc = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountInc {
                // A zeroed slot (or a local bound from one) holds a null its
                // non-nullable type denies.
                nullability: self.nullability_of(&inner),
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
            },
        );
        HirStmt::new(HirStmtKind::Expression(inc), span)
    }

    /// Forge a bare `RefcountDec` over the OLD referent a `q = p` reassign
    /// drops. Distinct from `emit_dec::mk_dec_stmt`, which *selects* the
    /// cleanup shape (array / weak / enum / owned-object / refcount) — this
    /// one only ever produces a `RefcountDec`.
    fn mk_refcount_dec_stmt(&mut self, local: LocalId, local_ty: HirType, span: Span) -> HirStmt {
        let class_id = local_ty.peel_class_id();
        let inner = self.build_expr(span, local_ty, HirExprKind::Local(local));
        let dec = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountDec {
                nullability: self.nullability_of(&inner),
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
                last_drop: Default::default(),
            },
        );
        HirStmt::new(HirStmtKind::Expression(dec), span)
    }

    /// Return the `HeapShared` source expression `init` aliases — a
    /// bare local read, or a pure `Field` / `Index` / `Deref`
    /// projection chain rooted at one — when that aliasing creates a
    /// fresh strong reference the dec side will release. Returns `None`
    /// for a fresh allocation (`SharedAlloc` / a `Shared`-returning
    /// `Call`, count already 1) and for any chain carrying a side
    /// effect (a `Call`), which must not be duplicated for the inc.
    fn aliased_shared_source<'e>(&self, init: &'e HirExpr) -> Option<&'e HirExpr> {
        // One verdict, shared with the dec side: an alias the classifier
        // calls `AliasIncImpossible` gets no inc here AND no scope-exit dec
        // there, so the pair can never come apart.
        let RcInitSource::AliasIncDue(src) = classify_init(init, self.local_tys) else {
            return None;
        };
        // A `Borrows` parameter is proven non-retaining, so the dec side carries
        // no matching inc; this arm only confirms an elision the dec side does
        // not depend on.
        if let HirExprKind::Param(id) = &src.kind {
            if self.borrows_params.contains(id) {
                return None;
            }
        }
        Some(src)
    }

    /// The refcount-balancing statements to run **before** the assignment
    /// `a` executes, so a `Shared` (or `Nullable<Shared>`) reference the
    /// assignment aliases is matched by a `RefcountInc` against the dec the
    /// scope-exit teardown will emit:
    ///
    /// - `q = p` — a strong-refcount **local** rebind: inc the NEW referent
    ///   and dec the OLD one. Inc first so a self-assign (`q = q`, where
    ///   `src == dst`) never drops the count to zero transiently — which
    ///   would free + dtor the object mid-statement.
    /// - `obj.field = p` / `arr[i] = p` — co-ownership into a **class field**
    ///   or an **array slot**: inc the stored reference. The field's
    ///   `synth_destructors` `RefcountDec` (class field) or the container's
    ///   per-element `FreeArray { RefcountDec }` (array element) releases it
    ///   at scope exit. The source keeps its own dec (co-own, not a move), so
    ///   N stores of one `Shared` raise the count by N and the N field / slot
    ///   decs plus the source dec bring it to zero exactly once. The OLD
    ///   referent is not this pass's: `drop_insertion` releases the count a
    ///   field store displaces (`reclaim::shared_reclaim`) and an element
    ///   store the slot's (`walk::element_store`), after the store runs.
    ///
    /// Called for both a statement assignment and a block's tail **result**
    /// assignment: a single-expression constructor / method body lowers
    /// `self.field = p` to the block result, not a statement, so the result
    /// path must balance it too or the co-own inc is silently dropped
    /// (double-free at teardown).
    fn balance_assign(&mut self, a: &HirAssignExpr, span: Span) -> Vec<HirStmt> {
        let mut pre = Vec::new();
        match &a.target {
            HirLValue::Local(dst) => {
                let dst = *dst;
                if let Some(dst_ty) = self.lookup_type(dst).cloned() {
                    if is_inc_balanced_shared(&dst_ty) {
                        if let Some(src) = self.aliased_shared_source(&a.value) {
                            pre.push(self.mk_inc_stmt(src, span));
                            pre.push(self.mk_refcount_dec_stmt(dst, dst_ty, span));
                        }
                    }
                }
            }
            HirLValue::Index { .. } | HirLValue::Field { .. } => {
                if is_inc_balanced_shared(&a.value.ty) {
                    if let Some(src) = self.aliased_shared_source(&a.value) {
                        pre.push(self.mk_inc_stmt(src, span));
                    }
                }
            }
            // A `Shared<T>` parameter a rewritable body stores into is named by
            // its entry binding ([`super::rebound_shared_params`]), so a `Param` store left
            // here is of a body that pass leaves alone. A `*p` store and an
            // `Error` lvalue carry no strong-refcount binding either.
            HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {}
        }
        pre
    }

    /// Emit a co-ownership `RefcountInc` for every strong-refcounted
    /// (`Shared` / `Nullable<Shared>`) operand an aggregate reachable in
    /// `expr` **aliases** — an `EnumCtor` payload, released by the scope-exit
    /// `DropEnumPayload`, or a struct literal field, released by the struct's
    /// destructor when the value is torn down (`StackDtor`). Either takes a
    /// new strong reference, so the inc balances the pair; `MovedOutCollector`
    /// moves neither out, so the source keeps its own dec — co-own, not a
    /// move. A fresh-allocation operand (`share new T()` / `Shared`-returning
    /// call) gets none: its strong count already starts at 1 and *is* the
    /// aggregate's ownership, exactly like a fresh `SharedAlloc` binding.
    ///
    /// A struct literal nothing tears down — a moved-out binding, one whose
    /// other owning fields were handed in from elsewhere — keeps the inc with
    /// no matching dec: one count leaked, against the underflow the missing
    /// inc costs every literal that *is* torn down.
    ///
    /// A stored operand that is itself an aggregate (a struct literal as a
    /// field of another) is descended into: the outer teardown releases the
    /// inner field, so the inner literal owes its inc as much as the outer.
    ///
    /// Descends through `Cast`, an `Assign` value, and the value-out
    /// conditional branches (`match` / `?:` / `??` arms — the positions a
    /// bound aggregate can be constructed at through a runtime branch) via
    /// the shared [`axle_hir::expr::HirExpr::as_control_flow`] projection. It does
    /// **not** descend into a nested block's statements (re-emitted by the
    /// statement walk) nor a hoisted-scope body, so no site is counted
    /// twice.
    fn collect_aggregate_incs(&mut self, expr: &HirExpr, out: &mut Vec<HirStmt>) {
        match expr.aggregate_flow() {
            AggregateFlow::Stores(operands) => {
                for operand in operands {
                    self.co_own_operand(operand, expr.span, out);
                    self.collect_aggregate_incs(operand, out);
                }
            }
            AggregateFlow::Forwards(inner) => self.collect_aggregate_incs(inner, out),
            AggregateFlow::Branching => {
                if let Some(control_flow) = expr.as_control_flow() {
                    control_flow.for_each_branch(|branch| self.collect_aggregate_incs(branch, out));
                }
            }
            AggregateFlow::Leaf => {}
        }
    }

    /// Push the `RefcountInc` an aggregate operand owes when it aliases a live
    /// strong reference.
    fn co_own_operand(&mut self, operand: &HirExpr, span: Span, out: &mut Vec<HirStmt>) {
        if !is_inc_balanced_shared(&operand.ty) {
            return;
        }
        if let Some(src) = self.aliased_shared_source(operand) {
            let inc = self.mk_inc_stmt(src, span);
            out.push(inc);
        }
    }

    /// The `RefcountInc` a returned strong reference owes, when it aliases a
    /// parameter or a projection.
    ///
    /// The caller binds a call's result as a sole owner and releases it, so
    /// the value handed back must carry a count of its own. A parameter's is
    /// its caller's — `own` on a `Shared<T>` lends one more reference, it does
    /// not give up the caller's — and a projection's is its container's.
    ///
    /// A bare local needs none: `drop_insertion` skips the scope-exit dec of a
    /// local the exit value reads, so that local's own count is what leaves.
    fn return_co_own_inc(&mut self, value: &HirExpr) -> Option<HirStmt> {
        if !is_inc_balanced_shared(&value.ty) {
            return None;
        }
        let src = self.aliased_shared_source(value)?;
        if matches!(src.kind, HirExprKind::Local(_)) {
            return None;
        }
        Some(self.mk_inc_stmt(src, value.span))
    }
}

impl HirStmtRewrite for Walker<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);

        // A tail **result** assignment — `self.field = p` from a single-expression
        // constructor / method body lowers to the block result, not a statement,
        // so `walk_block_rewrite` never balances it. Append its inc to
        // `block.stmts`: statements run before the result, so the inc lands
        // before the co-own store.
        let mut tail_pre = match block.result.as_ref().map(|r| (&r.kind, r.span)) {
            Some((HirExprKind::Assign(a), span)) => self.balance_assign(a, span),
            _ => Vec::new(),
        };

        // A tail-**result** aggregate — `fn make() : Cell { Cell::Full(s) }`
        // lowers the construction to the block result — co-owns its `Shared`
        // operand; its inc is appended to `stmts` so it runs before the tail
        // construction, matching the caller-side teardown dec.
        if let Some(result) = block.result.as_deref() {
            self.collect_aggregate_incs(result, &mut tail_pre);
        }
        block.stmts.extend(tail_pre);

        // `walk_block_rewrite` leaves `block.result` untouched; a tail `match`
        // / block expression there still needs its arm-body aliases balanced.
        if let Some(result) = block.result.as_mut() {
            rewrite_value_blocks(self, result);
        }
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Before anything below reads it (`branch_arms`).
        self.own_branch_arms_taken_by(&mut stmt);
        // A `let q = p` aliasing a strong-refcount binding gets its `RefcountInc`
        // prepended here; assignments go through `balance_assign`. Each arm also
        // scans its leading value expression for an aggregate-held `Shared`
        // operand, disjoint from the nested-statement and value-block walks, so
        // no aggregate is balanced twice.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            // A net-zero binding takes no share: the binding it aliases outlives
            // it, and nothing reads it but a projection. `drop_insertion`
            // withholds the matching dec from the same stamp.
            if is_inc_balanced_shared(&decl.ty) && !self.covered.contains(&decl.local) {
                if let Some(init) = &decl.init {
                    if let Some(src) = self.aliased_shared_source(init) {
                        let inc = self.mk_inc_stmt(src, stmt.span);
                        out.push(inc);
                    }
                }
            }
            if let Some(init) = &decl.init {
                self.collect_aggregate_incs(init, out);
            }
        } else if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                let pre = self.balance_assign(a, stmt.span);
                out.extend(pre);
            }
            self.collect_aggregate_incs(e, out);
        } else if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.collect_aggregate_incs(e, out);
            out.extend(self.return_co_own_inc(e));
        }
        // Balance shared aliases inside value-position blocks (a `match` arm
        // body `=> { let q = p; q }`) that `walk_stmt_rewrite` does not reach.
        rewrite_value_blocks_in_stmt(self, &mut stmt);
        walk_stmt_rewrite(self, stmt, out);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::stamp::{Reason, Stamped};
    use axle_hir_core::verdict::{
        AccessBytes, BoundsCheckPolicy, HirAllocStrategy, HirLenSource, IndexSignedness,
    };

    use axle_hir::expr::{
        HirAllocation, HirAssignExpr, HirCallExpr, HirCallTarget, HirFieldExpr, HirFieldInit,
        HirIndexExpr, HirStructInit,
    };
    use axle_hir::program::{HirLocal, HirParameter};
    use axle_hir::stmt::{HirBlock, HirVariableDecl};

    use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    fn nullable_shared_ty() -> HirType {
        HirType::Nullable(Box::new(HirType::HeapShared(Box::new(HirType::I32))))
    }

    fn local_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn assign_stmt(dst: u32, value: HirExpr) -> HirStmt {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(dst)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    fn local(id: u32, ty: HirType) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("l{id}"),
            ty,
            span: sp(),
            ..Default::default()
        }
    }

    fn shared_alloc() -> HirExpr {
        HirExpr::new(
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
        )
    }

    fn decl(local_id: u32, ty: HirType, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("l{local_id}"),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn count_incs(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| {
                matches!(&s.kind, HirStmtKind::Expression(e)
                    if matches!(e.kind, HirExprKind::RefcountInc { .. }))
            })
            .count()
    }

    fn count_decs(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| {
                matches!(&s.kind, HirStmtKind::Expression(e)
                    if matches!(e.kind, HirExprKind::RefcountDec { .. }))
            })
            .count()
    }

    /// Index of the first `RefcountInc` / `RefcountDec` expression
    /// statement, used to assert their relative order.
    fn first_inc_then_dec(block: &HirBlock) -> (Option<usize>, Option<usize>) {
        let mut inc = None;
        let mut dec = None;
        for (i, s) in block.stmts.iter().enumerate() {
            if let HirStmtKind::Expression(e) = &s.kind {
                match &e.kind {
                    HirExprKind::RefcountInc { .. } if inc.is_none() => inc = Some(i),
                    HirExprKind::RefcountDec { .. } if dec.is_none() => dec = Some(i),
                    _ => {}
                }
            }
        }
        (inc, dec)
    }

    fn run_on(locals: Vec<HirLocal>, stmts: Vec<HirStmt>) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            locals,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog
    }

    /// `let p = SharedAlloc; let q = p;` — the bare-local alias gets one
    /// inc paired with `q`'s scope-exit dec (the original supported case).
    #[test]
    fn test_balance_local_alias_emits_one_inc() {
        let p = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Local(LocalId::new(0)),
        );
        let prog = run_on(
            vec![local(0, shared_ty()), local(1, shared_ty())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                decl(1, shared_ty(), p),
            ],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 1);
    }

    /// RC-01: `let q = obj.shared;` where the field is a `HeapShared` must
    /// emit a `RefcountInc` over the field read — without it the
    /// scope-exit `RefcountDec` runs against a count that was never
    /// raised and frees the object out from under `obj` (premature free).
    #[test]
    fn test_balance_shared_field_alias_emits_inc() {
        let obj = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            // A user object holding a shared field; its concrete type is
            // irrelevant to the pass, only the field read's `.ty` matters.
            HirType::HeapOwned(Box::new(HirType::Unit)),
            HirExprKind::Local(LocalId::new(0)),
        );
        let field = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(obj),
                index: 0,
                origin: TypeId::new(2),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        );
        let prog = run_on(
            vec![
                local(0, HirType::HeapOwned(Box::new(HirType::Unit))),
                local(1, shared_ty()),
            ],
            vec![decl(1, shared_ty(), field)],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a shared-field alias must be ref-incremented to balance its scope-exit dec"
        );
    }

    /// A fresh `SharedAlloc` init starts the strong count at 1, so its
    /// scope-exit dec is already balanced — no alias inc may be added.
    #[test]
    fn test_balance_fresh_alloc_emits_no_inc() {
        let prog = run_on(
            vec![local(0, shared_ty())],
            vec![decl(0, shared_ty(), shared_alloc())],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 0);
    }

    /// `let r2 = r;` where both are `Nullable<Shared<T>>` (the value
    /// `Weak.upgrade` recovers) must emit a `RefcountInc` over the alias
    /// — `drop_insertion` emits a strong `RefcountDec` for each such
    /// binding, so without the matching inc the second dec runs against a
    /// count never raised and double-frees the payload. Guards the
    /// `Nullable<Shared>`-alias double-free.
    #[test]
    fn test_balance_nullable_shared_alias_emits_inc() {
        let prog = run_on(
            vec![
                local(0, nullable_shared_ty()),
                local(1, nullable_shared_ty()),
            ],
            vec![
                decl(0, nullable_shared_ty(), shared_alloc()),
                decl(1, nullable_shared_ty(), local_expr(0, nullable_shared_ty())),
            ],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a Nullable<Shared> alias must be ref-incremented to balance \
             its scope-exit RefcountDec — else a double-free"
        );
    }

    /// `let r2 = r;` between two `HeapWeak` locals must NOT emit a
    /// `RefcountInc`: a weak binding is released with a `WeakDec` that has
    /// no strong-inc counterpart, so incrementing the strong count here
    /// would corrupt it. Weak alias balancing is `drop_insertion`'s.
    #[test]
    fn test_balance_weak_alias_emits_no_strong_inc() {
        let weak_ty = HirType::HeapWeak(Box::new(HirType::I32));
        let prog = run_on(
            vec![local(0, weak_ty.clone()), local(1, weak_ty.clone())],
            vec![
                decl(0, weak_ty.clone(), shared_alloc()),
                decl(1, weak_ty.clone(), local_expr(0, weak_ty)),
            ],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            0,
            "a Weak alias must not raise the strong count — it has no WeakInc"
        );
    }

    /// `q = p;` between two live `Shared` locals: the new referent `p` is
    /// inc'd and the old referent `q` held is dec'd, in that order, both
    /// at the assignment site. Locks the reassignment balancing.
    #[test]
    fn test_reassign_shared_alias_emits_inc_then_dec() {
        let prog = run_on(
            vec![local(0, shared_ty()), local(1, shared_ty())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                decl(1, shared_ty(), shared_alloc()),
                assign_stmt(1, local_expr(0, shared_ty())),
            ],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 1);
        assert_eq!(count_decs(&prog.functions[0].body), 1);
        let (inc, dec) = first_inc_then_dec(&prog.functions[0].body);
        assert!(
            matches!((inc, dec), (Some(i), Some(d)) if i < d),
            "reassignment must emit the inc (of the new referent) before \
             the dec (of the old) so a self-assign never frees transiently"
        );
    }

    /// `q = q;` (self-assign of a `Shared`) must emit the inc before the
    /// dec so the count is never dropped to zero transiently (which would
    /// dtor + free the object mid-statement).
    #[test]
    fn test_reassign_self_emits_inc_before_dec() {
        let prog = run_on(
            vec![local(0, shared_ty())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                assign_stmt(0, local_expr(0, shared_ty())),
            ],
        );
        let (inc, dec) = first_inc_then_dec(&prog.functions[0].body);
        assert!(
            matches!((inc, dec), (Some(i), Some(d)) if i < d),
            "self-assign q = q must inc before dec to avoid a transient free"
        );
    }

    /// `q = SharedAlloc;` (RHS is a fresh allocation, not a pure alias)
    /// emits no balancing — the fresh count starts at 1 and the old
    /// referent leaks by design (overwrite-without-drop, memory-safe).
    #[test]
    fn test_reassign_fresh_alloc_emits_no_balance() {
        let prog = run_on(
            vec![local(0, shared_ty())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                assign_stmt(0, shared_alloc()),
            ],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 0);
        assert_eq!(count_decs(&prog.functions[0].body), 0);
    }

    /// `obj.field#0 = value` — a co-ownership store into a class field.
    /// `local#0` is the owning object; `value` is the stored `Shared`.
    fn field_store_assign(value: HirExpr) -> HirExpr {
        let obj = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::Unit)),
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(obj),
                    index: 0,
                    origin: TypeId::new(2),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        )
    }

    /// Run the pass on a function whose body is a bare tail-**result**
    /// expression (no statements) — the shape a single-expression
    /// constructor / method body lowers to.
    fn run_on_result(locals: Vec<HirLocal>, result: HirExpr) -> HirProgram {
        let mut prog = HirProgram::new();
        let mut body = HirBlock::new(vec![], sp());
        body.result = Some(Box::new(result));
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body,
            locals,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog
    }

    /// `obj.field = p;` as a **statement** — a `Shared` stored into a class
    /// field is co-ownership; the field's `synth_destructors` scope-exit
    /// `RefcountDec` must be balanced by a `RefcountInc` at the store.
    #[test]
    fn test_balance_shared_field_store_stmt_emits_inc() {
        let store = field_store_assign(local_expr(1, shared_ty()));
        let prog = run_on(
            vec![
                local(0, HirType::HeapOwned(Box::new(HirType::Unit))),
                local(1, shared_ty()),
            ],
            vec![HirStmt::new(HirStmtKind::Expression(store), sp())],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a Shared field store must be ref-incremented to balance the \
             owner's scope-exit RefcountDec"
        );
    }

    /// The same `obj.field = p` co-ownership store in tail-**result**
    /// position — a single-expression constructor
    /// body (`constructor(p){ self.item = p; }`) lowers the field store to
    /// the block result, not a statement. `refcount_balance` must balance
    /// the result too, or the co-own inc is dropped while `synth_destructors`
    /// still emits the field dec → premature free → the owner's later
    /// `axle_refcount_decrement` hits an already-zero count and aborts.
    #[test]
    fn test_balance_shared_field_store_as_block_result_emits_inc() {
        let store = field_store_assign(local_expr(1, shared_ty()));
        let prog = run_on_result(
            vec![
                local(0, HirType::HeapOwned(Box::new(HirType::Unit))),
                local(1, shared_ty()),
            ],
            store,
        );
        // The inc is appended to `stmts` so it runs before the tail store.
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a Shared field store in tail-result position must still be \
             ref-incremented — else a double-free at teardown"
        );
        // The store itself remains the block's result.
        assert!(matches!(
            prog.functions[0].body.result.as_ref().map(|r| &r.kind),
            Some(HirExprKind::Assign(_))
        ));
    }

    fn shared_param(id: u32, conv: ParamRcConvention) -> axle_hir::program::HirParameter {
        let mut p = HirParameter::new(
            ParamId::new(id),
            format!("p{id}"),
            shared_ty(),
            OwnershipKind::Borrowed,
            sp(),
        );
        p.rc_convention = conv;
        p
    }

    fn param_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    /// Run the pass on a one-function program with a single `Shared`
    /// parameter and a `local#0.field = param` co-ownership store.
    fn run_on_param_store(conv: ParamRcConvention) -> HirProgram {
        let store = field_store_assign(param_expr(1));
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            params: vec![shared_param(1, conv)],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(store), sp())],
                sp(),
            ),
            locals: vec![local(0, HirType::HeapOwned(Box::new(HirType::Unit)))],
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog
    }

    /// A `Consumes` `Shared` parameter co-owned into a field is
    /// ref-incremented — the field's `synth_destructors` decrements it, so the
    /// store inc balances the teardown dec (the default, unchanged path).
    #[test]
    fn test_balance_consumes_param_field_store_emits_inc() {
        let prog = run_on_param_store(ParamRcConvention::Consumes);
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a Consumes Shared param co-owned into a field must be ref-incremented"
        );
    }

    /// A `Borrows` `Shared` parameter's co-ownership inc is elided: the
    /// stamp proves it non-retaining, so `refcount_balance` reads the
    /// convention and skips the inc it would otherwise emit at the store.
    #[test]
    fn test_balance_borrows_param_field_store_skips_inc() {
        let prog = run_on_param_store(ParamRcConvention::Borrows);
        assert_eq!(
            count_incs(&prog.functions[0].body),
            0,
            "a Borrows Shared param must not be ref-incremented — the pair is net-zero"
        );
    }

    /// `Holder { s: value }` — a struct literal with one `Shared` field.
    fn struct_literal(value: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::User(TypeId::new(3)),
            HirExprKind::StructInit(HirStructInit {
                ty: TypeId::new(3),
                fields: vec![HirFieldInit {
                    index: 0,
                    value,
                    span: sp(),
                }],
                name_span: sp(),
            }),
        )
    }

    /// `let h = Holder { s: sc };` — the literal's field is a second strong
    /// reference the struct's destructor releases at `h`'s teardown, while
    /// `sc` keeps its own dec. Without the inc the count drops twice from one
    /// and the second decrement aborts on an underflow.
    #[test]
    fn test_balance_struct_literal_shared_field_alias_emits_inc() {
        let prog = run_on(
            vec![
                local(0, shared_ty()),
                local(1, HirType::User(TypeId::new(3))),
            ],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                decl(
                    1,
                    HirType::User(TypeId::new(3)),
                    struct_literal(local_expr(0, shared_ty())),
                ),
            ],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a struct literal co-owning a live Shared must raise its count"
        );
    }

    /// A field built by `share new T()` starts its own count at 1, which is
    /// the struct's — no inc.
    #[test]
    fn test_balance_struct_literal_fresh_shared_field_emits_no_inc() {
        let prog = run_on(
            vec![local(1, HirType::User(TypeId::new(3)))],
            vec![decl(
                1,
                HirType::User(TypeId::new(3)),
                struct_literal(shared_alloc()),
            )],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 0);
    }

    /// A one-function program with a `Consumes` `Shared` parameter whose body
    /// is `stmts`, ending on `result` when given.
    fn run_on_param_body(stmts: Vec<HirStmt>, result: Option<HirExpr>) -> HirProgram {
        let mut body = HirBlock::new(stmts, sp());
        body.result = result.map(Box::new);
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            params: vec![shared_param(1, ParamRcConvention::Consumes)],
            return_type: shared_ty(),
            body,
            locals: vec![local(0, shared_ty())],
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog
    }

    /// `return s;` on a `Shared` parameter hands the caller a reference the
    /// caller releases as a call result; the parameter's own count stays its
    /// caller's. Without the inc the two releases share one count.
    #[test]
    fn test_return_shared_param_emits_inc() {
        let ret = HirStmt::new(HirStmtKind::Return(Some(param_expr(1))), sp());
        let prog = run_on_param_body(vec![ret], None);
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a returned Shared parameter must be co-owned at the return"
        );
    }

    /// The same parameter as the body's tail — the implicit return.
    #[test]
    fn test_tail_shared_param_emits_inc() {
        let prog = run_on_param_body(Vec::new(), Some(param_expr(1)));
        assert_eq!(count_incs(&prog.functions[0].body), 1);
    }

    const SOURCE: u32 = 0;
    const ALIAS: u32 = 1;
    const OTHER: u32 = 2;

    /// `<local>.f` read as a statement: a projection whose receiver is the local.
    fn projection_read(local: u32) -> HirStmt {
        let read = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(local_expr(local, shared_ty())),
                0,
                TypeId::new(1),
            )),
        );
        HirStmt::new(HirStmtKind::Expression(read), sp())
    }

    /// `sink(<local>)`: a call argument, a position that hands a reference on.
    fn pass_to_a_call(local: u32) -> HirStmt {
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(7)),
                args: vec![local_expr(local, shared_ty())],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(call), sp())
    }

    /// `let src = SharedAlloc; let alias = src; let other = SharedAlloc;`
    /// followed by `tail`, run through the pass.
    fn run_alias_fixture(tail: Vec<HirStmt>) -> HirProgram {
        let mut stmts = vec![
            decl(SOURCE, shared_ty(), shared_alloc()),
            decl(ALIAS, shared_ty(), local_expr(SOURCE, shared_ty())),
            decl(OTHER, shared_ty(), shared_alloc()),
        ];
        stmts.extend(tail);
        run_on(
            vec![
                local(SOURCE, shared_ty()),
                local(ALIAS, shared_ty()),
                local(OTHER, shared_ty()),
            ],
            stmts,
        )
    }

    /// The journal the pass files for [`ALIAS`], and whether the alias dropped its pair.
    fn alias_verdict(tail: Vec<HirStmt>) -> (Decision, bool) {
        let recording = recorder().expect("a fresh thread is not recording");
        let prog = run_alias_fixture(tail);
        let decision = recording
            .take()
            .into_iter()
            .find(|d| d.subject == Subject::AliasRefcountPair && d.detail.contains("`l1`"))
            .expect("an alias candidate files one verdict");
        (
            decision,
            prog.functions[0].locals[ALIAS as usize].refcount_pair_is_net_zero,
        )
    }

    #[test]
    fn test_journal_alias_read_once_as_projection_drops_its_pair() {
        let (d, dropped) = alias_verdict(vec![projection_read(ALIAS)]);
        assert_eq!(d.outcome, Outcome::Applied(Reason::AliasHeldBySource));
        assert!(dropped);
    }

    #[test]
    fn test_journal_alias_read_twice_keeps_its_pair() {
        let (d, dropped) = alias_verdict(vec![projection_read(ALIAS), projection_read(ALIAS)]);
        assert_eq!(d.outcome, Outcome::Declined(Blocker::AliasReadMoreThanOnce));
        assert!(d.detail.contains("2 times"), "got: {}", d.detail);
        assert!(!dropped);
    }

    #[test]
    fn test_journal_alias_never_read_keeps_its_pair() {
        let (d, dropped) = alias_verdict(Vec::new());
        assert_eq!(
            d.outcome,
            Outcome::Declined(Blocker::AliasNotReadAsProjectionReceiver)
        );
        assert!(!dropped);
    }

    #[test]
    fn test_journal_alias_repointed_keeps_its_pair() {
        let (d, dropped) = alias_verdict(vec![
            projection_read(ALIAS),
            assign_stmt(ALIAS, local_expr(OTHER, shared_ty())),
        ]);
        assert_eq!(d.outcome, Outcome::Declined(Blocker::AliasRepointed));
        assert!(!dropped);
    }

    #[test]
    fn test_journal_alias_source_repointed_keeps_its_pair() {
        let (d, dropped) = alias_verdict(vec![
            projection_read(ALIAS),
            assign_stmt(SOURCE, local_expr(OTHER, shared_ty())),
        ]);
        assert_eq!(d.outcome, Outcome::Declined(Blocker::AliasSourceRepointed));
        assert!(!dropped);
    }

    #[test]
    fn test_journal_alias_source_passed_on_keeps_its_pair() {
        let (d, dropped) = alias_verdict(vec![projection_read(ALIAS), pass_to_a_call(SOURCE)]);
        assert_eq!(
            d.outcome,
            Outcome::Declined(Blocker::AliasSourceReadByConsumer)
        );
        assert!(!dropped);
    }

    /// The journal reads the verdicts the stamp is written from: the same
    /// fixtures stamp the same `refcount_pair_is_net_zero` with a recorder open or not.
    #[test]
    fn test_stamp_is_unchanged_by_recording() {
        let fixtures: [fn() -> Vec<HirStmt>; 3] = [
            || vec![projection_read(ALIAS)],
            || vec![projection_read(ALIAS), projection_read(ALIAS)],
            || vec![projection_read(ALIAS), pass_to_a_call(SOURCE)],
        ];
        for tail in fixtures {
            let quiet = run_alias_fixture(tail());
            let recording = recorder().expect("a fresh thread is not recording");
            let noisy = run_alias_fixture(tail());
            drop(recording);
            let stamps = |p: &HirProgram| {
                p.functions[0]
                    .locals
                    .iter()
                    .map(|l| l.refcount_pair_is_net_zero)
                    .collect::<Vec<_>>()
            };
            assert_eq!(stamps(&quiet), stamps(&noisy));
        }
    }

    /// `return local;` moves the local's own count: its scope-exit dec is
    /// skipped at that exit, so an inc here would leak one reference per call.
    #[test]
    fn test_return_shared_local_emits_no_inc() {
        let ret = HirStmt::new(HirStmtKind::Return(Some(local_expr(0, shared_ty()))), sp());
        let prog = run_on_param_body(vec![decl(0, shared_ty(), shared_alloc()), ret], None);
        assert_eq!(count_incs(&prog.functions[0].body), 0);
    }

    /// `let q = make().shared;` — the projection runs a call, so no inc can be
    /// re-emitted for it. The classifier refuses the chain and the pass must
    /// not emit an inc the matching dec (also withheld) would not balance.
    #[test]
    fn test_balance_projection_over_call_alias_emits_no_inc() {
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(3)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let init = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Field(HirFieldExpr::new(Box::new(call), 0, TypeId::new(1))),
        );
        let prog = run_on(
            vec![local(1, shared_ty())],
            vec![decl(1, shared_ty(), init)],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 0);
    }

    /// `let alias = cur; alias.f;` — one projection read of an earlier-declared
    /// source is net-zero, so the alias takes no inc at its declaration.
    #[test]
    fn test_balance_net_zero_projection_alias_emits_no_inc() {
        let prog = run_alias_fixture(vec![projection_read(ALIAS)]);
        assert_eq!(count_incs(&prog.functions[0].body), 0);
        assert!(prog.functions[0].locals[ALIAS as usize].refcount_pair_is_net_zero);
    }

    /// The same alias read twice keeps its pair: the net-zero proof admits one
    /// read only, so the declaration's inc must stay.
    #[test]
    fn test_balance_twice_read_alias_keeps_its_inc() {
        let prog = run_alias_fixture(vec![projection_read(ALIAS), projection_read(ALIAS)]);
        assert_eq!(count_incs(&prog.functions[0].body), 1);
        assert!(!prog.functions[0].locals[ALIAS as usize].refcount_pair_is_net_zero);
    }

    /// `let q = p;` where `p` is a `Consumes` `Shared` parameter: the parameter's
    /// reference is a live strong reference, so `q` co-owns it and must inc.
    #[test]
    fn test_balance_consumes_param_alias_emits_inc() {
        let prog = run_on_param_body(vec![decl(0, shared_ty(), param_expr(1))], None);
        assert_eq!(count_incs(&prog.functions[0].body), 1);
    }

    /// `return obj.shared;` hands the caller a count of its own, so the
    /// projection is co-owned at the return. A bare local would not be.
    #[test]
    fn test_return_shared_field_projection_emits_inc() {
        let obj = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::Unit)),
            HirExprKind::Local(LocalId::new(0)),
        );
        let field = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Field(HirFieldExpr::new(Box::new(obj), 0, TypeId::new(2))),
        );
        let return_stmt = HirStmt::new(HirStmtKind::Return(Some(field)), sp());
        let prog = run_on(
            vec![local(0, HirType::HeapOwned(Box::new(HirType::Unit)))],
            vec![return_stmt],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 1);
    }

    /// `Cell::Full(s)` stores a live `Shared` into an enum payload, which the
    /// scope-exit `DropEnumPayload` releases. The payload is a second reference.
    #[test]
    fn test_balance_enum_payload_alias_emits_inc() {
        let cell_ty = HirType::User(TypeId::new(4));
        let variant = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            cell_ty.clone(),
            HirExprKind::EnumCtor {
                enum_ty: TypeId::new(4),
                variant_index: 0,
                discriminant: 0,
                payload: vec![local_expr(0, shared_ty())],
            },
        );
        let prog = run_on(
            vec![local(0, shared_ty()), local(1, cell_ty.clone())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                decl(1, cell_ty, variant),
            ],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "an enum payload co-owning a live Shared must raise its count"
        );
    }

    /// `arr[0] = p;` stores a live `Shared` into an array slot, which the
    /// container's per-element release decrements. The store raises the count.
    #[test]
    fn test_balance_index_store_of_shared_emits_inc() {
        let target = HirLValue::Index {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::HeapOwned(Box::new(shared_ty())),
                HirExprKind::Local(LocalId::new(0)),
            )),
            idx: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        };
        let store = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(local_expr(1, shared_ty())),
            }),
        );
        let prog = run_on(
            vec![
                local(0, HirType::HeapOwned(Box::new(shared_ty()))),
                local(1, shared_ty()),
            ],
            vec![
                decl(1, shared_ty(), shared_alloc()),
                HirStmt::new(HirStmtKind::Expression(store), sp()),
            ],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 1);
        assert_eq!(count_decs(&prog.functions[0].body), 0);
    }

    /// `arr[i]` read into a binding aliases the slot's reference, so the
    /// binding co-owns it and must inc, like a field projection does.
    #[test]
    fn test_balance_index_element_alias_emits_inc() {
        let arr = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(shared_ty())),
            HirExprKind::Local(LocalId::new(0)),
        );
        let element = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(arr),
                idx: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                )),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        );
        let prog = run_on(
            vec![
                local(0, HirType::HeapOwned(Box::new(shared_ty()))),
                local(1, shared_ty()),
            ],
            vec![decl(1, shared_ty(), element)],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 1);
    }

    /// `q = p;` in tail-result position (a single-expression body) must balance
    /// exactly like the statement form: one inc of the new and one dec of the
    /// old referent, appended to the block's statements.
    #[test]
    fn test_balance_tail_result_reassign_emits_inc_and_dec() {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(local_expr(0, shared_ty())),
            }),
        );
        let prog = run_on_result(vec![local(0, shared_ty()), local(1, shared_ty())], assign);
        assert_eq!(count_incs(&prog.functions[0].body), 1);
        assert_eq!(count_decs(&prog.functions[0].body), 1);
    }

    /// `let a = SharedAlloc; let b = a;` as the body of a function of the given
    /// `kind` and `carried_body` flag, run through the pass.
    fn run_alias_body(kind: HirFunctionKind, carried_body: bool) -> HirProgram {
        let body = vec![
            decl(0, shared_ty(), shared_alloc()),
            decl(1, shared_ty(), local_expr(0, shared_ty())),
        ];
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            kind,
            carried_body,
            return_type: HirType::Unit,
            body: HirBlock::new(body, sp()),
            locals: vec![local(0, shared_ty()), local(1, shared_ty())],
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog
    }

    /// A destructor's fields are released by the field plan, not the local
    /// scope, so its body takes no balancing inc. The same body in a free
    /// function does, which is the non-vacuity check.
    #[test]
    fn test_balance_destructor_alias_emits_no_inc() {
        let dtor = HirFunctionKind::Destructor {
            class: TypeId::new(1),
            self_param: ParamId::new(0),
        };
        assert_eq!(
            count_incs(&run_alias_body(HirFunctionKind::Free, false).functions[0].body),
            1
        );
        assert_eq!(
            count_incs(&run_alias_body(dtor, false).functions[0].body),
            0
        );
    }

    /// A stdlib body carried from the stdlib build already holds its refcount
    /// statements, so this pass must not add a second set.
    #[test]
    fn test_balance_carried_body_alias_emits_no_inc() {
        assert_eq!(
            count_incs(&run_alias_body(HirFunctionKind::Free, false).functions[0].body),
            1
        );
        assert_eq!(
            count_incs(&run_alias_body(HirFunctionKind::Free, true).functions[0].body),
            0
        );
    }
}
