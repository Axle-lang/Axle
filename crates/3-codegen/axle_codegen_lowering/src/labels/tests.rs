//! Exact spelling of the indexed label factories and the cross-family uniqueness guards.

use axle_common::abi::llvm_md;
use axle_hir_core::ids::{FunctionId, LocalId, ParamId, StringId};
use axle_hir_core::verdict::LentArguments;

use axle_codegen_llvm_kernel::types::FloatBits;

use super::*;

// ── Indexed factories — exact text ──────────────────────────────────

#[test]
fn test_ll_closure_env_gep_formats_index() {
    assert_eq!(ll_closure_env_gep(3), "closure.env.gep.3");
}

#[test]
fn test_ll_closure_env_load_formats_index() {
    assert_eq!(ll_closure_env_load(3), "closure.env.load.3");
}

/// `ll_closure_env_gep` and `ll_closure_env_load` are easy to
/// transpose at a call site (both take one `u32` index) — locking
/// their text apart catches a swap immediately instead of silently
/// naming a load like a GEP in the dumped IR.
#[test]
fn test_ll_closure_env_gep_and_load_are_distinct() {
    assert_ne!(ll_closure_env_gep(0), ll_closure_env_load(0));
}

#[test]
fn test_ll_try_handler_formats_index() {
    assert_eq!(ll_try_handler(1), "try.handler.1");
}

#[test]
fn test_ll_try_dispatch_next_formats_index() {
    assert_eq!(ll_try_dispatch_next(1), "try.dispatch.next.1");
}

#[test]
fn test_ll_try_dispatch_cmp_sub_formats_both_indices() {
    assert_eq!(ll_try_dispatch_cmp_sub(1, 2), "try.dispatch.cmp.1.2");
}

#[test]
fn test_ll_try_dispatch_or_formats_both_indices() {
    assert_eq!(ll_try_dispatch_or(0, 3), "try.dispatch.or.0.3");
}

#[test]
fn test_ll_match_arm_formats_index() {
    assert_eq!(ll_match_arm(4), "match.arm4");
}

#[test]
fn test_ll_match_next_formats_index() {
    assert_eq!(ll_match_next(4), "match.next4");
}

#[test]
fn test_ll_match_guard_formats_index() {
    assert_eq!(ll_match_guard(4), "match.guard4");
}

#[test]
fn test_ll_match_or_test_formats_index() {
    assert_eq!(ll_match_or_test(1), "match.or.test1");
}

/// The or-pattern's per-branch test blocks and the arm blocks must not share a
/// name for the same index: an or-pattern inside arm 1 would otherwise name one
/// block twice and LLVM would rename the second.
#[test]
fn test_ll_match_or_test_does_not_collide_with_an_arm_block() {
    assert_ne!(ll_match_or_test(1), ll_match_arm(1));
}

/// `ll_match_arm` / `ll_match_next` / `ll_match_guard` share the
/// index `4` here — pairwise distinctness catches a copy-pasted
/// factory body that forgot to change its literal prefix.
#[test]
fn test_ll_match_arm_next_guard_are_pairwise_distinct() {
    let arm = ll_match_arm(4);
    let next = ll_match_next(4);
    let guard = ll_match_guard(4);
    assert_ne!(arm, next);
    assert_ne!(arm, guard);
    assert_ne!(next, guard);
}

#[test]
fn test_ll_load_local_formats_id() {
    assert_eq!(ll_load_local(LocalId::new(7)), "load.local.7");
}

#[test]
fn test_ll_load_param_formats_id() {
    assert_eq!(ll_load_param(ParamId::new(7)), "load.param.7");
}

/// A local and a param sharing the same numeric id must not produce
/// the same label — `TypeId`/`LocalId`-style id confusion
/// would otherwise alias a param load's SSA name onto a local's.
#[test]
fn test_ll_load_local_and_load_param_do_not_collide() {
    assert_ne!(
        ll_load_local(LocalId::new(7)),
        ll_load_param(ParamId::new(7))
    );
}

#[test]
fn test_ll_tuple_field_formats_index() {
    assert_eq!(ll_tuple_field(2), "t.2");
}

#[test]
fn test_ll_array_elem_formats_index() {
    assert_eq!(ll_array_elem(2), "a.2");
}

#[test]
fn test_ll_field_gep_formats_index() {
    assert_eq!(ll_field_gep(5), "f.5");
}

#[test]
fn test_ll_struct_init_gep_formats_index() {
    assert_eq!(ll_struct_init_gep(5), "init.5");
}

/// A struct-init GEP and a field-read GEP sharing the same physical
/// index must not collide — the write path (`init.N`) and the read
/// path (`f.N`) are separate GEP-cache cohorts.
#[test]
fn test_ll_field_gep_and_struct_init_gep_do_not_collide() {
    assert_ne!(ll_field_gep(5), ll_struct_init_gep(5));
}

