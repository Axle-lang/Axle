//! The coroutine frame-teardown descriptor, laid out as a module constant.
//!
//! One `{ i64 offset; i64 kind; ptr dtor }` entry per owned frame slot, walked
//! by the runtime's `teardown_coro_frame` on every teardown path (completion /
//! exception / cancel). The entry layout is [`axle_common::abi`]'s: the
//! runtime reads the bytes untyped, so a stride the two sides spell
//! differently releases arbitrary pointers rather than failing to link.
//!
//! Entry: the slots and their kinds, already decided (sema's
//! `frame_drops` for a coroutine, the join frame's own collector slot).
//! Exit: a `(pointer, count)` pair for `axle_coro_create`, `(null, 0)` when
//! nothing is owned.
//!
//! The destructor word of an entry is whichever function the release needs: a
//! class's `__dtor`, or — for an owned `T[]` — the function [`super::array_drop`]
//! emits for it, which carries the element walk and the buffer's free.

use std::collections::HashSet;

use axle_common::abi::{
    FRAME_DROP_DTOR, FRAME_DROP_KIND, FRAME_DROP_OFFSET, FRAME_DROP_STRIDE, SLOT_DROP_ARRAY,
    SLOT_DROP_JOIN_STATE,
};
use axle_common::IntBits;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{
    ArrayRelease, FrameArrayDrop, FrameFieldDrop, LentArguments, SlotDropKind,
};

use axle_codegen_llvm_kernel::ir::{Int, Pointer, Value};
use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::types::{Packing, StructRepr};

use super::array_drop;
use crate::alloc::dtor;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

/// How the runtime releases one frame slot at teardown.
#[derive(Clone)]
pub(in super::super) enum SlotRelease<'a> {
    /// An owned value, released by the primitive its kind names.
    Value(SlotDropKind),
    /// An owned `T[]`, released by a function emitted for the array's shape.
    /// Borrowed from the function's own record: the descriptor is built once per
    /// coroutine and the release is read, never kept.
    Array(&'a ArrayRelease),
    /// A join frame's collector, reclaimed by its own `Drop` — which releases
    /// the children, values and exception it holds — never by a value
    /// primitive.
    JoinCollector,
}

impl SlotRelease<'_> {
    /// The `SLOT_DROP_*` discriminant the runtime switches on.
    fn abi_discriminant(&self) -> i64 {
        match self {
            Self::Value(kind) => kind.abi_discriminant(),
            Self::Array(_) => SLOT_DROP_ARRAY,
            Self::JoinCollector => SLOT_DROP_JOIN_STATE,
        }
    }

    /// The class whose destructor the release runs, if any.
    fn class(&self) -> Option<TypeId> {
        match self {
            Self::Value(kind) => kind.class(),
            Self::Array(_) | Self::JoinCollector => None,
        }
    }
}

/// One owned slot of a coroutine frame, as the descriptor names it.
pub(in super::super) struct DropEntry<'a> {
    /// The slot's index in the frame struct; its byte offset comes from the
    /// layout.
    pub(in super::super) field: FieldIndex,
    /// The release the runtime performs on the slot.
    pub(in super::super) release: SlotRelease<'a>,
}

impl<'a> DropEntry<'a> {
    /// The entries of a coroutine frame: the values it owes a release under a
    /// creation that settled its borrowed arguments as `lent`, then its arrays.
    pub(super) fn of_frame(
        values: &'a [FrameFieldDrop],
        arrays: &'a [FrameArrayDrop],
        lent: LentArguments,
    ) -> Vec<DropEntry<'a>> {
        let values = values
            .iter()
            .filter(|drop| drop.is_owed_under(lent))
            .map(DropEntry::from);
        let arrays = arrays.iter().map(DropEntry::from);
        values.chain(arrays).collect()
    }

    /// Null every owned field of a new frame, so the teardown's release is a
    /// no-op until the body assigns one.
    ///
    /// `frame_pool` recycles frames, so a stale pointer left here would be
    /// double-freed, and a cancel before the assignment would release garbage.
    /// Which fields are owned is sema's answer
    /// (`machine_lowering::frame::release_nulling`, which also nulls each at the body's
    /// own release).
    pub(super) fn null_owned_fields<'ctx>(
        cg: &mut ProgramCodegen<'ctx, '_>,
        frame_st: StructRepr<'ctx>,
        frame_ptr: Pointer<'ctx>,
        entries: &[DropEntry<'_>],
    ) -> Result<(), CodegenError> {
        let null_ptr = cg.pointer_type().const_null();
        for entry in entries {
            let label = labels::ll_field_gep(entry.field);
            let gep = cg.declared_field_addr(frame_st, frame_ptr, entry.field, &label)?;
            cg.ir().store_at(gep, null_ptr)?;
        }
        Ok(())
    }
}

