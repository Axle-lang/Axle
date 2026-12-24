//! Shared LLVM struct layout used by both sides of a `spawn` site.
//!
//! Both halves of [`super::args_block::ArgsBlock`] — `packed`, materialising
//! the heap args struct at the spawn site, and `unpack`, GEP-ing each field
//! back out on the other side — must agree on the struct layout. Threading both through a single [`SpawnArgsLayout`]
//! makes that invariant structural: pack + unpack read fields off the
//! same struct value rather than each rebuilding it from a shared
//! `arg_llvm_tys` slice that no type captured.

use axle_codegen_llvm_kernel::types::{Packing, Repr, StructRepr, Types};

/// Layout of the heap struct used to ferry args from a spawn site to
/// its thunk. Produced once per spawn site and threaded through both
/// `ArgsBlock::packed` (caller side) and `ArgsBlock::unpack` (thunk side).
pub(in super::super) struct SpawnArgsLayout<'ctx> {
    /// LLVM struct type whose fields mirror `field_tys` 1:1, packed
    /// flag `false` (default alignment).
    pub(in super::super) struct_ty: StructRepr<'ctx>,
    /// Owned copy of the field types so the thunk-side GEP loop can
    /// borrow them after the caller's transient `arg_llvm_tys` slice
    /// has gone out of scope.
    pub(in super::super) field_tys: Vec<Repr<'ctx>>,
}

impl<'ctx> SpawnArgsLayout<'ctx> {
    /// Construct a layout from the spawn-site lowered argument types.
    /// Idempotent: calling twice with the same slice produces a
    /// [`StructRepr`] that's structurally — and at the LLVM level
    /// `as_type_ref`-equal — identical to the first one.
    pub(in super::super) fn from_arg_types(
        types: Types<'ctx>,
        arg_llvm_tys: &[Repr<'ctx>],
    ) -> Self {
        let struct_ty = types.struct_of(arg_llvm_tys, Packing::Padded);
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
    use axle_common::IntBits;

    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::types::FloatBits;

    use super::*;

    #[test]
    fn test_spawn_args_layout_empty_is_empty() {
        let ctx = Context::new();
        let layout = SpawnArgsLayout::from_arg_types(ctx.types(), &[]);
        assert!(
            layout.is_empty(),
            "zero-arg spawn must produce an empty layout so pack/unpack short-circuit"
        );
        assert_eq!(layout.field_tys.len(), 0);
    }

    #[test]
    fn test_spawn_args_layout_field_types_preserved() {
        let ctx = Context::new();
        let tys: [Repr<'_>; 2] = [
            ctx.types().int(IntBits::B64).into(),
            ctx.types().int(IntBits::B32).into(),
        ];
        let layout = SpawnArgsLayout::from_arg_types(ctx.types(), &tys);
        assert!(!layout.is_empty());
        assert_eq!(layout.field_tys, tys.to_vec());
        // Struct field count mirrors `field_tys` 1:1 — the invariant
        // pack and unpack both rely on.
        assert_eq!(layout.struct_ty.field_count() as usize, tys.len());
    }

    #[test]
    fn test_spawn_args_layout_idempotent_struct_type() {
        let ctx = Context::new();
        let tys: [Repr<'_>; 2] = [
            ctx.types().float(FloatBits::B64).into(),
            ctx.types().int(IntBits::B8).into(),
        ];
        let a = SpawnArgsLayout::from_arg_types(ctx.types(), &tys);
        let b = SpawnArgsLayout::from_arg_types(ctx.types(), &tys);
        // Two layouts over the same arg types produce the SAME LLVM
        // struct type — the structural guarantee that pack and unpack
        // can't drift. LLVM interns identical struct shapes.
        assert_eq!(a.struct_ty, b.struct_ty);
    }
}
