//! Shared LLVM struct layout used by both sides of a `spawn` site.
//!
//! Both [`super::spawn::pack_args`] (materialising the heap args
//! struct at the spawn site) and [`super::thunk::unpack_args`]
//! (GEP-ing each field back out inside the thunk) must agree on the
//! struct layout. Threading both through a single [`SpawnArgsLayout`]
//! makes that invariant structural: pack + unpack read fields off the
//! same struct value rather than each rebuilding it from a shared
//! `arg_llvm_tys` slice that no type captured.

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

#[cfg(test)]
mod tests {
    use inkwell::types::BasicType;

    use super::*;

    #[test]
    fn test_spawn_args_layout_empty_is_empty() {
        let ctx = Context::create();
        let layout = SpawnArgsLayout::from_arg_types(&ctx, &[]);
        assert!(
            layout.is_empty(),
            "zero-arg spawn must produce an empty layout so pack/unpack short-circuit"
        );
        assert_eq!(layout.field_tys.len(), 0);
    }

    #[test]
    fn test_spawn_args_layout_field_types_preserved() {
        let ctx = Context::create();
        let tys = [
            ctx.i64_type().as_basic_type_enum(),
            ctx.i32_type().as_basic_type_enum(),
        ];
        let layout = SpawnArgsLayout::from_arg_types(&ctx, &tys);
        assert!(!layout.is_empty());
        assert_eq!(layout.field_tys, tys.to_vec());
        // Struct field count mirrors `field_tys` 1:1 — the invariant
        // pack and unpack both rely on.
        assert_eq!(layout.struct_ty.count_fields() as usize, tys.len());
    }

    #[test]
    fn test_spawn_args_layout_idempotent_struct_type() {
        let ctx = Context::create();
        let tys = [
            ctx.f64_type().as_basic_type_enum(),
            ctx.i8_type().as_basic_type_enum(),
        ];
        let a = SpawnArgsLayout::from_arg_types(&ctx, &tys);
        let b = SpawnArgsLayout::from_arg_types(&ctx, &tys);
        // Two layouts over the same arg types produce the SAME LLVM
        // struct type — the structural guarantee that pack and unpack
        // can't drift. inkwell interns identical struct shapes.
        assert_eq!(a.struct_ty, b.struct_ty);
    }
}
