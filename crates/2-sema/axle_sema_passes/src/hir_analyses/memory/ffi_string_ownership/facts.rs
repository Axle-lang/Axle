//! The callee-side facts the owned-string analysis reads.
//!
//! Snapshotted once per program under a shared borrow, before the mutable
//! per-function loop that stamps the flag — the registries this reads are
//! program-wide and never change while a function is being annotated.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;
use axle_sema_facts::place::escape::trivial_struct_types;

use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};

/// The callee facts the candidate and disqualifier walks share, snapshotted
/// once per program under a shared borrow before the mutable per-function
/// loop. They travel together through every step of this pass, so they are
/// one named group rather than four positionals (CONV-014).
pub(crate) struct OwnedStringFacts {
    /// The owned-buffer producer sets — native shims handing back a
    /// malloc-backed `AxleString`, and user functions proven to transfer their
    /// result. Held as the shared pair rather than rebuilt here: the two are
    /// only meaningful together and a local rebuild drops the exclusion that
    /// keeps a receiver-field return out (see
    /// [`axle_sema_facts::ownership::strings`]).
    pub(super) producers: OwnedStringProducers,
    /// Every `is_native` function id — a callee with **no Axle body**, whose
    /// argument contract is therefore exactly its declared signature: there
    /// is no body to prove anything about.
    native_fns: HashSet<u32>,
    /// Shared call-target resolution + per-parameter `own` lookup.
    pub(super) ownership: OwnershipFacts,
    /// What a launch's proof reads for a value other than a `string` — read
    /// off the stamps `drop_insertion` left, when it has run.
    callees: CalleeVerdicts,
    /// Per `FunctionId.0` → per parameter position: `true` when that
    /// parameter's pointer is **proven** not to escape the callee's frame.
    ///
    /// An absent function (native, async — anything with no walkable body) and
    /// an absent position both read `false`, so the absence of a proof is never
    /// mistaken for one. That is the whole safety argument: a wrong `true` here
    /// frees a pointer the callee still holds.
    non_retaining: Vec<Vec<bool>>,
    /// Struct value types with no registered teardown. A value of one lives in
    /// its frame and releases nothing it holds, which is what lets a candidate
    /// stored into it stay freeable — the same fact the escape analysis reads.
    trivial_structs: HashSet<TypeId>,
}

impl OwnedStringFacts {
    /// Snapshot every callee fact this pass reads.
    pub(crate) fn build(program: &HirProgram) -> Self {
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
        let non_retaining = non_retaining_params(program, &ownership);
        Self {
            producers: OwnedStringProducers::build(program),
            native_fns,
            non_retaining,
            ownership,
            callees: CalleeVerdicts::from_stamps(program),
            trivial_structs: trivial_struct_types(program),
        }
    }

    /// The callee argument-ownership facts this snapshot was built on, for a
    /// pass that reads both and must not derive them twice.
    pub(crate) fn ownership(&self) -> &OwnershipFacts {
        &self.ownership
    }

    /// `true` when `ty` is a struct **value** whose type carries no teardown.
    pub(super) fn is_trivial_struct(&self, ty: &HirType) -> bool {
        matches!(ty, HirType::User(id) if self.trivial_structs.contains(id))
    }

    /// `true` when `init` is a struct literal whose value is trivially
    /// finalized — the one aggregate a candidate may be stored into and still
    /// be freed at scope exit.
    ///
    /// Only that shape releases nothing it holds. An enum payload owns its
    /// string unconditionally (`DropEnumPayload`), a dynamic array's
    /// `FreeArray` walks its elements, and a dtor-bearing struct frees what its
    /// fields own — confining any of those would free the candidate twice.
    pub(super) fn confines_aggregate(&self, init: &HirExpr) -> bool {
        matches!(&init.kind, HirExprKind::StructInit(_)) && self.is_trivial_struct(&init.ty)
    }

