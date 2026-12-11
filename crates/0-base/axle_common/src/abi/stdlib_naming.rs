//! Stdlib handle-class naming conventions — the ABI contract
//! between the `axle_stdlib` build script (which emits factory
//! functions) and the sema synthesiser (`stdlib_class::synthesize`)
//! + the codegen allocator (`heap::stdlib_handle_new`).
//!
//! Suffix appended to the camelCase class name to form the
//! factory function name exposed by the compiled stdlib.
//! Example: `AtomicI32` → `atomicI32New`.

/// Prefix marking a name the standard library keeps to itself.
///
/// A user identifier may not start with it, so a symbol carrying it is
/// unreachable from user code by construction — which is what lets the
/// primitive-method and builtin-property tables name a stdlib helper without
/// that helper also becoming a bare callable a program could collide with.
///
/// Declared here, in the lowest layer, because both the symbol tables in this
/// module tree and the member keys of `axle_hir_core::naming` enforce it.
pub const INTERNAL_PREFIX: &str = "__";

pub const FACTORY_SUFFIX: &str = "New";

/// Key used to index the ctor entry inside
/// `ctx.naming.method_tables[class_id]`. Stays distinct from
/// `axle_hir_core::naming::CTOR_NAME` (`"__ctor"`) because stdlib
/// handle classes have no mangled `__ctor` — only a native
/// `_new` symbol on the FFI side.
pub const CTOR_METHOD_KEY: &str = "new";

/// Suffix appended to the class name to build the mangled FFI
/// ctor symbol. Example: `__axle_stdlib_io_File_new`.
pub const CTOR_METHOD_SUFFIX: &str = "_new";

/// Build the factory function name for a stdlib handle class.
///
/// Lowercases the first character, preserves the rest, then
/// appends [`FACTORY_SUFFIX`].
///
/// ```
/// use axle_common::abi::stdlib_naming::factory_name_for;
/// assert_eq!(factory_name_for("AtomicI32"), "atomicI32New");
/// assert_eq!(factory_name_for("File"), "fileNew");
/// ```
pub fn factory_name_for(class_name: &str) -> String {
    let mut chars = class_name.chars();
    let first = match chars.next() {
        Some(c) => c,
        None => return FACTORY_SUFFIX.to_string(),
    };
    let first_lower: String = first.to_lowercase().collect();
    let rest: String = chars.collect();
    format!("{}{}{}", first_lower, rest, FACTORY_SUFFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_lowercases_first_char() {
        assert_eq!(factory_name_for("AtomicI32"), "atomicI32New");
        assert_eq!(factory_name_for("File"), "fileNew");
        assert_eq!(factory_name_for("UnboundedChannel"), "unboundedChannelNew");
    }

    #[test]
    fn factory_handles_already_lowercase() {
        assert_eq!(factory_name_for("file"), "fileNew");
    }

    #[test]
    fn factory_handles_single_char() {
        assert_eq!(factory_name_for("A"), "aNew");
    }

    #[test]
    fn factory_handles_empty() {
        assert_eq!(factory_name_for(""), FACTORY_SUFFIX);
    }
}
