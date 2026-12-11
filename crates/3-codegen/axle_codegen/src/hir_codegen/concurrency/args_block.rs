//! The heap block a launch's arguments cross in, from the three sides that
//! touch it.
//!
//! The launching frame packs it ([`ArgsBlock::packed`]). Whoever takes it over
//! unpacks it and frees it at once, since every argument is a value once
//! loaded: the worker thunk when the launch ran, the reclaim function when the
//! runtime refused it ([`super::refused_launch`]). Pack and unpack read one
//! [`SpawnArgsLayout`], so the two cannot disagree on a field's offset.
//!
//! Entry: the argument block's field types, in order. Exit: a block is freed
//! exactly once, with the size it was allocated at, by the side that unpacked
//! it.

use axle_common::abi::symbol;
use axle_common::IntBits;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Int, Pointer, Value};
use axle_codegen_llvm_kernel::types::Repr;

use super::raw_alloc::alloc_raw_struct;
use super::spawn_args_layout::SpawnArgsLayout;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// One launch's argument block and the size its free must name.
#[derive(Clone, Copy)]
pub(super) struct ArgsBlock<'ctx> {
    /// Null for a launch with no argument.
    pub(super) ptr: Pointer<'ctx>,
    /// Zero for a launch with no argument, which `axle_spawn_args_free` skips.
    ///
    /// Kept as the LLVM `size_of` expression rather than a folded number: it
    /// resolves at finalisation, and one extracted earlier reads `0` for a
    /// size that had not folded yet, so the free would name the wrong length
    /// and corrupt the freelist.
    pub(super) size: Int<'ctx>,
}

impl<'ctx> ArgsBlock<'ctx> {
    /// Allocate the block and store each evaluated argument into its field.
    /// A launch with no argument allocates nothing.
    pub(super) fn packed(
        cg: &mut ProgramCodegen<'ctx, '_>,
        arg_llvm_tys: &[Repr<'ctx>],
        evaluated: &[Value<'ctx>],
    ) -> Result<Self, CodegenError> {
        let layout = SpawnArgsLayout::from_arg_types(cg.types(), arg_llvm_tys);
        if layout.is_empty() {
            return Ok(Self {
                ptr: cg.pointer_type().const_null(),
                size: cg.types().int(IntBits::B64).const_zero(),
            });
        }

        let struct_ty = layout.struct_ty;
        let size = cg
            .ir()
            .type_size_i64(struct_ty, labels::LL_SPAWN_ARGS_SIZE)
            .map_err(|_| internal_err(msg::SPAWN_ARGS_NO_SIZE))?;
        let ptr = alloc_raw_struct(cg, size, labels::LL_SPAWN_ARGS_ALLOC)?;

        for (index, value) in evaluated.iter().enumerate() {
            let field = cg.ir().struct_gep(
                struct_ty,
                ptr,
                index as u32,
                &labels::ll_spawn_arg_ptr(index),
            )?;
            cg.ir().store_at(field, *value)?;
        }

        Ok(Self { ptr, size })
    }

    /// Load every argument back out of the block, in field order. A launch
    /// with no argument reads nothing.
    pub(super) fn unpack(
        &self,
        cg: &ProgramCodegen<'ctx, '_>,
        arg_llvm_tys: &[Repr<'ctx>],
    ) -> Result<Vec<Value<'ctx>>, CodegenError> {
        let layout = SpawnArgsLayout::from_arg_types(cg.types(), arg_llvm_tys);
        if layout.is_empty() {
            return Ok(Vec::new());
        }

        let struct_ty = layout.struct_ty;
        let mut unpacked = Vec::with_capacity(layout.field_tys.len());
        for index in 0..layout.field_tys.len() {
            let field = cg.ir().struct_gep(
                struct_ty,
                self.ptr,
                index as u32,
                &labels::ll_thunk_arg_ptr(index),
            )?;
            unpacked.push(cg.ir().load_at(field, &labels::ll_thunk_arg(index))?);
        }
        Ok(unpacked)
    }

    /// Free the block from a function that holds no arena frame — the thunk
    /// and the reclaim function, whose cursor belongs to the launching frame —
    /// so the call is a plain declared one.
    pub(super) fn free_detached(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
    ) -> Result<(), CodegenError> {
        let free_fn = cg.declare_runtime(symbol::SPAWN_ARGS_FREE)?;
        cg.ir().call(
            free_fn,
            &CallArgs::new().and(self.ptr).and(self.size),
            labels::LL_SPAWN_ARGS_FREE,
        )?;
        Ok(())
    }
}
