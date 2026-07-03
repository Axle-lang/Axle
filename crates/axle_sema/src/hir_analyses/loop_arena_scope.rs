//! Per-loop arena scope analysis — detect loop bodies whose arena
//! allocations are provably confined to one iteration and stamp
//! `arena_per_iteration = true` on the loop payload. Codegen reads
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
//! 3. No expression of type `HirType::ArenaRef(_)` is :
//!    - the rhs of an assignment whose lvalue is a local declared
//!      OUTSIDE the body (would smuggle the ref past the reset),
//!    - the returned/thrown value (covered by 2),
//!    - passed as a function call argument (callee might keep it).
//!
//! Bodies that fail the rule keep `arena_per_iteration = false`: the
//! function-exit `axle_arena_reset` still bounds total RSS, just not
//! per-iteration.
//!
//! The rule is intentionally conservative: skipping a legitimate
//! per-iter candidate costs one iteration's worth of arena footprint,
//! whereas mis-firing on an escaping ref is a use-after-free.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType, LocalId,
};
use std::collections::HashSet;

/// Walk every function body and set `arena_per_iteration` on each
/// qualifying loop variant. Idempotent — running the pass twice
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
            w.arena_per_iteration = body_qualifies(&w.body, visible);
            annotate_block(&mut w.body, visible);
        }
        HirStmtKind::DoWhile(dw) => {
            dw.arena_per_iteration = body_qualifies(&dw.body, visible);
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
            fl.arena_per_iteration = body_qualifies(&fl.body, &body_outer);
            annotate_block(&mut fl.body, &body_outer);
        }
        HirStmtKind::ForOf(fo) => {
            // `for-of` over a `Range` lowers through `loops::for_of_range`,
            // which carries no per-iteration arena mark (it builds the
            // induction phi outside `HirLoopBuilder`). Stamping `true`
            // here would promise a per-iteration reset codegen never
            // emits — a sema↔codegen drift (the flag would lie). Keep it
            // `false` until the range lowering wires mark/reset; the
            // function-exit `axle_arena_reset` still bounds total RSS.
            fo.arena_per_iteration = false;
            let body_outer = visible.clone();
            annotate_block(&mut fo.body, &body_outer);
        }
        HirStmtKind::If(i) => {
            annotate_block(&mut i.then_block, visible);
            match &mut i.else_arm {
                Some(axle_hir::HirElse::Block(b)) => annotate_block(b, visible),
                Some(axle_hir::HirElse::ElseIf(else_if)) => annotate_stmt(else_if, visible),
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
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

fn collect_decl_locals_in_stmt(stmt: &HirStmt, out: &mut HashSet<LocalId>) {
    if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
        out.insert(decl.local);
    }
}

fn body_qualifies(body: &HirBlock, outer_locals: &HashSet<LocalId>) -> bool {
    let mut checker = Checker {
        outer_locals,
        body_locals: HashSet::new(),
        has_arena_alloc: false,
        escapes: false,
    };
    // Pre-pass : every local declared inside the body is "safe to
    // assign an arena ref to" without escaping the iteration.
    collect_body_locals(body, &mut checker.body_locals);
    walk_hir_block(&mut checker, body);
    checker.has_arena_alloc && !checker.escapes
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
        // Locals declared inside a nested loop's body are inner-
        // scoped — they cannot legitimately be the lvalue of an
        // assignment in the outer body. Including them in the
        // outer's `body_locals` set would incorrectly mark an
        // outer-body assignment that names an inner-only local
        // (impossible by construction, but the analysis must not
        // depend on that) as "safe".
        _ => {}
    }
}

fn block_has_arena_alloc(block: &HirBlock) -> bool {
    axle_hir::block_contains_arena_alloc(block)
}

struct Checker<'a> {
    outer_locals: &'a HashSet<LocalId>,
    body_locals: HashSet<LocalId>,
    has_arena_alloc: bool,
    escapes: bool,
}

impl<'a> Checker<'a> {
    fn is_arena_typed(&self, ty: &HirType) -> bool {
        matches!(ty, HirType::ArenaRef(..))
    }
}

