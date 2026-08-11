//! The callee-side facts the owned-string analysis reads.
//!
//! Snapshotted once per program under a shared borrow, before the mutable
//! per-function loop that stamps the flag — the registries this reads are
//! program-wide and never change while a function is being annotated.

use crate::hir_shared::ownership_facts::OwnershipFacts;
use crate::hir_shared::param_capture::captured_params_with;
use axle_hir::naming::SELF_PARAM_NAME;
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
    /// argument contract is therefore exactly its declared signature: there
    /// is no body to prove anything about.
    native_fns: HashSet<u32>,
    /// Shared call-target resolution + per-parameter `own` lookup.
    pub(super) ownership: OwnershipFacts,
    /// Per `FunctionId.0` → per parameter position: `true` when that
    /// parameter's pointer is **proven** not to escape the callee's frame.
    ///
    /// An absent function (native, async — anything with no walkable body) and
    /// an absent position both read `false`, so the absence of a proof is never
    /// mistaken for one. That is the whole safety argument: a wrong `true` here
    /// frees a pointer the callee still holds.
    non_retaining: Vec<Vec<bool>>,
}

impl OwnedStringFacts {
    /// Snapshot every callee fact this pass reads.
    pub(super) fn build(program: &HirProgram) -> Self {
        let native_fns: HashSet<u32> = program
            .functions
            .iter()
            .filter(|f| f.is_native)
            .map(|f| f.id.0)
            .collect();
        let ownership = OwnershipFacts::build(program);
        // Reads the two above: the retention proof's policy on call arguments
        // is stated in terms of which callees have no body and what their
        // signatures declare.
        let non_retaining = non_retaining_params(program, &native_fns, &ownership);
        Self {
            native_string_fns: crate::hir_shared::string_facts::native_string_fns(program),
            owned_returning_fns: program
                .functions
                .iter()
                .filter(|f| f.returns_owned_string)
                .map(|f| f.id.0)
                .collect(),
            native_fns,
            non_retaining,
            ownership,
        }
    }

    /// `true` when the resolved callee has an Axle body — the only kind of
    /// callee whose retention is a question about code rather than about a
    /// declared signature. A native shim has no body: its contract *is* its
    /// signature. An unresolvable target is treated as having one, so it
    /// falls through to the conservative answer.
    fn callee_has_body(&self, target: &HirCallTarget) -> bool {
        match self.ownership.resolve(target) {
            Some(fid) => !self.native_fns.contains(&fid),
            None => true,
        }
    }

    /// `true` when the resolved callee's parameter at argument position `i`
    /// is proven not to retain what it is handed.
    ///
    /// Positional like [`OwnershipFacts::retains_arg`]: a method's `self` is
    /// `args[0]` and `params[0]`, so argument and parameter indices align
    /// without adjustment (the same alignment `apply_call_consume` zips on).
    fn param_proven_non_retaining(&self, target: &HirCallTarget, i: usize) -> bool {
        self.ownership
            .resolve(target)
            .and_then(|fid| self.non_retaining.get(fid as usize))
            .and_then(|params| params.get(i))
            .copied()
            .unwrap_or(false)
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
        // Read the per-builtin retention off the SSOT table rather than the
        // `Builtin` spelling — the append-only `BUILTINS` table means a future
        // retaining builtin must not be silently classed as non-moving (a
        // leaked owned string).
        if let HirCallTarget::Builtin(id) = target {
            return axle_hir::builtins::builtin_retains_arg(*id);
        }
        // A declared `own` parameter moves whatever the body does, and an
        // `async` callee frames every argument it is handed — both read off
        // the shared facts (`retains_arg_async` falls back to the declared
        // convention, so this one call covers both).
        if self.ownership.retains_arg_async(target, i) {
            return true;
        }
        // A callee with **no body** is answered by its signature and nothing
        // else. There is no code to prove anything about, and a native shim's
        // `AxleString` parameter is a borrowed view it copies out of when it
        // retains anything — the same declared-signature trust that lets
        // `let s = nativeCall()` conclude the *result* is owned. Requiring a
        // body proof here instead would call every shim retaining, which
        // reverses the fact rather than sharpening it.
        if !self.callee_has_body(target) {
            return false;
        }
        // A callee *with* a body: only a proof clears it. This is where the
        // blanket "a method with a body is assumed to retain" used to sit —
        // an assumption that leaked one string per call at every such site
        // (measured: 200 000 calls of a method that merely reads its
        // argument retained ~6 MB). Absent a proof — an async body, a carried
        // stdlib body, an unresolvable target — this stays `true`, so the
        // caller drops its free and leaks rather than dangles.
        !self.param_proven_non_retaining(target, i)
    }
}