impl From<&FrameFieldDrop> for DropEntry<'_> {
    fn from(drop: &FrameFieldDrop) -> Self {
        Self {
            field: drop.field,
            release: SlotRelease::Value(drop.kind),
        }
    }
}

impl<'a> From<&'a FrameArrayDrop> for DropEntry<'a> {
    fn from(drop: &'a FrameArrayDrop) -> Self {
        Self {
            field: drop.field,
            release: SlotRelease::Array(&drop.release),
        }
    }
}

/// The first frame field two entries claim, if any.
fn duplicate_field(entries: &[DropEntry<'_>]) -> Option<FieldIndex> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .map(|entry| entry.field)
        .find(|field| !seen.insert(*field))
}

/// Field positions of a descriptor entry, in the order the runtime reads them.
const ENTRY_OFFSET_FIELD: u32 = 0;
const ENTRY_KIND_FIELD: u32 = 1;
const ENTRY_DTOR_FIELD: u32 = 2;

/// Refuses an entry type whose size or field offsets differ from the
/// `FRAME_DROP_*` layout the runtime indexes with.
fn pin_entry_layout<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    entry_ty: StructRepr<'ctx>,
) -> Result<(), CodegenError> {
    let layout = cg.abi_layout();
    let offsets = [
        (ENTRY_OFFSET_FIELD, FRAME_DROP_OFFSET),
        (ENTRY_KIND_FIELD, FRAME_DROP_KIND),
        (ENTRY_DTOR_FIELD, FRAME_DROP_DTOR),
    ];
    let offsets_match = offsets
        .iter()
        .all(|&(field, expected)| layout.offset_of_element(entry_ty, field) == Some(expected));
    if offsets_match && layout.abi_size(entry_ty) == FRAME_DROP_STRIDE {
        Ok(())
    } else {
        Err(internal_err(msg::CORO_FRAME_DROP_ENTRY_LAYOUT_DRIFT))
    }
}

