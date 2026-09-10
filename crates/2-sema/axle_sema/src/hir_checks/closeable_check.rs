//! Resource local-leak check (**E0511**).
//!
//! A local whose declared type implements [`CLOSEABLE_TRAIT_NAME`] owns
//! something that must be released — a file descriptor, a socket, a mutex
//! guard. [`CLOSEABLE_RELEASE_METHOD`] is the release, and a function that
//! creates such a local and never calls it leaks the resource.
//!
//! Both names are **reserved by the language**, the way `AutoCloseable` is in
//! Java, which is why this file holds them rather than discovering them: the
//! trait ships with the runtime and a type opts in by implementing it. That
//! the runtime's declaration still spells them this way is pinned by
//! `the_reserved_closeable_contract_is_declared_as_written`, because a rename
//! that kept the stdlib consistent would leave this check finding nothing, in
//! silence.
//!
//! Both routes to the contract are covered — a class synthesised from standard
//! library metadata, and one declared in user code that resolves the trait by
//! name — and
//! `tests/samples/compile_fail/ownership/resource_local_not_released.axle`
//! pins both, because nothing else notices this check going quiet.
//!
//! The walker is intentionally conservative — any visible release call OR a
//! `return local` (ownership transfer to the caller) clears the local.
//!
//! A **stdlib handle class with a registered teardown** is not tracked at all:
//! `drop_insertion` stamps one scope-exit `CloseStdlibHandle` on the sole
//! owner of the handle and collapses every alias onto it, so the resource is
//! released and the premise above does not hold. The skip is keyed on the
//! registered teardown rather than on being a handle class, because one
//! *without* a release method is deliberately left un-torn-down — a leak, never
//! a double-free, since a handle is a shared `i64` — and is exactly the case
//! this check should still report.
//! Parameters are never tracked: the caller passed the handle in and stays
//! responsible for releasing it (the borrowed-handle convention).
//!
//! Two shapes are out of scope, and both are silent rather than wrong:
//!
//! - **Branch-aware analysis.** A release on one branch and not the other
//!   clears the local. The lattice machinery in `ownership::flow` is what would
//!   sharpen it, once a real false-positive is observed to aim at.
//! - **A resource stored in a struct field or a global.** Only locals are
//!   tracked, so a resource that escapes into one is not this check's business.

use std::collections::{HashMap, HashSet};

use axle_common::abi;
use axle_hir::naming::{CLOSEABLE_RELEASE_METHOD, CLOSEABLE_TRAIT_NAME};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{naming, visitor, HirTypeDef};
use axle_hir::{
    HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind, LocalId,
    TypeId,
};

use super::harness;
use crate::error::SemanticError;

/// Diagnostic span paired with the binding name — kept in declaration
/// order so the final emission produces stable output.
struct Tracked {
    name: String,
    span: axle_diagnostics::Span,
}

/// Run the Closeable-leak check on every user function.
///
/// Off while the stdlib compiles itself, and that is a claim about the
/// stdlib's own `Closeable`s rather than a licence: `ByteArrayOutputStream`
/// and its kin hold no OS handle and their `close()` has an empty body, so a
/// local one that is never closed releases its buffer through the destructor
/// like any other object. Held to this check they would need a `close()` call
/// that does nothing, written only to satisfy the checker.
///
/// The seam is the program's provenance ([`HirProgram::is_stdlib_build`]), not
/// the `!`/`?` model: that model is now the same on both sides, so reading it
/// here would turn this check on over the stdlib as a side effect of a
/// decision about exceptions.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    if program.is_stdlib_build {
        return;
    }
    let Some(closeable_id) = lookup_closeable_trait(program) else {
        // The reserved trait lives in the runtime metadata. If sema never had
        // to synthesise it — no user class names it in `implements`, no stdlib
        // class brought it in transitively — there is nothing to check.
        return;
    };
    harness::for_each_user_function(program, errors, |f, errors| {
        check_function(program, closeable_id, f, errors);
    });
}

