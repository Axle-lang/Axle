//! The path walk of the Closeable check: forward over one function's body,
//! carrying a [`Path`] and asking, at every point a resource's life can end,
//! whether it was released on the way there.
//!
//! The walk runs after `drop_insertion`, which spliced the body of every
//! `defer` — and so every `try (…)` resource's `close()` — into each exit of
//! the frame that registered it. A `return`, a `break`, a `continue` and the
//! end of a block therefore already carry the releases they owe, and the walk
//! only reads them. A `Defer` that still stands is read where it is written.
//!
//! The points a resource's life ends at: a `return` (every open frame), a
//! `break` / `continue` (the frames inside the loop), and the end of the block
//! that declared it. A merge keeps a resource open when any way in leaves it
//! open; `loops` walks a loop until its header state stops changing, so the
//! path that skips the body counts, and `expressions` splits the path at the
//! control flow an expression hides.
//!
//! Exceptions are not paths here. A `throw` ends its path without a verdict,
//! and a handler is entered from the state its `try` would have if the block
//! had released everything it releases: a `close()` written after a call that
//! may throw is not refused. `try (…)` is the form that covers that case.
//!
//! A `finally` runs at exits the HIR does not splice it into, so its releases
//! count, unconditionally, at every exit of the `try` it belongs to.

mod expressions;
mod loops;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::walk_hir_stmt;
use axle_hir::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirTryCatchStmt, LocalId};

use self::loops::{Jump, LoopExit, LoopFrame, LoopOrder, LoopShape};
use super::release::{FlatReleases, ReleaseRules};
use super::resource::{Path, Resolver, Resource, Tracked};

/// The walk of one function.
pub(super) struct Walk<'a> {
    rules: ReleaseRules<'a>,
    owed: &'a HashMap<Resource, Tracked>,
    aliases: HashMap<LocalId, Resource>,
    path: Path,
    /// The resources each open block declared, innermost last.
    frames: Vec<Vec<Resource>>,
    loops: Vec<LoopFrame>,
    /// The releases of each enclosing `finally`, innermost last.
    finally_releases: Vec<Vec<Resource>>,
    unreleased: HashSet<Resource>,
}

impl<'a> Walk<'a> {
    /// A walk over a function whose owed resources are `owed`.
    pub(super) fn over(rules: ReleaseRules<'a>, owed: &'a HashMap<Resource, Tracked>) -> Self {
        Walk {
            rules,
            owed,
            aliases: HashMap::new(),
            path: Path::entry(),
            frames: Vec::new(),
            loops: Vec::new(),
            finally_releases: Vec::new(),
            unreleased: HashSet::new(),
        }
    }

    /// The resources some path ends without releasing, for a function whose
    /// own parameters are `parameters` and whose body is `body`.
    pub(super) fn unreleased_in(
        mut self,
        parameters: &[Resource],
        body: &HirBlock,
    ) -> HashSet<Resource> {
        self.frames.push(parameters.to_vec());
        self.block(body);
        self.leave_frame();
        self.unreleased
    }

