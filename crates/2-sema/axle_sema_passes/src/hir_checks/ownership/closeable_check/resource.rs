//! What the Closeable check holds to a release, and the lattice its path walk
//! rides.
//!
//! Entry: the resources a function owes, keyed by [`Resource`]. Exit: a [`Path`]
//! that answers, at any point of the walk, whether each of them still owes its
//! release on the path that reached the point.
//!
//! The domain is a must-lattice per resource: [`Obligation::Held`] is ⊤ and the
//! absent default of the kernel's [`MapLattice`], [`Obligation::Released`] is ⊥,
//! and a merge keeps `Held` when any predecessor holds it. A path no execution
//! reaches is [`Lifted::Unreached`], the identity of that merge, so a branch
//! that returns never taints the code after the join.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::HirExpr;

use axle_sema_kernel::dataflow::handler_entry::{HandlerEntry, HandlerLattice};
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::dataflow::lattice::{Lattice, MapLattice};

/// A binding the function must release: a `let` it declares or an `own`
/// parameter it was handed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Resource {
    /// A local declared by a `let` / `const`.
    Local(LocalId),
    /// An `own` parameter, whose duty the caller handed over.
    Param(ParamId),
}

impl Resource {
    /// The binding `expr` is a bare read of, through casts.
    pub(super) fn read_by(expr: &HirExpr) -> Option<Resource> {
        let peeled = expr.peel_casts();
        peeled
            .reads_local()
            .map(Resource::Local)
            .or_else(|| peeled.reads_param().map(Resource::Param))
    }
}

/// The name and span a diagnostic about one [`Resource`] carries, kept in
/// declaration order by the caller so the emission is stable.
pub(super) struct Tracked {
    /// The binding's name, as the author wrote it.
    pub(super) name: String,
    /// Where the binding is declared.
    pub(super) span: Span,
}

/// Whether a resource still owes its release at a point of one path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Obligation {
    /// The resource is still open: some way here never released it.
    Held,
    /// Every way here released it, or handed it to someone who will.
    Released,
}

impl Lattice for Obligation {
    /// `Released` is the most optimistic reading.
    fn bottom() -> Self {
        Obligation::Released
    }

    /// `Held` is the reading that claims nothing, and the absent default of a
    /// [`MapLattice`]: an undeclared binding owes its release.
    fn top() -> Self {
        Obligation::Held
    }

    fn join(&self, other: &Self) -> Self {
        match (*self, *other) {
            (Obligation::Released, Obligation::Released) => Obligation::Released,
            (Obligation::Held, _) | (_, Obligation::Held) => Obligation::Held,
        }
    }

    fn le(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Obligation::Released, _) | (Obligation::Held, Obligation::Held) => true,
            (Obligation::Held, Obligation::Released) => false,
        }
    }
}

/// The obligations on one path through a function, or the fact that no
/// execution reaches the point.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Path {
    reach: Lifted<MapLattice<Resource, Obligation>>,
}

impl Path {
    /// The state at a function's entry: reached, every resource open.
    pub(super) fn entry() -> Self {
        Path {
            reach: Lifted::Facts(MapLattice::new()),
        }
    }

    /// The state past a `return`, `break`, `continue` or `throw`.
    pub(super) fn unreached() -> Self {
        Path {
            reach: Lifted::Unreached,
        }
    }

    /// The state where this path and `other` meet: a resource is open there
    /// when it is open on either, and an unreached side contributes nothing.
    pub(super) fn join(&self, other: &Path) -> Path {
        Path {
            reach: Lattice::join(&self.reach, &other.reach),
        }
    }

    /// `resource` starts, or starts over, owing its release.
    pub(super) fn declare(&mut self, resource: Resource) {
        self.set(resource, Obligation::Held);
    }

    /// `resource` owes nothing further on this path.
    pub(super) fn release(&mut self, resource: Resource) {
        self.set(resource, Obligation::Released);
    }