/// Per `FunctionId.0` → per parameter position: is that parameter proven not
/// to escape its callee's frame?
///
/// The walk is [`captured_params_with`], the single shared capture
/// enumeration already read by `param_rc_convention` (to downgrade a
/// `Shared<T>` parameter to `Borrows`) and by `hir_analyses::param_ref_attrs`
/// (as the LLVM `nocapture` fact, where a wrong answer is undefined
/// behaviour). It marks a parameter captured the instant its bare value
/// reaches anything that is not a pure read-through, and a bare parameter
/// reaching its generic descent is captured by a backstop arm — so an
/// unmodelled escape route defaults to *captured*.
///
/// # The one thing this pass tells the walk that the others do not
///
/// A call argument captures, by default, because the callee might keep it.
/// Under that default the proof clears almost nothing: reading a string
/// *is* a call (`s.length` lowers to `__stringLength(s)`), so any method that
/// so much as measures its argument would look retaining. Measured: 200 000
/// calls of a method whose body is `self.n = self.n + s.length` retained
/// ~6 MB.
///
/// So the policy clears one case — an argument handed to a callee with **no
/// body** whose declared parameter is not `own`. That is not a new trust:
/// [`OwnedStringFacts::arg_is_moved`] already answers a *direct* call to such
/// a shim from its signature, on the grounds that a native's `AxleString`
/// parameter is a borrowed view it copies out of when it retains anything.
/// This applies the same reading one level deeper — to decide whether the
/// *enclosing body* lets its own parameter escape — so a shim that stashed a
/// borrowed argument would already be a use-after-free at the direct call
/// site today. Same exposure, not more.
///
/// A body-to-body chain (`feed(s)` calling `helper(s)`) stays conservative:
/// clearing it needs a call-graph fixpoint over the retention set, which this
/// does not attempt.
///
/// A **carried stdlib body is walked like any other**, and the distinction that
/// makes that sound is between *walking* a body and *inferring from a stamp*.
/// Deriving retention from the absence of `ContainerMove::Consumes` would be a
/// false proof — only element parameters are ever stamped, so a
/// metadata-reconstructed trait default doing `self.s = param` would read as
/// "proven non-retaining" and the caller would free a buffer the field still
/// points at. Walking answers from the code instead: that same body's `self.s =
/// param` marks the parameter captured, exactly as it would in a hand-written
/// function. A carried body is a *complete* lowered body — it arrives with its
/// drop-insertion and refcount statements already in place, which is why the
/// **mutating** transforms skip it; a read-only capture walk has no such reason.
/// Skipping it cost one leaked buffer per call at every stdlib collection
/// accessor: `m.getOrDefault(k, d)` retained ~31 MB over 1 000 000 calls,
/// because an empty row reads as "retaining" for every parameter.
///
/// The genuinely unanalysable bodies keep the empty row rather than an optimistic
/// one, for the same reasons `param_rc_convention` skips them: a `native` callee
/// has no body to walk, and an `async` one heap-frames every argument.
fn non_retaining_params(
    program: &HirProgram,
    native_fns: &HashSet<u32>,
    ownership: &OwnershipFacts,
) -> Vec<Vec<bool>> {
    // A callee with no body whose declared parameter is not `own` (and which
    // is not an `async` frame) borrows the argument for the call and nothing
    // more.
    let borrows_for_the_call = |target: &HirCallTarget, i: usize| -> bool {
        // A builtin is answered by the `BUILTINS` effect table, the same SSOT
        // `arg_is_moved` reads for a direct call — not by the `Builtin`
        // spelling, so a future retaining builtin is not silently cleared.
        // Without this, a body that hands its parameter to `__string_clone`
        // (the container element acquisition) would look like it let the
        // parameter escape.
        if let HirCallTarget::Builtin(id) = target {
            return !axle_hir::builtins::builtin_retains_arg(*id);
        }
        let Some(fid) = ownership.resolve(target) else {
            return false;
        };
        native_fns.contains(&fid) && !ownership.retains_arg_async(target, i)
    };
    program
        .functions
        .iter()
        .map(|f| {
            if f.is_native || f.is_async || f.async_frame.is_some() {
                return Vec::new();
            }
            let self_id = f
                .params
                .first()
                .filter(|p| p.name == SELF_PARAM_NAME)
                .map(|p| p.id.0);
            let captured = captured_params_with(&f.body, self_id, &borrows_for_the_call);
            f.params
                .iter()
                .map(|p| !captured.contains(&p.id.0))
                .collect()
        })
        .collect()
}
