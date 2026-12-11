//! `__string_clone(s)` — the container element acquisition, emitted as IR.
//!
//! A container acquires its own reference to every element it stores. A
//! `string` carries no refcount to share, so the acquisition is a copy of the
//! payload, which sema emits at the container mutator's **call site**
//! (`hir_passes::string_acquire`); codegen transcribes that call and chooses
//! *how*.
//!
//! ## Why inline rather than a call
//!
//! One call to the `axle_string_clone` staticlib symbol is an **opaque
//! barrier**: no LTO across `libaxle_runtime.a`, so every register spills
//! around it and alias analysis learns nothing about the fresh buffer. Rust's
//! `String::clone` is a `malloc` + `memcpy` LLVM sees through; inlining makes
//! ours the same. The copy is most of what separates a `HashMap<string, i64>`
//! from one on an `i64` key (hash, compare, copy, the displaced payload's
//! free), and none of the surrounding work folds against an opaque call.
//!
//! ## Shape
//!
//! ```text
//! entry: src null?            -> slow   (cold: the OOM sentinel, see below)
//! hdr:   len = header & ~TAG; len <= STRING_MAX_PAYLOAD_BYTES? -> fast : slow
//! fast:  base = malloc(STRING_HEADER_SIZE + len + 1); base != null? -> copy : slow
//! copy:  store len at base; memcpy(base + HEADER, src, len); NUL at + len
//! slow:  call axle_string_clone(src)
//! done:  phi [copy, slow]
//! ```
//!
//! The three cold edges converge on the **runtime shim**, which owns the
//! out-of-memory contract (`AxleString::build` raises `IllegalStateException`
//! and returns the null sentinel); reproducing it in IR would give it two
//! owners. The inline path handles only what it can handle exactly.
//!
//! ## The three guards
//!
//! * **Null source.** A `string` is non-nullable, but the OOM sentinel is an
//!   out-of-band null; the shim tests for it, so the inline path must, or an
//!   upstream allocation failure becomes a fault at `src - 8`.
//! * **Payload ceiling.** [`STRING_MAX_PAYLOAD_BYTES`] is the bound
//!   `alloc_string_uninit` applies. Without it `len + HEADER + 1` can wrap to a
//!   small request `malloc` grants and the `memcpy` overruns.
//! * **`malloc` returning null.** The array path skips this, since a failed
//!   array allocation faults on first write. Here the runtime *raises*, so the
//!   test keeps an OOM an exception rather than a segfault.
//!
//! ## One layout, two transcribers
//!
//! Codegen *writes* a string header here and reads one in
//! `builtins::strings::lower_string_byte_len`; both take their constants from
//! `axle_common::limits`, and the runtime's `HEADER` is defined as
//! [`STRING_HEADER_SIZE`]. The end-to-end lock is
//! `compile_pass/ownership/*_clones_its_string_*`, which reads the copy back
//! through the *runtime's* `axle_string_byte_len`.
//!
//! A cloned literal loses [`STRING_STATIC_LEN_TAG`]: the copy is on the heap and
//! releasable, and keeping the tag would make `axle_string_free` a silent no-op
//! on it.

use axle_common::abi::symbol;
use axle_common::limits::{
    STRING_ALLOC_OVERHEAD_BYTES, STRING_HEADER_SIZE, STRING_MAX_PAYLOAD_BYTES,
    STRING_STATIC_LEN_TAG,
};
use axle_common::IntBits;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_llvm_kernel::ir::{Cond, Int, Pointer, Value};
use axle_codegen_llvm_kernel::regions::{FastPath, FastPathLabels};
use axle_codegen_llvm_kernel::widths::SignFill;
use axle_codegen_llvm_kernel::{annotate, downcast};

use crate::error::{msg, CodegenError};
use crate::labels;
use crate::mem::ObjectHeaders;
use crate::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::ProgramCodegen;

