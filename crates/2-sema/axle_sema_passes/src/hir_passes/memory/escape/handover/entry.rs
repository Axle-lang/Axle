//! The door of the handover stamp: gather the program's tables once, then
//! stamp each function body under them.
//!
//! Entry: the program after the escape verdicts are stamped. Exit: every
//! launch in a function body carries its handover.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, ParamId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::query::indices::TypeIndices;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::appearances;
use super::binding::BlockScope;
use super::fate::FateTables;
use super::joined_tasks;
use super::last_use::FunctionFacts;
use super::stamp;
use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::memory::drop_insertion::TakenFields;
use crate::hir_passes::memory::escape::collector::{escapes_beyond_launches, EscapeBody};
use crate::hir_passes::memory::escape::result_tables::ResultTables;

/// Write the handover of every launch in every function of `program`.
///
/// The tables are read from the program before its bodies are borrowed
/// mutably; the handle-class set is reached through a split borrow of the
/// same program, a field no body rewrite touches. `results` are the tables the
/// escape walk read, so a launch and an awaited call are judged under one proof.
///
/// `returns_owned_string` has not run yet at this point, so the string
/// producers know only the native shims: an awaited `string` from a user
/// function proves nothing here, which only keeps it with the frame.
pub(in crate::hir_passes::memory::escape) fn stamp_handovers(
    program: &mut HirProgram,
    ownership: &OwnershipFacts,
    torn_down: &HashSet<TypeId>,
    results: &ResultTables,
) {
    let proofs = results.proofs(ownership);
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
        types,
        ..
    } = &mut *program;
    let calls = results.call_moves(ownership, &*stdlib_handle_teardowns);
    let tables = FateTables {
        ownership,
        returns_fresh: &results.returns_fresh,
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
        let taken = TakenFields::of(function, types);
        let body = EscapeBody {
            block: &function.body,
            taken: &taken,
        };
        let beyond = escapes_beyond_launches(body, calls, torn_down);
        joined_tasks::stamp_joined_launches(function, &cx, &beyond);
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
/// (`axle_sema_facts::ownership::rc::classify_init`) is asked against one, the
/// same shape `drop_insertion` hands it.
fn function_facts<'a>(f: &HirFunction, tables: &'a FateTables<'a>) -> FunctionFacts<'a> {
    let rebound = f.body.binding_writes().locals;
    let awaited = AwaitedValues::of(f, tables.results);
    let mut decls = ObtainedDecls {
        tables,
        awaited: &awaited,
        rebound: &rebound,
        obtained: HashSet::new(),
        escaped_allocs: HashSet::new(),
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
                && appearances::param_appearances(&f.body, p.id) == 1
        })
        .map(|p| (p.id, p.ty.clone()))
        .collect();
    FunctionFacts {
        tables,
        local_tys,
        obtained: decls.obtained,
        escaped_allocs: decls.escaped_allocs,
        owned_params,
    }
}

/// Collects the locals whose declaration binds storage this frame obtained, and
/// those bound to an allocation that escaped.
struct ObtainedDecls<'a, 'b> {
    tables: &'a FateTables<'b>,
    /// Which awaited results this frame owns.
    awaited: &'a AwaitedValues<'a>,
    rebound: &'a HashSet<LocalId>,
    obtained: HashSet<LocalId>,
    escaped_allocs: HashSet<LocalId>,
}

impl HirVisit for ObtainedDecls<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let obtained = decl
                .init
                .as_ref()
                .is_some_and(|init| self.tables.frame_obtained(init, self.awaited));
            let rebinds = self.rebound.contains(&decl.local);
            if obtained && !rebinds {
                self.obtained.insert(decl.local);
            }
            let escaped = decl.init.as_ref().is_some_and(is_escaped_heap_alloc);
            if escaped && !rebinds {
                self.escaped_allocs.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// `true` for a bare `new T()` on the heap whose release belongs to whoever it
/// escaped to. Nothing is peeled: `drop_insertion` reads exactly this shape
/// when it decides whether the declaring scope files a release.
fn is_escaped_heap_alloc(init: &HirExpr) -> bool {
    match &init.kind {
        HirExprKind::HeapAlloc(alloc) => alloc.escape.is_released_by_its_new_owner(),
        _ => false,
    }
}
