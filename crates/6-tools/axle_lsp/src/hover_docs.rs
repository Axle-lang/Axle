//! Doc-text resolution for hover — maps the symbol / type under the
//! cursor to its rendered axle-doc.
//!
//! Three sources, tried in order by [`crate::hover`]: a *user*
//! declaration in the current document (recovered from its source), a
//! *stdlib* symbol (doc text carried in the embedded metadata), and the
//! *type* a value resolves to (user or imported class/trait/struct/enum).

use axle_diagnostics::{SourceId, SourceMap, Span};
use axle_hir::ids::{BuiltinId, TypeId};
use axle_hir::{
    builtins, naming, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirType, HirTypeDef,
};

use crate::doc_comments::{self, DocComments};
use crate::{render, stdlib};

/// Doc-resolution context threaded through the hover handlers: the active
/// document's id + cached source/scan, plus the compilation-unit
/// [`SourceMap`] so a declaration in a sibling file can be read on demand.
/// Bundled because the four travel together everywhere a doc is resolved.
pub(crate) struct DocCtx<'a> {
    /// The open document — its source matches the cached `src_text` / scan.
    pub active: SourceId,
    pub src_text: &'a str,
    pub comments: &'a DocComments,
    pub source_map: &'a SourceMap,
}

/// Markdown for the declaration starting at `span`, resolving its doc
/// comment from whichever file the declaration lives in. The active
/// document's source + pre-scanned comments are reused when `span` is in
/// it (the common, cached case); a declaration in any other compilation-
/// unit file is read from the [`SourceMap`] and scanned on demand. This is
/// the one seam that lets hover surface a symbol's docs across files, not
/// only same-file.
fn doc_for_span(span: Span, ctx: &DocCtx) -> Option<String> {
    if span.source() == ctx.active {
        ctx.comments.markdown_for(ctx.src_text, span.start())
    } else {
        let text = &ctx.source_map.file(span.source())?.text;
        DocComments::scan(text).markdown_for(text, span.start())
    }
}

/// Markdown documentation for a *user* declaration referenced by
/// `expr`, recovered from the declaration's own file — same-file via the
/// cached scan, cross-file via `source_map`.
pub(crate) fn user_doc(expr: &HirExpr, hir: &HirProgram, ctx: &DocCtx) -> Option<String> {
    let span: Span = match &expr.kind {
        HirExprKind::Call(call) => match &call.target {
            HirCallTarget::Function(id) => hir.functions.get(id.0 as usize)?.span,
            HirCallTarget::Method { class, method } => hir.resolve_method(*class, *method)?.span,
            HirCallTarget::Constructor(ty) => hir.type_def_span(*ty)?,
            _ => return None,
        },
        HirExprKind::StructInit(init) => hir.type_def_span(init.ty)?,
        HirExprKind::Field(field) => field_span(hir, field.origin, field.index)?,
        _ => return None,
    };
    doc_for_span(span, ctx)
}

/// Markdown documentation for a *stdlib* symbol referenced by `expr`,
/// read from the embedded metadata (doc text recovered at stdlib build
/// time). Covers calls to stdlib functions / methods, `new` of a
/// stdlib class, and stdlib struct literals.
pub(crate) fn stdlib_doc(expr: &HirExpr, hir: &HirProgram) -> Option<String> {
    let raw = match &expr.kind {
        HirExprKind::Call(call) => match &call.target {
            HirCallTarget::Function(id) => {
                stdlib_function_doc(&hir.functions.get(id.0 as usize)?.name)?
            }
            HirCallTarget::Method { class, method } => {
                // A method's HIR name is qualified (`HashMap.put`); the
                // metadata keys the doc by the member, so the member is asked
                // for rather than assumed.
                let f = hir.resolve_method(*class, *method)?;
                stdlib_method_doc(&type_name_of(*class, hir)?, f.member_name())?
            }
            HirCallTarget::Constructor(ty) => stdlib_class_doc(&type_name_of(*ty, hir)?)?,
            // `Console::print` / `println` resolve to a codegen builtin, not
            // a stdlib `FunctionId`, so their doc is recovered by the
            // builtin's bare name rather than through `hir.functions`.
            HirCallTarget::Builtin(id) => builtin_doc(*id)?,
            _ => return None,
        },
        HirExprKind::StructInit(init) => stdlib_class_doc(&type_name_of(init.ty, hir)?)?,
        _ => return None,
    };
    Some(doc_comments::render_doc_text(&raw))
}

