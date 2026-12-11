//! What "an arena value" means for this question, and the two collections built
//! from that answer — the arena-origin locals of a body, and the locals that
//! body declares.
//!
//! Role: answer arena-ness by **origin**, never by the `ArenaRef` type, and
//! seed the escape checker with a body's declarations. Which allocations are
//! arena storage depends on when the body is read ([`ArenaStorage`]): after
//! `escape_promote` and `alloc_routing`, the stamped tiers say it; before them,
//! every allocation the two passes may still send there counts.
//!
//! The origin locals are a least fixpoint over the body's bindings: a binding
//! whose value is an arena allocation seeds its local, and a binding whose value
//! forwards another local is an edge from that local to it. The kernel's
//! reachability engine solves it, so the body is read once whatever the
//! reassignment chains are.
//!
//! Entry invariant: the body is a loop body of a non-native function.
//! Exit invariant: [`any_origin`] enumerates every `HirExprKind` — the
//! default runs the *unsafe* way, so a new variant must break this match.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow::propagate;

/// Which allocations count as arena storage when a body is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArenaStorage {
    /// The tiers `escape_promote` and `alloc_routing` stamped: what the body
    /// bumps ([`HirExpr::allocates_in_arena`]).
    Placed,
    /// Every allocation those two passes may still place in the arena
    /// ([`HirExpr::may_be_placed_in_arena`]) — the reading a pass that runs
    /// ahead of them takes. It holds every [`Self::Placed`] allocation, so a
    /// body that keeps these to itself keeps the placed ones to itself too.
    Placeable,
}

impl ArenaStorage {
    /// `true` when `expr` is an allocation this reading counts as arena storage.
    pub(super) fn holds(self, expr: &HirExpr) -> bool {
        match self {
            ArenaStorage::Placed => expr.allocates_in_arena(),
            ArenaStorage::Placeable => expr.may_be_placed_in_arena(),
        }
    }
}

/// One place a value may come from.
#[derive(Debug, Clone, Copy)]
enum Origin {
    /// The value is arena storage itself: an allocation the reading counts, or
    /// a value typed `ArenaRef`.
    Allocation,
    /// The value is, or projects, what this local holds.
    Local(LocalId),
}

/// The locals of one body whose value may name arena storage, under one reading.
pub(super) struct ArenaOrigins {
    storage: ArenaStorage,
    locals: HashSet<LocalId>,
}

impl ArenaOrigins {
    /// Read `body` once and solve which of its locals hold arena storage.
    ///
    /// A local is arena when a binding of it — its declaration's init, or a value
    /// assigned to it — is arena storage or forwards an arena local, or when its
    /// declared type is the explicit `HirType::ArenaRef`. A reassignment
    /// (`q = p`) made after a statement that read `q` still counts: a local
    /// missed here is a channel the checker cannot see.
    pub(super) fn of(body: &HirBlock, storage: ArenaStorage) -> Self {
        let mut flows = BindingFlows {
            storage,
            seeds: Vec::new(),
            successors: HashMap::new(),
        };
        walk_hir_block(&mut flows, body);
        let successors = &flows.successors;
        let reached = propagate(flows.seeds.iter().map(|local| local.0), move |from| {
            successors.get(&from).into_iter().flatten().copied()
        });
        Self {
            storage,
            locals: reached.into_iter().map(LocalId::new).collect(),
        }
    }

    /// The origins of a hand-picked set of locals, under the placed tiers.
    #[cfg(test)]
    pub(super) fn holding(locals: HashSet<LocalId>) -> Self {
        Self {
            storage: ArenaStorage::Placed,
            locals,
        }
    }

    /// `true` when `expr`'s value may name arena storage, peeling the alias
    /// chain back to an allocation or an arena local.
    ///
    /// A number, a `bool` or a `char` answers `false` whatever it was read from:
    /// `p.n` copies a value out of an arena object and names none of its storage.
    /// A cast that turns an arena pointer into a number is caught by the checker,
    /// which asks about the cast's operand.
    pub(super) fn names_arena_storage(&self, expr: &HirExpr) -> bool {
        any_origin(expr, self.storage, &mut |origin| match origin {
            Origin::Allocation => true,
            Origin::Local(id) => self.locals.contains(&id),
        })
    }

    /// `true` when no local of the body holds arena storage.
    pub(super) fn is_empty(&self) -> bool {
        self.locals.is_empty()
    }

    /// The reading these origins were solved under.
    pub(super) fn storage(&self) -> ArenaStorage {
        self.storage
    }
}

/// The body's bindings as the fixpoint's graph: the locals bound to arena
/// storage, and for each local the locals a binding forwards it into.
struct BindingFlows {
    storage: ArenaStorage,
    seeds: Vec<LocalId>,
    successors: HashMap<u32, Vec<u32>>,
}

impl BindingFlows {
    fn bind(&mut self, target: LocalId, value: &HirExpr) {
        let (seeds, successors) = (&mut self.seeds, &mut self.successors);
        any_origin(value, self.storage, &mut |origin| {
            match origin {
                Origin::Allocation => seeds.push(target),
                Origin::Local(source) => successors.entry(source.0).or_default().push(target.0),
            }
            false
        });
    }
}

