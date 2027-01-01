//! `textDocument/definition` handler.
//!
//! A word of a `use` path is read from the text: no node survives the statement.
//! Anywhere else the cursor is mapped to a [`HirNodeId`] through [`SpanIndex`], and
//! the answer is the name of whatever the expression there refers to. A type written
//! in an annotation is no expression either, and is looked up by its name.
//!
//! An expression that refers to nothing declared gives `None`, as the protocol asks.
//!
//! [`SpanIndex`]: axle_hir::query::span_index::SpanIndex

use std::path::Path;

use tower_lsp::lsp_types::{Location, Position, Range, Url};

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, walk_hir_program, HirVisit};

use axle_project::ModulePlace;

use super::references::classify_cursor;
use super::type_refs;
use super::unit_view::UnitView;
use crate::session::conversions::{position_to_offset, to_tower_range};
use crate::session::document::Document;
use crate::session::import_word::{ImportTarget, ImportWord};
use crate::session::word::word_around;

/// Compute a single `Location` that the cursor at `position` resolves to.
pub fn definition_at(doc: &Document, uri: &Url, position: Position) -> Option<Location> {
    let offset = position_to_offset(&doc.rope, position)?;
    if let (Some(file), Some(word)) = (doc.path.as_deref(), ImportWord::at(doc, offset)) {
        return word.definition(file, doc);
    }

    // The offset is mapped to a node, so only the analysis of this very text may
    // answer.
    let (report, analysis) = doc.current_analysis()?;
    let unit = UnitView::of_report(report)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset);
    let declared = node
        .and_then(|node| unit.declaration_named_by(node, doc, offset))
        .or_else(|| unit.type_named(word_at(doc, offset)?))?;
    unit.location_of(declared, uri)
}

fn word_at(doc: &Document, offset: u32) -> Option<&str> {
    let (text, _) = doc.doc_comments();
    text.get(word_around(text, offset as usize)?)
}

impl ImportWord {
    /// Where the word leads: the name of an imported item in its own file, or the
    /// start of a module. A folder has no text to show, so its word leads to the
    /// module the path goes through next.
    fn definition(&self, from: &Path, doc: &Document) -> Option<Location> {
        let (file, range) = match self.target(from, doc)? {
            ImportTarget::Item(item) => {
                let name = item.source.span_to_lsp_range(item.declared.name_span)?;
                (item.file, to_tower_range(name))
            }
            ImportTarget::Module(ModulePlace::File(file)) => (file, Range::default()),
            ImportTarget::Module(ModulePlace::Folder(_)) => {
                (self.next_file(from, doc)?, Range::default())
            }
        };
        Some(Location {
            uri: Url::from_file_path(file).ok()?,
            range,
        })
    }
}

/// A trait-method call navigates to the method contract, which has no name
/// span of its own to narrow to.
fn is_trait_method_call(expr: &HirExpr) -> bool {
    matches!(
        &expr.kind,
        HirExprKind::Call(call) if matches!(call.target, HirCallTarget::TraitMethod { .. })
    )
}