/// Raw doc text of a codegen builtin (`print` / `println` / …). These
/// lower to a [`BuiltinId`] rather than a stdlib `FunctionId`, so the doc
/// is recovered by the builtin's bare name from whichever stdlib surface
/// carries it — a class method (`Console`) first, then a free function.
fn builtin_doc(id: BuiltinId) -> Option<String> {
    let name = builtins::name_for(id)?;
    let bare = name.strip_prefix(naming::INTERNAL_PREFIX).unwrap_or(name);
    for module in &stdlib::stdlib().modules {
        if let Some(doc) = module
            .hir
            .classes
            .iter()
            .flat_map(|c| c.methods.iter().zip(&c.method_docs))
            .filter(|(m, _)| m.as_str() == bare)
            .find_map(|(_, d)| d.clone())
        {
            return Some(doc);
        }
    }
    stdlib_function_doc(bare)
}

/// Raw doc text of a stdlib free function. The user-compilation HIR
/// names a stdlib function by its FFI symbol (mangled or `@link(symbol = …)`),
/// so an export matches when its name, its `link_symbol`, or its mangled
/// symbol equals `hir_name`.
fn stdlib_function_doc(hir_name: &str) -> Option<String> {
    use axle_common::abi::stdlib_symbol::mangle;
    for module in &stdlib::stdlib().modules {
        for f in &module.hir.functions {
            let matches = f.name == hir_name
                || f.link_symbol.as_deref() == Some(hir_name)
                || mangle(&module.path, &f.name) == hir_name;
            if matches && f.doc.is_some() {
                return f.doc.clone();
            }
        }
    }
    None
}

/// Raw doc text of a stdlib method, resolved through the class export.
/// `hir_name` is the method's mangled FFI symbol
/// (`__axle_stdlib_collections_HashMap_i32_i32_put`); the bare method
/// name is its trailing segment, matched against the class's method
/// table (so generic mono-dimension suffixes don't get in the way).
fn stdlib_method_doc(class_name: &str, hir_name: &str) -> Option<String> {
    let (_, class) = stdlib::stdlib().find_class_any_module(class_name)?;
    class
        .methods
        .iter()
        .zip(&class.method_docs)
        .find(|(method, _)| hir_name.ends_with(&format!("_{method}")) || *method == hir_name)
        .and_then(|(_, doc)| doc.clone())
}

/// Raw doc text of the stdlib class export named `name`.
fn stdlib_class_doc(name: &str) -> Option<String> {
    stdlib::stdlib()
        .find_class_any_module(name)
        .and_then(|(_, class)| class.doc.clone())
}

/// Rendered axle-doc of the user-defined class/trait/struct/enum a
/// value's type resolves to, recovered from the type declaration's own
/// file — peeling ownership wrappers to the underlying type id. Same-file
/// declarations reuse the cached scan; a type declared in a sibling
/// compilation-unit file is read through `source_map`. Returns `None`
/// when the type is a primitive or imported (see [`type_doc`]).
pub(crate) fn user_type_doc(ty: &HirType, hir: &HirProgram, ctx: &DocCtx) -> Option<String> {
    let id = ty.peel_class_id()?;
    let span = hir.type_def_span(id)?;
    doc_for_span(span, ctx)
}

/// Rendered axle-doc of the class a value's type resolves to, when that
/// class is an imported (stdlib) one — peeling ownership wrappers
/// (`HeapOwned` / `Shared` / `Borrow` / `T?` / …) to the underlying class
/// id. A generic instance name (`ArrayList<i32>`) falls back to its base
/// (`ArrayList`) so the lookup still hits the export. Returns `None` for
/// primitives and for user-defined classes (their docs live in source and
/// are surfaced through `user_type_doc` / `user_doc`).
pub(crate) fn type_doc(ty: &HirType, hir: &HirProgram) -> Option<String> {
    let id = ty.peel_class_id()?;
    let name = type_name_of(id, hir)?;
    let base = name.split('<').next().unwrap_or(&name);
    let raw = stdlib_class_doc(&name).or_else(|| stdlib_class_doc(base))?;
    Some(doc_comments::render_doc_text(&raw))
}

/// Simple name of a user/stdlib type, or `None` when the id is
/// unregistered (so a stdlib-doc lookup doesn't run on a fallback name).
fn type_name_of(id: TypeId, hir: &HirProgram) -> Option<String> {
    render::type_name(hir, id)
}

/// Declaration span of field `index` on type `origin`.
fn field_span(hir: &HirProgram, origin: TypeId, index: u32) -> Option<Span> {
    let (_, def) = hir.types.get(origin.0 as usize)?;
    match def {
        HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. }
        | HirTypeDef::Struct { fields, .. } => fields.get(index as usize).map(|f| f.span),
        _ => None,
    }
}
