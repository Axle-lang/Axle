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
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTraitMethod};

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

/// The parameters the author fills: the receiver, which a call writes before the
/// dot, is left out.
fn filled_parameters(f: &HirFunction) -> &[HirParameter] {
    match f.params.split_first() {
        Some((first, rest)) if first.name == naming::SELF_PARAM_NAME => rest,
        Some(_) | None => &f.params,
    }
}

/// One `name: Type` label per parameter the author fills.
pub fn param_labels(hir: &HirProgram, f: &HirFunction) -> Vec<String> {
    labels_of(hir, filled_parameters(f), &f.type_params)
}

fn labels_of(hir: &HirProgram, params: &[HirParameter], type_params: &[String]) -> Vec<String> {
    params
        .iter()
        .map(|p| format!("{}: {}", p.name, render_type_named(hir, &p.ty, type_params)))
        .collect()
}

/// The names of the parameters the author fills, in the order of [`param_labels`].
pub fn param_names(f: &HirFunction) -> Vec<String> {
    names_of(filled_parameters(f))
}

/// The names of `params`.
pub fn names_of(params: &[HirParameter]) -> Vec<String> {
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

/// The ` ! E1, E2` suffix of a signature, empty when nothing is thrown. An error
/// set names classes, so `IOException` is written without the `*` of its storage.
fn error_set_suffix(hir: &HirProgram, throws: &[HirType], type_params: &[String]) -> String {
    if throws.is_empty() {
        return String::new();
    }
    let names: Vec<String> = throws
        .iter()
        .map(|t| match t.peel_class_id() {
            Some(id) => render_type_id(hir, id),
            None => render_type_named(hir, t, type_params),
        })
        .collect();
    format!(" ! {}", names.join(", "))
}

/// What a declaration writes before its `fn`. `extern "C"` is left out: it says
/// how the function links, not how it is called.
fn fn_qualifiers(f: &HirFunction) -> &'static str {
    match f.kind {
        HirFunctionKind::StaticMethod { .. } => "static ",
        _ => "",
    }
}

/// Assemble the canonical signature spelling from pre-rendered labels,
/// including the source modifier keywords (`static` / …), the
/// generic type-parameter clause (`<T, U>`), and the `!` error set so the
/// rendered surface matches the source.
pub fn signature_from_labels(hir: &HirProgram, f: &HirFunction, labels: &[String]) -> String {
    signature_named(hir, f, &f.name, labels)
}

/// [`signature_from_labels`] under another name than the one `f` links to.
pub(crate) fn signature_named(
    hir: &HirProgram,
    f: &HirFunction,
    name: &str,
    labels: &[String],
) -> String {
    let type_clause = match f.type_params.is_empty() {
        true => String::new(),
        false => format!("<{}>", f.type_params.join(", ")),
    };
    format!(
        "{}fn {name}{type_clause}({}) : {}{}",
        fn_qualifiers(f),
        labels.join(", "),
        render_type_named(hir, &f.return_type, &f.type_params),
        error_set_suffix(hir, &f.throws, &f.type_params),
    )
}

/// Render a function's signature (`fn name(p: T, …) : R`) for a hover,
/// outline detail, or completion detail — one spelling, shared.
pub fn function_signature(hir: &HirProgram, f: &HirFunction) -> String {
    signature_from_labels(hir, f, &param_labels(hir, f))
}

/// The labels of a trait method's parameters.
pub(crate) fn contract_labels(hir: &HirProgram, method: &HirTraitMethod) -> Vec<String> {
    labels_of(hir, &method.params, &[])
}

/// The signature of a trait method, which no function body answers for.
pub(crate) fn contract_signature(hir: &HirProgram, method: &HirTraitMethod) -> String {
    format!(
        "fn {}({}) : {}{}",
        method.name,
        contract_labels(hir, method).join(", "),
        render_type(hir, &method.return_type),
        error_set_suffix(hir, &method.throws, &[]),
    )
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
