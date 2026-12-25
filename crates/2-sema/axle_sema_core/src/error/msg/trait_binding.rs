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
        hint = "Declare the trait in this crate, or ask the crate that declares it to \
                implement it for this type."
    );

    def_error!(
        trait_qualified_member_serves_nothing(target: &str, path: &str, method: &str) = E0801,
        "`{target}` writes `fn {path}::{method}`, but has no trait `{path}` that declares `{method}`",
        hint = "Add `{path}` to the trait list in the header of `{target}`, or drop the \
                `{path}::` prefix."
    );

    def_error!(
        trait_shared_method_unqualified(target: &str, method: &str, first: &str, second: &str) = E0802,
        "`{first}` and `{second}` both declare `{method}`, and `{target}` writes it only once",
        hint = "Write one method for each trait, as `fn {first}::{method}(…)` and \
                `fn {second}::{method}(…)`."
    );

    def_error!(
        trait_redeclaration_changes_signature(trait_name: &str, method: &str, declared_by: &str) = E0803,
        "Trait `{trait_name}` redeclares `{method}` of `{declared_by}` with another signature",
        hint = "Copy the signature `{declared_by}` gives `{method}`, with the same receiver, \
                parameters, return type and `!` set, or remove the redeclaration."
    );

    def_error!(
        impl_generic_trait_unsupported(trait_name: &str) = E0780,
        "Trait `{trait_name}` declares type parameters, so an impl block cannot give it yet",
        hint = "Apply `{trait_name}` in the header of the type instead, or remove its type \
                parameters."
    );

    def_error!(
        impl_method_unknown(method: &str, target: &str, trait_name: &str) = E0781,
        "`{target}` writes `{method}`, which trait `{trait_name}` does not declare",
        hint = "Rename the method to one that `{trait_name}` declares, or remove it from the block."
    );

    def_error!(
        impl_method_missing(method: &str, target: &str, trait_name: &str) = E0782,
        "`{target}` does not write `{method}`, a method trait `{trait_name}` requires",
        hint = "Write `{method}` in the block, or give it a default body in `{trait_name}`."
    );

    def_error!(
        impl_duplicate(target: &str, trait_name: &str) = E0783,
        "`{target}` declares `{trait_name}` more than once",
        hint = "Remove the extra impl block, or the `: {trait_name}` clause that repeats it."
    );

    def_error!(
        impl_target_not_concrete(target: &str) = E0784,
        "`{target}` cannot carry an impl block",
        hint = "Put the impl block on a primitive, `string`, struct or enum. A class \
                declares its traits with a `: Trait` clause in its header."
    );

    def_error!(
        impl_target_declared_here(target: &str, trait_name: &str) = E0784,
        "`{target}` is declared in this crate, so it names its traits in its own header",
        hint = "Write `{trait_name}` in the `:` list of `{target}`, and its methods in its \
                body. An impl block is for a type declared in another crate."
    );

    def_error!(
        impl_method_ambiguous(target: &str, method: &str, first: &str, second: &str) = E0785,
        "`{first}` and `{second}` both give `{target}` a method `{method}`, and this call \
         names neither",
        hint = "Name the trait the call means, as `{first}::{method}(value)`, or call the \
                method through a value typed by that trait."
    );

    def_error!(
        impl_method_duplicate(method: &str, target: &str, trait_name: &str) = E0786,
        "`{target}` writes `{method}` twice in the impl block of `{trait_name}`",
        hint = "Keep one `{method}` in the block, and remove the other."
    );
}
