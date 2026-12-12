//! Which candidate locals must NOT carry the owned-FFI-string flag.
//!
//! The parent module proposes a candidate per owning initialiser; this one
//! withdraws every candidate whose buffer can outlive the scope-exit
//! `axle_string_free` — reassigned, returned, parked in a longer-lived
//! location, moved into a callee that retains it, or reachable through a
//! taken address. Withdrawing leaks the buffer; keeping one that escapes
//! frees storage someone else still reads, so every rule here runs towards
//! the leak.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{ControlFlowRef, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};

use axle_sema_facts::place::addr_taken;
use axle_sema_facts::place::escape::{FrameEscapes, FrameFacts};

use super::facts::OwnedStringFacts;

/// Collect every candidate `Local` read anywhere in `expr`'s subtree
/// into `out`. Used to disqualify a candidate whose pointer escapes
/// into a longer-lived location (an aggregate slot or a non-local
/// lvalue): the buffer would then be referenced past the scope-exit
/// `axle_string_free`, a use-after-free / double-free. Dropping the
/// flag leaks the buffer instead — a leak is safe, a dangling pointer
/// is not, so the conservative direction is always to drop.
fn collect_candidate_reads(expr: &HirExpr, candidates: &HashSet<u32>, out: &mut HashSet<u32>) {
    for id in expr.local_reads() {
        if candidates.contains(&id.0) {
            out.insert(id.0);
        }
    }
}

/// Disqualify every candidate whose value reaches an *escaping value
/// position* — a returned expression or a block tail — through the
/// control-flow branch structure. A candidate escapes when, peeling the
/// runtime branch choices (`Ternary` arms, `??` operands, `Match` /
/// `MatchType` arm bodies) and block tails, a leaf is a bare
/// `Local(candidate)`: its buffer then leaves the scope, so a scope-exit
/// `axle_string_free` would double-free (the caller now owns it) or dangle.
///
/// A candidate merely *read* inside a computation (`s.byteAt(0)`,
/// `"x" + s`) never surfaces as a leaf and stays freeable — the concat
/// runtime allocates a fresh buffer and `s` does not itself escape. The
/// branch enumeration is the shared [`ControlFlowRef::for_each_branch`]
/// classifier (the same value-out set the escape / arena walks use), so a
/// new control-flow variant breaks this match at compile time.
fn disqualify_escaping_value(expr: &HirExpr, candidates: &HashSet<u32>, out: &mut HashSet<u32>) {
    if let HirExprKind::Local(LocalId(id)) = expr.kind {
        if candidates.contains(&id) {
            out.insert(id);
        }
        return;
    }
    let Some(cf) = expr.as_control_flow() else {
        return;
    };
    match cf {
        // A block's value is its tail `result`, which `for_each_branch`
        // does not report (it is handled at the block level); peel it here
        // so a returned block whose tail forwards the candidate is caught.
        ControlFlowRef::Block(b) => {
            if let Some(tail) = b.result.as_deref() {
                disqualify_escaping_value(tail, candidates, out);
            }
        }
        // Every runtime value-out branch is a position the candidate can
        // leave through — recurse into each. Enumerated (no wildcard) so a
        // new control-flow variant forces a decision here.
        ControlFlowRef::Ternary(_)
        | ControlFlowRef::Match(_)
        | ControlFlowRef::MatchType(_)
        | ControlFlowRef::NullCoalesce(_) => {
            cf.for_each_branch(|branch| disqualify_escaping_value(branch, candidates, out));
        }
    }
}

/// `true` when storing into `target` parks the value in a location that
/// outlives the current scope — a field, an array element, a deref, or a
/// parameter (passed by reference from the caller). A bare body-`Local`
/// target does not escape (that local is never itself a candidate, so no
/// second free is emitted for it). `Error` never reaches codegen.
fn escapes_via_lvalue(target: &HirLValue) -> bool {
    match target {
        HirLValue::Local(_) => false,
        HirLValue::Param(_)
        | HirLValue::Field { .. }
        | HirLValue::Index { .. }
        | HirLValue::Deref(_) => true,
        HirLValue::Error => false,
    }
}

