//! The escape walk's descent — one arm per HIR variant.
//!
//! Split from the rules in [`super`]: this file answers *where* an escape can
//! happen, the parent answers *what* escaping means. The enumeration is
//! exhaustive on purpose (CONV-003/028) — a new `HirExprKind` breaks the build
//! here and forces a read-vs-leak decision rather than being silently skipped.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirArraySegment, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, HirType,
};
use axle_hir_facts::ownership::reclaim::{field_value_is_fresh, NoTemps};

use super::{EscapeCollector, LaunchArguments};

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
            // The slot is born here: pin the loop depth it lives at, so a
            // later write can tell an iteration-local slot from one the
            // loop merely reuses (`outlives_iteration`).
            HirStmtKind::VariableDecl(v) => self.record_decl_scope(v.local),
            // A hand release hands the allocator the operand's address, so the
            // allocation must be one the allocator owns: a stack slot or an
            // arena bump pointer is not.
            HirStmtKind::Free(operand) => self.mark_if_heap(operand),
            // A `for`-init declares its binding in the loop's own scope, but
            // the descent reaches it only after `loop_depth` was bumped; pin it
            // at the enclosing depth first (`record_decl_scope` keeps the first).
            HirStmtKind::ForLoop(f) => {
                if let Some(init) = &f.init {
                    if let HirStmtKind::VariableDecl(v) = &init.kind {
                        self.record_decl_scope(v.local);
                    }
                }
            }
            // No stack-escape decision at this statement: none move a heap value
            // into a position that outlives the frame (control flow descends via
            // `walk_hir_stmt`; cleanup statements act on values already
            // classified). Enumerated (not `_`) so a new `HirStmtKind` that
            // could escape a heap value breaks this match — the guard against a
            // repeat of the use-after-return blind spot.
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(None)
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
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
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
        match &expr.kind {
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(c) => {
                // Only mark args the callee keeps (an `own` param): a Borrowed /
                // Mutable param cannot outlive the call, so a `HeapAlloc` passed
                // there may live on the caller's stack. An unknown or `async`
                // target keeps every arg — the latter moves it into a heap
                // coroutine frame outliving the call.
                for (i, arg) in c.args.iter().enumerate() {
                    // A retained (`own` / async-framed) arg, or one moved into
                    // an owned container slot, lives past this frame; a
                    // stack-promoted `new T()` there would alias one slot
                    // across every store, so it must stay heap-resident.
                    if self.facts.holders_of(&c.target, i).any() {
                        self.mark_if_heap(arg);
                    }
                    // A closure passed into any call may be stored by the callee
                    // past this frame — a relation this pass cannot see.
                    // Conservatively escape every function-value argument so its
                    // heap environment is never wrongly stack-promoted (at worst
                    // a leak, never a dangle).
                    if matches!(arg.ty, HirType::Function(_)) {
                        self.mark_if_heap(arg);
                    }
                }
            }
            // A `new Class(..)` argument outlives this frame only when the
            // constructor RETAINS it (see `mark_retained_ctor_args`). A `borrow`
            // read-through arg is a frame-local temporary, left stack-promotable
            // rather than falling through to the arena tier (opaque, no SROA).
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_) => {
                self.mark_retained_ctor_args(expr);
            }
            HirExprKind::ArenaAlloc(_) => {
                self.mark_retained_ctor_args(expr);
            }
            // A field the literal takes over is released with it, so it must
            // stay on the heap. A field it only carries goes where the literal
            // goes: the origin map and `mark_reaching_allocs` follow it there.
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    if field_value_is_fresh(&f.value, &NoTemps) {
                        self.mark_if_heap(&f.value);
                    }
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
            // Writes through any non-local storage (Field, Index, Deref) can
            // outlive the frame: the heap value attaches to a structure / array
            // / pointer the caller may keep. Only direct writes to `Local` /
            // `Param` slots stay scoped, tracked via `local_origins`.
            HirExprKind::Assign(a) if !store_lands_in_frame(&a.target) => {
                self.mark_if_heap(&a.value);
            }
            HirExprKind::Compound(c) if !store_lands_in_frame(&c.target) => {
                self.mark_if_heap(&c.value);
            }
            // `local_origins` records a binding's heap origin at its
            // `VariableDecl` only, so a value laundered through a reassignment
            // (`let p = new T(); q = p; return q;`) would be wrongly
            // stack-promoted and dangle. Recorded here, reconciled in `seal`: an
            // alloc reassigned into an escaping slot escapes too.
            HirExprKind::Assign(a) => self.record_local_reassign(&a.target, &a.value),
            HirExprKind::Compound(c) => self.record_local_reassign(&c.target, &c.value),
            HirExprKind::ShareOwned(inner) => {
                // `share x` memcpy's the operand into a fresh
                // refcounted slot and then `free`s its original buffer (see
                // `axle_codegen::…::alloc::transitions`). A stack-promoted source
                // would make that `free` corrupt the frame, so the operand stays
                // heap-resident.
                self.mark_if_heap(inner);
            }
            HirExprKind::Spawn(spawn) => {
                // The spawned expression and each launch argument escape: the
                // thunk captures them past the current frame, whichever form
                // the launch takes.
                match self.launches {
                    LaunchArguments::Escape => {
                        self.mark_if_heap(&spawn.call);
                        for arg in spawn.launch_args() {
                            self.mark_if_heap(arg);
                        }
                    }
                    LaunchArguments::Ignored => {}
                }
            }
            // No stack-escape decision here: leaves and reads carry no
            // allocation; operators and casts flow operands through
            // `walk_hir_expr`; a conditional-value form is marked where its value
            // escapes, by `mark_reaching_allocs`, not where it is written. Enumerated (not `_`) so a new variant that
            // could smuggle a heap pointer breaks this match.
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
            | HirExprKind::NewArray(_)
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            // A `Closure` was already classified at its escape position above;
            // its captures are scalars copied into the env, and `EnvCapture`
            // only appears in a hoisted body.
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
