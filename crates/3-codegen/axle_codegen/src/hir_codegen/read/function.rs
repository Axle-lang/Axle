//! Facts stamped on a [`HirFunction`], and the ABI / return shape they imply.
//!
//! Read by the pass-2 signature declaration, by the pass-3 parameter binding,
//! by the call-site lowerers that need to know what the callee promises, and by
//! the function-exit path for the shape of the body being emitted.

use axle_hir::analysis::{PurityInfo, TerminationInfo};
use axle_hir::{
    AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop, AtomicLowering, ClosureEnvLayout,
    FunctionId, HirBlock, HirFunction, HirFunctionKind, HirParameter, HirType, InlineHint,
    InlineRequest, IntrinsicLowering, PointerNullability, Retention, SelfAbiKind, TypeId,
};

use crate::hir_codegen::optimization::attrs::call_conv;
use crate::hir_codegen::types::FailShape;
use crate::hir_codegen::ProgramCodegen;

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
/// The rest names the edges that keep a signature out of the transport's
/// reach: a native symbol the linker resolves, an `extern "C"` export
/// something outside calls, the entry point the C runtime calls, a coroutine
/// machine the reactor drives, a constructor the allocation path calls, a
/// destructor the runtime invokes through a function pointer, and any function
/// whose address is taken — a dispatch row, a spawn target, a first-class
/// value. Each has a caller holding no failure record to hand over.
pub(in crate::hir_codegen) fn takes_failure_slot(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
) -> bool {
    call_conv::has_internal_linkage(cg, f)
        && !f.escapes.is_empty()
        && !is_native(f)
        && !c_export(f)
        && !f.is_program_entry()
        && !f.is_async
        && f.async_frame.is_none()
        && f.closure_env.is_none()
        && !matches!(
            f.kind,
            HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. }
        )
        && !cg.hir.address_taken.contains(&f.id)
}

/// The failure axis `f`'s signature carries.
pub(in crate::hir_codegen) fn fail_shape(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
) -> FailShape {
    if takes_failure_slot(cg, f) {
        FailShape::Tagged
    } else {
        FailShape::None
    }
}

