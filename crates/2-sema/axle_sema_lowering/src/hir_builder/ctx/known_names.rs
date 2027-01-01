//! The refusals of a name nothing answers to, one door per kind of name.
//!
//! Pipeline role: a lowering site that fails to resolve a name knows only that
//! it failed. What is in scope, what the type has and what may be reached from
//! here lives in the tables of [`LowerCtx`], so the refusal is built here and
//! every site gives the same help: the near name, the members of the type, or
//! the form the author meant (a field called like a method, a class called
//! without `new`).
//!
//! Exit invariant: the node returned for a refused expression is typed
//! [`HirType::Error`], which no later check reports a second time.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::tables::builtin_properties;
use axle_hir_core::tables::primitive_methods;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::pretty;
use axle_hir::program::HirTypeDef;

use super::LowerCtx;
use crate::error::{KnownNames, SemanticError};
use crate::hir_builder::stdlib_class;
use crate::hir_builder::visibility::is_visible_here;

impl LowerCtx {
    /// `receiver.method(…)` where the type has no such method.
    pub(crate) fn unknown_method(
        &mut self,
        receiver: &HirType,
        method: &str,
        span: Span,
    ) -> HirExpr {
        let owner = self.owner_name(receiver);
        let is_field = self.fields_of(receiver).iter().any(|name| name == method);
        let refusal = match (receiver.peel_nullable(), is_field) {
            (HirType::TypeParam(_), _) => {
                SemanticError::method_on_type_parameter(&owner, method, span)
            }
            (_, true) => SemanticError::field_called_as_method(&owner, method, span),
            (_, false) => {
                let known: KnownNames = self
                    .methods_of(receiver)
                    .into_iter()
                    .chain(self.fields_of(receiver))
                    .collect();
                SemanticError::method_not_found(&owner, method, span)
                    .suggesting_member(method, &owner, &known)
            }
        };
        self.err(refusal);
        self.make_error(span, HirType::Error)
    }

    /// Report `receiver.field` where the type has no such field.
    ///
    /// Silent on a receiver whose type failed to resolve, which is already reported.
    pub(crate) fn err_unknown_field(&mut self, receiver: &HirType, field: &str, span: Span) {
        if receiver.contains_error() {
            return;
        }
        let owner = self.owner_name(receiver);
        let fields = self.fields_of(receiver);
        let is_method = self.methods_of(receiver).iter().any(|name| name == field);
        let has_fields = !fields.is_empty() || receiver.peel_class_id().is_some();
        let refusal =
            match (is_method, has_fields) {
                (true, _) => SemanticError::method_read_as_field(&owner, field, span),
                (false, true) => SemanticError::field_not_found(&owner, field, span)
                    .suggesting_member(field, &owner, &fields.into_iter().collect()),
                (false, false) => SemanticError::type_has_no_fields(&owner, field, span),
            };
        self.err(refusal);
    }

    /// Report a name in value position that nothing binds.
    pub(crate) fn err_unknown_variable(&mut self, name: &str, span: Span) {
        let receiver = self.fn_ctx.current_class.map(HirType::User);
        let known: KnownNames = self
            .fn_ctx
            .scope
            .names()
            .chain(self.naming.ids.value_names())
            .map(str::to_owned)
            .chain(receiver.iter().flat_map(|class| self.fields_of(class)))
            .collect();
        self.err(SemanticError::undefined_variable(name, span).suggesting(name, &known));
    }

    /// Report a call to `name`, which is no function: a value, a class called
    /// without `new`, or nothing at all.
    pub(crate) fn err_unknown_function(&mut self, name: &str, span: Span) {
        let refusal = self
            .value_called(name, span)
            .or_else(|| self.type_called(name, span))
            .unwrap_or_else(|| self.naming.ids.undefined_function(name, span));
        self.err(refusal);
    }

    /// Report a call through `callee`, a value that is no function. One already
    /// refused was reported when it was lowered, and says nothing more here.
    pub(crate) fn err_not_callable(&mut self, callee: &HirExpr) {
        if !matches!(callee.ty, HirType::Error) {
            self.err(SemanticError::callee_not_callable(callee.span));
        }
    }

    /// Report `enum_id::variant` where the enum has no such variant.
    pub(crate) fn err_unknown_variant(&mut self, enum_id: TypeId, variant: &str, span: Span) {
        let enum_name = self.pretty_type_id(enum_id);
        let known: KnownNames = match self.program.resolved_def(enum_id) {
            Some(HirTypeDef::Enum { variants, .. }) => {
                variants.iter().map(|v| v.name.as_str()).collect()
            }
            Some(_) | None => KnownNames::default(),
        };
        self.err(
            SemanticError::unknown_enum_variant(&enum_name, variant, span)
                .suggesting_member(variant, &enum_name, &known),
        );
    }

