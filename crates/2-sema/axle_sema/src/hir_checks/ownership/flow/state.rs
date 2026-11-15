//! Lattice state for the flow-sensitive ownership tracker.
//!
//! Defines the binding key (a typed `Local(N)` / `Param(N)` enum), the
//! per-binding [`BindingState`], the per-fn [`State`] map, the lattice `meet`
//! for branch joins, and the [`seed_params`] helper that produces the entry
//! state from a function's parameter list.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_diagnostics::{SourceId, Span, SyntheticReason};
use axle_hir::HirParameter;

use super::dependents::Dependents;
use super::field_chain::FieldChain;
use crate::error::SemanticError;

/// Typed key for the binding state map.
/// `BindingKey::{Local, Param}` carries the binding's id and kind
/// at every call site without bias arithmetic.
// `Ord` so diagnostics keyed by binding come out in a deterministic order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum BindingKey {
    Local(u32),
    Param(u32),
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
        root: BindingRoot,
        chain: FieldChain,
    },
    /// A **slot** of an array local or parameter, addressed by a constant
    /// index (`a[0]`). A variable index names no single place, so it has no
    /// key: the lattice answers for the slots it can name and leaves the rest
    /// to the runtime, where a released slot is emptied (see
    /// `drop_insertion::bindings::explicit_free`).
    Element {
        root: BindingRoot,
        index: i128,
    },
}

/// The binding an object is held in — where a field chain bottoms out.
///
/// Its own type rather than a [`BindingKey`] because a projection chain bottoms
/// out at the binding it started from: `a.b.buf` roots at `a`. Naming the two
/// roots a field can have keeps the key finite, which a `root: BindingKey`
/// could not be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum BindingRoot {
    Local(u32),
    Param(u32),
}

impl BindingRoot {
    /// The key this root addresses in the state map.
    pub(super) fn key(self) -> BindingKey {
        match self {
            BindingRoot::Local(id) => BindingKey::Local(id),
            BindingRoot::Param(id) => BindingKey::Param(id),
        }
    }

    fn is_local_of(self, locals: &[u32]) -> bool {
        matches!(self, BindingRoot::Local(id) if locals.contains(&id))
    }
}

impl BindingKey {
    /// Whether this key addresses a field read out of one of `locals`.
    pub(super) fn is_field_of(&self, locals: &[u32]) -> bool {
        matches!(self, BindingKey::Field { root, .. } if root.is_local_of(locals))
    }