/// The reserved [`CLOSEABLE_TRAIT_NAME`] trait, if this program carries it.
fn lookup_closeable_trait(program: &HirProgram) -> Option<TypeId> {
    program.types.iter().find_map(|(id, def)| match def {
        HirTypeDef::Trait { name, .. } if name == CLOSEABLE_TRAIT_NAME => Some(*id),
        _ => None,
    })
}

fn check_function(
    program: &HirProgram,
    closeable_id: TypeId,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let mut tracked: HashMap<LocalId, Tracked> = HashMap::new();
    for l in &f.locals {
        // A binding the compiler wrote is not a binding the user can
        // close. `expr catch e { … }` in value position desugars to
        // `{ let __catch_tmp : T; try { __catch_tmp = … } catch { … };
        // __catch_tmp }`, and the temp is neither closed nor returned —
        // it hands its value to the `let` the user *did* write, which is
        // tracked here and carries the obligation. Tracking the temp as
        // well reported the same resource twice, the second time under a
        // name that exists nowhere in the source and in a diagnostic
        // whose "call `__catch_tmp.close()`" hint cannot be followed.
        //
        // The cost is named: a fallible resource whose value is
        // *discarded* (`open() catch e { … };` as a statement) is no
        // longer reported, because the only binding holding it is the
        // temp. That is this check's standing trade — it under-reports
        // rather than name something the author cannot act on.
        if naming::is_internal(&l.name) {
            continue;
        }
        if let Some(class) = l.ty.peel_class_id() {
            // A stdlib **handle** class whose release method is registered is
            // torn down by the compiler: `drop_insertion` stamps a single
            // scope-exit `CloseStdlibHandle` on the sole owner of the handle,
            // collapsing every alias onto it. The resource is released, so the
            // premise of this check — that a local never closed is a local
            // that leaks — does not hold, and the diagnostic would ask the
            // author to write a call the compiler already emits.
            //
            // Keyed on the registered teardown rather than on "is a handle
            // class", because a handle class *without* one is left
            // un-torn-down on purpose (a leak, never a double-free) and is
            // exactly the case this check should still report.
            if program.stdlib_handle_teardown(class).is_some() {
                continue;
            }
            if program.class_implements(class, closeable_id) {
                tracked.insert(
                    l.id,
                    Tracked {
                        name: l.name.clone(),
                        span: l.span,
                    },
                );
            }
        }
    }
    if tracked.is_empty() {
        return;
    }
    let mut visitor = CloseableVisitor {
        program,
        tracked: &tracked,
        closed: Default::default(),
    };
    walk_hir_block(&mut visitor, &f.body);
    let mut closed = visitor.closed;
    // An implicit tail-return (`fn open(): File { ...; f }`) transfers the
    // resource to the caller exactly like an explicit `return f;`. That tail
    // lives in `f.body.result`, which `walk_hir_block` routes through
    // `visit_expr` (which only observes `close()` calls) — never through the
    // `Return`-clearing `visit_stmt`. Clear it here so the transfer is honoured
    // on both return forms. Only the function's own result counts: a nested
    // block-expression tail aliases into an enclosing binding, it does not
    // return out of the frame.
    if let Some(result) = &f.body.result {
        if let Some(local_id) = receiver_local_id(result) {
            if tracked.contains_key(&local_id) {
                closed.insert(local_id);
            }
        }
    }
    // Emit in declaration order — `f.locals` is the source-order
    // store, so iterating it produces stable diagnostics.
    for l in &f.locals {
        if let Some(t) = tracked.get(&l.id) {
            if !closed.contains(&l.id) {
                errors.push(SemanticError::closeable_not_closed(&t.name, t.span));
            }
        }
    }
}

/// Peel the receiver of a method call down to the addressed local —
/// strips `Cast` / pointer-coercion wrappers so `borrowed_local.close()`
/// still surfaces the local id.
fn receiver_local_id(expr: &HirExpr) -> Option<LocalId> {
    let mut cur = expr;
    loop {
        match &cur.kind {
            HirExprKind::Local(id) => return Some(*id),
            HirExprKind::Cast(c) => cur = &c.expr,
            _ => return None,
        }
    }
}

