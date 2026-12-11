//! Declaration dispatcher — routes one declaration to its lowerer.
//!
//! Aggregate types (class, struct, trait, enum) and their members live in
//! [`crate::lower::decls::aggregates`]; this module routes to them and to the
//! function, binding and `use` lowerers, and owns the leading annotations and
//! the `pub` visibility marker shared by every declaration kind.

use axle_ast::declaration::{Declaration, DeclarationKind, TypeAliasDecl, DERIVE};

use crate::doc::Doc;
use crate::lower::layout::verbatim;
use crate::lower::LowerCtx;

use super::aggregates;
use super::annotations::annotation_lines;
use super::binding::const_decl_doc;
use super::enclosure::{Enclosure, MarkerPolicy};
use super::function::function_decl_doc_with;
use super::types::type_str;
use super::use_decl::use_doc;

/// Lower one declaration: its annotations, then its `pub` marker, then
/// the kind-specific body.
pub fn lower_decl(cx: &mut LowerCtx, decl: &Declaration) -> Doc {
    lower_decl_in(cx, decl, Enclosure::NONE)
}

/// [`lower_decl`] for a declaration an enclosing construct has already written
/// part of.
pub(crate) fn lower_decl_in(cx: &mut LowerCtx, decl: &Declaration, enclosure: Enclosure) -> Doc {
    // The verbatim slice already carries the annotations and `pub`.
    if is_verbatim_decl(decl) {
        return verbatim_decl(cx, decl.extent);
    }
    let skipped = decl.annotations.iter().skip(enclosure.annotations_printed);
    let mut parts = annotation_lines(cx, skipped);
    if let Some(marker) = decl.visibility.marker() {
        parts.push(Doc::text(format!("{marker} ")));
    }
    parts.push(lower_decl_kind(
        cx,
        &decl.kind,
        decl.extent,
        enclosure.marker,
    ));
    Doc::concat(parts)
}

/// Whether a declaration must be re-emitted verbatim from source rather
/// than reconstructed: a `trait` or an `impl` block (their method bodies are
/// not rebuilt), or a
/// class, struct or enum carrying `@derive` (whose methods the parser already
/// synthesised in place, so reconstructing them would duplicate them on
/// recompile).
fn is_verbatim_decl(decl: &Declaration) -> bool {
    let derives = decl.annotations.iter().any(|a| a.name == DERIVE);
    match decl.kind {
        DeclarationKind::Trait(_) | DeclarationKind::Impl(_) => true,
        DeclarationKind::Class(_) | DeclarationKind::Struct(_) | DeclarationKind::Enum(_) => {
            derives
        }
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Exception(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => false,
    }
}

/// Re-emit a declaration's exact source text over its extent. Drains the
/// interior comments from the cursor (the slice already contains them) so they
/// are not re-emitted before the following declaration — which would break
/// idempotency.
fn verbatim_decl(cx: &mut LowerCtx, extent: axle_ast::Span) -> Doc {
    let doc = verbatim::verbatim_lines(cx, extent.start(), extent.end());
    let _ = cx.trivia.take_before(extent.end());
    doc
}

/// Route a declaration kind to its lowerer. `extent` is the declaration's
/// source extent; aggregate bodies use its end to drain the comments before
/// their `}`, and a `trait` is re-emitted verbatim over it.
fn lower_decl_kind(
    cx: &mut LowerCtx,
    kind: &DeclarationKind,
    extent: axle_ast::Span,
    marker: MarkerPolicy,
) -> Doc {
    let body_end = extent.end();
    match kind {
        DeclarationKind::Function(f) => function_decl_doc_with(cx, f, marker),
        DeclarationKind::Variable(v) => const_decl_doc(cx, v),
        DeclarationKind::Struct(s) => aggregates::struct_doc(cx, s, body_end),
        DeclarationKind::Class(c) => aggregates::class_doc(cx, c, body_end),
        DeclarationKind::Exception(e) => aggregates::exception_doc(cx, e, body_end),
        // A `trait` or an `impl` block reaches here only through a direct
        // call; `lower_decl` routes it (and `@derive` classes) to the verbatim
        // path first.
        DeclarationKind::Trait(_) | DeclarationKind::Impl(_) => verbatim_decl(cx, extent),
        DeclarationKind::Enum(e) => aggregates::enum_doc(cx, e, body_end),
        DeclarationKind::TypeAlias(t) => type_alias_doc(t),
        DeclarationKind::Use(u) => use_doc(u),
    }
}

/// A `type Alias = Target;` declaration.
fn type_alias_doc(t: &TypeAliasDecl) -> Doc {
    Doc::text(format!("type {} = {};", t.name, type_str(&t.target)))
}
