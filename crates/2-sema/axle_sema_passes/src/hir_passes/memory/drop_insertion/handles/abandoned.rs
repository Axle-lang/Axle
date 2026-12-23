//! Which `Future<T>` locals a frame abandons — the `axle_coro_cancel` release
//! drop-insertion stamps for them.
//!
//! A task nobody joins outlives every name to it: the handle dies with its
//! frame and the result the task settles is filed for an awaiter that never
//! comes. Sema stamps a cancel on exactly those handles, so codegen transcodes
//! the release instead of the runtime guessing which owner is gone (CONV-001).
//!
//! Two sets are read off the body before the walk rewrites it:
//!
//! - the handles **no** path reads, from the walk E0769 already runs
//!   ([`handle_flow::handles_unread_at_exit`]) under the **must** polarity
//!   ([`Unread::EveryPath`]). A cancel is emitted once at a scope exit every
//!   reaching path shares, so it may name only a handle no path reads — a handle
//!   one path hands on is that path's owner's. A **declared** copy
//!   (`let h = g;`) names the same one-shot handle and outlives no name, so the
//!   reservation stays with the handle's owner and one cancel is owed, not one
//!   per name; an assignment copy is left alone because the two names'
//!   lifetimes are unordered;
//! - the handles whose **only** reads are statement-position stores into a
//!   place ([`HandleStoreScan::stores_by_handle`]). Those are cancelled at every
//!   exit too, but the store clears the local, so the runtime cancel finds no
//!   row on a path that gave the handle away and abandons the task on a path
//!   that did not.
//!
//! Entry: one user function, read-only. Exit: the scalar `Future<T>` locals a
//! launch minted that this frame owes a cancel.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::hir_analyses::shared::handle_flow::{self, Unread};
use crate::hir_passes::memory::drop_insertion::walk::block_tail::DiscardedShape;

/// The scalar `Future<T>` locals of `f` a launch minted and every exit of the
/// function leaves unread.
///
/// Only a **launch** mints a handle this scope may release: a `spawn` or a
/// direct `async fn` call owns a fresh row nothing else names. A local copy
/// (`let h = g;`) names the same row; the reservation follows the handle's
/// owner, so the release is registered once, on that owner. A handle reached
/// through a field, a call result or a parameter is a copy whose owner is
/// elsewhere, so it is left alone — the direction that leaks, never the one
/// that cancels a handle another owner still awaits.
pub(in super::super) fn abandoned_future_handles(f: &HirFunction) -> HashSet<LocalId> {
    handle_flow::handles_unread_at_exit(f, &HirExpr::is_launch, Unread::EveryPath)
        .into_iter()
        .filter(|id| {
            f.locals
                .iter()
                .any(|l| l.id == *id && l.ty.is_future_handle())
        })
        .collect()
}

/// The two statement shapes that move a launch handle, read off an expression.
pub(super) trait HandleMove {
    /// The local a store hands to a place: `place = x` with `x` a bare local and
    /// `place` a field, an element or a pointee.
    ///
    /// A store into another **local** or a parameter is a copy and not listed:
    /// the value then has two names.
    fn local_stored_into_place(&self) -> Option<LocalId>;

    /// The local `local = <launch>` overwrites.
    fn local_overwritten_by_launch(&self) -> Option<LocalId>;
}

impl HandleMove for HirExpr {
    fn local_stored_into_place(&self) -> Option<LocalId> {
        let HirExprKind::Assign(assign) = &self.kind else {
            return None;
        };
        let into_place = matches!(
            assign.target,
            HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
        );
        match (&assign.value.kind, into_place) {
            (HirExprKind::Local(local), true) => Some(*local),
            _ => None,
        }
    }

    fn local_overwritten_by_launch(&self) -> Option<LocalId> {
        let HirExprKind::Assign(assign) = &self.kind else {
            return None;
        };
        match (&assign.target, assign.value.is_launch()) {
            (HirLValue::Local(local), true) => Some(*local),
            _ => None,
        }
    }
}

/// A hand-over is exactly one store. The store clears the local, so a second
/// store reached on the same path would put the cleared value into its place
/// and lose the handle; and a handle nothing stores is not handed over at all,
/// so it stays the must-polarity walk's to cancel rather than this pass's.
///
/// Telling exclusive branches from sequential stores is not attempted; two
/// stores leave the handle to the older rule, which cancels only a handle no
/// path reads.
const STORES_OF_A_HAND_OVER: usize = 1;

