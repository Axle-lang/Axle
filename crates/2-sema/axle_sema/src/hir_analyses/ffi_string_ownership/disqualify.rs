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

use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    ControlFlowRef, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind,
    LocalId,
};

use axle_hir_facts::place::addr_taken;

use super::facts::OwnedStringFacts;

/// Collect every candidate `Local` read anywhere in `expr`'s subtree
/// into `out`. Used to disqualify a candidate whose pointer escapes
/// into a longer-lived location (an aggregate slot or a non-local
/// lvalue): the buffer would then be referenced past the scope-exit
/// `axle_string_free`, a use-after-free / double-free. Dropping the
/// flag leaks the buffer instead — a leak is safe, a dangling pointer
/// is not, so the conservative direction is always to drop.
fn collect_candidate_reads(expr: &HirExpr, candidates: &HashSet<u32>, out: &mut HashSet<u32>) {
    for id in axle_hir::collect_local_reads(expr) {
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
    struct Disqualifier<'a> {
        candidates: &'a HashSet<u32>,
        facts: &'a OwnedStringFacts,
        out: HashSet<u32>,
    }
    impl<'a> HirVisit for Disqualifier<'a> {
        fn visit_block(&mut self, block: &HirBlock) {
            // A block tail (`result`) propagates its value to the
            // enclosing context — including the function body whose tail
            // becomes the implicit return. Any candidate reaching the tail,
            // directly or behind a ternary / match / null-coalesce / nested
            // block, escapes the scope like an explicit `return`: ownership
            // leaves and we must not double-free.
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
            // `let o = s;` — a bare local-to-local rebind. `o` aliases the
            // same buffer and may itself escape (be returned, stored, moved)
            // without `o` ever being a candidate (its `Local(s)` initialiser
            // is not an owning producer), so the alias is invisible to the
            // rest of this pass. Disqualify the source `s` — the same
            // conservative move treatment as the `out = seg` assignment
            // rebind in `visit_expr`.
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if let Some(HirExprKind::Local(LocalId(id))) = decl.init.as_ref().map(|e| &e.kind) {
                    if self.candidates.contains(id) {
                        self.out.insert(*id);
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &HirExpr) {
            // A write to a candidate local through any mutation form
            // disqualifies it from FFI-string ownership.
            if let Some(LocalId(id)) = expr.lvalue_write_target().and_then(HirLValue::as_local) {
                if self.candidates.contains(&id) {
                    self.out.insert(id);
                }
            }
            // A candidate read whose value escapes into a longer-lived
            // location — the value subtree of an assignment / compound to
            // a non-body-local target (`obj.field = s`, `arr[i] = s`,
            // `*p = s`), or any aggregate-initialiser field value
            // (`StructInit`, `ArrayInit`, `ArrayRepeat`, `EnumCtor`) — is
            // dropped: that aggregate keeps the buffer pointer past the
            // scope-exit free, which would dangle. Reassign / return are
            // handled above and in `visit_stmt` / `visit_block`.
            //
            // A call argument bound to a **borrowed** parameter stays
            // owned (the callee only reads it). A candidate passed to an
            // **`own`** parameter — or to a callee whose retention this pass
            // cannot read (see [`OwnedStringFacts::arg_is_moved`]) — is a
            // *move*: the callee takes the buffer, so flagging the local for
            // a scope-exit `axle_string_free` would risk a second free. Drop
            // the flag (leak, memory-safe), matching
            // `drop_insertion::collect_moved_out`.
            match &expr.kind {
                HirExprKind::Call(call) => {
                    for (i, arg) in call.args.iter().enumerate() {
                        if let HirExprKind::Local(LocalId(id)) = arg.kind {
                            if self.candidates.contains(&id)
                                && self.facts.arg_is_moved(&call.target, i)
                            {
                                self.out.insert(id);
                            }
                        }
                    }
                }
                HirExprKind::Assign(a) if escapes_via_lvalue(&a.target) => {
                    collect_candidate_reads(&a.value, self.candidates, &mut self.out);
                }
                // `out = seg` — a bare move into another body-local. The
                // target may outlive the source's scope (an accumulator
                // before a loop: `let out=""; while … { let seg=…; out=seg }`),
                // so a per-iteration free of `seg` would dangle `out`.
                // Disqualify the bare-move source. Only a bare `Local` value
                // moves the buffer; a read inside a computation
                // (`acc = acc + s.byteAt(0)`) does not, and stays freeable.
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
                // An allocation's `args` are its **constructor's** arguments,
                // and a constructor exists to store them. The object then
                // outlives the statement — an exception thrown out of the
                // function most of all — so a scope-exit free of the argument
                // dangles the field it was stored in. Reached by
                // `throw IllegalArgumentException("check: " + message)`, where
                // the concatenation is bound to a temp: the temp was freed on the
                // way out and the handler read a released buffer (glibc abort in
                // `checks_throws`). The call arm above cannot cover it — an
                // allocation node is not a `Call`, so no `arg_is_moved` question
                // is ever asked about it.
                HirExprKind::StackAlloc(a)
                | HirExprKind::HeapAlloc(a)
                | HirExprKind::SharedAlloc(a) => {
                    for arg in &a.args {
                        collect_candidate_reads(arg, self.candidates, &mut self.out);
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
                _ => {}
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut d = Disqualifier {
        candidates,
        facts,
        out: HashSet::new(),
    };
    walk_hir_function(&mut d, f);
    // A candidate whose address is handed out is rebindable with no
    // syntactic store: `&s` then `*p = other` leaves `s` naming a buffer
    // this pass never classified, and the scope-exit free then releases
    // the wrong pointer while the original leaks. The walk above reads
    // assignment targets, and an address-of names an operand rather than
    // a destination, so it is invisible to it.
    //
    // Which way this runs: disqualifying a candidate declines the
    // ownership claim, so the buffer is not freed — a leak. Keeping one
    // that a pointer can rebind frees storage the local no longer owns.
    // The two are not comparable, so an address-taken candidate is
    // dropped.
    for local in addr_taken::collect(&f.body).locals {
        if candidates.contains(&local.0) {
            d.out.insert(local.0);
        }
    }
    d.out
}
