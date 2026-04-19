//! Naming conventions for synthetic HIR functions and qualified names.
//!
//! These are HIR-internal identifiers — distinct from FFI mangling
//! (which lives in `axle_common::abi::stdlib_symbol`). They are used as
//! `HashMap` keys in `hir_builder::functions_by_name` and resolved
//! identically by the HIR codegen.
//!
//! Keeping all format strings in one place means changing the convention
//! (e.g. renaming `__ctor` to `__init`) is a one-line edit rather than
//! a cross-crate grep.

/// Separator between a class name and a member name in a qualified key.
pub const QUALIFIED_SEP: &str = "::";

/// Suffix appended to the class name to form the constructor's HIR key.
pub const CTOR_SUFFIX: &str = "::__ctor";
/// Bare constructor name used as method-table key (without class qualifier).
pub const CTOR_NAME: &str = "__ctor";

/// Suffix appended to the class name to form the destructor's HIR key.
pub const DTOR_SUFFIX: &str = "::__dtor";
/// Bare destructor name used as method-table key (without class qualifier).
pub const DTOR_NAME: &str = "__dtor";

/// Return the HIR function key for the constructor of `class`.
///
/// Example: `ctor_of("Box")` → `"Box::__ctor"`.
pub fn ctor_of(class: &str) -> String {
    format!("{}{}", class, CTOR_SUFFIX)
}

/// Return the HIR function key for the destructor of `class`.
///
/// Example: `dtor_of("Box")` → `"Box::__dtor"`.
pub fn dtor_of(class: &str) -> String {
    format!("{}{}", class, DTOR_SUFFIX)
}

/// Return the qualified key for a class member (method or field).
///
/// Example: `qualify("Counter", "inc")` → `"Counter::inc"`.
pub fn qualify(class: &str, member: &str) -> String {
    format!("{}{}{}", class, QUALIFIED_SEP, member)
}

/// Split a qualified name into `(class, member)` at the first `::`.
///
/// Returns `None` if the string contains no `::`.
pub fn strip_qualifier(qualified: &str) -> Option<(&str, &str)> {
    qualified.split_once(QUALIFIED_SEP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctor_of_appends_suffix() {
        assert_eq!(ctor_of("Box"), "Box::__ctor");
        assert_eq!(ctor_of("MyClass"), "MyClass::__ctor");
    }

    #[test]
    fn dtor_of_appends_suffix() {
        assert_eq!(dtor_of("Box"), "Box::__dtor");
    }

    #[test]
    fn qualify_joins_with_sep() {
        assert_eq!(qualify("Counter", "inc"), "Counter::inc");
    }

    #[test]
    fn strip_qualifier_splits_correctly() {
        assert_eq!(strip_qualifier("Counter::inc"), Some(("Counter", "inc")));
        assert_eq!(strip_qualifier("Box::__ctor"), Some(("Box", "__ctor")));
        assert_eq!(strip_qualifier("noqual"), None);
    }
}
