//! Conditional-fault elision — the consumer.
//!
//! `fault_summary` extracts, per function, the relational guard `P` under which
//! it faults (returns `null`). This module discharges `¬P` at a call site — when
//! the caller's dominating guards + non-negativity prove the fault impossible —
//! and **retargets** the whole `recv.f(args) ?? default` idiom to `f`'s happy-path
//! expression, substituted for the actuals: no call, no nullable box, no `??`.
//!
//! **General, not container-specific.** The recognition keys on shape: a function
//! that faults `null` on `idx < 0 || idx >= self.<F>` and otherwise returns
//! `self.<D>[idx]` is a *bounded read*; a function returning `self.<F>` is a
//! *length accessor*; they compose when they name the same field `F`. `ArrayList`
//! is the first instance — a `Matrix`, a user `RingBuffer` with the same shapes
//! drop in with no change.
//!
//! **Soundness (the most dangerous rewrite in the compiler).** A retarget turns a
//! null-returning call into a raw unchecked access. Every gate defaults to
//! keeping the call: the fault guard must be *fully* discharged
//! (`0 <= idx < recv.len`), the element must be an ownership-free scalar (an
//! unchecked read *returned* as a co-owned `Shared<T>` double-frees), and the
//! discharge is purely from a **dominating** guard on the same binding plus a
//! proven non-negativity — never a guess.
//!
//! The symmetric **write channel** (`write`) retargets a statement-context
//! `recv.set(i, v)` whose out-of-range `throw` the same proof discharges to a raw
//! unchecked store `recv.<D>[i] = v`.
//!
//! The walk (`Lower`) lives here; the fault-guard *recognition* (`recognise`), the
//! guard-*invalidation* set (`kill`), the stateless graft helpers (`splice`), and
//! the write channel (`write`) are the focused submodules.

mod guard;
mod kill;
mod recognise;
mod splice;
mod write;

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    refresh_subtree_ids, FunctionId, HirBlock, HirElse, HirExpr, HirExprKind, HirProgram, HirStmt,
    HirStmtKind, LocalId, NodeIdAllocator, TypeId,
};
use axle_sema_kernel::relational::Dbc;

use std::collections::HashSet;

use crate::hir_analyses::relational::interproc_fault::{entry_facts, receiver_meta, RecvMeta};

use crate::hir_analyses::relational::grow::{method_table, MethodTable};
use crate::hir_analyses::relational::nonneg::nonneg_locals;
use kill::{assigned_bindings, invalidates_all_guards};
use recognise::{bounded_reads, length_accessor_fields, BoundedRead, LenAccessor};
pub(super) use recognise::{length_return, non_fault_return, oob_guard_shape};
use splice::{binding, call_fid, substitute};
pub(super) use write::single_index_store;
use write::{bounded_writes, BoundedWrite};

/// The names of the functions the **write** channel recognises as bounded-write
/// accessors — the recogniser alone, before any proof discharges anything.
///
/// Exposed for tests because the two halves fail independently and hide each
/// other: a recogniser that matches nothing looks exactly like a proof that
/// discharges nothing, and that is precisely how this channel stayed dead on
/// every real container while a sample written to its expected shape kept it
/// green. A test on the end-to-end elision can only say "nothing happened"; this
/// says *which* shapes were accepted.
#[cfg(test)]
pub(crate) fn recognised_bounded_writes(program: &HirProgram) -> Vec<String> {
    let mut names: Vec<String> = bounded_writes(program)
        .keys()
        .filter_map(|fid| program.functions.get(fid.0 as usize))
        .map(|f| f.name.clone())
        .collect();
    names.sort();
    names
}

