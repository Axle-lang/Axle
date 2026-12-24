//! What a hover says of the memory behind a local or a parameter: who holds the
//! value, and when it is released.
//!
//! One line, in the words of the language. A number, which nobody releases, gets
//! none. Every fact is one sema stamped, but the reassignment, which is asked of
//! the writes of the body.

use axle_common::OwnershipKind;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::{HirType, Tier};

use axle_hir::expr::{HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::query::Probe;

/// The local or the parameter a hover is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Binding {
    Local(LocalId),
    Param(ParamId),
}

impl Binding {
    /// The binding an expression reads, when it is one.
    pub(super) fn read_by(kind: &HirExprKind) -> Option<Self> {
        match kind {
            HirExprKind::Local(id) => Some(Self::Local(*id)),
            HirExprKind::Param(id) => Some(Self::Param(*id)),
            _ => None,
        }
    }

    /// Who holds the value, then whether the function reassigns the binding.
    /// `None` when there is nothing to say of either.
    pub(super) fn memory_section(self, function: &HirFunction) -> Option<String> {
        let holder = self.holder_label(function).map(str::to_string);
        let reassigned = self
            .is_written_in(function)
            .then(|| "**Reassigned** in this function.".to_string());

        let lines: Vec<String> = holder.into_iter().chain(reassigned).collect();
        (!lines.is_empty()).then(|| lines.join("\n\n"))
    }

    fn holder_label(self, function: &HirFunction) -> Option<&'static str> {
        match self {
            Self::Local(id) => holder_of(&function.local(id)?.ty),
            Self::Param(id) => {
                let param = function.params.iter().find(|p| p.id == id)?;
                match param.ty.is_value_primitive() {
                    true => None,
                    false => Some(parameter_holder(&param.ty, param.ownership)),
                }
            }
        }
    }

    fn is_written_in(self, function: &HirFunction) -> bool {
        function
            .body
            .any_expr(|expr| match expr.lvalue_write_target() {
                Some(target) if self.is(target) => Probe::Found,
                Some(_) | None => Probe::Descend,
            })
    }

    fn is(self, written: &HirLValue) -> bool {
        match (self, written) {
            (Self::Local(id), HirLValue::Local(target)) => *target == id,
            (Self::Param(id), HirLValue::Param(target)) => *target == id,
            _ => false,
        }
    }
}

/// Who holds the value of a parameter. An object lent to the function has the type
/// of an owned one, so its type speaks only when it names another holder.
fn parameter_holder(ty: &HirType, ownership: OwnershipKind) -> &'static str {
    match (ownership, ty.peel_nullable().type_tier()) {
        (OwnershipKind::Owned, _) | (_, Some(Tier::Heap)) => lender_of(ownership),
        (OwnershipKind::Borrowed | OwnershipKind::Mutable, _) => {
            holder_of(ty).unwrap_or(lender_of(ownership))
        }
    }
}

/// How a parameter came in.
fn lender_of(ownership: OwnershipKind) -> &'static str {
    match ownership {
        OwnershipKind::Borrowed => "**Borrowed** · read only here, the caller keeps it.",
        OwnershipKind::Mutable => "**Borrowed as `mut`** · the caller sees every change.",
        OwnershipKind::Owned => "**Taken with `own`** · this function releases it.",
    }
}

/// Who holds a value of type `ty`; `None` when the type alone does not say.
///
/// This is what the declaration promises, not where the value lives: the compiler
/// may place an owned object on the stack, and it is released at the same point.
fn holder_of(ty: &HirType) -> Option<&'static str> {
    let ty = ty.peel_nullable();
    match ty.type_tier() {
        Some(Tier::Heap) => {
            Some("**Owned** · released at the end of its scope, unless it is given away.")
        }
        Some(Tier::Shared) => Some("**Shared** · released when its last holder lets go."),
        Some(Tier::Arena) => Some("**Scoped** · released with everything else its scope made."),
        Some(Tier::Stack) => None,
        None => match ty {
            HirType::HeapWeak(_) => {
                Some("**Weak** · does not keep the value alive, `upgrade` it to read it.")
            }
            HirType::Borrow(_) => Some("**Borrowed** · its owner releases it."),
            HirType::Ptr(_) => Some("**Raw pointer** · nothing tracks it, nothing releases it."),
            _ => None,
        },
    }
}