    /// Report a call to `callee` with `found` arguments, where `target` declares
    /// another number. `subst` binds the type parameters of its class.
    pub(crate) fn err_argument_count(
        &mut self,
        target: FunctionId,
        callee: &str,
        subst: &[HirType],
        found: usize,
        span: Span,
    ) {
        let function = self.program.function(target);
        let receiver = usize::from(function.receiver_param().is_some());
        let parameters: Vec<String> = function
            .params
            .iter()
            .skip(receiver)
            .map(|param| {
                let ty = stdlib_class::substitute(&param.ty, subst);
                let ty = pretty::pretty_type_named(&self.program.types, &ty, &function.type_params);
                format!("{} : {ty}", param.name)
            })
            .collect();
        self.err(SemanticError::argument_count_mismatch(
            callee,
            &parameters,
            found,
            span,
        ));
    }

    /// `name(…)` where `name` is a variable that holds no function.
    fn value_called(&self, name: &str, span: Span) -> Option<SemanticError> {
        let symbol = self.fn_ctx.scope.lookup(name)?;
        let ty = self.pretty_type(&symbol.ty);
        Some(SemanticError::value_is_not_a_function(name, &ty, span))
    }

    /// `name(…)` where `name` is a type that is built another way.
    fn type_called(&self, name: &str, span: Span) -> Option<SemanticError> {
        let id = self.naming.ids.lookup_type(name)?;
        if self.naming.sigs.class_type_ids.contains(&id) {
            return Some(SemanticError::class_called_without_new(name, span));
        }
        matches!(
            self.program.resolved_def(id),
            Some(HirTypeDef::Struct { .. })
        )
        .then(|| SemanticError::struct_called(name, span))
    }

    /// What a refusal calls the type of `receiver`: the object behind a handle,
    /// because the members are the object's.
    fn owner_name(&self, receiver: &HirType) -> String {
        match receiver.peel_nullable().peel_class_id() {
            Some(id) => self.pretty_type_id(id),
            None => self.pretty_type(receiver),
        }
    }

    /// The methods `receiver` offers from here, inherited ones included.
    fn methods_of(&self, receiver: &HirType) -> Vec<String> {
        let receiver = receiver.peel_nullable();
        let Some(id) = receiver.peel_class_id() else {
            return primitive_methods::method_names(receiver)
                .map(str::to_owned)
                .collect();
        };
        self.program
            .base_chain(id)
            .filter_map(|class| Some((class, self.naming.sigs.method_tables.get(&class)?)))
            .flat_map(|(class, table)| {
                table
                    .iter()
                    .filter(move |(_, overloads)| {
                        overloads
                            .iter()
                            .any(|entry| is_visible_here(self, entry.sight(class)))
                    })
                    .map(|(name, _)| name.clone())
            })
            .collect()
    }

    /// The fields `receiver` offers from here.
    fn fields_of(&self, receiver: &HirType) -> Vec<String> {
        let receiver = receiver.peel_nullable();
        let layout = receiver
            .peel_class_id()
            .and_then(|id| self.naming.sigs.field_layouts.get(&id));
        match layout {
            Some(fields) => fields
                .iter()
                .filter(|entry| is_visible_here(self, entry.sight()))
                .map(|entry| entry.name.clone())
                .collect(),
            None => builtin_properties::builtin_properties_for(receiver)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint_of_last(ctx: &LowerCtx) -> &str {
        let last = ctx.errors.last().expect("the door reports");
        last.hint.as_deref().expect("with a hint")
    }

    #[test]
    fn test_unknown_method_on_a_string_names_the_near_one() {
        let mut ctx = LowerCtx::new();
        let node = ctx.unknown_method(&HirType::String, "equal", Span::new(0, 1));
        assert_eq!(node.ty, HirType::Error);
        assert_eq!(hint_of_last(&ctx), "Did you mean `equals`?");
    }

    #[test]
    fn test_unknown_method_that_is_a_property_says_to_drop_the_parentheses() {
        let mut ctx = LowerCtx::new();
        ctx.unknown_method(&HirType::String, "length", Span::new(0, 1));
        assert!(hint_of_last(&ctx).contains("Remove the parentheses"));
    }

    #[test]
    fn test_err_unknown_field_on_a_number_says_it_has_none() {
        let mut ctx = LowerCtx::new();
        ctx.err_unknown_field(&HirType::I32, "size", Span::new(0, 1));
        assert!(ctx.errors[0].message.contains("has no fields"));
    }

    #[test]
    fn test_err_unknown_field_that_is_a_method_says_to_call_it() {
        let mut ctx = LowerCtx::new();
        ctx.err_unknown_field(&HirType::String, "equals", Span::new(0, 1));
        assert!(hint_of_last(&ctx).contains("Call it"));
    }
}