/// Entry point: retarget every dischargeable bounded-read idiom in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    let reads = bounded_reads(program);
    // The write channel: `recv.set(i, v)` retargeted to a raw unchecked store
    // when the same proof discharges its out-of-range `throw`.
    let writes = bounded_writes(program);
    if reads.is_empty() && writes.is_empty() {
        return;
    }
    // Interprocedural entry facts: per closed-world function, everything every
    // call site guarantees about its actuals, as difference relations over the
    // callee's canonical interface keys. A local `i < Param(n)` guard composes
    // with `Param(n) <= ContainerSize(Param(r))` from this store into the
    // retargetable `i < recv.size()`.
    let entry = entry_facts(program);
    // Which parameters are containers whose length a guard can be synthesised
    // against, and the class / field / width codegen needs to read it. Pure type
    // metadata — deliberately not bundled with the relation above, which is what
    // let the relational half stay one distinguished pair.
    let recv_meta = receiver_meta(program);
    // A class → its length-accessor field set: fields `F` some `return self.<F>`
    // accessor exposes, so a guard `i < recv.len()` proves `i < recv.<F>`.
    let lengths = length_accessor_fields(program);
    // A same-class accessor lowers to a `Method` call; resolve it to the
    // monomorphised `FunctionId` the tables are keyed by.
    let table = method_table(program);
    // The recognised pure-accessor functions (length accessors ∪ bounded reads):
    // the only calls that can appear between a guard and its access **without**
    // invalidating the guard, because they mutate nothing. Every other call may
    // shrink a container and drops all length-guards (`invalidates_all_guards`).
    let pure: HashSet<FunctionId> = reads
        .keys()
        .copied()
        .chain(lengths.values().map(|a| a.fid))
        .collect();

    // The between-variable / interprocedural proof bridge: every `recv.get(i)` /
    // `recv.set(i, v)` call node the relational dataflow proved `0 <= i <
    // recv.size()` at — a bound its syntactic guard walk cannot see. Taken (not
    // cloned): `fault_lower` is its last reader, and it is rebuilt every compile.
    let dataflow_discharged = std::mem::take(&mut program.discharged_faults);

    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        if f.is_async || f.carried_body {
            continue;
        }
        let nonneg = nonneg_locals(&f.body);
        let empty_entry = Dbc::new();
        let fn_entry = entry.get(&f.id).unwrap_or(&empty_entry);
        let fn_recv: &[Option<RecvMeta>] = recv_meta.get(&f.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut lower = Lower {
            reads: &reads,
            writes: &writes,
            lengths: &lengths,
            table: &table,
            pure: &pure,
            nonneg: &nonneg,
            entry: fn_entry,
            recv_meta: fn_recv,
            dataflow_discharged: &dataflow_discharged,
            ids: &mut ids,
        };
        lower.block(&mut f.body, &[]);
    }
    program.restore_node_id_allocator(ids);
}

/// The per-function retargeting walk, threading the dominating `i < recv.len()`
/// guards.
struct Lower<'a> {
    reads: &'a HashMap<FunctionId, BoundedRead>,
    writes: &'a HashMap<FunctionId, BoundedWrite>,
    lengths: &'a HashMap<(TypeId, u32), LenAccessor>,
    table: &'a MethodTable,
    /// Recognised pure-accessor functions — see [`run`]. A call outside this set
    /// invalidates every dominating length-guard.
    pure: &'a HashSet<FunctionId>,
    nonneg: &'a HashSet<LocalId>,
    /// This function's interprocedural entry facts, over its canonical interface
    /// keys. A local guard `i < Param(n)` synthesises a length-guard on any
    /// receiver parameter this store relates `Param(n)` to.
    entry: &'a Dbc,
    /// Per parameter position, the container metadata a synthesised length-guard
    /// needs — `None` for a parameter that is not a length-exposing container.
    recv_meta: &'a [Option<RecvMeta>],
    /// The `recv.get(i)` / `recv.set(i, v)` call node ids the relational dataflow
    /// proved `0 <= i < recv.size()` at (`HirProgram::discharged_faults`) —
    /// an upper+lower discharge this walk consumes directly, without a syntactic
    /// dominating guard.
    dataflow_discharged: &'a HashSet<axle_hir::HirNodeId>,
    ids: &'a mut NodeIdAllocator,
}

