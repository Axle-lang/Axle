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
//!   2. its initialiser is a direct `Call` to a function with
//!      `is_native == true` returning `HirType::String`,
//!   3. it is never reassigned (no `Assign`, `Compound`, or `IncDec`
//!      targeting it), and
//!   4. it is never returned by value.
//!
//! Anything beyond this would risk double-free (reassignment
//! discards the old owned pointer) or freeing a value the caller
//! now owns (return transfers ownership). A broader set demands an
//! explicit ownership-transfer analysis.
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
//! always to drop. An unresolved callee (constructor / builtin /
//! method / lambda / import — no static parameter list) is treated as
//! a move for the same conservative reason.

use axle_common::OwnershipKind;
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirStmt,
    HirStmtKind, HirType, HirTypeDef, LocalId,
};
use std::collections::HashSet;

/// Per-callee parameter ownership indexed by `FunctionId.0`, paired
/// with a class-method dispatch table indexed by `TypeId.0` (each
/// inner vec maps `MethodId.0` → `FunctionId.0`). Lets the
/// disqualifier resolve a `Call` argument's parameter ownership in
/// O(1), mirroring `hir_passes::escape::build_lookup_tables` — the
/// fact (which callee params are `own`) is the same one
/// `drop_insertion` reads, so the two passes stay in lock-step.
struct OwnershipTables {
    callee_ownership: Vec<Vec<OwnershipKind>>,
    method_fids: Vec<Vec<u32>>,
}

impl OwnershipTables {
    fn build(program: &HirProgram) -> Self {
        let callee_ownership = program
            .functions
            .iter()
            .map(|f| f.params.iter().map(|p| p.ownership).collect())
            .collect();
        let method_fids = program
            .types
            .iter()
            .map(|(_, def)| match def {
                HirTypeDef::Class { methods, .. } => methods.iter().map(|m| m.0).collect(),
                _ => Vec::new(),
            })
            .collect();
        Self {
            callee_ownership,
            method_fids,
        }
    }

    /// Resolve a call target to its `FunctionId.0`, or `None` for a
    /// target with no static parameter list (constructor / builtin /
    /// trait method / vector builtin / lambda / import).
    fn resolve_fid(&self, target: &HirCallTarget) -> Option<u32> {
        match target {
            HirCallTarget::Function(fid) => Some(fid.0),
            HirCallTarget::Method { class, method } => self
                .method_fids
                .get(class.0 as usize)
                .and_then(|m| m.get(method.0 as usize))
                .copied(),
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Lambda(_)
            | HirCallTarget::Import(_) => None,
        }
    }

    /// `true` when callee parameter `i` may take ownership of its
    /// argument — the caller must then drop the owned-FFI-string flag.
    ///
    /// A **method** call is conservatively retained: a user-class method
    /// can park a borrowed argument in a field it owns (`Box.set(v)` →
    /// `this.s = v`) with no ownership annotation to capture it. Only the
    /// stdlib collection mutators carry the precise `container_move`
    /// stamp; a user method has none, so absent a per-method retention
    /// analysis the safe reading is "assume retained". Dropping the flag
    /// leaks (safe); keeping it would let the scope-exit / per-iteration
    /// free release a pointer the callee still holds — a use-after-free
    /// (proven: a `Box` reading its stored string after a build loop).
    ///
    /// A **resolvable free-function / native** call reads the precise
    /// `own`-parameter fact (the same one `drop_insertion` reads, keeping
    /// the two passes in lock-step) — so a borrowed, non-retaining argument
    /// (`__stringByteAt`, …) stays freeable and gets its per-iteration free.
    fn arg_is_moved(&self, target: &HirCallTarget, i: usize) -> bool {
        if matches!(target, HirCallTarget::Method { .. }) {
            return true;
        }
        let Some(fid) = self.resolve_fid(target) else {
            return true;
        };
        let Some(params) = self.callee_ownership.get(fid as usize) else {
            return true;
        };
        params.get(i).map(|k| k.retains_argument()).unwrap_or(true)
    }
}

