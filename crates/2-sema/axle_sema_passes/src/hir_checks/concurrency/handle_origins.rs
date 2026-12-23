//! Which launches a `Future` handle answers for — the exceptions it carries.
//!
//! A task or a machine raises where its handle is consumed, not where it
//! is launched: `spawn f()` and a call to a machine hand back a handle,
//! and the callee's throw is re-raised by the verb that drains it — `await`,
//! `.timeout(ms)`, `Future::all`. The callee's `!` set therefore travels with
//! the handle, and `exception_check` charges it where the handle goes:
//!
//! - **consumed in the frame that minted it** — at the consuming verb,
//!   against the catch frames active there and the function's own `!` set;
//! - **leaving that frame** — returned, passed to a call, stored anywhere but
//!   a local of the frame or an element of one, put in a struct or a tuple —
//!   against the function's own `!` set alone: the frame cannot see where the
//!   handle will be consumed, so no `catch` of its own covers it;
//! - **dying unconsumed** — discarded as a statement, or a local some path out
//!   of the frame reaches unread — against nothing: the runtime discards what
//!   an abandoned task raised, so neither a `catch` nor the function's own `!`
//!   set can stand for it.
//!
//! A handle the frame did not mint — a parameter, a field read — carries
//! nothing here: the frame that let it go answered for it. A call to a plain
//! function returning a `Future` counts as minting it, its `!` set naming
//! what the handle may raise (`HttpClient::getAsync … : Future<string> !
//! IOException`); the call is charged at its own site as well, since a plain
//! body may raise before it hands the handle over.
//!
//! This module answers *which launches* a handle-valued expression stands for,
//! within one function: a flow-insensitive union over every write into each
//! local, so a local written from two launches answers for both. What a launch
//! stands for is the reader's [`LaunchOrigins`]: the callees whose `!` sets the
//! handle carries here, the borrowed locals a task reads for
//! `concurrency::launch_check`.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::query::indices::TypeIndices;
use axle_hir::stmt::{HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::hir_analyses::shared::handle_flow::{self, Unread};

/// What the launches a handle is made of stand for — the one axis on which the
/// readers of [`HandleOrigins`] differ. The tracing through locals, elements,
/// branches and joins is shared.
pub(in crate::hir_checks) trait LaunchOrigins {
    /// What one launch contributes.
    type Origin: Copy + Eq + Hash;

    /// Fold what `spawn` contributes into `out`.
    fn of_spawn(&self, spawn: &HirSpawn, out: &mut HashSet<Self::Origin>);

    /// Fold what a call typed `Future<T>` contributes into `out`. `expr` is the
    /// call expression itself, whose type is the handle's.
    fn of_future_call(&self, expr: &HirExpr, call: &HirCallExpr, out: &mut HashSet<Self::Origin>);
}

/// The callees whose `!` sets a handle carries: a task's launched callee, and
/// a `Future`-returning call's own callee.
pub(in crate::hir_checks) struct CalleeResolver<'a, 'p> {
    pub(in crate::hir_checks) program: &'a HirProgram,
    pub(in crate::hir_checks) indices: &'a TypeIndices<'p>,
}

impl LaunchOrigins for CalleeResolver<'_, '_> {
    type Origin = FunctionId;

    fn of_spawn(&self, spawn: &HirSpawn, out: &mut HashSet<FunctionId>) {
        // A thread's result is not a handle a verb drains.
        if spawn.runtime.is_pooled() {
            out.extend(self.launched_callee(&spawn.call));
        }
    }

    fn of_future_call(&self, _expr: &HirExpr, call: &HirCallExpr, out: &mut HashSet<FunctionId>) {
        out.extend(self.call_fid(&call.target));
    }
}

/// `true` for a type a handle travels in as itself: a `Future<T>`, or an
/// array or a tuple holding one at any depth — the shapes a local of the
/// frame holds handles in and a consuming verb reads them out of. A class field
/// is not looked through, unlike `TypeReach::holds_future_handle`, which asks
/// what a launch operand carries anywhere inside.
pub(in crate::hir_checks) fn carries_handle(ty: &HirType) -> bool {
    if ty.is_future_handle() {
        return true;
    }
    if !matches!(ty, HirType::Array { .. } | HirType::Tuple(_)) {
        return false;
    }
    ty.contained_types().into_iter().any(carries_handle)
}

impl CalleeResolver<'_, '_> {
    /// The function a call target names, when it names one whose `!` set can be
    /// read: a constructor through the index (it has no positional method slot
    /// the shared resolver indexes), everything else through the program's
    /// resolver. `None` for a builtin, a function value, an import, a trait call
    /// — whose throws-clause is the contract's, read where the call is checked.
    pub(in crate::hir_checks) fn call_fid(&self, target: &HirCallTarget) -> Option<FunctionId> {
        if let HirCallTarget::Constructor(class) = target {
            return self.indices.constructor(*class);
        }
        self.program.resolve_call_fid(target)
    }

    /// The constructor `new class(...)` runs. A stdlib handle class registers its
    /// `_new` under its mangled symbol, never in the constructor index, and
    /// nominates it in `ClassFacts::handle_ctor` instead. Its facts are read with
    /// a `.get`: the check also runs over a program reached through recovering
    /// analysis, where an id on a poisoned node need not have been minted here.
    pub(in crate::hir_checks) fn ctor_fid(&self, class: TypeId) -> Option<FunctionId> {
        self.indices.constructor(class).or_else(|| {
            self.program
                .types
                .get(class.0 as usize)
                .and_then(|(_, def)| def.class_facts())
                .and_then(|facts| facts.handle_ctor)
        })
    }

    /// The launched callee of a task: the call's target, or the constructor a
    /// `spawn new T(...)` runs.
    fn launched_callee(&self, call: &HirExpr) -> Option<FunctionId> {
        if let HirExprKind::Call(c) = &call.kind {
            return self.call_fid(&c.target);
        }
        call.allocation_ctor_type()
            .and_then(|class| self.ctor_fid(class))
    }
}

/// Every local's launch origins, for one function.
pub(in crate::hir_checks) struct HandleOrigins<O> {
    by_local: HashMap<LocalId, HashSet<O>>,
}

impl<O: Copy + Eq + Hash> HandleOrigins<O> {
    /// Read every write into a local of `f` — a `let`, an assignment to the
    /// local or to one of its elements, a `for … of` element — and close the
    /// copies between locals.
    pub(in crate::hir_checks) fn traced<L>(launches: &L, f: &HirFunction) -> Self
    where
        L: LaunchOrigins<Origin = O>,
    {
        let mut writes = LocalWrites {
            launches,
            writes: Vec::new(),
        };
        writes.visit_block(&f.body);
        let mut by_local: HashMap<LocalId, HashSet<O>> = HashMap::new();
        // Each round can only add, and the origins are finitely many.
        loop {
            let mut grew = false;
            for (local, sources) in &writes.writes {
                let mut reached: HashSet<O> = sources.launches.clone();
                for copied in &sources.locals {
                    if let Some(set) = by_local.get(copied) {
                        reached.extend(set.iter().copied());
                    }
                }
                let entry = by_local.entry(*local).or_default();
                let before = entry.len();
                entry.extend(reached);
                grew |= entry.len() != before;
            }
            if !grew {
                return Self { by_local };
            }
        }
    }

    /// The origins of the launches the handle `local` holds may stand for,
    /// unordered.
    pub(in crate::hir_checks) fn of_local(&self, local: LocalId) -> impl Iterator<Item = O> + '_ {
        self.by_local.get(&local).into_iter().flatten().copied()
    }

    /// The handle locals of `f` that stand for at least one launch and that some
    /// path out of the function reaches without reading, in id order.
    ///
    /// E0769 and the abandoned-handle charge of `exception_check` both ask this
    /// question, so they agree on which handles are lost.
    pub(in crate::hir_checks) fn unread_at_exit<L>(
        &self,
        launches: &L,
        f: &HirFunction,
    ) -> Vec<LocalId>
    where
        L: LaunchOrigins<Origin = O>,
    {
        let mints = |value: &HirExpr| {
            carries_handle(&value.ty) && !self.reached(launches, value).is_empty()
        };
        let mut handles: Vec<LocalId> =
            handle_flow::handles_unread_at_exit(f, &mints, Unread::SomePath)
                .into_iter()
                .collect();
        handles.sort();
        handles
    }

    /// The origins of every launch the handle `expr` evaluates to may stand
    /// for, unordered.
    pub(in crate::hir_checks) fn reached<L>(&self, launches: &L, expr: &HirExpr) -> HashSet<O>
    where
        L: LaunchOrigins<Origin = O>,
    {
        let mut sources = Sources::default();
        collect(launches, expr, &mut sources);
        let mut all = sources.launches;
        for local in &sources.locals {
            if let Some(set) = self.by_local.get(local) {
                all.extend(set.iter().copied());
            }
        }
        all
    }
}