/// A dominating guard `bound < recv.len()` in force: the guarded binding and the
/// receiver / length-accessor it is bounded by.
#[derive(Clone, Copy)]
struct LenGuard {
    /// The bounded index binding (`Local`/`Param`).
    idx: Binding,
    /// The receiver binding the length accessor is called on.
    recv: Binding,
    /// The class + length-accessor field the guard proves `idx <` .
    class: TypeId,
    field: u32,
    /// Bit-width of the length accessor's return type (`TS`): the guard bound
    /// `B = recv.len()` satisfies `B <= max(TS)`, so an index cast into any type
    /// at least this wide cannot truncate a value in `[0, B)`.
    len_bits: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Binding {
    Local(u32),
    Param(u32),
}

impl Lower<'_> {
    /// Walk a block, threading the dominating guards **and killing a guard the
    /// moment a prior sibling statement may invalidate it**: a guard proven at the
    /// block head holds for each statement until — in program order — some earlier
    /// statement either reassigns / takes the address of its index or receiver
    /// binding ([`assigned_bindings`]), or performs a mutating call / field store
    /// that could shrink the container ([`invalidates_all_guards`], which drops
    /// *all* guards). This is the whole soundness of trusting a loop-header guard
    /// inside a body that also mutates: `v = get(i)` sees the guard, a following
    /// `i = i + 1` or `list.clear()` kills it for everything after.
    fn block(&mut self, b: &mut HirBlock, guards: &[LenGuard]) {
        let mut cur = guards.to_vec();
        for s in &mut b.stmts {
            self.stmt(s, &cur);
            // A mutating call or a field / pointer store may shrink a container
            // through an alias or the heap — no snapshot `recv.len()` bound
            // survives it, so drop every guard, not only the ones naming a
            // reassigned binding.
            if invalidates_all_guards(s, self.pure, self.table) {
                cur.clear();
            } else {
                let killed = assigned_bindings(s);
                if !killed.is_empty() {
                    cur.retain(|g| !killed.contains(&g.idx) && !killed.contains(&g.recv));
                }
            }
        }
        if let Some(r) = &mut b.result {
            self.expr(r, &cur);
        }
    }

    /// Route each statement. The block-bearing kinds recurse structurally so the
    /// kill-tracking and the dominating-guard extension hold inside them; every
    /// leaf kind delegates expression descent to [`ExprWalk`], under the guards
    /// minus any binding this same statement reassigns (a statement that both
    /// reads and writes a binding must not trust a guard on it).
    ///
    /// An `if let` chain, not a `match &s.kind`: the routing names four loop
    /// kinds, and a `match` covering them is a full-statement-walk shape the
    /// exhaustiveness watchdogs forbid outside `HirVisit*`. The chain keeps
    /// descent explicit where guard sets differ per sub-block (then vs else, body
    /// under the header guard) — which a uniform `walk_hir_stmt_mut` cannot express.
    fn stmt(&mut self, s: &mut HirStmt, guards: &[LenGuard]) {
        if let HirStmtKind::If(iff) = &mut s.kind {
            self.expr(&mut iff.condition, guards);
            let then_guards = self.extend(guards, &iff.condition);
            self.block(&mut iff.then_block, &then_guards);
            match &mut iff.else_arm {
                Some(HirElse::Block(b)) => self.block(b, guards),
                Some(HirElse::ElseIf(inner)) => self.stmt(inner, guards),
                None => {}
            }
        } else if let HirStmtKind::While(w) = &mut s.kind {
            self.expr(&mut w.condition, guards);
            // The header condition is re-checked before every iteration, so it
            // dominates the body: extend the guard set with it.
            let body_guards = self.extend(guards, &w.condition);
            self.block(&mut w.body, &body_guards);
        } else if let HirStmtKind::ForLoop(fl) = &mut s.kind {
            if let Some(init) = &mut fl.init {
                self.stmt(init, guards);
            }
            if let Some(cond) = &mut fl.condition {
                self.expr(cond, guards);
            }
            if let Some(upd) = &mut fl.update {
                self.expr(upd, guards);
            }
            let body_guards = match &fl.condition {
                Some(cond) => self.extend(guards, cond),
                None => guards.to_vec(),
            };
            self.block(&mut fl.body, &body_guards);
        } else if let HirStmtKind::DoWhile(dw) = &mut s.kind {
            // The condition is checked *after* the body — the first iteration is
            // unguarded, so it never extends the guard set.
            self.expr(&mut dw.condition, guards);
            self.block(&mut dw.body, guards);
        } else if let HirStmtKind::ForOf(fo) = &mut s.kind {
            self.expr(&mut fo.iterable, guards);
            self.block(&mut fo.body, guards);
        } else if let HirStmtKind::TryCatch(tc) = &mut s.kind {
            self.block(&mut tc.try_block, guards);
            for c in &mut tc.catches {
                self.block(&mut c.body, guards);
            }
            if let Some(fin) = &mut tc.finally_block {
                self.block(fin, guards);
            }
        } else if let HirStmtKind::TryResources(tr) = &mut s.kind {
            self.block(&mut tr.body, guards);
        } else if let HirStmtKind::Synchronized(sy) = &mut s.kind {
            if let Some(lock) = &mut sy.lock {
                self.expr(lock, guards);
            }
            self.block(&mut sy.body, guards);
        } else if let HirStmtKind::Block(b) = &mut s.kind {
            self.block(b, guards);
        } else if let HirStmtKind::Defer(inner) = &mut s.kind {
            // A `defer`red statement runs at scope exit, reordered past everything
            // after it — no dominating guard can be trusted inside it.
            self.stmt(inner, &[]);
        } else {
            // Statement-context set retarget: a `recv.set(i, v);` whose result is
            // discarded and whose fault this proof discharges becomes a raw
            // unchecked store. Tried under the *incoming* guards — the set is a
            // (non-pure) call, so the `invalidates_all_guards` zeroing below would
            // otherwise drop its own dominating guard before it could fire.
            if let HirStmtKind::Expression(e) = &mut s.kind {
                if let Some(store) = self.try_retarget_set(e, guards) {
                    *e = store;
                    return;
                }
            }
            // A leaf statement that both reads and writes a binding — or that
            // contains a mutating call / field store alongside a candidate access
            // — must not trust a guard on the mutated state for the access in the
            // same statement (evaluation order inside one statement is not tracked,
            // so a mutation anywhere in it conservatively invalidates all guards).
            let live: Vec<LenGuard> = if invalidates_all_guards(s, self.pure, self.table) {
                Vec::new()
            } else {
                let killed = assigned_bindings(s);
                guards
                    .iter()
                    .copied()
                    .filter(|g| !killed.contains(&g.idx) && !killed.contains(&g.recv))
                    .collect()
            };
            let mut w = ExprWalk {
                lower: self,
                guards: &live,
            };
            walk_hir_stmt_mut(&mut w, s);
        }
    }

