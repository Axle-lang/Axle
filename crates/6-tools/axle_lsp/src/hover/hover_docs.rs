//! Doc-text resolution for hover — maps the symbol / type under the
//! cursor to its rendered axle-doc.
//!
//! Three sources, tried in order by [`crate::hover`]: a *user*
//! declaration in the current document (recovered from its source), a
//! *stdlib* symbol (doc text carried in the embedded metadata), and the
//! *type* a value resolves to (user or imported class/trait/struct/enum).

use axle_common::abi::stdlib_naming;
use axle_common::abi::stdlib_symbol::mangle;
use axle_diagnostics::{SourceId, Span};
use axle_hir_core::ids::{BuiltinId, FunctionId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir_exports::HirFunctionExport;

use crate::hover::doc_comments::{self, DocComments};
use crate::hover::render;
use crate::navigation::unit_view::UnitView;
use crate::session::analysis::{Analysis, AnalysisReport};
use crate::session::stdlib;
use crate::session::word::word_around;

/// What every part of a hover reads: the analysed project, and the text of the
/// open file with its doc comments already scanned. The builders of a hover are
/// its methods.
pub(crate) struct DocCtx<'a> {
    pub(crate) report: &'a AnalysisReport,
    pub(crate) analysis: &'a Analysis,
    pub(crate) src_text: &'a str,
    pub(crate) comments: &'a DocComments,
}

