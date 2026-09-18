//! Pass 2.6 — order-independent inheritance validation.
//!
//! **E0032** (`inheritance_cycle`) — a class whose base chain reaches
//! itself. The depth caps elsewhere (`base_chain`,
//! `field_layouts::ensure_layout`) keep a cyclic chain from diverging,
//! but nobody *rejected* it; an accepted cycle is an illegal program
//! that downstream passes would each truncate at a different point,
//! giving divergent "effective base" views. It runs here, before
//! lowering, because a cycle must be rejected before any pass tries to
//! walk the chain it corrupts.
//!
//! The check requires a class's *complete* base chain to be resolvable,
//! so it cannot live in the per-class body lowering (pass 3) where a
//! forward-referenced base may still be a placeholder. It resolves bases
//! through the `IdTable`, fully populated by `preregister_ids` and the
//! stdlib base synthesis, so it is independent of source declaration
//! order. The chain map (built once here) mirrors the one
//! `preregister_field_layouts` builds.
//!
//! The companion question — whether a `base` edge crosses between the
//! class and exception circuits — is decided on the lowered program by
//! [`crate::hir_checks::type_circuit`], because only there does a base
//! synthesised from `stdlib_meta.bin` carry the variant that answers it.

use std::collections::HashMap;

use axle_ast::declaration::ClassBody;
use axle_ast::Program;
use axle_common::limits::MAX_INHERITANCE_DEPTH;
use axle_diagnostics::Span;
use axle_hir::TypeId;

use axle_sema_kernel::graph::chain::walk_chain;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::type_def::as_named;

/// One user class declaration, indexed by its registered `TypeId`,
/// paired with the `Declaration` span used to attribute its diagnostic.
struct ClassEntry<'a> {
    decl: ClassBody<'a>,
    span: Span,
}

