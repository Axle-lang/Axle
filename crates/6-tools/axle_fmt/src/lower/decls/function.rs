//! Function lowering — signature, parameter list, `throws` clause and body.
//!
//! Entry: a `FunctionDecl` from the declaration dispatcher or from a class /
//! struct member. Exit: one `Doc` whose body is attached to the head.

use axle_ast::declaration::{
    ExternLink, FunctionDecl, OwnershipKind, Parameter, SELF_RECEIVER_NAME,
};
use axle_ast::types::AxleType;

use crate::doc::Doc;
use crate::lower::layout::braces;
use crate::lower::{lower_block, LowerCtx};

use super::enclosure::MarkerPolicy;
use super::types::{extern_marker, generic_params, type_str, TypeList};

/// The ` : Ret` clause, or nothing when the source left it out — `Void` is
/// the return type either way, so only the parser's flag tells them apart.
fn return_clause(f: &FunctionDecl) -> Doc {
    if f.return_clause_written {
        Doc::text(format!(" : {}", type_str(&f.return_type)))
    } else {
        Doc::Nil
    }
}

/// A `[modifiers] fn name<gens>(params) : Ret [! throws]` signature
/// followed by its body (or a `;` for a body-less `extern "C"` import).
pub fn function_decl_doc(cx: &mut LowerCtx, f: &FunctionDecl) -> Doc {
    function_decl_doc_with(cx, f, MarkerPolicy::Written)
}

/// [`function_decl_doc`], with the `extern "<abi>"` marker left to the
/// enclosing block when `marker` says so.
pub(super) fn function_decl_doc_with(
    cx: &mut LowerCtx,
    f: &FunctionDecl,
    marker: MarkerPolicy,
) -> Doc {
    let head = Doc::concat(vec![
        Doc::text(fn_modifiers(f, marker)),
        Doc::text(format!("fn {}", f.name)),
        Doc::text(generic_params(&f.generic_params)),
        params_doc(&f.params),
        return_clause(f),
        throws_doc(&f.throws),
    ]);
    // Only an import has no body to render — an export has one, and it is
    // an ordinary function body.
    if matches!(f.extern_link, Some(ExternLink::Import(_))) {
        return Doc::concat(vec![head, Doc::text(";")]);
    }
    let body = lower_block(cx, &f.body);
    braces::attach(cx, head, body)
}

/// The space-terminated modifier prefix of a function, in the order the
/// parser accepts: `static`, then `async`, then the `extern "<abi>"` marker.
fn fn_modifiers(f: &FunctionDecl, marker: MarkerPolicy) -> String {
    let mut out = String::new();
    if f.is_static {
        out.push_str("static ");
    }
    if f.is_async {
        out.push_str("async ");
    }
    if let (Some(link), MarkerPolicy::Written) = (f.extern_link, marker) {
        out.push_str(&extern_marker(link.abi()));
    }
    out
}

/// A breakable parameter list `(a : T, mut b : U)`.
pub fn params_doc(params: &[Parameter]) -> Doc {
    let docs: Vec<Doc> = params.iter().map(param_doc).collect();
    Doc::punctuated(docs, "(", ")")
}

/// One parameter: optional `@noalias`, ownership prefix, `name : type`.
///
/// The method receiver — the `self` keyword the parser encodes as a
/// `self`-named parameter with the `Inferred` sentinel type — renders as a
/// bare `self` (with its ownership prefix), carrying no `: type` annotation.
fn param_doc(p: &Parameter) -> Doc {
    let noalias = if p.noalias { "@noalias " } else { "" };
    let own = ownership_prefix(&p.ownership);
    if p.name == SELF_RECEIVER_NAME && matches!(p.param_type, AxleType::Inferred) {
        return Doc::text(format!("{}{}{}", noalias, own, p.name));
    }
    Doc::text(format!(
        "{}{}{} : {}",
        noalias,
        own,
        p.name,
        type_str(&p.param_type)
    ))
}

/// The `mut ` / `own ` prefix that precedes a by-value or mutable-borrow
/// parameter name; the empty string for a plain borrow.
fn ownership_prefix(o: &OwnershipKind) -> &'static str {
    match o {
        OwnershipKind::Borrowed => "",
        OwnershipKind::Mutable => "mut ",
        OwnershipKind::Owned => "own ",
    }
}

/// The trailing ` ! E1, E2` error set, or nothing.
pub fn throws_doc(throws: &[AxleType]) -> Doc {
    if throws.is_empty() {
        return Doc::Nil;
    }
    Doc::text(format!(" ! {}", throws.comma_separated()))
}
