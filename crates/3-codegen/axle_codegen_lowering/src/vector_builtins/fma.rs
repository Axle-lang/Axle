//! Fused multiply-add lowering — float-only by the sema E0718 check.
//!
//! Two paths:
//! - When the shape has a runtime kernel ([`RuntimeKernel`]) **and the
//!   compiled target has no FMA**, emit a `call` to the pointer-ABI trampoline
//!   `__axle_simd_fma_<elem>x<lanes>` so the runtime CPU-feature probe
//!   picks the hardware kernel on a CPU that has it.
//! - Otherwise, emit the inline `llvm.fma.vNfM` intrinsic — one fused
//!   instruction where the target has FMA (every `native`, `x86-64-v3`
//!   and AArch64 build), an exact libm call per lane where it does not.
//!   Either way it rounds once, as the kernel does.

use axle_common::abi::symbol;
use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::annotate::{
    self, Access, AttrKind, FnAttrPlan, MemoryEffectSpec, ParamAttrPlan,
};
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Value, Vector};
use axle_codegen_llvm_kernel::types::VectorRepr;

use super::runtime_kernel::RuntimeKernel;
use super::{call_intrinsic, vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::fast_math;

/// FMA operand bundle — every per-op `emit_*_fma` consumes the same
/// `(shape, llvm vector type, three operand SSA values)` quintuple.
/// One value instead of five positional arguments, shared by both emission
/// paths.
struct FmaInputs<'ctx> {
    shape: VectorShape,
    vec_ty: VectorRepr<'ctx>,
    a: Vector<'ctx>,
    b: Vector<'ctx>,
    c: Vector<'ctx>,
}

pub(super) fn lower_fma<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    if !shape.elem.is_float() {
        return Err(internal_err(
            msg::VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA,
        ));
    }

    let vec_ty = vec_llvm_ty(cg, shape)?;
    let a = downcast::expect_vector(
        cg.lower_expr(&args[0])?,
        msg::FMA_MULTIPLICAND_OPERAND_LOWERS_TO_A_FLOAT_VECTOR,
    )?;
    let b = downcast::expect_vector(
        cg.lower_expr(&args[1])?,
        msg::FMA_MULTIPLIER_OPERAND_LOWERS_TO_A_FLOAT_VECTOR,
    )?;
    let c = downcast::expect_vector(
        cg.lower_expr(&args[2])?,
        msg::FMA_ADDEND_OPERAND_LOWERS_TO_A_FLOAT_VECTOR,
    )?;
    let inputs = FmaInputs {
        shape,
        vec_ty,
        a,
        b,
        c,
    };

    if RuntimeKernel::for_fma(cg, shape).is_some() {
        emit_runtime_fma(cg, &inputs)
    } else {
        emit_llvm_fma(cg, &inputs)
    }
}

/// Emit `call llvm.fma.v<lanes>f<bits>(a, b, c)` against the inline
/// intrinsic. Used as the fallback when no multi-versioned runtime
/// kernel is registered for the shape.
///
/// `inputs.shape.elem` is guaranteed `F32` or `F64` by the sema E0718 check;
/// the caller (`lower_fma`) also rejects integer shapes before reaching here.
fn emit_llvm_fma<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    inputs: &FmaInputs<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let intrinsic = labels::ll_fma_intrinsic(inputs.shape.lanes, inputs.shape.elem.bit_tag());
    let args = CallArgs::new().and(inputs.a).and(inputs.b).and(inputs.c);
    let site = call_intrinsic(
        cg,
        &intrinsic,
        &args,
        inputs.vec_ty.into(),
        labels::LL_VEC_FMA,
    )?;
    let product = downcast::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;

    // Under `@float(fast)`, `reassoc`/`contract` let a chain of `fma`s (an
    // unrolled dot-product) reassociate; a no-op under `Contract`.
    fast_math::apply_to_value(product, cg.current_fp_mode());
    Ok(product)
}

