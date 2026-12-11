//! A class field's `= expr`, as the constructor's prologue.
//!
//! # Why the constructor and not the allocation site
//!
//! A default is kept as **source** on [`FieldLayoutEntry`], not as a lowered
//! `HirExpr`, and its own doc says why: it stands in for what the author would
//! otherwise have written at the construction site, so it is evaluated where
//! that source would have been — once per construction, in that scope, with
//! that scope's diagnostics, and with its own `HirNodeId`.
//!
//! For a struct that site is the literal. For a class it is the **constructor**:
//! a class is built by one, and a default written on the field is source the
//! author would otherwise have repeated in every constructor body. Evaluating it
//! there is what gives it the class's own scope — a `pub(file)` helper called
//! from a default resolves, which it would not at an external `new` site.
//!
//! # Order
//!
//! Declaration order, and **after a leading `super(...)`**: a base is
//! constructed before its subclass writes anything, so a default that runs
//! before the base constructor would be overwritten by the base's own zeroing.
//! The constructor body then follows, and is free to overwrite a default — the
//! author's later word wins over the declaration's.
//!
//! # Only what this class declares
//!
//! The layout is flattened, so it carries the base's fields too. Their defaults
//! belong to the base's constructor and run there; re-running them here would
//! evaluate one initialiser twice per construction and undo whatever the base
//! constructor decided. [`FieldLayoutEntry::declared_by`] is the filter.

use axle_common::NodeId;
use axle_hir_core::ids::TypeId;

use axle_ast::declaration::{ClassMember, ConstructorDecl};
use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_ast::statement::{Block as AstBlock, Statement, StatementKind};

use crate::hir_builder::ctx::LowerCtx;

/// `true` when `decl` needs a constructor that its author did not write: it
/// declares a field with an initialiser and no constructor to run it.
///
/// A class with no constructor is instantiable — the object is zero-filled —
/// so without one the initialiser would parse, type-check, and never execute,
/// which is the silence this whole path exists to remove.
///
/// The two passes that act on it — the id reservation and the lowering — ask
/// this one function, because they must agree exactly: a reserved slot nothing
/// fills leaves a hole in the function table, and a lowering with no reserved
/// slot has nowhere to write.
pub(crate) fn needs_synthetic_constructor(members: &[ClassMember]) -> bool {
    let declares_one = members
        .iter()
        .any(|m| matches!(m, ClassMember::Constructor(_)));
    if declares_one {
        return false;
    }
    members
        .iter()
        .any(|m| matches!(m, ClassMember::Field(f) if f.default.is_some() && !f.is_static))
}

/// The constructor [`needs_synthetic_constructor`] asks for: no parameters, no
/// error set, and an empty body.
///
/// Empty is the whole point — [`with_field_defaults`] fills it, so the
/// synthesised constructor and a hand-written empty one lower through the same
/// path and cannot come out different.
pub(crate) fn synthetic_constructor(span: axle_diagnostics::Span) -> ConstructorDecl {
    ConstructorDecl {
        span,
        params: Vec::new(),
        throws: Vec::new(),
        body: AstBlock::empty(span),
    }
}

/// `body` with one `self.<field> = <default>` prepended per field `class`
/// itself declares with an initialiser.
///
/// [`None`] when the class declares none — the ordinary path then hands the
/// builder the author's own block, unchanged and uncloned.
pub(super) fn with_field_defaults(
    ctx: &LowerCtx,
    class: TypeId,
    body: &AstBlock,
) -> Option<AstBlock> {
    let layout = ctx.naming.sigs.field_layouts.get(&class)?;
    let defaults: Vec<Statement> = layout
        .iter()
        .filter(|entry| entry.declared_by == Some(class))
        .filter_map(|entry| {
            entry
                .default
                .as_ref()
                .map(|value| assign_self_field(&entry.name, value))
        })
        .collect();
    if defaults.is_empty() {
        return None;
    }
    // A `super(...)` is only ever the first statement (`stmt::super_call::super_call`
    // rejects it anywhere else), so the split point is one position or zero —
    // no scan, and no way for a later `super` to be missed by one.
    let after_super = usize::from(matches!(
        body.statements.first().map(|s| &s.kind),
        Some(StatementKind::SuperCall { .. })
    ));
    let mut statements = Vec::with_capacity(body.statements.len() + defaults.len());
    statements.extend_from_slice(&body.statements[..after_super]);
    statements.extend(defaults);
    statements.extend_from_slice(&body.statements[after_super..]);
    Some(AstBlock::new(statements, body.span))
}

/// `self.<field> = <value>;` as a synthesised statement.
///
/// The span is the **default's own**, so a diagnostic about the value points at
/// the declaration that supplied it rather than at a constructor that never
/// mentions the field — the same choice the struct literal's default path
/// makes.
///
/// `NodeId::new(0)` because an AST id minted here would have no parser to be
/// unique against; the ids that must be unique are the `HirNodeId`s the lowering
/// walk mints, and it mints one per node it visits regardless of what the AST
/// carried.
fn assign_self_field(field: &str, value: &AstExpression) -> Statement {
    let span = value.span;
    let receiver = AstExpression::new(ExpressionKind::SelfExpr, span, NodeId::new(0));
    let target = AstExpression::new(
        ExpressionKind::FieldAccess {
            object: Box::new(receiver),
            field: field.to_string(),
        },
        span,
        NodeId::new(0),
    );
    let assign = AstExpression::new(
        ExpressionKind::Assignment {
            target: Box::new(target),
            value: Box::new(value.clone()),
        },
        span,
        NodeId::new(0),
    );
    Statement::new(StatementKind::Expression(assign), span, NodeId::new(0))
}