impl<'a> DocCtx<'a> {
    pub(super) fn hir(&self) -> &'a HirProgram {
        &self.analysis.hir
    }

    /// The open file.
    pub(super) fn active(&self) -> SourceId {
        self.report.source_id
    }

    pub(super) fn unit(&self) -> UnitView<'a> {
        UnitView {
            hir: self.hir(),
            source_map: &self.report.source_map,
        }
    }

    /// The text `span` covers, in whichever file it was written.
    pub(super) fn text_at(&self, span: Span) -> Option<&'a str> {
        let text = &self.report.source_map.file(span.source())?.text;
        let written = text.get(span.start() as usize..span.end() as usize)?;
        (span.is_source() && !written.is_empty()).then_some(written)
    }

    /// The identifier `offset` touches in the open file.
    pub(super) fn word_at(&self, offset: u32) -> Option<&'a str> {
        let word = word_around(self.src_text, offset as usize)?;
        self.src_text.get(word).filter(|word| !word.is_empty())
    }

    /// Whether `name` is written after a `.`: a method, whatever it lowers to.
    pub(super) fn follows_a_dot(&self, name: Span) -> bool {
        let file = self.report.source_map.file(name.source());
        file.and_then(|file| file.text.get(..name.start() as usize))
            .is_some_and(|before| before.trim_end().ends_with('.'))
    }

    /// The name of a function as its author declared it.
    pub(super) fn function_name(&self, id: FunctionId) -> String {
        let Some(function) = self.hir().try_function(id) else {
            return "a function".to_string();
        };
        match stdlib_function(&function.name) {
            Some(export) => export.name.clone(),
            None => function.name.clone(),
        }
    }

    /// Markdown for the declaration starting at `span`, resolving its doc
    /// comment from whichever file the declaration lives in. The active
    /// document's source + pre-scanned comments are reused when `span` is in
    /// it (the common, cached case); a declaration in any other compilation-
    /// unit file is read from the [`SourceMap`] and scanned on demand. This is
    /// the one seam that lets hover surface a symbol's docs across files, not
    /// only same-file.
    pub(super) fn doc_for_span(&self, span: Span) -> Option<String> {
        // An imported declaration points at its `use`; the comment above that line
        // is about something else.
        if !span.is_source() {
            return None;
        }
        if span.source() == self.active() {
            return self.comments.markdown_for(self.src_text, span.start());
        }
        let text = &self.report.source_map.file(span.source())?.text;
        DocComments::scan(text).markdown_for(text, span.start())
    }

    /// Markdown documentation for a *user* declaration referenced by
    /// `expr`, recovered from the declaration's own file — same-file via the
    /// cached scan, cross-file via `source_map`.
    pub(crate) fn user_doc(&self, expr: &HirExpr) -> Option<String> {
        let hir = self.hir();
        let span: Span = match &expr.kind {
            HirExprKind::Call(call) => match &call.target {
                HirCallTarget::Function(id) => hir.try_function(*id)?.span,
                HirCallTarget::Method { class, method } => {
                    hir.resolve_method(*class, *method)?.span
                }
                HirCallTarget::Constructor(ty) => hir.type_def_span(*ty)?,
                _ => return None,
            },
            HirExprKind::StructInit(init) => hir.type_def_span(init.ty)?,
            HirExprKind::Field(field) => self.field_span(field.origin, field.index)?,
            _ => return None,
        };
        self.doc_for_span(span)
    }

    /// Markdown documentation for a *stdlib* symbol referenced by `expr`,
    /// read from the embedded metadata (doc text recovered at stdlib build
    /// time). Covers calls to stdlib functions / methods, `new` of a
    /// stdlib class, and stdlib struct literals.
    pub(crate) fn stdlib_doc(&self, expr: &HirExpr) -> Option<String> {
        let hir = self.hir();
        let raw = match &expr.kind {
            HirExprKind::Call(call) => match &call.target {
                HirCallTarget::Function(id) => stdlib_function_doc(&hir.try_function(*id)?.name)?,
                HirCallTarget::Method { class, method } => {
                    // A method's HIR name is qualified (`HashMap.put`); the
                    // metadata keys the doc by the member, so the member is asked
                    // for rather than assumed.
                    let f = hir.resolve_method(*class, *method)?;
                    stdlib_method_doc(&self.type_name_of(*class)?, f.member_name())?
                }
                HirCallTarget::Constructor(ty) => stdlib_class_doc(&self.type_name_of(*ty)?)?,
                // `Console::print` / `println` resolve to a codegen builtin, not
                // a stdlib `FunctionId`, so their doc is recovered by the
                // builtin's bare name rather than through `hir.functions`.
                HirCallTarget::Builtin(id) => builtin_doc(*id)?,
                _ => return None,
            },
            HirExprKind::StructInit(init) => stdlib_class_doc(&self.type_name_of(init.ty)?)?,
            _ => return None,
        };
        Some(doc_comments::render_doc_text(&raw))
    }

    /// Rendered axle-doc of the user-defined class/trait/struct/enum a
    /// value's type resolves to, recovered from the type declaration's own
    /// file — peeling ownership wrappers to the underlying type id. Same-file
    /// declarations reuse the cached scan; a type declared in a sibling
    /// compilation-unit file is read through `source_map`. Returns `None`
    /// when the type is a primitive or imported (see [`Self::type_doc`]).
    pub(crate) fn user_type_doc(&self, ty: &HirType) -> Option<String> {
        let id = ty.peel_class_id()?;
        let span = self.hir().type_def_span(id)?;
        self.doc_for_span(span)
    }

    /// Rendered axle-doc of the class a value's type resolves to, when that
    /// class is an imported (stdlib) one — peeling ownership wrappers
    /// (`HeapOwned` / `Shared` / `Borrow` / `T?` / …) to the underlying class
    /// id. A generic instance name (`ArrayList<i32>`) falls back to its base
    /// (`ArrayList`) so the lookup still hits the export. Returns `None` for
    /// primitives and for user-defined classes (their docs live in source and
    /// are surfaced through [`Self::user_type_doc`] / [`Self::user_doc`]).
    pub(crate) fn type_doc(&self, ty: &HirType) -> Option<String> {
        let id = ty.peel_class_id()?;
        let name = self.type_name_of(id)?;
        let base = name.split('<').next().unwrap_or(&name);
        let raw = stdlib_class_doc(&name).or_else(|| stdlib_class_doc(base))?;
        Some(doc_comments::render_doc_text(&raw))
    }

    /// The docs of the type a value of `ty` has: a user declaration first
    /// (this file or a sibling), then an imported (stdlib) one.
    pub(crate) fn doc_of_type(&self, ty: &HirType) -> Option<String> {
        self.user_type_doc(ty).or_else(|| self.type_doc(ty))
    }

    /// Simple name of a user/stdlib type, or `None` when the id is
    /// unregistered (so a stdlib-doc lookup doesn't run on a fallback name).
    fn type_name_of(&self, id: TypeId) -> Option<String> {
        render::type_name(self.hir(), id)
    }

    /// Declaration span of field `index` on type `origin`.
    fn field_span(&self, origin: TypeId, index: FieldIndex) -> Option<Span> {
        let def = self.hir().try_type_def(origin)?;
        let field = def.declared_fields().get(index.index())?;
        Some(field.span)
    }
}

