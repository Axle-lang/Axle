//! Resource local-leak check (**E0511**).
//!
//! A local whose declared type implements [`CLOSEABLE_TRAIT_NAME`] owns
//! something that must be released — a file descriptor, a socket, a mutex
//! guard. [`CLOSEABLE_RELEASE_METHOD`] is the release; a function that creates
//! such a local and never calls it leaks the resource.
//!
//! Both names are **reserved by the language**, so this file holds them rather
//! than discovering them. A runtime rename that kept the stdlib consistent
//! would leave this check finding nothing, in silence, which
//! `the_reserved_closeable_contract_is_declared_as_written` pins.
//!
//! A class synthesised from stdlib metadata and one declared in user code are
//! both covered, and
//! `tests/samples/compile_fail/ownership/resource_local_not_released.axle`
//! pins both.
//!
//! Conservative: any visible release call, or a `return local` (ownership
//! transfer), clears the local.
//!
//! A **stdlib handle class with a registered teardown** is not tracked:
//! `drop_insertion` stamps one scope-exit `CloseStdlibHandle` on the sole owner
//! and collapses every alias onto it. The skip is keyed on the registered
//! teardown, not on being a handle class: one *without* a release is left
//! un-torn-down on purpose (a leak, never a double free) and is the case to
//! report.
//!
//! Parameters are never tracked: the caller keeps the duty to release. Nor is a
//! local bound to a call whose result is a view of one of its arguments
//! (`let r = self.pick();` over an accessor returning a field): the storage
//! belongs to whoever owns the field, and a call that hands back a fresh object
//! (`make()`) is still tracked.
//!
//! Out of scope, silently: **branch-aware analysis** (a release on one branch
//! clears the local; `ownership::flow` would sharpen it) and **a resource stored
//! in a struct field or a global** (only locals are tracked).

use std::collections::{HashMap, HashSet};

use axle_common::abi;
use axle_hir::naming::{CLOSEABLE_RELEASE_METHOD, CLOSEABLE_TRAIT_NAME};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{
    naming, visitor, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram,
    HirStmt, HirStmtKind, HirTypeDef, LocalId, TypeId,
};
use axle_hir_facts::place::result_sources::ResultSources;

use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Diagnostic span paired with the binding name — kept in declaration
/// order so the final emission produces stable output.
struct Tracked {
    name: String,
    span: axle_diagnostics::Span,
}

/// Run the Closeable-leak check on every user function.
///
/// Off while the stdlib compiles itself: `ByteArrayOutputStream` and its kin
/// hold no OS handle, their `close()` is empty, and a never-closed local
/// releases its buffer through the destructor. The seam is the program's
/// provenance ([`HirProgram::is_stdlib_build`]), not the `!`/`?` model, which
/// would tie this check to a decision about exceptions.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    if program.is_stdlib_build {
        return;
    }
    let Some(closeable_id) = lookup_closeable_trait(program) else {
        // Absent unless some class named it or brought it in transitively.
        return;
    };
    // Built after the early exits: most programs never reach it. The schedule
    // runs this row on `(program, errors)` alone, so it cannot share the table
    // `ownership::check` builds.
    let sources = ResultSources::of_program(program);
    harness::for_each_user_function(program, errors, |f, errors| {
        check_function(program, &sources, closeable_id, f, errors);
    });
}

/// The locals a function binds to a call whose result is a view of one of the
/// call's arguments (`let r = self.pick();`).
///
/// Such a local holds storage another owner keeps, so it carries no release
/// duty. Unresolved callees answer with every storage-naming argument, which
/// widens the set: a missed leak, never a false refusal.
struct ViewBindings<'a> {
    program: &'a HirProgram,
    sources: &'a ResultSources,
    locals: HashSet<LocalId>,
}

impl<'a> ViewBindings<'a> {
    fn of_body(program: &'a HirProgram, sources: &'a ResultSources, body: &HirBlock) -> Self {
        let mut bindings = ViewBindings {
            program,
            sources,
            locals: HashSet::new(),
        };
        walk_hir_block(&mut bindings, body);
        bindings
    }
}

