//! The callees whose result is a buffer of scalars they built on the spot — a
//! result that provably reads none of its operands' storage.
//!
//! # Pipeline role
//!
//! Read at an exit by `walk::exit_retention::ExitRetention::locals_kept_by`, which
//! withholds every operand of a call whose result might name that operand's
//! storage. A buffer of scalars holds no pointer, so once it is also *new* it can
//! name nothing an operand owns, and the operands are free to be released.
//!
//! # Why the proof is the shape of the return
//!
//! Freshness by a local (`let b = new i8[n]; … return b;`) is not enough on its
//! own: the body may park `b` in a field of an operand before returning it, and
//! the operand's destructor then frees the buffer the caller was handed. So each
//! return path must hand back either the allocation expression itself, or a
//! local whose declaration allocated it and which the body otherwise only
//! indexes, measures or lends (`IndexOnlyLocals::lending_and_returning`): a
//! builder that fills a buffer and returns it, with no other name to park it
//! under.
//!
//! Which way it errs: towards holding, so towards leaking. A local re-bound,
//! stored, captured or passed to a call that may keep it stays withheld.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind,
    LocalId,
};
use axle_hir_facts::ownership::index_only::IndexOnlyLocals;
use axle_hir_facts::ownership::retention::OwnershipFacts;

/// Every callee whose each return is a fresh scalar buffer.
#[derive(Default)]
pub(in super::super) struct FreshArrayProducers {
    callees: HashSet<FunctionId>,
}

impl FreshArrayProducers {
    /// The callees of `program` that qualify; `facts` proves the loans a
    /// filled buffer may be lent through.
    pub(in super::super) fn of(program: &HirProgram, facts: &OwnershipFacts) -> Self {
        Self {
            callees: program
                .functions
                .iter()
                .filter(|f| f.returns_only_new_scalar_buffers() || Self::returns_filled(f, facts))
                .map(|f| f.id)
                .collect(),
        }
    }

    /// `true` when every return of `function` is a new scalar buffer or a local
    /// that holds one and that nothing else names.
    fn returns_filled(function: &HirFunction, facts: &OwnershipFacts) -> bool {
        if !function.is_rewritable_body() || !function.return_type.is_scalar_buffer() {
            return false;
        }
        let mut allocated = AllocatedLocals::default();
        allocated.visit_block(&function.body);
        let only_indexed = IndexOnlyLocals::lending_and_returning(&function.body, facts);
        function.returns_every(|value| {
            let filled = matches!(
                &value.kind,
                HirExprKind::Local(local)
                    if allocated.locals.contains(local) && only_indexed.holds(*local)
            );
            filled || value.is_array_allocation()
        })
    }

    /// `true` when `target` resolves to a callee in the set. The facts table
    /// answers in raw ids, so the id is typed here, at the boundary.
    pub(in super::super) fn call_yields_fresh_array(
        &self,
        target: &HirCallTarget,
        facts: &OwnershipFacts,
    ) -> bool {
        facts
            .resolve(target)
            .is_some_and(|fid| self.callees.contains(&FunctionId::new(fid)))
    }
}

/// The locals of a body whose declaration allocates a new array buffer.
#[derive(Default)]
struct AllocatedLocals {
    locals: HashSet<LocalId>,
}

impl HirVisit for AllocatedLocals {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if decl.init.as_ref().is_some_and(HirExpr::is_array_allocation) {
                self.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{FunctionId, HirProgram};
    use axle_hir_facts::ownership::retention::OwnershipFacts;

    use super::FreshArrayProducers;
    use crate::tests;

    /// One producer per shape a scalar buffer can be handed back in.
    const PRODUCERS: &str = "class Box {
    pub data : i64[];
    constructor() { self.data = new i64[1]; }
}
class Node {
    pub v : i64;
    constructor(v : i64) { self.v = v; }
}
fn direct(n : i64) : i64[] { return new i64[n]; }
fn filled(n : i64) : i64[] {
    let mut out = new i64[n];
    for (i of 0..n) { out[i] = i; }
    return out;
}
fn either(n : i64) : i64[] {
    if (n > 4) { return new i64[1]; }
    let mut out = new i64[n];
    out[0] = n;
    return out;
}
fn aliased(n : i64) : i64[] {
    let mut first = new i64[n];
    let mut second : i64[] = first;
    second[0] = n;
    return first;
}
fn passedOn(b : Box) : i64[] { return b.data; }
fn objects(n : i64) : Node[] {
    let mut out = new Node[n];
    return out;
}
fn main() : i32 { return 0; }
";

    fn id_of(program: &HirProgram, name: &str) -> FunctionId {
        program
            .functions
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.id)
            .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
    }

    /// Whether `name` is a fresh scalar-buffer producer.
    fn produces_fresh(name: &str) -> bool {
        let program = tests::analyze_code_uninlined(PRODUCERS);
        let facts = OwnershipFacts::build(&program);
        let producers = FreshArrayProducers::of(&program, &facts);
        producers.callees.contains(&id_of(&program, name))
    }

    #[test]
    fn test_fresh_arrays_a_returned_allocation_is_fresh() {
        assert!(produces_fresh("direct"));
    }

    /// A builder that fills a local and returns it hands back the buffer its
    /// declaration made, which nothing else names.
    #[test]
    fn test_fresh_arrays_a_filled_local_returned_is_fresh() {
        assert!(produces_fresh("filled"));
    }

    /// Every return is asked: a local on one path and an allocation on the
    /// other both qualify.
    #[test]
    fn test_fresh_arrays_mixed_fresh_returns_are_fresh() {
        assert!(produces_fresh("either"));
    }

    /// A buffer read into a second name before it is returned has two names,
    /// either of which could have parked it.
    #[test]
    fn test_fresh_arrays_a_local_with_a_second_name_is_not_fresh() {
        assert!(!produces_fresh("aliased"));
    }

    #[test]
    fn test_fresh_arrays_a_field_read_returned_is_not_fresh() {
        assert!(!produces_fresh("passedOn"));
    }

    /// A buffer of objects holds pointers, so freshness of the buffer says
    /// nothing about what its slots name.
    #[test]
    fn test_fresh_arrays_a_buffer_of_objects_is_not_a_scalar_producer() {
        assert!(!produces_fresh("objects"));
    }
}
