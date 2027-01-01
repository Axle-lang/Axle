//! The doc an author wrote above a declaration of the project.
//!
//! A doc belongs to one declaration. A member never answers with the doc of the
//! type that holds it, and a value that has no doc of its own shows the one of its
//! type under the name of that type, so the reader knows what is described.
//!
//! Entry: a declaration, or an expression that refers to one. Exit: its rendered
//! doc, `None` when its author wrote none or it comes from the stdlib.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirEnumVariant, HirFunction, HirTypeDef};

use crate::signature_help;

use super::doc_comments::DocComments;
use super::hover_docs::DocCtx;
use super::render;

impl DocCtx<'_> {
    /// The doc of the declaration that starts at `span`, in whichever file of the
    /// project it is. The comments of the open file are already scanned.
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

    /// The doc of a function, a method or a constructor. A class that leaves a method
    /// to the body its trait gives answers with the doc of the contract.
    pub(super) fn doc_of_function(&self, function: &HirFunction) -> Option<String> {
        match self.unit().documented_from(function) {
            Some(head) => self.doc_for_span(head),
            None => self.doc_of_contract(function),
        }
    }

    /// The doc of the trait method `function` is an unwritten copy of.
    fn doc_of_contract(&self, function: &HirFunction) -> Option<String> {
        let class = self.hir().try_type_def(function.kind.class()?)?;
        let HirTypeDef::Class { traits, .. } = class else {
            return None;
        };
        traits.iter().find_map(|id| {
            let HirTypeDef::Trait { methods, .. } = self.hir().try_type_def(*id)? else {
                return None;
            };
            let contract = methods.iter().find(|m| m.name == function.member_name())?;
            self.doc_for_span(contract.span)
        })
    }

    /// The doc of what `expr` refers to, when the project declares it.
    pub(super) fn user_doc(&self, expr: &HirExpr) -> Option<String> {
        let hir = self.hir();
        match &expr.kind {
            HirExprKind::Call(call) => match &call.target {
                HirCallTarget::Constructor(id) => signature_help::resolve_callee(call, hir)
                    .and_then(|constructor| self.doc_of_function(constructor))
                    .or_else(|| self.doc_of_declared_type(*id)),
                HirCallTarget::TraitMethod {
                    trait_id,
                    method_index,
                } => {
                    let contract = hir.trait_method_at(*trait_id, *method_index)?;
                    self.doc_for_span(contract.span)
                }
                HirCallTarget::Function(_)
                | HirCallTarget::Method { .. }
                | HirCallTarget::Builtin(_)
                | HirCallTarget::VectorBuiltin { .. }
                | HirCallTarget::Indirect(_)
                | HirCallTarget::Import(_) => {
                    let callee = hir.resolve_call_fid(&call.target)?;
                    self.doc_of_function(hir.try_function(callee)?)
                }
            },
            HirExprKind::FnValue(id) => self.doc_of_function(hir.try_function(*id)?),
            HirExprKind::Global(id) => {
                let constant = hir.globals.iter().find(|global| global.id == *id)?;
                self.doc_for_span(constant.span)
            }
            HirExprKind::StructInit(init) => self.doc_of_declared_type(init.ty),
            HirExprKind::Field(field) | HirExprKind::SafeField(field) => {
                self.doc_of_field(field.origin, field.index)
            }
            HirExprKind::ScopedPath { .. } | HirExprKind::EnumCtor { .. } => {
                let (_, variant) = self.unit().variant_named_by(expr)?;
                self.doc_of_variant(variant)
            }
            _ => None,
        }
    }

    pub(super) fn doc_of_variant(&self, variant: &HirEnumVariant) -> Option<String> {
        self.doc_for_span(variant.span)
    }

    fn doc_of_field(&self, origin: TypeId, index: FieldIndex) -> Option<String> {
        let fields = self.hir().try_type_def(origin)?.declared_fields();
        self.doc_for_span(fields.get(index.index())?.span)
    }

    fn doc_of_declared_type(&self, id: TypeId) -> Option<String> {
        self.doc_for_span(self.hir().type_def_span(id)?)
    }

    /// The doc of the type a value of `ty` has, under the name of that type: a type
    /// of the project first, then one of the stdlib.
    pub(super) fn doc_of_type(&self, ty: &HirType) -> Option<String> {
        let id = ty.peel_class_id()?;
        let doc = self
            .doc_of_declared_type(id)
            .or_else(|| self.stdlib_type_doc(id))?;
        let name = render::render_type_id(self.hir(), id);
        Some(format!("**`{name}`**\n\n{doc}"))
    }
}
