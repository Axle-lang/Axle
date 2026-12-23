//! The class-identity questions an exception question is answered with.
//!
//! Two halves, and both key on [`TypeId`] rather than on a simple class name:
//! [`HirProgram::thrown_chain`] says *what* a thrown type is — its ancestry, most-derived
//! first — and [`ThrownChain::is_covered`] says *what covers it*, walking that chain
//! against a function's own `!` set and the `catch` frames active at a site.
//! Keying on the id keeps a verdict aligned with codegen's id-based `catch`
//! dispatch, so two exception classes sharing a simple name across crates
//! cannot cover one another.
//!
//! Both readers live outside this crate and must not drift apart: the
//! checker that charges an escaping exception (**E0005**) and the
//! call-fact builder that records whether a site's exceptions are caught
//! where the call is written read the same two queries from here.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::tables::primitive_methods;
use axle_hir_core::ty::HirType;

use crate::program::{HirProgram, HirTypeDef};

/// The ancestry of a thrown exception type, most-derived first.
///
/// `ids` has every level and drives catch / `throws` coverage (aligned with
/// codegen's id-based dispatch, so a simple class name two crates share cannot
/// spuriously cover a throw). `names` has the named levels only: the
/// diagnostic display name, and the term a trait-conformance throws check
/// compares against a contract. It is shorter than `ids` when a level has no
/// resolvable name; only the ids are keyed on.
#[derive(Debug, Default)]
pub struct ThrownChain {
    /// Every ancestor [`TypeId`], the thrown class first.
    pub ids: Vec<TypeId>,
    /// The class names of the named levels, most-derived first.
    pub names: Vec<String>,
}

impl ThrownChain {
    /// `true` iff any id of the chain (the thrown class plus every ancestor)
    /// appears in the function's own `throws` set or in any active `catch`
    /// frame. Polymorphic upward: catching the parent covers every descendant,
    /// catching the child does NOT cover the parent. Keyed on the id, so a
    /// same-named class from another crate cannot spuriously cover the throw.
    pub fn is_covered(&self, own: &HashSet<TypeId>, catch_stack: &[HashSet<TypeId>]) -> bool {
        self.ids
            .iter()
            .any(|id| own.contains(id) || catch_stack.iter().any(|frame| frame.contains(id)))
    }
}

impl HirProgram {
    /// Walk the `thrown` exception's class `base` chain once, collecting the id
    /// and the name projections together, so a deep hierarchy
    /// (`FileNotFoundException -> IOException -> Exception`) is traversed once.
    ///
    /// Rides [`HirProgram::base_chain`], which carries the depth bound every
    /// inheritance query shares, so a malformed cyclic HIR cannot spin here.
    pub fn thrown_chain(&self, thrown: &HirType) -> ThrownChain {
        let Some(root) = thrown.peel_class_id() else {
            return ThrownChain::default();
        };
        let ids: Vec<TypeId> = self.base_chain(root).collect();
        let names = ids.iter().filter_map(|&id| self.class_name(id)).collect();
        ThrownChain { ids, names }
    }

    /// `true` when every exception `declared` names is caught by `catch_stack`.
    ///
    /// The question a **call site** asks: the callee can raise what its `!` set
    /// says, and everything it says is handled right here. An empty `declared`
    /// answers `false` — a call that names nothing to catch is never covered,
    /// which is the direction that keeps a site whose callee raises through a
    /// path no declaration describes (a dynamic verb, an opaque target) from
    /// reading as handled.
    pub fn caught_here(&self, declared: &[HirType], catch_stack: &[HashSet<TypeId>]) -> bool {
        let own: HashSet<TypeId> = HashSet::new();
        !declared.is_empty()
            && declared.iter().all(|thrown| {
                let chain = self.thrown_chain(thrown);
                !chain.ids.is_empty() && chain.is_covered(&own, catch_stack)
            })
    }

    /// The class name that appears in throws / catches for the exception type
    /// `ty`. Peels the `HeapOwned` / `HeapShared` / `Borrow` / `Nullable` /
    /// `ArenaRef` wrappers sema adds around the underlying `User(TypeId)`, so a
    /// `throws SomeException?` clause matches a `catch e : SomeException`.
    pub fn exception_name(&self, ty: &HirType) -> Option<String> {
        ty.peel_class_id().and_then(|id| self.class_name(id))
    }

    /// The class name [`TypeId`] declares, when it declares one.
    pub fn class_name(&self, id: TypeId) -> Option<String> {
        if (id.0 as usize) >= self.types.len() {
            return None;
        }
        match self.type_def(id) {
            HirTypeDef::Class { name, .. }
            | HirTypeDef::Exception { name, .. }
            | HirTypeDef::Struct { name, .. }
            | HirTypeDef::Trait { name, .. }
            | HirTypeDef::Enum { name, .. }
            | HirTypeDef::Alias { name, .. } => Some(name.clone()),
        }
    }
}

/// The name to show for a resolved callee.
///
/// A primitive method resolves to the `__`-prefixed free function it lowers
/// to, and reporting that name tells the author about a symbol they are
/// forbidden to type (E0002 reserves the prefix) instead of about the call
/// they wrote. The table that minted the symbol is asked for the spelling. A
/// machine clone answers for the function it was cut from.
pub fn user_facing_callee(resolved: &str) -> &str {
    let natural = naming::natural_function_name(resolved);
    primitive_methods::method_name_for_symbol(natural).unwrap_or(natural)
}
