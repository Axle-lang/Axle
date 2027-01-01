//! Which candidate locals must NOT carry the owned-FFI-string flag.
//!
//! The parent module proposes a candidate per owning initialiser; this one
//! withdraws every candidate whose buffer can outlive the scope-exit
//! `axle_string_free`: reassigned, returned, kept by a longer-lived value,
//! moved into a callee that retains it, or reachable through a taken address.
//!
//! A name leaves with everything it stands for. `let r = pick(a, b)` makes `r`
//! another name for whichever argument `pick` returns, so whatever withdraws `r`
//! withdraws both.
//!
//! Withdrawing leaks the buffer; keeping one that escapes frees storage someone
//! else still reads. Every rule here runs towards the leak. A candidate merely
//! *read* by a computation (`s.byteAt(0)`, `"x" + s`) does not escape and stays
//! freeable.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::MachineForm;

use axle_hir::expr::{Binding, HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirSuperCall, HirVariableDecl};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};

use axle_sema_facts::place::addr_taken;
use axle_sema_facts::place::escape::{FrameEscapes, FrameFacts};
use axle_sema_ownership::reach::Reach;

use super::candidates::{produces_owned_string, OwningNames};
use super::facts::OwnedStringFacts;

/// The names of `owning` whose buffer may outlive its scope in `f`.
pub(super) fn disqualified_locals(
    f: &HirFunction,
    owning: &OwningNames,
    facts: &OwnedStringFacts,
) -> HashSet<LocalId> {
    let mut walk = Disqualifier {
        facts,
        filled_later: &owning.filled_later,
        escapes: FrameEscapes::of(
            f,
            &FrameFacts {
                is_trivial_struct: &|ty| facts.is_trivial_struct(ty),
                // Nothing here proves a value inert: each is followed to what
                // it reads.
                owns_nothing: &|_| false,
                retains_arg: &|target, index| facts.moves_string_into_callee(target, index),
            },
        ),
        machine: f.machine,
        still_released_here: HashSet::new(),
        leaving: HashSet::new(),
        stands_for: Reach::new(),
    };
    walk_hir_function(&mut walk, f);
    walk.leaving.extend(addr_taken::collect(&f.body).locals);
    let withdrawn = walk.stands_for.closure_of(walk.leaving);
    withdrawn.intersection(&owning.all()).copied().collect()
}

struct Disqualifier<'a> {
    facts: &'a OwnedStringFacts,
    /// The names whose one store is what makes them owners, not a second value.
    filled_later: &'a HashSet<LocalId>,
    /// Which locals leave the frame, so that a candidate stored into an
    /// aggregate leaves it only when the aggregate does.
    escapes: FrameEscapes,
    /// How the body is compiled: a machine's teardown descriptor owns the
    /// releases, in place of a free at the function's exit.
    machine: MachineForm,
    /// The expressions that keep an operand this frame still releases:
    ///
    /// - a struct literal bound to a local that stays in the frame;
    /// - in a machine, an exception built by the `throw` itself. The frame
    ///   nulls the slot a throw hands on and frees it on every other path, where
    ///   a plain function's exit free would leave the exception dangling.
    still_released_here: HashSet<HirNodeId>,
    /// The locals, candidates or not, whose value may outlive its scope.
    leaving: HashSet<LocalId>,
    /// The locals whose buffer each local may be, or hold.
    stands_for: Reach<LocalId>,
}

