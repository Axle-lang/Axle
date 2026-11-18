//! The `own` parameters a body can only read as numbers.
//!
//! An exit that hands out a pointer cannot tell which of the adopted `own`
//! parameters the pointer was read through: a read of a `Param` leaves no
//! `LocalId` behind for the exit's alias sets to find, so every adopted
//! parameter is spared the release and leaks. A parameter whose every
//! occurrence in the body is an element read that yields a number, or a length,
//! has no way to put a pointer into any value, itself or one of its slots, so
//! the only value that can depend on it is one that names it.
//!
//! Entry: one body, before the entry bindings exist. Exit: the parameters no
//! pointer can have come from, and, for an exit value, the entry bindings it
//! does not name.

use std::collections::{HashMap, HashSet};
use std::ptr;

use axle_hir::visitor::{self, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue, LocalId, ParamId};

/// The parameters of a body every occurrence of which reads a number out of the
/// array it names, or its length.
struct ScalarReads {
    /// The parameters that occur some other way.
    carriers: HashSet<ParamId>,
    /// The receivers read in place, filed before they are visited as operands.
    in_place: HashSet<*const HirExpr>,
}

impl HirVisit for ScalarReads {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Index(index) if expr.ty.is_value_primitive() => {
                self.in_place.insert(ptr::from_ref(&*index.receiver));
            }
            HirExprKind::ArrayLen(length) => {
                self.in_place.insert(ptr::from_ref(&*length.receiver));
            }
            HirExprKind::Param(param) => {
                if !self.in_place.remove(&ptr::from_ref(expr)) {
                    self.carriers.insert(*param);
                }
            }
            _ => {}
        }
        visitor::walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Param(param) = lvalue {
            self.carriers.insert(*param);
        }
        visitor::walk_hir_lvalue(self, lvalue);
    }
}

/// Reads one expression for the parameters it names.
struct NamedParams {
    named: HashSet<ParamId>,
}

impl HirVisit for NamedParams {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(param) = &expr.kind {
            self.named.insert(*param);
        }
        visitor::walk_hir_expr(self, expr);
    }
}

/// The parameters of `f` no pointer can have been read through, as the
/// entry-binding locals the walk later mints for them.
#[derive(Debug, Default)]
pub(in super::super) struct ScalarReadParams {
    entry_bindings: HashMap<LocalId, ParamId>,
}

impl ScalarReadParams {
    /// The parameters of `f` that occur only as a number read out of an array or
    /// as its length. The receiver is excluded: it is named `self`, not by a
    /// `Param`, so its occurrences are not the ones counted here.
    pub(in super::super) fn parameters_of(f: &HirFunction) -> HashSet<ParamId> {
        let mut reads = ScalarReads {
            carriers: HashSet::new(),
            in_place: HashSet::new(),
        };
        reads.visit_block(&f.body);
        let receiver = f.receiver_param();
        f.params
            .iter()
            .map(|param| param.id)
            .filter(|param| Some(*param) != receiver)
            .filter(|param| !reads.carriers.contains(param))
            .collect()
    }

    /// Record `binding` as the entry binding of `param`, a parameter
    /// [`Self::parameters_of`] answered.
    pub(in super::super) fn note(&mut self, binding: LocalId, param: ParamId) {
        self.entry_bindings.insert(binding, param);
    }

    /// The entry bindings whose parameter `value` does not name.
    ///
    /// Such a value cannot read the parameter's storage when it is evaluated, nor
    /// carry a pointer into it, so an exit handing it out may release the
    /// parameter.
    pub(in super::super) fn unnamed_by(&self, value: &HirExpr) -> HashSet<LocalId> {
        let mut names = NamedParams {
            named: HashSet::new(),
        };
        names.visit_expr(value);
        self.entry_bindings
            .iter()
            .filter(|(_, param)| !names.named.contains(param))
            .map(|(binding, _)| *binding)
            .collect()
    }
}
