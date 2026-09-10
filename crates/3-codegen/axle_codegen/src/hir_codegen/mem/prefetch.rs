//! Lowering `HirExprKind::Prefetch` — weigh the table, then address the place
//! and hand it to the kernel, yielding nothing.
//!
//! # Pipeline role
//!
//! Sema decided *whether this gather qualifies* and *what address to name*: the
//! node exists only where `hir_passes::gather_prefetch` minted it, its child is
//! the place expression that pass built with the lookahead already clamped into
//! the receiver's own range, and the table's length arrives as a stamp on that
//! child. Nothing here re-derives any of it (CONV-001).
//!
//! # The one thing that is not a compile-time decision
//!
//! Whether a hint pays is decided by a number no compiler can hold: the
//! last-level cache of the machine **running** the program. Below it the line
//! was already on its way and the instruction is pure cost; above it the stall
//! is the loop. Measured both ways the magnitudes are comparable, so this is
//! not a refinement that can be skipped — it is the sign of the feature.
//!
//! So the emission is guarded, at run time, against a figure the runtime reads
//! off the host:
//!
//! ```text
//!   %bytes = <stamped length> * sizeof(elem)
//!   %llc   = call i64 @__axle_llc_bytes()
//!   br (%bytes >= %llc), prefetch.hint, prefetch.cont
//! ```
//!
//! The call is emitted **once per function, in the entry block** — which
//! dominates every prefetch site and sits outside every loop by construction —
//! so the body keeps a compare and a branch and no call at all. That placement
//! is deliberate and not an optimisation: `-O1` is the default level and runs no
//! LLVM pipeline, so there is no LICM to lift a per-site call, and one left in a
//! gather loop costs a call per iteration to decide something that cannot change
//! — **slower than issuing no hint at all**, on a table the size test then
//! declines to hint anyway.
//!
//! `memory(none)` still earns its place above `-O1`, where it lets the rest of
//! the comparison hoist and fold with it. `axle_cli`'s `gather_prefetch_opt`
//! asserts the placement on the emitted IR, because a guard left in the body
//! still answers correctly.
//!
//! # Why the address itself is computed unchecked
//!
//! A prefetch of an out-of-range address is architecturally a no-op: the
//! hardware drops it. A bounds guard would therefore spend a compare and a
//! branch, per iteration, to prevent nothing — and a per-iteration branch is
//! the one cost that would eat the win. What keeps the address sane is the
//! clamp the minting pass applies; this reads the place the way an address-of
//! does, with the guard policy sema stamped.

use inkwell::values::{BasicValueEnum, IntValue};

use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Cond;
use axle_codegen_kernel::module;
use axle_codegen_kernel::prefetch::{PrefetchLocality, PrefetchSpec};
use axle_codegen_kernel::regions::{CondGuard, CondGuardLabels, GuardedEdge};
use axle_common::abi::host_symbol;
use axle_hir::{HirExpr, HirExprKind, HirIndexExpr, HirLenSource};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::elem_size_bytes;
use crate::hir_codegen::{mem, ProgramCodegen};
use crate::labels;

/// Emit the guarded prefetch and answer the unit placeholder.
///
/// # Errors
/// [`CodegenError`] when the place is not an indexed access, when its table
/// carries no length source, or when its element type has no known width — the
/// three things the minting pass establishes, so any of them means the node was
/// built by something that did not go through it.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    place: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let HirExprKind::Index(ix) = &place.kind else {
        return Err(internal_err(msg::PREFETCH_PLACE_IS_NOT_AN_ELEMENT));
    };

    // The whole test is emitted before the split, so both its operands are
    // computed once on the path every iteration takes and LICM sees one
    // loop-invariant chain rather than one buried in a conditional block.
    let too_big = table_exceeds_llc(cg, ix, &place.ty)?;

    // No branch weights: which way this goes is a property of the host, not a
    // static profile, and a hot/cold hint here would be an invention.
    let guard = CondGuard::open(
        &cg.ir(),
        too_big,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_PREFETCH_HINT_BB,
            join: labels::LL_PREFETCH_CONT_BB,
        },
    )?;
    emit_hint(cg, ix)?;
    guard.close(&cg.ir())?;

    // A fresh constant, so it is valid in the block the caller continues in
    // rather than the one it entered — no φ is owed for a value nothing reads.
    Ok(cg.unit_placeholder())
}