    fn resolver(&self) -> Resolver<'_> {
        Resolver {
            owed: self.owed,
            aliases: &self.aliases,
        }
    }

    // ── frames and exits ─────────────────────────────────────────────────

    fn block(&mut self, block: &HirBlock) {
        self.frames.push(Vec::new());
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        if let Some(result) = block.result.as_deref() {
            self.expr(result);
            self.hand_over(result);
            if result.diverges() {
                self.path.diverge();
            }
        }
        self.leave_frame();
    }

    /// The end of a block: what it declared and still holds leaks here.
    fn leave_frame(&mut self) {
        let Some(frame) = self.frames.pop() else {
            return;
        };
        for resource in frame {
            if self.path.holds(resource) {
                self.unreleased.insert(resource);
            }
        }
    }

    fn declare(&mut self, resource: Resource) {
        self.path.declare(resource);
        if let Some(frame) = self.frames.last_mut() {
            frame.push(resource);
        }
    }

    /// The current path with the releases of every `finally` entered at or
    /// above `handler_floor` applied: what the exit sees once they have run.
    fn path_after_finally(&self, handler_floor: usize) -> Path {
        let mut view = self.path.clone();
        for releases in self.finally_releases.iter().skip(handler_floor) {
            for resource in releases {
                view.release(*resource);
            }
        }
        view
    }

    /// Records every resource `view` still holds among the frames at or above
    /// `frame_floor`: an exit that leaves them behind leaks them.
    fn report_held(&mut self, view: &Path, frame_floor: usize) {
        for frame in self.frames.iter().skip(frame_floor) {
            for resource in frame {
                if view.holds(*resource) {
                    self.unreleased.insert(*resource);
                }
            }
        }
    }

    fn leave_function(&mut self) {
        let view = self.path_after_finally(0);
        self.report_held(&view, 0);
        self.path.diverge();
    }

    // ── statements ───────────────────────────────────────────────────────

    fn stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    self.expr(init);
                    self.note_alias(decl.local, &decl.name, init);
                }
                let resource = Resource::Local(decl.local);
                if self.owed.contains_key(&resource) {
                    self.declare(resource);
                    // A binding declared without a value owns nothing until a
                    // store gives it one.
                    if decl.init.is_none() {
                        self.path.release(resource);
                    }
                }
            }
            HirStmtKind::Expression(expr) => {
                self.expr(expr);
                if expr.diverges() {
                    self.path.diverge();
                }
            }
            HirStmtKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(value);
                    self.hand_over(value);
                }
                self.leave_function();
            }
            HirStmtKind::If(branch) => self.branch(branch),
            HirStmtKind::While(w) => self.looping(LoopShape {
                test: Some(&w.condition),
                body: &w.body,
                update: None,
                order: LoopOrder::TestFirst,
                exit: LoopExit::of(Some(&w.condition)),
            }),
            HirStmtKind::DoWhile(w) => self.looping(LoopShape {
                test: Some(&w.condition),
                body: &w.body,
                update: None,
                order: LoopOrder::BodyFirst,
                exit: LoopExit::of(Some(&w.condition)),
            }),
            HirStmtKind::ForLoop(w) => {
                self.frames.push(Vec::new());
                if let Some(init) = &w.init {
                    self.stmt(init);
                }
                self.looping(LoopShape {
                    test: w.condition.as_ref(),
                    body: &w.body,
                    update: w.update.as_ref(),
                    order: LoopOrder::TestFirst,
                    exit: LoopExit::of(w.condition.as_ref()),
                });
                self.leave_frame();
            }
            HirStmtKind::ForOf(w) => self.looping(LoopShape {
                test: Some(&w.iterable),
                body: &w.body,
                update: None,
                order: LoopOrder::TestFirst,
                exit: LoopExit::Conditional,
            }),
            HirStmtKind::Break => self.leave_loop(Jump::Break),
            HirStmtKind::Continue => self.leave_loop(Jump::Continue),
            HirStmtKind::Throw(thrown) => {
                self.expr(&thrown.value);
                self.path.diverge();
            }
            HirStmtKind::TryCatch(protected) => self.try_catch(protected),
            HirStmtKind::Synchronized(guarded) => {
                self.expr(&guarded.lock);
                self.block(&guarded.body);
            }
            HirStmtKind::Defer(deferred) => self.stmt(deferred),
            HirStmtKind::SuperCall(call) => {
                for argument in &call.args {
                    self.expr(argument);
                }
                let rules = self.rules;
                for handed in rules.constructor_handovers(call.base_ctor, &call.args) {
                    self.hand_over(handed);
                }
            }
            HirStmtKind::Block(inner) => self.block(inner),
            HirStmtKind::Free(_)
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
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_) => walk_hir_stmt(self, stmt),
            HirStmtKind::NestedItem(_) | HirStmtKind::Error => {}
        }
    }

    fn branch(&mut self, branch: &HirIfStmt) {
        self.expr(&branch.condition);
        let entry = self.path.clone();
        self.block(&branch.then_block);
        let after_then = mem::replace(&mut self.path, entry);
        match &branch.else_arm {
            Some(HirElse::Block(block)) => self.block(block),
            Some(HirElse::ElseIf(chain)) => self.stmt(chain),
            None => {}
        }
        self.path = self.path.join(&after_then);
    }

    /// `try` / `catch` / `finally`. The protected block is walked on the path
    /// its normal completion takes; each handler starts from the entry state
    /// with every release the block makes applied, so a release after a call
    /// that may throw is not a leak on the handler's path.
    fn try_catch(&mut self, protected: &HirTryCatchStmt) {
        let released_in_try = self.flat_releases_in(&protected.try_block);
        let released_in_finally = protected
            .finally_block
            .as_ref()
            .map(|finally_block| self.flat_releases_in(finally_block));
        let entry = self.path.clone();
        let guarded_by_finally = released_in_finally.is_some();
        if let Some(releases) = released_in_finally {
            self.finally_releases.push(releases);
        }
        self.block(&protected.try_block);
        let mut joined = self.path.clone();
        for clause in &protected.catches {
            self.path = entry.clone();
            for resource in &released_in_try {
                self.path.release(*resource);
            }
            self.block(&clause.body);
            joined = joined.join(&self.path);
        }
        if guarded_by_finally {
            self.finally_releases.pop();
        }
        self.path = joined;
        if let Some(finally_block) = &protected.finally_block {
            self.block(finally_block);
        }
    }

    fn flat_releases_in(&self, block: &HirBlock) -> Vec<Resource> {
        FlatReleases::in_block(&self.rules, self.resolver(), block)
    }
}
