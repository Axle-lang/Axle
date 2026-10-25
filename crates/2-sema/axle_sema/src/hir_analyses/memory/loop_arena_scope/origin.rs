//! What "an arena value" means for this pass, and the two collections built
//! from that answer — the arena-origin locals of a body, and the locals that
//! body declares.
//!
//! Role: answer arena-ness by **origin**, never by the `ArenaRef` type, and
//! seed the escape checker with a body's declarations.
//!
//! Entry invariant: the body is a loop body of a non-native function.
//! Exit invariant: [`expr_is_arena`] enumerates every `HirExprKind` — the
//! default runs the *unsafe* way, so a new variant must break this match.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, LocalId};

/// Locals whose value flows from an `ArenaAlloc` node — the origin-based
/// notion of "arena value" the escape gates key on. A local is arena when
/// its declaration init resolves (through a `Cast` / `Local` / `Field` /
/// `Index` / `Deref` / `AddrOf` chain) to an `ArenaAlloc`, or when its
/// declared type is the explicit `HirType::ArenaRef`. Built in declaration
/// order (pre-order walk) so a later init reading an earlier arena local is
/// recognised.
pub(super) fn collect_arena_origin_locals(body: &HirBlock) -> HashSet<LocalId> {
    let mut collector = ArenaOriginCollector {
        arena_locals: HashSet::new(),
    };
    walk_hir_block(&mut collector, body);
    collector.arena_locals
}

/// `true` when `expr`'s value originates from an `ArenaAlloc` node (peeling
/// the alias chain) or carries the explicit `HirType::ArenaRef` type.
/// `arena_locals` is the origin set [`collect_arena_origin_locals`] built.
pub(super) fn expr_is_arena(expr: &HirExpr, arena_locals: &HashSet<LocalId>) -> bool {
    if matches!(expr.ty, HirType::ArenaRef(..)) {
        return true;
    }
    // A conditional whose value is one of its branches (`cond ? a : b`, a `match` arm
    // value, `a ?? b`) is arena when ANY branch is — the same branch classification the
    // escape passes ride via `for_each_branch`. Without it an arena value materialised
    // as a ternary branch then assigned to an outer local would slip the `Assign` gate.
    if let Some(cf) = expr.as_control_flow() {
        let mut branch_is_arena = false;
        cf.for_each_branch(|b| {
            if !branch_is_arena && expr_is_arena(b, arena_locals) {
                branch_is_arena = true;
            }
        });
        if branch_is_arena {
            return true;
        }
    }
    // Enumerated (not `_`) because the default runs the unsafe way: a
    // propagating variant read as non-arena lets an arena ref reach an outer
    // binding unseen and dangle after the reset — a use-after-free.
    match &expr.kind {
        // Addresses arena storage at most; it allocates none, so it is not
        // the arena-producing shape this asks about.
        HirExprKind::Prefetch(_) => false,
        HirExprKind::ArenaAlloc(_) => true,
        HirExprKind::Local(id) => arena_locals.contains(id),
        // Value-forwarding shapes: the result IS the operand's value (or a
        // projection of the place it names), so arena-ness passes through.
        HirExprKind::Cast(c) => expr_is_arena(&c.expr, arena_locals),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
            expr_is_arena(&f.receiver, arena_locals)
        }
        HirExprKind::Index(i) => expr_is_arena(&i.receiver, arena_locals),
        HirExprKind::TupleAccess { base, .. } => expr_is_arena(base, arena_locals),
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => {
            expr_is_arena(inner, arena_locals)
        }
        // An assignment / refcount node evaluates to the value it moved, so a
        // `(x = arenaref)` or a `RefcountInc(arenaref)` in value position
        // forwards the arena ref just as a cast does.
        HirExprKind::Assign(a) => expr_is_arena(&a.value, arena_locals),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            expr_is_arena(inner, arena_locals)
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
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::MallocArray(_)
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

struct ArenaOriginCollector {
    arena_locals: HashSet<LocalId>,
}

impl HirVisit for ArenaOriginCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let arena_init = decl
                .init
                .as_ref()
                .is_some_and(|init| expr_is_arena(init, &self.arena_locals));
            if arena_init || matches!(decl.ty, HirType::ArenaRef(..)) {
                self.arena_locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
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

pub(super) fn block_has_arena_alloc(block: &HirBlock) -> bool {
    axle_hir::block_contains_arena_alloc(block)
}
