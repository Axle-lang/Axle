//! Keys of class members and free functions in the HIR tables: the `Class::member`
//! resolution key, the `Class.member` LLVM and export key, the synthesised
//! constructor, destructor, trait-box and impl-block names, and the predicates
//! that recognise them.
//!
//! These are HIR-internal identifiers, distinct from the FFI mangling in
//! `axle_common::abi::stdlib_symbol`. A `$` in a produced key cannot appear in a
//! source identifier, so no key collides with user code.

use axle_common::abi::stdlib_naming::INTERNAL_PREFIX;

use super::SYNTHETIC_LOCAL_PREFIX;

/// Separator between a class name and a member name in a qualified key.
pub const QUALIFIED_SEP: &str = "::";

/// Return the crate-qualified HIR resolution key for a top-level item.
///
/// This is a HIR-internal *resolution key* (note the `::` separator),
/// distinct from the FFI symbol mangling in
/// `axle_common::abi::crate_symbol`. Used so two crates can each register
/// a bare `add` without overwriting one another.
///
/// Example: `crate_qualify("mathx", "dot")` → `"mathx::dot"`.
pub fn crate_qualify(krate: &str, item: &str) -> String {
    format!("{}{}{}", krate, QUALIFIED_SEP, item)
}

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

/// Return the HIR function key for the `index`-th constructor of `class`, in
/// declaration order.
///
/// Index 0 keeps the canonical [`ctor_of`] spelling, so every name-based lookup
/// written before constructors could overload still resolves a class's
/// constructor. A later one carries the index, and the key keeps the terminal
/// `::__ctor` suffix so [`is_synthetic_function`] and the LSP still recognise
/// it. `$` cannot appear in a source identifier, so the key never collides with
/// a real function.
///
/// Example: `ctor_of_indexed("Box", 1)` → `"Box$1::__ctor"`.
pub fn ctor_of_indexed(class: &str, index: usize) -> String {
    if index == 0 {
        ctor_of(class)
    } else {
        format!("{class}${index}{CTOR_SUFFIX}")
    }
}

/// Strip the class qualifier from a method's HIR name, yielding the bare
/// member name. Handles both conventions: `"HashMap.put"` → `"put"`
/// (instance/static method, `.` separator) and `"HashMap::__ctor"` →
/// `"__ctor"` (ctor / dtor, `::` separator). A bare name is returned
/// unchanged.
///
/// The SSOT both the stdlib build (slot-name table) and user-side synthesis
/// (method-slot remap) key on, so a generic class's internal `self.method(…)`
/// calls resolve to the same slot on both sides.
pub fn short_method_name(full: &str) -> &str {
    if let Some((_, m)) = full.rsplit_once('.') {
        m
    } else if let Some((_, m)) = full.rsplit_once("::") {
        m
    } else {
        full
    }
}

/// Return the HIR function key for the destructor of `class`.
///
/// Example: `dtor_of("Box")` → `"Box::__dtor"`.
pub fn dtor_of(class: &str) -> String {
    format!("{}{}", class, DTOR_SUFFIX)
}

/// Name of the function that tears down an object whose owner is typed by a base
/// class, whatever subclass the object is. `$` keeps it out of the source's names.
///
/// Example: `class_teardown("Animal")` → `"__class_teardown$Animal"`.
pub fn class_teardown(class: &str) -> String {
    format!("{INTERNAL_PREFIX}class_teardown${class}")
}

/// Name of the function that releases a value typed by a trait. `$` cannot appear
/// in a user identifier, so the name cannot collide with a source function.
///
/// Example: `trait_destroy("Widget")` → `"__trait_destroy$Widget"`.
pub fn trait_destroy(trait_name: &str) -> String {
    format!("{}trait_destroy${}", INTERNAL_PREFIX, trait_name)
}

/// Name of the one function that dispatches a trait method for every call site.
///
/// Example: `trait_call("Widget", "measure")` →
/// `"__trait_call$Widget$measure"`.
pub fn trait_call(trait_name: &str, method: &str) -> String {
    format!("{}trait_call${}${}", INTERNAL_PREFIX, trait_name, method)
}

/// The `(trait, method)` a [`trait_call`] name encodes, so a diagnostic about
/// the shared dispatcher names the call as the source wrote it.
pub fn trait_call_parts(symbol: &str) -> Option<(&str, &str)> {
    let rest = symbol
        .strip_prefix(INTERNAL_PREFIX)?
        .strip_prefix("trait_call$")?;
    rest.split_once('$')
}

/// Return the qualified key for a class member (method or field).
///
/// Example: `qualify("Counter", "inc")` → `"Counter::inc"`.
pub fn qualify(class: &str, member: &str) -> String {
    format!("{}{}{}", class, QUALIFIED_SEP, member)
}

/// The global key a `static` class field is registered under: `Class::FIELD`.
///
/// `::` rather than the method separator, because that is the spelling the
/// surface uses to read one (`Config::MAX`), and it is what `ctor_of` /
/// `dtor_of` already use for a member addressed through the class rather than
/// through an instance.
///
/// It cannot collide with a user global either: `::` is not a character an
/// identifier may contain, so no top-level declaration can claim this key.
pub fn static_field_of(class: &str, field: &str) -> String {
    format!("{class}::{field}")
}