/// Validate the inheritance graph of every user class: reject
/// inheritance cycles (E0032). See the module docs.
pub(in crate::hir_builder) fn check_inheritance(ctx: &mut LowerCtx, ast: &Program) {
    let classes: HashMap<TypeId, ClassEntry> = ast
        .declarations
        .iter()
        .filter_map(|d| {
            let body = d.class_body()?;
            let id = ctx.naming.ids.lookup_type(body.name)?;
            Some((
                id,
                ClassEntry {
                    decl: body,
                    span: d.span,
                },
            ))
        })
        .collect();

    // Collect first, emit after — the walk borrows `classes` immutably
    // while `ctx.err` needs `&mut ctx`.
    let mut diagnostics: Vec<SemanticError> = Vec::new();
    for (&id, entry) in &classes {
        match chain_ending(ctx, id, &classes) {
            // Report only when *this* class is the node its own chain
            // closes back onto — i.e. it is genuinely part of the cycle,
            // not merely a tail that descends into one. Every member of
            // the cycle satisfies this and is reported (each is an
            // illegal self-extending class); a class hanging off the
            // cycle is skipped, so the error count is the cycle size,
            // never multiplied by the tails feeding it.
            ChainVerdict::Cycle(node) if node == id => {
                diagnostics.push(SemanticError::inheritance_cycle(
                    entry.decl.name,
                    entry.span,
                ));
            }
            // A chain that ran out of budget is a *different* fact, and
            // saying "reaches itself again" about it would be a claim the
            // walk never made — it stopped before asking the last class
            // whether it had a parent. The class is still rejected, because
            // every base-chain walk downstream is bounded by the same limit
            // and would answer about a prefix of a hierarchy it cannot see
            // the end of; what changes is that the reader is told which of
            // the two happened.
            ChainVerdict::TooDeep => {
                diagnostics.push(SemanticError::inheritance_too_deep(
                    entry.decl.name,
                    MAX_INHERITANCE_DEPTH,
                    entry.span,
                ));
            }
            ChainVerdict::Cycle(_) | ChainVerdict::Rooted => {}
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
/// Mirrors `type_def::class`'s classification: an `exception` states its base,
/// while a `class`'s `: …` clause lists every supertype in `traits`. In the
/// latter case the base is the first supertype that resolves to a registered
/// class (`class_type_ids`, stamped at preregister so reliable even for
/// forward references); the rest are traits and are ignored here.
fn base_of(ctx: &LowerCtx, decl: ClassBody<'_>) -> Option<TypeId> {
    if let Some(base) = decl
        .base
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

/// How `start`'s base chain ends.
///
/// The three endings are kept apart because two of them are errors with
/// **different** causes, and `Chain::cycle_node()` — which answers `None` for a
/// root and for a budget overrun alike — cannot tell them apart. Reading a
/// depth limit as a root is how a cycle whose loop begins past
/// `MAX_INHERITANCE_DEPTH` links reports nothing at all; reading it as a cycle
/// tells an author to look for one that is not in their source.
enum ChainVerdict {
    /// The walk reached a class with no base. Proven acyclic.
    Rooted,
    /// The walk reached a class it had already visited — the node the cycle
    /// closes back onto.
    Cycle(TypeId),
    /// The walk spent its budget. Nothing is proven either way past that
    /// point: it never asked the last class whether it had a parent.
    TooDeep,
}

/// Walk `start`'s base chain and say how it ended.
///
/// Rides the kernel chain driver, which owns the visited set, the depth
/// budget, and the three ways a chain can end. The edges are the caller's:
/// this pass runs *before* the HIR type table exists — it is what builds it —
/// so the parent comes from the AST declaration, not from `program.types`.
/// Same walk, different source, one implementation.
///
/// The budget is `MAX_INHERITANCE_DEPTH` steps, and a walk that spends the last
/// one has no step left to ask the final class whether it has a parent — so the
/// frontier is a chain of `MAX_INHERITANCE_DEPTH - 1` links proven rooted, one
/// more refused.
///
/// That frontier is not arbitrary, and it is why this check rejects rather than
/// shrugging: `HirProgram::base_chain` is bounded by the **same** constant, so a
/// chain this check cannot see the end of is exactly a chain every downstream
/// walk reads as a prefix — `is_subclass_of` answering "not a subclass", the
/// inherited-constructor probe answering "no base ctor". Refusing it here is
/// what keeps those from answering about a hierarchy they cannot see.
fn chain_ending(
    ctx: &LowerCtx,
    start: TypeId,
    classes: &HashMap<TypeId, ClassEntry>,
) -> ChainVerdict {
    let chain = walk_chain(start, MAX_INHERITANCE_DEPTH as u32, |id| {
        classes.get(&id).and_then(|e| base_of(ctx, e.decl))
    });
    match chain.cycle_node() {
        Some(node) => ChainVerdict::Cycle(node),
        None if chain.is_complete() => ChainVerdict::Rooted,
        None => ChainVerdict::TooDeep,
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::{
        ClassDecl, ClassMember, Declaration, DeclarationKind, ExceptionDecl,
    };
    use axle_ast::{AxleType, Program};
    use axle_common::NodeId;

    use super::*;
    use crate::error::ErrorCode;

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

    fn class(name: &str, base: Option<&str>) -> DeclarationKind {
        DeclarationKind::Class(ClassDecl {
            name: name.into(),
            base_class: base.map(named),
            traits: vec![],
            members: Vec::<ClassMember>::new(),
            generic_params: vec![],
            when_blocks: vec![],
            extern_abi: None,
            annotations: Vec::new(),
        })
    }

    /// The same shape on the throwable circuit: the cycle rule is the graph's,
    /// not one keyword's, so the walk is exercised on both.
    fn exception(name: &str, base: Option<&str>) -> DeclarationKind {
        DeclarationKind::Exception(ExceptionDecl {
            name: name.into(),
            base: base.map(named),
            traits: vec![],
            members: Vec::<ClassMember>::new(),
            generic_params: vec![],
            annotations: Vec::new(),
        })
    }

    fn program(classes: Vec<DeclarationKind>) -> Program {
        let declarations = classes
            .into_iter()
            .map(|k| Declaration::new(k, sp(), NodeId::new(0)))
            .collect();
        empty_program(declarations)
    }

    /// Register every class name so `lookup_type` resolves the chain,
    /// the way `preregister_ids` would before this pass runs.
    fn register(ctx: &mut LowerCtx, ast: &Program) {
        for (i, d) in ast.declarations.iter().enumerate() {
            if let Some(body) = d.class_body() {
                let _ = ctx
                    .naming
                    .ids
                    .try_insert_type(body.name.to_string(), TypeId::new(i as u32 + 1));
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
            class("A", None),
            class("B", Some("A")),
            class("C", Some("B")),
        ]);
        assert!(run(&ast).is_empty());
    }

    #[test]
    fn test_check_inheritance_direct_cycle_emits_e0032() {
        // A extends B / B extends A — a two-node cycle.
        let ast = program(vec![class("A", Some("B")), class("B", Some("A"))]);
        let errs = run(&ast);
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0032),
            "expected E0032, got {errs:?}"
        );
    }

    #[test]
    fn test_check_inheritance_self_cycle_emits_e0032() {
        let ast = program(vec![class("A", Some("A"))]);
        let errs = run(&ast);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0032);
    }

    #[test]
    fn test_check_inheritance_cycle_through_an_exception_declaration_emits_e0032() {
        // The cycle walk does not care which circuit the nodes belong to:
        // an `exception` that reaches itself is as illegal as a class that
        // does, and this pass is the one that says so before lowering.
        let ast = program(vec![exception("A", Some("B")), exception("B", Some("A"))]);
        let errs = run(&ast);
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0032),
            "expected E0032, got {errs:?}"
        );
    }

    #[test]
    fn test_check_inheritance_class_extending_an_exception_is_not_reported_here() {
        // Circuit crossing is `hir_checks::type_circuit`'s question — it
        // reads the lowered variant, so it also sees a base synthesised
        // from stdlib metadata, which this AST-level walk never can.
        let ast = program(vec![class("Smuggler", Some("Exception"))]);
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
