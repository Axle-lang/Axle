//! The base constructor a derived constructor reaches without writing it.
//!
//! An object is allocated zeroed and its inherited fields are written by the
//! base's constructor, so a derived constructor that completes without running
//! one leaves that half at zero — including the defaults the base sets up.
//! When the nearest ancestor that declares constructors has a zero-argument one,
//! there is nothing for the author to choose, and the call is the same
//! `super()` they would have written first. When it has none, the author must
//! pick the arguments, and E0777 (`hir_checks::ctor_field_init`) asks for it.
//!
//! Prepended as source, like [`super::field_defaults`], so it lowers through
//! `stmt::super_call` and gets the same resolution, attestation of a throwing
//! base and diagnostics as a written call.

use axle_common::NodeId;
use axle_hir_core::ids::TypeId;

use axle_ast::statement::{Block as AstBlock, Statement, StatementKind};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::ctor_check;

/// `body` with `super()` prepended, or [`None`] when `class` has no base, the
/// body already opens with a `super(...)`, or the ancestor has no zero-argument
/// constructor to name.
///
/// A `super(...)` is only ever the first statement (`stmt::super_call` rejects
/// it elsewhere), so one look at the head settles whether the author wrote one.
pub(super) fn with_implicit_super(
    ctx: &LowerCtx,
    class: TypeId,
    body: &AstBlock,
) -> Option<AstBlock> {
    if matches!(
        body.statements.first().map(|s| &s.kind),
        Some(StatementKind::SuperCall { .. })
    ) || !base_has_zero_argument_constructor(ctx, class)
    {
        return None;
    }
    let call = Statement::new(
        StatementKind::SuperCall { args: Vec::new() },
        body.span,
        NodeId::new(0),
    );
    let mut statements = Vec::with_capacity(body.statements.len() + 1);
    statements.push(call);
    statements.extend_from_slice(&body.statements);
    Some(AstBlock::new(statements, body.span))
}

/// Whether the nearest ancestor that declares constructors declares one taking
/// no argument beyond the receiver — the set `super(...)` resolves against.
fn base_has_zero_argument_constructor(ctx: &LowerCtx, class: TypeId) -> bool {
    let Some(base) = ctx.program.class_base(class) else {
        return false;
    };
    let Some(candidates) = ctx.program.base_chain(base).find_map(|ancestor| {
        let candidates = ctor_check::ctor_candidates_of(ctx, ancestor);
        (!candidates.is_empty()).then_some(candidates)
    }) else {
        return false;
    };
    candidates.iter().any(|ctor| {
        ctx.program
            .functions
            .get(ctor.0 as usize)
            // The receiver is the first parameter.
            .is_some_and(|f| f.params.len() <= 1)
    })
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::HirStmtKind;

    use crate::error::ErrorCode;
    use crate::tests::{analyze_code, analyze_code_recovering};

    fn first_statement_is_super_call(hir: &HirProgram, class: &str) -> bool {
        let ctor = hir
            .functions
            .iter()
            .find(|f| f.name.starts_with(class) && f.name.contains("__ctor"))
            .expect("the class declares a constructor");
        matches!(
            ctor.body.stmts.first().map(|s| &s.kind),
            Some(HirStmtKind::SuperCall(_))
        )
    }

    #[test]
    fn test_implicit_super_opens_a_derived_constructor_over_a_zero_argument_base() {
        let hir = analyze_code(
            "class Base { pub ok : bool; constructor() { self.ok = true; } }
class Derived extends Base { pub n : i32; constructor(n : i32) { self.n = n; } }
fn main() : i32 { return 0; }",
        )
        .expect("a derived constructor over a zero-argument base compiles");
        assert!(first_statement_is_super_call(&hir, "Derived"));
    }

    #[test]
    fn test_implicit_super_leaves_a_written_call_alone() {
        let hir = analyze_code(
            "class Base { pub ok : bool; constructor() { self.ok = true; } }
class Derived extends Base { constructor() { super(); } }
fn main() : i32 { return 0; }",
        )
        .expect("an explicit super() compiles");
        let ctor = hir
            .functions
            .iter()
            .find(|f| f.name.starts_with("Derived") && f.name.contains("__ctor"))
            .expect("Derived declares a constructor");
        let calls = ctor
            .body
            .stmts
            .iter()
            .filter(|s| matches!(s.kind, HirStmtKind::SuperCall(_)))
            .count();
        assert_eq!(calls, 1, "the written call is not doubled");
    }

    #[test]
    fn test_implicit_super_is_not_invented_for_a_base_that_needs_arguments() {
        let (_, errors) = analyze_code_recovering(
            "class Base { pub id : i32; constructor(id : i32) { self.id = id; } }
class Derived extends Base { pub n : i32; constructor(n : i32) { self.n = n; } }
fn main() : i32 { return 0; }",
        );
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0777),
            "a base with only a parameterised constructor still asks for super(...): {errors:?}"
        );
    }
}