impl HirVisit for ViewBindings<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let init = decl.init.as_ref().map(HirExpr::peel_casts);
            if let Some(HirExprKind::Call(call)) = init.map(|e| &e.kind) {
                let names_argument = !self
                    .sources
                    .named_arguments(self.program, call, &decl.ty)
                    .is_empty();
                if names_argument {
                    self.locals.insert(decl.local);
                }
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }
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
    sources: &ResultSources,
    closeable_id: TypeId,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let mut tracked: HashMap<LocalId, Tracked> = HashMap::new();
    for l in &f.locals {
        // A local the compiler minted has no binding of the author's to close:
        // `expr catch e` desugars to one the author cannot name, and an inline
        // `new Wrapper(new Stream())` parks its stream in an ownership temporary
        // that `drop_insertion` releases at scope exit.
        if naming::is_compiler_temporary(&l.name) {
            continue;
        }
        if let Some(class) = l.ty.peel_class_id() {
            // The compiler already emits the release; see the module doc for why
            // this is keyed on the registered teardown.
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
    let views = ViewBindings::of_body(program, sources, &f.body);
    tracked.retain(|id, _| !views.locals.contains(id));
    if tracked.is_empty() {
        return;
    }
    let mut visitor = CloseableVisitor {
        program,
        tracked: &tracked,
        closed: Default::default(),
    };
    walk_hir_block(&mut visitor, &f.body);

    // An implicit tail-return transfers the resource like `return f;` but lives
    // in `f.body.result`, which the walker never routes through the
    // `Return`-clearing `visit_stmt`. Only the function's own result counts.
    if let Some(result) = &f.body.result {
        visitor.release_if_tracked(result);
    }
    let closed = visitor.closed;

    // `f.locals` is source-ordered, so the output is stable.
    for l in &f.locals {
        if let Some(t) = tracked.get(&l.id) {
            if !closed.contains(&l.id) {
                errors.push(SemanticError::closeable_not_closed(&t.name, t.span));
            }
        }
    }
}

struct CloseableVisitor<'a> {
    program: &'a HirProgram,
    tracked: &'a HashMap<LocalId, Tracked>,
    closed: HashSet<LocalId>,
}

impl<'a> CloseableVisitor<'a> {
    /// Clears the tracked local `expr` reads, through casts: the resource is
    /// handed to the caller, so the release is no longer this function's duty.
    fn release_if_tracked(&mut self, expr: &HirExpr) {
        if let Some(local_id) = expr.peel_casts().reads_local() {
            if self.tracked.contains_key(&local_id) {
                self.closed.insert(local_id);
            }
        }
    }

    fn observe_call(&mut self, call: &axle_hir::HirCallExpr) {
        let HirCallTarget::Method { class, method } = &call.target else {
            return;
        };
        let Some(receiver) = call.args.first() else {
            return;
        };
        let Some(local_id) = receiver.peel_casts().reads_local() else {
            return;
        };
        if !self.tracked.contains_key(&local_id) {
            return;
        }
        // Match against the name the trait's own contract gave the release.
        let Some(fn_def) = self.program.resolve_method(*class, *method) else {
            return;
        };
        if method_name_is(&fn_def.name, CLOSEABLE_RELEASE_METHOD) {
            self.closed.insert(local_id);
        }
    }
}

/// Whether the method name names `member` ([`CLOSEABLE_RELEASE_METHOD`]) in any
/// form a body carries: the dotted `Class.member`, the bare source spelling, or
/// a compiler-mangled `__axle_stdlib_..._member`.
///
/// Never a *suffix* of an author's name: reading `force_close` as the
/// contract's `close` would whiten a genuine leak, the worst direction for this
/// check. The `'_'` reading is admitted only under the [`abi`] mangling prefix,
/// which no author writes.
fn method_name_is(qualified: &str, member: &str) -> bool {
    match qualified.rsplit_once(naming::LLVM_SEP) {
        // Dotted user form: the segment after the separator is exact.
        Some((_, m)) => m == member,
        // Bare spelling, or the FFI-mangled form entitled to the trailing segment.
        None => {
            qualified == member
                || (is_ffi_mangled(qualified)
                    && qualified.rsplit_once('_').is_some_and(|(_, m)| m == member))
        }
    }
}