/// `len(table) * sizeof(elem) >= __axle_llc_bytes()`.
///
/// The comparison is **signed**. Both sides are non-negative in every real
/// program, and an extent large enough to have overflowed is nonsense whose
/// hint should not fire — a signed compare answers `false` there, where an
/// unsigned one would read the wrap as an enormous table and hint on it.
fn table_exceeds_llc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ix: &HirIndexExpr,
    elem: &axle_hir::HirType,
) -> Result<Cond<'ctx>, CodegenError> {
    if ix.len_source == HirLenSource::Unknown {
        return Err(internal_err(msg::PREFETCH_TABLE_LENGTH_UNSTAMPED));
    }
    let Some(width) = elem_size_bytes(cg, elem) else {
        return Err(internal_err(msg::PREFETCH_ELEMENT_IS_UNSIZED));
    };

    let count = mem::stamped_array_len(cg, &ix.receiver, ix.len_source)?;
    let width = cg
        .ir()
        .const_exact(cg.context.i64_type(), i128::from(width))?;
    let bytes = cg.ir().int_mul(count, width, labels::LL_PREFETCH_BYTES)?;

    let llc = host_cache_size(cg)?;

    Ok(cg.ir().int_compare(
        IntCmp::signed(OrderRel::Ge),
        bytes,
        llc,
        labels::LL_PREFETCH_BIG,
    )?)
}

/// The host's last-level cache size, asked **once per function** and emitted in
/// the entry block.
///
/// The entry block dominates every prefetch site, so one value serves them all
/// — and, crucially, it is outside every loop without anything having to hoist
/// it. That distinction is the whole reason this is not a plain call at the
/// site: `-O1` is the default level and runs no LLVM pipeline at all, so LICM is
/// not there to lift it, and a call per iteration of a gather loop is slower
/// than issuing no hint at all — on a table the size test then declines to hint.
///
/// At `-O2`+ this changes nothing the optimiser would not have done; it is the
/// level below it that could not.
fn host_cache_size<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<IntValue<'ctx>, CodegenError> {
    if let Some(cached) = *cg.state.caches.llc_bytes {
        return Ok(cached);
    }
    let i64_ty = cg.context.i64_type();
    // Declared through the funnel so the purity attributes the catalogue holds
    // for this symbol are stamped on the first declaration.
    let func = cg.declare_shaped_fn(
        host_symbol::LLC_BYTES,
        FnParams::new().fn_type(i64_ty.into()),
    )?;
    let entry = cg.ir().entry_block(cg.current_function()?)?;
    let site = cg
        .ir()
        .call_at_top_of(entry, func, &CallArgs::new(), labels::LL_PREFETCH_LLC)?;
    let value = cg.call_basic_value(site, msg::PREFETCH_HOST_QUERY_NO_VALUE.to_string())?;
    let value = downcast::expect_int(value, "__axle_llc_bytes answers an i64 byte count")?;
    *cg.state.caches.llc_bytes = Some(value);
    Ok(value)
}

/// The hint itself: address the element without an `inbounds` claim and call
/// the intrinsic.
fn emit_hint<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ix: &HirIndexExpr,
) -> Result<(), CodegenError> {
    // The same stamped length the size test weighed, so the address shape and
    // the extent cannot be picked from two different answers about one buffer.
    let access = mem::IndexAccess::hinted(&ix.receiver, &ix.idx, ix.len_source);
    let plan = mem::GepPlan::hint(labels::LL_PREFETCH_TMP, labels::LL_PREFETCH_IDX);
    // The bare pointer: a prefetch names a line, it does not read a value,
    // so the type the address holds has no consumer here.
    let addr = mem::compute_index_gep(cg, access, plan)?.ptr();

    // `Low` keeps the line in the last level only. The access this anticipates
    // is a gather: the line is read once and the next index lands elsewhere, so
    // asking for a place in every level would evict the lines that *are* reused.
    let spec = PrefetchSpec::read_data(PrefetchLocality::Low);
    let fty = cg.ir().prefetch_intrinsic_type();
    let intrinsic = module::get_or_declare_fn(&cg.mcg.module, labels::LL_INTR_PREFETCH, fty)?;
    cg.ir().prefetch(intrinsic, addr, spec)?;
    Ok(())
}
