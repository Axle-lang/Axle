//! Memory-behaviour summary for hover.
//!
//! Surfaces how the compiler will treat the local / parameter under the
//! cursor: its storage tier (the 4-tier model — stack / arena / owned
//! heap / shared-refcounted — plus borrow), the parameter ownership
//! contract (`&` / `mut` / `own`), whether it is reassigned, and whether
//! sema keeps it in a register or materialises an addressable slot. Every
//! fact is read off sema's stamps (`HirType::type_tier`, `slot_class`,
//! `ownership`) or a precise write-target walk — nothing is re-derived.

use axle_common::OwnershipKind;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::ty::Tier;
use axle_hir_core::verdict::SlotClass;

/// Which binding a hover is about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bind {
    Local(LocalId),
    Param(ParamId),
}

/// A markdown "Memory behaviour" block for the local / parameter `kind`
/// refers to, or `None` for any other expression kind.
pub fn describe(kind: &HirExprKind, func: &HirFunction) -> Option<String> {
    let (ty, ownership, slot, bind) = match kind {
        HirExprKind::Local(id) => {
            let l = func.locals.iter().find(|l| l.id == *id)?;
            (&l.ty, None, l.slot_class, Bind::Local(*id))
        }
        HirExprKind::Param(id) => {
            let p = func.params.iter().find(|p| p.id == *id)?;
            (&p.ty, Some(p.ownership), p.slot_class, Bind::Param(*id))
        }
        _ => return None,
    };
    Some(render(ty, ownership, slot, bind.is_written_in(func)))
}

fn render(
    ty: &HirType,
    ownership: Option<OwnershipKind>,
    slot: SlotClass,
    mutated: bool,
) -> String {
    let mut lines = vec!["**Memory behaviour**".to_string()];
    if let Some(o) = ownership {
        lines.push(format!("- Ownership: {}", ownership_label(o)));
    }
    lines.push(format!("- Storage: {}", storage_label(ty)));
    lines.push(format!(
        "- Mutation: {}",
        if mutated {
            "reassigned in this function"
        } else {
            "never reassigned"
        }
    ));
    lines.push(format!(
        "- Slot: {}",
        match slot {
            SlotClass::Direct => "kept in a register (no address taken)",
            SlotClass::Alloca => "addressable (`alloca` — reassigned or `&`-taken)",
        }
    ));
    lines.join("\n")
}

fn ownership_label(o: OwnershipKind) -> &'static str {
    match o {
        OwnershipKind::Borrowed => "borrowed — read-only by contract, caller keeps ownership",
        OwnershipKind::Mutable => "mut — the callee may write the argument, caller keeps ownership",
        OwnershipKind::Owned => "owned — ownership transferred in (`own`)",
    }
}

/// What the **declared type** says about storage.
///
/// Deliberately not "where the value lives": the escape passes rewrite the
/// allocation node and leave the annotation alone, so a value promoted to the
/// stack or the arena still types as `HeapOwned<T>` — see
/// [`HirType::type_tier`]. The `own` label therefore reads as the ownership the
/// source declared, which is true of a promoted value too, rather than
/// promising a heap allocation that may not happen.
fn storage_label(ty: &HirType) -> &'static str {
    match ty.type_tier() {
        Some(Tier::Stack) => "stack",
        Some(Tier::Arena) => "arena — bump-allocated, freed at scope exit",
        Some(Tier::Heap) => {
            "owned (`own`) — freed when it leaves scope; the \
                            compiler may place it on the stack or in the arena"
        }
        Some(Tier::Shared) => "shared, reference-counted (`shared`)",
        None => match ty {
            HirType::Borrow(_) => "borrow (`&`) — non-owning view",
            HirType::HeapWeak(_) => "weak reference — does not keep the value alive",
            _ => "value (stack)",
        },
    }
}

impl Bind {
    /// Whether the binding is ever the target of an assignment / compound /
    /// inc-dec in the function body.
    fn is_written_in(self, func: &HirFunction) -> bool {
        let mut v = MutFinder {
            bind: self,
            found: false,
        };
        walk_hir_function(&mut v, func);
        v.found
    }
}

struct MutFinder {
    bind: Bind,
    found: bool,
}

impl HirVisit for MutFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if let Some(lv) = expr.lvalue_write_target() {
            let hit = matches!(
                (self.bind, lv),
                (Bind::Local(id), HirLValue::Local(t)) if *t == id,
            ) || matches!(
                (self.bind, lv),
                (Bind::Param(id), HirLValue::Param(t)) if *t == id,
            );
            if hit {
                self.found = true;
                return;
            }
        }
        walk_hir_expr(self, expr);
    }
}