/// [`fail_shape`] for a callee named by id — the question a call site asks.
/// An id this program carries no body for takes no failure record: nothing here
/// declared its signature.
pub(in crate::hir_codegen) fn fail_shape_of(
    cg: &ProgramCodegen<'_, '_>,
    id: FunctionId,
) -> FailShape {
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
pub(in crate::hir_codegen) fn self_abi(f: &HirFunction) -> SelfAbiKind {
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
/// ([`crate::hir_codegen::functions::declare`]) and the body's parameter
/// binding (`crate::hir_codegen::functions::bind_params`) read, so the LLVM
/// slot a parameter binds to is derived from the same fact that decided whether
/// the slot exists.
///
/// A stamp claiming a stripped receiver on a parameterless function yields an
/// empty slice rather than an out-of-range slice: the arity mismatch surfaces
/// downstream as a typed error, never as an index panic.
pub(in crate::hir_codegen) fn abi_params(f: &HirFunction) -> &[HirParameter] {
    f.params
        .get(self_abi(f).stripped_leading_params()..)
        .unwrap_or(&[])
}

/// The type the signature declares the function returns.
///
/// The slot a `return` is brought to: a `T | null` value primitive widens into
/// the tagged struct this type names rather than into a shape guessed from the
/// returned expression.
pub(in crate::hir_codegen) fn return_type(f: &HirFunction) -> &HirType {
    &f.return_type
}

/// The return type sema resolved for the LLVM signature — the declared type
/// with the `void main` → `i32 main` promotion already applied.
///
/// Distinct from [`return_type`] because the promotion is a fact sema decided,
/// not something codegen may read off the name `main`: a source `return;` in
/// such a function needs this type's zero, while a true `Unit` function
/// terminates as `ret void`.
pub(in crate::hir_codegen) fn effective_return_type(f: &HirFunction) -> &HirType {
    &f.effective_return_type
}

/// The coroutine frame type of an async resume machine, or `None` for an
/// ordinary function.
///
/// Sema's `async_lowering` stamps it on the resume function it mints, and its
/// presence is what marks the uniform i64 machine ABI — whose logical value is
/// [`return_type`].
pub(in crate::hir_codegen) fn async_frame(f: &HirFunction) -> Option<TypeId> {
    f.async_frame
}

/// The frame fields an async resume machine is the last owner of, each with the
/// release it needs.
///
/// Stamped by `async_lowering`, which is also what nulls each at the release the
/// body performs — nothing downstream can recover which locals sema hoisted onto
/// the frame, so the list is read and never rebuilt.
pub(in crate::hir_codegen) fn async_frame_drops(f: &HirFunction) -> &[AsyncFrameDrop] {
    &f.async_frame_drops
}

/// The owned `T[]` fields of the frame, each with the release the body performs
/// on it — the arrays of the same teardown, which the runtime releases through a
/// function codegen emits.
pub(in crate::hir_codegen) fn async_array_drops(f: &HirFunction) -> &[AsyncFrameArrayDrop] {
    &f.async_array_drops
}

/// How a coroutine's *result* is released when a cancel discards it unawaited,
/// or `None` when it owns nothing.
///
/// Stamped by `async_lowering` beside the frame drops: the result is invisible
/// to the frame's own teardown, so the release rides in `axle_coro_create`'s
/// arguments.
pub(in crate::hir_codegen) fn async_result_drop(f: &HirFunction) -> Option<AsyncDropKind> {
    f.async_result_drop
}

/// The kind of function — free, method, constructor, destructor, static method
/// — which decides both the calling convention and whether the body carries a
/// receiver.
pub(in crate::hir_codegen) fn kind(f: &HirFunction) -> HirFunctionKind {
    f.kind
}

/// The body to lower.
///
/// The one field a lowerer *consumes* rather than reads: the definition
/// dispatch hands it to the body emitter, and the tail-expression route asks
/// it for the implicit result.
pub(in crate::hir_codegen) fn body(f: &HirFunction) -> &HirBlock {
    &f.body
}

/// Whether the body's implicit tail expression is the returned value, so the
/// body emitter routes it through a real `return` instead of falling off the
/// end (stamped by `hir_analyses::tail_expr`).
pub(in crate::hir_codegen) fn tail_expr_returns(f: &HirFunction) -> bool {
    f.tail_expr_returns
}

/// Whether the function is an `extern` declaration with no body in this
/// program.
pub(in crate::hir_codegen) fn is_native(f: &HirFunction) -> bool {
    f.is_native
}

/// Whether the function is an `extern "C"` export this program defines, so its
/// declaration keeps external linkage rather than the internal default.
pub(in crate::hir_codegen) fn c_export(f: &HirFunction) -> bool {
    f.c_export
}

/// The inlining directive the function earned (stamped by
/// `hir_analyses::inline_decision`).
pub(in crate::hir_codegen) fn inline_hint(f: &HirFunction) -> InlineHint {
    f.inline_hint
}

/// What the author asked of the inliner (`@inline(always)` / `@inline(never)`),
/// as opposed to the verdict sema reached by size.
pub(in crate::hir_codegen) fn inline_request(f: &HirFunction) -> InlineRequest {
    f.inline_request
}

/// The environment a function body captures, or `None` when it captures none.
///
/// A present layout is what makes the function a function-*value* target: it
/// takes the closure convention `ret (params…, ptr env)`, the environment as a
/// trailing parameter.
pub(in crate::hir_codegen) fn closure_env(f: &HirFunction) -> Option<&ClosureEnvLayout> {
    f.closure_env.as_ref()
}

/// Whether a `return` in this function may claim `nonnull` on the returned
/// pointer.
pub(in crate::hir_codegen) fn return_nullability(f: &HirFunction) -> PointerNullability {
    f.return_nullability
}

/// Whether the returned value is provably a fresh allocation nothing else
/// aliases, which earns the return slot `noalias`.
pub(in crate::hir_codegen) fn returns_fresh_alloc(f: &HirFunction) -> bool {
    *f.returns_fresh_alloc
}

/// Whether the function's own body may propagate an exception to its caller —
/// the per-node mirror of [`may_throw`]'s id-keyed set.
pub(in crate::hir_codegen) fn body_may_throw(f: &HirFunction) -> bool {
    f.may_throw
}

/// Whether the function's body can reach an arena allocation, so codegen emits
/// the entry-block mark and the matching exit rewind instead of re-walking the
/// HIR for an `ArenaAlloc`.
pub(in crate::hir_codegen) fn uses_arena(f: &HirFunction) -> bool {
    f.uses_arena
}

/// Whether an arena-using function registers finalizers, gated separately from
/// [`uses_arena`]: a frame that registers none must not pay the watermark call
/// the runtime would only compare against itself.
pub(in crate::hir_codegen) fn uses_arena_finalizers(f: &HirFunction) -> bool {
    f.uses_arena_finalizers
}

/// Whether a call to `id` must be followed by the exception poll.
///
/// Conservative direction: sema marks every native / unresolved function as
/// may-throw, so an unknown callee keeps its poll. Claiming a callee cannot
/// throw drops the poll and lets a stashed exception escape its `try`.
pub(in crate::hir_codegen) fn may_throw(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> bool {
    cg.hir.may_throw_for(id)
}

/// Whether constructor `id` keeps no copy of its receiver past the construction
/// (`HirFunction::receiver_retention`, stamped by `hir_passes::memory::retention`).
///
/// Only [`Retention::Contained`] answers yes: a kept or unread receiver leaves
/// the block a raising constructor abandons to leak instead of freeing storage
/// something may still name.
pub(in crate::hir_codegen) fn keeps_no_receiver(
    cg: &ProgramCodegen<'_, '_>,
    id: FunctionId,
) -> bool {
    cg.hir
        .functions
        .get(id.0 as usize)
        .is_some_and(|f| f.receiver_retention == Retention::Contained)
}

/// Whether the function's body exits via `throw` on every path, so LLVM should
/// sink it out of line and weight the branches reaching it as unlikely.
pub(in crate::hir_codegen) fn is_cold(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> bool {
    cg.hir.cold_functions.contains(&id)
}

/// Whether the function's address is taken anywhere in the program. Gates the
/// `fastcc` calling convention, which is only sound when every call site is a
/// direct call the declaration and the site agree on.
pub(in crate::hir_codegen) fn address_taken(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> bool {
    cg.hir.address_taken.contains(&id)
}

/// Borrow the definition of `id`, or `None` for an id the program does not
/// carry (a fuzz / hand-built-HIR fixture can ship one).
pub(in crate::hir_codegen) fn definition<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir HirFunction> {
    cg.hir.try_function(id)
}

/// The LLVM intrinsic a faithful libm binding lowers to, stamped by sema's
/// `intrinsic_lowering`. `None` means "emit an ordinary call" — codegen never
/// inspects the linked symbol's name to decide.
pub(in crate::hir_codegen) fn intrinsic(
    cg: &ProgramCodegen<'_, '_>,
    id: FunctionId,
) -> Option<IntrinsicLowering> {
    definition(cg, id).and_then(|f| f.intrinsic)
}

/// The hardware atomic a stdlib atomic-cell method lowers to, stamped by sema's
/// `atomic_lowering`. `None` means "emit an ordinary call".
pub(in crate::hir_codegen) fn atomic(
    cg: &ProgramCodegen<'_, '_>,
    id: FunctionId,
) -> Option<AtomicLowering> {
    definition(cg, id).and_then(|f| f.atomic_lowering)
}

/// The purity summary (`nofree` / `nosync` / the typed `memory(...)` effect),
/// or `None` when the analysis has no entry — which leaves the function with
/// LLVM's default of full read/write, the conservative shape.
pub(in crate::hir_codegen) fn purity<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir PurityInfo> {
    cg.hir.purity.get(&id)
}

/// The termination summary driving `willreturn` / `mustprogress`, or `None`
/// when the analysis has no entry — which leaves both attributes off.
pub(in crate::hir_codegen) fn termination<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir TerminationInfo> {
    cg.hir.termination.get(&id)
}

#[cfg(test)]
mod tests {
    use axle_hir::{HirFunction, HirParameter, HirType, ParamId, SelfAbiKind, TypeId};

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