struct CloseableVisitor<'a> {
    program: &'a HirProgram,
    tracked: &'a HashMap<LocalId, Tracked>,
    closed: HashSet<LocalId>,
}

impl<'a> CloseableVisitor<'a> {
    fn observe_call(&mut self, call: &axle_hir::HirCallExpr) {
        let HirCallTarget::Method { class, method } = &call.target else {
            return;
        };
        let Some(receiver) = call.args.first() else {
            return;
        };
        let Some(local_id) = receiver_local_id(receiver) else {
            return;
        };
        if !self.tracked.contains_key(&local_id) {
            return;
        }
        // Resolve the method to its `HirFunction` via the canonical positional
        // resolver, then match its final segment against the name the resource
        // trait's own contract gave the release — never a name this file holds.
        let Some(fn_def) = self.program.resolve_method(*class, *method) else {
            return;
        };
        if method_name_is(&fn_def.name, CLOSEABLE_RELEASE_METHOD) {
            self.closed.insert(local_id);
        }
    }
}

/// `true` iff the method name names `member`, in any form a body carries: the
/// dotted user form `Class.member`, the bare source spelling (a synthesised
/// stdlib method keeps its source name, the FFI symbol living in `link_name`),
/// or a legacy FFI-mangled `__axle_stdlib_..._member`.
///
/// `member` is [`CLOSEABLE_RELEASE_METHOD`]. Linking an implementation to its
/// contract by name is the language's own rule — it is how `trait_conformance`
/// matches every trait — and here that name is reserved.
///
/// Nothing here matches a *suffix* of a name the author chose. Splitting on
/// `'_'` and taking the trailing segment would read `force_close` /
/// `auto_close` / `pre_close` as the contract's own `close`, which silently
/// whitens a genuine resource leak (E0511) — the worst direction for this
/// check, since the diagnostic simply stops appearing. So the `'_'` reading is
/// admitted only for a name carrying the [`abi`] mangling prefix, which is what
/// the legacy form is and what no author writes.
fn method_name_is(qualified: &str, member: &str) -> bool {
    match qualified.rsplit_once(naming::LLVM_SEP) {
        // Dotted user form `Class.method`: the segment after the separator is
        // the exact method name — no re-split on '_'.
        Some((_, m)) => m == member,
        // Bare source spelling (`close`), or the legacy FFI-mangled form whose
        // prefix is what entitles it to the trailing-segment reading.
        None => {
            qualified == member
                || (is_ffi_mangled(qualified)
                    && qualified.rsplit_once('_').is_some_and(|(_, m)| m == member))
        }
    }
}

