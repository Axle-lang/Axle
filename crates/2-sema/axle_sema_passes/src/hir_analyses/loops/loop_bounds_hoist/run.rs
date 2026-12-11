//! The pass body: per source body, the loop nest is scanned and each bounds
//! guard group is covered by one preheader precheck or declined with a reason.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, MethodId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt_mut, HirVisit, HirVisitMut};

use axle_sema_decisions::Blocker;
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use super::bound_invariance::bound_is_invariant;
use super::nest::{LoopRef, Nest, NestEnv};
use super::scan::{scan_region, RegionFacts};
use super::sites::SiteEnv;
use super::stable_callees::StableCallees;
use super::verdict::loop_declined;
use crate::hir_analyses::relational::{proven_nonneg_locals, NonnegPremise};

/// Stamp loop bounds prechecks across every source body
/// ([`axle_hir::program::HirFunction::is_source_body`]).
///
/// The template skip is load-bearing for soundness AND for the stdlib
/// optimisation: a generic template compiled at stdlib-build time is stored as a
/// class's carried `generic_body`; hoisting it there would flip its `arr[i]`
/// guard to `Elided` while the precheck (stamped on the loop, not the `Index`)
/// does not round-trip through the generic-body clone — leaving each instance
/// with an elided guard and no trap. Skipping the template keeps the carried
/// body `Checked`; the concrete **instance** (a carried body with
/// `is_template_body == false`) is then hoisted here, at use time, where its
/// precheck references the instance's own locals and is emitted straight to
/// codegen. So the stdlib collections DO get the elision — just on the instance,
/// never the template.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = ProgramFacts {
        stable: StableCallees::of(program),
        methods: program.method_functions().collect(),
        families: super::writes::ClassFamilies::of(program),
        trait_rows: TraitRows::of(program),
    };
    // `super::groups::hoist` splices cloned bounds, bases and receivers into the
    // prechecks; it re-stamps them from this allocator to keep node ids unique
    // program-wide (I-SEMA-5).
    let mut ids = program.take_node_id_allocator();
    for function in program.iter_source_functions_mut() {
        let addr = addr_taken::collect(&function.body);
        let local_types: HashMap<LocalId, &HirType> = function
            .locals
            .iter()
            .map(|local| (local.id, &local.ty))
            .collect();
        // Read off the whole body: a loop's induction is bound by its header,
        // outside the loop body a covered index sits in.
        let nonneg = proven_nonneg_locals(&function.body, NonnegPremise::ValuesOnly);
        let mut hoister = Hoister {
            ids: &mut ids,
            program: &facts,
            addr: &addr,
            local_types: &local_types,
            nonneg: &nonneg,
        };
        hoister.visit_block(&mut function.body);
    }
    program.restore_node_id_allocator(ids);
}

/// What the hoist reads off the whole program, once, before any body is
/// rewritten.
#[derive(Default)]
pub(in crate::hir_analyses) struct ProgramFacts {
    /// The callees a loop may call without losing its precheck.
    pub(super) stable: StableCallees,
    /// The function each `(class, method)` pair names. Dispatch on a class is
    /// static (there is no vtable), so a `Method` target is one function.
    pub(super) methods: HashMap<(TypeId, MethodId), FunctionId>,
    /// The class each field store is recorded against ([`writes`]).
    pub(super) families: super::writes::ClassFamilies,
    /// The bodies a call through a trait-typed receiver can run, class rows and
    /// coercion boxes alike.
    pub(super) trait_rows: TraitRows,
}

impl ProgramFacts {
    /// The one function a call target names, or `None` for a target that
    /// dispatches at run time or names no body.
    pub(super) fn callee_of(&self, target: &HirCallTarget) -> Option<FunctionId> {
        target.named_function(|class, method| self.methods.get(&(class, method)).copied())
    }

    /// Every body a call can run, or `None` when the set is not known to be
    /// whole.
    ///
    /// A trait call reaches one body per implementer: the type arguments of the
    /// application are ignored, which only widens the set. The set is closed
    /// because the dispatch `switch` codegen emits is keyed on exactly these rows.
    pub(super) fn callees_of(&self, target: &HirCallTarget) -> Option<Vec<FunctionId>> {
        if let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        {
            return self.trait_rows.bodies(*trait_id, *method_index);
        }
        self.callee_of(target).map(|callee| vec![callee])
    }
}

/// Walks each body; at every counted loop attempts the hoist, then descends so
/// nested loops are handled too — an access an enclosing nest already covered
/// is `Elided` by then and is no site of the inner one.
struct Hoister<'a> {
    ids: &'a mut NodeIdAllocator,
    program: &'a ProgramFacts,
    addr: &'a AddressTaken,
    local_types: &'a HashMap<LocalId, &'a HirType>,
    /// The locals `≥ 0` everywhere in the function, the operand signs a covered
    /// index's overflow claim rests on.
    nonneg: &'a HashSet<LocalId>,
}

impl HirVisitMut for Hoister<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let Some(mut looped) = stmt.kind.as_loop_mut() {
            let hoist = LoopRef::of(looped.as_loop()).and_then(|l| self.plan(l));
            if let (Some(hoist), (body, Some(prechecks))) = (hoist, looped.body_and_prechecks()) {
                super::groups::flip(body, &hoist.covered, self.nonneg);
                prechecks.extend(hoist.prechecks);
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

impl Hoister<'_> {
    /// The hoist of the nest rooted at `looped`, or `None` when the loop is not
    /// counted, or its region disqualifies it.
    fn plan(&mut self, looped: LoopRef<'_>) -> Option<super::groups::Hoist> {
        let shape = looped.shape(self.addr)?;
        let header = looped.header();
        let region = scan_region(looped.body(), &header, self.program);
        if let Some(relocator) = region.relocator {
            loop_declined(shape.limit, Blocker::LoopContainsCall, relocator);
            return None;
        }
        let RegionFacts {
            mutated, declared, ..
        } = &region;
        let invariant = |e: &HirExpr| bound_is_invariant(e, mutated) && !reads_any(e, declared);
        if !invariant(shape.limit) {
            loop_declined(
                shape.limit,
                Blocker::BoundNotLoopInvariant,
                "the body writes a place the loop bound reads",
            );
            return None;
        }
        let env = NestEnv {
            addr: self.addr,
            local_types: self.local_types,
            invariant: &invariant,
        };
        let nest = Nest::of(looped, shape, &env)?;
        let sites = super::sites::collect(
            &nest,
            &SiteEnv {
                mutated,
                declared,
                invariant: &invariant,
            },
        );
        Some(super::groups::hoist(&nest, &sites, self.ids))
    }
}

/// Whether `e` reads any of `locals` — a value that does not exist at the
/// preheader when the region declares it.
fn reads_any(e: &HirExpr, locals: &HashSet<LocalId>) -> bool {
    let mut reads = Reads {
        locals,
        found: false,
    };
    reads.visit_expr(e);
    reads.found
}

struct Reads<'a> {
    locals: &'a HashSet<LocalId>,
    found: bool,
}

impl HirVisit for Reads<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(&expr.kind, HirExprKind::Local(id) if self.locals.contains(id)) {
            self.found = true;
        }
        walk_hir_expr(self, expr);
    }
}