/// Return the HIR function key for an impl-block arm. The method name makes
/// the two lowering halves meet; the block index keeps two blocks that equip
/// the same method on different types distinct. `$` cannot appear in a user
/// identifier, so the key never collides with a real function.
///
/// Example: `impl_method_fn("Hashable", "hashCode", 0)` → `"Hashable$impl$hashCode$0"`.
pub fn impl_method_fn(trait_name: &str, method: &str, block_idx: usize) -> String {
    format!("{}$impl${}${}", trait_name, method, block_idx)
}

/// The single field name of a primitive→trait coercion box. The
/// box wraps one primitive value behind the class `__type_id` header.
pub const TRAIT_BOX_FIELD: &str = "value";

/// Name of the synthesised box class wrapping `prim` so it satisfies
/// `trait_name`'s trait-typed slots. The `$` cannot appear in a user
/// identifier, so the name never collides with a real type.
///
/// Example: `trait_box_class("Doubler", "i32")` → `"__box$Doubler$i32"`.
pub fn trait_box_class(trait_name: &str, prim: &str) -> String {
    format!("{}box${}${}", INTERNAL_PREFIX, trait_name, prim)
}

/// Name of the unbox shim that dispatches `method` for a coercion box: it
/// loads the boxed primitive and tail-calls the trait's impl-block body.
///
/// Example: `trait_box_shim("__box$Doubler$i32", "double")`
/// → `"__box$Doubler$i32$unbox$double"`.
pub fn trait_box_shim(box_name: &str, method: &str) -> String {
    format!("{}$unbox${}", box_name, method)
}

/// Name of the function `copy` calls for a value of struct `type_name`. `slot`
/// is the function's own index in the program, which keeps two crates that each
/// declare a struct of one name apart.
///
/// Example: `value_copy_fn("Buf", 41)` → `"__copy$Buf$41"`.
pub fn value_copy_fn(type_name: &str, slot: usize) -> String {
    format!("{}copy${}${}", INTERNAL_PREFIX, type_name, slot)
}

/// Name of the function that duplicates an array whose elements are of type
/// `type_name`, each needing a copy of its own; `slot` as in [`value_copy_fn`].
///
/// Example: `value_array_copy_fn("Buf", 43)` → `"__copy_each$Buf$43"`.
pub fn value_array_copy_fn(type_name: &str, slot: usize) -> String {
    format!("{}copy_each${}${}", INTERNAL_PREFIX, type_name, slot)
}

/// Name of the function `own` calls for a value of struct `type_name`; `slot`
/// as in [`value_copy_fn`].
///
/// Example: `value_transfer_fn("Buf", 42)` → `"__own$Buf$42"`.
pub fn value_transfer_fn(type_name: &str, slot: usize) -> String {
    format!("{}own${}${}", INTERNAL_PREFIX, type_name, slot)
}

/// Separator used in LLVM symbol names for class methods (`"Class.method"`).
pub const LLVM_SEP: &str = ".";

/// Return the LLVM symbol name for a class method.
///
/// Uses `.` as separator (distinct from the HIR key which uses `::`).
///
/// Example: `llvm_name("Counter", "inc")` → `"Counter.inc"`.
pub fn llvm_name(class: &str, member: &str) -> String {
    format!("{}{}{}", class, LLVM_SEP, member)
}

/// Return the qualified-method export key for a stdlib class member.
///
/// Stdlib functions export their class methods as `"Class.method"`
/// (the `.` [`LLVM_SEP`] separator) — the key `axle_stdlib/build.rs`
/// emits and `stdlib_class` synthesis looks up in `StdlibMetadata`.
/// The SSOT for that convention, distinct from the HIR resolution key
/// (`Class::method`, `::` separator via [`qualify`]).
///
/// Example: `qualified_method_key("HashMap", "put")` → `"HashMap.put"`.
pub fn qualified_method_key(class: &str, method: &str) -> String {
    format!("{}{}{}", class, LLVM_SEP, method)
}

/// Return `true` if `name` is a qualified-method export key
/// (`"Class.method"`) rather than a bare free-function name. The
/// class-synthesis path owns these; free-function synthesis skips them.
pub fn is_qualified_method_key(name: &str) -> bool {
    name.contains(LLVM_SEP)
}

/// Return `true` if `name` is an internal/synthetic name: it starts with `__`,
/// or with the [`SYNTHETIC_LOCAL_PREFIX`] of a local the compiler writes into a
/// loop's own AST.
pub fn is_internal(name: &str) -> bool {
    name.starts_with(INTERNAL_PREFIX) || name.starts_with(SYNTHETIC_LOCAL_PREFIX)
}

/// Return `true` if `name` is a compiler-synthesised ctor or dtor
/// (e.g. `"Box::__ctor"`, `"MyClass::__dtor"`). The LSP uses this to
/// hide them from completion / outline / rename lists.
///
/// The synthetic keys are always *suffixed* with `::__ctor` / `::__dtor`
/// (the only producer is `ctor_of` / `dtor_of`), so this tests a
/// terminal suffix rather than a substring — a name where `::__ctor`
/// appears mid-string is not synthetic.
pub fn is_synthetic_function(name: &str) -> bool {
    name.ends_with(CTOR_SUFFIX) || name.ends_with(DTOR_SUFFIX)
}
