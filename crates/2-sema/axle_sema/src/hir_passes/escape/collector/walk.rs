//! The escape walk's descent — one arm per HIR variant.
//!
//! Split from the rules in [`super`]: this file answers *where* an escape can
//! happen, the parent answers *what* escaping means. The enumeration is
//! exhaustive on purpose (CONV-003/028) — a new `HirExprKind` breaks the build
//! here and forces a read-vs-leak decision rather than being silently skipped.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::HirArraySegment;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, HirType};

use super::EscapeCollector;

impl<'a> HirVisit for EscapeCollector<'a> {
    fn visit_block(&mut self, block: &HirBlock) {
        // The block's tail expression acts like a return value — an
        // escape point for whatever `HeapAlloc` materialises there.
        if let Some(result) = &block.result {
            self.mark_if_heap(result);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) => self.mark_if_heap(e),
            HirStmtKind::Throw(t) => self.mark_if_heap(&t.value),
            HirStmtKind::SuperCall(sc) => {
                for a in &sc.args {
                    self.mark_if_heap(a);
                }
            }
            HirStmtKind::TryResources(tr) => {
                for r in &tr.resources {
                    // Ownership transferred to the try-with-resources machinery.
                    self.mark_if_heap(&r.init);
                }
            }
            // The slot is born here: pin the loop depth it lives at, so a
            // later write can tell an iteration-local slot from one the
            // loop merely reuses (`outlives_iteration`).
            HirStmtKind::VariableDecl(v) => self.record_decl_scope(v.local.0),
            // A `for (let i = …; …; …)` init declares its binding in the
            // loop's OWN scope — one slot for the whole loop. The descent
            // below reaches that init only after `loop_depth` was bumped,
            // which would misread the binding as iteration-local, so pin
            // it at the enclosing depth first (`record_decl_scope` keeps
            // the first record).
            HirStmtKind::ForLoop(f) => {
                if let Some(init) = &f.init {
                    if let HirStmtKind::VariableDecl(v) = &init.kind {
                        self.record_decl_scope(v.local.0);
                    }
                }
            }
            // No stack-escape decision at this statement: none of these move a
            // heap value into a position that outlives the frame (control flow
            // descends via `walk_hir_stmt` below; cleanup/drop statements act on
            // values already classified). Enumerated (not `_`) so a NEW
            // `HirStmtKind` that could escape a heap value breaks this match and
            // forces a conscious safe/unsafe decision — the compile-time guard
            // against recurrence of the use-after-return blind spot.
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(None)
            | HirStmtKind::Free(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Error => {}
        }
        // Every slot the descent below meets is one loop deeper, and every
        // slot written there against a shallower declaration is reused
        // across iterations.
        let opens_loop = matches!(
            stmt.kind,
            HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
        );
        if opens_loop {
            self.loop_depth += 1;
        }
        walk_hir_stmt(self, stmt);
        if opens_loop {
            self.loop_depth = self.loop_depth.saturating_sub(1);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Each branch of a conditional-by-value form (`match` arms, `if` /
        // ternary branches, `??` operands) becomes the expression's value, so a
        // `HeapAlloc` materialised there escapes wherever the conditional does.
        // Routed through the single `for_each_conditional_branch` classifier so
        // a new such variant cannot silently reintroduce the unsound
        // stack-promotion blind spot (an alloc returned via a `match` arm).
        if let Some(cf) = expr.as_control_flow() {
            cf.for_each_branch(|b| self.mark_if_heap(b));
        }
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(c) => {
                // Only mark args the callee keeps (an `own` param) —
                // Borrowed / Mutable params can't outlive the call, so a
                // `HeapAlloc` passed there is free to live on the caller's
                // stack. An unknown target (Constructor / Builtin / Vector
                // / Lambda / Import — no `HirParameter` list) conservatively
                // keeps every arg. An `async` callee keeps every arg too:
                // the argument is moved into a heap coroutine frame that
                // outlives the call site, so its borrow/mut convention does
                // not bound its lifetime here. (Lambda bodies are not walked
                // here; arena promotion is already disabled inside them, so
                // the worst case is a heap alloc that could have been
                // arena — never a use-after-free.)
                for (i, arg) in c.args.iter().enumerate() {
                    // A retained (`own` / async-framed) argument, OR one moved
                    // into an owned container slot (`container_move ==
                    // Consumes`, stamped for a `string` / owned-class element
                    // move-in), lives on past this frame — inside the callee's
                    // frame or the container. A stack-promoted `new T()` there
                    // would alias one frame slot across every store (the whole
                    // container ends up pointing at a single reused stack
                    // object), so it must stay heap-resident.
                    if self.facts.retains_arg_async(&c.target, i)
                        || self.facts.moves_into_container(&c.target, i)
                    {
                        self.mark_if_heap(arg);
                    }
                    // A closure passed into any call may be stored by the
                    // callee past this frame — a relation this pass cannot
                    // see. Conservatively escape every function-value
                    // argument so its heap environment is never wrongly
                    // stack-promoted (at worst a leak, never a dangle).
                    if matches!(arg.ty, HirType::Function(_)) {
                        self.mark_if_heap(arg);
                    }
                }
            }
            // A `new Class(..)` argument only outlives this frame when the
            // constructor RETAINS it (see `mark_retained_ctor_args`). A
            // `borrow` read-through arg is a frame-local temporary left
            // stack-promotable — without this it was marked unconditionally
            // and fell through to the arena tier (opaque, no SROA).
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                self.mark_retained_ctor_args(a.ty, &a.args);
            }
            HirExprKind::ArenaAlloc(a) => {
                self.mark_retained_ctor_args(a.ty, &a.args);
            }
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    self.mark_if_heap(&f.value);
                }
            }
            // A payload moved into an enum is owned by the enum value and
            // freed by its `DropEnumPayload`. A stack-promoted operand would
            // make that free corrupt the frame, so it must stay heap-resident.
            HirExprKind::EnumCtor { payload, .. } => {
                for arg in payload {
                    self.mark_if_heap(arg);
                }
            }
            HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
                for x in xs {
                    self.mark_if_heap(x);
                }
            }
            // A heap array literal stores each element into a heap buffer that
            // outlives the current frame — the elements escape into it exactly
            // as an `ArrayInit`'s do.
            HirExprKind::HeapArrayInit { elements, .. } => {
                for x in elements {
                    self.mark_if_heap(x);
                }
            }
            // A spread/concat copies each segment's value into a heap buffer
            // that outlives the frame — the elements escape into it exactly
            // as a `HeapArrayInit`'s do.
            HirExprKind::ArrayConcat { segments, .. } => {
                for seg in segments {
                    match seg {
                        HirArraySegment::One(e)
                        | HirArraySegment::Spread(e) => self.mark_if_heap(e),
                    }
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => {
                self.mark_if_heap(value);
            }
            // Writes through any non-local storage (Field, Index, Deref)
            // can outlive the current frame: the heap value gets attached
            // to a structure / array / pointer the caller may keep. Only
            // direct writes to `Local` / `Param` slots stay scoped, since
            // those are tracked separately via `local_origins`.
            HirExprKind::Assign(a) if !store_lands_in_frame(&a.target) => {
                self.mark_if_heap(&a.value);
            }
            HirExprKind::Compound(c) if !store_lands_in_frame(&c.target) => {
                self.mark_if_heap(&c.value);
            }
            // A *reassignment* to a local (`q = p` / `q = new T()`) is the
            // one escape path `local_origins` cannot see: that map records
            // a binding's heap origin only at its `VariableDecl`, never at
            // a later `Assign`. So a heap value laundered through a
            // reassignable local and *then* escaped (`let p = new T();
            // q = p; return q;`) would have its backing alloc wrongly
            // stack-promoted, and the escaped pointer would dangle. The
            // reassignment is recorded here (target slot + the heap origin
            // it may now hold) and reconciled after the walk in
            // [`EscapeCollector::seal`]: if any read marked the target slot
            // as escaping, every alloc reassigned into it escapes too.
            HirExprKind::Assign(a) => self.record_local_reassign(&a.target, &a.value),
            HirExprKind::Compound(c) => self.record_local_reassign(&c.target, &c.value),
            HirExprKind::ShareOwned(inner) => {
                // `Shared::wrap(own x)` memcpy's the operand into a
                // fresh refcounted slot and then `free`s its original
                // buffer (see `axle_codegen::…::alloc::transitions`).
                // A stack-promoted source would make that `free` corrupt
                // the frame, so the operand must stay heap-resident.
                self.mark_if_heap(inner);
            }
            HirExprKind::Spawn(inner) => {
                // The spawned expression and — when the target is a
                // direct call — each of its arguments escape: the
                // thunk captures them past the current frame.
                self.mark_if_heap(inner);
                if let HirExprKind::Call(call) = &inner.kind {
                    for arg in &call.args {
                        self.mark_if_heap(arg);
                    }
                }
            }
            // No stack-escape decision at this node: leaves / reads carry no
            // allocation; operators and casts flow operands through
            // `walk_hir_expr` below; the conditional-value forms already had
            // every branch `mark_if_heap`'d by the `as_control_flow` classifier
            // above; refcount / shared-weak transitions and concurrency reads
            // operate on already-heap (refcounted / handle) values that are
            // never stack-promoted. Enumerated (not `_`) so a NEW `HirExprKind`
            // that could smuggle a heap pointer into an escaping position breaks
            // this match and forces a conscious safe/unsafe decision — the
            // compile-time guard against recurrence of the use-after-return
            // blind spot (mirror of `escape/arena/escape.rs`).
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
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
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            // The `Closure` node was already escape-classified by
            // `mark_if_heap` at every escape position above (and via
            // `local_origins` for a `let`-bound one); its captures are
            // scalars copied into the env, so descending carries no further
            // heap-escape decision. `EnvCapture` only appears in a hoisted
            // body, never a creating frame.
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Where a store lands. A frame-scoped slot — a `Local`, a `Param`, or the
/// `Error` placeholder a rejected program carries — is tracked through
/// `local_origins` and the reassignment ledger; storage the caller may keep
/// (a field, an element, the pointee of a raw pointer) can outlive the frame,
/// so a heap value stored there escapes. Exhaustive (CONV-028): a new lvalue
/// must be classified here rather than defaulted into either branch — reading
/// it as escaping costs a tier, reading it as frame-scoped hands out a
/// dangling pointer.
fn store_lands_in_frame(target: &HirLValue) -> bool {
    match target {
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => true,
        HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => false,
    }
}