impl<'a> HirVisit for Checker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.escapes {
            return;
        }
        match &stmt.kind {
            HirStmtKind::Return(_) | HirStmtKind::Throw(_) => {
                self.escapes = true;
                return;
            }
            // A nested loop with its own arena allocations is opaque
            // for the outer's qualification : if the nested loop
            // ends up `arena_per_iteration = true` (independently
            // qualified), it will reset its allocations at each
            // inner iteration. Any outer-body local that stored an
            // inner-arena ref would dangle within the outer
            // iteration. We can't tell from the outer's vantage
            // point whether the inner will qualify, so conservatively
            // reject the outer whenever a nested loop body carries
            // arena allocations.
            HirStmtKind::While(w) if block_has_arena_alloc(&w.body) => {
                self.escapes = true;
                return;
            }
            HirStmtKind::DoWhile(dw) if block_has_arena_alloc(&dw.body) => {
                self.escapes = true;
                return;
            }
            HirStmtKind::ForLoop(fl) if block_has_arena_alloc(&fl.body) => {
                self.escapes = true;
                return;
            }
            HirStmtKind::ForOf(fo) if block_has_arena_alloc(&fo.body) => {
                self.escapes = true;
                return;
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.escapes {
            return;
        }
        if matches!(expr.kind, HirExprKind::ArenaAlloc(_)) {
            self.has_arena_alloc = true;
        }
        match &expr.kind {
            HirExprKind::Call(call) => {
                for arg in &call.args {
                    if self.is_arena_typed(&arg.ty) {
                        self.escapes = true;
                        return;
                    }
                }
            }
            HirExprKind::Assign(a) if self.is_arena_typed(&a.value.ty) => {
                // Writing an arena ref through an lvalue. Safe iff
                // the lvalue resolves to a body-local. Any other
                // shape (field / index / deref / param / outer
                // local) might smuggle the ref past the reset, so
                // conservatively reject.
                let safe_target = match &a.target {
                    HirLValue::Local(id) => {
                        self.body_locals.contains(id) && !self.outer_locals.contains(id)
                    }
                    _ => false,
                };
                if !safe_target {
                    self.escapes = true;
                    return;
                }
            }
            // An arena ref embedded in an aggregate (`{ f: ref }`,
            // `[ref]`, `(ref, …)`, `Variant(ref)`, `[ref; n]`), behind
            // `&ref`, or laundered through a `Cast` can be smuggled past
            // the per-iteration reset: the *containing* value's type is
            // the struct / array / tuple / enum / pointer / cast target,
            // not `ArenaRef`, so the `Assign`-value gate above never
            // sees it. The aggregate may then be returned, stored in
            // an outer-scope binding, or handed to a callee, leaving
            // a dangling pointer into the reset region. Conservatively
            // reject the loop whenever an arena-typed child appears
            // in one of these container positions.
            HirExprKind::StructInit(s)
                if s.fields.iter().any(|fi| self.is_arena_typed(&fi.value.ty)) =>
            {
                self.escapes = true;
                return;
            }
            HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems)
                if elems.iter().any(|e| self.is_arena_typed(&e.ty)) =>
            {
                self.escapes = true;
                return;
            }
            HirExprKind::EnumCtor { payload, .. }
                if payload.iter().any(|e| self.is_arena_typed(&e.ty)) =>
            {
                self.escapes = true;
                return;
            }
            HirExprKind::ArrayRepeat { value, .. } if self.is_arena_typed(&value.ty) => {
                self.escapes = true;
                return;
            }
            HirExprKind::AddrOf(inner) if self.is_arena_typed(&inner.ty) => {
                self.escapes = true;
                return;
            }
            HirExprKind::Cast(c) if self.is_arena_typed(&c.expr.ty) => {
                self.escapes = true;
                return;
            }
            // No arena-ref smuggling at this node. Leaves/reads/operators
            // carry no arena ref out; the guarded container/escape arms above
            // fall through here when their child is NOT arena-typed. The
            // opaque-capture kinds (`Spawn`/`AsyncBlock`/`Lambda`/`CoroCreate`)
            // need no dedicated gate: a lambda is `E0700`-unimplemented, a
            // spawn/async-block capturing an arena ref needs closure capture
            // (also unimplemented), and a spawn/async *call* is a nested
            // `Call` reached by `walk_hir_expr` below — so its arena-typed
            // args hit the `Call` arm. Independently, the upstream
            // arena-promotion pass frame-escapes every spawn/async operand, so
            // an escaping alloc never becomes an `ArenaAlloc` this pass could
            // reset. Enumerated (not `_`) so a NEW `HirExprKind` that can carry
            // an arena ref into an escaping position breaks this match — the
            // compile-time guard against the arena-promotion UAF class (an
            // arena ref smuggled through `EnumCtor` / `ArrayRepeat` / `Cast`).
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::This
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArenaId, HirArenaAllocation, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirStmt, HirStmtKind, HirType, HirVariableDecl, HirWhileStmt, LocalId, TypeId,
    };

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
                strategy: axle_hir::HirAllocStrategy::ArenaBump,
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

    #[test]
    fn empty_loop_body_does_not_qualify() {
        let inner_body = HirBlock::new(vec![], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
                body: inner_body,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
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
        assert!(!w.arena_per_iteration);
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
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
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
        assert!(w.arena_per_iteration);
    }

    #[test]
    fn nested_loop_with_arena_alloc_disqualifies_outer() {
        // Outer body contains a nested while whose own body holds
        // an `ArenaAlloc`. The outer cannot prove the nested loop
        // won't end up `arena_per_iteration = true` ; if it does,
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
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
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
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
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
            !w.arena_per_iteration,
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
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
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
            !w.arena_per_iteration,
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
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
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
            !w.arena_per_iteration,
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
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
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
        assert!(!w.arena_per_iteration);
    }
}