/// What a scan of one body found about the launch handles it stores into places.
#[derive(Default)]
pub(super) struct HandleStoreScan {
    /// Future locals declared from a launch.
    launched: HashSet<LocalId>,
    /// Locals read, written or captured in any way the walk does not rewrite.
    used_otherwise: HashSet<LocalId>,
    /// How many statement-position stores of each local the scan counted.
    stores: HashMap<LocalId, usize>,
    /// Depth of the constructs whose bodies the walk does not rewrite.
    unrewritten: u32,
    /// How many loops enclose the point being scanned.
    loop_depth: u32,
    /// The loop depth each launched handle was declared at. A store deeper than
    /// that runs again with the local already cleared, and would hand on the
    /// cleared value.
    declared_at: HashMap<LocalId, u32>,
}

impl HandleStoreScan {
    /// The handle locals of `f` that are minted by a launch at their declaration
    /// and read **only** by statement-position stores into a place, with the
    /// number of stores of each.
    ///
    /// The count is the contract with the walk: every store counted here must
    /// be one the walk clears the local after, and the walk checks the two
    /// agree.
    ///
    /// A store in a position the walk never rewrites — a `defer` body, an async
    /// block — or one whose block value is read, which the walk leaves in
    /// place, is read as an ordinary use, which disqualifies the local.
    pub(super) fn stores_by_handle(f: &HirFunction) -> HashMap<LocalId, usize> {
        let mut scan = Self::default();
        if f.body_yields_value() {
            scan.visit_value_block(&f.body);
        } else {
            scan.visit_block(&f.body);
        }
        let Self {
            launched,
            used_otherwise,
            stores,
            ..
        } = scan;
        let stores_of = |handle: &LocalId| stores.get(handle).copied().unwrap_or_default();
        launched
            .into_iter()
            .filter(|handle| !used_otherwise.contains(handle))
            .filter(|handle| stores_of(handle) == STORES_OF_A_HAND_OVER)
            .map(|handle| (handle, stores_of(&handle)))
            .collect()
    }

    /// Run `walk` over a construct whose body the walk does not rewrite.
    fn within_unrewritten(&mut self, walk: impl FnOnce(&mut Self)) {
        self.unrewritten += 1;
        walk(self);
        self.unrewritten -= 1;
    }

    /// Scan a block whose value is read: its statements as usual, its tail as a
    /// plain expression, never as a store the walk would lift out of it.
    fn visit_value_block(&mut self, block: &HirBlock) {
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(result) = &block.result {
            self.visit_expr(result);
        }
    }

    /// Scan `expr` where its value is discarded — an expression statement, or
    /// the tail of a block walked in statement position. Dispatches on the same
    /// [`DiscardedShape`] the walk reads, so a block, a `match` and a `match
    /// type` keep their blocks in that position here too and a store parked in
    /// one of their tails is counted exactly where the walk lifts it. Read as a
    /// value it would be missed, and the exit cancel would then reach a handle a
    /// store gave to another owner.
    fn visit_discarded_expr(&mut self, expr: &HirExpr) {
        match DiscardedShape::of(expr) {
            DiscardedShape::Block => {
                if let HirExprKind::Block(block) = &expr.kind {
                    self.visit_block(block);
                }
            }
            DiscardedShape::Match => {
                if let HirExprKind::Match(discarded) = &expr.kind {
                    // The scrutinee and the guards are read, not discarded.
                    self.visit_expr(&discarded.scrutinee);
                    for arm in &discarded.arms {
                        if let Some(guard) = &arm.guard {
                            self.visit_expr(guard);
                        }
                        self.visit_discarded_expr(&arm.body);
                    }
                }
            }
            DiscardedShape::MatchType => {
                if let HirExprKind::MatchType(discarded) = &expr.kind {
                    for arm in &discarded.arms {
                        self.visit_discarded_expr(&arm.body);
                    }
                }
            }
            DiscardedShape::ReadThrough => self.visit_expr(expr),
        }
    }

    /// Whether the point being scanned sits in a loop the declaration of `x` is
    /// not in, so a store there runs again with `x` already cleared.
    fn is_inside_deeper_loop_than_declared(&self, x: LocalId) -> bool {
        self.declared_at
            .get(&x)
            .is_some_and(|depth| self.loop_depth > *depth)
    }

