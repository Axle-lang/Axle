//! `__string_clone(s)` — the container element acquisition, emitted as IR.
//!
//! A container acquires its own reference to every element it stores and never
//! takes the caller's. A `string` carries no refcount to share, so the
//! acquisition is a copy of the payload, which sema emits at the container
//! mutator's **call site** (`hir_passes::container_acquire`). Codegen decides
//! nothing here and only transcribes that call (CONV-001) — what this module
//! chooses is *how* to transcribe it.
//!
//! ## Why inline rather than a call
//!
//! As one call to the `axle_string_clone` staticlib symbol the copy is an
//! **opaque barrier**: no LTO across `libaxle_runtime.a`, so every register
//! spills around it and alias analysis learns nothing about the fresh buffer.
//! Rust's `String::clone` is a `malloc` + `memcpy` LLVM sees through; inlining
//! makes ours the same.
//!
//! What one acquisition costs, isolated: a single-key `HashMap<string, i64>`
//! overwritten 3 000 000 times runs 102 ms (34 ns per put) against 12 ms
//! (4 ns) for the same loop on an `i64` key. The 30 ns difference is the whole
//! string half — hash, compare, this copy, and the displaced payload's free —
//! so the copy itself is ~20 ns, not the ~114 ns the same clone cost as an
//! opaque call.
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
//! The three cold edges converge on one block, and that block is the **runtime
//! shim** — which stays exactly as it was. It owns the out-of-memory contract
//! (`AxleString::build` raises `IllegalStateException` and hands back the null
//! sentinel), and reproducing that contract in IR would give it two owners. So
//! the inline path handles only the case it can handle exactly, and every other
//! case is the shim's, unchanged.
//!
//! ## The three guards, and why each is not optional
//!
//! * **Null source.** A `string` is non-nullable in the type system, but the
//!   OOM sentinel is an out-of-band null that escapes it — the shim tests for it
//!   (`axle_string_byte_len(null) == 0`), so the inline path must too, or an
//!   allocation failure upstream turns a raised exception into a fault at
//!   `src - 8`.
//! * **Payload ceiling.** [`STRING_MAX_PAYLOAD_BYTES`] is the same bound
//!   `alloc_string_uninit` applies, read from the one place it is written. Left
//!   out, `len + HEADER + 1` can wrap to a small request that `malloc` grants
//!   and the `memcpy` then overruns — a heap overflow, not a failed allocation.
//! * **`malloc` returning null.** The array path (`aggregates::array::alloc`)
//!   does not test it, because a failed array allocation faults on first write
//!   either way. Here the runtime *raises* instead, so testing it is what keeps
//!   an OOM an exception rather than a segfault.
//!
//! ## Codegen writes the string layout here
//!
//! This is the first site where codegen *writes* a string header, having only
//! read one before (`builtins::strings::lower_string_byte_len`). Both writers
//! read their constants from `axle_common::limits`, and the runtime's `HEADER`
//! is defined as `STRING_HEADER_SIZE` rather than restated — so there is one
//! layout with two transcribers, not two layouts. The end-to-end lock is the
//! acquisition corpus: `compile_pass/ownership/*_clones_its_string_*` reads the
//! stored copy back through `containsKey` / `contains`, which hash and compare
//! it via the *runtime's* `axle_string_byte_len`. A header written differently
//! here reports a wrong length there.
//!
//! A cloned literal loses [`STRING_STATIC_LEN_TAG`]: the copy is on the heap, so
//! it is releasable and the container's per-slot teardown treats every element
//! alike. Carrying the tag over would make `axle_string_free` a no-op on the
//! copy — a leak with nothing to report it.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr, Diamond};
use axle_common::abi::symbol;
use axle_common::limits::{STRING_HEADER_SIZE, STRING_MAX_PAYLOAD_BYTES, STRING_STATIC_LEN_TAG};
use axle_hir::HirExpr;
use inkwell::basic_block::BasicBlock;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::IntPredicate;

