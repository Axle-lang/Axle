//! Internal invariant violations — the messages a compiler fault carries.
//!
//! Every message in this folder describes something the *compiler* got wrong,
//! never something the user wrote: a fact sema stamped that codegen read
//! differently, a table index outside the table, a kernel contract the lowerer
//! broke. They surface as [`crate::error::CodegenError::Internal`], or — for
//! the handful naming a construct the back end does not lower yet — as
//! [`crate::error::CodegenError::Unsupported`].
//!
//! Split by the *subsystem whose contract broke*, because that is what a reader
//! holding one of these messages wants next:
//!
//! * [`hir_contract`]  — a HIR node shape sema had to have refused.
//! * [`memory`]        — allocation tiers, buffer storage, the places that
//!                       address it.
//! * [`types`]         — field layout, runtime type tags, stdlib handle
//!                       classes.
//! * [`control_flow`]  — `if` / loops / `match` / compound assignment.
//! * [`concurrency`]   — closures, coroutines, spawn / await / join, unwind.
//! * [`lowering_sites`] — the operand sites a `downcast` refusal names.
//!
//! Shapes a sema *gate* should have rejected — where the diagnostic exists
//! upstream and a program merely slipped past it — live in the sibling
//! [`crate::error::msg::gate_violations`] instead. The two read alike at a call
//! site and differ in what the fix is: a gate violation is a missing check, an
//! invariant break is two passes that stopped agreeing.

mod concurrency;
mod control_flow;
mod hir_contract;
mod lowering_sites;
mod memory;
mod types;

pub use concurrency::*;
pub use control_flow::*;
pub use hir_contract::*;
pub use lowering_sites::*;
pub use memory::*;
pub use types::*;

#[cfg(test)]
mod tests {
    use axle_hir::TypeId;

    use super::*;

    /// The receiver refusal names the shape it was handed, so a report says
    /// which type the read or the write path could not address.
    #[test]
    fn test_index_receiver_not_indexable_embeds_the_type() {
        assert_eq!(
            index_receiver_not_indexable("I32"),
            "Index receiver is not a pointer or array: \"I32\""
        );
    }

    #[test]
    fn test_stdlib_handle_not_class_embeds_id() {
        assert_eq!(
            stdlib_handle_not_class(TypeId::new(3)),
            "stdlib handle TypeId(3) is not a class"
        );
    }

    #[test]
    fn test_stdlib_class_no_new_ctor_embeds_class_name() {
        assert_eq!(
            stdlib_class_no_new_ctor("FileHandle"),
            "stdlib class `FileHandle` has no `_new` ctor registered on its method list"
        );
    }

    #[test]
    fn test_call_target_not_implemented_embeds_debug_discriminant() {
        assert_eq!(
            call_target_not_implemented("Lambda"),
            "hir_codegen: call target not yet implemented: \"Lambda\""
        );
    }

    #[test]
    fn test_string_id_out_of_range_embeds_id() {
        assert_eq!(string_id_out_of_range(42), "string id 42 out of range");
    }

    #[test]
    fn test_interior_nul_in_string_embeds_err() {
        assert_eq!(
            interior_nul_in_string("nul byte found in provided data"),
            "interior NUL in string literal: nul byte found in provided data"
        );
    }

    /// [`int_literal_non_integer_type`] / [`float_literal_non_float_type`]
    /// are structurally identical factories one letter apart
    /// (`int`/`float`, `integer`/`float`) — the textbook copy-paste
    /// hazard. Lock both texts and their distinctness.
    #[test]
    fn test_int_and_float_literal_type_messages_are_distinct() {
        let int_msg = int_literal_non_integer_type("String");
        let float_msg = float_literal_non_float_type("String");
        assert_ne!(int_msg, float_msg);
        assert_eq!(int_msg, "IntLiteral with non-integer HirType: \"String\"");
        assert_eq!(float_msg, "FloatLiteral with non-float HirType: \"String\"");
    }

    #[test]
    fn test_expected_pointer_at_orders_site_then_type() {
        assert_eq!(
            expected_pointer_at("refcount_dec", "i64"),
            "refcount_dec: expected a pointer SSA value, got i64 \
         — sema invariant violated"
        );
    }

    /// Two different call sites feeding `expected_pointer_at` must
    /// produce two different messages — the `site` argument is the
    /// entire point of the generic factory (so a bug report can tell
    /// `"free"` apart from `"refcount_dec"`).
    #[test]
    fn test_expected_pointer_at_distinguishes_call_sites() {
        assert_ne!(
            expected_pointer_at("free", "i64"),
            expected_pointer_at("refcount_dec", "i64")
        );
    }

    #[test]
    fn test_stack_dtor_no_destructor_embeds_class_id() {
        let msg = stack_dtor_no_destructor(TypeId::new(11));
        assert!(msg.contains("TypeId(11)"));
        assert!(msg.starts_with("StackDtor reached codegen for class TypeId(11)"));
    }

    #[test]
    fn test_spawn_widen_value_unmatched_embeds_the_result_type() {
        let msg = spawn_widen_value_unmatched("Future");
        assert!(msg.contains("\"Future\""));
    }

    #[test]
    fn test_is_check_receiver_not_class_embeds_debug_type() {
        assert_eq!(
            is_check_receiver_not_class("F64"),
            "is-check receiver isn't a class type: \"F64\""
        );
    }

    #[test]
    fn test_direct_local_no_initialiser_embeds_name() {
        assert_eq!(
            direct_local_no_initialiser("counter"),
            "Direct local `counter` must have an initialiser — sema invariant violated"
        );
    }

    #[test]
    fn test_vec_non_scalar_elem_embeds_debug_elem() {
        let msg = vec_non_scalar_elem("String");
        assert!(msg.starts_with("HirType::Vec elem must be a numeric scalar"));
        assert!(msg.contains("\"String\""));
    }

    /// [`scope_stack_underflow`] must render both the stack and the closing
    /// context it is handed — the two facts that make an underflow locatable.
    #[test]
    fn test_scope_stack_underflow_names_stack_and_context() {
        let m = scope_stack_underflow("loop_stack", "loop body");
        assert!(m.contains("loop_stack"), "got: {m}");
        assert!(m.contains("loop body"), "got: {m}");
    }

    #[test]
    fn test_ir_shape_violation_embeds_what_and_fixed_suffix() {
        assert_eq!(
            ir_shape_violation("diamond branch missing exit block"),
            "IR-assembly invariant violated: diamond branch missing exit block — sema↔codegen contract breach"
        );
    }

    /// A representative sample of the `pub const` invariant strings must
    /// stay pairwise distinct — two constants colliding on the exact
    /// same wording would make an `Internal` error's message ambiguous
    /// about which invariant actually broke.
    #[test]
    fn test_representative_const_invariants_are_pairwise_distinct() {
        let consts = [
            HIR_ERROR_REACHED_CODEGEN,
            HIR_STMT_ERROR_REACHED_CODEGEN,
            HIR_TYPE_ERROR_REACHED_CODEGEN,
            MATCH_TYPE_REACHED_CODEGEN,
            BREAK_OUTSIDE_LOOP,
            CONTINUE_OUTSIDE_LOOP,
            MALLOC_RETURNED_NO_VALUE,
            FPTOSI_SAT_NO_VALUE,
        ];
        for i in 0..consts.len() {
            for j in (i + 1)..consts.len() {
                assert_ne!(consts[i], consts[j], "constants at {i} and {j} collided");
            }
        }
    }
}