    /// Count a statement-position store or relaunch, visiting what else it
    /// reads. `false` when `e` is neither, or sits where the walk will not
    /// rewrite it.
    fn accept_position(&mut self, e: &HirExpr) -> bool {
        if self.unrewritten > 0 {
            return false;
        }
        let HirExprKind::Assign(assign) = &e.kind else {
            return false;
        };
        if let Some(stored) = e.local_stored_into_place() {
            if self.is_inside_deeper_loop_than_declared(stored) {
                self.used_otherwise.insert(stored);
            }
            *self.stores.entry(stored).or_default() += 1;
            self.visit_lvalue(&assign.target);
            return true;
        }
        if e.local_overwritten_by_launch().is_some() {
            self.visit_expr(&assign.value);
            return true;
        }
        false
    }
}

impl HirVisit for HandleStoreScan {
    fn visit_block(&mut self, block: &HirBlock) {
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(result) = &block.result {
            if !self.accept_position(result) {
                self.visit_discarded_expr(result);
            }
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Defer(_) => self.within_unrewritten(|scan| walk_hir_stmt(scan, stmt)),
            HirStmtKind::VariableDecl(decl) => {
                let launched = decl.init.as_ref().is_some_and(HirExpr::is_launch);
                if decl.ty.is_future_handle() && launched {
                    self.launched.insert(decl.local);
                    self.declared_at.insert(decl.local, self.loop_depth);
                }
                walk_hir_stmt(self, stmt);
            }
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => {
                self.loop_depth += 1;
                walk_hir_stmt(self, stmt);
                self.loop_depth -= 1;
            }
            HirStmtKind::Expression(e) => {
                if !self.accept_position(e) {
                    self.visit_discarded_expr(e);
                }
            }
            // Neither repeats its body nor defers it: walked as written.
            // Enumerated so a new kind has to say which of the two it is.
            HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::If(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(x) => {
                self.used_otherwise.insert(*x);
            }
            HirExprKind::Assign(assign) => {
                if let HirLValue::Local(x) = &assign.target {
                    self.used_otherwise.insert(*x);
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::Block(block) => self.visit_value_block(block),
            HirExprKind::AsyncBlock(_) => {
                self.within_unrewritten(|scan| walk_hir_expr(scan, expr));
            }
            _ => walk_hir_expr(self, expr),
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(x) = source {
            self.used_otherwise.insert(*x);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{abi, Mutability};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, LentArguments};

    use axle_hir::expr::{
        HirAssignExpr, HirCoroCreate, HirExpr, HirExprKind, HirLValue, HirMatch, HirMatchArm,
    };
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
    use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

    use super::HandleStoreScan;
    use crate::tests;

    const PRELUDE: &str = "fn work() : i32 { return 41; }
class Box {
    pub(file) f : Future<i32>;
    constructor() {}
}
";

    /// The handle locals a body overwrites with the no-task value.
    #[derive(Default)]
    struct Clears {
        locals: Vec<LocalId>,
    }

    impl HirVisit for Clears {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Assign(a) = &expr.kind {
                if let (HirLValue::Local(id), HirExprKind::IntLiteral(value)) =
                    (&a.target, &a.value.kind)
                {
                    if *value == i128::from(abi::NO_TASK_HANDLE) {
                        self.locals.push(*id);
                    }
                }
            }
            walk_hir_expr(self, expr);
        }
    }

    /// The handle locals a body cancels at an exit.
    #[derive(Default)]
    struct Cancels {
        locals: Vec<LocalId>,
    }

    impl HirVisit for Cancels {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::CancelFutureHandle { handle } = &stmt.kind {
                if let HirExprKind::Local(id) = &handle.kind {
                    self.locals.push(*id);
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }

    /// What a function did to its handles, read by the names it gave them.
    struct HandleReport<'f> {
        function: &'f HirFunction,
    }

    impl HandleReport<'_> {
        /// The names of the locals the function overwrites with the no-task handle.
        fn cleared(&self) -> Vec<String> {
            let mut clears = Clears::default();
            clears.visit_block(&self.function.body);
            self.names(&clears.locals)
        }

        /// The names of the locals the function cancels at an exit.
        fn cancelled(&self) -> Vec<String> {
            let mut cancels = Cancels::default();
            cancels.visit_block(&self.function.body);
            self.names(&cancels.locals)
        }

        fn names(&self, ids: &[LocalId]) -> Vec<String> {
            self.function
                .locals
                .iter()
                .filter(|l| ids.contains(&l.id))
                .map(|l| l.name.clone())
                .collect()
        }
    }

    fn analysed(body: &str) -> HirProgram {
        tests::analyze_code_uninlined(&format!(
            "{PRELUDE}{body}
fn main() : i32 {{ return 0; }}
"
        ))
    }

    fn function<'p>(program: &'p HirProgram, name: &str) -> &'p HirFunction {
        program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function")
    }

    /// A store inside a loop the handle was declared outside of runs again with
    /// the local already cleared, so it would hand on the cleared value: the
    /// handle is left to its owners, neither cleared nor cancelled.
    #[test]
    fn test_handle_store_scan_store_in_a_deeper_loop_leaves_the_handle_alone() {
        let program = analysed(
            "fn each(n : i32) : Box {
    var b : Box = new Box();
    let g : Future<i32> = spawn work();
    var i : i32 = 0;
    while (i < n) { b.f = g; i = i + 1; }
    return b;
}",
        );
        let report = HandleReport {
            function: function(&program, "each"),
        };
        let (cleared, cancelled) = (report.cleared(), report.cancelled());
        assert!(!cleared.contains(&"g".to_string()), "{cleared:?}");
        assert!(!cancelled.contains(&"g".to_string()), "{cancelled:?}");
    }

    /// The same store with the handle declared inside the loop runs once per
    /// handle: it is cleared, which also keeps the test above from passing by
    /// the scan refusing every loop.
    #[test]
    fn test_handle_store_scan_store_in_the_declaring_loop_clears_the_handle() {
        let program = analysed(
            "fn each(n : i32) : Box {
    var b : Box = new Box();
    var i : i32 = 0;
    while (i < n) {
        let g : Future<i32> = spawn work();
        b.f = g;
        i = i + 1;
    }
    return b;
}",
        );
        let report = HandleReport {
            function: function(&program, "each"),
        };
        assert!(report.cleared().contains(&"g".to_string()));
    }

