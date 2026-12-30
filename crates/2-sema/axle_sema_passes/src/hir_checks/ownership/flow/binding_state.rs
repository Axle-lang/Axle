//! The per-binding lattice of the flow-sensitive ownership tracker: the key a
//! binding is filed under, the root a field or element hangs from, and the
//! [`BindingState`] with the `join` that merges two paths.
//!
//! Entry invariant: none. Exit: `join` is commutative, associative and
//! idempotent, and the span it keeps is the earliest by a total order, so the
//! diagnostic a merge reports does not depend on the order the arms were met.

use axle_diagnostics::{SourceId, Span, SyntheticReason};
use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{HirExpr, RootBinding};

use super::field_chain::FieldChain;

/// Typed key for the binding state map.
/// `BindingKey::{Local, Param}` carries the binding's id and kind
/// at every call site without bias arithmetic.
// `Ord` so diagnostics keyed by binding come out in a deterministic order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum BindingKey {
    Local(LocalId),
    Param(ParamId),
    /// A **field** of a local or parameter, keyed by the root it belongs to
    /// and the whole chain of fields read out of it (`n.l.buf` is `n` then
    /// `l` then `buf`, never `n` and `buf`).
    ///
    /// A transfer out of a field leaves only that field: charging the root
    /// instead would refuse a read of a field that never moved, and would
    /// refuse an object refilled field by field. What the root keeps is the
    /// release its synthesised destructor performs, so a field still charged
    /// when that destructor runs is a block two owners will free — which the
    /// tracker reports where the binding leaves scope or the function
    /// returns, not this key.
    Field {
        root: RootBinding,
        chain: FieldChain,
    },
    /// A **slot** of an array local or parameter, addressed by a constant
    /// index (`a[0]`). A variable index names no single place, so it has no
    /// key: the lattice answers for the slots it can name and leaves the rest
    /// to the runtime, where a released slot is emptied (see
    /// `drop_insertion::bindings::explicit_free`).
    Element {
        root: RootBinding,
        index: i128,
    },
}

impl BindingKey {
    /// The key the binding a field or element hangs from is filed under.
    pub(super) fn of_root(root: RootBinding) -> BindingKey {
        match root {
            RootBinding::Local(id) => BindingKey::Local(id),
            RootBinding::Param(id) => BindingKey::Param(id),
        }
    }

    /// The whole local or parameter `expr` names, with no projection.
    pub(super) fn named_by(expr: &HirExpr) -> Option<BindingKey> {
        RootBinding::named_by(expr.peel_transparent()).map(BindingKey::of_root)
    }

    /// Whether this key addresses a field place.
    pub(super) fn is_field(&self) -> bool {
        match self {
            BindingKey::Field { .. } => true,
            BindingKey::Local(_) | BindingKey::Param(_) | BindingKey::Element { .. } => false,
        }
    }

    /// Whether this key addresses a field or a slot read out of `binding`.
    pub(super) fn hangs_from(&self, binding: BindingKey) -> bool {
        match self {
            BindingKey::Field { root, .. } | BindingKey::Element { root, .. } => {
                BindingKey::of_root(*root) == binding
            }
            BindingKey::Local(_) | BindingKey::Param(_) => false,
        }
    }

    /// Whether this key addresses a field of the object the field `outer` holds.
    pub(super) fn is_inside_field(&self, outer: BindingKey) -> bool {
        match (self, outer) {
            (
                BindingKey::Field { root, chain },
                BindingKey::Field {
                    root: outer_root,
                    chain: outer_chain,
                },
            ) => *root == outer_root && chain.is_strictly_inside(&outer_chain),
            (BindingKey::Local(_) | BindingKey::Param(_) | BindingKey::Element { .. }, _)
            | (
                BindingKey::Field { .. },
                BindingKey::Local(_) | BindingKey::Param(_) | BindingKey::Element { .. },
            ) => false,
        }
    }

    /// Whether this key addresses a field read out of one of `locals`.
    pub(super) fn is_field_of(&self, locals: &[LocalId]) -> bool {
        matches!(self, BindingKey::Field { root, .. } if root.local().is_some_and(|id| locals.contains(&id)))
    }

