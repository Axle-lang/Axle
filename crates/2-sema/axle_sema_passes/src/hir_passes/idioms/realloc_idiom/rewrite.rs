//! The destructive half of `realloc_idiom`: which bodies may be rewritten, the
//! walk that finds a site in every block, and the stamp-then-delete step.
//!
//! Entry: the whole program. Exit: each recognised allocation carries its
//! `supersedes` stamp and the copy and the free it subsumes are gone; a
//! refused site is left exactly as it was.

use axle_hir_core::ids::HirNodeId;

use axle_hir::expr::{HirExprKind, HirNewArray, HirReallocSource};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

use super::miss::file_applied;
use super::recognise::{find, Finding, Plan};
use super::site::allocation_expr;

/// Rewrite every recognised allocation / copy / free into one stamped
/// allocation.
pub(crate) fn run(program: &mut HirProgram) {
    // Decided before the mutable walk: the verdict reads the type table, which
    // the walk holds borrowed.
    let rewritable: Vec<bool> = program
        .functions
        .iter()
        .map(|f| may_rewrite(program, f))
        .collect();
    for (f, allowed) in program.functions.iter_mut().zip(rewritable) {
        if allowed {
            rewrite_block(&mut f.body);
        }
    }
    program.mark_analysis_ran(|ran| &mut ran.realloc_idiom);
}

/// Whether this body may be rewritten in this compilation.
///
/// The first refusal is [`HirFunction::is_source_body`]; on top of it a stdlib
/// build rewrites only a body that stays in this compilation (module docs).
fn may_rewrite(program: &HirProgram, f: &HirFunction) -> bool {
    if !f.is_source_body() {
        return false;
    }
    !program.is_stdlib_build || body_stays_in_this_compilation(program, f)
}

/// Whether this stdlib-build body is lowered *only* here — the proof that the
/// destructive rewrite cannot reach a compilation that expects the shape whole
/// (module docs). A method of a concrete class is carried onward as bitcode
/// alone, so it is the one body this returns `true` for; a generic class's
/// method, a generic function, a trait method and a free function are all
/// refused, some because they travel and the rest because a refusal costs one
/// copy.
fn body_stays_in_this_compilation(program: &HirProgram, f: &HirFunction) -> bool {
    if !f.type_params.is_empty() {
        return false;
    }
    let Some(class) = f.kind.class() else {
        return false;
    };
    matches!(
        program.type_def(class),
        HirTypeDef::Class { type_params, .. } if type_params.is_empty()
    )
}

/// Recognise the idiom in `block` and in every block nested under it.
///
/// Descent is the visitor's, not this pass's: a statement kind added later that
/// carries a block is reached because `walk_hir_block_mut` reaches it, so the
/// recogniser cannot quietly stop seeing part of a body. The rewrite runs on the
/// enclosing block *before* the walk descends, which is the order that matters —
/// [`find`] reads a flat statement list, and a nested block is a separate one.
pub(super) fn rewrite_block(block: &mut HirBlock) {
    Folder.visit_block(block);
}

/// The rewrite, as a visitor whose only hook is the block itself.
///
/// A block yields at most one finding: the recognisers read one release and one
/// allocation per flat statement list, so a second grow in the same list is left
/// as written, and a refusal is filed under the block's first array allocation,
/// the one node every verdict about the block shares.
struct Folder;

impl HirVisitMut for Folder {
    fn visit_block(&mut self, block: &mut HirBlock) {
        match find(block) {
            Finding::NotASite => {}
            Finding::Refused { miss, anchor } => miss.file(anchor),
            Finding::Plan(plan) => {
                let bounds = plan.copy_bounds;
                if let Some(stamped) = apply(block, *plan) {
                    file_applied(stamped, bounds);
                }
            }
        }
        walk_hir_block_mut(self, block);
    }
}

/// Stamp the allocation and drop the two statements it subsumes, and name the
/// allocation stamped.
///
/// The deletion is **conditional on the stamp landing**. Both halves address the
/// same statement, so a mismatch is unreachable — but if it ever became
/// reachable, deleting the copy and the free without recording who refills the
/// buffer is precisely the silent miscompile this pass must never produce, and
/// it would look identical to a successful rewrite from the outside. Leaving the
/// statements alone costs the optimisation and nothing else.
fn apply(block: &mut HirBlock, plan: Plan) -> Option<HirNodeId> {
    let stamped = allocation_expr(&block.stmts[plan.alloc])?.id;
    let alloc = malloc_at_mut(&mut block.stmts[plan.alloc])?;
    alloc.supersedes = Some(Box::new(HirReallocSource {
        old: Box::new(plan.old_expr),
        preserved: Box::new(plan.preserved),
        copy_bounds: plan.copy_bounds,
    }));
    // Descending, so the earlier index stays valid.
    block.stmts.remove(plan.free);
    if let Some(snapshot) = plan.snapshot {
        block.stmts.remove(snapshot);
    }
    block.stmts.remove(plan.copy);
    Some(stamped)
}

/// The array allocation a statement performs, whichever way it binds the
/// result — a store into a place or a fresh binding.
fn malloc_at_mut(st: &mut HirStmt) -> Option<&mut HirNewArray> {
    let value = match &mut st.kind {
        HirStmtKind::Expression(e) => match &mut e.kind {
            HirExprKind::Assign(a) => &mut a.value.kind,
            _ => return None,
        },
        HirStmtKind::VariableDecl(d) => &mut d.init.as_mut()?.kind,
        _ => return None,
    };
    match value {
        HirExprKind::NewArray(m) => Some(m),
        _ => None,
    }
}
