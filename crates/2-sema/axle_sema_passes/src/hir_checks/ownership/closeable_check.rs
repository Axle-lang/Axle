//! Resource leak check (**E0511**), path-sensitive.
//!
//! A binding whose declared type implements [`CLOSEABLE_TRAIT_NAME`] must reach
//! `CLOSEABLE_RELEASE_METHOD`, or hand its duty on, on **every path** where its
//! owner's life ends: each `return`, each `break` / `continue` leaving its
//! block, and the end of that block. Both names are reserved by the language,
//! which `the_reserved_closeable_contract_is_declared_as_written` pins.
//!
//! Entry: bodies after `drop_insertion`, so a `defer` / `try (…)` close is
//! already spliced into every exit. Exit: one E0511 per binding left open on
//! some path. What releases is the `release` submodule, the walk is `flow`,
//! over the lattice of `resource`. What is tracked, what is skipped and what
//! is not modelled (the exception path) is the check's design page.

mod flow;
mod release;
mod resource;

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::naming::CLOSEABLE_TRAIT_NAME;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use axle_sema_facts::place::result_sources::ResultSources;

use self::flow::Walk;
use self::release::ReleaseRules;
use self::resource::{Resource, Tracked};
use crate::error::SemanticError;
use crate::hir_checks::harness;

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
    // Built after the early exits: most programs never reach them. The schedule
    // runs this row on `(program, errors)` alone, so it cannot share the table
    // `ownership::check` builds.
    let sources = ResultSources::of_program(program);
    let constructors = program.ctor_fid_by_class();
    let pass = ProgramCheck {
        program,
        sources: &sources,
        constructors: &constructors,
        closeable_id,
    };
    harness::for_each_user_function(program, errors, |f, errors| pass.function(f, errors));
}

/// The bindings of one function that owe a release.
struct OwedResources {
    /// Declaration order, so the diagnostics come out stable.
    order: Vec<Resource>,
    owed: HashMap<Resource, Tracked>,
}

/// What the check reads of the program while it visits each function.
struct ProgramCheck<'a> {
    program: &'a HirProgram,
    sources: &'a ResultSources,
    constructors: &'a HashMap<TypeId, FunctionId>,
    closeable_id: TypeId,
}

impl ProgramCheck<'_> {
    /// Whether a binding of type `ty` owns a resource this check holds to a
    /// release.
    fn owes_release(&self, ty: &HirType) -> bool {
        if ty.is_strong_refcounted() || ty.is_weak_handle() {
            return false;
        }
        let Some(class) = ty.peel_class_id() else {
            return false;
        };
        // The compiler already emits the release of a handle class with a
        // registered teardown; see the module doc.
        self.program.stdlib_handle_teardown(class).is_none()
            && self.program.class_implements(class, self.closeable_id)
    }

    /// The bindings of `f` that owe a release, in declaration order: locals
    /// first, then `own` parameters.
    fn owed_resources(&self, f: &HirFunction) -> OwedResources {
        let mut order = Vec::new();
        let mut owed = HashMap::new();
        for l in &f.locals {
            // A local the compiler minted has no binding of the author's to
            // close: `expr catch e` desugars to one the author cannot name, and
            // an inline `new Wrapper(new Stream())` parks its stream in an
            // ownership temporary that `drop_insertion` releases at scope exit.
            if naming::is_compiler_temporary(&l.name) || !self.owes_release(&l.ty) {
                continue;
            }
            let resource = Resource::Local(l.id);
            order.push(resource);
            owed.insert(
                resource,
                Tracked {
                    name: l.name.clone(),
                    span: l.span,
                },
            );
        }
        for p in &f.params {
            let takes_the_duty =
                p.ownership == OwnershipKind::Owned && p.name != naming::SELF_PARAM_NAME;
            if !takes_the_duty || !self.owes_release(&p.ty) {
                continue;
            }
            let resource = Resource::Param(p.id);
            order.push(resource);
            owed.insert(
                resource,
                Tracked {
                    name: p.name.clone(),
                    span: p.span,
                },
            );
        }
        OwedResources { order, owed }
    }

    fn function(&self, f: &HirFunction, errors: &mut Vec<SemanticError>) {
        let OwedResources {
            mut order,
            mut owed,
        } = self.owed_resources(f);
        if owed.is_empty() {
            return;
        }
        let views = ViewBindings::of_body(self.program, self.sources, &f.body);
        owed.retain(|resource, _| match resource {
            Resource::Local(local) => !views.locals.contains(local),
            Resource::Param(_) => true,
        });
        order.retain(|resource| owed.contains_key(resource));
        if owed.is_empty() {
            return;
        }
        let parameters: Vec<Resource> = order
            .iter()
            .copied()
            .filter(|resource| matches!(resource, Resource::Param(_)))
            .collect();
        let rules = ReleaseRules {
            program: self.program,
            constructors: self.constructors,
        };
        let unreleased = Walk::over(rules, &owed).unreleased_in(&parameters, &f.body);
        for resource in order {
            if !unreleased.contains(&resource) {
                continue;
            }
            if let Some(tracked) = owed.get(&resource) {
                errors.push(SemanticError::closeable_not_closed(
                    &tracked.name,
                    tracked.span,
                ));
            }
        }
    }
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
        walk_hir_stmt(self, stmt);
    }
}

