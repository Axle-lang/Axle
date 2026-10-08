//! Per-function "owned FFI string" analysis — stamps
//! [`axle_hir::HirLocal::owns_ffi_string`] on locals that receive a
//! malloc-backed `AxleString` from a `#[axle_native]` shim, so codegen emits the
//! `axle_string_free` of the libc buffer at function exit instead of leaking
//! every native `String`-returning result.
//!
//! ## The candidate rule
//!
//! A local is a candidate when its declaration binds a `String` to a producer
//! that allocates a fresh buffer this scope owns ([`produces_owned_string`]):
//! a `+` concatenation (the concat runtime mallocs fresh), a native `String`
//! shim, a user function proven to transfer ownership of its result
//! (`returns_owned_string`), or an `await` of a launch proven to hand its
//! `String` over (`launch_result`). The callee resolves through [`OwnershipFacts::resolve`], so a static-method native
//! (`I64::toString`) is recognised exactly like a free-function shim; an
//! unresolvable target (trait method / builtin / lambda) conservatively does
//! not qualify.
//!
//! ## The disqualifiers — which way "conservative" runs
//!
//! A candidate is **refused** the flag when it is reassigned, returned, or
//! otherwise leaves the scope, and when it is handed to a callee that retains
//! it ([`OwnedStringFacts`]'s `arg_is_moved`). Dropping the flag leaks the
//! buffer, which is memory-safe; keeping
//! it would free a buffer a second owner also releases — a double free. So the
//! analysis errs toward leaking, never toward a double free, and the stamp is
//! applied only on the remaining, provably-local candidates.
//!
//! A local declared **inside** a loop body is freed per iteration, since the
//! teardown sits in the body's scope. The async form matters for the frame: an
//! awaited `Future<String>` hands the awaiter a buffer the runtime allocated and
//! transferred to the frame slot, so without the flag that request/response
//! string never enters the frame teardown descriptor and leaks one buffer per
//! suspension.
//!
//! ## Two entry points
//!
//! [`compute`] is the read-only stamping walk, safe on a rejected HIR (the bit
//! it flips is set in the pass that does the work, so attestation and work
//! cannot drift). The array half lives behind [`compute_array_elems`], a
//! **separate** entry point because it **rewrites** release statements rather
//! than stamping a flag: the caller runs it only once the blocking checks have
//! passed.
//!
//! Submodules: [`array_elems`] (element-array candidates), [`disqualify`] (the
//! escape / reassignment gates), [`facts`] (the shared parameter-ownership
//! verdicts).

mod array_elems;
mod disqualify;
mod facts;
use std::collections::HashSet;

use disqualify::disqualified_locals;
pub(crate) use facts::OwnedStringFacts;

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind, HirType};

use super::launch_result::AwaitedValues;

