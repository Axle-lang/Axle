//! The callee-side facts the owned-string analysis reads.
//!
//! Snapshotted once per program under a shared borrow, before the mutable
//! per-function loop that stamps the flag — the registries this reads are
//! program-wide and never change while a function is being annotated.

use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::{HirCallTarget, HirProgram};
use std::collections::HashSet;

/// The callee facts the candidate and disqualifier walks share, snapshotted
/// once per program under a shared borrow before the mutable per-function
/// loop. They travel together through every step of this pass, so they are
/// one named group rather than four positionals (CONV-014).
pub(super) struct OwnedStringFacts {
    /// Native shims handing back a malloc-backed owned `AxleString`.
    pub(super) native_string_fns: HashSet<u32>,
    /// User functions proven to transfer ownership of their result
    /// (`returns_owned_string`).
    pub(super) owned_returning_fns: HashSet<u32>,
    /// Every `is_native` function id — a callee with **no Axle body**, whose
    /// argument contract is therefore exactly its declared signature.
    pub(super) native_fns: HashSet<u32>,
    /// Shared call-target resolution + per-parameter `own` lookup.
    pub(super) ownership: OwnershipFacts,
}

impl OwnedStringFacts {
    /// Snapshot every callee fact this pass reads.
    pub(super) fn build(program: &HirProgram) -> Self {
        Self {
            native_string_fns: crate::hir_shared::string_facts::native_string_fns(program),
            owned_returning_fns: program
                .functions
                .iter()
                .filter(|f| f.returns_owned_string)
                .map(|f| f.id.0)
                .collect(),
            native_fns: program
                .functions
                .iter()
                .filter(|f| f.is_native)
                .map(|f| f.id.0)
                .collect(),
            ownership: OwnershipFacts::build(program),
        }
    }

    /// `true` when the resolved callee has an Axle body — the only kind of
    /// callee that can park a borrowed argument somewhere this pass cannot
    /// see. A native shim has no body: its contract is its signature.
    pub(super) fn callee_has_body(&self, target: &HirCallTarget) -> bool {
        match self.ownership.resolve(target) {
            Some(fid) => !self.native_fns.contains(&fid),
            None => true,
        }
    }

    /// `true` when passing a candidate as argument `i` of `target` moves the
    /// buffer out — the caller must then drop the owned-FFI-string flag.
    ///
    /// Ownership resolution is shared through [`OwnershipFacts`]; this adds
    /// the FFI-string-specific *policy* on top, per kind of callee:
    ///
    /// * A **builtin** never retains. Every entry of `axle_hir::tables::
    ///   builtins::BUILTINS` lowers to an LLVM intrinsic or a `printf`-style
    ///   write that reads its operand and keeps nothing — there is no builtin
    ///   with a store. So a candidate handed to `Console::print(s)` stays
    ///   owned by this scope. Routing a builtin through the unresolved
    ///   default instead would silently drop the flag and leak one buffer per
    ///   call — the measured `print`-in-a-loop leak.
    ///
    /// * A **method with an Axle body** is conservatively retained. It can
    ///   park a borrowed argument in a field it owns (`Box.set(v)` →
    ///   `self.s = v`) with no ownership annotation to capture it; only
    ///   stdlib collection mutators carry the precise `container_move` stamp,
    ///   so absent a per-method retention analysis the safe reading is
    ///   "assume retained". Keeping the flag would let the scope-exit /
    ///   per-iteration free release a pointer the callee still holds — a
    ///   use-after-free (proven: a `Box` reading its stored string after a
    ///   build loop). An unresolved method resolves to no body at all and is
    ///   retained for the same reason.
    ///
    /// * Every other resolvable callee — a free function, and a **native**
    ///   method — reads the precise `own`-parameter fact (the same
    ///   [`OwnershipFacts::retains_arg`] the escape / drop passes read), so a
    ///   borrowed, non-retaining argument (`__stringByteAt`, …) stays
    ///   freeable and gets its per-iteration free. A native shim spelled as a
    ///   class method (`peer.writeAsync(body)`) is the same kind of callee as
    ///   one spelled as a free function (`__stringRepeat(s, n)`) — a shim
    ///   with no body — so the retention rule must not turn on the
    ///   call-target *spelling*. A native shim's `AxleString` parameter is a
    ///   borrowed view it copies out of when it retains anything (`setBody` →
    ///   `body.as_str().to_string()`); the async writer states the contract
    ///   outright ("the borrowed `data` is freed by the caller once this shim
    ///   returns"). This is the same declared-signature trust that already
    ///   lets `let s = nativeCall()` conclude the *result* is owned.
    pub(super) fn arg_is_moved(&self, target: &HirCallTarget, i: usize) -> bool {
        match target {
            // Read the per-builtin retention off the SSOT table rather than
            // the `Builtin` spelling — the append-only `BUILTINS` table means a
            // future retaining builtin must not be silently classed as
            // non-moving (a leaked owned string).
            HirCallTarget::Builtin(id) => axle_hir::builtins::builtin_retains_arg(*id),
            HirCallTarget::Method { .. } if self.callee_has_body(target) => true,
            _ => self.ownership.retains_arg(target, i),
        }
    }
}
