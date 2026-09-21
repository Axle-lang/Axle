//! The transparent-wrapper peel shared by the drop / escape / reclaim cluster.
//!
//! Several passes ask "what place does this expression name?" before deciding
//! whether a value already has an owner. Each of them spells the same first
//! step by hand — strip a `Cast` and recurse — and each stops there, so the
//! *other* wrappers that name the identical place (`&a`, `*p`, a value-position
//! block whose tail is the place) fall into a `_ =>` arm and the alias goes
//! unseen. A missed alias in `drop_insertion` registers a **second** cleanup on
//! one allocation: a double free.
//!
//! [`peel_transparent`] is that first step, once. What it deliberately does
//! **not** peel is a projection (`obj.f`, `arr[i]`): those name a place *inside*
//! a container and the consumers must be able to tell them apart — that
//! distinction is exactly what `drop_insertion::collectors::init_reads_projection`
//! decides on. A caller that wants the container root instead walks
//! `axle_sema::hir_passes::escape::origin::OriginMap::resolve`, which
//! resolves the whole chain against a `let`-init map it owns.
//!
//! # Which way peeling more runs
//!
//! Peeling a wrapper can only make two spellings *collide* into one place, so
//! a consumer sees more aliases than before. For every consumer here that
//! means it declines to register a teardown it would otherwise have
//! registered: the failure it opens is a leak, and the failure it closes is a
//! double free. Peeling less is the unsafe direction, which is why the match
//! below is total — a new wrapper variant has to be classified, not absorbed.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier,
//! no mutation, no diagnostics).

use axle_hir::{HirExpr, HirExprKind};

/// Strip every wrapper that names the same place as its operand, and return
/// the expression underneath.
///
/// - `Cast` — a representation change, never a different place.
/// - `AddrOf` — `&a` names `a`'s storage.
/// - `Deref` — `*p` names storage `p` leads to. It is the one arm that widens
///   rather than narrows: `p` is not literally the pointee, but treating them
///   as one place merges the two spellings, and merging is the direction that
///   removes a duplicate teardown rather than adding one.
/// - a value-position `Block` — the block *is* its tail expression.
///
/// A projection (`Field` / `SafeField` / `Index`) and every leaf are returned
/// as-is: they are the answer, not a wrapper around it.
pub fn peel_transparent(expr: &HirExpr) -> &HirExpr {
    match &expr.kind {
        // Not a wrapper around a place: a prefetch *consumes* an address and
        // produces nothing, so peeling it would hand the caller a place the
        // program never reads.
        HirExprKind::Prefetch(_) => expr,
        HirExprKind::Cast(c) => peel_transparent(&c.expr),
        HirExprKind::AddrOf(inner) | HirExprKind::Deref(inner) => peel_transparent(inner),
        HirExprKind::Block(b) => match b.result.as_deref() {
            Some(tail) => peel_transparent(tail),
            // A block with no tail produces no place; it is its own answer.
            None => expr,
        },
        // Not a wrapper: this node IS the place (or the value) the caller
        // asked about. Enumerated rather than swallowed by a `_`, because the
        // default here is the *unsafe* direction — a new wrapper variant left
        // unpeeled hides an alias, and a hidden alias is a second teardown on
        // one allocation. A new `HirExprKind` must break this build and be
        // classified wrapper-or-place by hand.
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::MallocArray(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::TaskIsAlive(_)
        | HirExprKind::FutureIsDone(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Call(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::ArrayInit(_)
        | HirExprKind::TupleInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::ShareOwned(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::Error => expr,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{AccessBytes, HirBlock, HirFieldExpr, HirNodeId, HirType, LocalId, TypeId};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn wrap(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
    }

    fn local(id: u32) -> HirExpr {
        wrap(HirExprKind::Local(LocalId::new(id)))
    }

    #[test]
    fn test_peel_transparent_bare_local_is_its_own_place() {
        assert!(matches!(
            peel_transparent(&local(3)).kind,
            HirExprKind::Local(id) if id.0 == 3
        ));
    }

    /// `*&a` — the two wrappers the hand-rolled peelers dropped into a `_`,
    /// and the shape whose missed alias registers a second cleanup on `a`.
    #[test]
    fn test_peel_transparent_deref_of_addr_of_a_local_is_the_local() {
        let chain = wrap(HirExprKind::Deref(Box::new(wrap(HirExprKind::AddrOf(
            Box::new(local(5)),
        )))));
        assert!(matches!(
            peel_transparent(&chain).kind,
            HirExprKind::Local(id) if id.0 == 5
        ));
    }

    #[test]
    fn test_peel_transparent_value_block_is_its_tail() {
        let block = wrap(HirExprKind::Block(Box::new(HirBlock::with_result(
            Vec::new(),
            local(9),
            sp(),
        ))));
        assert!(matches!(
            peel_transparent(&block).kind,
            HirExprKind::Local(id) if id.0 == 9
        ));
    }

    /// The error case that keeps the peel honest: a projection is a
    /// *different* place from its receiver, so it must survive the peel.
    /// Collapsing it would make a field read look like a whole-binding alias.
    #[test]
    fn test_peel_transparent_keeps_a_field_projection() {
        let field = wrap(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(local(5)),
            index: 0,
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
        }));
        assert!(matches!(
            peel_transparent(&field).kind,
            HirExprKind::Field(_)
        ));
    }

    #[test]
    fn test_peel_transparent_leaves_a_computed_value_alone() {
        let lit = wrap(HirExprKind::IntLiteral(7));
        assert!(matches!(
            peel_transparent(&lit).kind,
            HirExprKind::IntLiteral(7)
        ));
    }
}