/// `__string_clone(s) : string` — copy `s`'s payload into a fresh owned buffer.
///
/// The three preconditions are stated here, not inside the steps: they *are*
/// the shape.
pub(super) fn lower_string_clone<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let src = cg.lower_expr(&args[0])?;
    let src = downcast::expect_ptr(src, msg::STRING_CLONE_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER)?;

    // Every failed precondition lands on the shim, named once here.
    let path = FastPath::open(
        &cg.ir(),
        FastPathLabels {
            fallback: labels::LL_STR_CLONE_SLOW_BB,
            join: labels::LL_STR_CLONE_DONE_BB,
        },
    )?;

    let non_null = cg.ir().is_not_null(src, labels::LL_STR_CLONE_GOT)?;
    cold_guard(cg, &path, non_null, labels::LL_STR_CLONE_HDR_BB)?;

    let len = read_masked_len(cg, src)?;
    let fits = fits_ceiling(cg, len)?;
    cold_guard(cg, &path, fits, labels::LL_STR_CLONE_FAST_BB)?;

    let base = alloc_buffer(cg, len)?;
    let got = cg.ir().is_not_null(base, labels::LL_STR_CLONE_ALLOCATED)?;
    cold_guard(cg, &path, got, labels::LL_STR_CLONE_COPY_BB)?;

    let copied = write_copy(cg, src, base, len)?;

    let path = path.otherwise(&cg.ir(), Some(copied.into()))?;
    let from_shim = call_shim(cg, src)?;

    let ptr_ty = cg.pointer_type();
    Ok(path.seal(
        &cg.ir(),
        ptr_ty.into(),
        Some(from_shim.into()),
        labels::LL_STR_CLONE_PHI,
    )?)
}

/// One precondition of the hot path: `cond` must hold to continue in `next`,
/// else the shim runs. All three are phrased positively, so the cold edge is
/// the false one, which the flipped profile says.
fn cold_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    path: &FastPath<'ctx>,
    cond: Cond<'ctx>,
    next: &str,
) -> Result<(), CodegenError> {
    let branch = path.require(&cg.ir(), cond, next)?;
    branch_weights::attach_flipped(cg.md(), branch, BranchProfile::RuntimeErrorGuard)
}

/// `hdr`: the payload length, with the static-literal tag masked off.
///
/// The clone is a heap buffer, so it must carry a plain length both to copy the
/// right number of bytes and to be releasable.
fn read_masked_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    src: Pointer<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let header_ptr = cg.ir().string_len_field(src, labels::LL_STR_CLONE_HDR)?;
    let raw = cg.ir().load_int_at(header_ptr, labels::LL_STR_CLONE_RAW)?;

    // The mask's width is the value's, which is the slot's — see
    // `strings::lower_string_byte_len`, which masks the same header.
    let mask = cg
        .ir()
        .const_bits(raw.repr(), !STRING_STATIC_LEN_TAG, SignFill::Zeroed);
    Ok(cg.ir().and(raw, mask, labels::LL_STR_CLONE_LEN)?)
}

/// `len <= STRING_MAX_PAYLOAD_BYTES` — the same bound `alloc_string_uninit`
/// applies, read from the one place it is written.
fn fits_ceiling<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    len: Int<'ctx>,
) -> Result<Cond<'ctx>, CodegenError> {
    let ceiling = cg
        .types()
        .int(IntBits::B64)
        .const_bits(STRING_MAX_PAYLOAD_BYTES, SignFill::Zeroed);
    Ok(cg.ir().int_compare(
        IntCmp::unsigned(OrderRel::Le),
        len,
        ceiling,
        labels::LL_STR_CLONE_FITS,
    )?)
}

/// `fast`: take `HEADER + len + 1` bytes from the string-buffer recycler.
fn alloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    len: Int<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);

    // The ceiling check above is what makes this add non-wrapping.
    //
    // The overhead comes from the shared table, not a local sum: this total
    // *is* the recycler's size class, and `axle_string_free` derives the same
    // from the length header — a one-byte disagreement misfiles boundary lengths.
    let overhead = i64_ty.const_bits(STRING_ALLOC_OVERHEAD_BYTES, SignFill::Zeroed);
    let total = cg.ir().int_add(len, overhead, labels::LL_STR_CLONE_TOTAL)?;

    // The allocator attributes are stamped rather than inherited from libc's
    // `malloc`: the result must stay *known not to alias anything live*, which is
    // what the copy is optimised against. `RuntimeCall` is deliberately avoided —
    // it flushes the arena cursor before every call.
    let pool_alloc = cg.declare_runtime(symbol::STRING_POOL_ALLOC)?;
    annotate::apply_allocator_attrs(cg.types(), pool_alloc)?;

    let site = cg.ir().call(
        pool_alloc,
        &CallArgs::new().and(total),
        labels::LL_STR_CLONE_BASE,
    )?;
    Ok(downcast::expect_ptr(
        cg.call_basic_value(site, msg::MALLOC_RETURNED_NO_VALUE)?,
        msg::THE_STRING_POOL_ALLOCATOR_RETURNS_A_POINTER,
    )?)
}

