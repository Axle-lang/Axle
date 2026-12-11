//! Export-backed signature help for stdlib statics and codegen builtins.
//!
//! A stdlib static (`Console::println`) or a codegen builtin has no user
//! `HirFunction` body: the HIR resolves it to a `HirCallTarget::Builtin`,
//! and the user-class resolvers decline it. Its signature lives instead in
//! the embedded stdlib metadata export, which carries the source parameter
//! names + types. This module resolves that export — by namespace + method
//! (the lexical `Namespace::method(` path) or by a builtin's bare method
//! name (the complete-call HIR path) — and renders a [`SignatureHelp`] from
//! it, mirroring the HIR-path `render` in [`super`].
//!
//! Entry invariant: a stdlib namespace / method name (or a builtin id) and
//! the active argument index from the rope.
//! Exit invariant: a rendered [`SignatureHelp`], or `None` when no public
//! stdlib `static fn` of that name exists.

use tower_lsp::lsp_types::{
    Documentation, MarkupContent, MarkupKind, ParameterInformation, ParameterLabel, SignatureHelp,
    SignatureInformation,
};

use axle_common::abi::stdlib_naming;
use axle_hir_core::ids::BuiltinId;
use axle_hir_core::naming;
use axle_hir_core::naming::Visibility;
use axle_hir_core::tables::builtins;

use axle_hir_exports::{HirClassExport, HirFunctionExport};

use crate::completion::{format_type_ref, stdlib_static_export};
use crate::hover::doc_comments;
use crate::session::stdlib::stdlib;

/// Render a [`SignatureHelp`] from a stdlib metadata export, clamping the
/// raw active index to the last declared parameter so an over-typed call
/// still highlights a valid slot. Reads the parameter names + types off the
/// export (a stdlib static / builtin carries no `HirFunction` to read), and
/// mirrors the HIR-path renderer so the surfaced popup is identical.
pub(super) fn render_export(export: &HirFunctionExport, active_raw: u32) -> SignatureHelp {
    let labels = param_labels(export);
    let max_param = labels.len().saturating_sub(1) as u32;
    let active = active_raw.min(max_param);
    let label = format!(
        "{}({}) : {}",
        bare_name(&export.name),
        labels.join(", "),
        format_type_ref(&export.return_type),
    );
    let parameters: Vec<ParameterInformation> = labels
        .iter()
        .map(|p| ParameterInformation {
            label: ParameterLabel::Simple(p.clone()),
            documentation: None,
        })
        .collect();
    let signature = SignatureInformation {
        label,
        documentation: export
            .doc
            .as_deref()
            .map(doc_comments::render_doc_text)
            .filter(|md| !md.is_empty())
            .map(|value| {
                Documentation::MarkupContent(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value,
                })
            }),
        parameters: Some(parameters),
        active_parameter: Some(active),
    };
    SignatureHelp {
        signatures: vec![signature],
        active_signature: Some(0),
        active_parameter: Some(active),
    }
}

/// The hover signature of a codegen builtin, `static fn println(text: string) : void`,
/// read off the stdlib export that declares it.
pub(crate) fn builtin_signature(id: BuiltinId) -> Option<String> {
    let export = resolve_builtin_export(id)?;
    Some(format!(
        "static fn {}({}) : {}",
        bare_name(&export.name),
        param_labels(export).join(", "),
        format_type_ref(&export.return_type),
    ))
}

/// One `name: Type` label per parameter of a stdlib static export. A static
/// has no synthetic `self` at index 0, so every slot is user-facing; the
/// name comes from `param_names` (index-aligned, possibly shorter than
/// `params`), falling back to a positional `p1, p2, …` of the same arity.
fn param_labels(export: &HirFunctionExport) -> Vec<String> {
    export
        .params
        .iter()
        .enumerate()
        .map(|(i, ty)| {
            let name = export
                .param_names
                .get(i)
                .cloned()
                .unwrap_or_else(|| format!("p{}", i + 1));
            format!("{}: {}", name, format_type_ref(ty))
        })
        .collect()
}

/// The bare method name of a stdlib export keyed by its qualified
/// `Class.method` name — its trailing segment, so the popup reads
/// `println(…)` rather than `Console.println(…)`.
fn bare_name(qualified: &str) -> &str {
    qualified
        .rsplit_once(naming::LLVM_SEP)
        .map(|(_, rest)| rest)
        .unwrap_or(qualified)
}

/// The public `static fn` export of `Namespace::method`, or `None` when the
/// namespace names no stdlib class exposing such a static. Backs the lexical
/// `Namespace::method(` path once the user-class resolver has declined it.
pub(super) fn resolve_stdlib_static_export(
    namespace: &str,
    method: &str,
) -> Option<&'static HirFunctionExport> {
    for module in &stdlib().modules {
        if !module.hir.classes.iter().any(|c| c.name == namespace) {
            continue;
        }
        if let Some(export) = public_static(stdlib_static_export(&module.hir, namespace, method)) {
            return Some(export);
        }
    }
    None
}

