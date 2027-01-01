//! Hover on the name a declaration introduces.
//!
//! A declared name is no expression, so no node answers for it: it is matched
//! against the spans sema stamped on the declarations of the file.

use axle_diagnostics::Span;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirEnumVariant, HirField, HirFunction, HirTraitMethod, HirTypeDef};

use axle_lexer::Token;

use crate::navigation::goto;
use crate::navigation::references::RefTarget;
use crate::navigation::type_refs;

use super::card::Card;
use super::hover_docs::DocCtx;
use super::memory::Binding;
use super::render;

impl DocCtx<'_> {
    /// The card of the declaration whose name is under `offset`.
    pub(super) fn declaration_card(&self, offset: u32) -> Option<Card> {
        self.binding_card(offset)
            .or_else(|| self.function_card(offset))
            .or_else(|| self.constructor_card(offset))
            .or_else(|| self.type_card(offset))
            .or_else(|| self.member_card(offset))
            .or_else(|| self.created_object_card(offset))
            .or_else(|| self.named_type_card(offset))
    }

    /// A parameter or a local, with who holds its value.
    fn binding_card(&self, offset: u32) -> Option<Card> {
        let is_here = |f: &&HirFunction| {
            f.span.is_written_in(self.active()) || f.body.span.is_written_in(self.active())
        };
        for function in self.hir().functions.iter().filter(is_here) {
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
        self.bound_value_card(&param.ty, "parameter", memory)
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
        self.bound_value_card(&local.ty, "local binding", memory)
    }

    /// Whether the word under `offset` is `name`, inside its declaration. The span
    /// alone reaches past the name, over the whole `let`.
    fn is_named_at(&self, offset: u32, declaration: Span, name: &str) -> bool {
        declaration.contains(self.active(), offset) && self.word_at(offset) == Some(name)
    }

    /// `None` for a type the compiler could not resolve: the error says more.
    fn bound_value_card(&self, ty: &HirType, role: &str, memory: Option<String>) -> Option<Card> {
        if ty.contains_error() {
            return None;
        }
        Some(
            Card::of_code(&render::render_type(self.hir(), ty))
                .with_role(role)
                .with_section(self.doc_of_type(ty))
                .with_section(memory),
        )
    }

    /// The signature of `function`. One that names a type the compiler could not
    /// resolve is shown as its author wrote it.
    pub(super) fn signature_of(&self, function: &HirFunction) -> String {
        let mut types = function.params.iter().map(|param| &param.ty);
        let is_resolved =
            !types.any(HirType::contains_error) && !function.return_type.contains_error();
        let written = match is_resolved {
            true => None,
            false => self.written_signature(function),
        };
        written.unwrap_or_else(|| render::function_signature(self.hir(), function))
    }

    fn written_signature(&self, function: &HirFunction) -> Option<String> {
        let head = self.unit().function_head(function)?;
        let signature = Span::with_source(head.source(), head.start(), function.body.span.start());
        let text = self.text_at(signature)?.trim_start_matches("fn ");
        let words: Vec<&str> = text.split_whitespace().collect();
        Some(format!("fn {}", words.join(" ")))
    }

    /// A function or a method: its signature, its doc, and whether it waits.
    fn function_card(&self, offset: u32) -> Option<Card> {
        let function = self.function_named_at(offset)?;
        let signature = self.signature_of(function);
        Some(
            Card::of_code(&signature)
                .with_section(self.doc_of_function(function))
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

    /// The constructor whose own head is under `offset`.
    fn constructor_card(&self, offset: u32) -> Option<Card> {
        let here = |f: &&HirFunction| f.span.is_written_in(self.active());
        let constructor = self.hir().functions.iter().filter(here).find(|f| {
            let head = self.head_of_constructor(f);
            head.is_some_and(|name| name.start() <= offset && offset <= name.end())
        })?;
        self.card_of_constructor(constructor)
    }

    /// The constructor `new Tank(…)` runs, asked from the name of the class. The
    /// allocation is the node of its `new`: the name after it has none.
    fn created_object_card(&self, offset: u32) -> Option<Card> {
        let before = self.unit().tokens_before(self.active(), offset);
        let is_of_the_path = |t: &Token| matches!(t, Token::Identifier(_) | Token::ColonColon);
        let new = before.iter().rev().find(|t| !is_of_the_path(&t.token))?;
        if new.token != Token::New {
            return None;
        }
        let spans = &self.analysis.span_index;
        let node = spans.smallest_enclosing(self.active(), new.span.start())?;
        let (allocation, _) = goto::find_expr_with_fn(self.hir(), node)?;
        let constructor = self.hir().try_function(allocation.allocation_ctor_fid()?)?;
        self.card_of_constructor(constructor)
    }

    /// `None` for a constructor no author of the project wrote: the card of the class
    /// says more.
    fn card_of_constructor(&self, constructor: &HirFunction) -> Option<Card> {
        let name = self.text_at(self.head_of_constructor(constructor)?)?;
        let labels = render::param_labels(self.hir(), constructor).join(", ");
        Some(
            Card::of_code(&format!("{name}({labels})"))
                .with_role("constructor")
                .with_section(self.doc_of_function(constructor)),
        )
    }

    fn head_of_constructor(&self, function: &HirFunction) -> Option<Span> {
        match function.kind {
            HirFunctionKind::Constructor { class, .. } => {
                self.unit().constructor_head(function, class)
            }
            HirFunctionKind::Free
            | HirFunctionKind::Method { .. }
            | HirFunctionKind::StaticMethod { .. }
            | HirFunctionKind::Destructor { .. } => None,
        }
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

    /// A type named where no expression is: an annotation, a header, a bound.
    fn named_type_card(&self, offset: u32) -> Option<Card> {
        let tokens = self.unit().tokens_of(self.active());
        let name = tokens.iter().find_map(|t| match &t.token {
            Token::Identifier(name) if t.span.start() <= offset && offset <= t.span.end() => {
                Some(name.as_str())
            }
            _ => None,
        })?;
        let id = self.hir().types.iter().find_map(|(id, def)| {
            let is_named = type_refs::bare_name(def.name()) == name;
            (is_named && def.instantiated_from().is_none()).then_some(*id)
        })?;
        let def = self.hir().try_type_def(id)?;
        let doc = self
            .doc_for_span(self.hir().type_def_span(id)?)
            .or_else(|| self.stdlib_type_doc(id));
        let written = render::render_type_id(self.hir(), id);
        let code = format!("{} {written}", declaring_keyword(def));
        Some(Card::of_code(&code).with_section(doc))
    }

    /// Whether `offset` is on `State` in `State::Open`: one expression, but the word
    /// names the enum and not the variant.
    pub(super) fn is_on_the_enum_of(&self, expr: &HirExpr, offset: u32) -> bool {
        let Some((_, variant)) = self.unit().variant_named_by(expr) else {
            return false;
        };
        self.word_at(offset) != Some(variant.name.as_str())
    }

    /// A field, an enum variant or the contract of a trait method.
    fn member_card(&self, offset: u32) -> Option<Card> {
        let mut types = self.hir().types_written_in(self.active());
        types.find_map(|(_, def)| self.card_of_member(def, offset))
    }

    fn card_of_member(&self, def: &HirTypeDef, offset: u32) -> Option<Card> {
        let is_named = |declaration, name: &str| self.is_the_name(offset, declaration, name);
        let mut fields = def.declared_fields().iter();
        if let Some(field) = fields.find(|f| is_named(f.span, &f.name)) {
            return self.field_card(field);
        }
        match def {
            HirTypeDef::Enum { variants, .. } => variants
                .iter()
                .find(|v| is_named(v.span, &v.name))
                .map(|variant| self.variant_card(variant)),
            HirTypeDef::Trait { methods, .. } => methods
                .iter()
                .find(|m| is_named(m.span, &m.name))
                .map(|contract| self.contract_card(contract)),
            HirTypeDef::Class { .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// Whether `offset` is on `name`, in the declaration that starts at `declaration`:
    /// the stamped span may be its first word alone, `pub` or `fn`.
    fn is_the_name(&self, offset: u32, declaration: Span, name: &str) -> bool {
        let written = self.unit().narrow_to_name(declaration, name);
        written.is_some_and(|span| span.contains(self.active(), offset))
    }

    fn field_card(&self, field: &HirField) -> Option<Card> {
        if field.ty.contains_error() {
            return None;
        }
        let ty = render::render_type(self.hir(), &field.ty);
        Some(
            Card::of_code(&format!("{} : {ty}", field.name))
                .with_role("field")
                .with_section(self.doc_for_span(field.span))
                .with_section(self.doc_of_type(&field.ty)),
        )
    }

    fn variant_card(&self, variant: &HirEnumVariant) -> Card {
        Card::of_code(&format!("{} = {}", variant.name, variant.discriminant))
            .with_role("enum variant")
            .with_section(self.doc_of_variant(variant))
    }

    fn contract_card(&self, contract: &HirTraitMethod) -> Card {
        Card::of_code(&render::contract_signature(self.hir(), contract))
            .with_role("trait method")
            .with_section(self.doc_for_span(contract.span))
    }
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