/// Emit a call to `__axle_simd_fma_<elem>x<lanes>(a*, b*, c*, out*)`. Allocates
/// four `<lanes x elem>` slots on the entry block, spills the three input
/// vectors, declares the runtime symbol lazily, and loads the result back.
///
/// The spill and the reload are the price of the pointer ABI, paid on every
/// call; the [`trampoline_summary`] is what keeps it from also costing every
/// other value of the loop around it.
fn emit_runtime_fma<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inputs: &FmaInputs<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    // The trampoline takes its three operands and leaves its answer through
    // memory, so each needs a slot. All four MUST be entry-block allocas: one
    // emitted here would re-run on every iteration of a hot SIMD loop and
    // overflow the stack — `alloc/stack.rs`'s `entry_slot` is the idiom.
    let vec_ty = inputs.vec_ty.into();
    let a = cg.entry_slot(vec_ty, labels::LL_VEC_FMA_A)?;
    let b = cg.entry_slot(vec_ty, labels::LL_VEC_FMA_B)?;
    let c = cg.entry_slot(vec_ty, labels::LL_VEC_FMA_C)?;
    let answer = cg.entry_slot(vec_ty, labels::LL_VEC_FMA_OUT)?;
    cg.ir().store_at(a, inputs.a)?;
    cg.ir().store_at(b, inputs.b)?;
    cg.ir().store_at(c, inputs.c)?;

    // Call it, then read the answer back out of its slot.
    let symbol = symbol::simd_fma_symbol(inputs.shape.elem.bit_tag(), inputs.shape.lanes);
    let args = CallArgs::new()
        .and(a.ptr())
        .and(b.ptr())
        .and(c.ptr())
        .and(answer.ptr());
    let signature = args.fn_type_void(cg.types())?;
    let trampoline = cg.declare_shaped_fn(&symbol, signature)?;
    annotate::apply_fn_plan(cg.types(), trampoline, &trampoline_summary())?;
    cg.ir().call(trampoline, &args, labels::LL_NOOP)?;
    cg.ir()
        .load_at(answer, labels::LL_VEC_FMA_OUT)
        .map_err(Into::into)
}

/// The positions of the trampoline's three operands and of its answer.
const OPERAND_SLOTS: [u32; 3] = [0, 1, 2];
const ANSWER_SLOT: u32 = 3;

