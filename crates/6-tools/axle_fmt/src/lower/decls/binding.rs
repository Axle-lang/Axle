//! Binding lowering — `let` / `var` / `const` declarations and destructuring.
//!
//! Entry: a `VariableDecl` or `DestructureDecl`, from a statement, a `for`
//! header or the file scope. Exit: one `Doc`, terminated according to
//! [`DeclEnd`].

use axle_ast::declaration::{DestructureDecl, Mutability, VariableDecl};

use crate::doc::Doc;
use crate::lower::exprs::lower_expr;
use crate::lower::LowerCtx;

use super::types::type_str;

/// How a declaration ends: a statement takes its `;`, while the same declaration
/// as the head of a `for` is closed by the loop's own clause separators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclEnd {
    /// The declaration is a statement of its own.
    Semicolon,
    /// The construct around it ends it.
    Open,
}

/// A binding — `let name [: T] [= v];`, or `var` when it is reassigned.
/// [`DeclEnd::Open`] in a `for`-header, where the loop's own clause separators
/// terminate it.
pub fn var_decl_doc(cx: &mut LowerCtx, v: &VariableDecl, end: DeclEnd) -> Doc {
    var_decl_with(cx, v, v.mutability.binding_keyword(), end)
}

/// A file-scope declaration — `const NAME [: T] [= v];`, or `var NAME …` when
/// the author wrote `var`.
///
/// Its own entry point rather than a keyword chosen from the declaration: a
/// `const` and an immutable `let` binding carry the same mutability, so the
/// node alone cannot say which site it was written at, and printing the wrong
/// one would rewrite a file-scope constant into a binding on every `axle fmt`.
/// A mutable one keeps `var`: sema refuses a file-scope `var` by name, and
/// printing it as `const` would turn that refused program into an accepted one.
pub fn const_decl_doc(cx: &mut LowerCtx, v: &VariableDecl) -> Doc {
    let keyword = match v.mutability {
        Mutability::Mutable => "var",
        Mutability::Immutable => "const",
    };
    var_decl_with(cx, v, keyword, DeclEnd::Semicolon)
}

fn var_decl_with(cx: &mut LowerCtx, v: &VariableDecl, keyword: &str, end: DeclEnd) -> Doc {
    let mut head = String::from(keyword);
    head.push(' ');
    head.push_str(&v.name);
    if let Some(ty) = &v.var_type {
        let s = type_str(ty);
        if !s.is_empty() {
            head.push_str(&format!(" : {}", s));
        }
    }
    let mut parts = vec![Doc::text(head)];
    if let Some(init) = &v.initializer {
        parts.push(Doc::text(" = "));
        parts.push(lower_expr(cx, init));
    }
    if end == DeclEnd::Semicolon {
        parts.push(Doc::text(";"));
    }
    Doc::concat(parts)
}

/// A destructuring binding — `let (a, b) = init;`, or `var` when any name
/// is reassigned. [`DeclEnd::Open`] in a `for`-header, like [`var_decl_doc`].
///
/// The name list is never broken across lines: it is a fixed, short list of
/// bare identifiers, and a wrap would put the `=` on a line whose left side
/// reads as a call.
pub fn destructure_doc(cx: &mut LowerCtx, d: &DestructureDecl, end: DeclEnd) -> Doc {
    let keyword = d.mutability.binding_keyword();
    let names: Vec<&str> = d.bindings.iter().map(|b| b.name.as_str()).collect();
    let mut parts = vec![
        Doc::text(format!("{} ({}) = ", keyword, names.join(", "))),
        lower_expr(cx, &d.initializer),
    ];
    if end == DeclEnd::Semicolon {
        parts.push(Doc::text(";"));
    }
    Doc::concat(parts)
}
