//! Which `synchronized` blocks ask for an exclusion nothing can observe.
//!
//! A block's monitor is keyed on the address its lock operand evaluates to, so
//! it buys nothing when that address cannot leave the frame that allocated it:
//! no thread, task or coroutine can name the object, and the two FFI calls the
//! block would otherwise wrap itself in — a sharded-registry lookup, a hash
//! probe, an `Arc` recycle — are pure cost around work that needed neither.
//!
//! The verdict is a per-site [`MonitorExclusion`] on
//! [`axle_hir::stmt::HirSynchronizedStmt`], read by codegen's `synchronized`
//! lowering.
//!
//! Entry: a program whose transforms have run — this pass reads the mandatory
//! `escape` stamp, and the `slot_class` a later transform wrote, so it must be
//! an analysis row.
//!
//! Exit: every `synchronized` whose operand names a confined allocation is
//! `Vacuous`; every other site keeps the default `Observable`, which takes the
//! monitor.
//!
//! Both halves of the predicate are proofs the compiler already holds, and
//! neither is re-derived here:
//!
//! * the allocation must be [`axle_hir_core::verdict::AllocEscape::Confined`] — *"the value dies with
//!   the scope that allocated it; nothing outside can reach it"*, the verdict
//!   stack promotion already rests on;
//! * the binding must be [`SlotClass::Direct`] — read-only and never
//!   address-taken, so the operand cannot be re-pointed at another object
//!   between its declaration and the block. Without this half the operand could
//!   name one allocation at the declaration and a different one at the block.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::{MonitorExclusion, SlotClass};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_stmt, walk_hir_stmt_mut, HirVisit, HirVisitMut};

/// Stamp `Vacuous` on every `synchronized` block whose exclusion nothing can
/// observe, leaving every other site at [`MonitorExclusion::Observable`].
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        let read_only: HashSet<LocalId> = f
            .locals
            .iter()
            .filter(|l| l.slot_class == SlotClass::Direct)
            .map(|l| l.id)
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
fn collector(block: &HirBlock, read_only: &HashSet<LocalId>, out: &mut HashSet<LocalId>) {
    Collector { read_only, out }.visit_block(block);
}

struct Collector<'a> {
    read_only: &'a HashSet<LocalId>,
    out: &'a mut HashSet<LocalId>,
}

impl HirVisit for Collector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            init: Some(init),
            ..
        }) = &stmt.kind
        {
            if self.read_only.contains(local) && is_confined_allocation(init) {
                self.out.insert(*local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// `true` when `init` allocates a value that dies with the frame that made it.
///
/// The heap and stack variants are accepted: promotion rewrites a `HeapAlloc`
/// into a `StackAlloc` before the analyses run, and both carry the same
/// [`axle_hir_core::verdict::AllocEscape`] the mandatory escape pass stamped.
///
/// An arena allocation is **not** accepted, though the arena also dies with the
/// scope: `HirArenaAllocation` carries no `escape` field, so there is no verdict
/// to read. The conservative answer is the one that keeps the monitor.
fn is_confined_allocation(init: &HirExpr) -> bool {
    match &init.kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            a.escape.is_private_to_its_frame()
        }
        _ => false,
    }
}

/// Stamp the sites whose operand names one of `confined`.
fn stamper(block: &mut HirBlock, confined: &HashSet<LocalId>) {
    Stamper { confined }.visit_block(block);
}

struct Stamper<'a> {
    confined: &'a HashSet<LocalId>,
}

impl HirVisitMut for Stamper<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Synchronized(sync) = &mut stmt.kind {
            // Only a bare local is read. A field, an index or a receiver could
            // name an object some other context reaches, and proving otherwise
            // is a walk this pass does not do — so those keep the monitor.
            if let HirExprKind::Local(id) = &sync.lock.kind {
                if self.confined.contains(id) {
                    sync.set_exclusion(MonitorExclusion::Vacuous);
                }
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::stmt::HirStmtKind;

    use super::*;
    use crate::tests::{analyze_code_uninlined, count_stmts};

    const COUNTER: &str = "class Counter {
    pub(file) n : i32;
    Counter() { self.n = 0; }
}
";