/// What the trampoline touches, stated so the optimiser can keep a loop's
/// values in registers across the call.
///
/// The kernel reads the three operand slots and writes the answer slot, each
/// a distinct entry-block alloca no copy of which outlives the call; the
/// trampoline itself reads the dispatch slot, a static (`other: read`); the
/// portable kernel's libm `fma` may set `errno` (`errno: write`). Which way
/// an error runs: claiming less than the body does lets LLVM forward a load
/// across a write it missed, claiming more only costs a fold, so every
/// location the bodies can reach is stated. `nosync` is not claimed: the
/// dispatch slot is read with `Acquire`, a synchronising load.
fn trampoline_summary() -> FnAttrPlan {
    let operand = |slot| ParamAttrPlan {
        slot,
        attrs: vec![
            AttrKind::Nonnull,
            AttrKind::CapturesNone,
            AttrKind::Noalias,
            AttrKind::ReadonlyParam,
        ],
        ..Default::default()
    };

    let answer = ParamAttrPlan {
        slot: ANSWER_SLOT,
        attrs: vec![
            AttrKind::Nonnull,
            AttrKind::CapturesNone,
            AttrKind::Noalias,
            AttrKind::WriteonlyParam,
        ],
        ..Default::default()
    };
    FnAttrPlan {
        fn_attrs: vec![AttrKind::Nounwind, AttrKind::Willreturn, AttrKind::Nofree],
        memory: Some(MemoryEffectSpec {
            argmem: Access::ReadWrite,
            inaccessible: Access::None,
            errno: Access::Write,
            other: Access::Read,
        }),
        params: OPERAND_SLOTS
            .into_iter()
            .map(operand)
            .chain(std::iter::once(answer))
            .collect(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_common::SimdCapabilities;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::error::CodegenError;
    use crate::{compile_hir_to_module, compile_hir_to_module_with_meta_and_opts, CodegenOptions};

    fn sp() -> Span {
        Span::dummy()
    }

    /// The shapes the runtime wires a dispatched fma kernel for.
    const DISPATCHED_SHAPES: [(VectorElem, u32); 4] = [
        (VectorElem::F32, 4),
        (VectorElem::F32, 8),
        (VectorElem::F64, 2),
        (VectorElem::F64, 4),
    ];

    /// The trampoline symbol of `shape`, built the way codegen builds it.
    fn trampoline(shape: VectorShape) -> String {
        symbol::simd_fma_symbol(shape.elem.bit_tag(), shape.lanes)
    }

    /// Whether `ir` names the trampoline of any dispatched shape.
    fn names_a_trampoline(ir: &str) -> bool {
        DISPATCHED_SHAPES
            .iter()
            .any(|&(elem, lanes)| ir.contains(&trampoline(VectorShape::new(elem, lanes))))
    }

    fn splat(shape: VectorShape, scalar: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Splat,
                },
                args: vec![scalar],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn scalar_lit(elem: VectorElem, v: f64) -> HirExpr {
        if elem.is_float() {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                elem.to_hir_type(),
                HirExprKind::FloatLiteral(v),
            )
        } else {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                elem.to_hir_type(),
                HirExprKind::IntLiteral(v as i128),
            )
        }
    }

    fn fma_call(shape: VectorShape) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Fma,
                },
                args: vec![
                    splat(shape, scalar_lit(shape.elem, 1.0)),
                    splat(shape, scalar_lit(shape.elem, 2.0)),
                    splat(shape, scalar_lit(shape.elem, 3.0)),
                ],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn fn_returning(shape: VectorShape, body: HirExpr) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: shape.vec(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(body)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        }
    }

    fn compile(shape: VectorShape, body: HirExpr, name: &str) -> String {
        let mut hir = HirProgram::new();
        hir.push_function(fn_returning(shape, body));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, name).expect("fma must compile");
        module.verify().expect("fma IR must verify");
        module.ir_text()
    }

    /// `f32x4` is one of the four shapes wired to
    /// `axle_common::limits::SIMD_DISPATCH_SHAPES`, so `v.fma(a, b, c)`
    /// must route through the CPU-dispatched runtime trampoline instead
    /// of inlining `llvm.fma`.
    #[test]
    fn test_lower_fma_registered_shape_emits_runtime_trampoline_call() {
        let shape = VectorShape::new(VectorElem::F32, 4);
        let ir = compile(shape, fma_call(shape), "fma_runtime");
        assert!(
            ir.contains(&format!("call void @{}", trampoline(shape))),
            "a shape with a registered runtime kernel must call the trampoline:\n{ir}"
        );
        assert!(
            !ir.contains("llvm.fma.v4f32"),
            "the runtime-trampoline path must not also declare the inline intrinsic:\n{ir}"
        );
    }

    /// The trampoline's declaration states what it touches: without the
    /// summary LLVM reads the call as writing every location, and spills and
    /// reloads every value of the loop around it.
    #[test]
    fn test_lower_fma_trampoline_declaration_carries_its_memory_summary() {
        let shape = VectorShape::new(VectorElem::F32, 8);
        let ir = compile(shape, fma_call(shape), "fma_summary");
        let declaration = ir
            .lines()
            .find(|line| {
                line.starts_with("declare") && line.contains(&format!("@{}", trampoline(shape)))
            })
            .expect("the trampoline is declared");
        assert_eq!(declaration.matches("readonly").count(), 3, "{declaration}");
        assert!(declaration.contains("writeonly"), "{declaration}");
        assert_eq!(
            declaration.matches("captures(none)").count(),
            4,
            "{declaration}"
        );
        // The function attributes print in an attribute group, not on the line.
        assert!(ir.contains("argmem: readwrite"), "{ir}");
        assert!(ir.contains("willreturn"), "{ir}");
    }

    fn compile_for_target(shape: VectorShape, body: HirExpr, simd: SimdCapabilities) -> String {
        let mut hir = HirProgram::new();
        hir.push_function(fn_returning(shape, body));
        let ctx = Context::new();
        let opts = CodegenOptions {
            simd,
            ..Default::default()
        };
        let module = compile_hir_to_module_with_meta_and_opts(
            &hir,
            &ctx,
            "fma_target",
            &StdlibMetadata::with_defaults(),
            opts,
        )
        .expect("fma must compile");
        module.verify().expect("fma IR must verify");
        module.ir_text()
    }

    fn with_fma() -> SimdCapabilities {
        SimdCapabilities::from_feature_string("+avx2,+fma")
    }

    /// A target that has FMA executes `llvm.fma` as one instruction, so the
    /// dispatched shape lowers inline and the trampoline never appears.
    #[test]
    fn test_lower_fma_registered_shape_on_an_fma_target_emits_the_inline_intrinsic() {
        let shape = VectorShape::new(VectorElem::F32, 8);
        let ir = compile_for_target(shape, fma_call(shape), with_fma());
        assert!(
            ir.contains("@llvm.fma.v8f32(<8 x float>"),
            "an FMA target must inline the intrinsic:\n{ir}"
        );
        assert!(
            !names_a_trampoline(&ir),
            "no trampoline is wanted where the target already fuses:\n{ir}"
        );
    }

    /// The control: the same shape for a target without FMA keeps the
    /// dispatched kernel, which is what lets a capable CPU use `vfmadd`.
    #[test]
    fn test_lower_fma_registered_shape_on_a_target_without_fma_keeps_the_trampoline() {
        let shape = VectorShape::new(VectorElem::F32, 8);
        let ir = compile_for_target(shape, fma_call(shape), SimdCapabilities::baseline());
        assert!(
            ir.contains(&format!("call void @{}", trampoline(shape))),
            "a target without FMA must keep the runtime kernel:\n{ir}"
        );
    }

    /// `f32x2` has no registered runtime kernel (only 4/8-lane f32 and
    /// 2/4-lane f64 are wired) — must fall back to the inline
    /// `llvm.fma.v2f32` intrinsic.
    #[test]
    fn test_lower_fma_unregistered_shape_emits_llvm_intrinsic() {
        let shape = VectorShape::new(VectorElem::F32, 2);
        let ir = compile(shape, fma_call(shape), "fma_intrinsic");
        assert!(
            ir.contains("@llvm.fma.v2f32(<2 x float>"),
            "an unregistered shape must inline llvm.fma with the exact intrinsic name:\n{ir}"
        );
        assert!(
            !names_a_trampoline(&ir),
            "no runtime trampoline symbol should appear for an unregistered shape:\n{ir}"
        );
    }

    /// `f64x2` IS registered — locks the other element kind's mangled
    /// trampoline symbol against a `f32`/`f64` mix-up in
    /// `symbol::simd_fma_symbol`.
    #[test]
    fn test_lower_fma_registered_f64_shape_uses_f64_trampoline_symbol() {
        let shape = VectorShape::new(VectorElem::F64, 2);
        let ir = compile(shape, fma_call(shape), "fma_f64_runtime");
        assert!(
            ir.contains(&format!("call void @{}", trampoline(shape))),
            "the f64x2 trampoline symbol must be exact:\n{ir}"
        );
    }

    /// `VectorOp::Fma` on an integer shape is rejected upstream by sema's
    /// E0718 check; if it reaches codegen anyway (a synthesised HIR site
    /// bypassing sema) the lowering must surface a typed internal error
    /// rather than emit nonsensical float IR over integer lanes.
    #[test]
    fn test_lower_fma_integer_shape_returns_internal_err() {
        let shape = VectorShape::new(VectorElem::I32, 4);
        let mut hir = HirProgram::new();
        hir.push_function(fn_returning(shape, fma_call(shape)));
        let ctx = Context::new();
        let errs = compile_hir_to_module(&hir, &ctx, "fma_int")
            .expect_err("an integer-element fma must be rejected");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed internal error, got {errs:?}"
        );
    }

    /// The trampoline takes three operands and writes one answer through memory.
    const FMA_MEMORY_SLOTS: usize = 4;

    fn fma_over(shape: VectorShape, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Fma,
                },
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn errors_of(shape: VectorShape, body: HirExpr) -> Vec<CodegenError> {
        let mut hir = HirProgram::new();
        hir.push_function(fn_returning(shape, body));
        let ctx = Context::new();
        compile_hir_to_module(&hir, &ctx, "fma_refused")
            .expect_err("a malformed fma must be refused")
    }

    /// An fma with two operands is refused before the missing one is read.
    #[test]
    fn test_lower_fma_with_two_operands_returns_internal_err() {
        let shape = VectorShape::new(VectorElem::F32, 4);
        let body = fma_over(
            shape,
            vec![
                splat(shape, scalar_lit(VectorElem::F32, 1.0)),
                splat(shape, scalar_lit(VectorElem::F32, 2.0)),
            ],
        );

        let errs = errors_of(shape, body);

        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed internal error, got {errs:?}"
        );
    }

    /// `f64x4` is the other four-lane shape wired to the dispatched kernels.
    #[test]
    fn test_lower_fma_registered_f64x4_shape_calls_its_trampoline() {
        let shape = VectorShape::new(VectorElem::F64, 4);
        let ir = compile(shape, fma_call(shape), "fma_f64x4_runtime");
        assert!(
            ir.contains(&format!("call void @{}", trampoline(shape))),
            "a registered f64x4 shape must call its trampoline:\n{ir}"
        );
    }

    /// Each operand and the answer need an address, so the runtime path
    /// allocates exactly that many slots, and they sit in the entry block.
    #[test]
    fn test_lower_fma_runtime_path_spills_through_four_entry_slots() {
        let shape = VectorShape::new(VectorElem::F32, 4);
        let ir = compile(shape, fma_call(shape), "fma_slots");
        let slot = format!("alloca <{} x float>", shape.lanes);
        assert_eq!(ir.matches(&slot).count(), FMA_MEMORY_SLOTS, "IR was:\n{ir}");
    }

    /// The trampoline takes each operand by address, so its declaration is four
    /// pointers rather than three vectors and an answer.
    #[test]
    fn test_lower_fma_runtime_trampoline_is_declared_over_four_pointers() {
        let shape = VectorShape::new(VectorElem::F32, 4);
        let ir = compile(shape, fma_call(shape), "fma_decl");
        let declaration = ir
            .lines()
            .find(|line| {
                line.starts_with("declare") && line.contains(&format!("@{}(", trampoline(shape)))
            })
            .expect("the trampoline is declared");
        let params = declaration
            .split_once('(')
            .and_then(|(_, rest)| rest.rsplit_once(')'))
            .map_or("", |(params, _)| params);
        assert_eq!(
            params
                .split(',')
                .filter(|p| p.trim_start().starts_with("ptr"))
                .count(),
            4,
            "the trampoline must take four pointers:\n{declaration}"
        );
    }

    /// An FMA target fuses double-precision lanes in one instruction too, so the
    /// f64 shape inlines the intrinsic.
    #[test]
    fn test_lower_fma_f64x2_on_an_fma_target_inlines_the_double_intrinsic() {
        let shape = VectorShape::new(VectorElem::F64, 2);
        let ir = compile_for_target(shape, fma_call(shape), with_fma());
        assert!(
            ir.contains("@llvm.fma.v2f64(<2 x double>"),
            "an FMA target must inline the f64 intrinsic:\n{ir}"
        );
        assert!(
            !names_a_trampoline(&ir),
            "no trampoline is wanted where the target already fuses:\n{ir}"
        );
    }

    /// A body marked an `x86-64-v3` copy fuses inline on a build without FMA:
    /// only a host with the unit enters it, and the copy exists for the
    /// instruction the build's own body lacks.
    #[test]
    fn test_lower_fma_v3_copy_inlines_the_intrinsic_on_a_build_without_fma() {
        let shape = VectorShape::new(VectorElem::F32, 8);
        let mut hir = HirProgram::new();
        let copy = hir.push_function(fn_returning(shape, fma_call(shape)));
        hir.set_x86_v3_copies([copy].into_iter().collect());
        let ctx = Context::new();
        let opts = CodegenOptions {
            simd: SimdCapabilities::baseline(),
            ..Default::default()
        };
        let module = compile_hir_to_module_with_meta_and_opts(
            &hir,
            &ctx,
            "fma_v3_copy",
            &StdlibMetadata::with_defaults(),
            opts,
        )
        .expect("a v3 copy must compile");
        module.verify().expect("the copy's IR must verify");
        let ir = module.ir_text();
        assert!(
            ir.contains("@llvm.fma.v8f32(<8 x float>"),
            "a v3 copy must fuse inline whatever the build level:\n{ir}"
        );
        assert!(
            !names_a_trampoline(&ir),
            "the copy must not fall back to the build's runtime kernel:\n{ir}"
        );
    }
}
