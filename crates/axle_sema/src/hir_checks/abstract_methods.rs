//! Abstract-contract enforcement — `E0023`, `E0024`, `E0025`.
//!
//! Axle resolves method calls statically (`base_chain`, first match
//! wins → a concrete `FunctionId`); there is no virtual dispatch. An
//! `abstract fn` therefore carries a compile-time obligation, broken
//! in three ways this pass rejects:
//!
//! - **E0023** — an `abstract` method declared in a non-abstract
//!   class. Such a method would be the resolution target of any call
//!   on the class, with no body to run.
//! - **E0024** — a non-abstract class that inherits an abstract
//!   method without overriding it. Instances exist (the class is
//!   concrete) yet a call would resolve to the bodyless ancestor.
//! - **E0025** — a call that statically resolves to an abstract
//!   method (a receiver typed as the abstract base, never the
//!   concrete subclass). The override cannot be selected at runtime.
//!
//! E0023/E0024 share one walk: for each concrete class, the
//! most-derived declaration of every method name reachable through
//! `base_chain` is examined; if it is abstract the diagnostic is
//! E0023 when the class declared it itself, E0024 when an ancestor
//! did. E0025 rides `HirVisit` over every body so nested control flow
//! is covered without a hand-rolled cascade.

use crate::error::SemanticError;
use axle_hir::naming::LLVM_SEP;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram, HirTypeDef, TypeId};
use std::collections::HashSet;

/// Run the abstract-contract checks over `program`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    check_override_obligations(program, errors);
    check_no_abstract_calls(program, errors);
}

/// Simple method name (`"surface"`) from a mangled function name
/// (`"Biome.surface"`). Falls back to the whole name when no
/// separator is present (free functions never reach this pass).
fn simple_method_name(f: &HirFunction) -> &str {
    match f.name.rsplit_once(LLVM_SEP) {
        Some((_, m)) => m,
        None => &f.name,
    }
}

/// Class name of a type id, or `"<unknown>"` for a non-class id (never
/// expected — call targets always carry a class).
fn class_name(program: &HirProgram, id: TypeId) -> &str {
    match program.type_def(id) {
        HirTypeDef::Class { name, .. } => name,
        _ => "<unknown>",
    }
}

/// E0023 + E0024: every non-abstract class must resolve each of its
/// reachable method names to a concrete body.
fn check_override_obligations(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (id, def) in &program.types {
        let HirTypeDef::Class {
            is_abstract: false,
            name: concrete_name,
            span: concrete_span,
            ..
        } = def
        else {
            continue;
        };
        // Most-derived-first: the first declaration of a given name
        // along the chain is the one a call would resolve to.
        let mut seen: HashSet<&str> = HashSet::new();
        for ancestor in program.base_chain(*id) {
            let HirTypeDef::Class {
                methods,
                name: decl_name,
                ..
            } = program.type_def(ancestor)
            else {
                continue;
            };
            for fid in methods {
                let f = program.function(*fid);
                let mname = simple_method_name(f);
                if !seen.insert(mname) {
                    continue;
                }
                if !f.is_abstract {
                    continue;
                }
                if ancestor == *id {
                    errors.push(SemanticError::abstract_method_in_concrete_class(
                        mname,
                        concrete_name,
                        f.span,
                    ));
                } else {
                    errors.push(SemanticError::abstract_method_not_implemented(
                        concrete_name,
                        mname,
                        decl_name,
                        *concrete_span,
                    ));
                }
            }
        }
    }
}

/// E0025: reject any call whose resolved method is abstract.
fn check_no_abstract_calls(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let mut visitor = AbstractCallCheck { program, errors };
    for f in program.iter_user_functions() {
        walk_hir_block(&mut visitor, &f.body);
    }
}

struct AbstractCallCheck<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for AbstractCallCheck<'a> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let axle_hir::HirCallTarget::Method { class, method } = &call.target {
                if let Some(f) = self.program.resolve_method(*class, *method) {
                    if f.is_abstract {
                        self.errors.push(SemanticError::abstract_method_called(
                            simple_method_name(f),
                            class_name(self.program, *class),
                            call.callee_span,
                        ));
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction,
        HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, MethodId, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `HirFunction` named `Class.method`, optionally abstract.
    fn method_fn(class: &str, method: &str, is_abstract: bool) -> HirFunction {
        HirFunction {
            name: axle_hir::naming::llvm_name(class, method),
            is_abstract,
            return_type: HirType::I32,
            body: HirBlock::empty(sp()),
            ..Default::default()
        }
    }

    fn class(
        name: &str,
        base: Option<TypeId>,
        is_abstract: bool,
        methods: Vec<FunctionId>,
    ) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            is_abstract,
            base,
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
        }
    }

    fn codes(errors: &[SemanticError]) -> Vec<ErrorCode> {
        errors.iter().map(|e| e.code).collect()
    }

    #[test]
    fn test_concrete_class_with_abstract_method_emits_e0023() {
        let mut p = HirProgram::new();
        let fid = p.push_function(method_fn("Widget", "render", true));
        p.push_type(class("Widget", None, false, vec![fid]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0023], "{:?}", errors);
    }

    #[test]
    fn test_concrete_subclass_missing_override_emits_e0024() {
        let mut p = HirProgram::new();
        let area = p.push_function(method_fn("Shape", "area", true));
        let shape = p.push_type(class("Shape", None, true, vec![area]));
        p.push_type(class("Rock", Some(shape), false, vec![]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0024], "{:?}", errors);
    }

    #[test]
    fn test_concrete_subclass_with_override_is_clean() {
        let mut p = HirProgram::new();
        let abstract_area = p.push_function(method_fn("Shape", "area", true));
        let shape = p.push_type(class("Shape", None, true, vec![abstract_area]));
        let concrete_area = p.push_function(method_fn("Disk", "area", false));
        p.push_type(class("Disk", Some(shape), false, vec![concrete_area]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    #[test]
    fn test_call_resolving_to_abstract_method_emits_e0025() {
        let mut p = HirProgram::new();
        let area = p.push_function(method_fn("Shape", "area", true));
        let shape = p.push_type(class("Shape", None, true, vec![area]));
        // A user function whose body calls `Shape.area` (method index 0).
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Method {
                    class: shape,
                    method: MethodId::new(0),
                },
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        );
        p.push_function(HirFunction {
            name: "caller".into(),
            body,
            ..Default::default()
        });
        let mut errors = Vec::new();
        check_no_abstract_calls(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0025], "{:?}", errors);
    }
}
