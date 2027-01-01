//! What a hover reads, and the docs of the stdlib.
//!
//! The doc of a declaration of the project is read from its source, by
//! [`super::declared_doc`]; the one of a stdlib symbol is carried in the embedded
//! metadata and found here.

use axle_common::abi::stdlib_naming;
use axle_common::abi::stdlib_symbol::mangle;
use axle_diagnostics::{SourceId, Span};
use axle_hir_core::ids::{BuiltinId, FunctionId, TypeId};
use axle_hir_core::tables::builtins;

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
        UnitView::of_analysis(self.analysis, self.report)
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

    /// Markdown documentation for a *stdlib* symbol referenced by `expr`,
    /// read from the embedded metadata (doc text recovered at stdlib build
    /// time). Covers calls to stdlib functions / methods, `new` of a
    /// stdlib class, and stdlib struct literals.
    pub(crate) fn stdlib_doc(&self, expr: &HirExpr) -> Option<String> {
        let hir = self.hir();
        let raw = match &expr.kind {
            HirExprKind::Call(call) => match &call.target {
                HirCallTarget::Function(id) => {
                    let function = hir.try_function(*id)?;
                    // A function of the project may share the name of a stdlib one.
                    if function.span.is_source() {
                        return None;
                    }
                    stdlib_function_doc(&function.name)?
                }
                HirCallTarget::Method { class, method } => {
                    // A method's HIR name is qualified (`HashMap.put`); the
                    // metadata keys the doc by the member, so the member is asked
                    // for rather than assumed.
                    let f = hir.resolve_method(*class, *method)?;
                    if self.is_of_the_project(*class) {
                        return None;
                    }
                    stdlib_method_doc(&self.type_name_of(*class)?, f.member_name())?
                }
                HirCallTarget::Constructor(ty) => return self.stdlib_type_doc(*ty),
                // `Console::print` / `println` resolve to a codegen builtin, not
                // a stdlib `FunctionId`, so their doc is recovered by the
                // builtin's bare name rather than through `hir.functions`.
                HirCallTarget::Builtin(id) => builtin_doc(*id)?,
                _ => return None,
            },
            HirExprKind::StructInit(init) => return self.stdlib_type_doc(init.ty),
            _ => return None,
        };
        Some(doc_comments::render_doc_text(&raw))
    }

    /// The doc of the stdlib type `id`. A generic instance (`ArrayList<i32>`) is
    /// declared under its base name. `None` for a type of the project, whatever the
    /// stdlib calls the same.
    pub(super) fn stdlib_type_doc(&self, id: TypeId) -> Option<String> {
        if self.is_of_the_project(id) {
            return None;
        }
        let name = self.type_name_of(id)?;
        let base = name.split('<').next().unwrap_or(&name);
        let raw = stdlib_class_doc(&name).or_else(|| stdlib_class_doc(base))?;
        Some(doc_comments::render_doc_text(&raw))
    }

    fn is_of_the_project(&self, id: TypeId) -> bool {
        let declared = self.hir().type_def_span(id);
        declared.is_some_and(|span| span.is_source())
    }

    /// Simple name of a user/stdlib type, or `None` when the id is
    /// unregistered (so a stdlib-doc lookup doesn't run on a fallback name).
    fn type_name_of(&self, id: TypeId) -> Option<String> {
        render::type_name(self.hir(), id)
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
