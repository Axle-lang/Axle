//! Per-loop arena scope analysis — detect loop bodies whose arena
//! allocations are provably confined to one iteration and stamp
//! `meta.arena_per_iteration = true` on the loop payload. Codegen reads
//! the flag and wraps the body between `axle_arena_mark` and
//! `axle_arena_reset_to_mark` so the per-thread arena's peak
//! footprint stays bounded by one iteration's allocations.
//!
//! # Conservative qualification rule
//!
//! A loop body qualifies when **all** of the following hold :
//!
//! 1. The body contains at least one `ArenaAlloc` (otherwise the
//!    flag is meaningless and the codegen wrap would be wasted IR).
//! 2. The body contains no `Return` and no `Throw`. Either exits
//!    the function carrying live arena state — the reset must wait
//!    for `axle_arena_reset` at function exit, not happen per-iter.
//! 3. No **arena value** is :
//!    - the rhs of an assignment whose lvalue is a local declared
//!      OUTSIDE the body (would smuggle the ref past the reset),
//!    - the returned/thrown value (covered by 2),
//!    - passed as a function call argument (callee might keep it),
//!    - embedded in an aggregate / behind `&` / laundered through a cast.
//!
//!    An "arena value" is detected by **origin**, not by the `ArenaRef`
//!    type: auto-promotion (`escape::arena::promote`) rewrites
//!    `HeapAlloc`→`ArenaAlloc` but keeps the original `.ty = HeapOwned<T>`
//!    annotation, so a type-only test is blind to every auto-promoted
//!    arena value — the dominant case. A value is arena when it flows from
//!    an `ArenaAlloc` node (directly or through a `Cast` / `Local` /
//!    `Field` / `Index` / `Deref` / `AddrOf` chain), or carries the
//!    explicit `HirType::ArenaRef` type.
//!
//! Bodies that fail the rule keep `meta.arena_per_iteration = false`: the
//! function-exit rewind still bounds total RSS, just not per-iteration.
//!
//! Every loop form is stamped by the same rule — `while`, `do-while`,
//! `for`, and `for-of` over a `Range`. The last lowers outside
//! `HirLoopBuilder` (`loops::range::for_of_range` builds its own
//! induction phi) but honours the flag identically.
//!
//! The rule is intentionally conservative: skipping a legitimate
//! per-iter candidate costs one iteration's worth of arena footprint,
//! whereas mis-firing on an escaping ref is a use-after-free.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirElse, HirExpr, HirExprKind, HirForPattern, HirProgram, HirStmt, HirStmtKind,
    HirType, LocalId,
};

mod checker;
use checker::Checker;

/// Walk every function body and set `meta.arena_per_iteration` on
/// each qualifying loop variant. Idempotent — running the pass twice
/// yields the same flags.
pub(crate) fn compute(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        if f.is_native {
            continue;
        }
        let outer_locals: HashSet<LocalId> = HashSet::new();
        annotate_block(&mut f.body, &outer_locals);
    }
}

fn annotate_block(block: &mut HirBlock, outer_locals: &HashSet<LocalId>) {
    let mut visible = outer_locals.clone();
    for stmt in block.stmts.iter_mut() {
        annotate_stmt(stmt, &mut visible);
    }
}