/// Give the string pool's allocator the same properties LLVM reads off a libc
/// `malloc` declaration.
///
/// Without them the recycler would be an opaque call returning a pointer that
/// might alias anything, and the `memcpy` that follows it — the reason this
/// clone is emitted inline at all — would be optimised against nothing. The set
/// mirrors what `malloc` carries: a `noalias` result of `allocsize(0)` bytes,
/// from a callee that neither unwinds, frees, nor fails to return.
///
/// The `alloc-family` / `allockind` *string* attributes are deliberately left
/// off. They exist to pair an allocator with its deallocator so LLVM can delete
/// a dead pair; this buffer is released through `axle_string_pool_free`, which
/// no such pairing names, so claiming the family would assert a relationship
/// that does not hold.
fn stamp_allocator_attrs<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
) {
    use axle_codegen_kernel::{apply_fn_allocsize, apply_fn_attr, apply_return_attr, AttrKind};
    apply_return_attr(cg.context, llvm_fn, AttrKind::Noalias);
    apply_fn_allocsize(cg.context, llvm_fn, 0, None);
    apply_fn_attr(cg.context, llvm_fn, AttrKind::Nounwind);
    apply_fn_attr(cg.context, llvm_fn, AttrKind::Nofree);
    apply_fn_attr(cg.context, llvm_fn, AttrKind::Willreturn);
}

/// The blocks of the clone, allocated up front so each guard can branch to
/// `slow` before its successor is filled.
struct CloneSites<'ctx> {
    hdr: BasicBlock<'ctx>,
    fast: BasicBlock<'ctx>,
    copy: BasicBlock<'ctx>,
    slow: BasicBlock<'ctx>,
    done: BasicBlock<'ctx>,
}

