//! Diagnostics of the trait-to-type bindings written outside a type's header:
//! an `impl Trait for Type` block (`E0780`–`E0784`, `E0786`, `E0800`), the bare
//! call two such bindings answer (`E0785`), a method naming the trait it serves
//! (`E0801`, `E0802`) and a trait restating an inherited method (`E0803`).

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        impl_trait_not_in_this_crate(named: &str) = E0800,
        "`{named}` names no trait declared in this crate, so an `impl` block cannot give it",
        hint = "an `impl` block gives a trait of this crate to a type declared elsewhere. \
                Declare the trait here, or let the crate that declares it implement it."
    );

    def_error!(
        trait_qualified_member_serves_nothing(target: &str, path: &str, method: &str) = E0801,
        "`{target}` names `{path}::{method}`, but serves no trait `{path}` that declares `{method}`",
        hint = "a method names a trait the type implements, after `:` in its header, and a \
                method that trait declares. Add the trait to the header, or drop `{path}::`."
    );

    def_error!(
        trait_shared_method_unqualified(target: &str, method: &str, first: &str, second: &str) = E0802,
        "`{target}` answers `{method}` of both `{first}` and `{second}` with one method",
        hint = "two traits that each declare `{method}` get one body each: write \
                `fn {first}::{method}(…)` and `fn {second}::{method}(…)`."
    );

    def_error!(
        trait_redeclaration_changes_signature(trait_name: &str, method: &str, declared_by: &str) = E0803,
        "trait `{trait_name}` redeclares `{method}` of `{declared_by}` with another signature",
        hint = "a redeclaration restates the contract `{declared_by}` gives `{method}`: the same \
                receiver, parameters, return type and `!` set. Copy that signature, or drop the \
                redeclaration."
    );

    def_error!(
        impl_generic_trait_unsupported(trait_name: &str) = E0780,
        "trait `{trait_name}` declares type parameters, so an impl block cannot give it yet",
        hint = "a generic trait's contract is written over its parameters, and a generic \
                bound does not bind its arguments yet. Apply the trait at the type site, \
                or drop the type parameter."
    );

    def_error!(
        impl_method_unknown(method: &str, target: &str, trait_name: &str) = E0781,
        "`{target}` names `{method}`, which trait `{trait_name}` does not declare",
        hint = "a method of an impl block answers a method the trait declares"
    );

    def_error!(
        impl_method_missing(method: &str, target: &str, trait_name: &str) = E0782,
        "`{target}` does not answer `{method}`, a required method of `{trait_name}`",
        hint = "write `{method}` in the block, or give it a default body in the trait"
    );

    def_error!(
        impl_duplicate(target: &str, trait_name: &str) = E0783,
        "`{target}` implements `{trait_name}` more than once",
        hint = "a type is equipped once: remove the extra impl block, or the \
                `: {trait_name}` clause it duplicates"
    );

    def_error!(
        impl_target_not_concrete(target: &str) = E0784,
        "`{target}` cannot carry an impl block",
        hint = "name a primitive, string, struct or enum — a class carries its own \
                `: Trait` clause"
    );

    def_error!(
        impl_target_declared_here(target: &str, trait_name: &str) = E0784,
        "`{target}` is declared in this crate, so it names its traits in its own header",
        hint = "write `{trait_name}` in the `:` list of `{target}` and its methods in its \
                body; an `impl` block is for a type declared elsewhere"
    );

    def_error!(
        impl_method_ambiguous(target: &str, method: &str, first: &str, second: &str) = E0785,
        "`{first}` and `{second}` both give `{target}` a method `{method}`, and this call \
         names neither",
        hint = "name the trait the call means: `{first}::{method}(value)`, or call through a \
                value typed by the trait"
    );

    def_error!(
        impl_method_duplicate(method: &str, target: &str, trait_name: &str) = E0786,
        "`{target}` answers `{method}` twice in the impl block of `{trait_name}`",
        hint = "keep one method per name"
    );
}
