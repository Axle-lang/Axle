//! The pass driver: compute every program-level fact once, then rewrite each
//! body under it.
//!
//! # Pipeline role
//!
//! Two phases, and the order between them is the point. First, under a **shared**
//! borrow of the whole program, [`ProgramFacts`] computes the tables no single
//! body can answer for itself. Then, under a **mutable** borrow, one pass over
//! the functions inserts cleanup, reading those tables and never recomputing
//! them.
//!
//! # Entry / exit invariants
//!
//! Entry: escape analysis has run (a missing verdict is reported, and the walk
//! falls back to leaking rather than to double-freeing). The destructors' enum
//! teardowns are settled against the field plan taken here: the ones it does not
//! prove are pruned, and any disagreement left is reported before any body is
//! rewritten. Exit: every body carries its scope-exit releases,
//! `returned_storage` is stamped on every function with a body, and each
//! raising site's node carries its unwind-cleanup snapshot when it had
//! anything live to release.

use std::collections::HashMap;

use axle_hir_core::ids::HirNodeId;

use axle_hir::expr::UnwindCleanups;
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::visitor::HirStmtRewrite;

use super::bindings::own_param_binding::HandedOnParamBinder;
use super::decision::sites::AllocationSites;
use super::decision::store_sites::StoreSites;
use super::ledger::release_audit;
use super::program::join_ownership;
use super::program::program_facts::ProgramFacts;
use super::program::program_tables::ProgramTables;
use super::stores::first_store;
use super::stores::nested_store::NestedStores;
use super::unwind::unwind_stamp::stamp_node_unwind_cleanups;
use super::walk::for_function::WalkSinks;
use super::walk::strong_count::StrongNames;
use super::walk::walker::Walker;
use crate::error::SemanticError;

pub fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    // Without the verdict a surviving `HeapAlloc` reads as escaped and leaks, or
    // as owned and double-frees: the walk takes the leak, behind this error.
    if !program.analyses_run.escape_analysis {
        // A program with no function has no allocation the missing verdict
        // could mislead, so there is nothing to point at and nothing to report.
        if let Some(first) = program.functions.first() {
            errors.push(SemanticError::drop_insertion_without_escape_verdict(
                first.span,
            ));
        }
    }
    let ids = program.take_node_id_allocator();
    let facts = ProgramFacts::of(program);
    facts.check_refinement(program, errors);
    facts.settle_enum_teardowns(program, errors);
    facts.stamp_returned_storage(&mut program.functions);
    facts.stamp_unwind_owners(&mut program.functions, &program.types);
    facts.stamp_caller_elements(&mut program.functions);
    facts.stamp_shared_payload_arrays(program);
    let tables = facts.tables(&program.types, &program.stdlib_handle_teardowns);
    tables.stamp_returned_arrays(&mut program.functions);
    let mut rewriter = FunctionRewriter {
        tables,
        ids,
        errors,
        unwind_stamps: HashMap::new(),
    };
    for f in &mut program.functions {
        // A destructor body is walked like any other: its locals and its
        // `drop` statements owe their releases here. Its receiver is a borrowed
        // `self` (`HirParameter::self_ptr`), which the walk never releases, so
        // nothing re-enters the free path codegen invokes it from; the fields
        // are the destructor's tail (`synth_destructors`), not a scope exit's.
        //
        // A body rebuilt from a generic stdlib class already carries its drop
        // statements, substituted per instance: inserting them again would
        // double-free.
        if f.carried_body {
            continue;
        }
        rewriter.rewrite(f);
    }
    let FunctionRewriter {
        ids, unwind_stamps, ..
    } = rewriter;
    program.restore_node_id_allocator(ids);
    // A site that had nothing to release carries no entry past the walk.
    let raising_sites = unwind_stamps
        .into_iter()
        .filter(|(_, cleanups)| !cleanups.is_empty())
        .collect();
    stamp_node_unwind_cleanups(program, &raising_sites);
}

/// What rewriting one function borrows beyond its body, held across the whole
/// function loop.
struct FunctionRewriter<'a> {
    tables: ProgramTables<'a>,
    ids: NodeIdAllocator,
    errors: &'a mut Vec<SemanticError>,
    /// The cleanups live at each raising site, stamped onto its node once the
    /// mutable borrow of the functions ends.
    unwind_stamps: HashMap<HirNodeId, UnwindCleanups>,
}

impl FunctionRewriter<'_> {
    /// Insert `f`'s cleanup: walk the untouched body, give it its entry, rewrite
    /// it, and settle what the walk owes the ledger.
    fn rewrite(&mut self, f: &mut HirFunction) {
        // Every fact is asked of a declaration's initialiser, and a `let a : T[];`
        // has none until the first store is folded into it.
        first_store::fold_into_declarations(&mut f.body);
        // The reclaims read stores that are statements.
        NestedStores::settle_in(f, self.tables.reclaimable_types(), &mut self.ids);
        // Before any per-body fact: a parameter owed until it is handed on
        // becomes a local every plan reads like any other.
        HandedOnParamBinder {
            tables: self.tables,
        }
        .bind_in(f, &mut self.ids);
        let sites = AllocationSites::of(&f.body);
        let stores = StoreSites::of(&f.body, self.tables.reclaimable_types());
        let strong_names = StrongNames::of(&f.body);
        let sinks = WalkSinks {
            ids: &mut self.ids,
            errors: self.errors,
            unwind_stamps: &mut self.unwind_stamps,
        };
        let mut walker = Walker::for_function(f, self.tables, sinks);
        // On the natural body: machine lowering later erases the proof this reads.
        join_ownership::stamp_collected(&mut f.body, &walker.awaited);
        walker.enter_body(f);
        walker.rewrite_block(&mut f.body);
        if !walker.exits.is_settled() {
            walker.report_drift();
        }
        walker.check_door_marks();
        walker.audit_hand_overs(f);
        walker.check_written_fields(f);
        // The ledger's floor — never *no* release — is a property of the walk and
        // is only answered here; the ceiling — never two — is a property of the
        // operations. See `release_audit`.
        let closed = walker.close_releases();
        walker.errors.extend(release_audit::unreleased(f, &closed));
        release_audit::report(f, closed);
        walker.close_site_decisions(f, &sites, &stores);
        walker.close_counts(&strong_names);
        // Return-value temps minted during the walk need a slot, and later
        // analyses must see them.
        walker.minter.commit_to(f);
        // Once the temps have their names: one of them may be the array.
        release_audit::report_slots_left(f, &walker.slots_left);
    }
}
