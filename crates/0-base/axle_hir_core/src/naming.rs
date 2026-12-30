//! Naming conventions for synthetic HIR functions and qualified names.
//!
//! These are HIR-internal identifiers — distinct from FFI mangling
//! (which lives in `axle_common::abi::stdlib_symbol`). They are used as
//! keys of sema's `hir_builder::tables::IdTable` and resolved
//! identically by the HIR codegen.
//!
//! Keeping all format strings in one place means changing the convention
//! (e.g. renaming `__ctor` to `__init`) is a one-line edit rather than
//! a cross-crate grep.
//!
//! The names are grouped by subject in siblings — `member_keys` (class members
//! and synthesised functions), `temporaries` (minted locals, fields and
//! labels), `lang_names` (surface spellings), `handles` (stdlib handle-class
//! methods), `intrinsics` (functions the compiler answers itself), `iteration`
//! (the `for … of` protocol), `visibility` (who may name a declaration) — and
//! re-exported here so callers resolve every name through this module.

mod handles;
mod intrinsics;
mod iteration;
mod lang_names;
mod member_keys;
mod temporaries;
mod visibility;

// Named one by one: the row type `COMPILER_STATICS` is built from is read
// through the table, never named by a caller.
pub use handles::{
    CLOSEABLE_RELEASE_METHOD, CLOSEABLE_TRAIT_NAME, COMPILER_STATICS, DEADLINE_FN,
    FUTURE_ALL_METHOD, HANDLE_RAW_INDEX_METHOD, HANDLE_RELEASE_METHOD, IS_ALIVE_METHOD,
    THREAD_CREATE_METHOD, THREAD_JOIN_METHOD, THREAD_RUN_METHOD, TIMEOUT_METHOD,
};
pub use intrinsics::{GET_UNCHECKED, NARROW_CHECKED, SET_UNCHECKED};
pub use iteration::{
    ELEMENT_AT_METHOD, FOR_ARRAY_LOCAL, FOR_CURSOR_LOCAL, FOR_INDEX_LOCAL, FOR_ITERATOR_LOCAL,
    FOR_RANGE_END_LOCAL, FOR_RANGE_START_LOCAL, FOR_RANGE_VALUE_LOCAL, FOR_SLOT_LOCAL,
    HAS_NEXT_METHOD, ITERABLE_TRAIT_NAME, ITERATOR_TRAIT_NAME, NEXT_METHOD, NEXT_SLOT_METHOD,
    SYNTHETIC_LOCAL_PREFIX,
};

pub use lang_names::{
    AWAIT_KEYWORD, BUILTIN_TYPE_NAMES, EXCEPTION_MESSAGE_FIELD, FUTURE_TYPE_NAME,
    HASHING_COLLECTION_NAMES, RANGE_FIELD_NAMES, RANGE_INCLUSIVE_FIELD, RANGE_TYPE_NAME,
    SELF_PARAM_NAME, SHARED_TYPE_NAME, SPAWN_KEYWORD, STDLIB_EXCEPTION_NAMES, THREAD_TYPE_NAME,
    WEAK_TYPE_NAME,
};
pub use member_keys::{
    class_teardown, crate_qualify, ctor_of, ctor_of_indexed, dtor_of, impl_method_fn, is_internal,
    is_qualified_method_key, is_synthetic_function, llvm_name, qualified_method_key, qualify,
    short_method_name, static_field_of, trait_box_class, trait_box_shim, trait_call,
    trait_call_parts, trait_destroy, value_array_copy_fn, value_copy_fn, value_transfer_fn,
    CTOR_NAME, CTOR_SUFFIX, DTOR_NAME, DTOR_SUFFIX, LLVM_SEP, QUALIFIED_SEP, TRAIT_BOX_FIELD,
};
pub use temporaries::{
    fallback_field_label, fallback_local_label, fallback_param_label, field_release_temp,
    foreign_branch_temp, is_compiler_temporary, machine_await_temp_name, machine_choice_temp_name,
    machine_clone_name, machine_deadline_field_name, machine_departure_temp_name,
    machine_frame_name, machine_loop_turned_name, machine_operand_temp_name,
    machine_pend_field_name, machine_throw_temp_name, moved_flag_temp, natural_function_name,
    outlined_tail, own_argument_temp, own_discarded_temp, own_operand_temp,
    owned_param_binding_name, return_temp_name, shared_read_temp_name, store_target_name,
    string_temp_name, synthetic_arg_name, ADDRESS_EXPRESSION_LABEL, MACHINE_FRAME_PARAM_ID,
    MACHINE_FRAME_PARAM_NAME, MACHINE_STATE_FIELD, MACHINE_STATE_FIELD_INDEX,
    OWN_ARGUMENT_TEMP_PREFIX, OWN_OPERAND_TEMP_PREFIX, OWN_TEMP_PREFIX,
};
pub use visibility::Visibility;