pub(crate) fn compute(program: &mut HirProgram) {
    // Attestation is coupled to the work: the bit is flipped here, in the
    // pass that does it, so the two cannot drift.
    program.analyses_run.ffi_string_ownership = true;

    let facts = OwnedStringFacts::build(program);

    for f in program.iter_user_functions_mut() {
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
    collect_candidates(f, facts, &mut candidates);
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
/// `Future<String>` whose launch is proven) and record the LocalId. Catches
/// the candidate set without committing — disqualification (reassignment /
/// return) happens in a second pass.
fn collect_candidates(f: &HirFunction, facts: &OwnedStringFacts, out: &mut HashSet<u32>) {
    struct Collector<'a> {
        facts: &'a OwnedStringFacts,
        awaited: &'a AwaitedValues<'a>,
        out: &'a mut HashSet<u32>,
    }
    impl<'a> HirVisit for Collector<'a> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if matches!(decl.ty, HirType::String) {
                    if let Some(init) = decl.init.as_ref() {
                        if produces_owned_string_in(init, self.facts, self.awaited) {
                            self.out.insert(decl.local.0);
                        }
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let awaited = AwaitedValues::of(f, facts.result_proofs());
    let mut c = Collector {
        facts,
        awaited: &awaited,
        out,
    };
    axle_hir::visitor::walk_hir_block(&mut c, &f.body);
}

/// `true` when `expr` allocates a fresh `String` buffer this scope owns:
/// a `+` concatenation (the concat runtime always mallocs fresh), a call
/// to a native `String` shim, a call to a user function proven to transfer
/// ownership of its result (`returns_owned_string`), or an `await` /
/// `.timeout(ms)` of a launch proven to hand its `String` over. The
/// disqualifier pass still excludes any such local that is reassigned or
/// returned, so the buffer is freed exactly once.
///
/// The callee is resolved through [`OwnershipFacts::resolve`], so a
/// static-method native (`I64::toString`, dispatched as a `Method`
/// target) is recognised exactly like a free-function shim — both own the
/// buffer they return. An unresolvable target (trait method / builtin /
/// lambda) conservatively does not qualify: a missed owned temp leaks
/// (memory-safe), never a double-free.
///
/// Awaiting a `Future<String>` hands the awaiter the buffer its launch
/// returned — the async analogue of `let s = f()`, and owned under the same
/// proof: an `async fn : string` or a task whose target is proven to mint
/// its string, or a native `readAsync : Future<string>`. A launch whose
/// target may hand back a string someone else holds (`return self.name;`)
/// leaves the awaited value unflagged: freeing it would release the
/// holder's buffer. Here only a launch written at the `await` is followed;
/// [`collect_candidates`] follows a handle through the function's locals.
pub(crate) fn produces_owned_string(expr: &HirExpr, facts: &OwnedStringFacts) -> bool {
    produces_owned_string_in(expr, facts, &AwaitedValues::untraced(facts.result_proofs()))
}

/// [`produces_owned_string`], following an awaited handle through what
/// `awaited` knows of the function's locals.
fn produces_owned_string_in(
    expr: &HirExpr,
    facts: &OwnedStringFacts,
    awaited: &AwaitedValues<'_>,
) -> bool {
    match &expr.kind {
        HirExprKind::StringConcat { .. } => true,
        HirExprKind::Call(call) => facts
            .producers
            .call_returns_owned(&call.target, &facts.ownership),
        HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
            matches!(expr.ty, HirType::String) && awaited.awaited_owned(expr)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, FunctionId, HirAssignExpr, HirAwait, HirBlock, HirCallExpr, HirCallTarget,
        HirConditional, HirExpr, HirExprKind, HirFunction, HirLValue, HirLocal, HirNodeId,
        HirNullCoalesce, HirParameter, HirStmt, HirStmtKind, HirTypeDef, HirVariableDecl, LocalId,
        MethodId, ParamId, StringId, TypeId,
    };

    use super::*;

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

    /// A bodiless `readAsync() : Future<string>` — the runtime mints the
    /// string its future resolves to. Pushed first, so it is `FunctionId(0)`.
    fn future_string_shim() -> HirFunction {
        dummy_fn(
            "readAsync",
            HirBlock::new(vec![], sp()),
            true,
            HirType::Future(Box::new(HirType::String)),
        )
    }

    /// `await <future>` resolving to a `String`.
    fn await_of(future: HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(30),
            sp(),
            HirType::String,
            HirExprKind::Await(HirAwait {
                future: Box::new(HirExpr::new(
                    HirNodeId::new(31),
                    sp(),
                    HirType::Future(Box::new(HirType::String)),
                    future,
                )),
                unwind: Default::default(),
            }),
        )
    }

    /// `await readAsync()` — the shim at `FunctionId(0)`.
    fn await_str_expr() -> HirExpr {
        await_of(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }))
    }

    /// `let s : String = await readAsync();` — never reassigned, never
    /// returned. The runtime allocates the buffer and transfers it to the
    /// awaiter, so the scope owns it and MUST be flagged for the frame
    /// teardown free (else the awaited request/response string leaks one
    /// buffer per suspension).
    #[test]
    fn flags_owned_await_string() {
        let mut prog = HirProgram::new();
        prog.push_function(future_string_shim());
        let body = HirBlock::new(
            vec![local_decl_stmt(0, await_str_expr(), HirType::String)],
            sp(),
        );
        let mut user = dummy_fn("handle", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            prog.functions[1].locals[0].owns_ffi_string,
            "an awaited String is owned by the awaiting scope and must be freed at frame teardown"
        );
    }

    /// A handle that names no launch this function can see — here a value
    /// of no producer at all — may resolve to a string its real owner still
    /// holds (a task returning `self.name`), so the awaited value is left
    /// unflagged: a leak, never the holder's buffer freed under it.
    #[test]
    fn await_of_an_unproven_handle_is_not_flagged() {
        let mut prog = HirProgram::new();
        let awaited = await_of(HirExprKind::StringLiteral(StringId::new(0)));
        let body = HirBlock::new(vec![local_decl_stmt(0, awaited, HirType::String)], sp());
        let mut user = dummy_fn("handle", body, false, HirType::Unit);
        user.locals.push(user_local(0, HirType::String));
        prog.push_function(user);
        compute(&mut prog);
        assert!(
            !prog.functions[0].locals[0].owns_ffi_string,
            "an awaited String whose launch proves nothing must not be freed by the awaiter"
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
        prog.push_function(future_string_shim());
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
            !prog.functions[1].locals[0].owns_ffi_string,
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
        prog.push_function(future_string_shim());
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
            !prog.functions[1].locals[0].owns_ffi_string,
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
                    bytes: AccessBytes::default(),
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
        // `self_param` and `consumer_fn` both mint id 0, so the inserted receiver would
        // share an id with the value parameter; real HIR gives each parameter its own id,
        // so the fixture has to be well-formed for the test to mean anything.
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
                        bytes: AccessBytes::default(),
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
