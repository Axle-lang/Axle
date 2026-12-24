//! Hover on the name a declaration introduces.
//!
//! A declared name is no expression, so no node answers for it: it is matched
//! against the spans sema stamped on the declarations of the file.

use axle_diagnostics::Span;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirEnumVariant, HirField, HirFunction, HirTypeDef};

use crate::navigation::references::RefTarget;

use super::card::Card;
use super::hover_docs::DocCtx;
use super::memory::Binding;
use super::render;

impl DocCtx<'_> {
    /// The card of the declaration whose name is under `offset`.
    pub(super) fn declaration_card(&self, offset: u32) -> Option<Card> {
        self.binding_card(offset)
            .or_else(|| self.function_card(offset))
            .or_else(|| self.type_card(offset))
            .or_else(|| self.member_card(offset))
    }

    /// A parameter or a local, with who holds its value.
    fn binding_card(&self, offset: u32) -> Option<Card> {
        let functions = self.hir().functions.iter().filter(|f| f.span.is_source());
        for function in functions {
            let card = self
                .parameter_card(function, offset)
                .or_else(|| self.local_card(function, offset));
            if card.is_some() {
                return card;
            }
        }
        None
    }

    fn parameter_card(&self, function: &HirFunction, offset: u32) -> Option<Card> {
        let word = self.word_at(offset)?;
        let param = function
            .params
            .iter()
            .filter(|p| p.name == word && p.span.is_written_in(self.active()))
            .find(|p| {
                let declared = RefTarget::Param {
                    fn_id: function.id,
                    param: p.id,
                };
                self.is_declared_at(offset, declared)
            })?;
        let memory = Binding::Param(param.id).memory_section(function);
        Some(self.bound_value_card(&param.ty, "parameter", memory))
    }

    /// A local the compiler wrote carries the span of the construct it serves; it
    /// is nothing the author can hover.
    fn local_card(&self, function: &HirFunction, offset: u32) -> Option<Card> {
        let local = function
            .locals
            .iter()
            .filter(|l| !naming::is_internal(&l.name))
            .find(|l| self.is_named_at(offset, l.span, &l.name))?;
        let memory = Binding::Local(local.id).memory_section(function);
        Some(self.bound_value_card(&local.ty, "local binding", memory))
    }

    /// Whether the word under `offset` is `name`, inside its declaration. The span
    /// alone reaches past the name, over the whole `let`.
    fn is_named_at(&self, offset: u32, declaration: Span, name: &str) -> bool {
        declaration.contains(self.active(), offset) && self.word_at(offset) == Some(name)
    }

    fn bound_value_card(&self, ty: &HirType, role: &str, memory: Option<String>) -> Card {
        Card::of_code(&render::render_type(self.hir(), ty))
            .with_role(role)
            .with_section(self.doc_of_type(ty))
            .with_section(memory)
    }

    /// A function or a method: its signature, its doc, and whether it waits.
    fn function_card(&self, offset: u32) -> Option<Card> {
        let function = self.function_named_at(offset)?;
        let signature = render::function_signature(self.hir(), function);
        Some(
            Card::of_code(&signature)
                .with_section(self.doc_for_span(function.span))
                .with_section(self.wait_section(function)),
        )
    }

    fn function_named_at(&self, offset: u32) -> Option<&HirFunction> {
        let word = self.word_at(offset)?;
        self.hir()
            .functions_written_in(self.active())
            .filter(|f| f.member_name() == word)
            .find(|f| self.is_declared_at(offset, RefTarget::Function(f.id)))
    }

    /// Whether `offset` is on the name `target` is declared under. The span sema
    /// stamps may start before the name, on the `mut` of a parameter.
    fn is_declared_at(&self, offset: u32, target: RefTarget) -> bool {
        let name = target.declaration_name_span(&self.unit());
        name.is_some_and(|name| name.start() <= offset && offset <= name.end())
    }

    /// A type declaration, from its keyword through its name.
    fn type_card(&self, offset: u32) -> Option<Card> {
        for (id, def) in self.hir().types_written_in(self.active()) {
            let Some(head) = self.hir().type_def_span(id) else {
                continue;
            };
            let name = self.unit().type_name_span(id).unwrap_or(head);
            if head.start() <= offset && offset < name.end() {
                let written = render::render_type_id(self.hir(), id);
                let code = format!("{} {written}", declaring_keyword(def));
                return Some(Card::of_code(&code).with_section(self.doc_for_span(head)));
            }
        }
        None
    }

    /// A field or an enum variant.
    fn member_card(&self, offset: u32) -> Option<Card> {
        let is_here = |span: Span| span.contains(self.active(), offset);
        for (_, def) in &self.hir().types {
            if let Some(field) = def.declared_fields().iter().find(|f| is_here(f.span)) {
                return Some(self.field_card(field));
            }
            if let HirTypeDef::Enum { variants, .. } = def {
                if let Some(variant) = variants.iter().find(|v| is_here(v.span)) {
                    return Some(variant_card(variant));
                }
            }
        }
        None
    }

    fn field_card(&self, field: &HirField) -> Card {
        let ty = render::render_type(self.hir(), &field.ty);
        Card::of_code(&format!("{} : {ty}", field.name))
            .with_role("field")
            .with_section(self.doc_of_type(&field.ty))
    }
}

fn variant_card(variant: &HirEnumVariant) -> Card {
    Card::of_code(&format!("{} = {}", variant.name, variant.discriminant)).with_role("enum variant")
}

fn declaring_keyword(def: &HirTypeDef) -> &'static str {
    match def {
        HirTypeDef::Class { .. } => "class",
        HirTypeDef::Exception { .. } => "exception",
        HirTypeDef::Trait { .. } => "trait",
        HirTypeDef::Struct { .. } => "struct",
        HirTypeDef::Enum { .. } => "enum",
        HirTypeDef::Alias { .. } => "type",
    }
}
