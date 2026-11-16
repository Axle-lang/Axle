//! The names in one body that hold storage the **caller** transferred to it.
//!
//! Read by `returns_fresh`: a transferred name handed back makes the caller the
//! sole owner again. Flow-insensitive, which loses a release and never invents
//! one.

use std::collections::HashSet;

use axle_hir::visitor::{self, HirVisit};
use axle_hir::{HirFunction, HirStmt, HirStmtKind, LocalId, ParamId};

use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::program::collectors::peel_to_backed;

/// The names in one body that hold storage the caller transferred to it.
///
/// Two sets rather than one predicate, because the second is derived from the
/// first: an `own` parameter, and a local whose declaration binds one
/// (`let c = n; … return c;`). Both are reached through the same peeler the
/// release ledger uses ([`peel_to_backed`]), so "which name is this" cannot mean
/// one thing here and another where the release is filed.
///
/// A name the body writes is excluded from both. A parameter slot (`n = other;`)
/// or a local slot may be made to hold something else entirely, and the
/// transfer proved nothing about *that*.
pub(in super::super) struct Transferred {
    /// Every `own` parameter the caller passed and the body
    /// never wrote through its own slot — the injected receiver excepted.
    pub(in super::super) params: HashSet<ParamId>,
    /// Every never-reassigned local declared from one of them.
    pub(in super::super) locals: HashSet<LocalId>,
}

impl Transferred {
    /// The transferred names of `f`, given the locals and parameters its body
    /// writes (`axle_hir::collect_binding_writes`).
    pub(in super::super) fn of(
        f: &HirFunction,
        written_locals: &HashSet<LocalId>,
        written_params: &HashSet<ParamId>,
    ) -> Self {
        let self_param = f.receiver_param();
        let params: HashSet<ParamId> = f
            .params
            .iter()
            // A receiver is injected rather than passed, and `own self` does
            // retain the argument; excluding it withholds rather than derives,
            // so a body returning its receiver stays unproven and the caller
            // takes no release the callee's own exit might also take.
            .filter(|p| Some(p.id) != self_param)
            .filter(|p| p.ownership.retains_argument())
            .filter(|p| !written_params.contains(&p.id))
            .map(|p| p.id)
            .collect();

        let mut binder = TransferredLocals {
            self_param,
            params: &params,
            written: written_locals,
            locals: HashSet::new(),
        };
        visitor::walk_hir_block(&mut binder, &f.body);
        let locals = binder.locals;
        Self { params, locals }
    }
}

/// The locals declared from a transferred parameter — `let c = n;`.
struct TransferredLocals<'a> {
    self_param: Option<ParamId>,
    params: &'a HashSet<ParamId>,
    written: &'a HashSet<LocalId>,
    locals: HashSet<LocalId>,
}

impl HirVisit for TransferredLocals<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = &d.init {
                if let Some(Backed::Param(p)) = peel_to_backed(init, self.self_param) {
                    if self.params.contains(&p) && !self.written.contains(&d.local) {
                        self.locals.insert(d.local);
                    }
                }
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::collect_binding_writes;

    use axle_hir::naming;

    use super::*;
    use crate::tests;

    /// The transferred parameter names and transferred local names of the function
    /// whose name ends with `function` in `source`, each in table order.
    fn transferred_names(source: &str, function: &str) -> (Vec<String>, Vec<String>) {
        let program = tests::analyze_code_uninlined(source);
        let f = program
            .functions
            .iter()
            .find(|f| f.name.ends_with(function))
            .expect("the fixture declares the function");
        let writes = collect_binding_writes(&f.body);
        let transferred = Transferred::of(f, &writes.locals, &writes.params);
        let params: Vec<String> = f
            .params
            .iter()
            .filter(|p| transferred.params.contains(&p.id))
            .map(|p| p.name.clone())
            .collect();
        // The entry binding `own_params` mints for an owned parameter is a
        // compiler-made local standing for the parameter itself: only the
        // names the source wrote are of interest here.
        let locals: Vec<String> = f
            .locals
            .iter()
            .filter(|l| transferred.locals.contains(&l.id))
            .filter(|l| !naming::is_internal(&l.name))
            .map(|l| l.name.clone())
            .collect();
        (params, locals)
    }

    /// An `own` parameter is transferred to the body, a borrowed one is not.
    #[test]
    fn test_transferred_an_own_parameter_is_transferred_and_a_borrowed_one_is_not() {
        let source = "fn ownedOnly(own xs : i64[]) : i64 {
    return xs[0];
}
fn borrowedOnly(xs : i64[]) : i64 {
    return xs[0];
}
";
        assert_eq!(
            transferred_names(source, "ownedOnly").0,
            vec!["xs".to_string()]
        );
        assert!(transferred_names(source, "borrowedOnly").0.is_empty());
    }

    /// `let c = xs` names the transferred buffer, so the local is transferred too.
    #[test]
    fn test_transferred_a_local_renamed_from_an_own_parameter_is_transferred() {
        let (params, locals) = transferred_names(
            "fn renamed(own xs : i64[]) : i64 {
    let c : i64[] = xs;
    return c[0];
}
",
            "renamed",
        );
        assert_eq!(params, vec!["xs".to_string()]);
        assert_eq!(locals, vec!["c".to_string()]);
    }

    /// The receiver is injected rather than passed, so an `own self` is not among
    /// the transferred parameters.
    #[test]
    fn test_transferred_an_own_receiver_is_excluded_from_the_parameters() {
        let (params, _) = transferred_names(
            "class Cell {
    pub(file) a : i64[];

    constructor(n : i64) {
        self.a = new i64[n];
    }

    drop() {
        drop self.a;
    }

    pub fn first(own self) : i64 {
        return self.a[0];
    }
}
",
            "first",
        );
        assert!(params.is_empty(), "{params:?}");
    }

    /// A local the body rewrites may hold something else by the time it is read, so
    /// the transfer of the parameter it was declared from proves nothing about it.
    #[test]
    fn test_transferred_a_renamed_local_the_body_rewrites_is_not_transferred() {
        let (params, locals) = transferred_names(
            "fn rewritten(own xs : i64[]) : i64 {
    let mut c : i64[] = xs;
    c = new i64[2];
    return c[0];
}
",
            "rewritten",
        );
        assert_eq!(params, vec!["xs".to_string()]);
        assert!(locals.is_empty(), "{locals:?}");
    }

    /// A borrowed parameter is never transferred, so a local renamed from it is not
    /// transferred either.
    #[test]
    fn test_transferred_a_local_renamed_from_a_borrowed_parameter_is_not_transferred() {
        let (params, locals) = transferred_names(
            "fn borrowedRename(xs : i64[]) : i64 {
    let c : i64[] = xs;
    return c[0];
}
",
            "borrowedRename",
        );
        assert!(params.is_empty(), "{params:?}");
        assert!(locals.is_empty(), "{locals:?}");
    }

    /// A local built by its own allocation names no transferred buffer, whatever
    /// else the body does with the parameter.
    #[test]
    fn test_transferred_a_local_from_its_own_allocation_is_not_transferred() {
        let (params, locals) = transferred_names(
            "fn fresh(own xs : i64[]) : i64 {
    let c : i64[] = new i64[2];
    return c[0] + xs[0];
}
",
            "fresh",
        );
        assert_eq!(params, vec!["xs".to_string()]);
        assert!(locals.is_empty(), "{locals:?}");
    }
}
