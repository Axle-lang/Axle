//! The transparent-wrapper peel: which place does an expression name?
//!
//! Several passes ask "what place does this expression name?" before deciding
//! whether a value already has an owner. A pass that strips a `Cast` by hand and
//! stops there leaves the *other* wrappers that name the identical place (`&a`,
//! `*p`, a value-position block whose tail is the place) to a `_ =>` arm, and
//! the alias goes unseen. A missed alias registers a **second** cleanup on one
//! allocation: a double free.
//!
//! [`HirExpr::peel_transparent`] is that first step, once, and
//! [`HirExpr::peel_to_local`] the question most consumers actually ask. What
//! peeling deliberately does **not** do is peel a projection (`obj.f`,
//! `arr[i]`): those name a place *inside* a container and consumers must be able
//! to tell them apart.
//!
//! # Which way peeling more runs
//!
//! Peeling a wrapper can only make two spellings *collide* into one place, so a
//! consumer sees more aliases than before. For every consumer that means it
//! declines to register a teardown it would otherwise have registered: the
//! failure it opens is a leak, and the failure it closes is a double free.
//! Peeling less is the unsafe direction, which is why the match is total — a new
//! wrapper variant has to be classified, not absorbed.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier, no
//! mutation, no diagnostics).

use axle_hir_core::ids::LocalId;

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirStmt};

impl HirExpr {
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
    pub fn peel_transparent(&self) -> &HirExpr {
        self.peel_through(&mut |_| {})
    }

    /// The statements [`Self::peel_transparent`] steps over: those of each block
    /// it goes through, in the order they run.
    ///
    /// The place is the tail's, and these still run before it is read. A walk
    /// that settles a wrapped place without descending into the wrapper visits
    /// them, or what they do to that place goes unseen.
    pub fn peeled_statements(&self) -> Vec<&HirStmt> {
        let mut stepped_over = Vec::new();
        self.peel_through(&mut |block| stepped_over.extend(&block.stmts));
        stepped_over
    }

    fn peel_through<'e>(&'e self, on_block: &mut dyn FnMut(&'e HirBlock)) -> &'e HirExpr {
        let expr = self;
        match &expr.kind {
            // Not a wrapper around a place: a prefetch *consumes* an address and
            // produces nothing, so peeling it would hand the caller a place the
            // program never reads.
            HirExprKind::Prefetch(_) => expr,
            HirExprKind::Cast(c) => c.expr.peel_through(on_block),
            HirExprKind::AddrOf(inner) | HirExprKind::Deref(inner) => inner.peel_through(on_block),
            HirExprKind::Block(b) => match b.result.as_deref() {
                Some(tail) => {
                    on_block(b);
                    tail.peel_through(on_block)
                }

                // A block with no tail produces no place; it is its own answer.
                None => expr,
            },

            // Not a wrapper: this node IS the place (or the value) the caller
            // asked about. Enumerated rather than swallowed by a `_`, because the
            // default is the *unsafe* direction — a new wrapper left unpeeled hides
            // an alias, and a hidden alias is a second teardown on one allocation.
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
            | HirExprKind::NewArray(_)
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
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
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

    /// The local this expression names once the transparent wrappers are peeled, when it
    /// names one.
    ///
    /// The one answer to "which local is this", so a release, a withholding and an
    /// alias edge cannot disagree about whether `*&x` is `x`.
    pub fn peel_to_local(&self) -> Option<LocalId> {
        if let HirExprKind::Local(id) = &self.peel_transparent().kind {
            return Some(*id);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use crate::expr::{HirExpr, HirExprKind, HirFieldExpr};
    use crate::query::Probe;
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn wrap(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
    }

    fn local(id: u32) -> HirExpr {
        wrap(HirExprKind::Local(LocalId::new(id)))
    }

    /// `{ s; { t; a } }` names `a`, and both statements run on the way to it.
    #[test]
    fn test_peeled_statements_of_nested_blocks_run_outermost_first() {
        let holding = |value: i128, tail: HirExpr| {
            let read = HirStmt::new(
                HirStmtKind::Expression(wrap(HirExprKind::IntLiteral(value))),
                sp(),
            );
            let mut block = HirBlock::new(vec![read], sp());
            block.result = Some(Box::new(tail));
            wrap(HirExprKind::Block(Box::new(block)))
        };
        let nested = holding(1, holding(2, local(3)));
        let read: Vec<bool> = nested
            .peeled_statements()
            .into_iter()
            .zip([1, 2])
            .map(|(stmt, expected)| {
                stmt.any_expr(|e| {
                    Probe::found_when(matches!(e.kind, HirExprKind::IntLiteral(v) if v == expected))
                })
            })
            .collect();
        assert_eq!(read, [true, true]);
        assert_eq!(nested.peel_to_local(), Some(LocalId::new(3)));
        assert!(local(3).peeled_statements().is_empty());
    }

    #[test]
    fn test_peel_transparent_bare_local_is_its_own_place() {
        assert!(matches!(
            local(3).peel_transparent().kind,
            HirExprKind::Local(id) if id == LocalId::new(3)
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
            chain.peel_transparent().kind,
            HirExprKind::Local(id) if id == LocalId::new(5)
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
            block.peel_transparent().kind,
            HirExprKind::Local(id) if id == LocalId::new(9)
        ));
    }

    /// The error case that keeps the peel honest: a projection is a
    /// *different* place from its receiver, so it must survive the peel.
    /// Collapsing it would make a field read look like a whole-binding alias.
    #[test]
    fn test_peel_transparent_keeps_a_field_projection() {
        let field = wrap(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(local(5)),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }));
        assert!(matches!(
            field.peel_transparent().kind,
            HirExprKind::Field(_)
        ));
    }

    #[test]
    fn test_peel_transparent_leaves_a_computed_value_alone() {
        let lit = wrap(HirExprKind::IntLiteral(7));
        assert!(matches!(
            lit.peel_transparent().kind,
            HirExprKind::IntLiteral(7)
        ));
    }
}