    fn vacuous_monitors(source: &str) -> usize {
        let program = analyze_code_uninlined(source);
        count_stmts(&program, "main", |kind| {
            matches!(kind, HirStmtKind::Synchronized(s)
                if matches!(s.exclusion, MonitorExclusion::Vacuous))
        })
    }

    /// The object is handed to a task that locks it too, so the exclusion is
    /// observable. Read as confined, the caller's monitor is dropped and the
    /// two bodies race.
    #[test]
    fn test_a_monitor_on_an_object_launched_to_a_task_stays_observable() {
        let source = format!(
            "{COUNTER}
fn bump(mut c : Counter) : i32 {{
    synchronized (c) {{ c.n = c.n + 1; }}
    return 0;
}}
fn main() : i32 {{
    var c : Counter = new Counter();
    var f : Future<i32> = spawn bump(mut c);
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
    var c : Counter = new Counter();
    synchronized (c) {{ c.n = c.n + 1; }}
    return c.n;
}}
"
        );
        assert_eq!(vacuous_monitors(&source), 1);
    }

    const HOLDER: &str = "class Holder {
    pub(file) c : Counter;
    Holder() { self.c = new Counter(); }
}
";

    /// Like [`vacuous_monitors`], but counts the sites of the named function.
    fn vacuous_monitors_in(source: &str, function: &str) -> usize {
        let program = analyze_code_uninlined(source);
        count_stmts(&program, function, |kind| {
            matches!(kind, HirStmtKind::Synchronized(s)
                if matches!(s.exclusion, MonitorExclusion::Vacuous))
        })
    }

    /// A field read names an object another holder may also reach, so the lock
    /// operand is not a bare confined local and the monitor is kept.
    #[test]
    fn test_a_monitor_on_a_field_read_stays_observable() {
        let source = format!(
            "{COUNTER}{HOLDER}
fn main() : i32 {{
    var h : Holder = new Holder();
    synchronized (h.c) {{ h.c.n = 1; }}
    return 0;
}}
"
        );
        assert_eq!(vacuous_monitors(&source), 0);
    }

    /// A local reassigned after its declaration is not read-only, so the operand
    /// may name one object at the lock and another at the block: keep the monitor.
    #[test]
    fn test_a_monitor_on_a_reassigned_local_stays_observable() {
        let source = format!(
            "{COUNTER}
fn main() : i32 {{
    var c : Counter = new Counter();
    c = new Counter();
    synchronized (c) {{ c.n = c.n + 1; }}
    return c.n;
}}
"
        );
        assert_eq!(vacuous_monitors(&source), 0);
    }

    /// An alias copies the reference, and its initialiser is not an allocation the
    /// escape verdict covers, so the alias's monitor is kept.
    #[test]
    fn test_a_monitor_on_an_alias_of_a_confined_object_stays_observable() {
        let source = format!(
            "{COUNTER}
fn main() : i32 {{
    var c : Counter = new Counter();
    var d : Counter = c;
    synchronized (d) {{ d.n = 1; }}
    return c.n;
}}
"
        );
        assert_eq!(vacuous_monitors(&source), 0);
    }

    /// The object leaves the frame through `return`, so its lock is observable by
    /// the caller and is not confined to `make`.
    #[test]
    fn test_a_monitor_on_an_object_returned_to_the_caller_stays_observable() {
        let source = format!(
            "{COUNTER}
fn make() : Counter {{
    var c : Counter = new Counter();
    synchronized (c) {{ c.n = c.n + 1; }}
    return c;
}}
fn main() : i32 {{
    let k : Counter = make();
    return k.n;
}}
"
        );
        assert_eq!(vacuous_monitors_in(&source, "make"), 0);
    }

    /// Exclusion is decided per site: in one function the confined local's monitor
    /// is elided while the field-read monitor beside it is kept.
    #[test]
    fn test_only_the_confined_site_is_vacuous_beside_a_field_site() {
        let source = format!(
            "{COUNTER}{HOLDER}
fn main() : i32 {{
    var c : Counter = new Counter();
    synchronized (c) {{ c.n = 1; }}
    var h : Holder = new Holder();
    synchronized (h.c) {{ h.c.n = 1; }}
    return 0;
}}
"
        );
        assert_eq!(vacuous_monitors(&source), 1);
    }
}
