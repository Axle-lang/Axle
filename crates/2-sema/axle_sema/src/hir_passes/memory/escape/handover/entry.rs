//! The door of the handover stamp: gather the program's tables once, then
//! stamp each function body under them.
//!
//! Entry: the program after the escape verdicts are stamped. Exit: every
//! launch in a function body carries its handover.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};
use axle_hir::{
    collect_binding_writes, HirFunction, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef,
    LocalId, ParamId, TypeId, TypeIndices,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::ownership::strings::OwnedStringProducers;

use super::fate::FateTables;
use super::last_use::{self, BlockScope, FunctionFacts};
use super::stamp;
use crate::hir_analyses::memory::launch_result::{AwaitedValues, CalleeVerdicts, ResultProofs};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh;

/// Write the handover of every launch in every function of `program`.
///
/// The tables are read from the program before its bodies are borrowed
/// mutably; the handle-class set is reached through a split borrow of the
/// same program, a field no body rewrite touches.
///
/// `returns_owned_string` has not run yet at this point, so the string
/// producers know only the native shims: an awaited `string` from a user
/// function proves nothing here, which only keeps it with the frame.
pub(in crate::hir_passes::memory::escape) fn stamp_handovers(
    program: &mut HirProgram,
    ownership: &OwnershipFacts,
) {
    let dispatch = TraitDispatch::of(program);
    let returns_fresh = returns_fresh::compute(program, ownership, &dispatch);
    let strings = OwnedStringProducers::build(program);
    let callees = CalleeVerdicts::new(program, returns_fresh::sole_owner_fids(&returns_fresh));
    let proofs = ResultProofs {
        ownership,
        strings: &strings,
        callees: &callees,
    };
    let destructors: HashSet<TypeId> = TypeIndices::compute(program)
        .destructors
        .keys()
        .copied()
        .collect();
    let classes = type_ids(program, |def| matches!(def, HirTypeDef::Class { .. }));
    let structs = type_ids(program, |def| matches!(def, HirTypeDef::Struct { .. }));
    let traits = type_ids(program, |def| matches!(def, HirTypeDef::Trait { .. }));
    let HirProgram {
        functions,
        stdlib_handle_classes,
        stdlib_handle_teardowns,
        ..
    } = &mut *program;
    let tables = FateTables {
        ownership,
        returns_fresh: &returns_fresh,
        destructors: &destructors,
        classes: &classes,
        structs: &structs,
        traits: &traits,
        handles: &*stdlib_handle_classes,
        handle_teardowns: &*stdlib_handle_teardowns,
        results: proofs,
    };
    for function in functions.iter_mut() {
        let cx = function_facts(function, &tables);
        stamp::stamp_block(&mut function.body, BlockScope::Once, &cx);
    }
}

/// The `TypeId`s whose definition `kind` accepts.
fn type_ids(program: &HirProgram, kind: impl Fn(&HirTypeDef) -> bool) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter(|(_, def)| kind(def))
        .map(|(id, _)| *id)
        .collect()
}

/// The per-function half of the question: each local's type, and which locals
/// hold storage this frame obtained and never rebinds.
///
/// The types are copied into a map because the refcount classifier
/// (`axle_hir_facts::ownership::rc::classify_init`) is asked against one, the
/// same shape `drop_insertion` hands it.
fn function_facts<'a>(f: &HirFunction, tables: &'a FateTables<'a>) -> FunctionFacts<'a> {
    let rebound = collect_binding_writes(&f.body).locals;
    let awaited = AwaitedValues::of(f, tables.results);
    let mut decls = ObtainedDecls {
        tables,
        awaited: &awaited,
        rebound: &rebound,
        obtained: HashSet::new(),
    };
    walk_hir_function(&mut decls, f);
    let local_tys: HashMap<LocalId, HirType> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    let receiver = f.receiver_param();
    let owned_params: HashMap<ParamId, HirType> = f
        .params
        .iter()
        .filter(|p| {
            p.ownership.retains_argument()
                && Some(p.id) != receiver
                && last_use::param_appearances(&f.body, p.id) == 1
        })
        .map(|p| (p.id, p.ty.clone()))
        .collect();
    FunctionFacts {
        tables,
        local_tys,
        obtained: decls.obtained,
        owned_params,
    }
}

/// Collects the locals whose declaration binds storage this frame obtained.
struct ObtainedDecls<'a, 'b> {
    tables: &'a FateTables<'b>,
    /// Which awaited results this frame owns.
    awaited: &'a AwaitedValues<'a>,
    rebound: &'a HashSet<LocalId>,
    obtained: HashSet<LocalId>,
}

impl HirVisit for ObtainedDecls<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let obtained = decl
                .init
                .as_ref()
                .is_some_and(|init| self.tables.frame_obtained(init, self.awaited));
            if obtained && !self.rebound.contains(&decl.local) {
                self.obtained.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
