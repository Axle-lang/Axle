//! Pass 2.6 — order-independent inheritance validation.
//!
//! Two diagnostics that both require a class's *complete* base chain to
//! be resolvable, so they cannot live in the per-class body lowering
//! (pass 3) where a forward-referenced base may still be a placeholder:
//!
//! - **E0001** (`class_extends_exception_forbidden`) — a user `class`
//!   may not extend `Exception` or any of its subclasses (declare it
//!   with `exception X { … }` instead). The native `ExceptionPayload`
//!   ABI expects the inherited `message` field at a fixed offset, so a
//!   non-`exception` class smuggled into the throwable hierarchy would
//!   reach codegen with a non-conforming layout. The guard must see the
//!   whole chain — `class A : B` / `class B : Exception` is illegal
//!   regardless of which is declared first. A throwable class that also
//!   declares a trait supertype is instead reported by the more specific
//!   E0609 (`throwable_implements_trait`), so this guard yields to it.
//! - **E0032** (`inheritance_cycle`) — a class whose base chain
//!   reaches itself. The depth caps elsewhere (`base_chain`,
//!   `field_layouts::ensure_layout`) keep a cyclic chain from diverging,
//!   but nobody *rejected* it; an accepted cycle is an illegal program
//!   that downstream passes would each truncate at a different point,
//!   giving divergent "effective base" views.
//!
//! Both walks resolve bases through the `IdTable`, fully populated by
//! `preregister_ids` and the stdlib base synthesis, so they are
//! independent of source declaration order. The chain map (built once
//! here) mirrors the one `preregister_field_layouts` builds.

use std::collections::{HashMap, HashSet};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::type_def::as_named;
use axle_ast::declaration::{ClassDecl, DeclarationKind};
use axle_ast::Program;
use axle_common::limits::MAX_INHERITANCE_DEPTH;
use axle_diagnostics::Span;
use axle_hir::TypeId;

/// One user class declaration, indexed by its registered `TypeId`,
/// paired with the `Declaration` span used to attribute its diagnostic.
struct ClassEntry<'a> {
    decl: &'a ClassDecl,
    span: Span,
}

/// Validate the inheritance graph of every user class: reject
/// inheritance cycles (E0032) and any user class that transitively
/// extends `Exception` (E0001). See the module docs.
pub(in crate::hir_builder) fn check_inheritance(ctx: &mut LowerCtx, ast: &Program) {
    let classes: HashMap<TypeId, ClassEntry> = ast
        .declarations
        .iter()
        .filter_map(|d| match &d.kind {
            DeclarationKind::Class(c) => ctx.naming.ids.lookup_type(&c.name).map(|id| {
                (
                    id,
                    ClassEntry {
                        decl: c,
                        span: d.span,
                    },
                )
            }),
            _ => None,
        })
        .collect();

    let exc_id = ctx.naming.ids.lookup_type("Exception");

    // Collect first, emit after — the walk borrows `classes` immutably
    // while `ctx.err` needs `&mut ctx`.
    let mut diagnostics: Vec<SemanticError> = Vec::new();
    for (&id, entry) in &classes {
        if let Some(cycle_member) = chain_revisits_self(ctx, id, &classes) {
            // Report only when *this* class is the node its own chain
            // closes back onto — i.e. it is genuinely part of the cycle,
            // not merely a tail that descends into one. Every member of
            // the cycle satisfies this and is reported (each is an
            // illegal self-extending class); a class hanging off the
            // cycle is skipped, so the error count is the cycle size,
            // never multiplied by the tails feeding it.
            if cycle_member == id {
                diagnostics.push(SemanticError::inheritance_cycle(
                    &entry.decl.name,
                    entry.span,
                ));
            }
            continue;
        }
        if let Some(exc_id) = exc_id {
            // A throwable class that also declares a trait supertype is
            // rejected by the more specific E0609 (`throwable_implements_trait`)
            // in trait-conformance, so yield to it here to avoid a
            // double-report and to keep the trait-specific diagnostic.
            if !entry.decl.is_exception
                && chain_reaches(ctx, id, exc_id, &classes)
                && !declares_trait_supertype(ctx, entry.decl)
            {
                diagnostics.push(SemanticError::class_extends_exception_forbidden(
                    &entry.decl.name,
                    entry.span,
                ));
            }
        }
    }
    for e in diagnostics {
        ctx.err(e);
    }
}

