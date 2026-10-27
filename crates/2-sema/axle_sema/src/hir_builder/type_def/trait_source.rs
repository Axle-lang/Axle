//! Which trait declarations a unit can graft default bodies from.
//!
//! A unit sees the traits it declares, by the name it writes, and the traits of
//! a crate it depends on, by the id its `use` bound to a local name. Both feed
//! the one closure walk in [`super::supertypes`], so pass 1 (which methods get a
//! graft) and pass 3 (which body fills it) read the same answer for every kind
//! of implementer.
//!
//! Entry: the unit's own trait map and the lowering context, whose export table
//! holds the dependency traits. Exit: [`VisibleTrait`]s that own what they point
//! at, so a caller keeps lowering through `&mut LowerCtx` while it reads them.

use std::collections::HashMap;
use std::sync::Arc;

use axle_ast::declaration::{TraitDecl, TraitMethod};
use axle_hir::TypeId;

use super::as_named;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::exports::TraitSource;

/// One defaulted method a reservation decided to graft, with the trait that
/// supplies it when its id is known at reservation. The id is what lets a call
/// lowered before the implementer — a forward class — read the contract
/// instead of the reserved function's placeholder.
pub(in crate::hir_builder) struct DefaultGraft {
    /// The contract method to graft.
    pub method: String,
    /// The trait that supplies its default, when its id was known.
    pub trait_id: Option<TypeId>,
}

/// A trait reached from an implementer's supertype list.
pub(super) enum VisibleTrait<'a> {
    /// Declared in the unit being lowered.
    Local(&'a TraitDecl),
    /// Declared by a crate this one depends on.
    Dependency {
        /// The trait's id, which names its resolved contract in the program.
        id: TypeId,
        decl: Arc<TraitDecl>,
    },
}

impl VisibleTrait<'_> {
    /// The declaration, whichever crate it lives in.
    pub(super) fn decl(&self) -> &TraitDecl {
        match self {
            Self::Local(decl) => decl,
            Self::Dependency { decl, .. } => decl,
        }
    }

    /// The method `name` when this trait supplies a default body for it.
    pub(super) fn defaulted_method(&self, name: &str) -> Option<&TraitMethod> {
        self.decl()
            .methods
            .iter()
            .find(|m| m.name == name && m.default_body.is_some())
    }
}

/// A trait in the supertype walk: a local one is identified by its declared
/// name, a dependency one by id, because its supertrait names mean something
/// only in the crate that wrote them.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum TraitNode {
    Local(String),
    Dependency(TypeId),
}

/// The traits visible from one unit: its own map plus what the lowering context
/// knows of the workspace.
pub(in crate::hir_builder) struct TraitScope<'a, 'c> {
    /// The unit's own trait declarations by name.
    pub local: &'c HashMap<&'a str, &'a TraitDecl>,
    pub ctx: &'c LowerCtx,
}

impl<'a> TraitScope<'a, '_> {
    /// The trait a name written in this unit denotes, when it is one a graft can
    /// read: a local declaration, or a dependency trait the unit imported.
    pub(super) fn node_named(&self, name: &str) -> Option<TraitNode> {
        if self.local.contains_key(name) {
            return Some(TraitNode::Local(name.to_string()));
        }
        let id = self.ctx.naming.ids.lookup_type(name)?;
        self.ctx.trait_source(id)?;
        Some(TraitNode::Dependency(id))
    }

    /// The supertraits of `node`, in declaration order, that a graft can read.
    pub(super) fn supertraits_of(&self, node: &TraitNode) -> Vec<TraitNode> {
        match node {
            TraitNode::Local(name) => self
                .local
                .get(name.as_str())
                .map(|decl| {
                    decl.supertraits
                        .iter()
                        .filter_map(as_named)
                        .filter_map(|n| self.node_named(n))
                        .collect()
                })
                .unwrap_or_default(),
            TraitNode::Dependency(id) => self
                .ctx
                .trait_source(*id)
                .map(|source| {
                    source
                        .supertraits
                        .iter()
                        .filter(|id| self.ctx.trait_source(**id).is_some())
                        .map(|id| TraitNode::Dependency(*id))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The declaration behind a node reached by the walk.
    pub(super) fn visible(&self, node: &TraitNode) -> Option<VisibleTrait<'a>> {
        match node {
            TraitNode::Local(name) => self
                .local
                .get(name.as_str())
                .copied()
                .map(VisibleTrait::Local),
            TraitNode::Dependency(id) => {
                self.ctx
                    .trait_source(*id)
                    .map(|source| VisibleTrait::Dependency {
                        id: *id,
                        decl: Arc::clone(&source.decl),
                    })
            }
        }
    }
}

/// Keep trait `id`'s declaration for the crates that depend on this one. Runs
/// while this crate's names are still bound, because the supertrait names it
/// resolves mean nothing once the namespace is cleared.
pub(in crate::hir_builder) fn record_trait_source(
    ctx: &mut LowerCtx,
    decl: &TraitDecl,
    id: TypeId,
) {
    let supertraits: Vec<TypeId> = decl
        .supertraits
        .iter()
        .filter_map(as_named)
        .filter_map(|name| ctx.naming.ids.lookup_type(name))
        .collect();
    // The declaration is copied once so it outlives the crate's AST, which a
    // dependent crate's lowering no longer holds.
    let source = TraitSource {
        decl: Arc::new(decl.clone()),
        supertraits,
    };
    ctx.crate_ctx.exports.record_trait_source(id, source);
}
