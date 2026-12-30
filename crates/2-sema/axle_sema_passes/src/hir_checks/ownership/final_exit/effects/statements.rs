//! What running one statement does.
//!
//! A statement of the body has its node in the flow graph. One inside an
//! expression has none, so a choice there is followed here and a jump refuses
//! the body.

use axle_diagnostics::Span;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::walk_hir_stmt;

use super::model::Effect;
use super::{EffectWalk, Use, Walked};

impl EffectWalk<'_> {
    /// A block an expression holds. The flow graph shows it as one node, so its
    /// statements are read here.
    pub(super) fn block_value(&mut self, block: &HirBlock, used: Use) {
        self.nested_statements(block);
        match &block.result {
            Some(tail) => self.value(tail, used),
            None => self.nothing_followed(used),
        }
    }

    fn nested_statements(&mut self, block: &HirBlock) {
        for stmt in &block.stmts {
            self.nested(stmt);
        }
    }

    /// A statement inside an expression: a choice is followed here, and a jump
    /// or a loop is an edge the graph does not have.
    fn nested(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::If(choice) => self.nested_choice(choice),
            HirStmtKind::Block(block) => self.nested_block(block),
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Error => self.walked = Walked::InPart,
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Free(_)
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
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_) => self.straight(stmt),
        }
    }

    fn nested_block(&mut self, block: &HirBlock) {
        self.nested_statements(block);
        if let Some(tail) = &block.result {
            self.value(tail, Use::LookedAt);
        }
    }

    fn nested_choice(&mut self, choice: &HirIfStmt) {
        self.value(&choice.condition, Use::LookedAt);
        let taken = self.apart(|walk| walk.nested_block(&choice.then_block));
        let other = self.apart(|walk| match &choice.else_arm {
            Some(HirElse::Block(block)) => walk.nested_block(block),
            Some(HirElse::ElseIf(next)) => walk.nested(next),
            None => {}
        });
        self.one_of(vec![taken, other]);
    }

    /// A statement control enters at the top and leaves at the bottom.
    pub(super) fn straight(&mut self, stmt: &HirStmt) {
        if let Some(released) = stmt.kind.released_storage() {
            self.release(released, stmt.span);
            return;
        }
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => match &decl.init {
                Some(init) => self.value(init, Use::Named(decl.local)),
                None => self.nothing_followed(Use::Named(decl.local)),
            },
            HirStmtKind::Expression(value) => self.value(value, Use::LookedAt),
            HirStmtKind::SuperCall(call) => {
                let facts = self.returns.facts;
                self.constructor_arguments(facts.constructor_args(call.base_ctor, &call.args));
            }
            // The slot is emptied; the array that holds it stays whole.
            HirStmtKind::ReclaimSlot { place, .. } => self.value(place, Use::LookedAt),
            // A release that gives a whole storage back was answered above. What is
            // left takes nothing its operands name.
            HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_) => walk_hir_stmt(self, stmt),
            // The graph gives each part of these its own node, so none arrives
            // here whole.
            HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::Error => self.walked = Walked::InPart,
        }
    }

    fn release(&mut self, released: &HirExpr, at: Span) {
        let Some(name) = released.peel_to_local() else {
            self.value(released, Use::LookedAt);
            return;
        };
        // Some path gave the value away, and only the flag knows which.
        if self.flagged.contains(name) {
            self.effects.push(Effect::HandOver { name });
            return;
        }
        let release = self.places.release(at);
        self.effects.push(Effect::Release { name, release });
    }
}