impl HirVisit for BindingFlows {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if matches!(decl.ty, HirType::ArenaRef(..)) {
                self.seeds.push(decl.local);
            }
            if let Some(init) = &decl.init {
                self.bind(decl.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    /// A local an arena value is assigned to holds arena storage from then on:
    /// `var q : T | null = null; q = p; sink(q);` passes `p` as surely as
    /// `sink(p)` does.
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(target) = &assign.target {
                self.bind(*target, &assign.value);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// `true` when `found` holds for some origin of `expr`'s value, asked in order
/// and stopping at the first that does.
///
/// A conditional whose value is one of its branches (`cond ? a : b`, a `match`
/// arm value, `a ?? b`) has every branch's origins — the same branch
/// classification the escape passes ride via `for_each_branch`. Without it an
/// arena value materialised as a ternary branch then assigned to an outer local
/// would slip the `Assign` gate.
fn any_origin(
    expr: &HirExpr,
    storage: ArenaStorage,
    found: &mut impl FnMut(Origin) -> bool,
) -> bool {
    if expr.ty.is_value_primitive() {
        return false;
    }
    if matches!(expr.ty, HirType::ArenaRef(..)) {
        return found(Origin::Allocation);
    }
    if let Some(cf) = expr.as_control_flow() {
        let mut in_a_branch = false;
        cf.for_each_branch(|branch| {
            in_a_branch = in_a_branch || any_origin(branch, storage, &mut *found);
        });
        if in_a_branch {
            return true;
        }
    }
    // Enumerated (not `_`) because the default runs the unsafe way: a
    // propagating variant read as originless lets an arena ref reach an outer
    // binding unseen and dangle after the reset — a use-after-free.
    match &expr.kind {
        // Addresses arena storage at most; it allocates none, so it is not
        // the arena-producing shape this asks about.
        HirExprKind::Prefetch(_) => false,
        HirExprKind::ArenaAlloc(_) | HirExprKind::NewArray(_) | HirExprKind::HeapAlloc(_) => {
            storage.holds(expr) && found(Origin::Allocation)
        }
        HirExprKind::Local(id) => found(Origin::Local(*id)),
        // Value-forwarding shapes: the result IS the operand's value (or a
        // projection of the place it names), so the origins pass through.
        HirExprKind::Cast(c) => any_origin(&c.expr, storage, found),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
            any_origin(&f.receiver, storage, found)
        }
        HirExprKind::Index(i) => any_origin(&i.receiver, storage, found),
        HirExprKind::TupleAccess { base, .. } => any_origin(base, storage, found),
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => any_origin(inner, storage, found),
        // An assignment / refcount node evaluates to the value it moved, so a
        // `(x = arenaref)` or a `RefcountInc(arenaref)` in value position
        // forwards the arena ref just as a cast does.
        HirExprKind::Assign(a) => any_origin(&a.value, storage, found),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            any_origin(inner, storage, found)
        }
        // Everything else answers off `expr.ty` above: a call / allocation returning an
        // arena ref is typed `ArenaRef`; a literal, a read, an operator, an aggregate or a
        // closure value is no channel out of a body-local arena allocation. The branching
        // shapes are answered by the `as_control_flow` scan above.
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::SelfExpr
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::Call(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Error => false,
    }
}

/// Every local declared anywhere in `block`, at any nesting the collector
/// descends into — the pre-pass that lets an assignment to a body-declared
/// local read as "safe to hand an arena ref to".
pub(super) fn collect_body_locals(block: &HirBlock, out: &mut HashSet<LocalId>) {
    for stmt in &block.stmts {
        collect_block_decls(stmt, out);
    }
}

fn collect_block_decls(stmt: &HirStmt, out: &mut HashSet<LocalId>) {
    match &stmt.kind {
        HirStmtKind::VariableDecl(decl) => {
            out.insert(decl.local);
        }
        HirStmtKind::Block(b) => collect_body_locals(b, out),
        HirStmtKind::If(i) => {
            collect_body_locals(&i.then_block, out);
            if let Some(b) = i.else_block() {
                collect_body_locals(b, out);
            }
            if let Some(else_if) = i.else_if() {
                collect_block_decls(else_if, out);
            }
        }
        HirStmtKind::TryCatch(tc) => {
            collect_body_locals(&tc.try_block, out);
            for c in &tc.catches {
                collect_body_locals(&c.body, out);
            }
            if let Some(fb) = &tc.finally_block {
                collect_body_locals(fb, out);
            }
        }
        HirStmtKind::Synchronized(s) => collect_body_locals(&s.body, out),
        // No current-scope local declared here, or a sub-tree this collector must not
        // descend: a nested loop body's locals are inner-scoped, so including them as an
        // outer-body assignment lvalue would mark an escaping write safe (a UAF). Enumerated
        // (no `_`) so a new local-declaring `HirStmtKind` forces a collect-or-skip decision.
        HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::CancelFutureHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropTraitObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}