    /// A `defer` body is scheduled, never walked: a store there cannot be
    /// followed by its clearing, so the handle is an ordinary use. A scan that
    /// counted it would leave the audit with a store it never reached.
    #[test]
    fn test_handle_store_scan_store_in_a_defer_leaves_the_handle_alone() {
        let program = analysed(
            "fn later() : Box {
    var b : Box = new Box();
    let g : Future<i32> = spawn work();
    defer { b.f = g; }
    return b;
}",
        );
        let report = HandleReport {
            function: function(&program, "later"),
        };
        assert!(!report.cleared().contains(&"g".to_string()));
    }

    /// A launch-minted handle no store hands over is absent from the store map,
    /// so its declaration stays immutable. The mutability flip exists to write
    /// the local after a hand-over store clears it; a handle nothing stores has
    /// no such write, and widening it would declare `mut` a binding the body
    /// never writes.
    #[test]
    fn test_handle_store_scan_a_handle_no_store_hands_over_is_absent_and_stays_immutable() {
        let program = analysed(
            "fn idle() : i32 {
    let g : Future<i32> = spawn work();
    return 0;
}",
        );
        let f = function(&program, "idle");
        let local = local_named(f, "g");
        assert!(
            !HandleStoreScan::stores_by_handle(f).contains_key(&local),
            "a handle no store hands over is not a hand-over"
        );
        assert_eq!(
            decl_mutability(f, local),
            Mutability::Immutable,
            "the declaration is not widened for a clearing that never runs"
        );
    }

    /// A copy of an abandoned handle (`let h = g;`) names the same one-shot
    /// handle, so the frame owes exactly one cancel — on the owner. Read as two
    /// independent names, the copy settles both and the task runs into a result
    /// nobody joins: the leak the alias rule closes.
    #[test]
    fn test_abandoned_handle_copy_with_neither_name_read_is_cancelled_once() {
        let program = analysed(
            "fn copied() : i32 {
    let g : Future<i32> = spawn work();
    let h : Future<i32> = g;
    return 0;
}",
        );
        let report = HandleReport {
            function: function(&program, "copied"),
        };
        assert_eq!(
            report.cancelled(),
            vec!["g".to_string()],
            "the owner of the copied handle is cancelled once, and only it"
        );
    }

    /// The control that keeps the copy fix from double-releasing: awaiting the
    /// copy consumes the handle, so the owner must not be cancelled under a
    /// surviving name. A release set that ignored aliasing would name `g` here.
    #[test]
    fn test_abandoned_handle_copy_read_through_one_name_is_not_cancelled() {
        let program = analysed(
            "fn read_the_copy() : i32 {
    let g : Future<i32> = spawn work();
    let h : Future<i32> = g;
    let v : i32 = await h;
    return v;
}",
        );
        let report = HandleReport {
            function: function(&program, "read_the_copy"),
        };
        assert!(
            report.cancelled().is_empty(),
            "a handle awaited through one of its names is consumed, not abandoned: {:?}",
            report.cancelled()
        );
    }

    /// A `Future<T>[]` drained in part: `fs[0]` is consumed and `fs[1]` is
    /// abandoned. The release is registered per scalar local, so it cannot yet
    /// name one element of a buffer; the array is left alone, which leaks the
    /// element instead of cancelling a handle an index may still read. Pinned
    /// here so the per-element release flips this assertion when it lands.
    #[test]
    fn test_abandoned_handle_partly_drained_array_element_is_not_cancelled() {
        let program = analysed(
            "fn partly() : i32 {
    let fs : Future<i32>[] = [ spawn work(), spawn work() ];
    let v : i32 = await fs[0];
    return v;
}",
        );
        let report = HandleReport {
            function: function(&program, "partly"),
        };
        assert!(
            !report.cancelled().iter().any(|name| name == "fs"),
            "an array buffer is not a handle: the release must not name it. got {:?}",
            report.cancelled()
        );
    }

    /// The local id `f` gave the binding named `name`.
    fn local_named(f: &HirFunction, name: &str) -> LocalId {
        f.locals
            .iter()
            .find(|l| l.name == name)
            .map(|l| l.id)
            .expect("the fixture declares the binding")
    }

    /// The declared mutability of `local`, read off the body.
    fn decl_mutability(f: &HirFunction, local: LocalId) -> Mutability {
        let mut reader = DeclMutability { local, found: None };
        reader.visit_block(&f.body);
        reader.found.expect("the body declares the binding")
    }

    /// Reads the declared mutability of one binding's `VariableDecl`.
    struct DeclMutability {
        local: LocalId,
        found: Option<Mutability>,
    }

    impl HirVisit for DeclMutability {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if decl.local == self.local {
                    self.found = Some(decl.mutability.clone());
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }

    const HANDLE: LocalId = LocalId::new(1);
    const BOX: LocalId = LocalId::new(2);
    const BOUND: LocalId = LocalId::new(3);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn node(n: u32) -> HirNodeId {
        HirNodeId::new(n)
    }

    fn handle_ty() -> HirType {
        HirType::Future(Box::new(HirType::I32))
    }

    /// Where a `match` sits relative to the statement that hosts it.
    enum MatchPosition {
        /// A statement by itself: its value is dropped, its arms are statements.
        Statement,
        /// The initialiser of a `let`: its value is read, its arms are values.
        Value,
    }

    /// A body whose `match` arm parks `b.f = g;` as its tail, with the match in
    /// `position`; `g` is declared from a launch.
    fn body_with_the_store_in(position: MatchPosition) -> HirFunction {
        let launch = HirExpr::new(
            node(1),
            sp(),
            handle_ty(),
            HirExprKind::CoroCreate(HirCoroCreate {
                resume: FunctionId::new(0),
                frame_type: TypeId::new(1),
                args: Vec::new(),
                lent_arguments: LentArguments::default(),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: HANDLE,
                name: "g".into(),
                ty: handle_ty(),
                init: Some(launch),
                mutability: Mutability::Immutable,
            }),
            sp(),
        );
        let store = HirExpr::new(
            node(2),
            sp(),
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(HirExpr::new(
                        node(3),
                        sp(),
                        HirType::I64,
                        HirExprKind::Local(BOX),
                    )),
                    index: 0,
                    origin: TypeId::new(2),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(HirExpr::new(
                    node(4),
                    sp(),
                    handle_ty(),
                    HirExprKind::Local(HANDLE),
                )),
            }),
        );
        let arm = HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body: HirExpr::new(
                node(5),
                sp(),
                HirType::Unit,
                HirExprKind::Block(Box::new(HirBlock::with_result(Vec::new(), store, sp()))),
            ),
            span: sp(),
        };
        let match_expr = HirExpr::new(
            node(6),
            sp(),
            HirType::Unit,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(HirExpr::new(
                    node(7),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                )),
                arms: vec![arm],
            }),
        );
        let host = match position {
            MatchPosition::Statement => HirStmt::new(HirStmtKind::Expression(match_expr), sp()),
            MatchPosition::Value => HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: BOUND,
                    name: "r".into(),
                    ty: HirType::Unit,
                    init: Some(match_expr),
                    mutability: Mutability::Immutable,
                }),
                sp(),
            ),
        };
        HirFunction {
            body: HirBlock::new(vec![decl, host], sp()),
            ..Default::default()
        }
    }

    /// A store parked in the tail of a braced `match` arm reached from a
    /// statement-position `match` is counted. The scan reads the arm's block in
    /// statement position — the same position the walk lifts the store under —
    /// so the handle joins the store map and the exit cancel is owed it. Read as
    /// a value block, the store would be a plain read of the handle and the
    /// abandoned path would never release the task's result.
    #[test]
    fn test_handle_store_scan_counts_a_store_in_a_statement_match_arm_tail() {
        let f = body_with_the_store_in(MatchPosition::Statement);
        assert_eq!(
            HandleStoreScan::stores_by_handle(&f).get(&HANDLE).copied(),
            Some(1),
            "the arm-tail store hands the handle over exactly once"
        );
    }

    /// The same store under a `match` whose value is read is a plain read of the
    /// handle: the arm's block is a value block, the walk leaves the store in
    /// its tail, and the scan must not count it. Without this the test above
    /// would pass for a scan that counted every store, in either position.
    #[test]
    fn test_handle_store_scan_ignores_a_store_in_a_value_match_arm_tail() {
        let f = body_with_the_store_in(MatchPosition::Value);
        assert!(
            !HandleStoreScan::stores_by_handle(&f).contains_key(&HANDLE),
            "a store in a value-position arm is a read, not a hand-over"
        );
    }

    /// A launched handle no path reads is abandoned at the exit, and the frame
    /// owes its cancel.
    #[test]
    fn test_abandoned_future_handle_never_read_is_cancelled() {
        let program = analysed(
            "fn idle() : i32 {
    let g : Future<i32> = spawn work();
    return 0;
}",
        );
        let report = HandleReport {
            function: function(&program, "idle"),
        };
        assert_eq!(report.cancelled(), vec!["g".to_string()]);
    }

    /// A handle stored straight into a field is handed over at that store, which
    /// clears the local so the walk does not hand the cleared value on.
    #[test]
    fn test_handle_store_straight_line_hand_over_is_cleared() {
        let program = analysed(
            "fn give() : Box {
    var b : Box = new Box();
    let g : Future<i32> = spawn work();
    b.f = g;
    return b;
}",
        );
        let report = HandleReport {
            function: function(&program, "give"),
        };
        assert_eq!(report.cleared(), vec!["g".to_string()]);
    }

    /// Two stores of one handle are not one hand-over: the second would put the
    /// cleared value into its place, so the handle is left to the older rule and
    /// no clearing is emitted for it.
    #[test]
    fn test_handle_store_two_stores_leave_the_handle_uncleared() {
        let program = analysed(
            "fn twice() : Box {
    var b : Box = new Box();
    let g : Future<i32> = spawn work();
    b.f = g;
    b.f = g;
    return b;
}",
        );
        let report = HandleReport {
            function: function(&program, "twice"),
        };
        assert!(report.cleared().is_empty(), "{:?}", report.cleared());
    }

    /// A handle copied into a second name and then parked is read through the copy,
    /// so the store does not count as a hand-over of the original handle.
    #[test]
    fn test_handle_store_copy_then_park_is_not_cleared() {
        let program = analysed(
            "fn copyThenPark() : Box {
    var b : Box = new Box();
    let g : Future<i32> = spawn work();
    let h : Future<i32> = g;
    b.f = h;
    return b;
}",
        );
        let report = HandleReport {
            function: function(&program, "copyThenPark"),
        };
        assert!(report.cleared().is_empty(), "{:?}", report.cleared());
    }
}
