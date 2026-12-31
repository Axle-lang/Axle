//! Inserts `RefcountInc` at every alias site of a `HeapShared` binding, so the strong count
//! matches the live reference set.
//!
//! `let q = p` on a `Shared<T>` gives two bindings that `drop_insertion` each releases at scope
//! exit. Without the matching inc the count falls below the live count and double-frees. The inc
//! goes before any `VariableDecl` whose init aliases a live `HeapShared`: a bare local, or a
//! side-effect-free projection chain (`obj.shared`, `arr[i]`, `*p`, `Cast`). A chain that runs a
//! call is read once into a name first, and a value that branches raises on each path
//! (`owned_value`). A `SharedAlloc` or a `Shared`-returning call already starts the count at 1.
//!
//! Reassignment `q = p` balances the same way, inc before dec, so a self-assign never frees
//! transiently. An `EnumCtor` payload or a struct literal field that aliases a strong ref is
//! co-ownership too.
//!
//! A `return` hands its caller a reference of its own, since the caller releases a call result.
//! A returned parameter or projection is therefore co-owned at the `return`. A returned local is
//! not: its scope-exit dec is skipped at that exit, so its own count is the one that moves.
//!
//! # Why the verdict is not made here
//!
//! The co-ownership classification lives in [`axle_sema_facts::ownership::rc`]. `drop_insertion`
//! reads the same verdict for the scope-exit dec. Were the two decided separately, a shape that one
//! recognised and the other did not would move the count by one.
//!
//! The incremented set equals the decremented set: a strict `HeapShared<T>` and a
//! `Nullable<HeapShared<T>>`. `HeapWeak<T>` is never incremented here; its alias balancing belongs
//! to `drop_insertion`.
//!
//! `Destructor` functions are skipped on both sides. A synthesised dtor's fields are released by
//! the field plan, not by the local scope.
//!
//! Entry: after `ownership::check`, before `drop_insertion`, so the incs pair with the decs that
//! pass emits at scope exit.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirFunctionKind, ParamRcConvention, PointerNullability};

use axle_hir::expr::{AggregateFlow, HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    rewrite_value_blocks, rewrite_value_blocks_in_stmt, walk_block_rewrite, walk_stmt_rewrite,
    HirStmtRewrite,
};

use axle_sema_facts::ownership::rc::{alias_pair_verdicts, classify_init, RcInitSource};

use crate::hir_passes::LocalMinter;

use super::alias_pair_journal::AliasPairJournal;

mod count_stmts;
mod owned_value;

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

    // `Borrows` parameters are proven non-retaining, so their co-ownership inc is net-zero.
    // This is the one place that elides it.
    let borrows_params: HashSet<ParamId> = f
        .params
        .iter()
        .filter(|p| p.rc_convention == ParamRcConvention::Borrows)
        .map(|p| p.id)
        .collect();

    // Stamped once here, so `drop_insertion` reads the answer. That pass folds a first store into
    // a declaration before it walks, so a set computed on each side would see two bodies.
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
        minter: LocalMinter::for_function(f),
        read_once: HashSet::new(),
    };
    walker.rewrite_block(&mut f.body);

    // The body's tail is its implicit return; a nested block's tail is not.
    if let Some(tail) = f.body.result.as_deref_mut() {
        walker.own_value(tail);
    }
    let tail_inc = f
        .body
        .result
        .as_deref()
        .and_then(|tail| walker.return_co_own_inc(tail));
    let minter = walker.minter;
    f.body.stmts.extend(tail_inc);
    minter.commit_to(f);
}

