//! Layer: L4 — Handlers.
//!
//! Filtered AST view, symmetric to [`super::hir`] but one stage earlier
//! (lex + parse only): `summary` lists top-level declarations as
//! `{name, kind}`; `decl:<name>` debug-prints one declaration; `full`
//! returns the bounded `{:#?}` dump. Useful to diagnose a parse- or
//! lowering-level surprise before sema.
//!
//! Entry: `render(program, mode, budget)`.

use serde_json::{json, Value};

use axle_ast::declaration::{Declaration, DeclarationKind, Mutability};
use axle_ast::program::Program;

use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::introspect::{clamp, Budget};

/// The source spelling a **top-level** variable declaration is written with —
/// `const` for an immutable item, `var` for a writable one, `None` for
/// anything else. Every node this runs on comes from `Program::declarations`,
/// so it is always at file scope; a local binding is never reported here.
///
/// `const` is the file-scope spelling (a top-level `let` means the same) and
/// `var` is accepted there and then dropped: a global has no writable lvalue. Sema checks the write (E0004) and
/// discards the marker at lowering, which is why the HIR summary reports
/// effective immutability (`slot_class`) instead.
fn mutability_tag(kind: &DeclarationKind) -> Option<&'static str> {
    let DeclarationKind::Variable(v) = kind else {
        return None;
    };
    Some(match v.mutability {
        Mutability::Immutable => "const",
        Mutability::Mutable => "var",
    })
}

/// The `(name, kind)` of a top-level declaration. `Use` has no name; an `impl`
/// block is named by the trait it gives.
fn name_kind(kind: &DeclarationKind) -> (Option<&str>, &'static str) {
    match kind {
        DeclarationKind::Function(f) => (Some(f.name.as_str()), "function"),
        DeclarationKind::Variable(v) => (Some(v.name.as_str()), "variable"),
        DeclarationKind::Struct(s) => (Some(s.name.as_str()), "struct"),
        DeclarationKind::Class(c) => (Some(c.name.as_str()), "class"),
        DeclarationKind::Exception(e) => (Some(e.name.as_str()), "exception"),
        DeclarationKind::Trait(t) => (Some(t.name.as_str()), "trait"),
        DeclarationKind::Impl(block) => (block.trait_name(), "impl"),
        DeclarationKind::Enum(e) => (Some(e.name.as_str()), "enum"),
        DeclarationKind::TypeAlias(a) => (Some(a.name.as_str()), "type_alias"),
        DeclarationKind::Use(_) => (None, "use"),
    }
}

/// Route an AST query to its mode. An empty mode defaults to `summary`.
pub fn render(program: &Program, mode: &str, budget: &Budget) -> Envelope {
    if mode.is_empty() || mode == "summary" {
        return summary(program);
    }
    if let Some(name) = mode.strip_prefix("decl:") {
        return one_decl(program, name);
    }
    if mode == "full" {
        return full(program, budget);
    }
    Envelope::new(
        Verdict::Fail,
        format!("unknown ast mode `{mode}` (expected: summary | decl:<name> | full)"),
    )
    .with_error(ErrorInfo::tool(
        "E_BAD_MODE",
        format!("unknown ast mode `{mode}`"),
    ))
}

fn summary(program: &Program) -> Envelope {
    let decls: Vec<Value> = program
        .declarations
        .iter()
        .map(|d| {
            let (name, kind) = name_kind(&d.kind);
            let mut row = json!({ "name": name, "kind": kind });
            if let Some(mutability) = mutability_tag(&d.kind) {
                row["mutability"] = json!(mutability);
            }
            row
        })
        .collect();
    Envelope::pass(format!("{} declaration(s)", decls.len()))
        .with_data(json!({ "declarations": decls }))
}

fn one_decl(program: &Program, name: &str) -> Envelope {
    let found = program
        .declarations
        .iter()
        .find(|d| name_kind(&d.kind).0 == Some(name));
    match found {
        Some(decl) => Envelope::pass(format!("AST of `{name}`"))
            .with_data(json!({ "ast": format_decl(decl) })),
        None => Envelope::new(Verdict::Empty, format!("no declaration `{name}`")),
    }
}

fn full(program: &Program, budget: &Budget) -> Envelope {
    let dump = format!("{program:#?}");
    let (text, truncated) = clamp(&dump, budget.full_bytes);
    Envelope::pass(format!(
        "full AST — {} declaration(s)",
        program.declarations.len()
    ))
    .with_data(json!({ "ast": text }))
    .truncated(truncated)
}

fn format_decl(decl: &Declaration) -> String {
    format!("{decl:#?}")
}