impl HandleOrigins<FunctionId> {
    /// Every local's minting callees, for one function.
    pub(in crate::hir_checks) fn of(
        program: &HirProgram,
        indices: &TypeIndices<'_>,
        f: &HirFunction,
    ) -> Self {
        Self::traced(&CalleeResolver { program, indices }, f)
    }

    /// The callees whose `!` sets the handle `expr` evaluates to may raise,
    /// in id order so the diagnostics come out in a stable order.
    pub(in crate::hir_checks) fn minters(
        &self,
        callees: &CalleeResolver<'_, '_>,
        expr: &HirExpr,
    ) -> Vec<FunctionId> {
        let mut ordered: Vec<FunctionId> = self.reached(callees, expr).into_iter().collect();
        ordered.sort_by_key(|fid| fid.0);
        ordered
    }
}

/// What a handle-valued expression is made of: what its launches stand for,
/// and locals whose handles it copies.
struct Sources<O> {
    launches: HashSet<O>,
    locals: HashSet<LocalId>,
}

impl<O> Default for Sources<O> {
    fn default() -> Self {
        Self {
            launches: HashSet::new(),
            locals: HashSet::new(),
        }
    }
}

/// Collect what `expr` is made of. Enumerated rather than `_`, so a new
/// shape that can yield a handle has to say whether it mints one.
fn collect<L: LaunchOrigins>(launches: &L, expr: &HirExpr, out: &mut Sources<L::Origin>) {
    match &expr.kind {
        HirExprKind::Spawn(s) => launches.of_spawn(s, &mut out.launches),
        HirExprKind::Call(c) => {
            if expr.ty.is_future_handle() {
                launches.of_future_call(expr, c, &mut out.launches);
            }
        }
        HirExprKind::JoinCreate(j) => collect(launches, &j.futures, out),
        HirExprKind::Local(id) => {
            out.locals.insert(*id);
        }
        HirExprKind::Index(i) => collect(launches, &i.receiver, out),
        HirExprKind::TupleAccess { base, .. } => collect(launches, base, out),
        HirExprKind::ArrayInit(elements)
        | HirExprKind::HeapArrayInit { elements, .. }
        | HirExprKind::TupleInit(elements) => {
            for e in elements {
                collect(launches, e, out);
            }
        }
        HirExprKind::Ternary(c) => {
            collect(launches, &c.then_expr, out);
            collect(launches, &c.else_expr, out);
        }
        HirExprKind::Match(m) => {
            for arm in &m.arms {
                collect(launches, &arm.body, out);
            }
        }
        HirExprKind::Block(b) => {
            if let Some(result) = &b.result {
                collect(launches, result, out);
            }
        }
        // A handle this frame did not mint, or no handle at all.
        HirExprKind::Prefetch(_)
        | HirExprKind::Await(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::Error => {}
    }
}

/// Records every write into a local of the walked function, as the
/// [`Sources`] the written value is made of.
struct LocalWrites<'a, L: LaunchOrigins> {
    launches: &'a L,
    writes: Vec<(LocalId, Sources<L::Origin>)>,
}

impl<L: LaunchOrigins> LocalWrites<'_, L> {
    fn record(&mut self, local: LocalId, value: &HirExpr) {
        if !carries_handle(&value.ty) {
            return;
        }
        let mut sources = Sources::default();
        collect(self.launches, value, &mut sources);
        self.writes.push((local, sources));
    }
}

impl<L: LaunchOrigins> HirVisit for LocalWrites<'_, L> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(v) = &stmt.kind {
            if let Some(init) = &v.init {
                self.record(v.local, init);
            }
        }
        // An element bound by `for … of` holds one of the iterable's handles.
        if let HirStmtKind::ForOf(fo) = &stmt.kind {
            if let HirForPattern::Identifier(id) = &fo.pattern {
                self.record(*id, &fo.iterable);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(a) = &expr.kind {
            if let Some(local) = a.target.local_root() {
                self.record(local, &a.value);
            }
        }
        walk_hir_expr(self, expr);
    }
}