/// Resolve `decl`'s immediate base to a registered `TypeId`, or `None`
/// when there is no base, it is unnamed, or it does not resolve (a
/// cross-module stdlib base under single-module sema).
///
/// Mirrors `type_def::class`'s classification: an `exception` desugars
/// with the base explicit in `base_class`, while a `class`'s `: …` clause
/// lists every supertype in `traits`. In the latter case the base is the
/// first supertype that resolves to a registered class (`class_type_ids`,
/// stamped at preregister so reliable even for forward references); the
/// rest are traits and are ignored here.
fn base_of(ctx: &LowerCtx, decl: &ClassDecl) -> Option<TypeId> {
    if let Some(base) = decl
        .base_class
        .as_ref()
        .and_then(as_named)
        .and_then(|n| ctx.naming.ids.lookup_type(n))
    {
        return Some(base);
    }
    decl.traits
        .iter()
        .filter_map(as_named)
        .filter_map(|n| ctx.naming.ids.lookup_type(n))
        .find(|id| ctx.naming.sigs.class_type_ids.contains(id))
}

/// `true` when `decl` declares at least one supertype that resolves to a
/// trait (a registered type that is not a class). The `:` supertype list
/// mixes the optional base class with traits; a resolved id absent from
/// `class_type_ids` is a trait.
fn declares_trait_supertype(ctx: &LowerCtx, decl: &ClassDecl) -> bool {
    decl.traits
        .iter()
        .filter_map(as_named)
        .filter_map(|n| ctx.naming.ids.lookup_type(n))
        .any(|id| !ctx.naming.sigs.class_type_ids.contains(&id))
}

/// Walk `start`'s base chain; return the first `TypeId` seen twice — the
/// node the cycle closes back onto — or `None` for an acyclic chain.
/// Bounded by both a visited set and `MAX_INHERITANCE_DEPTH`.
fn chain_revisits_self(
    ctx: &LowerCtx,
    start: TypeId,
    classes: &HashMap<TypeId, ClassEntry>,
) -> Option<TypeId> {
    let mut seen: HashSet<TypeId> = HashSet::new();
    let mut cur = Some(start);
    let mut depth = 0;
    while let Some(id) = cur {
        if depth > MAX_INHERITANCE_DEPTH {
            return None;
        }
        depth += 1;
        if !seen.insert(id) {
            return Some(id);
        }
        cur = classes.get(&id).and_then(|e| base_of(ctx, e.decl));
    }
    None
}

