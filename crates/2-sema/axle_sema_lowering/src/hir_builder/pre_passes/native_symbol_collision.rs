//! One uncatalogued C symbol, one binding per crate.
//!
//! Pipeline role: a pass-1 refusal, decided from the declarations alone and
//! before any body is lowered. Entry: the target-selected AST of one crate and
//! its options. Exit: **E0778** on the second top-level `extern "C" fn` that
//! binds a symbol the runtime catalogue does not declare, carrying the position
//! of both declarations. Nothing is written to the program.
//!
//! Why here and not at the link: at a second *signature* codegen leaves the twin
//! under a suffixed name (`@strlen.1`) that nothing provides, so the link fails
//! naming a symbol no source wrote. Whether two signatures marshal alike is a
//! codegen fact, unknown in pass 1, so the rule refuses the second declaration
//! whatever its signature (see `ErrorCode::E0778`).
//!
//! Which way conservative runs: a catalogued symbol is left alone — codegen
//! declares it from its `abi::runtime_fn` row, once, however many bindings name
//! it, and `E0764` judges a divergence. The **stdlib build** is exempt whole,
//! keyed on the module flag rather than on any symbol name: its overloads share
//! a mangled stem by construction, so refusing a second binding would refuse
//! the library.

use std::collections::hash_map::Entry;
use std::collections::HashMap;

use axle_common::abi::runtime_fn::def_for_symbol;
use axle_diagnostics::Span;

use axle_ast::declaration::{link_symbol, DeclarationKind};
use axle_ast::program::Program;

use crate::error::msg::layout::binding_label;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::declaration_visitor;

/// The declaration that first bound a symbol.
struct FirstBinding {
    /// The name the declaration gave it.
    name: String,
    span: Span,
}

/// Refuse the second top-level `extern "C" fn` binding one uncatalogued C
/// symbol, whichever way it crosses — an import of a symbol defined elsewhere,
/// or an export that defines it here. A same-named pair is the duplicate-name
/// refusal's (`E0003`), so this rule only speaks when two *different* names
/// reach one symbol.
pub(super) fn reject_duplicate_native_symbols(ctx: &mut LowerCtx, ast: &Program) {
    if ctx.opts.is_stdlib_module {
        return;
    }
    // symbol → the first binding in source order.
    let mut first: HashMap<String, FirstBinding> = HashMap::new();
    for decl in declaration_visitor::non_synthetic_declarations(ast) {
        let DeclarationKind::Function(f) = &decl.kind else {
            continue;
        };
        if f.extern_link.is_none() {
            continue;
        }
        // A native's symbol is what `@link` names, else the name as written —
        // read through the AST reader `axle_internal_lint`'s own
        // `single-libc-binding` uses, so the rule and the gate cannot disagree.
        let symbol = link_symbol(&decl.annotations).unwrap_or(&f.name);
        if def_for_symbol(symbol).is_some() {
            continue;
        }
        match first.entry(symbol.to_string()) {
            Entry::Occupied(e) => {
                let FirstBinding {
                    name: owner,
                    span: owner_span,
                } = e.get();
                // A same-named pair is the duplicate-name refusal's (`E0003`),
                // reported where the name is registered.
                if owner != &f.name {
                    let error =
                        SemanticError::duplicate_native_symbol(&f.name, symbol, owner, decl.span)
                            .with_label(*owner_span, binding_label::first_binding(owner, symbol));
                    ctx.errors.push(error);
                }
            }
            Entry::Vacant(e) => {
                e.insert(FirstBinding {
                    name: f.name.clone(),
                    span: decl.span,
                });
            }
        }
    }
}
