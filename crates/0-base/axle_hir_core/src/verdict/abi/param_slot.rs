//! What is settled about a parameter at the ABI: the storage class its binding
//! takes, and the attributes its LLVM parameter may carry.

use crate::ty::SlotWindow;

/// Storage class for a parameter — picked by sema's
/// `slot_class` pass and consumed by codegen's
/// `bind_parameters`. `Direct` keeps the LLVM SSA value on the
/// register/argument; `Alloca` materialises an entry-block alloca
/// so the binding survives mutation or has its address taken.
///
/// Default is `Alloca` (conservative): a HIR built without the
/// annotate pass — ad-hoc test code, hand-rolled fixtures —
/// produces correct (if unoptimised) LLVM. Sema downgrades to
/// `Direct` only after proving the param is read-only and not
/// `&param`-taken.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotClass {
    /// Read-only, non-address-taken — keep on the register.
    Direct,
    /// Mutated or `&`-taken — needs a real entry-block alloca.
    #[default]
    Alloca,
}

/// LLVM-ABI parameter attribute summary. Sema computes the values
/// from the type + ownership rules and stamps them on every
/// `HirParameter`; codegen lowers the booleans directly to LLVM
/// attributes (`nonnull`, `noundef`, …).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ParamAbiAttrs {
    /// LLVM `nonnull` — the parameter's pointer value is
    /// guaranteed non-null at every call site. True for the
    /// owning / borrow pointer types (`HeapOwned`, `HeapShared`,
    /// `Borrow`, `ArenaRef`) that Axle rules out a null on.
    pub nonnull: bool,
    /// LLVM `noundef` — the parameter is always a fully
    /// initialised value (no `uninitialized` / `poison`).
    /// Axle's `let x : T = …` form requires an initialiser, so
    /// every parameter qualifies.
    pub noundef: bool,
    /// LLVM `noalias` (C's `restrict`) — this pointer parameter does
    /// not overlap any other the function accesses. Decided wholly by
    /// `param_abi_attrs::run`, OR-ing two sound sources: the source
    /// `@noalias` annotation (the author takes responsibility) and the
    /// structural rule that a lone `own<T>` pointer parameter has no
    /// sibling pointer to alias. A function with two or more pointer
    /// parameters gets no structural `noalias` (Axle does not reject
    /// mutable aliasing). Codegen applies the attribute only on
    /// pointer-shaped slots.
    pub noalias: bool,
    /// LLVM `readonly` — the function never writes to memory **through
    /// this pointer argument**. Stamped by sema's
    /// `hir_analyses::param_ref_attrs::run` only when a writes-through walk
    /// proves the body contains no write lvalue rooted at the parameter
    /// (`p.f = …`, `p[i] = …`, `*p = …`, `p.f++`, an `ArrayFill`/`Copy`
    /// into `p`) **and** the parameter's pointer never escapes (never
    /// passed to a call, stored, returned, or address-taken — an escaped
    /// copy could be written through an alias).
    ///
    /// Conservative by construction: any use it cannot prove read-only leaves
    /// the bit `false`.
    ///
    /// Never derived from [`OwnershipKind::Borrowed`], which is not enforced
    /// read-only — `self` is `Borrowed` yet a method writes `this.field`.
    /// Codegen applies it only on pointer-shaped slots.
    #[serde(default)]
    pub readonly: bool,
    /// LLVM `nocapture` — the function does not capture this pointer
    /// argument (no copy of it outlives the call). Stamped by
    /// `hir_analyses::param_ref_attrs::run` only when the parameter's pointer
    /// provably does not escape (never returned, thrown, stored into
    /// memory / an aggregate, passed to a call, spawned, captured by a
    /// closure, or address-taken) **and** its type is an escapable-ref
    /// shape (`HeapOwned` / `HeapShared` / `HeapWeak` / `Borrow` /
    /// `ArenaRef` / `User` / their `Nullable`).
    ///
    /// `Array` / `Function` / `Future` / `Ptr` are excluded — the attribute
    /// would misstate their capture semantics. Conservative: any unmodelled
    /// escape route leaves the bit `false`. Codegen applies it only on
    /// pointer-shaped slots.
    #[serde(default)]
    pub nocapture: bool,
    /// LLVM `writeonly` — the function writes through this pointer
    /// argument but never reads its pointee. Stamped by
    /// `hir_analyses::param_ref_attrs::run` only when the body writes through
    /// the parameter (a write lvalue rooted at it), performs **no** read
    /// of its pointee (no read `Field`/`Index`/`Deref`/`TupleAccess`
    /// receiver, no read-modify-write, no `ArrayCopy` / `ArrayMove`
    /// source, no deep-projection write that could load an
    /// intermediate pointer),
    /// **and** the pointer never escapes. A dynamic array `T[]` is
    /// excluded outright: codegen's bounds guard loads the length header
    /// through the pointer, a read the HIR never carries. Mutually
    /// exclusive with `readonly`. Conservative: any unmodelled read leaves
    /// the bit `false`. Codegen applies it only on pointer-shaped slots.
    #[serde(default)]
    pub writeonly: bool,
    /// The window every call hands this integer parameter, when sema proved that
    /// every caller was held to it: the argument is stored through the window
    /// check at each call this program emits, and no caller outside the program
    /// can reach the function. Codegen lowers it to LLVM `range`.
    ///
    /// Stamped through [`HirParameter::set_entry_window`] by
    /// `hir_analyses::window_claims` alone, after `address_taken`. `None` states
    /// nothing, the direction that costs an optimisation and never a poison
    /// value: the attribute is a promise about *every* caller, so one that cannot
    /// be shown to be checked withholds it.
    ///
    /// Not persisted: it rests on the address-taken set of one compilation.
    #[serde(skip)]
    pub window: Option<SlotWindow>,
}