struct Walker<'a> {
    ids: &'a mut NodeIdAllocator,
    /// `LocalId → type` for the alias and reassign balancing. A map keeps each lookup O(1).
    local_tys: &'a HashMap<LocalId, HirType>,
    /// `LocalId → nullability`, so an inc and a dec over one binding agree on the null guard.
    local_nullability: &'a HashMap<LocalId, PointerNullability>,
    /// `ParamId → nullability`, stamped by the same pass from the call sites.
    param_nullability: &'a HashMap<ParamId, PointerNullability>,
    /// `Borrows` parameters, whose co-ownership inc is elided. See [`rewrite_function`].
    borrows_params: &'a HashSet<ParamId>,
    /// The bindings stamped `refcount_pair_is_net_zero`. See [`alias_pair_verdicts`].
    covered: &'a HashSet<LocalId>,
    /// Mints the names of [`Self::read_once`].
    minter: LocalMinter,
    /// The names minted to read once a source that runs a call. Each is raised
    /// where it is declared and handed on, so its declaration owes nothing.
    read_once: HashSet<LocalId>,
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

    /// The `HeapShared` source that `init` aliases, when the alias creates a strong reference the
    /// dec side releases. A bare local, or a pure projection chain rooted at one. `None` for a
    /// fresh allocation, whose count already starts at 1.
    fn aliased_shared_source<'e>(&self, init: &'e HirExpr) -> Option<&'e HirExpr> {
        // One verdict, shared with the dec side, so the pair cannot come apart.
        let RcInitSource::AliasIncDue(src) = classify_init(init, self.local_tys) else {
            return None;
        };
        // A `Borrows` parameter carries no inc on either side.
        if let HirExprKind::Param(id) = &src.kind {
            if self.borrows_params.contains(id) {
                return None;
            }
        }
        Some(src)
    }

    /// The refcount statements to run **before** the assignment `a`, so each `Shared` reference
    /// it aliases is matched by an inc against the dec that scope-exit teardown emits.
    ///
    /// - `q = p` rebinds a local: inc the new referent, then dec the old one. Inc first, so a
    ///   self-assign (`q = q`) never drops the count to zero mid-statement.
    /// - `obj.field = p` and `arr[i] = p` co-own the stored reference: inc it. The field's
    ///   `synth_destructors` dec, or the container's per-element dec, releases it at scope exit.
    ///   The source keeps its own dec, so N stores raise the count by N and N slot decs plus the
    ///   source dec reach zero once. The old referent is `drop_insertion`'s, after the store.
    ///
    /// Runs for a statement assignment and for a block's tail result. A single-expression body
    /// lowers `self.field = p` to the result, so that path must balance it too.
    fn balance_assign(&mut self, a: &HirAssignExpr, span: Span) -> Vec<HirStmt> {
        let mut pre = Vec::new();
        match &a.target {
            HirLValue::Local(dst) => {
                let dst = *dst;
                if let Some(dst_ty) = self.lookup_type(dst).cloned() {
                    if dst_ty.is_strong_refcounted() {
                        if let Some(src) = self.aliased_shared_source(&a.value) {
                            pre.push(self.mk_inc_stmt(src, span));
                            pre.push(self.mk_refcount_dec_stmt(dst, dst_ty, span));
                        }
                    }
                }
            }
            HirLValue::Index { .. } | HirLValue::Field { .. } => {
                if a.value.ty.is_strong_refcounted() {
                    if let Some(src) = self.aliased_shared_source(&a.value) {
                        pre.push(self.mk_inc_stmt(src, span));
                    }
                }
            }
            // A rewritable body names a stored `Shared<T>` parameter by its entry binding
            // ([`super::rebound_shared_params`]), so a `Param` store here is one that pass
            // leaves alone.
            HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {}
        }
        pre
    }

    /// Emits a co-ownership `RefcountInc` for each strong operand an aggregate in `expr` aliases:
    /// an `EnumCtor` payload (released by `DropEnumPayload`) or a struct literal field (released by
    /// the struct's destructor). The source keeps its own dec, so this is co-ownership, not a move.
    /// A fresh allocation operand gets no inc: its count already starts at 1 and is the
    /// aggregate's ownership.
    ///
    /// A literal that nothing tears down keeps its inc with no dec. That leaks one count, which
    /// is the safer error: the missing inc would underflow every literal that is torn down.
    ///
    /// An aggregate stored in another is descended into, since the outer teardown releases the
    /// inner one. Descends through `Cast`, an `Assign` value and the value-out branches of
    /// `match`, `?:` and `??`. It does not enter a nested block's statements or a hoisted body,
    /// which the statement walk covers, so no site is counted twice.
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

    /// Pushes the `RefcountInc` an aggregate operand owes when it aliases a live strong reference.
    fn co_own_operand(&mut self, operand: &HirExpr, span: Span, out: &mut Vec<HirStmt>) {
        if !operand.ty.is_strong_refcounted() {
            return;
        }
        if let Some(src) = self.aliased_shared_source(operand) {
            let inc = self.mk_inc_stmt(src, span);
            out.push(inc);
        }
    }

    /// The `RefcountInc` a returned strong reference owes, when it aliases a parameter or a
    /// projection.
    ///
    /// The caller releases a call result as a sole owner, so the returned value needs a count of
    /// its own. A parameter's count belongs to its caller, and `own` lends one more reference
    /// without taking the caller's. A projection's count belongs to its container.
    ///
    /// A bare local needs none. `drop_insertion` skips the scope-exit dec of a local the exit value
    /// reads, so that local's own count is the one that leaves.
    fn return_co_own_inc(&mut self, value: &HirExpr) -> Option<HirStmt> {
        if !value.ty.is_strong_refcounted() {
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
        if let Some(result) = block.result.as_deref_mut() {
            self.own_assigned_value(result);
        }

        // A tail-result assignment is not a statement, so `walk_block_rewrite` misses it. Its
        // inc goes to `block.stmts`, which run before the result.
        let mut tail_pre = match block.result.as_ref().map(|r| (&r.kind, r.span)) {
            Some((HirExprKind::Assign(a), span)) => self.balance_assign(a, span),
            _ => Vec::new(),
        };

        // A tail-result aggregate co-owns its `Shared` operand, so its inc also goes to `stmts`.
        if let Some(result) = block.result.as_deref() {
            self.collect_aggregate_incs(result, &mut tail_pre);
        }
        block.stmts.extend(tail_pre);

        // `walk_block_rewrite` skips `block.result`, so value blocks there are walked here.
        if let Some(result) = block.result.as_mut() {
            rewrite_value_blocks(self, result);
        }
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Must run before `owned_value` reads the statement.
        self.own_values_taken_by(&mut stmt);
        // A `let` aliasing a strong binding is balanced here, and assignments go through
        // `balance_assign`. Each arm also scans its value for aggregate operands, so no
        // aggregate is balanced twice.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            // A net-zero binding takes no share. `drop_insertion` withholds its dec from the
            // same stamp.
            if decl.ty.is_strong_refcounted() && !self.covered.contains(&decl.local) {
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
        // Shared aliases inside value-position blocks, such as a `match` arm body, are
        // out of `walk_stmt_rewrite`'s reach.
        rewrite_value_blocks_in_stmt(self, &mut stmt);
        walk_stmt_rewrite(self, stmt, out);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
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

    /// Index of the first `RefcountInc` / `RefcountDec` expression statement, to assert their
    /// relative order.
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

    /// `let q = obj.shared;` where the field is a `HeapShared` must emit a `RefcountInc` over
    /// the field read. Without it the scope-exit dec runs against a count never raised, and
    /// frees the object out from under `obj`.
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
                index: FieldIndex::new(0),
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
                    index: FieldIndex::new(0),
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
    /// body (`Name(p) { self.item = p; }`) lowers the field store to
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
                    index: FieldIndex::new(0),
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
                FieldIndex::new(0),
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
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(call),
                FieldIndex::new(0),
                TypeId::new(1),
            )),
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
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(obj),
                FieldIndex::new(0),
                TypeId::new(2),
            )),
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
                variant_index: VariantIndex::new(0),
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