    /// What decides whether an awaited value is the awaiter's.
    pub(super) fn result_proofs(&self) -> ResultProofs<'_> {
        ResultProofs {
            ownership: &self.ownership,
            strings: &self.producers,
            callees: &self.callees,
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
    /// * A **builtin** is answered by its append-only retention row
    ///   ([`builtins::builtin_retains_arg`]) — every builtin reads its operand
    ///   and keeps nothing, so a candidate handed to `Console::print(s)` stays
    ///   owned by this scope. Routing a builtin through the unresolved default
    ///   instead would drop the flag and leak one buffer per call.
    ///
    /// * A declared `own` parameter — and **any** `async` callee, whose frame
    ///   keeps every argument it is handed — moves the buffer out.
    ///
    /// * A callee with **no body** (a native shim, whichever call-target
    ///   spelling) is answered by its declared signature: a borrowed
    ///   `AxleString` parameter is a view it copies out of when it retains
    ///   anything (`setBody` → `body.as_str().to_string()`), so the candidate
    ///   keeps its flag and its per-iteration free. Reading the same shim two
    ///   ways because one site spells it `Method` and another `Function` is
    ///   the spelling question the rule must not turn on.
    ///
    /// * A callee **with a body** moves the buffer unless a per-parameter
    ///   proof ([`Self::param_proven_non_retaining`]) clears it. Only stdlib
    ///   collection mutators carry the precise `container_move` stamp, so a
    ///   bodied method that parks a borrowed argument in an owned field
    ///   (`Box.set(v)` → `self.s = v`) has nothing else to capture it; a
    ///   blanket "a bodied callee retains", though, is an assumption that
    ///   leaks one buffer per call at every method that merely reads its
    ///   argument.
    ///
    /// When no proof exists — an async body, a carried stdlib body, an
    /// unresolvable target (which [`Self::callee_has_body`] treats as *having*
    /// a body, there being no signature to trust) — the buffer is treated as
    /// retained, so the flag drops. Dropping the flag
    /// leaks, which is memory-safe; keeping it would free a pointer the callee
    /// still holds — a use-after-free. The conservative direction is always to
    /// drop.
    pub(crate) fn moves_string_into_callee(&self, target: &HirCallTarget, i: usize) -> bool {
        // Read the per-builtin retention off the SSOT table rather than the
        // `Builtin` spelling — the append-only `BUILTINS` table means a future
        // retaining builtin must not be silently classed as non-moving (a
        // leaked owned string).
        if let HirCallTarget::Builtin(id) = target {
            return builtins::builtin_retains_arg(*id);
        }

        // A declared `own` parameter moves whatever the body does, and an
        // `async` callee frames every argument it is handed — both read off
        // the shared facts (`retains_arg_async` falls back to the declared
        // convention, so this one call covers both).
        if self.ownership.retains_arg_async(target, i) {
            return true;
        }

        // A callee with **no body** is answered by its signature alone: there is no
        // code to prove anything about, and a native shim's `AxleString` parameter
        // is a borrowed view it copies out of when it retains. Demanding a body proof
        // here would call every shim retaining — reversing the fact, not sharpening it.
        if !self.callee_has_body(target) {
            return false;
        }

        // A callee *with* a body: only a proof clears it. A blanket "a method with a
        // body retains" is an assumption, and it leaks one string per call at every
        // such site. Absent a proof — an async body, a carried stdlib body, an
        // unresolvable target — this stays `true`: the caller leaks rather than dangles.
        !self.param_proven_non_retaining(target, i)
    }
}

/// Per `FunctionId.0` → per parameter position: is that parameter proven not
/// to escape its callee's frame?
///
/// The walk is
/// [`axle_sema_facts::ownership::param::capture::captured_params_with`], the
/// single shared capture enumeration already read by `param_rc_convention` (to
/// downgrade a `Shared<T>` parameter to `Borrows`) and by
/// `hir_analyses::param_ref_attrs` (as the LLVM `nocapture` fact, where a wrong
/// answer is undefined behaviour). It marks a parameter captured the instant
/// its bare value reaches anything that is not a pure read-through, and a bare
/// parameter reaching its generic descent is captured by a backstop arm — so an
/// unmodelled escape route defaults to *captured*.
///
/// # The one thing this pass tells the walk that the others do not
///
/// A call argument captures, by default, because the callee might keep it.
/// Under that default the proof clears almost nothing: reading a string
/// *is* a call (`s.length` lowers to `__stringLength(s)`), so any method that
/// so much as measures its argument would look retaining — a method whose
/// whole body is `self.n = self.n + s.length` among them, leaking its
/// argument once per call.
///
/// So the policy clears one case — an argument handed to a callee with **no
/// body** whose declared parameter is not `own`. That is not a new trust:
/// [`OwnedStringFacts::moves_string_into_callee`] already answers a *direct* call to such
/// a shim from its signature, on the grounds that a native's `AxleString`
/// parameter is a borrowed view it copies out of when it retains anything.
/// This applies the same reading one level deeper — to decide whether the
/// *enclosing body* lets its own parameter escape — so a shim that stashed a
/// borrowed argument would already be a use-after-free at the direct call
/// site. Same exposure, not more.
///
/// A body-to-body chain (`feed(s)` calling `helper(s)`) stays conservative:
/// clearing it needs a call-graph fixpoint over the retention set, which this
/// does not attempt.
///
/// A **carried stdlib body is walked like any other**, and the distinction that
/// makes that sound is between *walking* a body and *inferring from a stamp*.
///
/// Deriving retention from the absence of `ContainerMove::Consumes` would be a
/// false proof — only element parameters are ever stamped, so a
/// metadata-reconstructed trait default doing `self.s = param` would read as
/// "proven non-retaining" and the caller would free a buffer the field still
/// points at. Walking answers from the code instead: that same body's `self.s =
/// param` marks the parameter captured, exactly as it would in a hand-written
/// function.
///
/// A carried body is a *complete* lowered body — it arrives with its
/// drop-insertion and refcount statements already in place, which is why the
/// **mutating** transforms skip it; a read-only capture walk has no such
/// reason.
///
/// Skipping it costs one leaked buffer per call at every stdlib collection
/// accessor — `m.getOrDefault(k, d)` among them — because an empty row reads
/// as "retaining" for every parameter.
///
/// The genuinely unanalysable bodies keep the empty row rather than an optimistic
/// one, for the same reasons `param_rc_convention` skips them: an `extern "C"` callee
/// has no body to walk, and an `async` one heap-frames every argument.
///
/// Each row is a projection of the **retention** table (`retains_arg_async`),
/// not a second capture walk. The capture walk treats forwarding or an aggregate
/// store as escape, which disagreed with the retention scan and leaked every
/// string a callee merely parsed; retention is the question a caller freeing its
/// buffer asks.
fn non_retaining_params(program: &HirProgram, ownership: &OwnershipFacts) -> Vec<Vec<bool>> {
    program
        .functions
        .iter()
        .map(|f| {
            if f.is_native || f.is_async || f.async_frame.is_some() {
                return Vec::new();
            }
            let target = HirCallTarget::Function(f.id);
            (0..f.params.len())
                .map(|i| !ownership.retains_arg_async(&target, i))
                .collect()
        })
        .collect()
}