/// Collect every candidate `Local` read anywhere in `expr`'s subtree
/// into `out`. Used to disqualify a candidate whose pointer escapes
/// into a longer-lived location (an aggregate slot or a non-local
/// lvalue): the buffer would then be referenced past the scope-exit
/// `axle_string_free`, a use-after-free / double-free. Dropping the
/// flag leaks the buffer instead — a leak is safe, a dangling pointer
/// is not, so the conservative direction is always to drop.
fn collect_candidate_reads(expr: &HirExpr, candidates: &HashSet<u32>, out: &mut HashSet<u32>) {
    struct Reads<'a> {
        candidates: &'a HashSet<u32>,
        out: &'a mut HashSet<u32>,
    }
    impl HirVisit for Reads<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(LocalId(id)) = expr.kind {
                if self.candidates.contains(&id) {
                    self.out.insert(id);
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut r = Reads { candidates, out };
    r.visit_expr(expr);
}

pub(crate) fn compute(program: &mut HirProgram) {
    // Snapshot which functions are `is_native` + return `String` so
    // the per-function walk can match a `Call(Function(id))` without
    // borrowing `program` mutably during iteration.
    let native_string_fns: HashSet<u32> = program
        .functions
        .iter()
        .filter(|f| f.is_native && matches!(f.return_type, HirType::String))
        .map(|f| f.id.0)
        .collect();

    // User functions that transfer ownership of a freshly-built string to
    // their caller (stamped by `returns_owned_string`). A `let s = f(...)`
    // bound to one of these owns the buffer, exactly like a native call.
    let owned_returning_fns: HashSet<u32> = program
        .functions
        .iter()
        .filter(|f| f.returns_owned_string)
        .map(|f| f.id.0)
        .collect();

    // Per-callee parameter ownership, snapshotted once under a shared
    // borrow before the mutable per-function loop. Used to disqualify a
    // candidate moved into a callee `own` parameter.
    let ownership = OwnershipTables::build(program);

    for f in program.functions.iter_mut() {
        if f.is_native {
            continue;
        }
        annotate(f, &native_string_fns, &owned_returning_fns, &ownership);
    }
}

fn annotate(
    f: &mut HirFunction,
    native_string_fns: &HashSet<u32>,
    owned_returning_fns: &HashSet<u32>,
    ownership: &OwnershipTables,
) {
    let mut candidates: HashSet<u32> = HashSet::new();
    collect_candidates(
        &f.body,
        native_string_fns,
        owned_returning_fns,
        ownership,
        &mut candidates,
    );
    if candidates.is_empty() {
        return;
    }
    let disqualified = disqualified_locals(f, &candidates, ownership);
    for local in f.locals.iter_mut() {
        if candidates.contains(&local.id.0) && !disqualified.contains(&local.id.0) {
            local.owns_ffi_string = true;
        }
    }
}

/// Walk the body once to find every `let x : String = <native_call>()`
/// shape and record the LocalId. Catches the candidate set without
/// committing — disqualification (reassignment / return) happens in a
/// second pass.
fn collect_candidates(
    body: &axle_hir::HirBlock,
    native_string_fns: &HashSet<u32>,
    owned_returning_fns: &HashSet<u32>,
    ownership: &OwnershipTables,
    out: &mut HashSet<u32>,
) {
    struct Collector<'a> {
        native_string_fns: &'a HashSet<u32>,
        owned_returning_fns: &'a HashSet<u32>,
        ownership: &'a OwnershipTables,
        out: &'a mut HashSet<u32>,
    }
    impl<'a> HirVisit for Collector<'a> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if matches!(decl.ty, HirType::String) {
                    if let Some(init) = decl.init.as_ref() {
                        if produces_owned_string(
                            init,
                            self.native_string_fns,
                            self.owned_returning_fns,
                            self.ownership,
                        ) {
                            self.out.insert(decl.local.0);
                        }
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut c = Collector {
        native_string_fns,
        owned_returning_fns,
        ownership,
        out,
    };
    axle_hir::visitor::walk_hir_block(&mut c, body);
}

/// `true` when `expr` allocates a fresh `String` buffer this scope owns:
/// a `+` concatenation (the concat runtime always mallocs fresh), a call
/// to a native `String` shim, or a call to a user function proven to
/// transfer ownership of its result (`returns_owned_string`). The
/// disqualifier pass still excludes any such local that is reassigned or
/// returned, so the buffer is freed exactly once.
///
/// The callee is resolved through [`OwnershipTables::resolve_fid`], so a
/// static-method native (`I64::toString`, dispatched as a `Method`
/// target) is recognised exactly like a free-function shim — both own the
/// buffer they return. An unresolvable target (trait method / builtin /
/// lambda) conservatively does not qualify: a missed owned temp leaks
/// (memory-safe), never a double-free.
fn produces_owned_string(
    expr: &HirExpr,
    native_string_fns: &HashSet<u32>,
    owned_returning_fns: &HashSet<u32>,
    ownership: &OwnershipTables,
) -> bool {
    match &expr.kind {
        HirExprKind::StringConcat { .. } => true,
        HirExprKind::Call(call) => match ownership.resolve_fid(&call.target) {
            Some(fid) => native_string_fns.contains(&fid) || owned_returning_fns.contains(&fid),
            None => false,
        },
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
    ownership: &OwnershipTables,
) -> HashSet<u32> {
    struct Disqualifier<'a> {
        candidates: &'a HashSet<u32>,
        ownership: &'a OwnershipTables,
        out: HashSet<u32>,
    }
    impl<'a> HirVisit for Disqualifier<'a> {
        fn visit_block(&mut self, block: &HirBlock) {
            // A block tail (`result`) propagates its value to the
            // enclosing context — including the function body whose
            // tail becomes the implicit return. Treat any block
            // whose tail is a plain `Local(candidate)` the same as
            // an explicit `return local;`: ownership leaves the
            // scope and we must not double-free.
            if let Some(tail) = block.result.as_ref() {
                if let HirExprKind::Local(LocalId(id)) = tail.kind {
                    if self.candidates.contains(&id) {
                        self.out.insert(id);
                    }
                }
            }
            walk_hir_block(self, block);
        }
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::Return(Some(e)) = &stmt.kind {
                if let HirExprKind::Local(LocalId(id)) = e.kind {
                    if self.candidates.contains(&id) {
                        self.out.insert(id);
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
            // **`own`** parameter — or to an unresolved callee with no
            // static parameter list — is a *move*: the callee takes the
            // buffer, so flagging the local for a scope-exit
            // `axle_string_free` would risk a second free. Drop the flag
            // (leak, memory-safe), matching
            // `drop_insertion::collect_moved_out`.
            match &expr.kind {
                HirExprKind::Call(call) => {
                    for (i, arg) in call.args.iter().enumerate() {
                        if let HirExprKind::Local(LocalId(id)) = arg.kind {
                            if self.candidates.contains(&id)
                                && self.ownership.arg_is_moved(&call.target, i)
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
                _ => {}
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut d = Disqualifier {
        candidates,
        ownership,
        out: HashSet::new(),
    };
    walk_hir_function(&mut d, f);
    d.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAssignExpr, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
        HirFunction, HirLValue, HirLocal, HirNodeId, HirParameter, HirStmt, HirStmtKind,
        HirVariableDecl, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A function taking a single `String` parameter with the given
    /// ownership (`own` vs the default borrow). Pushed so its
    /// `FunctionId.0` equals its insertion index — which is what
    /// `OwnershipTables` indexes on.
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
                mutability: axle_ast::Mutability::Mutable,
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
                        HirExprKind::This,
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
}
