//! Which body a type runs for one method of a trait it implements.
//!
//! A type body may name the trait a method serves (`fn Shape::v(self)`), so two
//! traits that each declare `v` get one body each. The member is then keyed by
//! its whole spelling, `Shape::v`, and the slot `v` of `Shape` is answered by
//! that member before any plain `v`. Every reader that fills a trait slot —
//! conformance, the dispatch rows, the value-type bodies, the box shims — asks
//! here, so a call through the trait and the check that accepted the type
//! agree on the body.
//!
//! The trait is matched by its last path segment: `geo::Shape::v` and
//! `Shape::v` both serve a trait named `Shape`.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;

use crate::program::{HirProgram, HirTypeDef};

/// The separator of a path, between a trait and the member it names.
const PATH_SEP: &str = "::";

impl HirProgram {
    /// The body `type_id` runs for method `method` of `trait_id`: the member
    /// [`Self::trait_slot_member`] finds, else a grafted trait default.
    pub fn trait_slot_body(
        &self,
        type_id: TypeId,
        trait_id: TypeId,
        method: &str,
    ) -> Option<FunctionId> {
        self.trait_slot_member(type_id, trait_id, method)
            .or_else(|| self.trait_default_impl_for(type_id, method))
    }

    /// The member `type_id` declares for method `method` of `trait_id`: one
    /// that names the trait (`fn Shape::v`), then a plain `v`, each searched up
    /// a class's base chain. A trait default is not a member.
    pub fn trait_slot_member(
        &self,
        type_id: TypeId,
        trait_id: TypeId,
        method: &str,
    ) -> Option<FunctionId> {
        self.base_chain(type_id)
            .find_map(|owner| {
                self.own_methods(owner).iter().copied().find(|&fid| {
                    self.trait_named_member(owner, fid)
                        .is_some_and(|(path, member)| {
                            member == method && self.path_names_trait(path, trait_id)
                        })
                })
            })
            .or_else(|| self.resolve_class_method_fid(type_id, method))
            .or_else(|| self.resolve_value_method_fid(type_id, method))
    }

    /// The members of `type_id` that name a trait before `method`
    /// (`Shape::v`, `Score::v` for `v`), up a class's base chain, each with
    /// the key it is registered under.
    pub fn trait_qualified_members(&self, type_id: TypeId, method: &str) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for owner in self.base_chain(type_id) {
            for &fid in self.own_methods(owner) {
                let Some((path, member)) = self.trait_named_member(owner, fid) else {
                    continue;
                };
                let key = format!("{path}{PATH_SEP}{member}");
                if member == method && !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }

    /// The methods a type declares itself, without its bases.
    fn own_methods(&self, type_id: TypeId) -> &[FunctionId] {
        match self.type_def(type_id) {
            HirTypeDef::Class { methods, .. }
            | HirTypeDef::Exception { methods, .. }
            | HirTypeDef::Struct { methods, .. }
            | HirTypeDef::Enum { methods, .. } => methods,
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => &[],
        }
    }

    /// Whether a trait path written before a member's name (`geo::Shape`)
    /// names `trait_id`: the two agree on their last segment.
    pub fn path_names_trait(&self, path: &str, trait_id: TypeId) -> bool {
        last_segment(path) == last_segment(self.type_def(trait_id).name())
    }

    /// The trait path and method name of a member of `owner` that names the
    /// trait it serves (`("geo::Shape", "v")` for `fn geo::Shape::v`), or
    /// `None` for a plain member. Read off a function named
    /// `<owner>.<path>::<method>`: a constructor or a synthesised body named
    /// otherwise (`Pair::__ctor`) is never a trait-named member.
    pub fn trait_named_member(&self, owner: TypeId, fid: FunctionId) -> Option<(&str, &str)> {
        let owner_name = self.type_def(owner).name();
        let key = self
            .function(fid)
            .name
            .strip_prefix(owner_name)?
            .strip_prefix(naming::LLVM_SEP)?;
        key.rsplit_once(PATH_SEP)
    }
}

/// The last segment of a path (`Shape` for `geo::Shape`).
fn last_segment(path: &str) -> &str {
    path.rsplit_once(PATH_SEP).map_or(path, |(_, last)| last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_last_segment_reads_the_name_after_the_module_path() {
        assert_eq!(last_segment("geo::Shape"), "Shape");
        assert_eq!(last_segment("Shape"), "Shape");
    }
}