/// Locals from `candidates` that must NOT be flagged because they are
/// reassigned, returned, escape into a longer-lived location, or are
/// moved into a callee `own` parameter somewhere in the body.
pub(super) fn disqualified_locals(
    f: &HirFunction,
    candidates: &HashSet<u32>,
    facts: &OwnedStringFacts,
) -> HashSet<u32> {
    // One escape answer for the whole body: a candidate stored into an
    // aggregate is only handed past the frame when that aggregate is.
    let escapes = FrameEscapes::of(
        f,
        &FrameFacts {
            is_trivial_struct: &|ty| facts.is_trivial_struct(ty),
            // No inert-value table is in hand here, and `false` is the
            // conservative answer: every value is followed to what it reads.
            owns_nothing: &|_| false,
            retains_arg: &|target, index| facts.moves_string_into_callee(target, index),
        },
    );
    struct Disqualifier<'a> {
        candidates: &'a HashSet<u32>,
        facts: &'a OwnedStringFacts,
        /// Which locals escape the frame — the same fact `store_away` reads.
        escapes: &'a FrameEscapes,
        /// Aggregate literals bound to a local that does not escape. Their
        /// fields stay in this frame, so a candidate stored there is still
        /// freeable at scope exit.
        confined: HashSet<HirNodeId>,
        /// The body is an `async fn`, whose coroutine frame owns the release
        /// through its teardown descriptor rather than a function-exit free.
        is_async: bool,
        /// Node id of every allocation built directly as a `throw`'s value.
        /// Its arguments are the exception's fields, and an `async` frame
        /// nulls the slot a throw hands on before the exception leaves, so a
        /// candidate read only here keeps its flag (the frame frees it on the
        /// paths that do not throw). A sync frame's exit free would dangle the
        /// exception, so the arm still disqualifies there.
        throw_allocs: HashSet<HirNodeId>,
        out: HashSet<u32>,
    }
    impl<'a> HirVisit for Disqualifier<'a> {
        fn visit_block(&mut self, block: &HirBlock) {
            // A block tail (`result`) propagates its value to the enclosing
            // context — the function body's tail becomes the implicit return — so a
            // candidate reaching it, even behind a ternary / match / nested block,
            // escapes like an explicit `return` and must not be double-freed.
            if let Some(tail) = block.result.as_ref() {
                disqualify_escaping_value(tail, self.candidates, &mut self.out);
            }
            walk_hir_block(self, block);
        }
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            // An explicit `return <expr>` transfers its value to the caller.
            // Peel any control-flow branch structure so a candidate returned
            // through a ternary / match / null-coalesce (`return c ? s : t`)
            // is disqualified, not only a bare `return s`.
            if let HirStmtKind::Return(Some(e)) = &stmt.kind {
                disqualify_escaping_value(e, self.candidates, &mut self.out);
            }
            // `let o = s;` — a bare local-to-local rebind. `o` aliases the same
            // buffer and may escape (returned, stored, moved) without ever being a
            // candidate (`Local(s)` is not an owning producer), so the alias is
            // invisible to this pass. Disqualify `s`, as the `out = seg` rebind does.
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if let Some(HirExprKind::Local(LocalId(id))) = decl.init.as_ref().map(|e| &e.kind) {
                    if self.candidates.contains(id) {
                        self.out.insert(*id);
                    }
                }
                if let Some(init) = &decl.init {
                    if self.facts.confines_aggregate(init) && !self.escapes.escapes(decl.local) {
                        self.confined.insert(init.id);
                    }
                }
            }
            // `throw E(local)` in a body that owns its release through a
            // coroutine frame is the case the allocation arm below must not
            // refuse — see `throw_allocs`.
            if let HirStmtKind::Throw(t) = &stmt.kind {
                if self.is_async
                    && matches!(
                        t.value.kind,
                        HirExprKind::StackAlloc(_)
                            | HirExprKind::HeapAlloc(_)
                            | HirExprKind::SharedAlloc(_)
                    )
                {
                    self.throw_allocs.insert(t.value.id);
                }
            }
            walk_hir_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &HirExpr) {
            // A confined aggregate's fields are read and released in this frame;
            // descending normally is enough, and the aggregate arms below would
            // otherwise refuse every candidate it carries.
            if self.confined.contains(&expr.id) {
                walk_hir_expr(self, expr);
                return;
            }
            // A write to a candidate local through any mutation form
            // disqualifies it from FFI-string ownership.
            if let Some(LocalId(id)) = expr.written_local() {
                if self.candidates.contains(&id) {
                    self.out.insert(id);
                }
            }
            // A candidate read whose value escapes into a longer-lived location
            // is dropped — an aggregate field value, a non-body-local lvalue, or
            // a move into the callee ([`OwnedStringFacts::moves_string_into_callee`]).
            match &expr.kind {
                HirExprKind::Call(call) => {
                    for (i, arg) in call.args.iter().enumerate() {
                        if let HirExprKind::Local(LocalId(id)) = arg.kind {
                            if self.candidates.contains(&id)
                                && self.facts.moves_string_into_callee(&call.target, i)
                            {
                                self.out.insert(id);
                            }
                        }
                    }
                }
                HirExprKind::Assign(a) if escapes_via_lvalue(&a.target) => {
                    collect_candidate_reads(&a.value, self.candidates, &mut self.out);
                }
                // `out = seg` — a bare move into another body-local. The target may
                // outlive the source (`let out=""; while … { let seg=…; out=seg }`),
                // so a per-iteration free of `seg` would dangle `out`. Disqualify the
                // bare-`Local` source; a read inside a computation stays freeable.
                HirExprKind::Assign(a) => {
                    if let HirExprKind::Local(LocalId(id)) = a.value.kind {
                        if self.candidates.contains(&id) {
                            self.out.insert(id);
                        }
                    }
                }
                HirExprKind::Compound(c) if escapes_via_lvalue(&c.target) => {
                    collect_candidate_reads(&c.value, self.candidates, &mut self.out);
                }
                HirExprKind::StructInit(init) => {
                    for fld in &init.fields {
                        collect_candidate_reads(&fld.value, self.candidates, &mut self.out);
                    }
                }
                HirExprKind::ArrayInit(elems) => {
                    for el in elems {
                        collect_candidate_reads(el, self.candidates, &mut self.out);
                    }
                }
                HirExprKind::ArrayRepeat { value, .. } => {
                    collect_candidate_reads(value, self.candidates, &mut self.out);
                }
                HirExprKind::EnumCtor { payload, .. } => {
                    for p in payload {
                        collect_candidate_reads(p, self.candidates, &mut self.out);
                    }
                }
                // An allocation's `args` are its constructor's arguments, which the object
                // stores and outlives the statement — so a scope-exit free dangles the field.
                // The call arm cannot cover it: an allocation is not a `Call`.
                HirExprKind::StackAlloc(a)
                | HirExprKind::HeapAlloc(a)
                | HirExprKind::SharedAlloc(a) => {
                    // An allocation built as a `throw`'s value in an `async`
                    // frame hands its arguments to the exception, but the
                    // frame's teardown descriptor still owns them on the paths
                    // that do not throw — see `throw_allocs`.
                    if !self.throw_allocs.contains(&expr.id) {
                        for arg in &a.args {
                            collect_candidate_reads(arg, self.candidates, &mut self.out);
                        }
                    }
                }
                HirExprKind::ArenaAlloc(a) => {
                    for arg in &a.args {
                        collect_candidate_reads(arg, self.candidates, &mut self.out);
                    }
                }
                // The remaining aggregates that keep their operands' pointers,
                // for the same reason as `ArrayInit` / `StructInit` above.
                HirExprKind::HeapArrayInit { elements, .. } => {
                    for el in elements {
                        collect_candidate_reads(el, self.candidates, &mut self.out);
                    }
                }
                HirExprKind::TupleInit(elems) => {
                    for el in elems {
                        collect_candidate_reads(el, self.candidates, &mut self.out);
                    }
                }
                // A task may read a launch argument after this frame's exit.
                HirExprKind::Spawn(spawn) => {
                    for arg in spawn.launch_args() {
                        if let HirExprKind::Local(LocalId(id)) = arg.kind {
                            if self.candidates.contains(&id) {
                                self.out.insert(id);
                            }
                        }
                    }
                }
                HirExprKind::Compound(_)
                | HirExprKind::Local(_)
                | HirExprKind::IntLiteral(_)
                | HirExprKind::FloatLiteral(_)
                | HirExprKind::BoolLiteral(_)
                | HirExprKind::CharLiteral(_)
                | HirExprKind::StringLiteral(_)
                | HirExprKind::NullLiteral
                | HirExprKind::Param(_)
                | HirExprKind::Global(_)
                | HirExprKind::Field(_)
                | HirExprKind::SafeField(_)
                | HirExprKind::Index(_)
                | HirExprKind::ArrayLen(_)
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
                | HirExprKind::ArrayConcat { .. }
                | HirExprKind::TupleAccess { .. }
                | HirExprKind::Block(_)
                | HirExprKind::Ternary(_)
                | HirExprKind::Match(_)
                | HirExprKind::MatchType(_)
                | HirExprKind::NullCoalesce(_)
                | HirExprKind::IncDec(_)
                | HirExprKind::Deref(_)
                | HirExprKind::AddrOf(_)
                | HirExprKind::RefcountInc { .. }
                | HirExprKind::RefcountDec { .. }
                | HirExprKind::ShareOwned(_)
                | HirExprKind::TryUnwrapShared(_)
                | HirExprKind::Downgrade(_)
                | HirExprKind::UpgradeWeak(_)
                | HirExprKind::WeakDec(_)
                | HirExprKind::LayoutQuery(_)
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
                | HirExprKind::Closure(_)
                | HirExprKind::EnvCapture(_)
                | HirExprKind::Prefetch(_)
                | HirExprKind::Error => {}
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut d = Disqualifier {
        candidates,
        facts,
        escapes: &escapes,
        confined: HashSet::new(),
        is_async: f.is_async,
        throw_allocs: HashSet::new(),
        out: HashSet::new(),
    };
    walk_hir_function(&mut d, f);
    // An address-taken candidate is rebindable with no syntactic store: `&s` then
    // `*p = other` leaves `s` naming a buffer this pass never classified, and the
    // scope-exit free releases the wrong pointer while the original leaks. Declining
    // the claim leaks, keeping it frees storage the local no longer owns — so drop it.
    for local in addr_taken::collect(&f.body).locals {
        if candidates.contains(&local.0) {
            d.out.insert(local.0);
        }
    }
    d.out
}
