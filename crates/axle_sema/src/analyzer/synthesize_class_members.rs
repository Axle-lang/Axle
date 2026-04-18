//! Synthesises `FunctionDecl`s for class constructors / destructors /
//! methods during Pass 1.
//!
//! Pre-T10, codegen held a `pending_constructors: Vec<FunctionDecl>`
//! side-band and re-synthesised those decls every time it saw a class
//! (BUG-C3). Because those synthetic decls never lived in the `Program`
//! seen by sema, their bodies had no `resolved_type` annotations — the
//! exact gap Pass 6 invariants keeps flagging.
//!
//! This module fixes the asymmetry: after Pass 1 has collected the
//! class symbols, we walk the class members and push one `FunctionDecl`
//! per constructor (name `ClassName_new`, `self` as first param) into
//! `program.declarations`. Pass 2 then walks those functions like any
//! other, so `resolved_type` is populated everywhere and codegen can
//! emit them from the regular function loop.
//!
//! Destructors and methods will follow in a subsequent commit — for
//! now we keep scope minimal and only synthesise constructors, which
//! is what codegen currently handles via `pending_constructors`.

use crate::{Symbol, SymbolKind};
use axle_ast::{
    AxleType, Block, ClassDecl, ClassMember, Declaration, DeclarationKind, FunctionDecl,
    OwnershipKind, Parameter, Program,
};
use axle_common::{NodeId, Span};

/// Name suffix used to mangle synthesised constructor function names.
/// Kept in sync with `axle_codegen::ir::labels::CONSTRUCTOR_SUFFIX` so
/// lookups from codegen still match.
pub const CONSTRUCTOR_SUFFIX: &str = "_new";

impl crate::Analyzer {
    /// Walk every top-level class and append synthesised `FunctionDecl`s
    /// for each `ClassMember::Constructor` and `ClassMember::Method`.
    pub(crate) fn synthesize_class_members(&mut self, program: &mut Program) {
        let mut synthesised: Vec<Declaration> = Vec::new();
        for decl in &program.declarations {
            if let DeclarationKind::Class(class) = &decl.kind {
                synthesised.extend(synth_constructors_for_class(class, decl.span));
                synthesised.extend(synth_methods_for_class(class, decl.span));
            }
        }
        program.declarations.extend(synthesised);
    }

    /// Run [`Self::synthesize_class_members`] and register every freshly
    /// added function's signature in the symbol table so Pass 2 can
    /// resolve calls to them.
    ///
    /// Pass 1 (`collect_declarations`) has already registered the user's
    /// original functions, so we only add the synthesised ones here —
    /// guarded by a `lookup` check so no duplicate-name error is
    /// reported.
    pub(crate) fn synthesize_and_register_class_members(&mut self, program: &mut Program) {
        self.synthesize_class_members(program);
        for decl in &program.declarations {
            let DeclarationKind::Function(func) = &decl.kind else { continue };
            if self.symbol_table.lookup(&func.name).is_some() {
                continue;
            }
            let throws: Vec<String> = func
                .throws
                .iter()
                .filter_map(|t| match t {
                    AxleType::Named { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect();
            let symbol = Symbol::new_declaration(
                func.name.clone(),
                SymbolKind::Function {
                    params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                    return_type: Box::new(func.return_type.clone()),
                    throws,
                    is_variadic: false,
                },
                AxleType::Void,
                decl.span,
            );
            let _ = self.symbol_table.define(symbol);
        }
    }
}

fn synth_constructors_for_class(class: &ClassDecl, class_span: Span) -> Vec<Declaration> {
    let mut out = Vec::new();
    for member in &class.members {
        if let ClassMember::Constructor(ctor) = member {
            let name = format!("{}{}", class.name, CONSTRUCTOR_SUFFIX);

            // self : ptr<ClassName>
            let self_param = Parameter {
                name: "self".to_string(),
                param_type: AxleType::Pointer(Box::new(AxleType::Named {
                    name: class.name.clone(),
                    generic_args: vec![],
                })),
                ownership: OwnershipKind::Borrowed,
                span: class_span,
            };
            let mut params = vec![self_param];
            params.extend(ctor.params.clone());

            let func = FunctionDecl {
                name,
                params,
                return_type: AxleType::Void,
                body: clone_block(&ctor.body),
                throws: vec![],
                is_synchronized: false,
                is_async: false,
                is_native: false,
                generic_params: vec![],
            };

            // Synthetic decl: NodeId::synthetic + dummy span. Using a
            // synthetic NodeId ensures we never clash with user-written
            // nodes in call_graph / field_resolution.
            out.push(Declaration::new(
                DeclarationKind::Function(func),
                class_span,
                NodeId::synthetic(),
            ));
        }
    }
    out
}

fn clone_block(b: &Block) -> Block {
    Block {
        statements: b.statements.clone(),
        span: b.span,
    }
}

/// Synthesise one `FunctionDecl` per `ClassMember::Method`.
///
/// Named `ClassName_methodName` (matches the mangling
/// `axle_codegen::ir::structs::codegen_method_call` already expects),
/// takes `self : ptr<ClassName>` as first parameter and forwards the
/// user-declared parameters afterwards.
fn synth_methods_for_class(class: &ClassDecl, class_span: Span) -> Vec<Declaration> {
    let mut out = Vec::new();
    for member in &class.members {
        if let ClassMember::Method(method) = member {
            let name = format!("{}_{}", class.name, method.name);

            let self_param = Parameter {
                name: "self".to_string(),
                param_type: AxleType::Pointer(Box::new(AxleType::Named {
                    name: class.name.clone(),
                    generic_args: vec![],
                })),
                ownership: OwnershipKind::Borrowed,
                span: class_span,
            };
            let mut params = vec![self_param];
            params.extend(method.params.clone());

            // Generic type parameters of the enclosing class are in
            // scope for every method body (audit §5.1). Hoisting them
            // onto the synthesized `FunctionDecl.generic_params`
            // alongside the method's own generics is what lets
            // `check_function_body` register `T` / `K` / `V` as a
            // local `TypeAlias` before `type_exists` runs, so
            // `fn add(element : T)` stops erroring with E0014.
            let mut generic_params = class.generic_params.clone();
            generic_params.extend(method.generic_params.clone());

            let func = FunctionDecl {
                name,
                params,
                return_type: method.return_type.clone(),
                body: clone_block(&method.body),
                throws: method.throws.clone(),
                is_synchronized: method.is_synchronized,
                is_async: method.is_async,
                is_native: method.is_native,
                generic_params,
            };

            out.push(Declaration::new(
                DeclarationKind::Function(func),
                class_span,
                NodeId::synthetic(),
            ));
        }
    }
    out
}
