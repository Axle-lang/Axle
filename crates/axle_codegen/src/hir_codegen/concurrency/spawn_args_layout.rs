//! Shared LLVM struct layout used by both sides of a `spawn` site.
//!
//! Audit Phase H. Previously [`super::spawn::pack_args`] called
//! `cg.context.struct_type(arg_llvm_tys, false)` at the spawn site to
//! materialise the heap args struct, and [`super::thunk::unpack_args`]
//! called the *same* expression independently inside the thunk to
//! GEP each field back out. Correctness depended on both call sites
//! seeing the same `arg_llvm_tys` slice — a coupling no type
//! captured. Threading both call sites through a single
//! [`SpawnArgsLayout`] makes the invariant structural: pack + unpack
//! literally read fields off the same struct value.

use inkwell::context::Context;
use inkwell::types::{BasicTypeEnum, StructType};

/// Layout of the heap struct used to ferry args from a spawn site to
/// its thunk. Produced once per spawn site and threaded through both
/// `pack_args` (caller side) and `unpack_args` (thunk side).
pub(super) struct SpawnArgsLayout<'ctx> {
    /// LLVM struct type whose fields mirror `field_tys` 1:1, packed
    /// flag `false` (default alignment).
    pub(super) struct_ty: StructType<'ctx>,
    /// Owned copy of the field types so the thunk-side GEP loop can
    /// borrow them after the caller's transient `arg_llvm_tys` slice
    /// has gone out of scope.
    pub(super) field_tys: Vec<BasicTypeEnum<'ctx>>,
}

impl<'ctx> SpawnArgsLayout<'ctx> {
    /// Construct a layout from the spawn-site lowered argument types.
    /// Idempotent: calling twice with the same slice produces a
    /// [`StructType`] that's structurally — and at the LLVM level
    /// `as_type_ref`-equal — identical to the first one.
    pub(super) fn from_arg_types(ctx: &'ctx Context, arg_llvm_tys: &[BasicTypeEnum<'ctx>]) -> Self {
        let struct_ty = ctx.struct_type(arg_llvm_tys, false);
        Self {
            struct_ty,
            field_tys: arg_llvm_tys.to_vec(),
        }
    }

    /// `true` iff there are no args — packs / unpacks should
    /// short-circuit (the spawn site passes `null` and the thunk
    /// returns an empty Vec rather than emitting a zero-length GEP).
    pub(super) fn is_empty(&self) -> bool {
        self.field_tys.is_empty()
    }
}