/// The reserved [`CLOSEABLE_TRAIT_NAME`] trait, if this program carries it.
fn lookup_closeable_trait(program: &HirProgram) -> Option<TypeId> {
    program.types.iter().find_map(|(id, def)| match def {
        HirTypeDef::Trait { name, .. } if name == CLOSEABLE_TRAIT_NAME => Some(*id),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use axle_common::abi::stdlib_symbol;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, MethodId, ParamId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{HirFunctionKind, SlotClass};

    use axle_hir::expr::{
        HirCallExpr, HirCallTarget, HirMatchType, HirMatchTypeArm, HirMatchTypePattern,
    };
    use axle_hir::program::{
        HirField, HirFunction, HirLocal, HirParameter, HirTraitMethod, HirTypeDef,
    };
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// The `let` that declares `local` with a value, ahead of the statements a
    /// test supplies: the walk starts a resource's life at its declaration.
    fn declaration_of(local: &HirLocal) -> HirStmt {
        let value = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            local.ty.clone(),
            HirExprKind::NullLiteral,
        );
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: local.id,
                name: local.name.clone(),
                ty: local.ty.clone(),
                init: Some(value),
                mutability: Mutability::Immutable,
            }),
            sp(),
        )
    }

    /// The declaration of every local, then `body_stmts`.
    fn body_declaring(locals: &[HirLocal], body_stmts: Vec<HirStmt>) -> Vec<HirStmt> {
        locals
            .iter()
            .map(declaration_of)
            .chain(body_stmts)
            .collect()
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
            body: HirBlock::new(body_declaring(&locals, body_stmts), sp()),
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

    /// An arm of a `match type` that closes the resource and returns must not
    /// hide the arm that does neither: the arms are branches, not a sequence.
    #[test]
    fn test_closeable_match_type_return_in_one_arm_keeps_leak_in_another() {
        let closing_arm = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Block(Box::new(HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(close_call_on(0)), sp()),
                    HirStmt::new(HirStmtKind::Return(None), sp()),
                ],
                sp(),
            ))),
        );
        let idle_arm = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Block(Box::new(HirBlock::new(vec![], sp()))),
        );
        let arm = |body| HirMatchTypeArm {
            pattern: HirMatchTypePattern::Wildcard,
            body,
            unsupported: None,
        };
        let selection = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::MatchType(HirMatchType {
                scrutinee_ty: HirType::I32,
                arms: vec![arm(closing_arm), arm(idle_arm)],
            }),
        );
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(selection), sp())];
        let prog = program_with_user_fn(stmts, vec![file_local(0, "f")]);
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
            body: HirBlock::new(body_declaring(&locals, body_stmts), sp()),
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
    use crate::tests::{accepts, refusals};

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
    var i : i32 = 0;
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
    var p : Pipe = new Pipe(3);
    p = new Pipe(4);
}
"#;
        let codes = refusals(REASSIGNED_NEVER_CLOSED);
        assert!(codes.contains(&ErrorCode::E0511), "{codes:?}");
    }

    /// A return on one path transfers the resource there; the fall-through path
    /// past the `if` still holds it and must be reported.
    #[test]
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

    /// A borrowed parameter is never tracked: the caller keeps the duty to
    /// release it.
    #[test]
    fn test_closeable_check_borrowed_parameter_is_not_tracked_and_is_accepted() {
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

    /// The resource every path-sensitive case below declares.
    const PIPE_CLASS: &str = r#"
class Pipe : Closeable {
    fd : i64;
    constructor(fd : i64) { self.fd = fd; }
    fn close(self) : void ! IOException {
    }
}
"#;

    /// `PIPE_CLASS` followed by `functions`.
    fn with_pipe(functions: &str) -> String {
        format!("{PIPE_CLASS}{functions}")
    }

    /// A `defer` registered inside an `if` runs when that block ends, so the path
    /// that skips the block never closes the resource.
    #[test]
    fn test_closeable_check_defer_inside_an_if_is_e0511() {
        let source = with_pipe(
            r#"
fn use_pipe(c : bool) : void ! IOException {
    let p : Pipe = new Pipe(3);
    if (c) {
        defer p.close();
    }
}
"#,
        );
        assert_eq!(refusals(&source), vec![ErrorCode::E0511]);
    }

    /// An early `return` leaves the resource open on that path although the
    /// straight-line path closes it.
    #[test]
    fn test_closeable_check_return_before_the_close_is_e0511() {
        let source = with_pipe(
            r#"
fn use_pipe(c : bool) : i32 ! IOException {
    let p : Pipe = new Pipe(3);
    if (c) { return 1; }
    p.close();
    return 0;
}
"#,
        );
        assert_eq!(refusals(&source), vec![ErrorCode::E0511]);
    }

    /// An `own` parameter is the callee's to close, on every path.
    #[test]
    fn test_closeable_check_own_parameter_closed_on_one_path_is_e0511() {
        let source = with_pipe(
            r#"
fn consume(own p : Pipe, c : bool) : void ! IOException {
    if (c) { p.close(); }
}
"#,
        );
        assert_eq!(refusals(&source), vec![ErrorCode::E0511]);
    }

    /// The control of the refusal above: closed on both arms.
    #[test]
    fn test_closeable_check_release_in_both_arms_is_accepted() {
        let source = with_pipe(
            r#"
fn use_pipe(c : bool) : void ! IOException {
    let p : Pipe = new Pipe(3);
    if (c) { p.close(); } else { p.close(); }
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// A `defer` at the top of the body closes at each of the two returns.
    #[test]
    fn test_closeable_check_top_level_defer_before_two_returns_is_accepted() {
        let source = with_pipe(
            r#"
fn use_pipe(c : bool) : i32 ! IOException {
    let p : Pipe = new Pipe(3);
    defer p.close();
    if (c) { return 1; }
    return 0;
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// `try (…)` closes at every exit of its block, the early `return` included.
    #[test]
    fn test_closeable_check_try_resource_with_an_early_return_is_accepted() {
        let source = with_pipe(
            r#"
fn use_pipe(c : bool) : i32 ! IOException {
    try (p : Pipe = new Pipe(3)) {
        if (c) { return 1; }
    }
    return 0;
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// Handing the resource to a callee that takes it by `own` moves the duty.
    #[test]
    fn test_closeable_check_resource_handed_to_an_owning_callee_is_accepted() {
        let source = with_pipe(
            r#"
fn consume(own p : Pipe) : void ! IOException {
    p.close();
}
fn hand_over() : void ! IOException {
    let p : Pipe = new Pipe(3);
    consume(own p);
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// A resource returned to the caller is closed by the caller.
    #[test]
    fn test_closeable_check_resource_returned_to_a_closing_caller_is_accepted() {
        let source = with_pipe(
            r#"
fn open() : Pipe {
    let p : Pipe = new Pipe(3);
    return p;
}
fn caller() : void ! IOException {
    let p : Pipe = open();
    p.close();
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// A loop that only a `break` leaves has no zero-iteration path: the close
    /// before the `break` is the one that reaches the code after it.
    #[test]
    fn test_closeable_check_close_before_the_break_of_an_endless_loop_is_accepted() {
        let source = with_pipe(
            r#"
fn use_pipe(n : i32) : void ! IOException {
    let p : Pipe = new Pipe(3);
    var i : i32 = 0;
    while (true) {
        if (i > n) {
            p.close();
            break;
        }
        i = i + 1;
    }
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// A `finally` runs at every exit of its `try`, the `return` inside included.
    #[test]
    fn test_closeable_check_close_in_a_finally_is_accepted() {
        let source = with_pipe(
            r#"
fn use_pipe(c : bool) : i32 ! IOException {
    let p : Pipe = new Pipe(3);
    try {
        if (c) { return 1; }
    } finally {
        p.close();
    }
    return 0;
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// A handler starts as though its `try` had made every release it makes, so
    /// a `close()` after a call that may throw is not a leak on the path that
    /// leaves through the handler: the policy errs toward accepting.
    #[test]
    fn test_closeable_check_close_after_a_raising_call_is_accepted_on_the_handler_path() {
        let source = with_pipe(
            r#"
exception Boom extends RuntimeException {
    constructor(m : string) {
        super(m);
    }
}
fn risky(c : bool) : void ! Boom {
    if (c) { throw Boom("no"); }
}
fn use_pipe(c : bool) : i32 ! IOException {
    let p : Pipe = new Pipe(3);
    try {
        risky(c);
        p.close();
    } catch e : Boom {
        return 1;
    }
    return 0;
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// Storing the resource into a field hands the duty to the object, which
    /// closes it in its own `close()`.
    #[test]
    fn test_closeable_check_resource_stored_into_a_field_is_accepted() {
        let source = with_pipe(
            r#"
class Holder {
    p : Pipe;
    constructor(own p : Pipe) { self.p = p; }
}
fn keep() : Holder {
    let p : Pipe = new Pipe(3);
    return new Holder(own p);
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// A store over a value still open drops that value: the first resource is
    /// never closed although the second one is.
    #[test]
    fn test_closeable_check_rebind_over_an_open_resource_is_e0511() {
        let source = with_pipe(
            r#"
fn open1() : Pipe { return new Pipe(1); }
fn open2() : Pipe { return new Pipe(2); }
fn rebind() : void ! IOException {
    var p : Pipe = open1();
    p = open2();
    p.close();
}
"#,
        );
        assert_eq!(refusals(&source), vec![ErrorCode::E0511]);
    }

    /// The control: the old value is closed before the store.
    #[test]
    fn test_closeable_check_rebind_after_closing_the_old_value_is_accepted() {
        let source = with_pipe(
            r#"
fn open1() : Pipe { return new Pipe(1); }
fn open2() : Pipe { return new Pipe(2); }
fn rebind() : void ! IOException {
    var p : Pipe = open1();
    p.close();
    p = open2();
    p.close();
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// A counted handle is released by its reference count, not by `close()`.
    #[test]
    fn test_closeable_check_shared_handle_is_not_tracked() {
        let source = with_pipe(
            r#"
fn share_pipe() : void {
    let p : Shared<Pipe> = share new Pipe(3);
}
"#,
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }
}