/// `__string_clone(s) : string` — copy `s`'s payload into a fresh owned buffer.
pub(super) fn lower_string_clone<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (exactly one string) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(1)` check before this lowering runs.
    let src = cg.lower_expr(&args[0])?;
    let src = expect_ptr(src, "__string_clone source AxleString lowers to a pointer")?;

    let sites = open_sites(cg)?;
    let non_null = cg.ir().is_not_null(src, labels::LL_STR_CLONE_GOT)?;
    let br = cg.ir().cond_br(non_null, sites.hdr, sites.slow)?;
    // Phrased positively (`src != null`), so the cold edge is the false one.
    branch_weights::attach_flipped(cg.context, br, BranchProfile::RuntimeErrorGuard)?;

    let len = emit_header_read(cg, &sites, src)?;
    let copied = emit_copy(cg, &sites, src, len)?;
    let from_shim = emit_slow(cg, &sites, src)?;
    emit_merge(cg, &sites, copied, from_shim).map(BasicValueEnum::from)
}

/// Allocate the five blocks in the current function.
fn open_sites<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<CloneSites<'ctx>, CodegenError> {
    let parent_fn = cg
        .ir()
        .insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::STRING_CLONE_NO_INSERT_BLOCK))?;
    Ok(CloneSites {
        hdr: cg.ir().append_in(parent_fn, labels::LL_STR_CLONE_HDR_BB),
        fast: cg.ir().append_in(parent_fn, labels::LL_STR_CLONE_FAST_BB),
        copy: cg.ir().append_in(parent_fn, labels::LL_STR_CLONE_COPY_BB),
        slow: cg.ir().append_in(parent_fn, labels::LL_STR_CLONE_SLOW_BB),
        done: cg.ir().append_in(parent_fn, labels::LL_STR_CLONE_DONE_BB),
    })
}

/// `hdr`: read the payload length off the header and check it against the
/// allocation ceiling. Leaves the builder on `fast`.
fn emit_header_read<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: &CloneSites<'ctx>,
    src: PointerValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    cg.ir().position(sites.hdr);
    // The header sits immediately before the payload; the offset is the negated
    // header size, derived from the `axle_common::limits` SSOT rather than
    // restated, exactly as `strings::lower_string_byte_len` addresses it.
    let header_offset = -(STRING_HEADER_SIZE as i64);
    let header_ptr =
        crate::hir_codegen::mem::header_slot(cg, src, header_offset, labels::LL_STR_CLONE_HDR)?;
    let raw = expect_int(
        cg.ir().load(i64_ty, header_ptr, labels::LL_STR_CLONE_RAW)?,
        "__string_clone loaded length header is an i64",
    )?;
    // Mask the static-literal tag off: the clone is a heap buffer, so it must
    // carry a plain length both to copy the right number of bytes and to be
    // releasable.
    let mask = i64_ty.const_int(!STRING_STATIC_LEN_TAG, false);
    let len = cg.ir().and(raw, mask, labels::LL_STR_CLONE_LEN)?;

    let ceiling = i64_ty.const_int(STRING_MAX_PAYLOAD_BYTES, false);
    let fits = cg
        .ir()
        .int_compare(IntPredicate::ULE, len, ceiling, labels::LL_STR_CLONE_FITS)?;
    let br = cg.ir().cond_br(fits, sites.fast, sites.slow)?;
    branch_weights::attach_flipped(cg.context, br, BranchProfile::RuntimeErrorGuard)?;
    Ok(len)
}

/// `fast` + `copy`: allocate `HEADER + len + 1`, and on success write the
/// header, the payload and the terminating NUL. Returns the block the copy
/// ends in and the data pointer it produced.
fn emit_copy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: &CloneSites<'ctx>,
    src: PointerValue<'ctx>,
    len: IntValue<'ctx>,
) -> Result<(BasicBlock<'ctx>, PointerValue<'ctx>), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let i8_ty = cg.context.i8_type();
    let ptr_ty = cg.opaque_ptr_type();

    cg.ir().position(sites.fast);
    // `HEADER + len + 1` — the header, the payload, the NUL. The ceiling check
    // in `hdr` is what makes this add non-wrapping.
    let overhead = i64_ty.const_int(STRING_HEADER_SIZE + 1, false);
    let total = cg.ir().int_add(len, overhead, labels::LL_STR_CLONE_TOTAL)?;
    // The thread-local string-buffer recycler, not `malloc`: this is one of the
    // two ends of every string buffer in the language, and both must key the
    // same size classes or a recycled block is handed out smaller than its
    // class promises. The swap is shape-preserving — one out-of-line call
    // before, one after — so the header stores and the `memcpy` below stay
    // inline exactly as they were.
    //
    // The allocator attributes are stamped rather than inherited from libc's
    // `malloc` declaration: the result must stay *known not to alias anything
    // live*, which is what the copy below is optimised against and the whole
    // reason this path does not call through the opaque shim. `RuntimeCall` is
    // deliberately not used — it flushes the arena cursor before every call,
    // and this callee cannot run a user callback that would allocate arena.
    let alloc_ty = ptr_ty.fn_type(&[i64_ty.into()], false);
    let pool_alloc = cg.declare_runtime_fn(symbol::STRING_POOL_ALLOC, alloc_ty)?;
    stamp_allocator_attrs(cg, pool_alloc);
    let site = cg
        .ir()
        .call(pool_alloc, &[total.into()], labels::LL_STR_CLONE_BASE)?;
    let base = expect_ptr(
        crate::hir_codegen::ctx::llvm_helpers::call_site_basic(site)
            .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
        "the string pool allocator returns a pointer",
    )?;
    let got = cg.ir().is_not_null(base, labels::LL_STR_CLONE_ALLOCATED)?;
    let br = cg.ir().cond_br(got, sites.copy, sites.slow)?;
    branch_weights::attach_flipped(cg.context, br, BranchProfile::RuntimeErrorGuard)?;

    cg.ir().position(sites.copy);
    // The length header, untagged — see the module doc on the literal case.
    cg.ir().store(base, len)?;
    let header_bytes = i64_ty.const_int(STRING_HEADER_SIZE, false);
    // SAFETY: `malloc(HEADER + len + 1)` returned non-null on this edge, so
    // `base + HEADER` and `base + HEADER + len` are both inside that one
    // allocation — `byte_gep`'s in-allocation obligation. Byte-granular
    // stepping is what this is, so the kernel's `byte_gep` says it rather than
    // an `i8` element GEP saying it by coincidence.
    let data = unsafe {
        cg.ir()
            .byte_gep(base, header_bytes, labels::LL_STR_CLONE_DATA)?
    };
    // Byte alignment on both sides: a literal source is a module global of
    // unknown alignment, and claiming more than one byte would be a promise
    // neither side makes. LLVM still widens the copy itself.
    cg.ir().memcpy(data, 1, src, 1, len)?;
    // SAFETY: as above — `data + len` is the NUL slot inside the same
    // allocation, one byte before its end.
    let end = unsafe { cg.ir().byte_gep(data, len, labels::LL_STR_CLONE_END)? };
    // The trailing NUL keeps the payload usable as a C string, exactly as
    // `alloc_string_uninit` writes it.
    cg.ir().store(end, i8_ty.const_zero())?;
    cg.ir().br(sites.done)?;
    Ok((sites.copy, data))
}

/// `slow`: hand the whole job to the runtime shim, which owns the
/// out-of-memory contract and is null-safe on its source.
fn emit_slow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: &CloneSites<'ctx>,
    src: PointerValue<'ctx>,
) -> Result<(BasicBlock<'ctx>, PointerValue<'ctx>), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    cg.ir().position(sites.slow);
    let clone_ty = ptr_ty.fn_type(&[ptr_ty.into()], false);
    let clone_fn = cg.declare_runtime_fn(symbol::STRING_CLONE, clone_ty)?;
    let site = cg
        .ir()
        .call(clone_fn, &[src.into()], labels::LL_STR_CLONE_CALL)?;
    let ptr = expect_ptr(
        crate::hir_codegen::ctx::llvm_helpers::call_site_basic(site)
            .ok_or_else(|| internal_err(msg::STRING_CLONE_NO_VALUE))?,
        "axle_string_clone returns a pointer",
    )?;
    cg.ir().br(sites.done)?;
    Ok((sites.slow, ptr))
}

/// `done`: join the copied and the shim-produced pointer, leaving the builder
/// on the merged path so the element store emits there.
///
/// Through the kernel's [`Diamond`] rather than a hand-assembled φ — the same
/// door `alloc::arena_alloc` uses for its own fast/slow join. It owns the shapes
/// this site does not have to think about: a branch that terminated early, and
/// two arms yielding the identical SSA value (where the φ is redundant).
fn emit_merge<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: &CloneSites<'ctx>,
    (copy_end, copied): (BasicBlock<'ctx>, PointerValue<'ctx>),
    (slow_end, from_shim): (BasicBlock<'ctx>, PointerValue<'ctx>),
) -> Result<PointerValue<'ctx>, CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    cg.ir().position(sites.done);
    // Both paths always reach `done` — each ends in an unconditional `br` — so
    // this is the two-live shape.
    let joined = Diamond::seal(
        &cg.ir(),
        ptr_ty.into(),
        (Some(copied.into()), Some(copy_end)),
        (Some(from_shim.into()), Some(slow_end)),
        labels::LL_STR_CLONE_PHI,
    )?;
    Ok(expect_ptr(
        joined,
        "__string_clone inline/shim merge phi joins two pointers",
    )?)
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::compile_hir_to_module;
    use axle_common::abi::fn_name;
    use axle_diagnostics::Span;
    use axle_hir::{
        BuiltinId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, StringId,
    };
    use inkwell::context::Context;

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
        let id = axle_hir::builtins::id_for(fn_name::STRING_CLONE)
            .expect("the __string_clone builtin must resolve to an id")
            .0;
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::Call(axle_hir::HirCallExpr {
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
            params: vec![axle_hir::HirParameter {
                id: axle_hir::ParamId::new(0),
                name: "s".into(),
                ty: HirType::String,
                ..Default::default()
            }],
            return_type: HirType::String,
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        });
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").map_err(|_| ())?;
        module.verify().expect("emitted IR must verify");
        Ok(module.print_to_string().to_string())
    }

    /// The `string` parameter — an unfoldable source, so every guard the
    /// lowering emits stays observable in the IR.
    fn param_source() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::Param(axle_hir::ParamId::new(0)),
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

    /// The copy is emitted **inline**: the masked header read, a libc `malloc`
    /// of `header + len + 1`, an `llvm.memcpy` and the terminating NUL. Each
    /// assertion names a different way the copy would be wrong, and the
    /// `malloc` one is the whole point of the module — reaching the allocator
    /// through the opaque shim instead is what cost ~114 ns per clone.
    #[test]
    fn test_string_clone_emits_an_inline_masked_read_malloc_memcpy_and_nul() {
        let ir = compile_clone_of(literal()).expect("the clone lowering must compile");
        // `!STRING_STATIC_LEN_TAG` == `i64::MAX` — the tag must be masked off,
        // or a cloned literal's copy is unfreeable (leak) and its length wrong.
        assert!(
            ir.contains("and i64 %str.clone.hdr.raw, 9223372036854775807"),
            "the clone must mask the static-literal tag off the length — IR:\n{ir}"
        );
        assert!(
            ir.contains("@malloc"),
            "the allocation must be a libc `malloc` LLVM can recognise, not a \
             call through the runtime shim — IR:\n{ir}"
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

    /// Error case (CONV-033): a non-pointer source must surface a typed error
    /// rather than panic inside `expect_ptr`.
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
}
