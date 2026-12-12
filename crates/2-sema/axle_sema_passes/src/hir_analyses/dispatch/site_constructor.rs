//! The constructor an allocation site runs, settled for every site.
//!
//! Lowering stamps [`axle_hir::expr::HirAllocation::ctor_fid`] on a `new C(args)` the
//! source wrote: it resolved the overload there, from the arguments. A site the
//! compiler synthesised — the box of a value flowing into a trait, the instance
//! a method called on a class name is given — has no argument list to resolve
//! against and is built with no answer.
//!
//! Entry: every name is registered and every body lowered. Exit: an allocation
//! of a class whose chain declares a constructor carries the one that runs, so
//! no later reader has to walk the hierarchy to learn it. A class with several
//! constructors is not answered for: only an argument list tells them apart,
//! and such a site was resolved where it was written.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Stamp the constructor on every allocation site lowering left unanswered.
pub(crate) fn run(program: &mut HirProgram) {
    let defaults = DefaultConstructors::of(program);
    if defaults.by_class.is_empty() {
        return;
    }
    SettleSites {
        defaults: &defaults,
    }
    .visit_program(program);
}

/// For each class, the constructor an allocation runs when its site named
/// none: the class's own when it declares exactly one, else the nearest
/// ancestor's that does.
struct DefaultConstructors {
    by_class: HashMap<TypeId, FunctionId>,
}

impl DefaultConstructors {
    fn of(program: &HirProgram) -> Self {
        let declared = Self::declared_by_class(program);
        let by_class = program
            .types
            .iter()
            .filter_map(|(class, _)| {
                program
                    .base_chain(*class)
                    .find_map(|level| Self::sole(&declared, level))
                    .map(|ctor| (*class, ctor))
            })
            .collect();
        Self { by_class }
    }

    /// Every constructor each class declares, in declaration order.
    fn declared_by_class(program: &HirProgram) -> HashMap<TypeId, Vec<FunctionId>> {
        let mut declared: HashMap<TypeId, Vec<FunctionId>> = HashMap::new();
        for function in &program.functions {
            if let HirFunctionKind::Constructor { class, .. } = &function.kind {
                declared.entry(*class).or_default().push(function.id);
            }
        }
        declared
    }

    /// The one constructor `class` declares, or `None` when it declares none or
    /// several.
    fn sole(declared: &HashMap<TypeId, Vec<FunctionId>>, class: TypeId) -> Option<FunctionId> {
        match declared.get(&class).map(Vec::as_slice) {
            Some([only]) => Some(*only),
            Some(_) | None => None,
        }
    }

    fn of_class(&self, class: TypeId) -> Option<FunctionId> {
        self.by_class.get(&class).copied()
    }
}

struct SettleSites<'a> {
    defaults: &'a DefaultConstructors,
}

impl HirVisitMut for SettleSites<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if expr.allocation_ctor_fid().is_some() {
            return;
        }
        let Some(class) = expr.allocation_ctor_type() else {
            return;
        };
        if let Some(ctor) = self.defaults.of_class(class) {
            expr.settle_allocation_ctor(ctor);
        }
    }
}