/// Raw doc text of a codegen builtin (`print` / `println` / …). These
/// lower to a [`BuiltinId`] rather than a stdlib `FunctionId`, so the doc
/// is recovered by the builtin's bare name from whichever stdlib surface
/// carries it — a class method (`Console`) first, then a free function.
fn builtin_doc(id: BuiltinId) -> Option<String> {
    let name = builtins::name_for(id)?;
    let bare = name
        .strip_prefix(stdlib_naming::INTERNAL_PREFIX)
        .unwrap_or(name);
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
    stdlib_functions_named(hir_name).find_map(|f| f.doc.clone())
}

fn stdlib_function(hir_name: &str) -> Option<&'static HirFunctionExport> {
    stdlib_functions_named(hir_name).next()
}

fn stdlib_functions_named(hir_name: &str) -> impl Iterator<Item = &'static HirFunctionExport> + '_ {
    stdlib::stdlib().modules.iter().flat_map(move |module| {
        module.hir.functions.iter().filter(move |f| {
            f.name == hir_name
                || f.link_symbol.as_deref() == Some(hir_name)
                || mangle(&module.path, &f.name) == hir_name
        })
    })
}

/// Raw doc text of a stdlib method, resolved through the class export.
/// `hir_name` is the method's mangled FFI symbol
/// (`__axle_stdlib_collections_HashMap_i32_i32_put`); the bare method
/// name is its trailing segment, matched against the class's method
/// table (so generic mono-dimension suffixes don't get in the way).
fn stdlib_method_doc(class_name: &str, hir_name: &str) -> Option<String> {
    let (_, class) = stdlib::stdlib().find_class_any_module(class_name)?;
    // Several methods can be a `_`-suffix of one mangled name (`get` and
    // `try_get` both end `_get`); the longest is the real trailing segment.
    class
        .methods
        .iter()
        .zip(&class.method_docs)
        .filter(|(method, _)| method_names_symbol(method, hir_name))
        .max_by_key(|(method, _)| method.len())
        .and_then(|(_, doc)| doc.clone())
}

/// Whether `method` is the trailing segment of the mangled symbol `hir_name`.
fn method_names_symbol(method: &str, hir_name: &str) -> bool {
    method == hir_name
        || hir_name
            .strip_suffix(method)
            .is_some_and(|head| head.ends_with('_'))
}

/// Raw doc text of the stdlib class export named `name`.
fn stdlib_class_doc(name: &str) -> Option<String> {
    stdlib::stdlib()
        .find_class_any_module(name)
        .and_then(|(_, class)| class.doc.clone())
}

#[cfg(test)]
mod tests {
    use super::method_names_symbol;

    #[test]
    fn test_method_names_symbol_exact_trailing_segment_matches() {
        assert!(method_names_symbol("put", "__axle_stdlib_HashMap_i32_put"));
        assert!(method_names_symbol("put", "put"));
    }

    #[test]
    fn test_method_names_symbol_partial_word_is_refused() {
        assert!(!method_names_symbol(
            "get",
            "__axle_stdlib_HashMap_i32_forget"
        ));
    }
}