fn annotate_stmt(stmt: &mut HirStmt, visible: &mut HashSet<LocalId>) {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(decl) => {
            visible.insert(decl.local);
        }
        HirStmtKind::While(w) => {
            stamp_scope(&mut w.meta, &w.body, visible);
            annotate_block(&mut w.body, visible);
        }
        HirStmtKind::DoWhile(dw) => {
            stamp_scope(&mut dw.meta, &dw.body, visible);
            annotate_block(&mut dw.body, visible);
        }
        HirStmtKind::ForLoop(fl) => {
            // The `for` init statement shares scope with the body
            // (see `stmt::loops::for_loop`). Locals declared in
            // init are outer to the body, so seed them before the
            // qualification check.
            let mut body_outer = visible.clone();
            if let Some(init) = &fl.init {
                collect_decl_locals_in_stmt(init, &mut body_outer);
            }
            stamp_scope(&mut fl.meta, &fl.body, &body_outer);
            annotate_block(&mut fl.body, &body_outer);
        }
        HirStmtKind::ForOf(fo) => {
            // The induction binding is bound once per iteration outside
            // the body, so it is outer to it — same treatment as a
            // `for` loop's init declarations.
            let mut body_outer = visible.clone();
            collect_for_pattern_locals(&fo.pattern, &mut body_outer);
            stamp_scope(&mut fo.meta, &fo.body, &body_outer);
            annotate_block(&mut fo.body, &body_outer);
        }
        HirStmtKind::If(i) => {
            annotate_block(&mut i.then_block, visible);
            match &mut i.else_arm {
                Some(HirElse::Block(b)) => annotate_block(b, visible),
                Some(HirElse::ElseIf(else_if)) => annotate_stmt(else_if, visible),
                None => {}
            }
        }
        HirStmtKind::Block(b) => annotate_block(b, visible),
        HirStmtKind::TryCatch(tc) => {
            annotate_block(&mut tc.try_block, visible);
            for c in tc.catches.iter_mut() {
                annotate_block(&mut c.body, visible);
            }
            if let Some(fb) = tc.finally_block.as_mut() {
                annotate_block(fb, visible);
            }
        }
        HirStmtKind::Synchronized(s) => annotate_block(&mut s.body, visible),
        // No loop payload to stamp here, or a sub-tree this pass does
        // not descend into. Enumerated explicitly (no wildcard) so a
        // new loop-bearing `HirStmtKind` forces a decision here.
        HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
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

fn collect_decl_locals_in_stmt(stmt: &HirStmt, out: &mut HashSet<LocalId>) {
    if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
        out.insert(decl.local);
    }
}

/// The bindings a `for-of` pattern introduces. They live outside the
/// body's scope — rebound per iteration, never assigned by it.
fn collect_for_pattern_locals(pattern: &HirForPattern, out: &mut HashSet<LocalId>) {
    match pattern {
        HirForPattern::Identifier(id) => {
            out.insert(*id);
        }
        HirForPattern::Destructure(ids) => out.extend(ids.iter().copied()),
    }
}

/// Stamp both halves of a loop's arena scope, from one look at one body.
///
/// `arena_per_iteration` says the body's arena allocations are confined to the
/// iteration, so codegen may rewind at every exit edge.
/// `arena_finalizers_per_iteration` says that rewind has teardowns to run
/// first — and it is **implied by** the other, never independent: a body that
/// is not per-iteration scoped rewinds with its function, whose own watermark
/// pair covers it. Stamping the pair here, rather than letting two passes each
/// answer half, is what keeps a rewind from recycling storage whose destructor
/// has not run.
fn stamp_scope(meta: &mut axle_hir::HirLoopMeta, body: &HirBlock, outer: &HashSet<LocalId>) {
    meta.arena_per_iteration = body_qualifies(body, outer);
    meta.arena_finalizers_per_iteration =
        meta.arena_per_iteration && axle_hir::block_registers_arena_finalizer(body);
}

fn body_qualifies(body: &HirBlock, outer_locals: &HashSet<LocalId>) -> bool {
    // Detect arena values by ORIGIN, not by the `ArenaRef` type: auto-
    // promotion keeps the `.ty = HeapOwned<T>` annotation on a promoted
    // alloc (`escape::arena::promote`), so a type-only gate would miss
    // every auto-promoted value — the exact class of use-after-free this
    // pass exists to prevent (a per-iteration `reset_to_mark` freeing a
    // value smuggled to the next iteration through an outer-in-frame local).
    let arena_locals = collect_arena_origin_locals(body);
    let mut checker = Checker {
        outer_locals,
        body_locals: HashSet::new(),
        arena_locals: &arena_locals,
        has_arena_alloc: false,
        escapes: false,
    };
    // Pre-pass : every local declared inside the body is "safe to
    // assign an arena ref to" without escaping the iteration.
    collect_body_locals(body, &mut checker.body_locals);
    walk_hir_block(&mut checker, body);
    checker.has_arena_alloc && !checker.escapes
}

