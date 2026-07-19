//! Canonical alias-chain peeler shared by the escape / drop / arena cluster.
//!
//! A value can reach the binding or allocation that ultimately backs it
//! through a chain of `Cast` / `Field` / `SafeField` / `Index` / `Deref` /
//! `AddrOf` projections over a `Local` / `Param` / allocation leaf. Several
//! passes need to peel that chain to reason about *what a value aliases*
//! (single-owner drop insertion, arena frame-escape, FFI-string ownership,
//! array-idiom overlap). Historically each re-implemented a *different,
//! narrower* subset of the projection set, and every pass that peeled less
//! than the reference (`escape::origin::OriginMap::resolve`) opened a memory
//! hole — a missed alias means a cleanup placed twice (double-free) or a tier
//! promotion of a value that in fact escapes (use-after-free).
//!
//! [`peel_alias_chain`] is the single, complete peeler: it recognises the
//! **full** projection set the reference `OriginMap::resolve` walks, but
//! statelessly — it stops at the binding / allocation leaf and hands it back
//! as an [`AliasRoot`], leaving any `Local`→origin resolution to the caller's
//! own `OriginMap` (the passes that have one). Extracting the peel here means
//! a new alias-bearing HIR shape is taught to every consumer in one place.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier,
//! no mutation, no diagnostics).

use axle_hir::{HirExpr, HirExprKind, HirNodeId, LocalId, ParamId};

/// The leaf an alias chain bottoms out on, after peeling every
/// `Cast` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf` projection.
///
/// `Local` / `Param` are binding leaves; `Alloc` is an allocation site
/// (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc`); `Other`
/// carries any value expression (a call, literal, operator, …) that is
/// neither — the chain reached a computed value with no aliasable root.
#[allow(dead_code)]
// Foundation for the escape/alias cluster: borrow_escape
// consumes `escape::positions`; the alias-chain consumers
// (drop_insertion, ffi_string_ownership, loop_arena_scope,
// array_idioms) migrate onto this in Wave-2b.
#[derive(Debug, Clone, Copy)]
pub(crate) enum AliasRoot<'a> {
    /// The chain bottoms out on a local binding read (`Local(id)`).
    Local(LocalId),
    /// The chain bottoms out on a parameter read (`Param(id)`).
    Param(ParamId),
    /// The chain bottoms out on an allocation site — the `HirNodeId` of the
    /// `HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc` node.
    Alloc(HirNodeId),
    /// The chain bottoms out on a value expression with no aliasable root.
    Other(&'a HirExpr),
}

/// Peel the `Cast` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf`
/// projection chain of `expr` down to its [`AliasRoot`] leaf.
///
/// This is the stateless twin of `escape::origin::OriginMap::resolve`: it
/// walks the identical projection set but, having no `OriginMap`, returns the
/// `Local` / `Param` / allocation leaf verbatim instead of resolving a
/// `Local` to its `let`-init origin. A caller that holds an `OriginMap` maps
/// the returned [`AliasRoot::Local`] onward itself.
#[allow(dead_code)] // See `AliasRoot`: reusable foundation, Wave-2b migrates
                    // the alias-chain consumers onto this single peeler.
pub(crate) fn peel_alias_chain(expr: &HirExpr) -> AliasRoot<'_> {
    match &expr.kind {
        HirExprKind::HeapAlloc(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::SharedAlloc(_) => AliasRoot::Alloc(expr.id),
        HirExprKind::Cast(c) => peel_alias_chain(&c.expr),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => peel_alias_chain(&f.receiver),
        HirExprKind::Index(i) => peel_alias_chain(&i.receiver),
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => peel_alias_chain(inner),
        HirExprKind::Local(id) => AliasRoot::Local(*id),
        HirExprKind::Param(id) => AliasRoot::Param(*id),
        // Any other leaf is a computed value with no aliasable binding /
        // allocation root — the caller decides what a non-alias means.
        _ => AliasRoot::Other(expr),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirFieldExpr, HirType, TypeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn wrap(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    fn local(id: u32) -> HirExpr {
        wrap(HirExprKind::Local(LocalId::new(id)), HirType::I32)
    }

    /// A bare `Local` read is its own alias root.
    #[test]
    fn test_peel_alias_chain_bare_local_is_local_root() {
        assert!(matches!(peel_alias_chain(&local(3)), AliasRoot::Local(id) if id.0 == 3));
    }

    /// A bare `Param` read is its own alias root.
    #[test]
    fn test_peel_alias_chain_bare_param_is_param_root() {
        let p = wrap(HirExprKind::Param(ParamId::new(2)), HirType::I32);
        assert!(matches!(peel_alias_chain(&p), AliasRoot::Param(id) if id.0 == 2));
    }

    /// `local.field` peels through the `Field` projection to the receiver
    /// local — the exact case `peel_to_local` (Local/Cast only) missed.
    #[test]
    fn test_peel_alias_chain_field_peels_to_receiver_local() {
        let field = wrap(
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(local(5)),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: Default::default(),
            }),
            HirType::I32,
        );
        assert!(matches!(peel_alias_chain(&field), AliasRoot::Local(id) if id.0 == 5));
    }

    /// A value leaf with no aliasable root reports `Other`.
    #[test]
    fn test_peel_alias_chain_value_leaf_is_other() {
        let lit = wrap(HirExprKind::IntLiteral(7), HirType::I32);
        assert!(matches!(peel_alias_chain(&lit), AliasRoot::Other(_)));
    }
}