impl UnitView<'_> {
    /// The declaration the expression `node` refers to, at its name.
    ///
    /// The span sema stamps is the first token of a declaration, `fn` or `let`, or
    /// for a method its whole class; the name is where the author wants to land.
    fn declaration_named_by(&self, node: HirNodeId, doc: &Document, offset: u32) -> Option<Span> {
        let (expr, enclosing) = find_expr_with_fn(self.hir, node)?;
        // `Color::Red` is one expression that names two things: the word under the
        // cursor says which.
        if let Some((id, variant)) = self.variant_named_by(&expr) {
            return match word_at(doc, offset)? == variant.name {
                true => Some(variant.span),
                false => self.type_name_span(id),
            };
        }
        if is_trait_method_call(&expr) {
            return self.definition_span(&expr, enclosing);
        }
        classify_cursor(self.hir, node)
            .and_then(|target| target.declaration_name_span(self))
            .or_else(|| self.definition_span(&expr, enclosing))
    }

    /// The name, in its declaration, of the type called `name`.
    fn type_named(&self, name: &str) -> Option<Span> {
        self.type_name_span(type_refs::type_by_name(self.hir, name)?)
    }

    /// The span of whatever `expr` refers to; the declaration head span is
    /// stamped on the `HirTypeDef` by sema, so a type lands on its
    /// `class Foo` / `struct Bar` line rather than the first member.
    fn definition_span(&self, expr: &HirExpr, enclosing: Option<&HirFunction>) -> Option<Span> {
        use HirExprKind::*;
        match &expr.kind {
            Local(id) => enclosing.and_then(|f| local_span(f, *id)),
            Param(id) => enclosing.and_then(|f| param_span(f, *id)),
            Call(call) => self.call_target_span(&call.target),
            Global(id) => {
                let global = self.hir.globals.iter().find(|global| global.id == *id);
                global.map(|global| global.span)
            }
            Field(f) | SafeField(f) => self.field_span(f.origin, f.index),
            StructInit(s) => self.hir.type_def_span(s.ty),
            ScopedPath { namespace, .. } => self.hir.type_def_span(*namespace),
            Cast(c) => self.type_head_span(&c.to),
            TypeCheck(tc) => self.hir.type_def_span(tc.against),
            // Nothing meaningful to navigate to for literals, operators,
            // control flow, allocations, etc.
            _ => None,
        }
    }

    fn call_target_span(&self, target: &HirCallTarget) -> Option<Span> {
        use HirCallTarget::*;
        match target {
            Function(id) => self.hir.try_function(*id).map(|f| f.span),
            Method { class, .. } => self.hir.type_def_span(*class),
            TraitMethod {
                trait_id,
                method_index,
            } => self
                .hir
                .trait_method_at(*trait_id, *method_index)
                .map(|method| method.span)
                .or_else(|| self.hir.type_def_span(*trait_id)),
            Constructor(id) => self.hir.type_def_span(*id),
            Builtin(_) | VectorBuiltin { .. } | Indirect(_) | Import(_) => None,
        }
    }

    fn field_span(&self, class: TypeId, index: FieldIndex) -> Option<Span> {
        let def = self.hir.try_type_def(class)?;
        def.declared_fields().get(index.index()).map(|f| f.span)
    }

    fn type_head_span(&self, ty: &HirType) -> Option<Span> {
        match ty {
            HirType::User(id) => self.hir.type_def_span(*id),
            _ => None,
        }
    }
}

fn local_span(f: &HirFunction, id: LocalId) -> Option<Span> {
    f.locals.iter().find(|l| l.id == id).map(|l| l.span)
}

fn param_span(f: &HirFunction, id: ParamId) -> Option<Span> {
    f.params.iter().find(|p| p.id == id).map(|p| p.span)
}

/// Locate the `HirExpr` matching `target` and the function that
/// encloses it (if any). Returning both lets callers resolve `Local`
/// and `Param` references against their declaring function.
pub(crate) fn find_expr_with_fn(
    hir: &HirProgram,
    target: HirNodeId,
) -> Option<(HirExpr, Option<&HirFunction>)> {
    let mut v = Finder {
        target,
        found: None,
        fn_of_match: None,
        current_fn: None,
    };
    walk_hir_program(&mut v, hir);
    let found = v.found?;
    let enclosing = v.fn_of_match.and_then(|fid| hir.try_function(fid));
    Some((found, enclosing))
}

struct Finder {
    target: HirNodeId,
    found: Option<HirExpr>,
    fn_of_match: Option<axle_hir_core::ids::FunctionId>,
    current_fn: Option<axle_hir_core::ids::FunctionId>,
}

impl HirVisit for Finder {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        axle_hir::visitor::walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_some() {
            return;
        }
        if expr.id == self.target {
            self.found = Some(expr.clone());
            self.fn_of_match = self.current_fn;
            return;
        }
        walk_hir_expr(self, expr);
    }
}
