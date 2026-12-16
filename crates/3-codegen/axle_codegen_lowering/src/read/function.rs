//! Facts stamped on a [`HirFunction`], and the ABI / return shape they imply.
//!
//! Read by the pass-2 signature declaration, by the pass-3 parameter binding,
//! by the call-site lowerers that need to know what the callee promises, and by
//! the function-exit path for the shape of the body being emitted.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::tables::atomics::AtomicLowering;
use axle_hir_core::tables::intrinsics::IntrinsicLowering;
use axle_hir_core::ty::{HirType, SlotWindow};
use axle_hir_core::verdict::{
    AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop, CallConvention, FailureRecord,
    HirFunctionKind, InlineHint, InlineRequest, PurityInfo, ReturnPointerClaim, SelfAbiKind,
    TerminationInfo, TraitReleaseBody,
};

use axle_hir::expr::ClosureEnvLayout;
use axle_hir::program::{HirFunction, HirParameter, TargetTier};
use axle_hir::stmt::HirBlock;

use crate::optimization::attrs::call_conv;
use crate::types::FailShape;
use crate::ProgramCodegen;

/// Whether `f` carries the failure transport in its own signature: a trailing
/// failure record its caller owns, and a return of `{ i64 tag, T }` — the tag
/// alone for a callee that answers nothing.
///
/// Only a function whose signature is **this program's own business** can take
/// it. The declaration and every call site read this one answer, so a
/// disagreement is not a diagnostic but a calling-convention mismatch.
///
/// The linkage gate leads for the reason it leads `is_fastcc_eligible`: a
/// relocatable bitcode blob — the stdlib and runtime build — is compiled from
/// its own program, so its `address_taken` set is not the one a binary that
/// links it computes. Shaping a signature there would ship a definition whose
/// caller declares another one, so a blob never tags anything.
///
/// The edges that keep a signature out of the transport's reach are sema's
/// verdict, `HirFunction::failure_record`; the linkage is the one input that is
/// a property of the build, so it is asked here beside it.
pub(crate) fn takes_failure_slot(cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> bool {
    call_conv::has_internal_linkage(cg, f) && f.failure_record == FailureRecord::Admitted
}

/// The failure axis `f`'s signature carries.
pub(crate) fn fail_shape(cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> FailShape {
    if takes_failure_slot(cg, f) {
        FailShape::Tagged
    } else {
        FailShape::None
    }
}

/// [`fail_shape`] for a callee named by id — the question a call site asks.
/// An id this program carries no body for takes no failure record: nothing here
/// declared its signature.
pub(crate) fn fail_shape_of(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> FailShape {
    match definition(cg, id) {
        Some(f) => fail_shape(cg, f),
        None => FailShape::None,
    }
}

/// How the `self` receiver crosses the ABI boundary.
///
/// Declared by the sema pass that gives the function its receiver — the one
/// that synthesises a native handle-class constructor knows by construction
/// that its FFI shim allocates the handle rather than receiving one. Codegen
/// matches the answer; it never asks what the function is *called*.
pub(crate) fn self_abi(f: &HirFunction) -> SelfAbiKind {
    f.self_abi
}

/// The HIR parameters the LLVM signature actually carries.
///
/// [`SelfAbiKind::SynthesizedNotPassed`] is the one shape where the HIR holds a
/// parameter the signature does not: sema keeps the synthetic `self` so
/// `new C(args)` validates under the standard `skip(1)` arity rule, while the
/// native shim `__axle_stdlib_<module>_<C>_new(args)` allocates the handle and
/// returns it. Every other shape passes its parameters through unchanged.
///
/// This is the single answer both the declaration
/// ([`crate::functions::declare`]) and the body's parameter
/// binding (`crate::functions::bind_params`) read, so the LLVM
/// slot a parameter binds to is derived from the same fact that decided whether
/// the slot exists.
///
/// A stamp claiming a stripped receiver on a parameterless function yields an
/// empty slice rather than an out-of-range slice: the arity mismatch surfaces
/// downstream as a typed error, never as an index panic.
pub(crate) fn abi_params(f: &HirFunction) -> &[HirParameter] {
    f.params
        .get(self_abi(f).stripped_leading_params()..)
        .unwrap_or(&[])
}

/// The type the signature declares the function returns.
///
/// The slot a `return` is brought to: a `T | null` value primitive widens into
/// the tagged struct this type names rather than into a shape guessed from the
/// returned expression.
pub(crate) fn return_type(f: &HirFunction) -> &HirType {
    &f.return_type
}

/// The return type sema resolved for the LLVM signature — the declared type
/// with the `void main` → `i32 main` promotion already applied.
///
/// Distinct from [`return_type`] because the promotion is a fact sema decided,
/// not something codegen may read off the name `main`: a source `return;` in
/// such a function needs this type's zero, while a true `Unit` function
/// terminates as `ret void`.
pub(crate) fn effective_return_type(f: &HirFunction) -> &HirType {
    &f.effective_return_type
}

/// Whether the function is the program entry point that the source declared
/// `void` and sema raised to `i32`, so the C runtime reads a well-formed exit
/// code. `is_program_entry` is the sole authority on which function is the
/// entry point.
pub(crate) fn is_promoted_entry(f: &HirFunction) -> bool {
    f.is_program_entry() && matches!(return_type(f), HirType::Unit)
}

/// The coroutine frame type of an async resume machine, or `None` for an
/// ordinary function.
///
/// Sema's `async_lowering` stamps it on the resume function it mints, and its
/// presence is what marks the uniform i64 machine ABI — whose logical value is
/// [`return_type`].
pub(crate) fn async_frame(f: &HirFunction) -> Option<TypeId> {
    f.async_frame
}

/// The frame fields an async resume machine is the last owner of, each with the
/// release it needs.
///
/// Stamped by `async_lowering`, which is also what nulls each at the release the
/// body performs — nothing downstream can recover which locals sema hoisted onto
/// the frame, so the list is read and never rebuilt.
pub(crate) fn async_frame_drops(f: &HirFunction) -> &[AsyncFrameDrop] {
    &f.async_frame_drops
}

/// The owned `T[]` fields of the frame, each with the release the body performs
/// on it — the arrays of the same teardown, which the runtime releases through a
/// function codegen emits.
pub(crate) fn async_array_drops(f: &HirFunction) -> &[AsyncFrameArrayDrop] {
    &f.async_array_drops
}

/// How a coroutine's *result* is released when a cancel discards it unawaited,
/// or `None` when it owns nothing.
///
/// Stamped by `async_lowering` beside the frame drops: the result is invisible
/// to the frame's own teardown, so the release rides in `axle_coro_create`'s
/// arguments.
pub(crate) fn async_result_drop(f: &HirFunction) -> Option<AsyncDropKind> {
    f.async_result_drop
}

/// The kind of function — free, method, constructor, destructor, static method
/// — which decides both the calling convention and whether the body carries a
/// receiver.
pub(crate) fn kind(f: &HirFunction) -> HirFunctionKind {
    f.kind
}

/// The body to lower.
///
/// The one field a lowerer *consumes* rather than reads: the definition
/// dispatch hands it to the body emitter, and the tail-expression route asks
/// it for the implicit result.
pub(crate) fn body(f: &HirFunction) -> &HirBlock {
    &f.body
}

/// Whether the body's implicit tail expression is the returned value, so the
/// body emitter routes it through a real `return` instead of falling off the
/// end (stamped by `hir_analyses::tail_expr`).
pub(crate) fn tail_expr_returns(f: &HirFunction) -> bool {
    f.tail_expr_returns
}

/// Whether the function is an `extern` declaration with no body in this
/// program.
pub(crate) fn is_native(f: &HirFunction) -> bool {
    f.is_native
}

/// Whether the function is an `extern "C"` export this program defines, so its
/// declaration keeps external linkage rather than the internal default.
pub(crate) fn c_export(f: &HirFunction) -> bool {
    f.c_export
}

/// The instruction level sema decided the body is compiled for: the build's,
/// or the `x86-64-v3` of a vector function's copy.
pub(crate) fn target_tier(cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> TargetTier {
    cg.hir.target_tier(f.id)
}

/// The level the function being lowered is compiled for; the build's when no
/// function is current (a thunk emitted outside any body).
pub(crate) fn current_target_tier(cg: &ProgramCodegen<'_, '_>) -> TargetTier {
    cg.current_fn()
        .map(|f| target_tier(cg, f))
        .unwrap_or_default()
}

/// The inlining directive the function earned (stamped by
/// `hir_analyses::inline_decision`).
pub(crate) fn inline_hint(f: &HirFunction) -> InlineHint {
    f.inline_hint
}

/// What the author asked of the inliner (`@inline(always)` / `@inline(never)`),
/// as opposed to the verdict sema reached by size.
pub(crate) fn inline_request(f: &HirFunction) -> InlineRequest {
    f.inline_request
}

/// The statement count sema measured for the body once its `Always` callees
/// had landed in it: the size the inliner's cost model sees.
pub(crate) fn expanded_size(f: &HirFunction) -> u32 {
    f.expanded_size
}

/// The environment a function body captures, or `None` when it captures none.
///
/// A present layout is what makes the function a function-*value* target: it
/// takes the closure convention `ret (params…, ptr env)`, the environment as a
/// trailing parameter.
pub(crate) fn closure_env(f: &HirFunction) -> Option<&ClosureEnvLayout> {
    f.closure_env.as_ref()
}

/// Whether the declaration may state `nonnull` and `noundef` on the returned
/// pointer — the verdict sema concluded from the frame's nullness proof, the
/// effective return type and the exception set.
pub(crate) fn return_claims_nonnull(f: &HirFunction) -> bool {
    match f.return_pointer_claim {
        ReturnPointerClaim::NonNull => true,
        ReturnPointerClaim::Unclaimed => false,
    }
}

/// The window every value the function returns lies in, when sema proved each
/// return was held to it (`hir_analyses::window_claims`). `None` states nothing.
pub(crate) fn result_window(f: &HirFunction) -> Option<SlotWindow> {
    f.result_window
}

/// Whether the returned value is provably a fresh allocation nothing else
/// aliases, which earns the return slot `noalias`.
pub(crate) fn returns_fresh_alloc(f: &HirFunction) -> bool {
    *f.returns_fresh_alloc
}

/// Whether the function is the shared release of a trait's objects, whose
/// `DropTraitObject` is the dispatch itself rather than a site that calls it.
pub(crate) fn is_trait_release_dispatcher(f: &HirFunction) -> bool {
    match f.trait_release_body {
        TraitReleaseBody::Dispatcher => true,
        TraitReleaseBody::Ordinary => false,
    }
}

/// Whether the function's body can reach an arena allocation, so codegen emits
/// the entry-block mark and the matching exit rewind instead of re-walking the
/// HIR for an `ArenaAlloc`.
pub(crate) fn uses_arena(f: &HirFunction) -> bool {
    f.uses_arena
}

/// Whether an arena-using function registers finalizers, gated separately from
/// [`uses_arena`]: a frame that registers none must not pay the watermark call
/// the runtime would only compare against itself.
pub(crate) fn uses_arena_finalizers(f: &HirFunction) -> bool {
    f.uses_arena_finalizers
}

/// Whether a call to `id` must be followed by the exception poll.
///
/// Conservative direction: sema marks every native / unresolved function as
/// may-throw, so an unknown callee keeps its poll. Claiming a callee cannot
/// throw drops the poll and lets a stashed exception escape its `try`.
pub(crate) fn may_throw(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> bool {
    cg.hir.may_throw_for(id)
}

/// Whether the function's body exits via `throw` on every path, so LLVM should
/// sink it out of line and weight the branches reaching it as unlikely.
pub(crate) fn is_cold(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> bool {
    cg.hir.cold_functions.contains(&id)
}

/// The calling convention sema granted the function (stamped by
/// `hir_analyses::abi::call_convention`). The declaration and every direct call read
/// this one answer, so a disagreement is not a diagnostic but undefined
/// behaviour; `fastcc` also needs the internal linkage the build decides.
pub(crate) fn call_convention(f: &HirFunction) -> CallConvention {
    f.call_convention
}

/// Borrow the definition of `id`, or `None` for an id the program does not
/// carry (a fuzz / hand-built-HIR fixture can ship one).
pub(crate) fn definition<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir HirFunction> {
    cg.hir.try_function(id)
}

/// The LLVM intrinsic a faithful libm binding lowers to, stamped by sema's
/// `intrinsic_lowering`. `None` means "emit an ordinary call" — codegen never
/// inspects the linked symbol's name to decide.
pub(crate) fn intrinsic(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> Option<IntrinsicLowering> {
    definition(cg, id).and_then(|f| f.intrinsic)
}

/// The hardware atomic a stdlib atomic-cell method lowers to, stamped by sema's
/// `atomic_lowering`. `None` means "emit an ordinary call".
pub(crate) fn atomic(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> Option<AtomicLowering> {
    definition(cg, id).and_then(|f| f.atomic_lowering)
}

/// The purity summary (`nofree` / `nosync` / the typed `memory(...)` effect),
/// or `None` when the analysis has no entry — which leaves the function with
/// LLVM's default of full read/write, the conservative shape.
pub(crate) fn purity<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir PurityInfo> {
    cg.hir.purity.get(&id)
}

/// The termination summary driving `willreturn` / `mustprogress`, or `None`
/// when the analysis has no entry — which leaves both attributes off.
pub(crate) fn termination<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir TerminationInfo> {
    cg.hir.termination.get(&id)
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{ParamId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::SelfAbiKind;

    use axle_hir::program::{HirFunction, HirParameter};

    use super::{abi_params, async_frame, effective_return_type, return_type, tail_expr_returns};

    fn param(name: &str) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: name.into(),
            ty: HirType::I32,
            ..Default::default()
        }
    }

    fn function_with_params(params: Vec<HirParameter>, self_abi: SelfAbiKind) -> HirFunction {
        HirFunction {
            name: "f".into(),
            params,
            self_abi,
            ..Default::default()
        }
    }

    /// A synthesized receiver is in the HIR but has no LLVM slot, so the first
    /// slot is the first real parameter.
    #[test]
    fn test_abi_params_synthesized_receiver_takes_no_slot() {
        let f = function_with_params(
            vec![param("self"), param("a")],
            SelfAbiKind::SynthesizedNotPassed,
        );
        let slots = abi_params(&f);
        assert_eq!(slots.len(), 1, "one slot for the one real parameter");
        assert!(std::ptr::eq(&slots[0], &f.params[1]));
    }

    /// A pointer receiver is passed, so its slot stays: only the synthesized shape
    /// strips a leading parameter.
    #[test]
    fn test_abi_params_pointer_receiver_keeps_every_slot() {
        let f = function_with_params(vec![param("self"), param("a")], SelfAbiKind::Pointer);
        assert_eq!(abi_params(&f).len(), 2);
    }

    /// A free function has no receiver, so every declared parameter is a slot.
    #[test]
    fn test_abi_params_free_function_keeps_every_slot() {
        let f = function_with_params(vec![param("a"), param("b")], SelfAbiKind::None);
        assert_eq!(abi_params(&f).len(), 2);
    }

    /// A stripped receiver on a function with no parameters yields no slots, not
    /// an out-of-range slice.
    #[test]
    fn test_abi_params_synthesized_receiver_on_parameterless_function_is_empty() {
        let f = function_with_params(Vec::new(), SelfAbiKind::SynthesizedNotPassed);
        assert!(abi_params(&f).is_empty());
    }

    /// `void main` is promoted to `i32 main`: a `return` is brought to the
    /// sema-resolved type, which is the promoted one.
    #[test]
    fn test_effective_return_type_reads_the_promoted_stamp() {
        let f = HirFunction {
            name: "main".into(),
            return_type: HirType::Unit,
            effective_return_type: HirType::I32,
            ..Default::default()
        };
        assert!(matches!(effective_return_type(&f), HirType::I32));
    }

    /// The declared type is the one `return_type` names, and it is not replaced by
    /// the promoted stamp.
    #[test]
    fn test_return_type_reads_the_declared_type_not_the_promoted_one() {
        let f = HirFunction {
            name: "main".into(),
            return_type: HirType::Unit,
            effective_return_type: HirType::I32,
            ..Default::default()
        };
        assert!(matches!(return_type(&f), HirType::Unit));
    }

    /// An ordinary function is not an async resume machine.
    #[test]
    fn test_async_frame_of_an_ordinary_function_is_none() {
        let f = HirFunction {
            name: "f".into(),
            ..Default::default()
        };
        assert!(async_frame(&f).is_none());
    }

    /// A resume machine's frame type is the one sema stamped on it.
    #[test]
    fn test_async_frame_reads_the_stamped_frame_type() {
        let f = HirFunction {
            name: "f".into(),
            async_frame: Some(TypeId::new(3)),
            ..Default::default()
        };
        assert_eq!(async_frame(&f), Some(TypeId::new(3)));
    }

    /// The implicit tail value is routed through a `return` only when sema says so.
    #[test]
    fn test_tail_expr_returns_reads_the_stamp() {
        let f = HirFunction {
            name: "f".into(),
            tail_expr_returns: true,
            ..Default::default()
        };
        assert!(tail_expr_returns(&f));
    }
}