#[test]
fn test_ll_string_global_formats_id() {
    assert_eq!(ll_string_global(StringId::new(9)), ".str.9");
}

#[test]
fn test_ll_const_array_global_formats_id() {
    assert_eq!(ll_const_array_global(3), ".arr.const.3");
}

/// The two module-scope constant-holding global families are numbered by
/// counters of their own, so a string and an array literal emitted at the
/// same ordinal must still name two distinct symbols — the prefixes are
/// what keep them apart.
#[test]
fn test_ll_string_global_and_ll_const_array_global_do_not_collide() {
    assert_ne!(ll_string_global(StringId::new(3)), ll_const_array_global(3));
}

#[test]
fn test_ll_frame_drops_formats_id() {
    assert_eq!(
        ll_frame_drops(FunctionId::new(3), LentArguments::CallerKeeps),
        "axle.frame.drops.3"
    );
    assert_ne!(
        ll_frame_drops(FunctionId::new(3), LentArguments::CallerKeeps),
        ll_frame_drops(FunctionId::new(3), LentArguments::FrameTakesOver)
    );
}

#[test]
fn test_ll_user_struct_name_wraps_name() {
    assert_eq!(ll_user_struct_name("Point"), "T.Point");
}

#[test]
fn test_ll_tbaa_struct_node_names_the_type() {
    assert_eq!(
        ll_tbaa_struct_node("Point"),
        format!("{}.Point", llvm_md::TBAA_STRUCT_PREFIX)
    );
}

/// The label must depend on the type's identity and nothing else.
/// Keyed on a `TypeId` it did not: ids are minted per compilation, so
/// after the stdlib's per-module blobs are merged one label named two
/// different types, and LLVM — which unifies TBAA nodes by name —
/// declared two unrelated field accesses to be the same type.
#[test]
fn test_two_types_never_share_a_tbaa_label() {
    assert_ne!(ll_tbaa_struct_node("Point"), ll_tbaa_struct_node("Line"));
}

// ── Integer-intrinsic stems — exact text + pairwise distinctness ──
//
// `cttz`/`ctlz` and `fshl`/`fshr` are one-letter-apart stems; a
// copy-paste of one const into the other is exactly the silent bug this
// pins (both compile, both run, one rotates/counts the wrong direction).

/// Each stem is the intrinsic's name **without** a width: the suffix is
/// the kernel's to append, and a stem carrying one here would be mangled
/// twice.
#[test]
fn test_int_intrinsic_stems_carry_no_width() {
    for stem in [
        LL_INTR_CTTZ,
        LL_INTR_CTLZ,
        LL_INTR_CTPOP,
        LL_INTR_ABS,
        LL_INTR_BITREVERSE,
        LL_INTR_BSWAP,
        LL_INTR_FSHL,
        LL_INTR_FSHR,
    ] {
        assert!(stem.starts_with("llvm."), "{stem} must be an llvm.* stem");
        assert!(
            !stem.contains(".i"),
            "{stem} already carries a width suffix"
        );
    }
}

/// The composed symbol, through the door the lowerings take.
#[test]
fn test_int_intrinsic_stems_compose_to_the_llvm_symbol() {
    use axle_codegen_llvm_kernel::module::int_intrinsic_symbol;

    assert_eq!(
        int_intrinsic_symbol(LL_INTR_CTTZ, 32),
        "llvm.cttz.i32",
        "count-trailing-zeros at 32 bits"
    );
    assert_eq!(int_intrinsic_symbol(LL_INTR_CTLZ, 32), "llvm.ctlz.i32");
    assert_eq!(int_intrinsic_symbol(LL_INTR_CTPOP, 32), "llvm.ctpop.i32");
    assert_eq!(int_intrinsic_symbol(LL_INTR_ABS, 32), "llvm.abs.i32");
    assert_eq!(
        int_intrinsic_symbol(LL_INTR_BITREVERSE, 64),
        "llvm.bitreverse.i64"
    );
    assert_eq!(int_intrinsic_symbol(LL_INTR_BSWAP, 64), "llvm.bswap.i64");
    assert_eq!(int_intrinsic_symbol(LL_INTR_FSHL, 64), "llvm.fshl.i64");
    assert_eq!(int_intrinsic_symbol(LL_INTR_FSHR, 64), "llvm.fshr.i64");
}

/// No two stems collide — the near-twins included, since a collision
/// would make one builtin lower as another with nothing red.
#[test]
fn test_int_intrinsic_stems_are_pairwise_distinct() {
    let stems = [
        LL_INTR_CTTZ,
        LL_INTR_CTLZ,
        LL_INTR_CTPOP,
        LL_INTR_ABS,
        LL_INTR_BITREVERSE,
        LL_INTR_BSWAP,
        LL_INTR_FSHL,
        LL_INTR_FSHR,
    ];
    for (i, a) in stems.iter().enumerate() {
        for b in stems.iter().skip(i + 1) {
            assert_ne!(a, b, "two stems collided on {a}");
        }
    }
}

