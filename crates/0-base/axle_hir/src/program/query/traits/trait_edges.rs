//! The trait edges a class writes — the arguments each edge carries and the
//! closure of arguments a class serves a trait with.
//!
//! Read by the conformance check and the vtable build; the closure follows the
//! `extends` edges that [`crate::program::query::trait_queries`] walks for reachability.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use crate::program::{HirProgram, HirTypeDef, TraitEdgeArgs};

impl HirProgram {
    /// The type arguments `class_id` (or the nearest base in its chain that
    /// lists `trait_id`) wrote for that trait — `[i32]` for
    /// `class Counter : Iterator<i32>`. `Some(&[])` for a bare `: Iterator`
    /// edge, `None` when no class in the chain lists the trait.
    ///
    /// Walks the chain because conformance asks about a subclass for the
    /// contracts a base declared: the arguments belong to the class that wrote
    /// the edge, not to the one being checked. The rows are few and read only
    /// by the conformance check, so the lookup is a scan.
    pub fn edge_args_of(&self, class_id: TypeId, trait_id: TypeId) -> Option<&[HirType]> {
        self.edge_of(class_id, trait_id)
            .map(|edge| edge.args.as_slice())
    }

    /// `true` when a value of `class` can stand behind a slot typed as
    /// `trait_id` applied to `args` — its own clause bound the same arguments,
    /// or it is a coercion box (which writes no clause and proves the contract
    /// by its dispatch row). A struct or enum has no clause to compare.
    ///
    /// Errs **permissive**: a value type, or an id that names nothing, answers
    /// `true`, because the rule rejects a clause binding other arguments and
    /// such a type binds none. A class that lists the trait with different
    /// arguments, or none, answers `false`.
    pub fn serves_trait_application(
        &self,
        class: TypeId,
        trait_id: TypeId,
        args: &[HirType],
    ) -> bool {
        if self
            .trait_box_rows
            .iter()
            .any(|row| row.box_class == class && row.trait_id == trait_id)
        {
            return true;
        }
        match self.types.get(class.0 as usize).map(|(_, def)| def) {
            Some(HirTypeDef::Class { .. } | HirTypeDef::Exception { .. }) => {
                self.edge_args_of(class, trait_id) == Some(args)
            }
            Some(
                HirTypeDef::Struct { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. },
            )
            | None => true,
        }
    }

    /// The arguments `class_id` binds `trait_id`'s parameters to, whether the
    /// class lists the trait itself ([`Self::edge_args_of`]) or reaches it
    /// through a trait it lists: `class Counter : Iterable<i32>` over
    /// `trait Iterable<T> : Iterator<T>` binds `Iterator`'s parameter to `i32`.
    ///
    /// Each supertrait edge states its arguments in the subtrait's own scope,
    /// so they are bound to the arguments the subtrait was reached with before
    /// the walk goes on. `None` when no clause on the chain reaches the trait;
    /// a clause that lists a generic trait bare leaves the parameters unbound
    /// in the answer, which the conformance check reads as undecided.
    pub fn closure_args_of(&self, class_id: TypeId, trait_id: TypeId) -> Option<Vec<HirType>> {
        if let Some(args) = self.edge_args_of(class_id, trait_id) {
            return Some(args.to_vec());
        }
        let chain: Vec<TypeId> = self.base_chain(class_id).collect();
        let mut visited: Vec<TypeId> = Vec::new();
        self.trait_edge_args
            .iter()
            .filter(|edge| chain.contains(&edge.class))
            .find_map(|edge| self.args_down_to(edge.trait_id, &edge.args, trait_id, &mut visited))
    }

    /// The arguments `target` receives when `from` is applied to `from_args`
    /// and its supertrait edges are followed. `visited` keeps a diamond or a
    /// cyclic `extends` from being walked twice.
    fn args_down_to(
        &self,
        from: TypeId,
        from_args: &[HirType],
        target: TypeId,
        visited: &mut Vec<TypeId>,
    ) -> Option<Vec<HirType>> {
        if from == target {
            return Some(from_args.to_vec());
        }
        if visited.contains(&from) {
            return None;
        }
        visited.push(from);
        self.trait_edge_args
            .iter()
            .filter(|edge| edge.class == from)
            .find_map(|edge| {
                let bound: Vec<HirType> = edge
                    .args
                    .iter()
                    .map(|arg| arg.with_type_params_bound(from_args))
                    .collect();
                self.args_down_to(edge.trait_id, &bound, target, visited)
            })
    }

    /// The edge by which `class_id` (or the nearest base in its chain that
    /// lists `trait_id`) lists the trait — the row [`Self::edge_args_of`] reads
    /// the arguments from. Its [`TraitEdgeArgs::class`] is the class that wrote
    /// the clause, which is not `class_id` for an inherited edge.
    pub fn edge_of(&self, class_id: TypeId, trait_id: TypeId) -> Option<&TraitEdgeArgs> {
        self.base_chain(class_id).find_map(|cls| {
            self.trait_edge_args
                .iter()
                .find(|edge| edge.class == cls && edge.trait_id == trait_id)
        })
    }
}