    /// `guards` extended with the len-guard `cond` establishes, if any.
    fn extend(&self, guards: &[LenGuard], cond: &HirExpr) -> Vec<LenGuard> {
        let mut out = guards.to_vec();
        if let Some(g) = self.len_guard(cond) {
            out.push(g);
        }
        out
    }

    /// Retarget a `recv.f(args) ?? default` when `f` is a dischargeable bounded
    /// read; otherwise recurse.
    fn expr(&mut self, e: &mut HirExpr, guards: &[LenGuard]) {
        if let Some(retargeted) = self.try_retarget(e, guards) {
            *e = retargeted;
            return;
        }
        let mut w = ExprWalk {
            lower: self,
            guards,
        };
        walk_hir_expr_mut(&mut w, e);
    }

    /// If `e` is `recv.f(args) ?? default` with `f` a bounded read whose fault
    /// `0 <= idx < recv.<F>` is discharged, return the substituted happy path.
    fn try_retarget(&mut self, e: &HirExpr, guards: &[LenGuard]) -> Option<HirExpr> {
        let HirExprKind::NullCoalesce(nc) = &e.kind else {
            return None;
        };
        let HirExprKind::Call(c) = &nc.lhs.kind else {
            return None;
        };
        let fid = call_fid(c, self.table)?;
        let read = self.reads.get(&fid)?;
        if !read.elem_scalar {
            return None;
        }
        let recv = c.args.first()?;
        let idx = c.args.get(read.param)?;
        // The index actual is the guarded binding, or a *single* cast of it
        // (`i as i32`): peel exactly one cast — a nested cast (`(i as i8) as i32`)
        // could truncate through the inner type before the width gate sees it,
        // so it is rejected, not peeled.
        if !self.discharged(nc.lhs.id, recv, idx, &read.bound(), guards) {
            return None;
        }

        // Splice `f`'s happy path with `self ↦ recv`, `Param(p) ↦ args[p]`.
        let mut body = read.happy_path.clone();
        substitute(&mut body, recv, &c.args);
        refresh_subtree_ids(&mut body, self.ids);
        Some(body)
    }
}

/// A `HirVisitMut` that retargets under a fixed guard set — for the sub-trees the
/// structured `Lower` walk delegates to (call arguments, loop bodies).
struct ExprWalk<'a, 'b> {
    lower: &'a mut Lower<'b>,
    guards: &'a [LenGuard],
}
impl HirVisitMut for ExprWalk<'_, '_> {
    fn visit_expr(&mut self, e: &mut HirExpr) {
        if let Some(r) = self.lower.try_retarget(e, self.guards) {
            *e = r;
            return;
        }
        walk_hir_expr_mut(self, e);
    }

    /// A block reached through expression descent — a lambda body, a `Block` /
    /// `Ternary` / `Match`-arm expression — runs in its own control context, so
    /// re-enter the structured guard-tracking walk from scratch with **no**
    /// inherited guard rather than carrying this expression's guard set across.
    fn visit_block(&mut self, b: &mut HirBlock) {
        self.lower.block(b, &[]);
    }
}