#[cfg(test)]
mod tests {
    use crate::ids::{LocalId, ParamId};
    use crate::positions::FieldIndex;

    use super::*;

    #[test]
    fn ctor_of_appends_suffix() {
        assert_eq!(ctor_of("Box"), "Box::__ctor");
        assert_eq!(ctor_of("MyClass"), "MyClass::__ctor");
    }

    #[test]
    fn ctor_of_indexed_keeps_the_canonical_name_only_for_the_first() {
        assert_eq!(ctor_of_indexed("Box", 0), ctor_of("Box"));
        assert_eq!(ctor_of_indexed("Box", 1), "Box$1::__ctor");
        assert!(
            is_synthetic_function(&ctor_of_indexed("Box", 1)),
            "an indexed ctor key still reads as synthetic (terminal suffix)"
        );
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
    fn crate_qualify_prefixes_with_crate() {
        assert_eq!(crate_qualify("mathx", "dot"), "mathx::dot");
        assert_eq!(crate_qualify("a", "Point"), "a::Point");
    }

    #[test]
    fn llvm_name_uses_dot_separator() {
        assert_eq!(llvm_name("Counter", "inc"), "Counter.inc");
        assert_eq!(llvm_name("Box", "__ctor"), "Box.__ctor");
    }

    #[test]
    fn is_internal_detects_double_underscore_prefix() {
        assert!(is_internal("__ctor"));
        assert!(is_internal("__axle_throw"));
        assert!(!is_internal("inc"));
        assert!(!is_internal("_single"));
    }

    #[test]
    fn is_synthetic_function_matches_terminal_ctor_dtor_suffix() {
        assert!(is_synthetic_function("Box::__ctor"));
        assert!(is_synthetic_function("mathx::Box::__dtor"));
        assert!(
            !is_synthetic_function("A::__ctor::helper"),
            "a mid-string occurrence is not a synthetic ctor key"
        );
        assert!(!is_synthetic_function("Counter::inc"));
        assert!(!is_synthetic_function("main"));
    }

    #[test]
    fn machine_frame_name_brackets_with_dollar_marker() {
        assert_eq!(machine_frame_name("fetch"), "__MachineFrame$fetch");
    }

    #[test]
    fn machine_pend_field_name_formats_index() {
        assert_eq!(machine_pend_field_name(FieldIndex::new(0)), "__pend_0");
        assert_eq!(machine_pend_field_name(FieldIndex::new(2)), "__pend_2");
    }

    #[test]
    fn machine_deadline_field_name_formats_index() {
        assert_eq!(
            machine_deadline_field_name(FieldIndex::new(3)),
            "__deadline_3"
        );
    }

    #[test]
    fn machine_operand_temp_name_formats_id() {
        assert_eq!(machine_operand_temp_name(LocalId::new(7)), "__op_7");
    }

    #[test]
    fn machine_await_temp_name_formats_id() {
        assert_eq!(machine_await_temp_name(LocalId::new(7)), "__aw_7");
    }

    #[test]
    fn machine_throw_temp_name_formats_id() {
        assert_eq!(machine_throw_temp_name(LocalId::new(7)), "__thw_7");
    }

    #[test]
    fn test_shared_read_temp_name_formats_id() {
        assert_eq!(shared_read_temp_name(LocalId::new(4)), "__shr4");
    }

    #[test]
    fn string_temp_name_formats_id() {
        assert_eq!(string_temp_name(LocalId::new(3)), "__strtmp3");
    }

    #[test]
    fn fallback_labels_format_id() {
        assert_eq!(fallback_local_label(LocalId::new(4)), "local#4");
        assert_eq!(fallback_param_label(ParamId::new(9)), "param#9");
        assert_eq!(fallback_field_label(FieldIndex::new(2)), "field#2");
    }

    #[test]
    fn owned_param_binding_name_prefixes_the_parameter() {
        assert_eq!(owned_param_binding_name("xs"), "__owned_xs");
    }

    #[test]
    fn return_temp_name_formats_id() {
        assert_eq!(return_temp_name(LocalId::new(3)), "__ret3");
    }

    #[test]
    fn moved_flag_temp_names_the_local_and_cannot_be_spelled_in_source() {
        let name = moved_flag_temp(crate::ids::LocalId::new(4));
        assert_eq!(name, "__moved$4");
        assert!(is_compiler_temporary(&name));
    }

    #[test]
    fn synthetic_arg_name_formats_index() {
        assert_eq!(synthetic_arg_name(0), "arg0");
        assert_eq!(synthetic_arg_name(5), "arg5");
    }
}