    /// This path ends here; whatever follows is unreachable from it.
    pub(super) fn diverge(&mut self) {
        self.reach = Lifted::Unreached;
    }

    /// Whether `resource` still owes its release. An unreached point owes
    /// nothing: no execution gets there to leak it.
    pub(super) fn holds(&self, resource: Resource) -> bool {
        match &self.reach {
            Lifted::Facts(obligations) => obligations.get(&resource) == Obligation::Held,
            Lifted::Unreached => false,
        }
    }

    fn set(&mut self, resource: Resource, obligation: Obligation) {
        if let Lifted::Facts(obligations) = &mut self.reach {
            obligations.set(resource, obligation);
        }
    }
}

/// A handler starts as though the protected block had made every release it
/// makes: a `close()` written after a call that may throw is not a leak on the
/// handler's path. Errs toward accepting; `try (…)` is the form that closes on
/// the throw path too.
impl HandlerLattice for Path {
    const HANDLER_ENTRY: HandlerEntry = HandlerEntry::AfterEveryRelease;

    fn merge(states: Vec<Self>) -> Option<Self> {
        states.into_iter().reduce(|joined, path| joined.join(&path))
    }
}

/// Names the resource an expression reads, through casts and through the
/// temporaries the compiler binds a returned value to.
#[derive(Clone, Copy)]
pub(super) struct Resolver<'a> {
    /// The resources the function owes.
    pub(super) owed: &'a HashMap<Resource, Tracked>,
    /// Compiler temporaries bound to a read of an owed resource.
    pub(super) aliases: &'a HashMap<LocalId, Resource>,
}

impl Resolver<'_> {
    /// The owed resource `expr` is a bare read of, if any.
    pub(super) fn resource_read_by(&self, expr: &HirExpr) -> Option<Resource> {
        let read = Resource::read_by(expr)?;
        let resource = match read {
            Resource::Local(local) => self.aliases.get(&local).copied().unwrap_or(read),
            Resource::Param(_) => read,
        };
        self.owed.contains_key(&resource).then_some(resource)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: Resource = Resource::Local(LocalId::new(0));
    const SECOND: Resource = Resource::Local(LocalId::new(1));

    fn with_released(resource: Resource) -> Path {
        let mut path = Path::entry();
        path.release(resource);
        path
    }

    #[test]
    fn test_obligation_join_keeps_held_when_either_side_holds() {
        use Obligation::{Held, Released};
        assert_eq!(Released.join(&Released), Released);
        assert_eq!(Held.join(&Released), Held);
        assert_eq!(Released.join(&Held), Held);
        assert_eq!(Held.join(&Held), Held);
    }

    #[test]
    fn test_path_released_on_one_side_only_is_held_after_the_join() {
        let joined = with_released(FIRST).join(&Path::entry());
        assert!(joined.holds(FIRST));
    }

    #[test]
    fn test_path_released_on_both_sides_is_released_after_the_join() {
        let joined = with_released(FIRST).join(&with_released(FIRST));
        assert!(!joined.holds(FIRST));
    }

    /// A branch that cannot reach the join leaves the other side's verdict
    /// alone: the identity of the merge, not a state that holds everything.
    #[test]
    fn test_path_unreached_side_is_the_identity_of_the_join() {
        let released = with_released(FIRST);
        assert_eq!(released.join(&Path::unreached()), released);
        assert_eq!(Path::unreached().join(&released), released);
    }

    #[test]
    fn test_path_diverge_owes_nothing() {
        let mut path = Path::entry();
        assert!(path.holds(SECOND));
        path.diverge();
        assert!(!path.holds(SECOND));
        assert_eq!(path, Path::unreached());
    }

    #[test]
    fn test_path_declare_after_release_owes_again() {
        let mut path = with_released(FIRST);
        path.declare(FIRST);
        assert!(path.holds(FIRST));
    }
}
