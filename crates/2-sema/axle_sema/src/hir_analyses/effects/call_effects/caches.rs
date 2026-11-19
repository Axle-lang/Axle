//! What a call does to the caches codegen keeps across it — the two
//! `CallEffect` stamps that answer it, `preserves_caller_locals` and
//! `caller_buffers`, asked of the call's target and arguments.
//!
//! A child of `call_effects`, so it reads the pass's tables directly.

use axle_hir::{builtins, CallerBuffers, FunctionId, HirCallTarget, HirExpr};

use super::CallEffectPass;

impl CallEffectPass<'_> {
    /// Whether the call cannot mutate caller-visible state codegen caches.
    ///
    /// A `Function` or resolved `Method` is alias-free when its mask lets nothing
    /// out and either its write summary is `Nothing` — it stores through no
    /// argument, so a pointer argument is harmless — or, for a `Function`, every
    /// argument is a by-value scalar, which carries no alias at all. An id the
    /// program holds no mask for answers the unnamed escape, so it refuses.
    /// Builtins lower to intrinsics and stdio FFI that leave the cached memory
    /// alone; vector builtins are pure unless the op stores. Trait methods,
    /// constructors, lambda and import targets are conservatively impure.
    ///
    /// Every cache this fact keeps alive is keyed on a frame-local handle, and
    /// the only channel for an alias to one is an argument, so a callee that
    /// merely writes a global cannot reach it.
    pub(super) fn preserves_caller_locals(&self, target: &HirCallTarget, args: &[HirExpr]) -> bool {
        match target {
            // The per-builtin effect comes from the SSOT table: a builtin that
            // writes caller memory must not be classed as preserving it.
            HirCallTarget::Builtin(id) => !builtins::builtin_writes_caller_memory(*id),
            HirCallTarget::VectorBuiltin { op, .. } => !op.has_side_effect(),
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Import(_)
            | HirCallTarget::Indirect(_) => {
                let Some(id) = self.resolved_callee(target) else {
                    return false;
                };
                let carries_no_alias = matches!(target, HirCallTarget::Function(_))
                    && args.iter().all(|a| a.ty.is_by_value_scalar());
                self.escapes_of(id).is_empty()
                    && (self.writes_nothing.contains(&id) || carries_no_alias)
            }
        }
    }

    /// Whether a call that may write caller memory can move a buffer.
    ///
    /// Only a resolved, non-throwing `Function` or `Method` whose write summary
    /// stays at scalar stores answers `Stay`. The summary is the whole proof:
    /// a by-address parameter rebound, a store through a pointer, a non-scalar
    /// stored anywhere, a release, a task launched, an arena reset and a call it
    /// cannot follow (a closure, a trait slot) each raise it to `Anything`.
    /// Every other target is read as moving one.
    pub(super) fn caller_buffers(&self, target: &HirCallTarget) -> CallerBuffers {
        match self.resolved_callee(target) {
            Some(id) if self.escapes_of(id).is_empty() && self.moves_no_buffer.contains(&id) => {
                CallerBuffers::Stay
            }
            Some(_) | None => CallerBuffers::MayMove,
        }
    }

    /// The function a call runs when the target names one statically: a
    /// `Function`, or a `Method` the table resolves.
    fn resolved_callee(&self, target: &HirCallTarget) -> Option<FunctionId> {
        match target {
            HirCallTarget::Function(id) => Some(*id),
            HirCallTarget::Method { class, method } => {
                self.methods.get(&(*class, *method)).copied()
            }
            HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Import(_)
            | HirCallTarget::Indirect(_) => None,
        }
    }
}