/// Locals whose value flows from an `ArenaAlloc` node — the origin-based
/// notion of "arena value" the escape gates key on. A local is arena when
/// its declaration init resolves (through a `Cast` / `Local` / `Field` /
/// `Index` / `Deref` / `AddrOf` chain) to an `ArenaAlloc`, or when its
/// declared type is the explicit `HirType::ArenaRef`. Built in declaration
/// order (pre-order walk) so a later init reading an earlier arena local is
/// recognised.
fn collect_arena_origin_locals(body: &HirBlock) -> HashSet<LocalId> {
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
    // A conditional whose value is one of its branches (`cond ? a : b`, a
    // `match` / `match-type` arm value, `a ?? b`) is arena when ANY branch
    // is — the same branch classification the stack/frame escape passes ride
    // via `for_each_branch` (`escape::collector`, `escape::arena::escape`).
    // Without it an arena value materialised as a ternary branch and then
    // assigned to an outer local would slip the `Assign` gate.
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
    // Enumerated (not `_`) for the same reason `checker.rs` enumerates: the
    // default runs the *unsafe* way. A propagating variant that reads as
    // non-arena lets an arena ref reach an outer binding unseen, the loop is
    // still stamped `arena_per_iteration`, the region is reset at the top of
    // the next iteration, and the surviving ref dangles — a use-after-free,
    // not a lost optimisation. A new `HirExprKind` must break this match.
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
        // Everything else answers off `expr.ty` alone, tested above: a call or
        // an allocation returning an arena ref is typed `ArenaRef`; a literal,
        // a parameter / `self` / global read, an operator, an aggregate
        // *construction* (whose arena-typed children are what `checker.rs`
        // rejects), a share/weak transform and a closure value are none of
        // them a channel out of a body-local arena allocation. The branching
        // shapes (`Ternary` / `Match` / `MatchType` / `NullCoalesce` /
        // `Block`) are answered by the `as_control_flow` branch scan above,
        // which is why they read `false` here.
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
        | HirExprKind::TaskIsAlive(_)
        | HirExprKind::FutureIsDone(_)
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

fn collect_body_locals(block: &HirBlock, out: &mut HashSet<LocalId>) {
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
        // No current-scope local declared here (or a sub-tree this collector
        // must NOT descend). Locals declared inside a nested loop's body are
        // inner-scoped — they cannot legitimately be the lvalue of an
        // assignment in the outer body. Including them in the outer's
        // `body_locals` set would over-approximate "safe to assign an arena
        // ref to", marking an escaping write safe — a use-after-free; so the
        // loop bodies are deliberately not descended. Enumerated (no `_`,
        // mirroring `annotate_stmt`) so a NEW local-declaring `HirStmtKind`
        // forces a collect-or-skip decision here instead of being silently
        // under-collected.
        HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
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

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArenaId, FunctionId, HirAllocStrategy, HirArenaAllocation, HirBlock, HirExpr,
        HirExprKind, HirFunction, HirNodeId, HirStmt, HirStmtKind, HirType, HirVariableDecl,
        HirWhileStmt, LocalId, TypeId,
    };

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn mk_expr(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    fn mk_arena_alloc() -> HirExpr {
        mk_expr(
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: TypeId::new(0),
                args: vec![],
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
            }),
            HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
        )
    }

    fn make_fn(body: HirBlock) -> HirFunction {
        HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        }
    }

    /// Reading an element out of a tuple whose base is an arena local still
    /// yields an arena value; classifying it as non-arena lets the ref slip
    /// the `Assign` gate and outlive the per-iteration reset.
    #[test]
    fn test_expr_is_arena_tuple_access_of_an_arena_base_is_arena() {
        let mut arena_locals = HashSet::new();
        arena_locals.insert(LocalId::new(3));
        let base = mk_expr(HirExprKind::Local(LocalId::new(3)), HirType::Unit);
        let access = mk_expr(
            HirExprKind::TupleAccess {
                base: Box::new(base),
                index: 0,
            },
            HirType::Unit,
        );
        assert!(expr_is_arena(&access, &arena_locals));
    }

    /// The same shape over a binding that is not arena-backed answers `false`
    /// — the classifier keys on the origin set, not on the node spelling.
    #[test]
    fn test_expr_is_arena_tuple_access_of_a_plain_base_is_not_arena() {
        let base = mk_expr(HirExprKind::Local(LocalId::new(3)), HirType::Unit);
        let access = mk_expr(
            HirExprKind::TupleAccess {
                base: Box::new(base),
                index: 0,
            },
            HirType::Unit,
        );
        assert!(!expr_is_arena(&access, &HashSet::new()));
    }

    #[test]
    fn empty_loop_body_does_not_qualify() {
        let inner_body = HirBlock::new(vec![], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let body = HirBlock::new(vec![while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        // No arena alloc inside → flag stays false.
        let kind = &prog.functions[0].body.stmts[0].kind;
        let HirStmtKind::While(w) = kind else {
            panic!("expected While")
        };
        assert!(!w.meta.arena_per_iteration);
    }

    #[test]
    fn arena_alloc_bound_to_body_local_qualifies() {
        // `while (cond) { let p = arena T(); }` — `p` is declared
        // inside the body, no escape, qualifies.
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "p".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: Some(mk_arena_alloc()),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let inner_body = HirBlock::new(vec![decl], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let body = HirBlock::new(vec![while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
            panic!("expected While")
        };
        assert!(w.meta.arena_per_iteration);
    }

    /// Build `for i of <range> { <stmts> }` with the induction bound to
    /// `LocalId(9)`. The iterable expression's exact shape is irrelevant
    /// to this pass — only the body and the pattern are read.
    fn mk_for_of(stmts: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForOf(axle_hir::HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(9)),
                iterable: mk_expr(
                    HirExprKind::IntLiteral(0),
                    HirType::Range(Box::new(HirType::I64)),
                ),
                body: HirBlock::new(stmts, sp()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// `for-of` lowers outside `HirLoopBuilder`, through its own range
    /// engine, but honours the same per-iteration arena scope — so the
    /// same qualification rule must stamp it.
    #[test]
    fn test_for_of_arena_alloc_bound_to_body_local_qualifies() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "p".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: Some(mk_arena_alloc()),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![mk_for_of(vec![decl])], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::ForOf(fo) = &prog.functions[0].body.stmts[0].kind else {
            panic!("expected ForOf")
        };
        assert!(fo.meta.arena_per_iteration);
    }

    /// The escape rule is what keeps the per-iteration rewind from
    /// freeing a value the next iteration (or the code after the loop)
    /// still reads. Assigning the arena alloc to a local declared
    /// OUTSIDE the body must disqualify the loop.
    #[test]
    fn test_for_of_arena_alloc_assigned_to_outer_local_disqualifies() {
        let outer_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "last".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let smuggle = HirStmt::new(
            HirStmtKind::Expression(mk_expr(
                HirExprKind::Assign(axle_hir::HirAssignExpr {
                    target: axle_hir::HirLValue::Local(LocalId::new(0)),
                    value: Box::new(mk_arena_alloc()),
                }),
                HirType::Unit,
            )),
            sp(),
        );
        let body = HirBlock::new(vec![outer_decl, mk_for_of(vec![smuggle])], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::ForOf(fo) = &prog.functions[0].body.stmts[1].kind else {
            panic!("expected ForOf")
        };
        assert!(
            !fo.meta.arena_per_iteration,
            "an arena value smuggled to an outer local outlives the iteration"
        );
    }

    #[test]
    fn nested_loop_with_arena_alloc_disqualifies_outer() {
        // Outer body contains a nested while whose own body holds
        // an `ArenaAlloc`. The outer cannot prove the nested loop
        // won't end up `meta.arena_per_iteration = true` ; if it does,
        // any outer-body local that stored an inner-arena ref
        // would dangle inside the outer iteration. The conservative
        // rule rejects the outer.
        let inner_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "q".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: Some(mk_arena_alloc()),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let inner_body = HirBlock::new(vec![inner_decl], sp());
        let inner_while = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let outer_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "p".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: Some(mk_arena_alloc()),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let outer_body = HirBlock::new(vec![outer_decl, inner_while], sp());
        let outer_while = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: outer_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let body = HirBlock::new(vec![outer_while], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
            panic!("expected While")
        };
        assert!(
            !w.meta.arena_per_iteration,
            "outer must not qualify when a nested loop body carries ArenaAlloc"
        );
    }

    #[test]
    fn arena_ref_embedded_in_struct_assigned_to_outer_disqualifies() {
        // `let outer; while (cond) { outer = Wrapper { f: arena T() }; }`
        // — the arena ref is smuggled into `outer` (declared outside
        // the loop) inside a struct literal whose own type is `User`,
        // not `ArenaRef`. Mis-firing the per-iteration reset here would
        // leave `outer.f` dangling after the loop. The container guard
        // must reject the loop.
        use axle_hir::{HirAssignExpr, HirFieldInit, HirLValue, HirStructInit};
        let struct_init = mk_expr(
            HirExprKind::StructInit(HirStructInit {
                ty: TypeId::new(1),
                fields: vec![HirFieldInit {
                    index: 0,
                    value: mk_arena_alloc(),
                    span: sp(),
                }],
                name_span: sp(),
            }),
            HirType::User(TypeId::new(1)),
        );
        let assign = HirStmt::new(
            HirStmtKind::Expression(mk_expr(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(struct_init),
                }),
                HirType::Unit,
            )),
            sp(),
        );
        let inner_body = HirBlock::new(vec![assign], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        // `outer` (LocalId 0) is declared BEFORE the loop, so it is an
        // outer local from the loop body's vantage point.
        let outer_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "outer".into(),
                ty: HirType::User(TypeId::new(1)),
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![outer_decl, while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
            panic!("expected While")
        };
        assert!(
            !w.meta.arena_per_iteration,
            "loop must not qualify when an arena ref is smuggled out via a struct literal"
        );
    }

    #[test]
    fn arena_ref_embedded_in_enum_payload_assigned_to_outer_disqualifies() {
        // `let outer; while (cond) { outer = Some(arena T()); }` — the arena
        // ref is smuggled into `outer` inside an enum payload whose own type
        // is the enum, not `ArenaRef`. Without the `EnumCtor` container guard
        // the `Assign` gate sees the enum type, the loop is arena-promoted,
        // and `outer`'s payload dangles after `axle_arena_reset_to_mark` — a
        // use-after-free. The container guard must reject the loop.
        use axle_hir::{HirAssignExpr, HirLValue};
        let enum_ctor = mk_expr(
            HirExprKind::EnumCtor {
                enum_ty: TypeId::new(1),
                variant_index: 0,
                discriminant: 0,
                payload: vec![mk_arena_alloc()],
            },
            HirType::User(TypeId::new(1)),
        );
        let assign = HirStmt::new(
            HirStmtKind::Expression(mk_expr(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(enum_ctor),
                }),
                HirType::Unit,
            )),
            sp(),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: HirBlock::new(vec![assign], sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let outer_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "outer".into(),
                ty: HirType::User(TypeId::new(1)),
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![outer_decl, while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
            panic!("expected While")
        };
        assert!(
            !w.meta.arena_per_iteration,
            "loop must not qualify when an arena ref is smuggled out via an enum payload"
        );
    }

    #[test]
    fn return_in_body_disqualifies() {
        // `while (cond) { let p = arena T(); return }` — the
        // return escapes the function carrying live arena state.
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "p".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: Some(mk_arena_alloc()),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let ret = HirStmt::new(HirStmtKind::Return(None), sp());
        let inner_body = HirBlock::new(vec![decl, ret], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let body = HirBlock::new(vec![while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
            panic!("expected While")
        };
        assert!(!w.meta.arena_per_iteration);
    }

    #[test]
    fn auto_promoted_arena_smuggled_to_outer_local_disqualifies() {
        // `let prev; while (cond) { let cur = <ArenaAlloc typed HeapOwned>;
        //  prev = cur; }` — the alloc is AUTO-promoted, so its `kind` is
        // `ArenaAlloc` but its `.ty` stays `HeapOwned<T>` (never `ArenaRef`).
        // `prev` is an outer local, so `cur` is smuggled past the
        // per-iteration reset. A type-only escape gate would miss it and
        // mis-qualify the loop → the freed `cur` is read next iteration
        // (use-after-free). The origin-based gate must reject the loop.
        use axle_hir::{HirAssignExpr, HirLValue};
        let heap_ty = HirType::HeapOwned(Box::new(HirType::Unit));
        let auto_alloc = mk_expr(
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: TypeId::new(0),
                args: vec![],
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
            }),
            heap_ty.clone(),
        );
        let cur_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "cur".into(),
                ty: heap_ty.clone(),
                init: Some(auto_alloc),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let assign = HirStmt::new(
            HirStmtKind::Expression(mk_expr(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(mk_expr(
                        HirExprKind::Local(LocalId::new(1)),
                        heap_ty.clone(),
                    )),
                }),
                HirType::Unit,
            )),
            sp(),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: HirBlock::new(vec![cur_decl, assign], sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        // `prev` (LocalId 0) is declared BEFORE the loop → an outer local.
        let prev_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "prev".into(),
                ty: heap_ty,
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![prev_decl, while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
            panic!("expected While")
        };
        assert!(
            !w.meta.arena_per_iteration,
            "an auto-promoted (HeapOwned-typed) arena alloc smuggled to an \
             outer local must disqualify the per-iteration reset (else UAF)"
        );
    }

    /// `while (cond) { let p = arena T(); sink(p); }` — an arena value
    /// passed as a call argument disqualifies: the callee might retain
    /// the pointer past the per-iteration `axle_arena_reset_to_mark`.
    /// Exercises `Checker::visit_expr`'s `HirExprKind::Call` arm.
    #[test]
    fn test_arena_alloc_passed_as_call_arg_disqualifies() {
        use axle_hir::{HirCallExpr, HirCallTarget};
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "p".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: Some(mk_arena_alloc()),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let call = HirStmt::new(
            HirStmtKind::Expression(mk_expr(
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(FunctionId::new(0)),
                    args: vec![mk_expr(
                        HirExprKind::Local(LocalId::new(0)),
                        HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                    )],
                    callee_span: sp(),
                    effect: Default::default(),
                }),
                HirType::Unit,
            )),
            sp(),
        );
        let inner_body = HirBlock::new(vec![decl, call], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let body = HirBlock::new(vec![while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
            panic!("expected While")
        };
        assert!(
            !w.meta.arena_per_iteration,
            "an arena value passed as a call argument must disqualify the loop"
        );
    }

    /// `while (cond) { let p = arena T(); throw Err; }` — a `throw` in the
    /// body escapes the function carrying live arena state, exactly like
    /// `return` — must disqualify. Exercises the `HirStmtKind::Throw` arm
    /// of `Checker::visit_stmt`.
    #[test]
    fn test_throw_in_body_disqualifies() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "p".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: Some(mk_arena_alloc()),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let throw = HirStmt::new(
            HirStmtKind::Throw(axle_hir::HirThrowStmt {
                value: mk_expr(HirExprKind::NullLiteral, HirType::Unit),
                thrown_class: None,
                value_owned: false,
            }),
            sp(),
        );
        let inner_body = HirBlock::new(vec![decl, throw], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let body = HirBlock::new(vec![while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
            panic!("expected While")
        };
        assert!(
            !w.meta.arena_per_iteration,
            "a throw in the body must disqualify"
        );
    }

    /// `while (cond) { let p = arena T(); outer.f = p; }` where `outer` is
    /// declared OUTSIDE the loop — an assignment through a `Field` lvalue
    /// (not a bare `Local`) is never provably safe (`safe_target` only
    /// matches `HirLValue::Local`), so it must disqualify even though the
    /// receiver object itself is a body-local's field on an outer value.
    /// Exercises the `_ => false` arm of `Checker`'s `safe_target` match.
    #[test]
    fn test_arena_alloc_assigned_through_field_lvalue_disqualifies() {
        use axle_hir::{HirAssignExpr, HirLValue};
        let outer_ty = HirType::User(TypeId::new(1));
        let outer_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "outer".into(),
                ty: outer_ty.clone(),
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let p_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "p".into(),
                ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                init: Some(mk_arena_alloc()),
                mutability: Mutability::Const,
            }),
            sp(),
        );
        let field_assign = HirStmt::new(
            HirStmtKind::Expression(mk_expr(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Field {
                        receiver: Box::new(mk_expr(HirExprKind::Local(LocalId::new(0)), outer_ty)),
                        index: 0,
                        origin: TypeId::new(1),
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(mk_expr(
                        HirExprKind::Local(LocalId::new(1)),
                        HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                    )),
                }),
                HirType::Unit,
            )),
            sp(),
        );
        let inner_body = HirBlock::new(vec![p_decl, field_assign], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let body = HirBlock::new(vec![outer_decl, while_stmt], sp());
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
            panic!("expected While")
        };
        assert!(
            !w.meta.arena_per_iteration,
            "a Field-lvalue write of an arena value is never provably safe"
        );
    }
}