/// The public `static fn` export of the codegen builtin `id`, recovered by
/// the builtin's bare method name across every stdlib class. A complete call
/// that lowered to `HirCallTarget::Builtin` (`Console::println("x")`) carries
/// only that name, so the unique public static declaring it supplies the
/// signature.
pub(super) fn resolve_builtin_export(id: BuiltinId) -> Option<&'static HirFunctionExport> {
    let name = builtins::name_for(id)?;
    let method = name
        .strip_prefix(stdlib_naming::INTERNAL_PREFIX)
        .unwrap_or(name);
    for module in &stdlib().modules {
        for cls in &module.hir.classes {
            if let Some(export) =
                public_static(stdlib_static_export(&module.hir, &cls.name, method))
            {
                return Some(export);
            }
        }
    }
    None
}

/// Keep an export only when it is a `static fn` exposed publicly — the two
/// gates `::`-scoped resolution applies, so the popup never surfaces an
/// instance method or a non-public symbol.
fn public_static(export: Option<&HirFunctionExport>) -> Option<&HirFunctionExport> {
    export.filter(|e| e.is_static && e.visibility == Visibility::Public)
}

/// The stdlib class export named `class_name`, across every module. Backs the
/// `new StdlibClass(` constructor popup: a stdlib class's synthetic ctor is
/// named after its FFI symbol (`__axle_stdlib_net_Socket_new`), not the
/// canonical `Socket::__ctor` the user-HIR lookup expects, so its parameter
/// types are recovered from the metadata instead.
pub(super) fn resolve_stdlib_class(class_name: &str) -> Option<&'static HirClassExport> {
    stdlib()
        .modules
        .iter()
        .find_map(|m| m.hir.classes.iter().find(|c| c.name == class_name))
}

/// Render a [`SignatureHelp`] for a stdlib class constructor from its export.
/// Each slot reads `<name>: <Type>` using `ctor_param_names` (falling back to
/// a positional `p{i}` for a missing name), and its `@param` description is
/// parsed off `ctor_doc` and bound to the matching slot. The constructor's
/// description becomes the signature-level documentation.
pub(super) fn render_ctor(cls: &HirClassExport, active_raw: u32) -> SignatureHelp {
    let names: Vec<String> = cls
        .ctor_params
        .iter()
        .enumerate()
        .map(|(i, _)| ctor_param_name(cls, i))
        .collect();
    let labels: Vec<String> = cls
        .ctor_params
        .iter()
        .zip(&names)
        .map(|(ty, name)| format!("{}: {}", name, format_type_ref(ty)))
        .collect();
    let param_docs = cls
        .ctor_doc
        .as_deref()
        .map(doc_comments::doc_text_params)
        .unwrap_or_default();
    let max_param = labels.len().saturating_sub(1) as u32;
    let active = active_raw.min(max_param);
    let parameters: Vec<ParameterInformation> = labels
        .iter()
        .zip(&names)
        .map(|(label, name)| ctor_param_info(label, name, &param_docs))
        .collect();
    let signature = SignatureInformation {
        label: format!("{}({})", cls.name, labels.join(", ")),
        documentation: cls
            .ctor_doc
            .as_deref()
            .map(doc_comments::render_doc_text)
            .filter(|md| !md.is_empty())
            .map(markup),
        parameters: Some(parameters),
        active_parameter: Some(active),
    };
    SignatureHelp {
        signatures: vec![signature],
        active_signature: Some(0),
        active_parameter: Some(active),
    }
}

/// The user-facing name of constructor slot `i`: the source spelling when
/// recorded, else a positional `p{i+1}` so the slot still reads.
fn ctor_param_name(cls: &HirClassExport, i: usize) -> String {
    cls.ctor_param_names
        .get(i)
        .cloned()
        .unwrap_or_else(|| format!("p{}", i + 1))
}

/// One constructor [`ParameterInformation`], with the `@param` body keyed by
/// the slot's source name attached as its documentation (omitted when the
/// doc names no such parameter).
fn ctor_param_info(
    label: &str,
    name: &str,
    param_docs: &[(String, String)],
) -> ParameterInformation {
    ParameterInformation {
        label: ParameterLabel::Simple(label.to_string()),
        documentation: param_docs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, desc)| desc.trim())
            .filter(|desc| !desc.is_empty())
            .map(|desc| markup(desc.to_string())),
    }
}

/// Wrap rendered Markdown as LSP [`Documentation`].
fn markup(value: String) -> Documentation {
    Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value,
    })
}