/// Materialise (or reuse) the descriptor global `name` for `frame_st`.
///
/// Read through, never compared by address, so two frames whose owned slots
/// tear down identically share one table.
///
/// Two entries on one frame field are refused: `of_frame` concatenates the
/// value list and the array list, and sema deduplicates each against itself
/// only, so a slot claimed by both would be released twice on every teardown
/// path.
pub(in super::super) fn define<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    name: &str,
    frame_st: StructRepr<'ctx>,
    entries: &[DropEntry<'_>],
) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();
    if entries.is_empty() {
        return Ok((ptr_ty.const_null(), i64_ty.const_zero()));
    }
    if let Some(field) = duplicate_field(entries) {
        return Err(internal_err(msg::coro_frame_drop_duplicate_field(field)));
    }
    let global = match cg.mcg.module.global(name) {
        Some(g) => g,
        None => {
            let mut values: Vec<Value<'ctx>> = Vec::with_capacity(entries.len());
            for entry in entries {
                // No offset means the slot is out of range for the frame, and
                // offset 0 (the state word) would be released as a payload on
                // every teardown — both are refused.
                let off = cg
                    .abi_layout()
                    .offset_of_element(frame_st, u32::from(entry.field))
                    .ok_or_else(|| internal_err(msg::CORO_FRAME_DROP_FIELD_OUT_OF_RANGE))?;
                if off == 0 {
                    return Err(internal_err(msg::CORO_FRAME_DROP_FIELD_IS_STATE_WORD));
                }
                let dtor = match &entry.release {
                    SlotRelease::Array(release) => array_drop::function_for(cg, release)?.address(),
                    SlotRelease::Value(_) | SlotRelease::JoinCollector => {
                        dtor::fn_ptr_or_null(cg, entry.release.class(), ptr_ty)?
                    }
                };
                let off = cg.ir().const_exact(i64_ty, i128::from(off))?;
                let kind = cg
                    .ir()
                    .const_exact(i64_ty, i128::from(entry.release.abi_discriminant()))?;
                values.push(
                    cg.types()
                        .const_struct(&[off.into(), kind.into(), dtor.into()], Packing::Padded)
                        .into(),
                );
            }
            let entry_ty = cg.types().struct_of(
                &[i64_ty.into(), i64_ty.into(), ptr_ty.into()],
                Packing::Padded,
            );
            pin_entry_layout(cg, entry_ty)?;
            let init = cg
                .types()
                .const_array(entry_ty.into(), &values)
                .ok_or_else(|| internal_err(msg::CORO_FRAME_DROP_TABLE_NOT_CONSTANT))?;
            module::define_content_addressed(&cg.mcg.module, name, init.into())
        }
    };
    Ok((
        global.address(),
        cg.ir().const_exact(i64_ty, entries.len() as i128)?,
    ))
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirProgram;
    use axle_hir_core::verdict::SlotClaim;

    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::CodegenOptions;

    fn codegen<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        ProgramCodegen::new_with_opts(
            context,
            "drop_table_test",
            axle_hir_exports::StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program")
    }

    /// The runtime walks `{ i64, i64, ptr }` at a 24-byte stride.
    #[test]
    fn test_pin_entry_layout_accepts_the_runtime_layout() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = codegen(&context, &hir);
        let i64_ty = cg.types().int(IntBits::B64);
        let entry_ty = cg.types().struct_of(
            &[i64_ty.into(), i64_ty.into(), cg.pointer_type().into()],
            Packing::Padded,
        );

        assert!(pin_entry_layout(&cg, entry_ty).is_ok());
    }

    /// A fourth word changes the stride the runtime indexes with.
    #[test]
    fn test_pin_entry_layout_rejects_a_wrong_stride() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = codegen(&context, &hir);
        let i64_ty = cg.types().int(IntBits::B64);
        let entry_ty = cg.types().struct_of(
            &[
                i64_ty.into(),
                i64_ty.into(),
                cg.pointer_type().into(),
                i64_ty.into(),
            ],
            Packing::Padded,
        );

        let err = pin_entry_layout(&cg, entry_ty).expect_err("a 32-byte entry must be refused");

        assert!(err
            .to_string()
            .contains(msg::CORO_FRAME_DROP_ENTRY_LAYOUT_DRIFT));
    }

    fn value_entry(field: u32) -> DropEntry<'static> {
        DropEntry {
            field: FieldIndex::new(field),
            release: SlotRelease::Value(SlotDropKind::String),
        }
    }

    /// Two entries on one field would be released twice by the runtime walk;
    /// the descriptor refuses the list rather than emitting it.
    #[test]
    fn test_duplicate_field_is_refused() {
        let entries = [value_entry(3), value_entry(3)];
        assert_eq!(duplicate_field(&entries), Some(FieldIndex::new(3)));
    }

    /// The refusal is `define`'s own: a descriptor built from the overlapping
    /// list never reaches the module, whatever `duplicate_field` answers.
    #[test]
    fn test_define_refuses_two_entries_on_one_field() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = codegen(&context, &hir);
        let i64_ty = cg.types().int(IntBits::B64);
        let frame_st = cg.types().struct_of(&[i64_ty.into()], Packing::Padded);
        let entries = [value_entry(3), value_entry(3)];

        let Err(err) = define(&mut cg, "overlapping_frame_drops", frame_st, &entries) else {
            panic!("two entries on field 3 must be refused");
        };

        assert!(err
            .to_string()
            .contains(&msg::coro_frame_drop_duplicate_field(FieldIndex::new(3))));
    }

    /// The control: distinct fields — including a value and an array on
    /// different slots — stay accepted.
    #[test]
    fn test_distinct_fields_are_accepted() {
        let entries = [value_entry(2), value_entry(3), value_entry(4)];
        assert_eq!(duplicate_field(&entries), None);
    }

    fn frame_drop(field: u32) -> FrameFieldDrop {
        FrameFieldDrop {
            field: FieldIndex::new(field),
            kind: SlotDropKind::String,
            claim: SlotClaim::Always,
        }
    }

    /// The refusal names the first field the walk meets twice.
    #[test]
    fn test_duplicate_field_names_the_first_repeat() {
        let entries = [
            value_entry(2),
            value_entry(3),
            value_entry(2),
            value_entry(3),
        ];
        assert_eq!(duplicate_field(&entries), Some(FieldIndex::new(2)));
    }

    #[test]
    fn test_duplicate_field_on_an_empty_list_is_none() {
        assert_eq!(duplicate_field(&[]), None);
    }

    /// The descriptor lists the slots in the order the frame gives them.
    #[test]
    fn test_of_frame_keeps_the_value_order() {
        let values = [frame_drop(4), frame_drop(2)];
        let entries = DropEntry::of_frame(&values, &[], LentArguments::CallerKeeps);
        let fields: Vec<u32> = entries.iter().map(|entry| entry.field.into()).collect();
        assert_eq!(fields, vec![4, 2]);
    }

    /// An argument the caller keeps is not in the table: listed, the teardown
    /// and the caller would both release it.
    #[test]
    fn test_of_frame_leaves_out_an_argument_the_caller_keeps() {
        let lent = FrameFieldDrop {
            claim: SlotClaim::LentArgument,
            ..frame_drop(1)
        };
        let values = [lent, frame_drop(2)];
        let fields = |lent| -> Vec<u32> {
            DropEntry::of_frame(&values, &[], lent)
                .iter()
                .map(|entry| entry.field.into())
                .collect()
        };
        assert_eq!(fields(LentArguments::CallerKeeps), vec![2]);
        assert_eq!(fields(LentArguments::FrameTakesOver), vec![1, 2]);
    }

    /// A join collector is released by its own `Drop`, so the runtime must be
    /// told the join-state primitive, not a value one.
    #[test]
    fn test_join_collector_is_released_as_join_state() {
        assert_eq!(
            SlotRelease::JoinCollector.abi_discriminant(),
            SLOT_DROP_JOIN_STATE
        );
    }

    #[test]
    fn test_value_slot_is_released_by_its_kinds_discriminant() {
        assert_eq!(
            SlotRelease::Value(SlotDropKind::String).abi_discriminant(),
            SlotDropKind::String.abi_discriminant()
        );
    }

    /// A join collector names no class: its `Drop` does the releasing.
    #[test]
    fn test_join_collector_names_no_class_destructor() {
        assert!(SlotRelease::JoinCollector.class().is_none());
    }

    /// A frame with no owned slot publishes the null descriptor and mints no table.
    #[test]
    fn test_define_with_no_entries_mints_no_table() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = codegen(&context, &hir);
        let i64_ty = cg.types().int(IntBits::B64);
        let frame_st = cg.types().struct_of(&[i64_ty.into()], Packing::Padded);

        let defined = define(&mut cg, "no_frame_drops", frame_st, &[]);

        assert!(defined.is_ok());
        assert!(cg.mcg.module.global("no_frame_drops").is_none());
    }

    #[test]
    fn test_define_mints_the_table_under_its_name_for_an_owned_slot() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = codegen(&context, &hir);
        let i64_ty = cg.types().int(IntBits::B64);
        let frame_st = cg
            .types()
            .struct_of(&[i64_ty.into(), i64_ty.into()], Packing::Padded);

        let defined = define(&mut cg, "owned_slot_drops", frame_st, &[value_entry(1)]);

        assert!(defined.is_ok());
        assert!(cg.mcg.module.global("owned_slot_drops").is_some());
    }

    /// Offset 0 is the frame's state word; an entry there would release it as a payload.
    #[test]
    fn test_define_refuses_an_entry_on_the_state_word() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = codegen(&context, &hir);
        let i64_ty = cg.types().int(IntBits::B64);
        let frame_st = cg
            .types()
            .struct_of(&[i64_ty.into(), i64_ty.into()], Packing::Padded);

        let Err(err) = define(&mut cg, "state_word_drops", frame_st, &[value_entry(0)]) else {
            panic!("an entry on the state word must be refused");
        };

        assert!(err
            .to_string()
            .contains(msg::CORO_FRAME_DROP_FIELD_IS_STATE_WORD));
    }

    #[test]
    fn test_define_refuses_a_field_past_the_end_of_the_frame() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = codegen(&context, &hir);
        let i64_ty = cg.types().int(IntBits::B64);
        let frame_st = cg.types().struct_of(&[i64_ty.into()], Packing::Padded);

        let Err(err) = define(&mut cg, "past_end_drops", frame_st, &[value_entry(1)]) else {
            panic!("a field past the frame must be refused");
        };

        assert!(err
            .to_string()
            .contains(msg::CORO_FRAME_DROP_FIELD_OUT_OF_RANGE));
    }

    /// Two words is shorter than the three-word entry the runtime strides by.
    #[test]
    fn test_pin_entry_layout_rejects_an_entry_without_a_destructor_word() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = codegen(&context, &hir);
        let i64_ty = cg.types().int(IntBits::B64);
        let entry_ty = cg
            .types()
            .struct_of(&[i64_ty.into(), i64_ty.into()], Packing::Padded);

        let Err(err) = pin_entry_layout(&cg, entry_ty) else {
            panic!("a two-word entry must be refused");
        };

        assert!(err
            .to_string()
            .contains(msg::CORO_FRAME_DROP_ENTRY_LAYOUT_DRIFT));
    }
}