/// `true` iff `start`'s base chain (strictly above `start`) reaches
/// `target`. Only called on chains already proven acyclic, so the depth
/// cap is a defensive backstop, not the termination guarantee.
fn chain_reaches(
    ctx: &LowerCtx,
    start: TypeId,
    target: TypeId,
    classes: &HashMap<TypeId, ClassEntry>,
) -> bool {
    let mut cur = classes.get(&start).and_then(|e| base_of(ctx, e.decl));
    let mut depth = 0;
    while let Some(id) = cur {
        if depth > MAX_INHERITANCE_DEPTH {
            return false;
        }
        depth += 1;
        if id == target {
            return true;
        }
        cur = classes.get(&id).and_then(|e| base_of(ctx, e.decl));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{ClassDecl, ClassMember, Declaration, DeclarationKind};
    use axle_ast::{AxleType, Program};
    use axle_common::NodeId;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn empty_program(declarations: Vec<Declaration>) -> Program {
        Program::new(declarations, sp())
    }

    fn named(name: &str) -> AxleType {
        AxleType::Named {
            name: name.into(),
            generic_args: vec![],
            is_dyn: false,
        }
    }

    fn class(name: &str, base: Option<&str>, is_exception: bool) -> ClassDecl {
        ClassDecl {
            name: name.into(),
            base_class: base.map(named),
            traits: vec![],
            members: Vec::<ClassMember>::new(),
            generic_params: vec![],
            when_blocks: vec![],
            is_exception,
        }
    }

    fn program(classes: Vec<ClassDecl>) -> Program {
        let declarations = classes
            .into_iter()
            .map(|c| Declaration::new(DeclarationKind::Class(c), sp(), NodeId::new(0)))
            .collect();
        empty_program(declarations)
    }

    /// Register every class name so `lookup_type` resolves the chain,
    /// the way `preregister_ids` would before this pass runs.
    fn register(ctx: &mut LowerCtx, ast: &Program) {
        for (i, d) in ast.declarations.iter().enumerate() {
            if let DeclarationKind::Class(c) = &d.kind {
                let _ = ctx
                    .naming
                    .ids
                    .try_insert_type(c.name.clone(), TypeId::new(i as u32 + 1));
            }
        }
    }

    fn run(ast: &Program) -> Vec<SemanticError> {
        let mut ctx = LowerCtx::new();
        register(&mut ctx, ast);
        check_inheritance(&mut ctx, ast);
        ctx.take_errors()
    }

    #[test]
    fn test_check_inheritance_acyclic_chain_reports_nothing() {
        // C extends B extends A — three distinct nodes, no cycle.
        let ast = program(vec![
            class("A", None, false),
            class("B", Some("A"), false),
            class("C", Some("B"), false),
        ]);
        assert!(run(&ast).is_empty());
    }

    #[test]
    fn test_check_inheritance_direct_cycle_emits_e0032() {
        // A extends B / B extends A — a two-node cycle.
        let ast = program(vec![
            class("A", Some("B"), false),
            class("B", Some("A"), false),
        ]);
        let errs = run(&ast);
        assert!(
            errs.iter()
                .any(|e| e.code == crate::error::ErrorCode::E0032),
            "expected E0032, got {errs:?}"
        );
    }

    #[test]
    fn test_check_inheritance_self_cycle_emits_e0032() {
        let ast = program(vec![class("A", Some("A"), false)]);
        let errs = run(&ast);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, crate::error::ErrorCode::E0032);
    }

    #[test]
    fn test_check_inheritance_transitive_extends_exception_emits_e0001() {
        // B declared AFTER A but A extends B extends Exception — the
        // order-dependence the old per-class guard had is gone.
        let ast = program(vec![
            class("A", Some("B"), false),
            class("B", Some("Exception"), false),
        ]);
        let mut ctx = LowerCtx::new();
        register(&mut ctx, &ast);
        // `Exception` must be a known type for the rule to bite.
        let _ = ctx
            .naming
            .ids
            .try_insert_type("Exception".into(), TypeId::new(99));
        check_inheritance(&mut ctx, &ast);
        let errs = ctx.take_errors();
        assert!(
            errs.iter()
                .any(|e| e.code == crate::error::ErrorCode::E0001),
            "expected E0001 for transitive extends-Exception, got {errs:?}"
        );
    }

    #[test]
    fn test_check_inheritance_exception_declaration_is_exempt() {
        // An `exception`-form class extending Exception is legal.
        let ast = program(vec![class("MyError", Some("Exception"), true)]);
        let mut ctx = LowerCtx::new();
        register(&mut ctx, &ast);
        let _ = ctx
            .naming
            .ids
            .try_insert_type("Exception".into(), TypeId::new(99));
        check_inheritance(&mut ctx, &ast);
        assert!(ctx.take_errors().is_empty());
    }
}
