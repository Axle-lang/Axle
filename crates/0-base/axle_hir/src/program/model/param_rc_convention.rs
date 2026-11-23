//! The refcount calling convention of a `Shared<T>` parameter: whether the
//! callee may co-own its argument or provably only borrows it.
//!
//! Entry: `hir_passes::param_rc_convention` proved non-retention and caller
//! dominance. Exit: `refcount_balance` reads the stamp and emits no count
//! operation on a `Borrows` parameter; codegen reads it only to refuse, as an
//! internal error, a release that names such a parameter.

/// The per-parameter refcount calling convention for a strong-refcounted
/// `Shared<T>` (`HeapShared` / `Nullable<HeapShared>`) argument — whether the
/// callee **retains** its argument (co-owns it past return) or merely
/// **borrows** it for the duration of the call.
///
/// The default is [`Consumes`](ParamRcConvention::Consumes): a callee is
/// assumed to take co-ownership (store the reference into a field / element,
/// return it, spawn it, …), so the caller passes an owned reference and every
/// balancing `RefcountInc` the store side needs is emitted. This is the sound
/// floor — a HIR built without the stamping pass, or a param whose retention
/// cannot be ruled out, keeps `Consumes` and every refcount node stays in
/// place.
///
/// [`Borrows`](ParamRcConvention::Borrows) is a *downgrade* stamped by
/// `hir_passes::param_rc_convention` **only** on two proofs: the reference
/// escapes through no channel, and every call site passes a reference that
/// dominates the call (a stable caller binding that outlives it). Under them
/// the callee's would-be inc-on-retain / dec-on-owning-path is net-zero, so
/// `refcount_balance` emits neither; codegen transcribes whatever sema emitted
/// and holds no second elision.
/// A wrong `Borrows` is a
/// use-after-free — the skipped dec frees a still-referenced block — so the
/// stamp is only ever applied on the proof, never on the absence of evidence.
/// A two-variant enum, not a `bool` (CONV-015).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ParamRcConvention {
    /// The callee may co-own the argument past return — the sound default.
    /// Every refcount node the retain / release accounting needs is emitted.
    #[default]
    Consumes,
    /// The callee provably borrows the argument for the call only, and both
    /// the non-retention and caller-dominance proofs held — the net-zero
    /// inc/dec pair is elided on both sides.
    Borrows,
}
