//! Which `synchronized` blocks ask for an exclusion nothing can observe.
//!
//! A block's monitor is keyed on the address its lock operand evaluates to, so
//! it buys nothing when that address cannot leave the frame that allocated it:
//! no thread, task or coroutine can name the object, and the two FFI calls the
//! block would otherwise wrap itself in — a sharded-registry lookup, a hash
//! probe, an `Arc` recycle — are pure cost around work that needed neither.
//!
//! The verdict is a per-site [`MonitorExclusion`] on
//! [`axle_hir::HirSynchronizedStmt`], read by codegen's `synchronized`
//! lowering.
//!
//! Entry: a program whose transforms have run — this pass reads the mandatory
//! `escape` stamp, and the `slot_class` a later transform wrote, so it must be
//! an analysis row. Exit: every `synchronized` whose operand names a confined
//! allocation is `Vacuous`; every other site keeps the default `Observable`,
//! which takes the monitor.
//!
//! Both halves of the predicate are proofs the compiler already holds, and
//! neither is re-derived here:
//!
//! * the allocation must be [`AllocEscape::Confined`] — *"the value dies with
//!   the scope that allocated it; nothing outside can reach it"*, the verdict
//!   stack promotion already rests on;
//! * the binding must be [`SlotClass::Direct`] — read-only and never
//!   address-taken, so the operand cannot be re-pointed at another object
//!   between its declaration and the block. Without this half the operand could
//!   name one allocation at the declaration and a different one at the block.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_stmt, walk_hir_stmt_mut, HirVisit, HirVisitMut};
use axle_hir::{
    AllocEscape, HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirVariableDecl,
    MonitorExclusion, SlotClass,
};

/// Stamp `Vacuous` on every `synchronized` block whose exclusion nothing can
/// observe, leaving every other site at [`MonitorExclusion::Observable`].
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        let read_only: HashSet<u32> = f
            .locals
            .iter()
            .filter(|l| l.slot_class == SlotClass::Direct)
            .map(|l| l.id.0)
            .collect();
        if read_only.is_empty() {
            continue;
        }
        let mut confined = HashSet::new();
        collector(&f.body, &read_only, &mut confined);
        if confined.is_empty() {
            continue;
        }
        stamper(&mut f.body, &confined);
    }
}

/// The locals bound to an allocation nothing outside their frame can reach.
fn collector(block: &HirBlock, read_only: &HashSet<u32>, out: &mut HashSet<u32>) {
    Collector { read_only, out }.visit_block(block);
}

struct Collector<'a> {
    read_only: &'a HashSet<u32>,
    out: &'a mut HashSet<u32>,
}

impl HirVisit for Collector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            init: Some(init),
            ..
        }) = &stmt.kind
        {
            if self.read_only.contains(&local.0) && is_confined_allocation(init) {
                self.out.insert(local.0);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// `true` when `init` allocates a value that dies with the frame that made it.
///
/// The heap and stack variants are accepted: promotion rewrites a `HeapAlloc`
/// into a `StackAlloc` before the analyses run, and both carry the same
/// [`AllocEscape`] the mandatory escape pass stamped.
///
/// An arena allocation is **not** accepted, though the arena also dies with the
/// scope: `HirArenaAllocation` carries no `escape` field, so there is no verdict
/// to read. The conservative answer is the one that keeps the monitor.
fn is_confined_allocation(init: &HirExpr) -> bool {
    match &init.kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            a.escape == AllocEscape::Confined
        }
        _ => false,
    }
}

/// Stamp the sites whose operand names one of `confined`.
fn stamper(block: &mut HirBlock, confined: &HashSet<u32>) {
    Stamper { confined }.visit_block(block);
}

struct Stamper<'a> {
    confined: &'a HashSet<u32>,
}

impl HirVisitMut for Stamper<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Synchronized(sync) = &mut stmt.kind {
            // Only a bare local is read. A field, an index or a receiver could
            // name an object some other context reaches, and proving otherwise
            // is a walk this pass does not do — so those keep the monitor.
            if let HirExprKind::Local(id) = &sync.lock.kind {
                if self.confined.contains(&id.0) {
                    sync.set_exclusion(MonitorExclusion::Vacuous);
                }
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::HirStmtKind;

    use super::*;
    use crate::tests::{analyze_code_uninlined, count_stmts};

    const COUNTER: &str = "class Counter {
    pub(file) n : i32;
    constructor() { self.n = 0; }
}
";

    fn vacuous_monitors(source: &str) -> usize {
        let program = analyze_code_uninlined(source);
        count_stmts(&program, "main", |kind| {
            matches!(kind, HirStmtKind::Synchronized(s)
                if matches!(s.exclusion, MonitorExclusion::Vacuous))
        })
    }

    /// The object is handed to a function that launches a task on its borrowed
    /// parameter, so the task locks it too: the exclusion is observable. Read as
    /// confined, the caller's monitor is dropped and the two bodies race.
    #[test]
    fn test_a_monitor_on_an_object_launched_through_a_parameter_stays_observable() {
        let source = format!(
            "{COUNTER}
fn bump(c : Counter) : i32 {{
    synchronized (c) {{ c.n = c.n + 1; }}
    return 0;
}}
fn launch(c : Counter) : Future<i32> {{ return spawn bump(c); }}
fn main() : i32 {{
    let mut c : Counter = new Counter();
    let mut f : Future<i32> = launch(c);
    synchronized (c) {{ c.n = c.n + 1; }}
    return await f;
}}
"
        );
        assert_eq!(vacuous_monitors(&source), 0);
    }

    /// The control: the same monitor on an object nothing launches stays elided,
    /// so the test above is about the launch and not about every monitor.
    #[test]
    fn test_a_monitor_on_an_object_no_task_reaches_is_still_vacuous() {
        let source = format!(
            "{COUNTER}
fn main() : i32 {{
    let mut c : Counter = new Counter();
    synchronized (c) {{ c.n = c.n + 1; }}
    return c.n;
}}
"
        );
        assert_eq!(vacuous_monitors(&source), 1);
    }
}