/// `copy`: the length header, the payload and the terminating NUL. Answers the
/// data pointer — the payload, one header past `base`.
fn write_copy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    src: Pointer<'ctx>,
    base: Pointer<'ctx>,
    len: Int<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    // Untagged — see the module doc on the literal case.
    cg.ir().store(base, len)?;

    let header_bytes = cg
        .types()
        .int(IntBits::B64)
        .const_bits(STRING_HEADER_SIZE, SignFill::Zeroed);

    // SAFETY: the allocation of `HEADER + len + 1` returned non-null on this
    // edge, so `base + HEADER` and `base + HEADER + len` are both inside that
    // one allocation — `byte_gep`'s in-allocation obligation. Byte-granular
    // stepping is what this is, so the kernel's `byte_gep` says it rather than
    // an `i8` element GEP saying it by coincidence.
    let data = unsafe {
        cg.ir()
            .byte_gep(base, header_bytes, labels::LL_STR_CLONE_DATA)?
    };

    // Byte alignment on both sides: a literal source is a module global of
    // unknown alignment, and claiming more than one byte would be a promise
    // neither side makes. LLVM still widens the copy itself.
    cg.memcpy_buffer(data, 1, src, 1, len)?;

    // SAFETY: as above — `data + len` is the NUL slot inside the same
    // allocation, one byte before its end.
    let end = unsafe { cg.ir().byte_gep(data, len, labels::LL_STR_CLONE_END)? };

    // The trailing NUL keeps the payload usable as a C string, exactly as
    // `alloc_string_uninit` writes it.
    cg.ir()
        .store(end, cg.types().int(IntBits::B8).const_zero())?;

    Ok(data)
}

