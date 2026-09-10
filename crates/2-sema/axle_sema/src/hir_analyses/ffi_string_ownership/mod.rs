//! Per-function "owned FFI string" analysis.
//!
//! Stamps [`axle_hir::HirLocal::owns_ffi_string`] on locals that
//! receive a malloc-backed `AxleString` from a `#[axle_native]`
//! shim. Codegen reads the flag at function exit and emits
//! `axle_string_free` so the libc buffer is released — without
//! this, every native `String`-returning shim leaks its result.
//!
//! Conservative: a local is flagged only when
//!   1. its type is [`HirType::String`],
//!   2. its initialiser *produces an owned buffer* — a `+` concatenation, a
//!      `Call` to a native `String` shim, or a `Call` to a user function
//!      proven `returns_owned_string` (see [`produces_owned_string`]),
//!   3. it is never reassigned (no `Assign`, `Compound`, or `IncDec`
//!      targeting it), and
//!   4. its value never leaves the scope — not returned, not parked in a
//!      longer-lived location, not moved into a callee that retains it.
//!
//! Anything beyond this would risk double-free (reassignment
//! discards the old owned pointer) or freeing a value the caller
//! now owns (return transfers ownership). A broader set demands an
//! explicit ownership-transfer analysis.
//!
//! The candidate rule follows the owned *value*, not one syntactic shape:
//! `let s = (i64ToString(n) + "\n").repeat(k)` owns its buffer exactly as
//! `let s = native()` does, and both are flagged.
//!
//! ## Loop-body candidates freed per iteration
//!
//! A candidate declared in a loop body (`let s = native()` inside a
//! `for`/`while`/`for-of`) is flagged like any other. Codegen frees it at
//! the loop back-edge — and on every `break` / `continue` — not only at
//! function exit: the loop builder frees each owned-string slot registered
//! inside the body before branching back, then nulls the slot so the
//! function-exit sweep re-reads null and never double-frees. A body run N
//! times therefore frees each iteration's buffer instead of leaking the
//! earlier N-1. This pass stamps the ownership fact; the per-iteration free
//! is the codegen scope-exit concern that reads it.
//!
//! ## Move into a callee `own` parameter
//!
//! A candidate passed as a direct argument to an **`own`** parameter
//! is a *move*: the callee takes ownership of the buffer. Such a
//! candidate is disqualified (the scope-exit free flag is dropped),
//! exactly as `drop_insertion::collect_moved_out` treats an `own`
//! argument. The two passes read the same fact — callee parameter
//! ownership — so a moved-in FFI string is never freed twice: once by
//! the callee (if it ever releases its `own` parameter) and once by
//! the scope-exit `axle_string_free` this pass would otherwise stamp.
//! Dropping the flag leaks if the callee does *not* free it; a leak is
//! memory-safe, a double-free is not, so the conservative direction is
//! always to drop. Which callees are read precisely and which are
//! conservatively assumed to retain is [`OwnedStringFacts::arg_is_moved`].
//!
//! ## Async frames
//!
//! In an `async fn` the flagged locals become coroutine-frame fields, and
//! `hir_passes::async_lowering::frame` turns them into the frame's
//! `owned_string_fields` teardown descriptor — the runtime's
//! `teardown_coro_frame` frees exactly those offsets on both the completion
//! and the exception path. That descriptor is the *only* owned-frame-field
//! teardown channel that exists, and it covers strings alone; a flag missed
//! here is one leaked buffer per coroutine, not per scope.

mod array_elems;
mod facts;

pub(crate) use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    ControlFlowRef, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirStmt,
    HirStmtKind, HirType, LocalId,
};
use axle_hir_facts::place::addr_taken;
pub(crate) use facts::OwnedStringFacts;
use std::collections::HashSet;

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

pub(crate) fn compute(program: &mut HirProgram) {
    // Attestation is coupled to the work: the bit is flipped here, in the
    // pass that does it, so the two cannot drift.
    program.analyses_run.ffi_string_ownership = true;

    let facts = OwnedStringFacts::build(program);

    for f in program.functions.iter_mut() {
        if f.is_native {
            continue;
        }
        annotate(f, &facts);
    }
}

