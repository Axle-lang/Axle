//! The arguments of `super(…)`, which a derived constructor hands to the one of its
//! base.
//!
//! They are the arguments of a `new`: what the base constructor parks is the object's,
//! what it only reads stays the caller's, and a counted handle it parks is counted
//! twice, by the field and by the value just made. The call is a statement and yields
//! nothing, so the walk of expressions never meets it.
//!
//! Entry: a `super(…)` statement. Exit: the declarations to place ahead of it.

use axle_hir::stmt::{HirStmt, HirSuperCall};

use super::held_handles::HolderDuringUse;
use super::operand::{Operand, ReleasedBy};
use super::Binder;

impl Binder<'_> {
    /// Lift the owed arguments of `call`, in argument order.
    pub(super) fn bind_super_args(&mut self, call: &mut HirSuperCall) -> Vec<HirStmt> {
        let receivers = self.receivers_in_constructor(call.base_ctor, &call.args);
        let reach = &self.known.reach;
        let holders =
            HolderDuringUse::of_call(reach.construction_releases_a_holder(call.base_ctor));
        let operands = call
            .args
            .iter_mut()
            .zip(receivers)
            .map(|(expr, receiver)| Operand {
                expr,
                handed_to: Some(receiver),
                released_by: ReleasedBy::Caller,
            })
            .collect();
        self.lift_in_order(operands, holders)
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming;

    use crate::tests;

    const BASES: &str =
        "class Tag { pub n : i32; Tag(n : i32) { self.n = n; } drop() { self.n = 0; } }
class Holder { pub held : Shared<Tag>; Holder(own held : Shared<Tag>) { self.held = held; } }
class Keeper { pub tag : Tag; Keeper(own tag : Tag) { self.tag = tag; } }
class Reader { pub n : i32; Reader(tag : Tag) { self.n = tag.n; } }
";

    /// How many arguments the constructor of `Derived`, a class of `source`, names.
    fn named_arguments(source: &str) -> usize {
        let program = tests::analyze_code_uninlined(&format!("{BASES}{source}"));
        let constructor = program
            .functions
            .iter()
            .find(|f| f.name == "Derived::__ctor")
            .expect("the fixture declares Derived");
        constructor
            .locals
            .iter()
            .filter(|local| local.name.starts_with(naming::OWN_ARGUMENT_TEMP_PREFIX))
            .count()
    }

    /// The field raises a count of its own beside the one the value was made with.
    #[test]
    fn test_super_fresh_handle_the_base_parks_is_named() {
        let named = named_arguments(
            "class Derived extends Holder { Derived() { super(share new Tag(1)); } }",
        );
        assert_eq!(named, 1);
    }

    #[test]
    fn test_super_object_the_base_only_reads_is_named() {
        let named =
            named_arguments("class Derived extends Reader { Derived() { super(new Tag(1)); } }");
        assert_eq!(named, 1);
    }

    /// Named, the object would be released by the name and by the field.
    #[test]
    fn test_super_object_the_base_parks_is_not_named() {
        let named =
            named_arguments("class Derived extends Keeper { Derived() { super(new Tag(1)); } }");
        assert_eq!(named, 0);
    }

    /// A parameter already has a name.
    #[test]
    fn test_super_handle_already_named_is_left_alone() {
        let named = named_arguments(
            "class Derived extends Holder { Derived(own held : Shared<Tag>) { super(held); } }",
        );
        assert_eq!(named, 0);
    }

    /// A name the derived constructor made is already released by the name.
    #[test]
    fn test_super_object_taken_from_a_name_is_not_named() {
        let named = named_arguments(
            "class Derived extends Reader { Derived() { let t = new Tag(1); super(t); } }",
        );
        assert_eq!(named, 0);
        let twin =
            named_arguments("class Derived extends Reader { Derived() { super(new Tag(1)); } }");
        assert_eq!(twin, 1);
    }

    /// A base that parks what it is handed keeps an object made from the parameter too.
    #[test]
    fn test_super_object_made_from_a_parameter_the_base_parks_is_not_named() {
        let named = named_arguments(
            "class Derived extends Keeper { Derived(n : i32) { super(new Tag(n)); } }",
        );
        assert_eq!(named, 0);
        let twin = named_arguments(
            "class Derived extends Reader { Derived(n : i32) { super(new Tag(n)); } }",
        );
        assert_eq!(twin, 1);
    }
}
