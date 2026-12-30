//! Whether a callee **releases** what it was given: the question a second name
//! of the argument asks, since a gift ends the name that was written and only
//! the callee says whether the object outlives the call.
//!
//! Entry: a call target or a constructor site. Exit: `true` when the object is
//! gone once the call returns.
//!
//! # Which way it errs
//!
//! Towards **not released**: a callee this program cannot name, a machine whose
//! frame holds its arguments and a result that could carry the argument back all
//! answer `false`, which costs a diagnostic and never refuses a valid program.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirCallTarget;

use super::{ConstructorArgument, OwnershipFacts};
use crate::ownership::param::keep::Keep;

impl OwnershipFacts {
    /// Whether argument `i` of a call to `target`, whose value is typed
    /// `result`, is released before the call returns.
    ///
    /// A trait slot answers for every body it can run: one that keeps the object
    /// is enough for it to live on.
    pub fn releases_arg(&self, target: &HirCallTarget, i: usize, result: &HirType) -> bool {
        let bodies = match self.slot_bodies(target) {
            Some(bodies) => bodies,
            None => self.resolve(target).into_iter().collect(),
        };
        !bodies.is_empty()
            && !self.is_open_trait_slot(target)
            && self.result_cannot_name_an_argument(target, result)
            && bodies.into_iter().all(|body| self.body_releases(body, i))
    }

    /// Whether `body` was given parameter `i` and puts it nowhere that outlives
    /// the call.
    fn body_releases(&self, body: FunctionId, i: usize) -> bool {
        let target = HirCallTarget::Function(body);
        let holders = self.holders_of(&target, i);
        self.declares_own(&target, i)
            && self.body_keep(body, i) == Some(Keep::Nothing)
            && !holders.coroutine_frame
            && !holders.container
    }
}

impl ConstructorArgument<'_> {
    /// The constructor was given the value and does not put it in the object it
    /// builds, nor anywhere else: it is released before `new` returns.
    pub fn released_by_constructor(self) -> bool {
        self.declared_own && self.body_keep == Some(Keep::Nothing)
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirProgram;

    use super::*;
    use crate::test_support::analyze_code;

    const GIFTS: &str = "class Box { pub v : i32; Box(v : i32) { self.v = v; } }
class Holder { pub b : Box; Holder(own b : Box) { self.b = b; } }
enum Slot { Empty, Full(Box) }
class Case { pub slot : Slot; Case() { self.slot = Slot::Empty; }
    pub fn fill(mut self, own b : Box) : void { self.slot = Slot::Full(b); }
    pub fn pass(mut self, own b : Box) : void { self.fill(own b); } }
fn read(b : Box) : i32 { return b.v; }
fn eat(own b : Box) : i32 { return b.v; }
fn relay(own b : Box) : i32 { return eat(own b); }
fn back(own b : Box) : Box { return b; }
fn count(own b : Box) : i32 { let s = share b; return s.v; }
fn park(mut h : Holder, own b : Box) : void { h.b = b; }
fn main() : i32 { return 0; }
";

    fn named(program: &HirProgram, name: &str) -> HirCallTarget {
        let index = program
            .functions
            .iter()
            .position(|f| f.name == name)
            .unwrap_or_else(|| panic!("the fixture declares no `{name}`"));
        HirCallTarget::Function(FunctionId::new(index as u32))
    }

    #[test]
    fn test_releases_arg_only_a_callee_that_was_given_it_and_keeps_nothing() {
        let program = analyze_code(GIFTS).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let releases = |name: &str, i: usize, result: &HirType| {
            facts.releases_arg(&named(&program, name), i, result)
        };

        assert!(releases("eat", 0, &HirType::I32));
        assert!(releases("relay", 0, &HirType::I32));
        assert!(releases("count", 0, &HirType::I32), "`share` empties it");
        assert!(!releases("read", 0, &HirType::I32), "only lent");
        assert!(!releases("park", 1, &HirType::Unit), "kept in a field");
    }

    /// The payload of an enum is no store the scan names, so the parameter is
    /// not proven dead, in the method that wraps it and in the one that relays.
    #[test]
    fn test_releases_arg_a_value_put_inside_another_is_not_known_dead() {
        let program = analyze_code(GIFTS).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        for method in ["fill", "pass"] {
            let index = program
                .functions
                .iter()
                .position(|f| f.name.ends_with(method))
                .expect("the fixture declares it");
            let target = HirCallTarget::Function(FunctionId::new(index as u32));
            assert!(facts.declares_own(&target, 1), "{method}");
            assert!(!facts.releases_arg(&target, 1, &HirType::Unit), "{method}");
        }
    }

    #[test]
    fn test_releases_arg_a_result_that_may_be_the_argument_keeps_it() {
        let program = analyze_code(GIFTS).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let back = named(&program, "back");
        let result = program
            .functions
            .iter()
            .find(|f| f.name == "back")
            .map(|f| f.return_type.clone())
            .expect("the fixture declares `back`");
        assert!(!facts.releases_arg(&back, 0, &result));
    }

    #[test]
    fn test_releases_arg_an_unresolved_callee_is_not_known_to() {
        let program = analyze_code(GIFTS).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let unknown = HirCallTarget::Function(FunctionId::new(u32::MAX));
        assert!(!facts.releases_arg(&unknown, 0, &HirType::I32));
    }
}