/// `slow`: hand the whole job to the runtime shim, which owns the
/// out-of-memory contract and is null-safe on its source.
///
/// The builder is already there — the region positions it at its fallback the
/// moment the hot path is sealed.
fn call_shim<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    src: Pointer<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let clone_fn = cg.declare_runtime(symbol::STRING_CLONE)?;

    let site = cg.ir().call(
        clone_fn,
        &CallArgs::new().and(src),
        labels::LL_STR_CLONE_CALL,
    )?;
    Ok(downcast::expect_ptr(
        cg.call_basic_value(site, msg::STRING_CLONE_NO_VALUE)?,
        msg::AXLE_STRING_CLONE_RETURNS_A_POINTER,
    )?)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_common::limits;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{BuiltinId, HirNodeId, ParamId, StringId};
    use axle_hir_core::tables::builtins;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;
    use crate::labels;

    fn sp() -> Span {
        Span::dummy()
    }

    /// `fn f(s : string) : string { return __string_clone(arg); }` over a
    /// program whose interned string table holds `"AB"`, returning the emitted
    /// IR text.
    ///
    /// The function takes a `string` parameter so a test can hand the clone a
    /// source LLVM cannot fold: a literal source is provably non-null, so the
    /// null guard collapses to `br i1 true` — correct, and invisible. A real
    /// acquisition site reads a parameter, which is exactly what
    /// `element_reclaim::store_disposition` matches on.
    fn compile_clone_of(arg: HirExpr) -> Result<String, ()> {
        let id = builtins::id_for(fn_name::STRING_CLONE)
            .expect("the __string_clone builtin must resolve to an id")
            .0;
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Builtin(BuiltinId::new(id)),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        let mut hir = HirProgram::new();
        hir.strings.push("AB".into());
        hir.push_function(HirFunction {
            name: "f".into(),
            params: vec![axle_hir::program::HirParameter {
                id: ParamId::new(0),
                name: "s".into(),
                ty: HirType::String,
                ..Default::default()
            }],
            return_type: HirType::String,
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        });
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").map_err(|_| ())?;
        module.verify().expect("emitted IR must verify");
        Ok(module.ir_text())
    }

    /// The `string` parameter — an unfoldable source, so every guard the
    /// lowering emits stays observable in the IR.
    fn param_source() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    /// A literal source — provably non-null, so the null guard folds away.
    fn literal() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        )
    }

    /// The copy is emitted **inline**: the masked header read, a direct call to
    /// the string-buffer recycler for `header + len + 1`, an `llvm.memcpy` and
    /// the terminating NUL. Each assertion names a different way the copy would
    /// be wrong.
    ///
    /// The allocation is the whole point of the module — reaching it through
    /// the opaque `axle_string_clone` shim instead would make the clone a
    /// barrier. What matters is not *which* allocator it is but that the call
    /// carries the allocator attributes, since that is what tells LLVM the
    /// result aliases nothing live and lets the `memcpy` below be optimised
    /// against it. So the symbol and the attribute are both asserted: the
    /// symbol because a swap must be deliberate, the attribute because a swap
    /// that dropped it would keep the call and lose the reason for it.
    #[test]
    fn test_string_clone_emits_an_inline_masked_read_pool_alloc_memcpy_and_nul() {
        let ir = compile_clone_of(literal()).expect("the clone lowering must compile");
        // `!STRING_STATIC_LEN_TAG` == `i64::MAX` — the tag must be masked off,
        // or a cloned literal's copy is unfreeable (leak) and its length wrong.
        assert!(
            ir.contains("and i64 %str.clone.hdr.raw, 9223372036854775807"),
            "the clone must mask the static-literal tag off the length — IR:\n{ir}"
        );
        assert!(
            ir.contains("call ptr @axle_string_pool_alloc"),
            "the allocation must be the string-buffer recycler, called directly \
             rather than through the opaque shim — both ends of a string buffer \
             key the same size classes, and a `malloc` here would hand \
             `axle_string_free` a block the pool never sized — IR:\n{ir}"
        );
        assert!(
            ir.contains("declare noalias ptr @axle_string_pool_alloc"),
            "the allocation must carry the allocator attributes it no longer \
             inherits from libc's `malloc` declaration: without `noalias` LLVM \
             cannot know the result aliases nothing live, and the copy below \
             loses the optimisation this whole path exists for — IR:\n{ir}"
        );
        // Asserted against the shared constant, not a literal: it *is* the size
        // class the release keys on. A wrong overhead still allocates and copies
        // — it only misfiles the lengths straddling a class boundary.
        let total = format!(
            "%{} = add i64 %{}, {}",
            labels::LL_STR_CLONE_TOTAL,
            labels::LL_STR_CLONE_LEN,
            limits::STRING_ALLOC_OVERHEAD_BYTES,
        );
        assert!(
            ir.contains(&total),
            "the allocated total must be the payload plus the shared string \
             overhead, the same value `axle_string_free` recomputes to key the \
             release - expected `{total}` - IR:\n{ir}"
        );
        assert!(
            ir.contains("llvm.memcpy"),
            "the payload must be copied with an intrinsic memcpy — IR:\n{ir}"
        );
        assert!(
            ir.contains("store i8 0, ptr %str.clone.end"),
            "the copy must write the trailing NUL that keeps the payload a \
             valid C string — IR:\n{ir}"
        );
    }

    /// The three cold edges — null source, payload past the ceiling, `malloc`
    /// returning null — must all still reach `axle_string_clone`. That shim
    /// owns the out-of-memory contract (it raises and returns the null
    /// sentinel); a fast path that handled those cases itself would either
    /// duplicate the contract or turn a raised exception into a fault.
    #[test]
    fn test_string_clone_keeps_the_runtime_shim_on_every_cold_edge() {
        let ir = compile_clone_of(param_source()).expect("the clone lowering must compile");
        assert!(
            ir.contains("@axle_string_clone"),
            "the cold fallback to the runtime shim must remain — IR:\n{ir}"
        );
        for edge in ["str.clone.got", "str.clone.fits", "str.clone.allocated"] {
            assert!(
                ir.contains(edge),
                "the `{edge}` guard must be emitted — dropping it makes an OOM \
                 or a corrupt header a fault instead of an exception — IR:\n{ir}"
            );
        }
        assert!(
            ir.contains("str.clone.slow"),
            "the cold edges must converge on one slow block — IR:\n{ir}"
        );
    }

    /// Error case: a non-pointer source must surface a typed error
    /// rather than panic inside `downcast::expect_ptr`.
    #[test]
    fn test_string_clone_non_pointer_source_errors() {
        let bad = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        );
        assert!(
            compile_clone_of(bad).is_err(),
            "__string_clone with a non-pointer source must error, not panic"
        );
    }

    /// The IR line that defines `%name`, so an assertion reads one instruction
    /// instead of searching the whole function.
    fn defining_line<'a>(ir: &'a str, name: &str) -> &'a str {
        let prefix = format!("%{name} = ");
        ir.lines()
            .find(|line| line.trim_start().starts_with(&prefix))
            .unwrap_or_default()
    }

    /// The header records the masked length: a cloned literal's copy must be a
    /// plain heap string of the length it holds, not of the tagged header word.
    #[test]
    fn test_string_clone_copy_stores_the_masked_length_into_the_header() {
        let ir = compile_clone_of(param_source()).expect("the clone lowering must compile");
        let store = format!(
            "store i64 %{}, ptr %{}",
            labels::LL_STR_CLONE_LEN,
            labels::LL_STR_CLONE_BASE
        );
        assert!(
            ir.contains(&store),
            "the copy must store the masked length into the header — IR:\n{ir}"
        );
    }

    /// The payload ceiling is the bound the allocator applies, so the sum with the
    /// header and the terminator cannot wrap.
    #[test]
    fn test_string_clone_ceiling_is_the_allocator_payload_bound() {
        let ir = compile_clone_of(param_source()).expect("the clone lowering must compile");
        let ceiling = format!(
            "%{} = icmp ule i64 %{}, {}",
            labels::LL_STR_CLONE_FITS,
            labels::LL_STR_CLONE_LEN,
            limits::STRING_MAX_PAYLOAD_BYTES
        );
        assert!(
            ir.contains(&ceiling),
            "the ceiling must be the shared payload bound, unsigned — IR:\n{ir}"
        );
    }

    /// The ceiling is tested before the sum is formed: an add ahead of the check
    /// is the wrap the check exists to prevent.
    #[test]
    fn test_string_clone_ceiling_guard_precedes_the_allocation() {
        let ir = compile_clone_of(param_source()).expect("the clone lowering must compile");
        let guard = ir
            .find(&format!("%{} = icmp", labels::LL_STR_CLONE_FITS))
            .expect("the ceiling compare must be emitted");
        let total = ir
            .find(&format!("%{} = add", labels::LL_STR_CLONE_TOTAL))
            .expect("the allocated total must be emitted");
        assert!(
            guard < total,
            "the ceiling must guard the add, not follow it — IR:\n{ir}"
        );
    }

    /// The payload starts one header past the allocation, so the copy never lands
    /// on the length word.
    #[test]
    fn test_string_clone_payload_starts_one_header_past_the_base() {
        let ir = compile_clone_of(param_source()).expect("the clone lowering must compile");
        let data = defining_line(&ir, labels::LL_STR_CLONE_DATA);
        assert!(
            data.contains(&format!(
                "ptr %{}, i64 {}",
                labels::LL_STR_CLONE_BASE,
                limits::STRING_HEADER_SIZE
            )),
            "the payload must sit one header past the base — line `{data}` — IR:\n{ir}"
        );
    }

    /// The copy writes into the payload slot, not over the header.
    #[test]
    fn test_string_clone_memcpy_writes_the_payload_slot_from_the_source() {
        let ir = compile_clone_of(param_source()).expect("the clone lowering must compile");
        let copy = ir
            .lines()
            .find(|line| line.contains("call ") && line.contains("@llvm.memcpy"))
            .unwrap_or_default();
        assert!(
            copy.contains(&format!("%{}", labels::LL_STR_CLONE_DATA)),
            "the memcpy must write the payload slot — line `{copy}`"
        );
        assert!(
            copy.contains(&format!("%{}", labels::LL_STR_CLONE_LEN)),
            "the memcpy must copy the masked length — line `{copy}`"
        );
    }

    /// The NUL slot is the byte just past the payload, which keeps the string a
    /// valid C string.
    #[test]
    fn test_string_clone_nul_slot_is_the_byte_after_the_payload() {
        let ir = compile_clone_of(param_source()).expect("the clone lowering must compile");
        let end = defining_line(&ir, labels::LL_STR_CLONE_END);
        assert!(
            end.contains(&format!(
                "ptr %{}, i64 %{}",
                labels::LL_STR_CLONE_DATA,
                labels::LL_STR_CLONE_LEN
            )),
            "the NUL slot must be payload plus length — line `{end}` — IR:\n{ir}"
        );
    }

    /// The copied pointer and the shim's answer meet in one phi, the value the
    /// caller reads.
    #[test]
    fn test_string_clone_result_joins_the_copy_and_the_shim_in_a_phi() {
        let ir = compile_clone_of(param_source()).expect("the clone lowering must compile");
        let phi = defining_line(&ir, labels::LL_STR_CLONE_PHI);
        assert!(phi.contains("phi ptr"), "line `{phi}` — IR:\n{ir}");
        assert!(
            phi.contains(&format!("%{}", labels::LL_STR_CLONE_DATA)),
            "the phi must carry the copied payload — line `{phi}`"
        );
        assert!(
            phi.contains(&format!("%{}", labels::LL_STR_CLONE_CALL)),
            "the phi must carry the shim's result — line `{phi}`"
        );
    }

    /// A provably non-null source drops the null guard: the compare folds, so no
    /// instruction under that name is emitted.
    #[test]
    fn test_string_clone_literal_source_folds_away_the_null_guard() {
        let ir = compile_clone_of(literal()).expect("the clone lowering must compile");
        assert!(
            defining_line(&ir, labels::LL_STR_CLONE_GOT).is_empty(),
            "a literal is never null, so its guard must fold — IR:\n{ir}"
        );
    }
}
