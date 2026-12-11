//! The named constants a global's initialiser may read.
//!
//! Pipeline role: pass 1 registers globals in source order, and one global's
//! initialiser may name another (`const B : i32 = A * 2;`). Entry: the unit's
//! top-level declarations. Exit: a name resolves to the value it folds to, or
//! to nothing when it names no constant or sits on a cycle.
//!
//! # Where a name is found
//!
//! 1. A global already registered — declared above, or imported from a
//!    dependency — whose folded value is read off the program.
//! 2. A global declared **below**: pass 1 reserves ids so that source order
//!    does not matter, and a constant is no exception. It is folded on demand
//!    and remembered, so the registration that follows reuses the value rather
//!    than folding (and diagnosing) it a second time.
//!
//! A name found on the stack of constants being folded is a cycle, reported
//! once at the reader. A file-scope `var` is a variable, not a constant,
//! and no read of it folds, whichever side of the reader it sits on.
//!
//! A read that fails answers [`FoldedConst::poison`] after reporting once, so
//! the operators above it stay silent instead of reporting the same mistake
//! again as a mismatch.
//!
//! # Why a global's id indexes `program.globals`
//!
//! Every crate of a workspace is lowered into the one merged program,
//! dependencies first, and a dependency's `pub const` is bound under its local
//! name by an import that carries the merged-program id. A name that resolves
//! but has no slot is therefore a broken table, and is refused as a
//! non-constant rather than read as a zero.

use std::collections::HashMap;

use axle_ast::declaration::VariableDecl;
use axle_ast::declaration::{DeclarationKind, Mutability};
use axle_ast::program::Program;
use axle_diagnostics::Span;

use super::folded_const::FoldedConst;
use super::global_const_eval::eval_global_const;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// The top-level constants of one compilation unit, by name.
#[derive(Default)]
pub(super) struct GlobalConstants<'a> {
    /// Every top-level variable of the unit, so a name declared further down
    /// resolves. The first declaration of a name wins: a second one is
    /// reported as a duplicate where it is registered.
    declared: HashMap<&'a str, &'a VariableDecl>,
    /// Constants folded ahead of their registration.
    settled: HashMap<&'a str, FoldedConst>,
    /// Constants being folded right now, outermost first. Owned names: a
    /// registration hands over a declaration that outlives only its own call.
    folding: Vec<String>,
}

impl<'a> GlobalConstants<'a> {
    /// Index the unit's top-level variables by name.
    pub(super) fn of_unit(ast: &'a Program) -> Self {
        let mut declared = HashMap::new();
        for declaration in &ast.declarations {
            if let DeclarationKind::Variable(variable) = &declaration.kind {
                declared.entry(variable.name.as_str()).or_insert(variable);
            }
        }
        Self {
            declared,
            ..Self::default()
        }
    }

    /// The value of `variable`, for its registration: the one it was folded to
    /// when a constant above read it, else the fold of its initialiser.
    ///
    /// The fold runs with the name on the stack, so a constant that reaches
    /// itself through others is a cycle whichever of them is registered first.
    pub(super) fn value_for_registration(
        &mut self,
        ctx: &mut LowerCtx,
        variable: &VariableDecl,
    ) -> FoldedConst {
        if let Some(folded) = self.settled.remove(variable.name.as_str()) {
            return folded;
        }
        self.folding.push(variable.name.clone());
        let folded = eval_global_const(ctx, self, variable, variable.span);
        self.folding.pop();
        folded
    }

    /// The constant `name` stands for, read by the constant `reader` while it
    /// is being folded. A name that is no constant, or sits on a cycle, is
    /// reported once, at `span`, and answers [`FoldedConst::poison`].
    pub(super) fn read(
        &mut self,
        ctx: &mut LowerCtx,
        reader: &str,
        name: &str,
        span: Span,
    ) -> FoldedConst {
        let declaration = self.declared.get(name).copied();
        let is_mutable =
            declaration.is_some_and(|variable| variable.mutability == Mutability::Mutable);
        if is_mutable {
            return not_a_constant(ctx, reader, name, span);
        }
        if let Some(folded) = self.settled.get(name) {
            return folded.clone();
        }
        if let Some(registered) = read_registered(ctx, reader, name, span) {
            return registered;
        }
        let Some(variable) = declaration else {
            return not_a_constant(ctx, reader, name, span);
        };
        self.fold_ahead(ctx, variable, span)
    }

    /// Fold a constant declared further down, on behalf of the constant reading
    /// it, and remember the value for its own registration. A name already on
    /// the stack is a cycle, reported at the reader.
    fn fold_ahead(
        &mut self,
        ctx: &mut LowerCtx,
        variable: &'a VariableDecl,
        span: Span,
    ) -> FoldedConst {
        let on_the_stack = self.folding.contains(&variable.name);
        if on_the_stack {
            ctx.err(SemanticError::global_const_cycle(&variable.name, span));
            return FoldedConst::poison();
        }
        let folded = self.value_for_registration(ctx, variable);
        self.settled.insert(variable.name.as_str(), folded.clone());
        folded
    }
}

/// The value of a global already registered — declared above, or imported from
/// a dependency — or `None` when `name` is not registered.
///
/// A registered name with no slot in the program is a broken table, refused as
/// a non-constant rather than read as a zero.
fn read_registered(
    ctx: &mut LowerCtx,
    reader: &str,
    name: &str,
    span: Span,
) -> Option<FoldedConst> {
    let (id, _) = ctx.naming.ids.lookup_global(name)?;
    let Some(global) = ctx.program.globals.get(id.0 as usize) else {
        return Some(not_a_constant(ctx, reader, name, span));
    };
    Some(FoldedConst {
        ty: global.ty.clone(),
        value: global.init.clone(),
    })
}

/// `name` is read as a constant and is none: reported once, against the
/// constant that read it.
fn not_a_constant(ctx: &mut LowerCtx, reader: &str, name: &str, span: Span) -> FoldedConst {
    ctx.err(SemanticError::global_const_not_a_constant(
        reader, name, span,
    ));
    FoldedConst::poison()
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::GlobalId;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::error::ErrorCode;

    fn span() -> Span {
        Span::new(0, 1)
    }

    /// A name that is no constant is reported against the constant that read
    /// it, not against the name it read.
    #[test]
    fn test_read_of_an_undeclared_name_reports_the_reader() {
        let mut ctx = LowerCtx::new();
        let folded = GlobalConstants::default().read(&mut ctx, "WIDTH", "typo", span());
        assert!(folded.is_poison());
        assert_eq!(ctx.errors.len(), 1, "{:#?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, ErrorCode::E0720);
        assert!(
            ctx.errors[0].message.contains("`WIDTH`") && ctx.errors[0].message.contains("`typo`"),
            "the message names the reader and the name: {}",
            ctx.errors[0].message
        );
    }

    /// A name bound to a slot the program does not hold is refused, where a
    /// quiet zero would fold into every constant that reads it.
    #[test]
    fn test_read_of_a_global_with_no_slot_is_refused_not_read_as_zero() {
        let mut ctx = LowerCtx::new();
        ctx.naming
            .ids
            .insert_global("LIMIT".into(), GlobalId::new(9), HirType::I32);
        let folded = GlobalConstants::default().read(&mut ctx, "WIDTH", "LIMIT", span());
        assert!(folded.is_poison());
        assert_eq!(ctx.errors.len(), 1, "{:#?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, ErrorCode::E0720);
    }
}