/// Whether `name` came from the FFI mangler (the three `__axle_*_` families of
/// [`abi`]). Read off the prefix constants, not a `__` test: an author's
/// `__close` must not get the trailing-segment reading.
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
        // `return local` transfers ownership; still recurse into the expression.
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.release_if_tracked(e);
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
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirField, HirFunction, HirFunctionKind, HirLocal,
        HirNodeId, HirParameter, HirStmt, HirStmtKind, HirTraitMethod, HirType, HirTypeDef,
        MethodId, ParamId, SlotClass, TypeId, Visibility,
    };

    use super::*;
    use crate::error::ErrorCode;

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
            receiver: None,
            params: vec![],
            return_type: HirType::Unit,
            throws: vec![],
            span: sp(),
            has_default: false,
        };
        let closeable_id = prog.add_type(HirTypeDef::Trait {
            name: CLOSEABLE_TRAIT_NAME.to_string(),
            type_params: vec![],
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

    /// An inline stream handed to a wrapper lives in an ownership temporary the
    /// author never wrote; the wrapper owns it, so there is nothing to report.
    #[test]
    fn test_closeable_ownership_temporary_is_not_tracked() {
        for name in [
            naming::own_argument_temp(LocalId::new(0)),
            naming::own_discarded_temp(LocalId::new(0)),
            naming::own_tail_temp(LocalId::new(0)),
        ] {
            let prog = program_with_user_fn(vec![], vec![file_local(0, &name)]);
            assert!(run(&prog).is_empty(), "{name}");
        }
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
            receiver: None,
            params: vec![],
            return_type: HirType::Unit,
            throws: vec![],
            span: sp(),
            has_default: false,
        };
        let closeable_id = prog.add_type(HirTypeDef::Trait {
            name: CLOSEABLE_TRAIT_NAME.to_string(),
            type_params: vec![],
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
    /// separator — the form a synthesised stdlib method keeps — must not reach
    /// the trailing-`_` reading, or a `force_close` matches the contract's
    /// `close` and quietly clears the local. The dotted form is guarded and
    /// tested; this one is neither.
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

    /// The FFI-mangled form keeps its trailing-segment reading: its prefix is
    /// what entitles it to one, and no author writes that prefix.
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

    /// The stdlib build owns its own resources and is checked by its own program
    /// shape; the same unclosed local is not reported there.
    #[test]
    fn test_closeable_check_skips_a_stdlib_build() {
        let mut prog = program_with_user_fn(vec![], vec![file_local(0, "f")]);
        prog.is_stdlib_build = true;
        assert!(run(&prog).is_empty());
    }

    /// `Closeable` reaches a subclass through its base, so a local of the subclass
    /// is a resource the rule tracks exactly as it tracks the base's.
    #[test]
    fn test_closeable_local_of_a_subclass_of_a_closeable_class_is_reported() {
        let mut prog = program_with_user_fn(vec![], vec![file_local(0, "f")]);
        let sub = prog.add_type(HirTypeDef::Class {
            name: "BufferedFile".into(),
            base: Some(TypeId::new(1)),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let user_fn = prog
            .functions
            .last_mut()
            .expect("program_with_user_fn always pushes the user function");
        user_fn.locals[0].ty = HirType::HeapOwned(Box::new(HirType::User(sub)));
        let errs = run(&prog);
        assert_eq!(errs.len(), 1, "{:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0511);
    }
}

/// Source-level refusals of the closeable rule, through the real front end.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    const PIPE_NEVER_CLOSED: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
fn leak() : void {
    let p : Pipe = new Pipe(3);
}
"#;

    const PIPE_CLOSED_BEFORE_SCOPE_END: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
fn use_pipe() : void ! IOException {
    let p : Pipe = new Pipe(3);
    p.close();
}
"#;

    /// A stdlib resource reaches the check through the metadata rather than a
    /// class declared in the source.
    const STDLIB_FILE_NEVER_CLOSED: &str = r#"
use std::io::File;
fn leak_file() : i32 {
    let f : File = new File("axle_sample_resource.txt");
    return 0;
}
"#;

    #[test]
    fn test_closeable_check_local_never_closed_is_e0511() {
        assert_eq!(refusals(PIPE_NEVER_CLOSED), vec![ErrorCode::E0511]);
    }

    #[test]
    fn test_closeable_check_local_closed_before_scope_end_is_accepted() {
        assert!(
            accepts(PIPE_CLOSED_BEFORE_SCOPE_END),
            "{:?}",
            refusals(PIPE_CLOSED_BEFORE_SCOPE_END)
        );
    }

    #[test]
    fn test_closeable_check_stdlib_file_never_closed_is_e0511() {
        assert_eq!(refusals(STDLIB_FILE_NEVER_CLOSED), vec![ErrorCode::E0511]);
    }

    /// The release runs on one path only: when `c` is false the resource leaves
    /// the function open. The rule must not accept a close that a branch may skip.
    #[test]
    #[ignore = "a close on one branch only is accepted"]
    fn test_closeable_check_release_on_one_branch_only_is_e0511() {
        const RELEASE_ON_ONE_BRANCH: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
fn use_pipe(c : bool) : void ! IOException {
    let p : Pipe = new Pipe(3);
    if (c) {
        p.close();
    }
}
"#;
        assert_eq!(refusals(RELEASE_ON_ONE_BRANCH), vec![ErrorCode::E0511]);
    }

    /// The loop body may run zero times, so a release inside it does not close the
    /// resource on every path.
    #[test]
    #[ignore = "a close inside a loop only is accepted"]
    fn test_closeable_check_release_inside_a_loop_only_is_e0511() {
        const RELEASE_IN_LOOP: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
fn use_pipe(n : i32) : void ! IOException {
    let p : Pipe = new Pipe(3);
    let mut i : i32 = 0;
    while (i < n) {
        p.close();
        i = i + 1;
    }
}
"#;
        let codes = refusals(RELEASE_IN_LOOP);
        assert!(codes.contains(&ErrorCode::E0511), "{codes:?}");
    }

    /// The second value is written into the same local and never released; the
    /// rule reads the local's close calls, so an unreleased final value is open.
    #[test]
    fn test_closeable_check_reassigned_local_never_closed_is_e0511() {
        const REASSIGNED_NEVER_CLOSED: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
fn rebind() : void {
    let mut p : Pipe = new Pipe(3);
    p = new Pipe(4);
}
"#;
        let codes = refusals(REASSIGNED_NEVER_CLOSED);
        assert!(codes.contains(&ErrorCode::E0511), "{codes:?}");
    }

    /// A return on one path transfers the resource there; the fall-through path
    /// past the `if` still holds it and must be reported.
    #[test]
    #[ignore = "a return on one path clears the tracking of the whole body"]
    fn test_closeable_check_return_on_one_path_only_is_e0511() {
        const RETURN_ON_ONE_PATH: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
fn pick(c : bool) : Pipe {
    let p : Pipe = new Pipe(3);
    if (c) {
        return p;
    }
    return new Pipe(4);
}
"#;
        let codes = refusals(RETURN_ON_ONE_PATH);
        assert!(codes.contains(&ErrorCode::E0511), "{codes:?}");
    }

    /// A class that does not implement `Closeable` owns nothing the rule tracks,
    /// so an unclosed local of it is not reported.
    #[test]
    fn test_closeable_check_local_of_a_non_closeable_class_is_accepted() {
        const PLAIN_LOCAL: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
class Plain {
    constructor() {}
}
fn keep() : void {
    let q : Plain = new Plain();
}
"#;
        assert!(accepts(PLAIN_LOCAL), "{:?}", refusals(PLAIN_LOCAL));
    }

    const PIPE_ACCESSOR: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
class Holder {
    p : Pipe;
    constructor() { self.p = new Pipe(3); }
    pub fn pick(self) : Pipe { return self.p; }
}
fn make() : Pipe { return new Pipe(4); }
"#;

    /// A local bound to an accessor's field is a view of storage the holder owns.
    #[test]
    fn test_closeable_check_local_bound_to_a_field_accessor_is_accepted() {
        let source =
            format!("{PIPE_ACCESSOR}fn use_it(h : Holder) : void {{ let r : Pipe = h.pick(); }}");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// The control: a call that builds the object hands over the duty to close.
    #[test]
    fn test_closeable_check_local_bound_to_a_fresh_result_is_e0511() {
        let source = format!("{PIPE_ACCESSOR}fn use_it() : void {{ let r : Pipe = make(); }}");
        assert_eq!(refusals(&source), vec![ErrorCode::E0511]);
    }

    /// A parameter is never tracked: the caller keeps the duty to release it.
    #[test]
    fn test_closeable_check_parameter_is_not_tracked_and_is_accepted() {
        const PARAMETER_HOLDS_A_RESOURCE: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
fn take(p : Pipe) : void {
}
"#;
        assert!(
            accepts(PARAMETER_HOLDS_A_RESOURCE),
            "{:?}",
            refusals(PARAMETER_HOLDS_A_RESOURCE)
        );
    }

    /// Returning the local hands the resource to the caller, which is then the one
    /// that must close it: the local is not reported here.
    #[test]
    fn test_closeable_check_local_returned_by_name_is_accepted() {
        const RETURNED_BY_NAME: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
fn open() : Pipe {
    let p : Pipe = new Pipe(3);
    return p;
}
"#;
        assert!(
            accepts(RETURNED_BY_NAME),
            "{:?}",
            refusals(RETURNED_BY_NAME)
        );
    }
}