impl Disqualifier<'_> {
    /// The locals whose buffer `value` may be: a name, the name a field or an
    /// element is read out of, one a branch or a block tail hands out, or an
    /// argument a call hands back, whole or inside what it built.
    fn names_of(&self, value: &HirExpr) -> Vec<LocalId> {
        let mut names = Vec::new();
        for leaf in value.value_leaves() {
            names.extend(Self::name_read_by(leaf));
            for argument in self.arguments_handed_back(leaf) {
                names.extend(self.names_of(argument));
            }
        }
        names
    }

    /// The local `leaf` is read out of. A number read off a local leaves its
    /// buffers behind.
    fn name_read_by(leaf: &HirExpr) -> Option<LocalId> {
        match leaf.ty.is_value_primitive() {
            true => None,
            false => leaf.root_binding().and_then(Binding::local),
        }
    }

    /// The arguments whose buffer `value` may be, or hold in one of its fields.
    /// A callee proven to mint its string hands back none of them, whatever its
    /// body reads.
    fn arguments_handed_back<'e>(&self, value: &'e HirExpr) -> Vec<&'e HirExpr> {
        match produces_owned_string(value, self.facts) {
            true => Vec::new(),
            false => self.facts.ownership().arguments_whose_text_is_in(value),
        }
    }

    fn withdraw_value(&mut self, value: &HirExpr) {
        let names = self.names_of(value);
        self.leaving.extend(names);
    }

    /// Withdraw the names `block` yields. One filled later and declared around the block
    /// outlives it: whoever reads the block answers for it, as for any value it reads.
    fn withdraw_tail(&mut self, block: &HirBlock) {
        let Some(tail) = &block.result else {
            return;
        };
        let declares = |name: LocalId| {
            let mut declared = block.stmts.iter().filter_map(HirStmt::as_variable_decl);
            declared.any(|decl| decl.local == name)
        };
        let mut names = self.names_of(tail);
        names.retain(|name| !self.filled_later.contains(name) || declares(*name));
        self.leaving.extend(names);
    }

    /// Withdraw every local read to compute `kept`, which a longer-lived value now
    /// holds. A number leaves the buffers it was computed from behind.
    fn withdraw_kept(&mut self, kept: &HirExpr) {
        if !kept.ty.is_value_primitive() {
            self.leaving.extend(kept.local_reads());
        }
    }

    /// A binding withdraws nothing by itself: `let o = s;`, a name a call hands
    /// back and a literal that stays in the frame each stand for a buffer, which
    /// leaves only if they do.
    fn visit_binding(&mut self, decl: &HirVariableDecl) {
        let Some(init) = &decl.init else {
            return;
        };
        self.stands_for.record(decl.local, self.names_of(init));
        if self.facts.confines_aggregate(init) && !self.escapes.escapes(decl.local) {
            self.still_released_here.insert(init.id);
            self.stands_for.record(decl.local, init.local_reads());
        }
    }

    /// The object being built outlives this frame, with what its base constructor keeps.
    fn withdraw_kept_by_base(&mut self, call: &HirSuperCall) {
        let ownership = self.facts.ownership();
        for argument in ownership.constructor_args(call.base_ctor, &call.args) {
            if argument.retains() {
                self.withdraw_value(argument.value);
            }
        }
    }

    /// The operands the value of `expr` holds on to. A constructor answers for its own
    /// arguments: one it only reads stays with the caller.
    fn operands_kept_by<'e>(&self, expr: &'e HirExpr) -> Vec<&'e HirExpr> {
        if expr.allocation_args().is_none() {
            return expr.kept_operands();
        }
        let arguments = self.facts.ownership().allocation_ctor_args(expr);
        let kept = arguments.into_iter().filter(|argument| argument.retains());
        kept.map(|argument| argument.value).collect()
    }

    /// Withdraw each candidate `expr` writes, or hands to something that may
    /// outlive this scope.
    // The arms are the hand-offs; `kept_operands` enumerates every variant.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn withdraw_handed_on(&mut self, expr: &HirExpr) {
        let rewritten = expr.written_local();
        self.leaving
            .extend(rewritten.filter(|name| !self.filled_later.contains(name)));
        for operand in self.operands_kept_by(expr) {
            self.withdraw_kept(operand);
        }
        match &expr.kind {
            HirExprKind::Call(call) => {
                for (index, arg) in call.args.iter().enumerate() {
                    if self.facts.moves_string_into_callee(&call.target, index) {
                        self.withdraw_value(arg);
                    }
                }
            }
            HirExprKind::Assign(a) if a.target.is_memory_place() => self.withdraw_kept(&a.value),
            // The local written to may be declared outside the loop that frees
            // the one read.
            HirExprKind::Assign(a) => self.withdraw_value(&a.value),
            HirExprKind::Compound(c) if c.target.is_memory_place() => self.withdraw_kept(&c.value),
            // A task may read a launch argument after this frame's exit.
            HirExprKind::Spawn(spawn) => {
                for argument in spawn.launch_args() {
                    self.withdraw_value(argument);
                }
            }
            _ => {}
        }
    }
}

impl HirVisit for Disqualifier<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        self.withdraw_tail(block);
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.withdraw_value(value);
        }
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.visit_binding(decl);
        }
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            self.withdraw_kept_by_base(call);
        }
        if let HirStmtKind::Throw(throw) = &stmt.kind {
            if self.machine.is_machine() && throw.value.allocation_args().is_some() {
                self.still_released_here.insert(throw.value.id);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if !self.still_released_here.contains(&expr.id) {
            self.withdraw_handed_on(expr);
        }
        walk_hir_expr(self, expr);
    }
}