    /// Whether this key addresses `Local(id)` for one of `locals`, or a field
    /// read out of such a local. Used to drop a scope's bindings — and the
    /// fields of the objects they hold — before a branch or loop join.
    pub(super) fn is_local_or_field_of(&self, locals: &[LocalId]) -> bool {
        match self {
            BindingKey::Local(id) => locals.contains(id),
            BindingKey::Field { root, .. } | BindingKey::Element { root, .. } => {
                root.local().is_some_and(|id| locals.contains(&id))
            }
            BindingKey::Param(_) => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BindingState {
    LiveOwned,
    LiveBorrow,
    Consumed {
        at: Span,
    },
    Dropped {
        at: Span,
    },
    /// Branch join where one path consumed and another didn't.
    /// Carries the consume span for diagnostic context.
    MaybeConsumed {
        at: Span,
    },
    /// Branch join where one path dropped the binding by hand and another left
    /// it alive: the path that did not drop releases nothing, because the
    /// explicit `drop` withdraws the scope-end release on every path.
    MaybeDropped {
        at: Span,
    },
}

/// The per-binding algebra: what two branches meeting on one binding
/// answer.
///
/// Stated as a join, the operation is **total by construction**: every pair has
/// an answer, so there is no unreachable pair to assert about. Each arm
/// destructures the span it keeps from its own pattern, so no arm invents a
/// state for an impossible `None` — and the tempting one
/// ([`BindingState::LiveBorrow`]) resurrects a consumed binding.
///
/// **Commutative and associative**, both checked exhaustively: the walker folds
/// a branch's arms in no stated order and the fixpoint compares rounds with
/// `==`, so an order-dependent answer never settles. The span comparison
/// carries that property — see [`earlier`].
///
/// The order runs from most to least permission, and it is a **diamond** rather
/// than a chain: [`BindingState::LiveOwned`] at the bottom (the binding is the
/// writer's), [`BindingState::LiveBorrow`] and [`BindingState::Consumed`] above
/// it and incomparable with each other — one weakens the claim, the other ends
/// it — their join [`BindingState::MaybeConsumed`], and
/// [`BindingState::Dropped`] at the top. A join therefore only ever weakens: no
/// arm below answers with a state more permissive than either arm it met, and
/// none resurrects a binding a path consumed.
impl BindingState {
    /// Whether a read of the binding is legal on every path.
    pub(super) fn is_live(&self) -> bool {
        match self {
            BindingState::LiveOwned | BindingState::LiveBorrow => true,
            BindingState::Consumed { .. }
            | BindingState::Dropped { .. }
            | BindingState::MaybeConsumed { .. }
            | BindingState::MaybeDropped { .. } => false,
        }
    }

    pub(super) fn join(&self, other: &Self) -> Self {
        use BindingState::*;
        // Every arm keeps the earliest span present, so a fold over three
        // branches is association-independent and the double-move diagnostic
        // does not name whichever arm came last.
        match (*self, *other) {
            // A drop on some paths only: absorbs every other state, so neither
            // the use-after-free nor the leak the surviving path carries is
            // hidden. The span is the earliest **drop**, never a `Consumed`
            // one, which would report a move as the release.
            (MaybeDropped { at: a }, MaybeDropped { at: b })
            | (MaybeDropped { at: a }, Dropped { at: b })
            | (Dropped { at: a }, MaybeDropped { at: b }) => MaybeDropped { at: earlier(a, b) },
            (
                MaybeDropped { at },
                LiveOwned | LiveBorrow | Consumed { .. } | MaybeConsumed { .. },
            )
            | (
                LiveOwned | LiveBorrow | Consumed { .. } | MaybeConsumed { .. },
                MaybeDropped { at },
            ) => MaybeDropped { at },
            (Dropped { at: a }, Dropped { at: b }) => Dropped { at: earlier(a, b) },
            // Released on both paths, by a drop and by a move: gone either way.
            (Dropped { at }, Consumed { .. }) | (Consumed { .. }, Dropped { at }) => Dropped { at },
            (Dropped { at }, LiveOwned | LiveBorrow | MaybeConsumed { .. })
            | (LiveOwned | LiveBorrow | MaybeConsumed { .. }, Dropped { at }) => {
                MaybeDropped { at }
            }
            // Consumed on one path, readable on the other — the case this
            // lattice exists for. The readable states are enumerated, not
            // guarded, so a third one breaks this match instead of falling
            // through to a weaker arm.
            (Consumed { at }, LiveOwned | LiveBorrow)
            | (LiveOwned | LiveBorrow, Consumed { at }) => MaybeConsumed { at },
            (MaybeConsumed { at }, other) | (other, MaybeConsumed { at }) => MaybeConsumed {
                at: other.span().map_or(at, |span| earlier(at, span)),
            },
            // Consumed on both paths: the binding is gone whichever way
            // control went, and the earliest span is the first move.
            (Consumed { at: a }, Consumed { at: b }) => Consumed { at: earlier(a, b) },
            (LiveOwned, LiveOwned) => LiveOwned,
            // An owned and a borrowed view of one binding meet as borrowed:
            // the weaker claim, so the next consume is what reports.
            (LiveBorrow, _) | (_, LiveBorrow) => LiveBorrow,
        }
    }

    /// The span this state carries, when it carries one.
    fn span(self) -> Option<Span> {
        match self {
            BindingState::LiveOwned | BindingState::LiveBorrow => None,
            BindingState::Consumed { at }
            | BindingState::Dropped { at }
            | BindingState::MaybeDropped { at }
            | BindingState::MaybeConsumed { at } => Some(at),
        }
    }
}

/// The earlier of two optional spans — the one a diagnostic should name.
///
/// **Total, because the join has to be commutative.** [`State::meet`] folds a
/// branch's arms in no order and the fixpoint compares rounds with `==`, so a
/// comparison answering "not less than" both ways makes the fold return
/// whichever arm came first. `b.start() < a.start()` does exactly that for two
/// spans starting at the same byte — and `Span::Source(s)` and
/// `Span::Inherited { from: s, .. }` do tie, while not being equal.
///
/// `source` leads the key because `start` is an offset *within* a file:
/// comparing across files by it alone answers about nothing. Across files the
/// order is arbitrary but stable, which is what the fold needs; within one, it
/// is source order.
fn earlier(a: Span, b: Span) -> Span {
    match order_key(b) < order_key(a) {
        true => b,
        false => a,
    }
}

/// A total order over `Span`, injective: same key means same span.
///
/// The variant rank is spelled here rather than derived on `Span`, where an
/// `Ord` would read at every call site as "earlier in the source". It is a
/// tie-break and nothing more.
fn order_key(s: Span) -> (SourceId, u32, u32, u8, Option<SyntheticReason>) {
    let p = s.primary();
    let (rank, reason) = match s {
        Span::Source(_) => (0, None),
        Span::Inherited { reason, .. } => (1, Some(reason)),
        Span::RuntimeSynth { .. } => (2, None),
    };
    (p.source, p.start, p.end, rank, reason)
}
