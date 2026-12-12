//! `readonly` + `writeonly` + `nocapture` parameter attributes —
//! lowering only.
//!
//! The three facts are decided in sema
//! (`axle_sema_passes::hir_analyses::param_ref_attrs`): `readonly` when a
//! writes-through walk proves the body never writes through the pointer
//! and the pointer never escapes; `writeonly` the mirror — the body
//! writes through the pointer but never reads its pointee and never
//! captures it; `nocapture` when the pointer's escapable-ref value never
//! escapes the call. This file reads the stamped
//! `HirParameter.abi_attrs.{readonly, writeonly, nocapture}` and answers
//! the matching LLVM attribute — it never inspects `HirType` or the body.
//! `readonly` and `writeonly` are mutually exclusive by
//! construction in sema, so at most one is ever answered.
//!
//! All three are meaningful only on a pointer-shaped LLVM slot, so a
//! stamp landing on a non-pointer slot (an `i64`-lowered handle, a
//! scalar) yields nothing. A wrong `readonly` would let `-O2`
//! delete a store, a wrong `writeonly` would let it drop a load, and a
//! wrong `nocapture` would let it reuse a live allocation — all silent
//! miscompiles — so the soundness lives wholly in the sema proof this
//! module transcribes.

use axle_hir::program::HirParameter;

use axle_codegen_llvm_kernel::annotate::AttrKind;

use super::SlotShape;
use crate::optimization::attrs;
use crate::read;

/// The reference-discipline attributes one parameter earns: `readonly` /
/// `writeonly` / `nocapture`, all pointer-only.
pub(crate) fn attrs(p: &HirParameter, shape: SlotShape) -> Vec<AttrKind> {
    if shape != SlotShape::Pointer {
        return Vec::new();
    }
    // `readonly` and `writeonly` are mutually exclusive in sema, so at most
    // one of the first two rows holds.
    let stamped = read::parameter::abi_attrs(p);
    attrs::holding([
        (stamped.readonly, AttrKind::ReadonlyParam),
        (stamped.writeonly, AttrKind::WriteonlyParam),
        (stamped.nocapture, AttrKind::CapturesNone),
    ])
    .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::verdict::ParamAbiAttrs;

    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;

    fn param(readonly: bool, writeonly: bool, nocapture: bool) -> HirParameter {
        HirParameter {
            abi_attrs: ParamAbiAttrs {
                readonly,
                writeonly,
                nocapture,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// All three are pointer-only, and `readonly` / `writeonly` are
    /// mutually exclusive upstream — so a slot never answers both.
    #[test]
    fn test_attrs_are_pointer_only_and_never_both_access_kinds() {
        use AttrKind::{CapturesNone, ReadonlyParam, WriteonlyParam};

        for (stamps, shape, expected) in [
            (
                (true, false, true),
                SlotShape::Pointer,
                vec![ReadonlyParam, CapturesNone],
            ),
            (
                (false, true, false),
                SlotShape::Pointer,
                vec![WriteonlyParam],
            ),
            ((true, false, true), SlotShape::Other, vec![]),
            ((false, false, false), SlotShape::Pointer, vec![]),
        ] {
            let (readonly, writeonly, nocapture) = stamps;
            assert_eq!(
                attrs(&param(readonly, writeonly, nocapture), shape),
                expected,
                "readonly={readonly} writeonly={writeonly} nocapture={nocapture} on {shape:?}"
            );
        }
    }

    /// End-to-end through `compile_hir_to_module`: a function whose first
    /// pointer parameter is sema-stamped `readonly` (a read-only receiver)
    /// carries `readonly` in the emitted IR, while an un-stamped
    /// (written-through) sibling pointer parameter does not — and the
    /// module verifies. Mirrors the miscompile-critical contract: only the
    /// proven-clean slot earns the attribute.
    #[test]
    fn stamped_param_carries_readonly_in_emitted_ir() {
        use axle_hir_core::ids::ParamId;
        use axle_hir_core::ty::HirType;
        use axle_hir_core::verdict::ParamAbiAttrs;

        use axle_hir::program::{HirFunction, HirParameter, HirProgram};
        use axle_hir::stmt::HirBlock;

        use crate::compile_hir_to_module;

        let ptr_param = |id: u32, name: &str, attrs: ParamAbiAttrs| HirParameter {
            id: ParamId::new(id),
            name: name.into(),
            ty: HirType::HeapOwned(Box::new(HirType::I32)),
            abi_attrs: attrs,
            ..Default::default()
        };
        let clean = ParamAbiAttrs {
            readonly: true,
            nocapture: true,
            ..Default::default()
        };
        let f = HirFunction {
            name: "touch".into(),
            params: vec![
                ptr_param(0, "ro", clean),
                ptr_param(1, "rw", ParamAbiAttrs::default()),
            ],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("module compiles");
        module.verify().expect("module must verify");
        let ir = module.ir_text();
        // The stamped slot carries both attributes; the written-through
        // sibling slot stays bare. Assert the exact signature so the
        // `captures(none)` on the `llvm.lifetime.*` intrinsic declarations
        // does not inflate a bare substring count. `captures(none)` is the
        // LLVM 21 spelling of the dropped `nocapture` enum attribute.
        assert!(
            ir.contains("@touch(ptr readonly captures(none) %0, ptr %1)"),
            "readonly / captures(none) must land on the stamped slot 0 only; IR:\n{ir}"
        );
        // The written-through sibling must not carry `readonly`.
        assert_eq!(
            ir.matches("readonly").count(),
            1,
            "only the stamped slot may carry readonly; IR:\n{ir}"
        );
    }
}