/// The array half — upgrade the element cleanup of every local `string[]`
/// proven to own its payloads. See [`array_elems`].
///
/// A separate entry point from [`compute`] because it **rewrites** release
/// statements rather than stamping a flag: the caller runs it only once the
/// blocking checks have passed, where [`compute`]'s read-only walk is safe
/// on a rejected HIR.
pub(crate) fn compute_array_elems(program: &mut HirProgram) {
    array_elems::compute(program);
}

fn annotate(f: &mut HirFunction, facts: &OwnedStringFacts) {
    let mut candidates: HashSet<u32> = HashSet::new();
    collect_candidates(&f.body, facts, &mut candidates);
    if candidates.is_empty() {
        return;
    }
    let disqualified = disqualified_locals(f, &candidates, facts);
    for local in f.locals.iter_mut() {
        if candidates.contains(&local.id.0) && !disqualified.contains(&local.id.0) {
            local.owns_ffi_string = true;
        }
    }
}

/// Walk the body once to find every `let x : String = <owning producer>`
/// declaration ([`produces_owned_string`]: a native `String` call, an
/// owned-returning user fn/method, a `+` concat, or an awaited
/// `Future<String>`) and record the LocalId. Catches the candidate set
/// without committing — disqualification (reassignment / return) happens in
/// a second pass.
fn collect_candidates(body: &axle_hir::HirBlock, facts: &OwnedStringFacts, out: &mut HashSet<u32>) {
    struct Collector<'a> {
        facts: &'a OwnedStringFacts,
        out: &'a mut HashSet<u32>,
    }
    impl<'a> HirVisit for Collector<'a> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if matches!(decl.ty, HirType::String) {
                    if let Some(init) = decl.init.as_ref() {
                        if produces_owned_string(init, self.facts) {
                            self.out.insert(decl.local.0);
                        }
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut c = Collector { facts, out };
    axle_hir::visitor::walk_hir_block(&mut c, body);
}

/// `true` when `expr` allocates a fresh `String` buffer this scope owns:
/// a `+` concatenation (the concat runtime always mallocs fresh), a call
/// to a native `String` shim, a call to a user function proven to transfer
/// ownership of its result (`returns_owned_string`), or an `await` /
/// `.timeout(ms)` resolving to a `String`. The disqualifier pass still
/// excludes any such local that is reassigned or returned, so the buffer
/// is freed exactly once.
///
/// The callee is resolved through [`OwnershipFacts::resolve`], so a
/// static-method native (`I64::toString`, dispatched as a `Method`
/// target) is recognised exactly like a free-function shim — both own the
/// buffer they return. An unresolvable target (trait method / builtin /
/// lambda) conservatively does not qualify: a missed owned temp leaks
/// (memory-safe), never a double-free.
///
/// Awaiting a `Future<String>` hands the awaiter a buffer the runtime
/// freshly allocated and transfers to the frame slot — the async analogue
/// of `let s = native()`. An `async fn : string` (or a native
/// `readAsync : Future<string>`) owns its result exactly as a sync
/// owned-string return does, so the result type (not the future's shape)
/// settles ownership: without flagging it the awaited request/response
/// string never enters the frame teardown descriptor and leaks one buffer
/// per suspension.
pub(crate) fn produces_owned_string(expr: &HirExpr, facts: &OwnedStringFacts) -> bool {
    match &expr.kind {
        HirExprKind::StringConcat { .. } => true,
        HirExprKind::Call(call) => facts
            .producers
            .call_returns_owned(&call.target, &facts.ownership),
        HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
            matches!(expr.ty, HirType::String)
        }
        _ => false,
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
fn disqualified_locals(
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

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_hir::MethodId;

    use super::*;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        AwaitRuntime, FunctionId, HirAssignExpr, HirAwait, HirBlock, HirCallExpr, HirCallTarget,
        HirConditional, HirExpr, HirExprKind, HirFunction, HirLValue, HirLocal, HirNodeId,
        HirNullCoalesce, HirParameter, HirStmt, HirStmtKind, HirTypeDef, HirVariableDecl, ParamId,
        StringId, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A function taking a single `String` parameter with the given
    /// ownership (`own` vs the default borrow). Pushed so its
    /// `FunctionId.0` equals its insertion index — which is what
    /// `OwnershipFacts` indexes on.
    fn consumer_fn(name: &str, ownership: OwnershipKind) -> HirFunction {
        let mut f = dummy_fn(name, HirBlock::new(vec![], sp()), false, HirType::Unit);
        f.params = vec![HirParameter {
            name: "s".into(),
            ty: HirType::String,
            ownership,
            span: sp(),
            ..Default::default()
        }];
        f
    }

    /// `consume(local)` — a call to `FunctionId(fid)` passing the
    /// candidate local as its single positional argument.
    fn call_with_local_arg(fid: u32, local: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(10),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(fid)),
                args: vec![HirExpr::new(
                    HirNodeId::new(11),
                    sp(),
                    HirType::String,
                    HirExprKind::Local(LocalId::new(local)),
                )],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn dummy_fn(name: &str, body: HirBlock, is_native: bool, ret: HirType) -> HirFunction {
        HirFunction {
            name: name.into(),
            return_type: ret.clone(),
            body,
            is_native,
            span: sp(),
            effective_return_type: ret,
            ..Default::default()
        }
    }

    fn call_expr(fid: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(fid)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn local_decl_stmt(local: u32, init: HirExpr, ty: HirType) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("l{}", local),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn user_local(id: u32, ty: HirType) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("l{}", id),
            ty,
            span: sp(),
            ..Default::default()
        }
    }

    /// Owned-string binding from a native `String`-returning fn,
    /// never reassigned, never returned → flagged.
    #[test]
    fn flags_owned_native_string() {
        let mut prog = HirProgram::new();
        let native = dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        );
        prog.push_function(native);
        let body = HirBlock::new(
            vec![local_decl_stmt(
                0,
                call_expr(0, HirType::String),
                HirType::String,
            )],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(prog.functions[1].locals[0].owns_ffi_string);
    }

    /// `let s : String = await f;` — a String obtained by awaiting a
    /// `Future<string>`, never reassigned, never returned. The runtime
    /// allocates its buffer and transfers it to the awaiter, so the scope
    /// owns it and MUST be flagged for the frame teardown free (else the
    /// awaited request/response string leaks one buffer per suspension).
    fn await_str_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(30),
            sp(),
            HirType::String,
            HirExprKind::Await(HirAwait {
                future: Box::new(HirExpr::new(
                    HirNodeId::new(31),
                    sp(),
                    HirType::String,
                    HirExprKind::StringLiteral(StringId::new(0)),
                )),
                runtime: AwaitRuntime::Coro,
                unwind: Default::default(),
            }),
        )
    }

    #[test]
    fn flags_owned_await_string() {
        let mut prog = HirProgram::new();
        let body = HirBlock::new(
            vec![local_decl_stmt(0, await_str_expr(), HirType::String)],
            sp(),
        );
        let mut user = dummy_fn("handle", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            prog.functions[0].locals[0].owns_ffi_string,
            "an awaited String is owned by the awaiting scope and must be freed at frame teardown"
        );
    }

    /// `let s : String = await f; return s;` — the awaited buffer leaves the
    /// scope, so the disqualifier must drop the flag even though the init is
    /// an owning producer (a scope-exit free would release a value the caller
    /// now owns). Proves the await candidate is still subject to escape
    /// disqualification.
    #[test]
    fn returned_await_string_not_flagged() {
        let mut prog = HirProgram::new();
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, await_str_expr(), HirType::String),
                HirStmt::new(
                    HirStmtKind::Return(Some(HirExpr::new(
                        HirNodeId::new(40),
                        sp(),
                        HirType::String,
                        HirExprKind::Local(LocalId::new(0)),
                    ))),
                    sp(),
                ),
            ],
            sp(),
        );
        let mut user = dummy_fn("f", body, false, HirType::String);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            !prog.functions[0].locals[0].owns_ffi_string,
            "an awaited String that is returned transfers ownership — must not be freed at scope exit"
        );
    }

    /// `let s : String = await f; &s;` — an address handed out can rebind `s`
    /// with no assignment anywhere in the body, so the buffer the scope-exit
    /// `axle_string_free` releases is not the one this pass classified.
    ///
    /// The escape walk cannot see it: an address-of names an operand rather
    /// than a destination, so `lvalue_write_target` answers `None`, and `&s`
    /// is not one of the aggregate / non-local-lvalue positions the value walk
    /// enumerates either. The positive control is `flags_owned_await_string`
    /// above — identical body without the `&s` — so a blanket disqualification
    /// would fail that one instead.
    #[test]
    fn address_taken_string_not_flagged() {
        let mut prog = HirProgram::new();
        let take = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(41),
                sp(),
                HirType::HeapOwned(Box::new(HirType::String)),
                HirExprKind::AddrOf(Box::new(HirExpr::new(
                    HirNodeId::new(42),
                    sp(),
                    HirType::String,
                    HirExprKind::Local(LocalId::new(0)),
                ))),
            )),
            sp(),
        );
        let body = HirBlock::new(
            vec![local_decl_stmt(0, await_str_expr(), HirType::String), take],
            sp(),
        );
        let mut user = dummy_fn("g", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            !prog.functions[0].locals[0].owns_ffi_string,
            "a String local whose address is handed out may be rebound through the pointer — freeing it at scope exit releases storage the local no longer owns"
        );
    }

    /// Reassignment after the native init disqualifies the local.
    #[test]
    fn reassigned_local_not_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        let assign_expr = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(2),
                    sp(),
                    HirType::String,
                    HirExprKind::StringLiteral(axle_hir::StringId::new(0)),
                )),
            }),
        );
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(HirStmtKind::Expression(assign_expr), sp()),
            ],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(!prog.functions[1].locals[0].owns_ffi_string);
    }

    /// Returning the local transfers ownership — must not free.
    #[test]
    fn returned_local_not_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        let ret_expr = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::String,
            HirExprKind::Local(LocalId::new(0)),
        );
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(HirStmtKind::Return(Some(ret_expr)), sp()),
            ],
            sp(),
        );
        let mut user = dummy_fn("get_cwd", body, false, HirType::String);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(!prog.functions[1].locals[0].owns_ffi_string);
    }

    /// Init that isn't a `Call` to a native `String`-returning fn
    /// (e.g. literal) doesn't qualify.
    #[test]
    fn literal_init_not_flagged() {
        let mut prog = HirProgram::new();
        let init = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(axle_hir::StringId::new(0)),
        );
        let body = HirBlock::new(vec![local_decl_stmt(0, init, HirType::String)], sp());
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(!prog.functions[0].locals[0].owns_ffi_string);
    }

    /// Storing the owned local into an aggregate field (`obj.f = s`)
    /// parks the buffer pointer past the scope-exit free — flagging the
    /// local for free would dangle the field. Must NOT be flagged.
    #[test]
    fn stored_into_field_not_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        let class = TypeId::new(0);
        let field_store = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(HirExpr::new(
                        HirNodeId::new(2),
                        sp(),
                        HirType::User(class),
                        HirExprKind::SelfExpr,
                    )),
                    index: 0,
                    origin: class,
                },
                value: Box::new(HirExpr::new(
                    HirNodeId::new(3),
                    sp(),
                    HirType::String,
                    HirExprKind::Local(LocalId::new(0)),
                )),
            }),
        );
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(HirStmtKind::Expression(field_store), sp()),
            ],
            sp(),
        );
        let mut user = dummy_fn("set_cwd", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(!prog.functions[1].locals[0].owns_ffi_string);
    }

    /// Storing the owned local into an array literal element parks the
    /// buffer in the array — must NOT be flagged.
    #[test]
    fn stored_into_array_init_not_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        let arr = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::String,
            HirExprKind::ArrayInit(vec![HirExpr::new(
                HirNodeId::new(2),
                sp(),
                HirType::String,
                HirExprKind::Local(LocalId::new(0)),
            )]),
        );
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(HirStmtKind::Expression(arr), sp()),
            ],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(!prog.functions[1].locals[0].owns_ffi_string);
    }

    /// Passing the owned local to a callee `own String` parameter moves
    /// the buffer to the callee: the local must NOT be flagged, or a
    /// callee-side free would double-free against the scope-exit
    /// `axle_string_free`. The conservative drop (leak) is the safe side.
    #[test]
    fn moved_into_own_param_not_flagged() {
        let mut prog = HirProgram::new();
        // fid 0: native String producer; fid 1: `own String` consumer.
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        prog.push_function(consumer_fn("consume", OwnershipKind::Owned));
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(HirStmtKind::Expression(call_with_local_arg(1, 0)), sp()),
            ],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            !prog.functions[2].locals[0].owns_ffi_string,
            "a String moved into an `own` parameter must not be freed at scope exit"
        );
    }

    /// Passing the owned local to a callee **borrowed** parameter is a
    /// read-only loan: the callee never frees it, so the local stays
    /// owned by this scope and IS flagged for the scope-exit free.
    #[test]
    fn passed_to_borrowed_param_stays_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        prog.push_function(consumer_fn("inspect", OwnershipKind::Borrowed));
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(HirStmtKind::Expression(call_with_local_arg(1, 0)), sp()),
            ],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            prog.functions[2].locals[0].owns_ffi_string,
            "a String passed to a borrowed parameter stays owned by this scope"
        );
    }

    /// `recv.m(local)` — a method call on `class`/`method` passing the
    /// candidate local as its argument (index 1, after the `self` receiver
    /// `finish_method_call` prepends).
    fn method_call_with_local_arg(class: u32, method: u32, local: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(12),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Method {
                    class: TypeId::new(class),
                    method: MethodId::new(method),
                },
                args: vec![
                    HirExpr::new(
                        HirNodeId::new(13),
                        sp(),
                        HirType::User(TypeId::new(class)),
                        HirExprKind::SelfExpr,
                    ),
                    HirExpr::new(
                        HirNodeId::new(14),
                        sp(),
                        HirType::String,
                        HirExprKind::Local(LocalId::new(local)),
                    ),
                ],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `Console::print(local)` — a builtin call passing the candidate.
    fn builtin_call_with_local_arg(local: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(15),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(axle_hir::BuiltinId(0)),
                args: vec![HirExpr::new(
                    HirNodeId::new(16),
                    sp(),
                    HirType::String,
                    HirExprKind::Local(LocalId::new(local)),
                )],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// A class whose single method is `FunctionId(fid)`, pushed so its
    /// `TypeId.0` equals its insertion index (what `OwnershipFacts` indexes).
    fn class_with_method(name: &str, fid: u32) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: vec![FunctionId::new(fid)],
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        }
    }

    /// `Console::print(s)` only reads its operand — no builtin retains its
    /// argument — so the candidate stays owned by this scope and IS flagged.
    /// Treating a builtin as an unresolved (retaining) callee leaked one
    /// buffer per call.
    #[test]
    fn passed_to_builtin_stays_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(
                    HirStmtKind::Expression(builtin_call_with_local_arg(0)),
                    sp(),
                ),
            ],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            prog.functions[1].locals[0].owns_ffi_string,
            "a String passed to a builtin (which only reads it) stays owned by this scope"
        );
    }

    /// A **native** method shim (`peer.writeAsync(body)`) has no Axle body,
    /// so its contract is its declared signature: a borrowed `string`
    /// parameter is only read, and the candidate stays flagged. The
    /// call-target spelling (`Method` vs `Function`) must not change the
    /// retention verdict for the same kind of callee.
    #[test]
    fn passed_to_native_method_borrowed_param_stays_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        // fid 1: a native method taking (self, borrow string).
        let mut shim = consumer_fn("writeAsync", OwnershipKind::Borrowed);
        shim.is_native = true;
        shim.params
            .insert(0, HirParameter::self_param(TypeId::new(0), sp()));
        prog.push_function(shim);
        prog.push_type(class_with_method("Socket", 1));
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(
                    HirStmtKind::Expression(method_call_with_local_arg(0, 0, 0)),
                    sp(),
                ),
            ],
            sp(),
        );
        let mut user = dummy_fn("handle", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            prog.functions[2].locals[0].owns_ffi_string,
            "a String passed to a borrowed param of a native method shim stays owned"
        );
    }

    /// The counterexample the retention proof exists to catch: a method with
    /// an **Axle body** that parks the argument in a field it owns, with no
    /// annotation to capture it. Freeing the buffer at the caller's scope exit
    /// would dangle that field, so the caller must stay disqualified.
    ///
    /// The body is what decides it, and *having* a body is not enough:
    /// asserting this of any method with one, empty bodies included, costs a
    /// leaked string per call at every reading method (see the sibling test).
    #[test]
    fn passed_to_bodied_method_that_stores_the_arg_not_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        // fid 1: a NON-native method taking (self, borrow string) — its body
        // could stash the argument.
        let mut m = consumer_fn("set", OwnershipKind::Borrowed);
        m.params
            .insert(0, HirParameter::self_param(TypeId::new(0), sp()));
        // `self_param` and `consumer_fn` both mint id 0, so the inserted
        // receiver would share an id with the value parameter. Real HIR gives
        // each parameter its own id matching its position, and the retention
        // row is keyed by position while membership is keyed by id — so the
        // fixture has to be well-formed for the test to mean anything.
        m.params[1].id = ParamId::new(1);
        // `self.field0 = v` — the store that makes the object the owner.
        m.body = HirBlock::new(vec![stores_param_into_field(1)], sp());
        prog.push_function(m);
        prog.push_type(class_with_method("Box", 1));
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(
                    HirStmtKind::Expression(method_call_with_local_arg(0, 0, 0)),
                    sp(),
                ),
            ],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            !prog.functions[2].locals[0].owns_ffi_string,
            "a String stored into the callee's field is the object's — the caller must not free it"
        );
    }

    /// `self.field0 = param<id>` — the store that retains an argument.
    fn stores_param_into_field(param: u32) -> HirStmt {
        let recv = HirExpr::new(
            HirNodeId::new(900 + param),
            sp(),
            HirType::User(TypeId::new(0)),
            HirExprKind::SelfExpr,
        );
        let value = HirExpr::new(
            HirNodeId::new(910 + param),
            sp(),
            HirType::String,
            HirExprKind::Param(ParamId::new(param)),
        );
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(920 + param),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Field {
                        receiver: Box::new(recv),
                        index: 0,
                        origin: TypeId::new(0),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    /// The other half, and the one that pays: a method with an Axle body that
    /// does **not** store its argument keeps the caller's release.
    ///
    /// Without the proof, a method whose body merely reads the argument
    /// retains one string per call — a leak that scales with call count. The
    /// end-to-end pair is `param_retention_ir.rs`.
    #[test]
    fn passed_to_bodied_method_that_only_reads_the_arg_is_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        // fid 1: a non-native method taking (self, borrow string) whose body
        // never lets the parameter escape.
        let mut m = consumer_fn("peek", OwnershipKind::Borrowed);
        m.params
            .insert(0, HirParameter::self_param(TypeId::new(0), sp()));
        prog.push_function(m);
        prog.push_type(class_with_method("Box", 1));
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(
                    HirStmtKind::Expression(method_call_with_local_arg(0, 0, 0)),
                    sp(),
                ),
            ],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            prog.functions[2].locals[0].owns_ffi_string,
            "a String the callee only reads stays the caller's — it must be freed at scope exit"
        );
    }

    /// A native method whose parameter is declared `own` DOES take the
    /// buffer: the precise signature read must still disqualify it, or the
    /// scope-exit free races the callee's own release.
    #[test]
    fn passed_to_native_method_own_param_not_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        let mut shim = consumer_fn("consume", OwnershipKind::Owned);
        shim.is_native = true;
        shim.params
            .insert(0, HirParameter::self_param(TypeId::new(0), sp()));
        prog.push_function(shim);
        prog.push_type(class_with_method("Sink", 1));
        let body = HirBlock::new(
            vec![
                local_decl_stmt(0, call_expr(0, HirType::String), HirType::String),
                HirStmt::new(
                    HirStmtKind::Expression(method_call_with_local_arg(0, 0, 0)),
                    sp(),
                ),
            ],
            sp(),
        );
        let mut user = dummy_fn("main", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            !prog.functions[2].locals[0].owns_ffi_string,
            "a String moved into a native method's `own` parameter must not be freed at scope exit"
        );
    }

    /// A `String`-typed expression carrying a throwaway node id.
    fn str_expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(20), sp(), HirType::String, kind)
    }

    /// `fn f() : string { let s0 : string = native(); <stmts> }` with `s0`
    /// declared as local 0 (a native `String` producer, so a candidate) plus
    /// any `extra_locals`. Runs `compute` and reports whether `s0` ended up
    /// flagged `owns_ffi_string`.
    fn s0_flagged_after(stmts: Vec<HirStmt>, extra_locals: Vec<HirLocal>) -> bool {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        let mut body_stmts = vec![local_decl_stmt(
            0,
            call_expr(0, HirType::String),
            HirType::String,
        )];
        body_stmts.extend(stmts);
        let body = HirBlock::new(body_stmts, sp());
        let mut user = dummy_fn("f", body, false, HirType::String);
        user.locals.push(user_local(0, HirType::String));
        for l in extra_locals {
            user.locals.push(l);
        }
        prog.push_function(user);
        compute(&mut prog);
        prog.functions[1].locals[0].owns_ffi_string
    }

    fn bool_lit() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(21),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn local_str(id: u32) -> HirExpr {
        str_expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn str_lit() -> HirExpr {
        str_expr(HirExprKind::StringLiteral(StringId::new(0)))
    }

    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), sp())
    }

    /// `return cond ? s0 : "lit";` — the owned buffer leaves the scope
    /// through a ternary branch, so `s0` must NOT be flagged (a scope-exit
    /// free would release a value the caller now owns).
    #[test]
    fn returned_via_ternary_not_flagged() {
        let ternary = str_expr(HirExprKind::Ternary(HirConditional {
            cond: Box::new(bool_lit()),
            then_expr: Box::new(local_str(0)),
            else_expr: Box::new(str_lit()),
        }));
        assert!(
            !s0_flagged_after(vec![ret(ternary)], vec![]),
            "a String returned through a ternary branch must not be freed at scope exit"
        );
    }

    /// `return s0 ?? other;` — the owned buffer leaves through the `??`
    /// left operand, so `s0` must NOT be flagged.
    #[test]
    fn returned_via_null_coalesce_not_flagged() {
        let nc = str_expr(HirExprKind::NullCoalesce(HirNullCoalesce {
            lhs: Box::new(local_str(0)),
            rhs: Box::new(str_lit()),
            branchless: false,
        }));
        assert!(
            !s0_flagged_after(vec![ret(nc)], vec![]),
            "a String returned through `??` must not be freed at scope exit"
        );
    }

    /// The function body tail is itself a ternary forwarding `s0` — the
    /// implicit return escapes it, so `s0` must NOT be flagged.
    #[test]
    fn tail_conditional_not_flagged() {
        let mut prog = HirProgram::new();
        prog.push_function(dummy_fn(
            "axle_native_cwd",
            HirBlock::new(vec![], sp()),
            true,
            HirType::String,
        ));
        let ternary = str_expr(HirExprKind::Ternary(HirConditional {
            cond: Box::new(bool_lit()),
            then_expr: Box::new(local_str(0)),
            else_expr: Box::new(str_lit()),
        }));
        let body = HirBlock::with_result(
            vec![local_decl_stmt(
                0,
                call_expr(0, HirType::String),
                HirType::String,
            )],
            ternary,
            sp(),
        );
        let mut user = dummy_fn("f", body, false, HirType::String);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            !prog.functions[1].locals[0].owns_ffi_string,
            "a String forwarded through a block-tail ternary must not be freed at scope exit"
        );
    }

    /// `let o = s0; return o;` — the rebind aliases the buffer into `o`
    /// (not itself a candidate) and returns it. `s0` must NOT be flagged, or
    /// the scope-exit free double-frees against the caller's own free.
    #[test]
    fn rebind_then_returned_not_flagged() {
        let rebind = local_decl_stmt(1, local_str(0), HirType::String);
        assert!(
            !s0_flagged_after(
                vec![rebind, ret(local_str(1))],
                vec![user_local(1, HirType::String)],
            ),
            "a String aliased into another local and returned must not be freed at scope exit"
        );
    }

    /// Negative: a candidate merely *read* inside a returned computation
    /// (`return "x" + s0`) is consumed by the concat runtime, which
    /// allocates a fresh buffer — `s0` itself does not escape and stays
    /// flagged for its scope-exit free.
    #[test]
    fn read_in_returned_concat_stays_flagged() {
        let concat = str_expr(HirExprKind::StringConcat {
            parts: vec![str_lit(), local_str(0)],
        });
        assert!(
            s0_flagged_after(vec![ret(concat)], vec![]),
            "a String read by a concat (not escaping) stays owned by this scope"
        );
    }
}