#[test]
fn test_ll_float_unary_intrinsic_formats_op() {
    assert_eq!(
        ll_float_unary_intrinsic("sqrt", FloatBits::B64),
        "llvm.sqrt.f64"
    );
    assert_eq!(
        ll_float_unary_intrinsic("fabs", FloatBits::B64),
        "llvm.fabs.f64"
    );
    assert_eq!(
        ll_float_unary_intrinsic("floor", FloatBits::B32),
        "llvm.floor.f32"
    );
}

#[test]
fn test_ll_fptosi_sat_intrinsic_formats_both_widths_in_order() {
    assert_eq!(ll_fptosi_sat_intrinsic(32, 64), "llvm.fptosi.sat.i32.f64");
    // The two widths are positional: swapped, they name another intrinsic
    // (an `i64` result from an `f32` operand), so the order is part of the
    // symbol.
    assert_ne!(
        ll_fptosi_sat_intrinsic(32, 64),
        ll_fptosi_sat_intrinsic(64, 32)
    );
}

#[test]
fn test_ll_reduce_or_i1_intrinsic_formats_lanes() {
    assert_eq!(ll_reduce_or_i1_intrinsic(4), "llvm.vector.reduce.or.v4i1");
}

#[test]
fn test_ll_reduce_smax_and_umax_are_distinct() {
    assert_ne!(
        ll_reduce_smax_intrinsic(4, "i32"),
        ll_reduce_umax_intrinsic(4, "i32")
    );
}

#[test]
fn test_ll_reduce_smin_and_smax_are_distinct() {
    assert_ne!(
        ll_reduce_smin_intrinsic(4, "i32"),
        ll_reduce_smax_intrinsic(4, "i32")
    );
}

#[test]
fn test_ll_reduce_iadd_intrinsic_formats_lanes_and_scalar() {
    assert_eq!(
        ll_reduce_iadd_intrinsic(4, "i32"),
        "llvm.vector.reduce.add.v4i32"
    );
}

#[test]
fn test_ll_field_lvalue_gep_formats_index() {
    assert_eq!(ll_field_lvalue_gep(6), "lv.f.6");
}

/// The lvalue-write GEP factory and the read-path GEP factory must
/// stay distinct for the same index — matched read+write field
/// accesses (`obj.x = obj.x + 1`) rely on this to not misfile a
/// write's cache entry under the read's key.
#[test]
fn test_ll_field_lvalue_gep_and_ll_field_gep_do_not_collide() {
    assert_ne!(ll_field_lvalue_gep(6), ll_field_gep(6));
}

#[test]
fn test_ll_spawn_arg_ptr_formats_index() {
    assert_eq!(ll_spawn_arg_ptr(0), "spawn_arg_0_ptr");
}

#[test]
fn test_ll_thunk_arg_ptr_formats_index() {
    assert_eq!(ll_thunk_arg_ptr(0), "thunk_arg_0_ptr");
}

#[test]
fn test_ll_thunk_arg_formats_index() {
    assert_eq!(ll_thunk_arg(0), "thunk_arg_0");
}

/// `ll_thunk_arg_ptr` and `ll_thunk_arg` share the "thunk_arg_N"
/// prefix; the `_ptr` suffix must survive so the two never alias.
#[test]
fn test_ll_thunk_arg_ptr_and_ll_thunk_arg_do_not_collide() {
    assert_ne!(ll_thunk_arg_ptr(0), ll_thunk_arg(0));
}

/// A discarded result is not a launched argument: its spill slot must not
/// borrow the shape `ll_thunk_arg` numbers, or a dump of the thunk reads
/// the result as an argument.
#[test]
fn test_ll_thunk_result_slot_is_not_an_argument_slot() {
    for index in 0..4 {
        assert_ne!(LL_THUNK_RESULT_SLOT, ll_thunk_arg(index));
    }
}

#[test]
fn test_ll_text_section_formats_name() {
    assert_eq!(ll_text_section("axle_main"), ".text.axle_main");
}

/// The join collector's header GEP and its length load are two instructions:
/// one name for both makes LLVM rename the load, and an IR-shape guard
/// asserting on the dump then reads a GEP where it meant a load.
#[test]
fn test_ll_join_len_gep_and_load_are_distinct() {
    assert_eq!(LL_JOIN_LEN_GEP, "join.len.gep");
    assert_eq!(LL_JOIN_LEN_LOAD, "join.len.load");
    assert_ne!(LL_JOIN_LEN_GEP, LL_JOIN_LEN_LOAD);
}