    /// Whether this key addresses `Local(id)` for one of `locals`, or a field
    /// read out of such a local. Used to drop a scope's bindings — and the
    /// fields of the objects they hold — before a branch or loop join.
    fn is_local_or_field_of(&self, locals: &[u32]) -> bool {
        match self {
            BindingKey::Local(id) => locals.contains(id),
            BindingKey::Field { root, .. } | BindingKey::Element { root, .. } => {
                root.is_local_of(locals)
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
/// carries that property — see [`earliest`].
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
    fn join(&self, other: &Self) -> Self {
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
            | (Dropped { at: a }, MaybeDropped { at: b }) => MaybeDropped {
                at: earliest(Some(a), Some(b)).unwrap_or(a),
            },
            (
                MaybeDropped { at },
                LiveOwned | LiveBorrow | Consumed { .. } | MaybeConsumed { .. },
            )
            | (
                LiveOwned | LiveBorrow | Consumed { .. } | MaybeConsumed { .. },
                MaybeDropped { at },
            ) => MaybeDropped { at },
            (Dropped { at: a }, Dropped { at: b }) => Dropped {
                at: earliest(Some(a), Some(b)).unwrap_or(a),
            },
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
                at: earliest(Some(at), other.span()).unwrap_or(at),
            },
            // Consumed on both paths: the binding is gone whichever way
            // control went, and the earliest span is the first move.
            (Consumed { at: a }, Consumed { at: b }) => Consumed {
                at: earliest(Some(a), Some(b)).unwrap_or(a),
            },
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
fn earliest(a: Option<Span>, b: Option<Span>) -> Option<Span> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if order_key(b) < order_key(a) { b } else { a }),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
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

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct State {
    binds: HashMap<BindingKey, BindingState>,
    /// The names that read storage another name releases.
    pub(super) dependents: Dependents,
}

impl State {
    pub(super) fn get(&self, key: BindingKey) -> Option<BindingState> {
        self.binds.get(&key).copied()
    }

    /// Every local and parameter binding with its state, fields and slots left
    /// out: the bindings whose own release a function exit owes.
    pub(super) fn whole_bindings(&self) -> impl Iterator<Item = (BindingKey, BindingState)> + '_ {
        self.binds.iter().filter_map(|(&key, &state)| match key {
            BindingKey::Local(_) | BindingKey::Param(_) => Some((key, state)),
            BindingKey::Field { .. } | BindingKey::Element { .. } => None,
        })
    }

    pub(super) fn set(&mut self, key: BindingKey, s: BindingState) {
        self.binds.insert(key, s);
    }

    /// Drop every `Local(id)` entry whose id appears in `locals`, and every
    /// field read out of one. Used by the loop fixpoint and the per-arm
    /// walks to discard scope-local bindings declared inside a body before
    /// joining with the entry state. Without this, a
    /// `let b = ...; consume(b);` shape inside a loop leaves `b: Consumed`
    /// (or `MaybeConsumed`) at the end of iter N; iter N+1's `prev` carries
    /// that state, and the meet against the freshly-rebound `b` widens to
    /// `MaybeConsumed` even though each iteration's `b` is a distinct
    /// semantic binding. A field of `b` goes with it — which is why the
    /// tracker reports a field still charged on a scope's locals *before*
    /// calling this (the tracker's `leave_scope`): `b`'s destructor runs at this
    /// point and releases that field a second time.
    pub(super) fn forget_local_keys(&mut self, locals: &[u32]) {
        self.binds
            .retain(|key, _| !key.is_local_or_field_of(locals));
        self.dependents.forget_locals(locals);
    }

    /// Drop the fields charged on `root` — a rebind puts a whole new object
    /// behind the binding, and the old one's fields left with it.
    pub(super) fn forget_field_keys(&mut self, root: BindingRoot) {
        self.binds
            .retain(|key, _| !matches!(key, BindingKey::Field { root: r, .. } if *r == root));
    }

    /// Drop every slot state recorded on `root` — the array behind the binding
    /// was replaced, or a store through a variable index may have refilled any
    /// slot.
    pub(super) fn forget_element_keys(&mut self, root: BindingRoot) {
        self.binds
            .retain(|key, _| !matches!(key, BindingKey::Element { root: r, .. } if *r == root));
    }

    /// Drop the fields and slots of `root` that were released by hand — a callee
    /// handed the whole object may have put something back in any of them. The
    /// places charged for a transfer stay: the object still releases those.
    pub(super) fn forget_dropped_places(&mut self, root: BindingRoot) {
        self.binds.retain(|key, state| {
            let place_of_root = match key {
                BindingKey::Field { root: r, .. } | BindingKey::Element { root: r, .. } => {
                    *r == root
                }
                BindingKey::Local(_) | BindingKey::Param(_) => false,
            };
            !(place_of_root && matches!(state, BindingState::Dropped { .. }))
        });
    }

    /// Drop the fields charged **inside** the object at `root.outer` — a store
    /// to `outer` puts a new object there, and the old one's fields left with
    /// it.
    pub(super) fn forget_fields_inside(&mut self, root: BindingRoot, outer: &FieldChain) {
        self.binds.retain(|key, _| {
            !matches!(
                key,
                BindingKey::Field { root: r, chain }
                    if *r == root && chain.is_strictly_inside(outer)
            )
        });
    }

    /// Drop every field charge — reported at a function exit, which no later
    /// point may report a second time.
    pub(super) fn forget_charged_fields(&mut self) {
        self.binds.retain(|key, s| {
            !matches!(
                (key, s),
                (BindingKey::Field { .. }, BindingState::Consumed { .. })
                    | (BindingKey::Field { .. }, BindingState::MaybeConsumed { .. })
            )
        });
    }

    /// Every field still charged at this point, with the span of the transfer
    /// that charged it. A transfer leaves a field charged; the object it was
    /// read out of does not stop releasing it, which is what the caller of
    /// this reads off as the double release.
    ///
    /// `MaybeConsumed` counts: one path that hands the field on and then lets
    /// the destructor release it is one path to a double release.
    pub(super) fn charged_fields(&self) -> impl Iterator<Item = (BindingKey, Span)> + '_ {
        self.binds.iter().filter_map(|(&key, s)| match (key, s) {
            (BindingKey::Field { .. }, BindingState::Consumed { at })
            | (BindingKey::Field { .. }, BindingState::MaybeConsumed { at }) => Some((key, *at)),
            (
                BindingKey::Field { .. },
                BindingState::LiveOwned
                | BindingState::LiveBorrow
                | BindingState::Dropped { .. }
                | BindingState::MaybeDropped { .. },
            )
            | (BindingKey::Local(_) | BindingKey::Param(_) | BindingKey::Element { .. }, _) => None,
        })
    }

    /// Branch join over every key present on either side.
    ///
    /// The per-binding algebra is [`BindingState`]'s `join`; what stays
    /// here is the **policy on absence**, and it is the reason this domain does
    /// not ride the kernel's `MapLattice`.
    ///
    /// `MapLattice` reads an absent key as ⊤ — unconstrained — so its join
    /// *drops* a key that only one side carries. Here an absent key means the
    /// binding does not exist on that path, and the side that has one keeps it.
    /// Dropping it instead would erase a binding consumed on one branch only,
    /// and the double-move it sets up would go undiagnosed.
    ///
    /// The two conventions are opposite and both are right for their domain.
    /// The kernel says so itself: its map has no representable ⊥.
    pub(super) fn meet(&self, other: &State) -> State {
        let mut out = State::default();
        let keys = self
            .binds
            .keys()
            .chain(other.binds.keys())
            .copied()
            .collect::<HashSet<_>>();
        for k in keys {
            let merged = match (self.get(k), other.get(k)) {
                (Some(a), Some(b)) => a.join(&b),
                // Present on one path only: the binding exists there, and the
                // join has nothing to weaken it against.
                (Some(v), None) | (None, Some(v)) => v,
                (None, None) => continue,
            };
            out.set(k, merged);
        }
        out.dependents = self.dependents.union(&other.dependents);
        out
    }
}

/// Produce the entry state for a function from its parameter
/// ownership annotations. `Owned` → `LiveOwned`; `Mutable` /
/// `Borrowed` → `LiveBorrow`.
pub(super) fn seed_params(params: &[HirParameter], state: &mut State) {
    for p in params {
        let s = match p.ownership {
            OwnershipKind::Owned => BindingState::LiveOwned,
            OwnershipKind::Mutable | OwnershipKind::Borrowed => BindingState::LiveBorrow,
        };
        state.set(BindingKey::Param(p.id.0), s);
    }
}

/// Dedupe `errors[from..]` by `(code, span, message)`, preserving the
/// first occurrence. Used after the loop fixpoint so a diagnostic
/// emitted on every iteration only reaches the user once; the message is in the
/// key so two bindings refused at one call span both reach the user.
pub(super) fn dedupe_errors_from(errors: &mut Vec<SemanticError>, from: usize) {
    if from >= errors.len() {
        return;
    }
    let mut seen = HashSet::new();
    let mut write = from;
    for read in from..errors.len() {
        let key = (
            errors[read].code,
            errors[read].span,
            errors[read].message.clone(),
        );
        if seen.insert(key) {
            errors.swap(write, read);
            write += 1;
        }
    }
    errors.truncate(write);
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::SourceSpan;
    use axle_hir::{
        AccessBytes, HirExpr, HirExprKind, HirFieldExpr, HirNodeId, HirParameter, HirType,
        LoadAbiAttrs, LocalId, ParamId, TypeId,
    };

    use super::*;

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            at(0),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// The key of field `index` read out of local `local`.
    fn field_key(local: u32, index: u32) -> BindingKey {
        let (root, chain) = FieldChain::of(&local_expr(local), TypeId::new(1), index)
            .expect("a one-step field chain on a local is keyed");
        BindingKey::Field { root, chain }
    }

    fn element_key(local: u32, index: i128) -> BindingKey {
        BindingKey::Element {
            root: BindingRoot::Local(local),
            index,
        }
    }

    /// A join of two readable-or-consumed states must answer the same whichever
    /// side the consumed span sits on, so the pair is checked both ways.
    #[test]
    fn test_join_of_a_maybe_dropped_and_a_consume_keeps_the_drop_span() {
        let dropped_on_some_paths = BindingState::MaybeDropped { at: at(7) };
        let consumed = BindingState::Consumed { at: at(1) };
        assert_eq!(
            dropped_on_some_paths.join(&consumed),
            BindingState::MaybeDropped { at: at(7) }
        );
        assert_eq!(
            consumed.join(&dropped_on_some_paths),
            BindingState::MaybeDropped { at: at(7) }
        );
    }

    /// The report names the first move: a `MaybeConsumed` joined with a later
    /// `Consumed` keeps the earlier span whichever operand carries it.
    #[test]
    fn test_join_of_a_maybe_consumed_with_a_later_consume_keeps_the_earlier_span() {
        let maybe = BindingState::MaybeConsumed { at: at(20) };
        let later = BindingState::Consumed { at: at(3) };
        assert_eq!(
            maybe.join(&later),
            BindingState::MaybeConsumed { at: at(3) }
        );
        assert_eq!(
            later.join(&maybe),
            BindingState::MaybeConsumed { at: at(3) }
        );
    }

    /// A `MaybeConsumed` binding still carries the move on one path; a borrow or
    /// an owned view on the other must not resurrect it as readable.
    #[test]
    fn test_join_of_a_maybe_consumed_with_a_live_view_stays_maybe_consumed() {
        let maybe = BindingState::MaybeConsumed { at: at(2) };
        for live in [BindingState::LiveOwned, BindingState::LiveBorrow] {
            assert_eq!(
                maybe.join(&live),
                BindingState::MaybeConsumed { at: at(2) },
                "{live:?} joined into a maybe-consumed binding"
            );
            assert_eq!(live.join(&maybe), BindingState::MaybeConsumed { at: at(2) });
        }
    }

    /// Two drops on different paths keep the earlier drop, so the diagnostic
    /// names the release that happened first.
    #[test]
    fn test_join_of_a_maybe_dropped_with_a_drop_keeps_the_earliest_drop() {
        let maybe = BindingState::MaybeDropped { at: at(9) };
        let drop = BindingState::Dropped { at: at(4) };
        assert_eq!(maybe.join(&drop), BindingState::MaybeDropped { at: at(4) });
        assert_eq!(drop.join(&maybe), BindingState::MaybeDropped { at: at(4) });
    }

    /// A binding dropped on one arm and consumed on the other is released on
    /// both paths; the meet keeps the drop, not the move, as the state.
    #[test]
    fn test_meet_of_a_consume_and_a_drop_on_the_two_arms_is_dropped() {
        let key = BindingKey::Local(0);
        let mut then_arm = State::default();
        then_arm.set(key, BindingState::Consumed { at: at(10) });
        let mut else_arm = State::default();
        else_arm.set(key, BindingState::Dropped { at: at(5) });
        assert_eq!(
            then_arm.meet(&else_arm).get(key),
            Some(BindingState::Dropped { at: at(5) })
        );
    }

    /// A scope's own locals and the fields read out of them leave the state at a
    /// loop or branch join; a parameter and a sibling local stay.
    #[test]
    fn test_forget_local_keys_drops_a_local_and_its_fields_only() {
        let mut state = State::default();
        state.set(BindingKey::Local(0), BindingState::LiveOwned);
        state.set(BindingKey::Local(1), BindingState::LiveOwned);
        state.set(BindingKey::Param(0), BindingState::LiveBorrow);
        state.set(field_key(0, 2), BindingState::LiveOwned);
        state.set(field_key(1, 2), BindingState::LiveOwned);
        state.set(element_key(0, 3), BindingState::LiveOwned);
        state.forget_local_keys(&[0]);
        assert_eq!(state.get(BindingKey::Local(0)), None);
        assert_eq!(state.get(field_key(0, 2)), None);
        assert_eq!(state.get(element_key(0, 3)), None);
        assert_eq!(
            state.get(BindingKey::Local(1)),
            Some(BindingState::LiveOwned)
        );
        assert_eq!(
            state.get(BindingKey::Param(0)),
            Some(BindingState::LiveBorrow)
        );
        assert_eq!(state.get(field_key(1, 2)), Some(BindingState::LiveOwned));
    }

    /// A rebind replaces the whole object, so the fields of the old one go, while
    /// the binding itself and its array slots stay.
    #[test]
    fn test_forget_field_keys_drops_the_fields_of_one_root_only() {
        let mut state = State::default();
        state.set(BindingKey::Local(0), BindingState::Consumed { at: at(1) });
        state.set(field_key(0, 2), BindingState::Consumed { at: at(2) });
        state.set(field_key(1, 2), BindingState::Consumed { at: at(3) });
        state.set(element_key(0, 3), BindingState::Consumed { at: at(4) });
        state.forget_field_keys(BindingRoot::Local(0));
        assert_eq!(state.get(field_key(0, 2)), None);
        assert_eq!(
            state.get(field_key(1, 2)),
            Some(BindingState::Consumed { at: at(3) })
        );
        assert_eq!(
            state.get(BindingKey::Local(0)),
            Some(BindingState::Consumed { at: at(1) })
        );
        assert_eq!(
            state.get(element_key(0, 3)),
            Some(BindingState::Consumed { at: at(4) })
        );
    }

    /// Replacing an array drops its slot states; the fields of the same root and
    /// the root itself are not slots.
    #[test]
    fn test_forget_element_keys_drops_the_slots_of_one_root_only() {
        let mut state = State::default();
        state.set(BindingKey::Local(0), BindingState::LiveOwned);
        state.set(field_key(0, 2), BindingState::LiveOwned);
        state.set(element_key(0, 3), BindingState::Dropped { at: at(4) });
        state.set(element_key(1, 3), BindingState::Dropped { at: at(5) });
        state.forget_element_keys(BindingRoot::Local(0));
        assert_eq!(state.get(element_key(0, 3)), None);
        assert_eq!(
            state.get(element_key(1, 3)),
            Some(BindingState::Dropped { at: at(5) })
        );
        assert_eq!(state.get(field_key(0, 2)), Some(BindingState::LiveOwned));
        assert_eq!(
            state.get(BindingKey::Local(0)),
            Some(BindingState::LiveOwned)
        );
    }

    /// A callee given the whole object may have refilled a field it had released
    /// by hand, so those places are forgotten. A field still charged for a
    /// transfer stays, because the object still releases it.
    #[test]
    fn test_forget_dropped_places_keeps_the_charged_fields_of_the_root() {
        let mut state = State::default();
        state.set(field_key(0, 2), BindingState::Dropped { at: at(1) });
        state.set(field_key(0, 3), BindingState::Consumed { at: at(2) });
        state.set(element_key(0, 1), BindingState::Dropped { at: at(3) });
        state.set(field_key(1, 2), BindingState::Dropped { at: at(4) });
        state.set(BindingKey::Local(0), BindingState::Dropped { at: at(5) });
        state.forget_dropped_places(BindingRoot::Local(0));
        assert_eq!(state.get(field_key(0, 2)), None);
        assert_eq!(state.get(element_key(0, 1)), None);
        assert_eq!(
            state.get(field_key(0, 3)),
            Some(BindingState::Consumed { at: at(2) })
        );
        assert_eq!(
            state.get(field_key(1, 2)),
            Some(BindingState::Dropped { at: at(4) })
        );
        assert_eq!(
            state.get(BindingKey::Local(0)),
            Some(BindingState::Dropped { at: at(5) })
        );
    }

    /// A store to `h.a` puts a new object there, so the fields read inside the old
    /// `h.a` leave with it. The field `h.a` itself and its sibling stay.
    #[test]
    fn test_forget_fields_inside_drops_the_fields_under_the_stored_path_only() {
        let (_, outer) = FieldChain::of(&local_expr(0), TypeId::new(1), 2)
            .expect("a one-step field chain on a local is keyed");
        let inner_receiver = HirExpr::new(
            HirNodeId::new(0),
            at(0),
            HirType::I32,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(local_expr(0)),
                index: 2,
                origin: TypeId::new(1),
                load_attrs: LoadAbiAttrs::default(),
                bytes: AccessBytes::default(),
            }),
        );
        let (root, inner) = FieldChain::of(&inner_receiver, TypeId::new(2), 5)
            .expect("a two-step field chain on a local is keyed");
        let mut state = State::default();
        state.set(field_key(0, 2), BindingState::LiveOwned);
        state.set(
            BindingKey::Field { root, chain: inner },
            BindingState::Consumed { at: at(4) },
        );
        state.set(field_key(0, 3), BindingState::Consumed { at: at(6) });
        state.forget_fields_inside(BindingRoot::Local(0), &outer);
        assert_eq!(state.get(BindingKey::Field { root, chain: inner }), None);
        assert_eq!(state.get(field_key(0, 2)), Some(BindingState::LiveOwned));
        assert_eq!(
            state.get(field_key(0, 3)),
            Some(BindingState::Consumed { at: at(6) })
        );
    }

    /// The function exit reports each charged field once, so the charges are
    /// cleared there; a live field and a whole binding are not charges.
    #[test]
    fn test_forget_charged_fields_clears_the_charges_and_nothing_else() {
        let mut state = State::default();
        state.set(field_key(0, 2), BindingState::Consumed { at: at(10) });
        state.set(field_key(0, 3), BindingState::MaybeConsumed { at: at(20) });
        state.set(field_key(0, 4), BindingState::LiveOwned);
        state.set(BindingKey::Local(0), BindingState::Consumed { at: at(50) });
        state.forget_charged_fields();
        assert_eq!(state.get(field_key(0, 2)), None);
        assert_eq!(state.get(field_key(0, 3)), None);
        assert_eq!(state.get(field_key(0, 4)), Some(BindingState::LiveOwned));
        assert_eq!(
            state.get(BindingKey::Local(0)),
            Some(BindingState::Consumed { at: at(50) })
        );
    }

    /// The charged fields are the ones a double release can come from: a consumed
    /// or maybe-consumed field, never a dropped one, a slot, or a whole binding.
    #[test]
    fn test_charged_fields_reports_consumed_fields_and_no_other_place() {
        let mut state = State::default();
        state.set(field_key(0, 2), BindingState::Consumed { at: at(10) });
        state.set(field_key(0, 3), BindingState::MaybeConsumed { at: at(20) });
        state.set(field_key(0, 4), BindingState::Dropped { at: at(30) });
        state.set(element_key(0, 1), BindingState::Consumed { at: at(40) });
        state.set(BindingKey::Local(0), BindingState::Consumed { at: at(50) });
        let mut charged: Vec<Span> = state.charged_fields().map(|(_, span)| span).collect();
        charged.sort_by_key(|span| span.start());
        assert_eq!(charged, vec![at(10), at(20)]);
    }

    /// Scope-exit releases are owed by whole bindings only; a field or a slot is
    /// released through its object, so it is not in this list.
    #[test]
    fn test_whole_bindings_lists_locals_and_params_and_no_field_or_slot() {
        let mut state = State::default();
        state.set(BindingKey::Local(0), BindingState::LiveOwned);
        state.set(BindingKey::Param(0), BindingState::LiveBorrow);
        state.set(field_key(0, 2), BindingState::LiveOwned);
        state.set(element_key(0, 1), BindingState::LiveOwned);
        let keys: Vec<BindingKey> = state.whole_bindings().map(|(key, _)| key).collect();
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(&BindingKey::Local(0)));
        assert!(keys.contains(&BindingKey::Param(0)));
    }

    /// An owned parameter starts live and owned; a mutable or borrowed one starts
    /// as a borrow, which is what makes a later `own` hand-over refusable.
    #[test]
    fn test_seed_params_gives_owned_params_a_live_owner_and_the_rest_a_borrow() {
        let param = |id: u32, ownership: OwnershipKind| HirParameter {
            id: ParamId::new(id),
            name: "p".into(),
            ty: HirType::I32,
            ownership,
            span: at(0),
            ..Default::default()
        };
        let params = vec![
            param(0, OwnershipKind::Owned),
            param(1, OwnershipKind::Mutable),
            param(2, OwnershipKind::Borrowed),
        ];
        let mut state = State::default();
        seed_params(&params, &mut state);
        assert_eq!(
            state.get(BindingKey::Param(0)),
            Some(BindingState::LiveOwned)
        );
        assert_eq!(
            state.get(BindingKey::Param(1)),
            Some(BindingState::LiveBorrow)
        );
        assert_eq!(
            state.get(BindingKey::Param(2)),
            Some(BindingState::LiveBorrow)
        );
    }

    /// Two reports of one misuse at one span collapse to one; a third at another
    /// span survives, so the dedupe cannot swallow a second site.
    #[test]
    fn test_dedupe_errors_collapses_identical_reports_and_keeps_a_distinct_span() {
        let mut errors = vec![
            SemanticError::no_main_function(at(0)),
            SemanticError::no_main_function(at(0)),
            SemanticError::no_main_function(at(5)),
        ];
        dedupe_errors_from(&mut errors, 0);
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[1].span, at(5));
    }

    /// Only the diagnostics the walk of one function produced are deduplicated:
    /// the prefix an earlier function left in the sink is not touched.
    #[test]
    fn test_dedupe_errors_from_leaves_the_prefix_before_the_mark_alone() {
        let mut errors = vec![
            SemanticError::no_main_function(at(9)),
            SemanticError::no_main_function(at(0)),
            SemanticError::no_main_function(at(0)),
        ];
        dedupe_errors_from(&mut errors, 1);
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].span, at(9));
    }

    fn at(start: u32) -> Span {
        Span::new(start, start + 1)
    }

    /// Both branches consume the same binding at distinct call sites.
    /// The join must stay `Consumed` (not panic on the catch-all, not
    /// resurrect the binding to `LiveBorrow`) and keep the earliest span.
    #[test]
    fn meet_consumed_both_branches_stays_consumed() {
        let key = BindingKey::Local(0);
        let mut then_branch = State::default();
        then_branch.set(
            key,
            BindingState::Consumed {
                at: Span::new(10, 12),
            },
        );
        let mut else_branch = State::default();
        else_branch.set(
            key,
            BindingState::Consumed {
                at: Span::new(30, 32),
            },
        );

        let merged = then_branch.meet(&else_branch);
        match merged.get(key) {
            Some(BindingState::Consumed { at }) => assert_eq!(at.start(), 10),
            other => panic!("expected Consumed after both-branch move, got {other:?}"),
        }
    }

    /// The whole point of the join: one branch consumed, the other did not.
    /// Answering `Consumed` would report a move the other path never made;
    /// answering a live state would let the next use through silently.
    #[test]
    fn test_join_of_a_consumed_and_a_readable_binding_is_maybe_consumed() {
        let consumed = BindingState::Consumed { at: at(10) };
        for live in [BindingState::LiveOwned, BindingState::LiveBorrow] {
            assert_eq!(
                consumed.join(&live),
                BindingState::MaybeConsumed { at: at(10) },
                "consume on one path, {live:?} on the other"
            );
            assert_eq!(
                live.join(&consumed),
                BindingState::MaybeConsumed { at: at(10) }
            );
        }
    }

    /// Consumed on both paths keeps the **earliest** span, whichever order the
    /// branches are joined in — the double-move diagnostic points at the first
    /// move, not at whichever branch the walker happened to visit last.
    #[test]
    fn test_join_of_two_consumes_keeps_the_earliest_span_either_way_round() {
        let early = BindingState::Consumed { at: at(3) };
        let late = BindingState::Consumed { at: at(50) };
        assert_eq!(early.join(&late), BindingState::Consumed { at: at(3) });
        assert_eq!(late.join(&early), BindingState::Consumed { at: at(3) });
    }

    /// `Dropped` absorbs everything: a use-after-free is already an error on
    /// that path, and letting a live branch pull the join back down would hide
    /// it behind whichever branch the reader looked at.
    #[test]
    fn test_join_of_a_drop_and_a_move_is_dropped() {
        let dropped = BindingState::Dropped { at: at(7) };
        let moved = BindingState::Consumed { at: at(1) };
        assert_eq!(dropped.join(&moved), BindingState::Dropped { at: at(7) });
        assert_eq!(moved.join(&dropped), BindingState::Dropped { at: at(7) });
    }

    /// A drop on one path and a live binding on the other is dropped on some
    /// paths only: the span stays the drop's, whatever the other side carries.
    #[test]
    fn test_join_of_a_drop_and_a_live_path_is_maybe_dropped() {
        let dropped = BindingState::Dropped { at: at(7) };
        for other in [
            BindingState::LiveOwned,
            BindingState::LiveBorrow,
            BindingState::MaybeConsumed { at: at(2) },
        ] {
            assert_eq!(
                dropped.join(&other),
                BindingState::MaybeDropped { at: at(7) }
            );
            assert_eq!(
                other.join(&dropped),
                BindingState::MaybeDropped { at: at(7) }
            );
        }
    }

    /// An owned and a borrowed view meet as borrowed — the weaker claim, so
    /// the next consume is what reports rather than this join.
    #[test]
    fn test_join_of_owned_and_borrowed_is_borrowed() {
        assert_eq!(
            BindingState::LiveOwned.join(&BindingState::LiveBorrow),
            BindingState::LiveBorrow
        );
        assert_eq!(
            BindingState::LiveBorrow.join(&BindingState::LiveOwned),
            BindingState::LiveBorrow
        );
    }

    /// Total by construction: every pair has an answer, and joining is
    /// commutative and idempotent over the whole domain. The hand-written
    /// form needed a `debug_assert!` for a pair it believed unreachable plus a
    /// release-mode fallback — a claim that only held in one build profile.
    #[test]
    fn test_join_is_commutative_and_idempotent_over_every_pair() {
        // A set whose spans all start at distinct bytes is the one shape a
        // `start`-only comparison cannot get wrong. The last four tie on `start`
        // with an earlier one and differ from it: two kinds over the same bytes,
        // and two of one kind over bytes that start together and end apart.
        let src = SourceSpan::new(SourceId::ANONYMOUS, 4, 5);
        let all = [
            BindingState::LiveOwned,
            BindingState::LiveBorrow,
            BindingState::Consumed { at: at(4) },
            BindingState::Dropped { at: at(5) },
            BindingState::MaybeConsumed { at: at(6) },
            BindingState::Consumed {
                at: Span::Inherited {
                    from: src,
                    reason: SyntheticReason::Wrap,
                },
            },
            BindingState::Dropped {
                at: Span::RuntimeSynth { function: src },
            },
            BindingState::Consumed {
                at: Span::Source(SourceSpan::new(SourceId::ANONYMOUS, 4, 9)),
            },
            BindingState::MaybeConsumed {
                at: Span::Inherited {
                    from: SourceSpan::new(SourceId::ANONYMOUS, 6, 7),
                    reason: SyntheticReason::Wrap,
                },
            },
        ];
        for a in all {
            assert_eq!(a.join(&a), a, "{a:?} joined with itself");
            for b in all {
                assert_eq!(a.join(&b), b.join(&a), "{a:?} vs {b:?}");
                // Associativity too: `meet` folds a branch's arms with no
                // stated order, so `(a ∨ b) ∨ c` and `a ∨ (b ∨ c)` must agree
                // for every triple, not merely for the pairs.
                for c in all {
                    assert_eq!(
                        a.join(&b).join(&c),
                        a.join(&b.join(&c)),
                        "{a:?}, {b:?}, {c:?}"
                    );
                }
            }
        }
    }

    /// The policy this domain keeps for itself, and the reason it does not
    /// ride `MapLattice`: a binding present on one path only survives the
    /// join. Dropping it — which is what an absent-means-⊤ map does — would
    /// erase a consume that happened on one branch, and the double-move it
    /// sets up would go undiagnosed.
    #[test]
    fn test_meet_keeps_a_binding_present_on_one_branch_only() {
        let key = BindingKey::Local(1);
        let mut consumed_side = State::default();
        consumed_side.set(key, BindingState::Consumed { at: at(9) });

        let joined = consumed_side.meet(&State::default());
        assert_eq!(
            joined.get(key),
            Some(BindingState::Consumed { at: at(9) }),
            "the branch that has the binding keeps it"
        );
        assert_eq!(
            State::default().meet(&consumed_side).get(key),
            joined.get(key)
        );
    }

    /// Three branches, and the span must not depend on how the fold
    /// associates. A `match` with three arms folds pairwise in whatever order
    /// the walker reaches them, so a join that keeps "its own" span rather
    /// than the earliest makes the double-move diagnostic name the last
    /// branch visited instead of the first move.
    #[test]
    fn test_join_is_associative_over_the_span_it_keeps() {
        let all = [
            BindingState::LiveOwned,
            BindingState::LiveBorrow,
            BindingState::Consumed { at: at(10) },
            BindingState::Consumed { at: at(90) },
            BindingState::Dropped { at: at(50) },
            BindingState::MaybeConsumed { at: at(30) },
        ];
        for a in all {
            for b in all {
                for c in all {
                    assert_eq!(
                        a.join(&b).join(&c),
                        a.join(&b.join(&c)),
                        "association changed the answer for {a:?} / {b:?} / {c:?}"
                    );
                }
            }
        }
    }

    /// The concrete case behind the property: two moves and a live branch.
    /// Whichever way the three fold, the diagnostic points at the *first*
    /// move.
    #[test]
    fn test_join_of_two_moves_and_a_live_branch_keeps_the_first_move() {
        let early = BindingState::Consumed { at: at(10) };
        let late = BindingState::Consumed { at: at(90) };
        let live = BindingState::LiveOwned;
        assert_eq!(
            early.join(&late).join(&live),
            BindingState::MaybeConsumed { at: at(10) }
        );
        assert_eq!(
            early.join(&late.join(&live)),
            BindingState::MaybeConsumed { at: at(10) }
        );
    }
}
