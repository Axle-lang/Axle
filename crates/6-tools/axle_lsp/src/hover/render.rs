//! Type rendering for the LSP — the single source of truth.
//!
//! Every user-facing type spelling (hover, signature help, inlay hints,
//! the document outline, completion details) routes through here so the
//! LSP shows the exact same surface as compiler diagnostics. The
//! rendering itself is [`axle_hir::pretty`] — the SSOT sema already uses
//! for its own error messages; this module is the LSP's thin entry point
//! onto it, so the two can never drift (`Point*`, `Array<T>`, `null` are
//! spelled once).

use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::pretty;
use axle_hir::program::{HirFunction, HirProgram};

/// Render a resolved [`HirType`] to its Axle surface spelling.
pub fn render_type(hir: &HirProgram, ty: &HirType) -> String {
    pretty::pretty_type(&hir.types, ty)
}

/// Like [`render_type`] but resolves [`HirType::TypeParam`] indices against
/// `type_params` — the declared generic parameter names of the enclosing
/// function — so `fn id<T>(x: T) : T` renders with `T` rather than `T0`.
fn render_type_named(hir: &HirProgram, ty: &HirType, type_params: &[String]) -> String {
    pretty::pretty_type_named(&hir.types, ty, type_params)
}

/// One `name: Type` label per *user-facing* parameter — the synthetic
/// `self` receiver sema stamps at `params[0]` of methods/ctors is
/// skipped, so labels line up with the arguments the user types.
pub fn param_labels(hir: &HirProgram, f: &HirFunction) -> Vec<String> {
    let params = match f.params.split_first() {
        Some((first, rest)) if first.name == naming::SELF_PARAM_NAME => rest,
        _ => &f.params[..],
    };
    params
        .iter()
        .map(|p| {
            format!(
                "{}: {}",
                p.name,
                render_type_named(hir, &p.ty, &f.type_params)
            )
        })
        .collect()
}

/// The *user-facing* parameter names — the synthetic `self` receiver
/// sema stamps at `params[0]` of methods/ctors is skipped, mirroring
/// [`param_labels`]. Names only, no types: a call snippet needs the
/// placeholder text, not the spelling.
pub fn param_names(hir: &HirProgram, f: &HirFunction) -> Vec<String> {
    let _ = hir; // signature kept uniform with `param_labels`; names need no type table
    let params = match f.params.split_first() {
        Some((first, rest)) if first.name == naming::SELF_PARAM_NAME => rest,
        _ => &f.params[..],
    };
    params.iter().map(|p| p.name.clone()).collect()
}

/// Assemble an LSP snippet string for a call: `name()$0` with no
/// parameters, otherwise `name(${1:p0}, ${2:p1}, …)$0` with one tab stop
/// per placeholder and a final `$0` exit. Placeholder text is escaped per
/// LSP snippet syntax (`$`, `}`, `\` and a `,` inside a choice/placeholder
/// carry meaning), so a parameter name never breaks the snippet grammar.
pub fn call_snippet(name: &str, placeholders: &[String]) -> String {
    if placeholders.is_empty() {
        return format!("{name}()$0");
    }
    let body = placeholders
        .iter()
        .enumerate()
        .map(|(i, p)| format!("${{{}:{}}}", i + 1, escape_snippet(p)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{name}({body})$0")
}

/// Backslash-escape the characters that carry meaning inside an LSP
/// snippet placeholder (`$` tab-stop, `}` placeholder close, `,` choice
/// separator, `\` the escape itself), so arbitrary parameter text stays
/// inert literal content.
fn escape_snippet(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '$' | '}' | ',' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// The ` ! E1, E2` error-set suffix of a function, or an empty string when
/// it declares no failures. Mirrors the source `!` spelling so a hover or
/// signature help shows what a call can fail with — not just its value type.
pub fn error_set_suffix(hir: &HirProgram, f: &HirFunction) -> String {
    if f.throws.is_empty() {
        return String::new();
    }
    // Render the bare exception class name (`IOException`), not its
    // storage spelling (`IOException*`): an error set names types, the
    // `!` already carries the "by failure" meaning.
    let set = f
        .throws
        .iter()
        .map(|t| match t.peel_class_id() {
            Some(id) => render_type_id(hir, id),
            None => render_type_named(hir, t, &f.type_params),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(" ! {set}")
}

/// The source modifier keywords that precede `fn` in a declaration
/// (`static async fn …`), in source order, read straight off the
/// function's stamped facts. Empty for a plain free function. `extern "C"`
/// is intentionally omitted — it is an FFI implementation detail, not
/// part of the surface a caller reasons about.
fn fn_qualifiers(f: &HirFunction) -> String {
    let mut out = String::new();
    if matches!(f.kind, HirFunctionKind::StaticMethod { .. }) {
        out.push_str("static ");
    }
    if f.is_async {
        out.push_str("async ");
    }
    out
}

/// Assemble the canonical signature spelling from pre-rendered labels,
/// including the source modifier keywords (`static` / `async` / …), the
/// generic type-parameter clause (`<T, U>`), and the `!` error set so the
/// rendered surface matches the source.
pub fn signature_from_labels(hir: &HirProgram, f: &HirFunction, labels: &[String]) -> String {
    let type_clause = if f.type_params.is_empty() {
        String::new()
    } else {
        format!("<{}>", f.type_params.join(", "))
    };
    format!(
        "{}fn {}{}({}) : {}{}",
        fn_qualifiers(f),
        f.name,
        type_clause,
        labels.join(", "),
        render_type_named(hir, &f.return_type, &f.type_params),
        error_set_suffix(hir, f),
    )
}

/// Render a function's signature (`fn name(p: T, …) : R`) for a hover,
/// outline detail, or completion detail — one spelling, shared.
pub fn function_signature(hir: &HirProgram, f: &HirFunction) -> String {
    signature_from_labels(hir, f, &param_labels(hir, f))
}

/// Render a [`TypeId`] to its declared name (`TypeId(N)` if the id hasn't
/// been registered).
pub fn render_type_id(hir: &HirProgram, id: TypeId) -> String {
    pretty::pretty_type_id(&hir.types, id)
}

/// The declared name of a user type, or `None` when it isn't registered —
/// for callers that must distinguish a real type from a fallback.
pub fn type_name(hir: &HirProgram, id: TypeId) -> Option<String> {
    pretty::type_name(&hir.types, id).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::call_snippet;

    #[test]
    fn test_call_snippet_no_params_emits_empty_parens_and_exit() {
        assert_eq!(call_snippet("f", &[]), "f()$0");
    }

    #[test]
    fn test_call_snippet_two_params_numbers_tab_stops() {
        let placeholders = ["a".to_owned(), "b".to_owned()];
        assert_eq!(call_snippet("f", &placeholders), "f(${1:a}, ${2:b})$0");
    }

    #[test]
    fn test_call_snippet_placeholder_with_special_chars_is_escaped() {
        let placeholders = ["a,b".to_owned()];
        assert_eq!(call_snippet("f", &placeholders), "f(${1:a\\,b})$0");
    }
}
