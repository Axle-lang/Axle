//! Parameter / local binding types — `HirParameter`, `HirLocal`,
//! `SlotClass`, `ParamAbiAttrs`. These describe **how a binding
//! lives** (SSA register vs. entry-block alloca) and **what LLVM
//! attributes are stamped on it** (nonnull, noundef). The actual
//! decisions are made by sema passes; codegen consumes the
//! annotated fields without re-deriving them.

use crate::ids::{LocalId, ParamId};
use crate::ty::HirType;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;

/// Storage class for a parameter — picked by sema's
/// `slot_class_annotate` pass and consumed by codegen's
/// `bind_parameters`. `Direct` keeps the LLVM SSA value on the
/// register/argument; `Alloca` materialises an entry-block alloca
/// so the binding survives mutation or has its address taken.
///
/// Default is `Alloca` (conservative): a HIR built without the
/// annotate pass — ad-hoc test code, hand-rolled fixtures —
/// produces correct (if unoptimised) LLVM. Sema downgrades to
/// `Direct` only after proving the param is read-only and not
/// `&param`-taken.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SlotClass {
    /// Read-only, non-address-taken — keep on the register.
    Direct,
    /// Mutated or `&`-taken — needs a real entry-block alloca.
    #[default]
    Alloca,
}

/// One parameter of a function — resolved name, type, ownership, id.
#[derive(Debug, Default, Clone)]
pub struct HirParameter {
    pub id: ParamId,
    pub name: String,
    pub ty: HirType,
    pub ownership: OwnershipKind,
    pub span: Span,
    pub noalias: bool,
    /// Storage class decided by sema's `slot_class_annotate` pass.
    /// See [`SlotClass`].
    pub slot_class: SlotClass,
    /// LLVM-ABI parameter attribute summary, stamped by sema's
    /// `analysis::param_abi_attrs::run`. Codegen reads these
    /// fields and applies the matching `nonnull` / `noundef`
    /// LLVM param attributes without re-deriving the rule from
    /// the `HirType` — "codegen reads, sema decides".
    pub abi_attrs: ParamAbiAttrs,
}

impl HirParameter {
    /// Build the implicit `self` parameter for an instance method
    /// on `class`. Uses [`ParamId::new(0)`] (always the first
    /// slot), the canonical `SELF_PARAM_NAME`, and
    /// `OwnershipKind::Borrowed`. Mirrors the spelling sema's HIR
    /// builder emits, so call sites that need the same shape (the
    /// preregister-signatures pass, the stdlib synthesiser, ad-hoc
    /// tests) reach for one constructor instead of redeclaring
    /// every field. Every field is canonical at this call —
    /// there's no per-site choice to make, so positional args
    /// stay readable.
    pub fn self_param(class: crate::ids::TypeId, span: Span) -> Self {
        Self {
            id: ParamId::new(0),
            name: crate::naming::SELF_PARAM_NAME.to_string(),
            ty: HirType::User(class),
            ownership: OwnershipKind::Borrowed,
            span,
            ..Default::default()
        }
    }
}

/// LLVM-ABI parameter attribute summary. Sema computes the values
/// from the type + ownership rules and stamps them on every
/// `HirParameter`; codegen lowers the booleans directly to LLVM
/// attributes (`nonnull`, `noundef`, …).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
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
}

/// One local binding introduced inside a function body.
#[derive(Debug, Clone)]
pub struct HirLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: HirType,
    pub span: Span,
    /// Storage class decided by sema's `slot_class::run` pass. The
    /// pass downgrades locals from the default `Alloca` to `Direct`
    /// when their body has no `Assign` / `Compound` / `IncDec`
    /// targeting them and no `&local` operator anywhere in the
    /// function body. A `Direct` local holds the init's SSA value
    /// straight in `EmitState::locals` — codegen skips the
    /// `alloca`/`store`/`load` chain that mem2reg would have
    /// collapsed at `-O1+`, mirroring the existing
    /// `HirParameter::slot_class` behaviour for read-only params.
    pub slot_class: SlotClass,
    /// `true` when this local owns an `AxleString` returned from a
    /// `#[axle_native]` shim. Codegen emits `axle_string_free` at
    /// function exit. Populated by
    /// `analysis::ffi_string_ownership::compute`.
    pub owns_ffi_string: bool,
}