/// Whether `name` is a symbol the FFI mangler produced rather than a name an
/// author wrote — the three `__axle_*_` families of [`abi`].
///
/// Read off the shared prefix constants and not off a `__` test: an author's
/// `__close` is internal, not mangled, and the trailing-segment reading must
/// not reach it.
fn is_ffi_mangled(name: &str) -> bool {
    [
        abi::stdlib_symbol::PREFIX,
        abi::runtime_symbol::PREFIX,
        abi::crate_symbol::PREFIX,
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

impl<'a> HirVisit for CloseableVisitor<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // `return local` transfers ownership to the caller — treat
        // the local as closed at this point. We still recurse into
        // the expression in case it carries something exotic.
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            if let Some(local_id) = receiver_local_id(e) {
                if self.tracked.contains_key(&local_id) {
                    self.closed.insert(local_id);
                }
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            self.observe_call(c);
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::stdlib_symbol;
    use axle_hir::SlotClass;

    use super::*;
    use crate::error::ErrorCode;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirField, HirFunction, HirFunctionKind, HirLocal,
        HirNodeId, HirParameter, HirStmt, HirStmtKind, HirTraitMethod, HirType, HirTypeDef,
        MethodId, ParamId, TypeId, Visibility,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// Build a program with:
    ///   * an `trait Closeable { close() }` at index 0,
    ///   * a `class File implements Closeable` with a `close` method
    ///     (`File.close` at function index 0),
    ///   * a single user function `f` whose body is `body_stmts` and
    ///     whose locals are `locals`.
    fn program_with_user_fn(body_stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> HirProgram {
        let mut prog = HirProgram::default();
        // The leak check runs on a user program — `is_stdlib_build` false,
        // which is `HirProgram::default()`'s value. Asserted rather than set,
        // so the harness still names the side of the seam it builds.
        assert!(!prog.is_stdlib_build);

        // Trait Closeable — index 0.
        let close_member = HirTraitMethod {
            name: "close".to_string(),
            params: vec![],
            return_type: HirType::Unit,
            throws: vec![],
            span: sp(),
            has_default: false,
        };
        let closeable_id = prog.add_type(HirTypeDef::Trait {
            name: CLOSEABLE_TRAIT_NAME.to_string(),
            methods: vec![close_member],
            extends: vec![],
            span: sp(),
        });

        // Method body for File.close — index 0 in functions, name
        // uses LLVM_SEP so `method_name_is(name, "close")` matches.
        let close_fn = HirFunction {
            name: format!("File{}close", naming::LLVM_SEP),
            kind: HirFunctionKind::Method {
                class: TypeId::new(1),
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter {
                ownership: Default::default(),
                ..HirParameter::self_param(TypeId::new(1), sp())
            }],
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        };
        let close_fid = prog.push_function(close_fn);

        // Class File implements Closeable.
        prog.add_type(HirTypeDef::Class {
            name: "File".into(),
            base: None,
            traits: vec![closeable_id],
            fields: vec![HirField {
                name: "handle".into(),
                ty: HirType::I32,
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: vec![close_fid],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });

        // User function `f` — body + locals supplied by the caller.
        let user_fn = HirFunction {
            id: FunctionId::new(1),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            body: HirBlock::new(body_stmts, sp()),
            locals,
            span: sp(),
            ..Default::default()
        };
        prog.push_function(user_fn);
        prog
    }

    fn file_local(id: u32, name: &str) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: name.to_string(),
            ty: HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
            span: sp(),
            slot_class: SlotClass::default(),
            owns_ffi_string: false,
            static_buf_count: None,
            load_nonnull: false,
            ..Default::default()
        }
    }

    fn local_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn close_call_on(local_id: u32) -> HirExpr {
        let recv = local_expr(
            local_id,
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
        );
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Method {
                    class: TypeId::new(1),
                    method: MethodId::new(0),
                },
                args: vec![recv],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn run(prog: &HirProgram) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check(prog, &mut errors);
        errors
    }

    #[test]
    fn closeable_local_not_closed_emits_e0511() {
        let prog = program_with_user_fn(vec![], vec![file_local(0, "f")]);
        let errs = run(&prog);
        assert_eq!(errs.len(), 1, "{:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0511);
    }

    #[test]
    fn closeable_local_closed_is_clean() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(close_call_on(0)),
            sp(),
        )];
        let prog = program_with_user_fn(stmts, vec![file_local(0, "f")]);
        assert!(run(&prog).is_empty());
    }

    #[test]
    fn closeable_local_returned_is_clean() {
        // `return f` transfers ownership; the caller is now
        // responsible for closing.
        let ret_expr = local_expr(
            0,
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
        );
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(ret_expr)), sp())];
        let prog = program_with_user_fn(stmts, vec![file_local(0, "f")]);
        assert!(run(&prog).is_empty());
    }

    /// An implicit tail-return (`fn open(): File { ...; f }`) transfers the
    /// resource to the caller exactly like `return f;`. The tail lives in
    /// `body.result`, which the walker routes through `visit_expr` (never the
    /// `Return`-clearing `visit_stmt`); before the fix the local was never
    /// cleared and a false E0511 fired on idiomatic ownership-transferring
    /// code.
    #[test]
    fn closeable_local_returned_as_tail_expr_is_clean() {
        let mut prog = program_with_user_fn(vec![], vec![file_local(0, "f")]);
        let tail = local_expr(
            0,
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
        );
        // `program_with_user_fn` pushes the user function last (the `File.close`
        // method is index 0); park a bare `f` in its tail-expression slot.
        let user_fn = prog
            .functions
            .last_mut()
            .expect("program_with_user_fn always pushes the user function");
        user_fn.body.result = Some(Box::new(tail));
        let errs = run(&prog);
        assert!(
            errs.is_empty(),
            "tail-returned Closeable must not leak: {:?}",
            errs
        );
    }

    #[test]
    fn non_closeable_local_is_clean() {
        // A plain `i32` local — no Closeable in sight.
        let plain = HirLocal {
            id: LocalId::new(0),
            name: "n".into(),
            ty: HirType::I32,
            span: sp(),
            slot_class: SlotClass::default(),
            owns_ffi_string: false,
            static_buf_count: None,
            load_nonnull: false,
            ..Default::default()
        };
        let prog = program_with_user_fn(vec![], vec![plain]);
        assert!(run(&prog).is_empty());
    }

    /// Build the same program as `program_with_user_fn`, but the `File`
    /// method registered at index 0 is named `File.<method_name>` instead
    /// of `File.close`. Used to verify that a call to a user method whose
    /// name merely *ends in* `_close` (e.g. `pre_close`) does not whiten
    /// the leak tracking.
    fn program_with_named_method(
        method_name: &str,
        body_stmts: Vec<HirStmt>,
        locals: Vec<HirLocal>,
    ) -> HirProgram {
        let mut prog = HirProgram::default();
        assert!(!prog.is_stdlib_build);

        let close_member = HirTraitMethod {
            name: "close".to_string(),
            params: vec![],
            return_type: HirType::Unit,
            throws: vec![],
            span: sp(),
            has_default: false,
        };
        let closeable_id = prog.add_type(HirTypeDef::Trait {
            name: CLOSEABLE_TRAIT_NAME.to_string(),
            methods: vec![close_member],
            extends: vec![],
            span: sp(),
        });

        let method_fn = HirFunction {
            name: naming::llvm_name("File", method_name),
            kind: HirFunctionKind::Method {
                class: TypeId::new(1),
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter {
                ownership: Default::default(),
                ..HirParameter::self_param(TypeId::new(1), sp())
            }],
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        };
        let method_fid = prog.push_function(method_fn);

        prog.add_type(HirTypeDef::Class {
            name: "File".into(),
            base: None,
            traits: vec![closeable_id],
            fields: vec![HirField {
                name: "handle".into(),
                ty: HirType::I32,
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: vec![method_fid],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });

        let user_fn = HirFunction {
            id: FunctionId::new(1),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            body: HirBlock::new(body_stmts, sp()),
            locals,
            span: sp(),
            ..Default::default()
        };
        prog.push_function(user_fn);
        prog
    }

    /// As [`program_with_named_method`], but the method is registered under a
    /// **bare** name — no [`LLVM_SEP`] — which is the form a synthesised stdlib
    /// method carries and the one the trailing-`_` reading applies to.
    fn program_with_bare_named_method(
        method_name: &str,
        body_stmts: Vec<HirStmt>,
        locals: Vec<HirLocal>,
    ) -> HirProgram {
        let mut prog = program_with_named_method(method_name, body_stmts, locals);
        let m = prog
            .functions
            .first_mut()
            .expect("program_with_named_method pushes the method first");
        m.name = method_name.to_string();
        prog
    }

    /// A user method named `pre_close` (dotted `File.pre_close`) is NOT
    /// the `Closeable` contract's `close()`. Calling it must leave the
    /// resource tracked, so the un-closed local still leaks (E0511). The
    /// old `'_'`-fallback whitened this name and hid the leak.
    #[test]
    fn closeable_local_with_unrelated_close_suffix_method_still_leaks() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(close_call_on(0)),
            sp(),
        )];
        let prog = program_with_named_method("pre_close", stmts, vec![file_local(0, "f")]);
        let errs = run(&prog);
        assert_eq!(errs.len(), 1, "{:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0511);
    }

    /// The exact contract method `File.close` clears tracking — the
    /// positive counterpart proving the tightened match still accepts
    /// the real `close()`.
    #[test]
    fn closeable_local_with_exact_close_method_is_clean() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(close_call_on(0)),
            sp(),
        )];
        let prog = program_with_named_method("close", stmts, vec![file_local(0, "f")]);
        assert!(run(&prog).is_empty());
    }

    #[test]
    fn multiple_closeables_each_checked() {
        // Close `f0` but not `f1` — exactly one diagnostic, naming `f1`.
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(close_call_on(0)),
            sp(),
        )];
        let prog = program_with_user_fn(stmts, vec![file_local(0, "f0"), file_local(1, "f1")]);
        let errs = run(&prog);
        assert_eq!(errs.len(), 1, "{:?}", errs);
        assert!(errs[0].message.contains("f1"), "{:?}", errs[0]);
    }

    /// The same trap one spelling over. A method whose name carries no
    /// separator — the form a synthesised stdlib method keeps — used to reach
    /// the trailing-`_` reading, so a `force_close` matched the contract's
    /// `close` and quietly cleared the local. The dotted form was guarded and
    /// tested; this one was neither.
    #[test]
    fn closeable_local_with_bare_close_suffix_method_still_leaks() {
        for name in ["force_close", "auto_close", "pre_close"] {
            let stmts = vec![HirStmt::new(
                HirStmtKind::Expression(close_call_on(0)),
                sp(),
            )];
            let prog = program_with_bare_named_method(name, stmts, vec![file_local(0, "f")]);
            let errs = run(&prog);
            assert_eq!(
                errs.len(),
                1,
                "`{name}` is not the contract's close: {errs:?}"
            );
            assert_eq!(errs[0].code, ErrorCode::E0511);
        }
    }

    /// And the bare contract spelling still clears it — the half that keeps the
    /// tightening from turning every synthesised `close()` into a false E0511.
    #[test]
    fn closeable_local_with_bare_close_method_is_clean() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(close_call_on(0)),
            sp(),
        )];
        let prog = program_with_bare_named_method("close", stmts, vec![file_local(0, "f")]);
        assert!(
            run(&prog).is_empty(),
            "a bare `close` is the contract's own"
        );
    }

    /// The legacy FFI-mangled form keeps its trailing-segment reading: its
    /// prefix is what entitles it to one, and no author writes that prefix.
    #[test]
    fn closeable_local_with_ffi_mangled_close_is_clean() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(close_call_on(0)),
            sp(),
        )];
        let mangled = format!("{}io_File_close", stdlib_symbol::PREFIX);
        let prog = program_with_bare_named_method(&mangled, stmts, vec![file_local(0, "f")]);
        assert!(run(&prog).is_empty(), "the mangled release still clears");
    }

    /// A stdlib handle class with a registered release method is torn down by
    /// the compiler — `drop_insertion` stamps one scope-exit
    /// `CloseStdlibHandle` on the sole owner and collapses every alias onto
    /// it. The premise of this check does not hold there, and the diagnostic
    /// would ask the author to write the call the compiler already emits.
    #[test]
    fn handle_class_with_a_registered_teardown_is_not_reported() {
        let mut prog = program_with_user_fn(vec![], vec![file_local(0, "f")]);
        assert_eq!(run(&prog).len(), 1, "the same local, before registration");

        prog.add_stdlib_handle_teardown(TypeId::new(1), FunctionId::new(0));
        assert!(
            run(&prog).is_empty(),
            "a local the compiler closes is not a local that leaks"
        );
    }

    /// And the skip is keyed on the *registered teardown*, not on being a
    /// handle class: one with no release method is deliberately left
    /// un-torn-down (a leak, never a double-free, since a handle is a shared
    /// `i64`), which is exactly the case that must still be reported.
    #[test]
    fn handle_class_without_a_teardown_is_still_reported() {
        let mut prog = program_with_user_fn(vec![], vec![file_local(0, "f")]);
        prog.stdlib_handle_classes.insert(TypeId::new(1));
        let errs = run(&prog);
        assert_eq!(errs.len(), 1, "{:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0511);
    }
}
