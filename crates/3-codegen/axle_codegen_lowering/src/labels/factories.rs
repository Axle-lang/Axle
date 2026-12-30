//! Indexed label factories: one spelling convention per numbered name.

use std::fmt::Display;

use axle_common::abi::llvm_md;
use axle_hir_core::ids::{FunctionId, LocalId, ParamId, StringId};
use axle_hir_core::verdict::LentArguments;

// ── Indexed label factories ──────────────────────────────────────────────────
// Indexed label format strings centralised here so the spelling
// convention ("match.arm0", "match.guard1", …) is enforced in one place.

pub fn ll_match_arm(i: usize) -> String {
    format!("match.arm{}", i)
}

pub fn ll_match_next(i: usize) -> String {
    format!("match.next{}", i)
}

pub fn ll_match_guard(i: usize) -> String {
    format!("match.guard{}", i)
}

/// The block the or-pattern's branch `i` tests in. The index is the branch's,
/// so the links of one pattern name distinct blocks.
pub fn ll_match_or_test(i: usize) -> String {
    format!("match.or.test{}", i)
}

pub fn ll_load_local(id: LocalId) -> String {
    format!("load.local.{}", id)
}

pub fn ll_load_param(id: ParamId) -> String {
    format!("load.param.{}", id)
}

pub fn ll_tuple_field(i: usize) -> String {
    format!("t.{}", i)
}

pub fn ll_array_elem(i: usize) -> String {
    format!("a.{}", i)
}

/// Per-slot label for the `i`-th part stored into the variadic string-concat
/// parts array (`axle_string_concat_n`).
pub fn ll_str_concat_part(i: usize) -> String {
    format!("str.concat.part.{}", i)
}

pub fn ll_field_gep(i: impl Display) -> String {
    format!("f.{}", i)
}

pub fn ll_struct_init_gep(i: u32) -> String {
    format!("init.{}", i)
}

pub fn ll_string_global(id: StringId) -> String {
    format!(".str.{}", id)
}

/// Internal read-only global holding one all-constant array literal's
/// contents — the source a `T[]`-targeted `[a, b, c]` is filled from, numbered
/// by its site's ordinal in the module.
///
/// Numbered rather than derived from the contents: the global is defined
/// `private unnamed_addr constant`, so two runs of equal bytes are folded by
/// the linker regardless of the symbol they were emitted under.
pub fn ll_const_array_global(id: u32) -> String {
    format!(".arr.const.{}", id)
}

/// Internal global holding a coroutine frame's teardown descriptor — one
/// `{offset, kind, dtor}` entry per owned field, which the runtime releases on
/// every frame teardown. Keyed by the resume function id and by who releases
/// the borrowed arguments, the two facts its entries depend on.
pub fn ll_frame_drops(resume: FunctionId, lent: LentArguments) -> String {
    match lent {
        LentArguments::CallerKeeps => format!("axle.frame.drops.{resume}"),
        LentArguments::FrameTakesOver => format!("axle.frame.drops.{resume}.taken_over"),
    }
}

/// LLVM struct name for a user-defined type: `T.{name}`. Sema
/// already de-duplicated the user-provided name, so this is just
/// the canonical wrapper.
pub fn ll_user_struct_name(name: &str) -> String {
    format!("T.{}", name)
}

/// Node-label string for a user type's struct-path TBAA descriptor,
/// `axle_struct.{name}` (prefix from `axle_common::abi::llvm_md`).
///
/// Keyed on the type's **declared name**, and it takes a `&str` so that
/// it cannot be keyed on anything else. A `TypeId` is minted in
/// registration order *within one compilation*, and this label outlives
/// that: the stdlib compiles each module separately and the blobs are
/// merged, at which point LLVM unifies TBAA type nodes **by name**. Keyed
/// on the id, `axle_struct.7` named one class in one module and a
/// different class in another; the merged module then declared two
/// unrelated accesses to be the same type, and every optimisation above
/// `-O1` believed it. What that produced was a field read answering with
/// another object's bytes — no diagnostic, no failed verification.
///
/// Identity, not structural equality, is what LLVM's struct-path TBAA
/// relies on to disjoin one type's fields from another's; a name is the
/// only spelling of that identity which survives the merge.
pub fn ll_tbaa_struct_node(name: &str) -> String {
    format!("{}.{}", llvm_md::TBAA_STRUCT_PREFIX, name)
}

// ── Factories (concurrency + misc) ───────────────────────────────────────────
// `ll_spawn_thunk` lives in `axle_common::abi::symbol::spawn_thunk_name`
// — it's a real ABI symbol, not just an LLVM label.

pub fn ll_spawn_arg_ptr(i: usize) -> String {
    format!("spawn_arg_{}_ptr", i)
}

pub fn ll_thunk_arg_ptr(i: usize) -> String {
    format!("thunk_arg_{}_ptr", i)
}

pub fn ll_thunk_arg(i: usize) -> String {
    format!("thunk_arg_{}", i)
}

pub fn ll_field_lvalue_gep(i: u32) -> String {
    format!("lv.f.{}", i)
}
