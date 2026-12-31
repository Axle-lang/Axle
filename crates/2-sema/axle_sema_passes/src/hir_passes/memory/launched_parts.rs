//! Naming the object a launch reads its argument out of.
//!
//! `spawn read((new Box(6)).cell)` lends the task a part of an object nobody
//! names. The frame cannot release what has no name, and the task was handed the
//! part, not the object. Named, it is the program an author writes out, and the
//! rules that settle a named argument settle it with nothing to add:
//!
//! ```text
//! let t = spawn read((new Box(6)).cell);     let box = new Box(6);
//!                                            let t = spawn read(box.cell);
//!
//! n + await spawn read(made().cell)          n + { let box = made();
//!                                                  await spawn read(box.cell) }
//! ```
//!
//! The name goes ahead of the statement when the launch is the first thing the
//! statement runs, and in a block that stands for the launch otherwise: a side of
//! a `?:` or an arm of a `match` makes its object only when it runs.
//!
//! An argument that *is* the new object is left alone: the task takes it whole.
//! So is one a constructor or a call takes in: its owner is what they return.
//!
//! Operands keep their order. What an earlier operand does is named too, ahead of
//! the object, as soon as one is named after it.
//!
//! Entry: the program with every callee's result stamped, ahead of the escape
//! verdict, which decides from names. Exit: no launch reads an argument out of a
//! value that has no name, except behind a callee that is itself computed.

use std::mem;

use axle_common::lang::Mutability;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;
use axle_hir_core::verdict::LocalRole;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{
    Binding, HirExpr, HirExprKind, HirLValue, HirSpawn, PlaceStep, StorageOrigin,
};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::query::{BindingWrites, Probe};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use crate::hir_passes::LocalMinter;

/// Name, in every body of `program`, the objects its launches read a part of.
///
/// The ownership facts cost a walk of the program, so one that launches nothing does
/// not ask for them.
pub(crate) fn run(program: &mut HirProgram) {
    if !program.functions.iter().any(launches_a_task) {
        return;
    }
    let facts = OwnershipFacts::build(program);
    let mut ids = program.take_node_id_allocator();

    for function in program.functions.iter_mut().filter(|f| launches_a_task(f)) {
        LaunchedParts::name_in(function, &facts, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

/// Whether `function` holds a launch this pass has not read: a carried body went
/// through it in the compilation that built it.
fn launches_a_task(function: &HirFunction) -> bool {
    let is_launch = |expr: &HirExpr| matches!(expr.kind, HirExprKind::Spawn(_));
    !function.carried_body
        && function
            .body
            .any_expr(|expr| Probe::found_when(is_launch(expr)))
}

/// How the launch reaches the value under study.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reached {
    /// It is the argument: the task takes it.
    Whole,
    /// The argument is read out of it, or is a call's view of it.
    Through,
}

/// The walk over one body.
struct LaunchedParts<'a> {
    facts: &'a OwnershipFacts,
    ids: &'a mut NodeIdAllocator,
    minter: LocalMinter,
    /// The bindings a call can change through a pointer: a read of one acts.
    address_taken: AddressTaken,
}

impl NodeBuilder for LaunchedParts<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl<'a> LaunchedParts<'a> {
    fn name_in(
        function: &mut HirFunction,
        facts: &'a OwnershipFacts,
        ids: &'a mut NodeIdAllocator,
    ) {
        let mut parts = LaunchedParts {
            facts,
            ids,
            minter: LocalMinter::for_function(function),
            address_taken: addr_taken::collect(&function.body),
        };
        parts.visit_block(&mut function.body);
        parts.minter.commit_to(function);
    }
}

impl LaunchedParts<'_> {
    /// Name what `launch` reads its arguments out of. The declarations go ahead of
    /// it, in the order they are returned.
    fn owners_of(&mut self, launch: &mut HirSpawn) -> Vec<HirStmt> {
        let callee_acts = launch.pooled_call().is_some_and(|call| {
            let callee = call.target.indirect_callee();
            callee.is_some_and(|callee| !callee.is_binding_place())
        });
        match callee_acts {
            true => Vec::new(),
            false => self.owners_behind_each(launch.launch_args_mut(), Reached::Whole),
        }
    }

    /// Name what each of `operands` is read out of, in evaluation order.
    fn owners_behind_each(&mut self, operands: &mut [HirExpr], reached: Reached) -> Vec<HirStmt> {
        let written_later = BindingWrites::after_each(operands.iter(), BindingWrites::default());
        let mut names = Vec::new();
        let mut acting_before = Vec::new();

        for (operand, written_later) in operands.iter_mut().zip(written_later) {
            let owners = self.owners_behind(operand, reached);
            if !owners.is_empty() {
                for acting in acting_before.drain(..) {
                    names.push(self.name(acting, naming::own_operand_temp, LocalRole::Binding));
                }
                names.extend(owners);
            }
            let moves_unseen = self.is_a_fixed_part_of_a_named_owner(operand)
                || self.address_taken.moves_unseen(operand, &written_later);
            if !moves_unseen {
                acting_before.push(operand);
            }
        }
        names
    }

    /// Whether `operand` reads fields, or slots at a constant index, of an object this
    /// pass named: no other operand can reach it, so none sees when it is read.
    fn is_a_fixed_part_of_a_named_owner(&self, operand: &HirExpr) -> bool {
        let is_named_here = match operand.root_binding() {
            Some(Binding::Local(local)) => self.minter.has_minted(local),
            Some(Binding::Param(_)) | None => false,
        };
        let mut indices = operand.place_steps().filter_map(PlaceStep::index);
        is_named_here && indices.all(|index| index.as_int_literal().is_some())
    }

    /// Name the object `value` is read out of, when it is made here.
    fn owners_behind(&mut self, value: &mut HirExpr, reached: Reached) -> Vec<HirStmt> {
        if self.facts.result_names_an_argument(value) {
            return match &mut value.kind {
                HirExprKind::Call(call) => {
                    self.owners_behind_each(&mut call.args, Reached::Through)
                }
                _ => Vec::new(),
            };
        }
        if reached == Reached::Through && self.is_an_owner_made_here(value) {
            let owner = self.name(value, naming::own_argument_temp, LocalRole::LaunchedOwner);
            return vec![owner];
        }
        match &mut value.kind {
            HirExprKind::Field(read) | HirExprKind::SafeField(read) => {
                self.owners_behind(&mut read.receiver, Reached::Through)
            }
            HirExprKind::Index(read) => self.owners_behind(&mut read.receiver, Reached::Through),
            HirExprKind::TupleAccess { base, .. } => self.owners_behind(base, Reached::Through),
            HirExprKind::Cast(cast) if cast.kind.is_shared_payload() => {
                self.owners_behind(&mut cast.expr, Reached::Through)
            }
            HirExprKind::Cast(cast) => self.owners_behind(&mut cast.expr, reached),
            HirExprKind::AddrOf(place) => self.owners_behind(place, reached),
            _ => Vec::new(),
        }
    }

    /// Whether `value` makes storage, or is handed some, that nothing names.
    fn is_an_owner_made_here(&self, value: &HirExpr) -> bool {
        let is_made_here = match value.storage_origin() {
            StorageOrigin::Object(_)
            | StorageOrigin::FrameObject
            | StorageOrigin::SharedObject
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::Environment
            | StorageOrigin::ZeroedBuffer
            | StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat
            | StorageOrigin::Call(_)
            | StorageOrigin::Awaited
            | StorageOrigin::Launch
            | StorageOrigin::ThreadHandle
            | StorageOrigin::StructLiteral(_)
            | StorageOrigin::EnumLiteral(_)
            | StorageOrigin::TupleLiteral
            | StorageOrigin::Block(_)
            | StorageOrigin::Branch
            | StorageOrigin::Unshared
            | StorageOrigin::WeakShare => true,

            StorageOrigin::Cast
            | StorageOrigin::Null
            | StorageOrigin::StringLiteral
            | StorageOrigin::LocalRead(_)
            | StorageOrigin::ParamRead(_)
            | StorageOrigin::Projection
            | StorageOrigin::OtherRead
            | StorageOrigin::NoStorage => false,
        };
        is_made_here && !self.facts.names_no_storage(&value.ty)
    }

    /// Declare a name holding `value`, and leave a read of it in its place.
    fn name(
        &mut self,
        value: &mut HirExpr,
        name_of: fn(LocalId) -> String,
        role: LocalRole,
    ) -> HirStmt {
        let (span, ty) = (value.span, value.ty.clone());
        let local = self.minter.fresh_in_role(name_of, ty.clone(), span, role);
        let read = self.build_expr(span, ty.clone(), HirExprKind::Local(local));
        let declaration = HirVariableDecl {
            local,
            name: name_of(local),
            ty,
            init: Some(mem::replace(value, read)),
            mutability: Mutability::Mutable,
        };
        HirStmt::new(HirStmtKind::VariableDecl(declaration), span)
    }

    /// Put `value` at the end of a block that runs `names` first. A handle is named
    /// there too: the engine reads what a launch is given from a whole statement.
    fn yield_after(&mut self, mut names: Vec<HirStmt>, value: &mut HirExpr) {
        if matches!(value.kind, HirExprKind::Spawn(_)) {
            names.push(self.name(value, naming::own_operand_temp, LocalRole::Binding));
        }
        let (span, ty) = (value.span, value.ty.clone());
        let block = HirExprKind::Block(Box::new(HirBlock::new(names, span)));
        let block = self.build_expr(span, ty, block);
        let last = mem::replace(value, block);
        if let HirExprKind::Block(block) = &mut value.kind {
            block.end_with(last);
        }
    }
}

impl HirVisitMut for LaunchedParts<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        for mut stmt in mem::take(&mut block.stmts) {
            if let Some(launch) = launch_run_first(&mut stmt) {
                block.stmts.extend(self.owners_of(launch));
            }
            block.stmts.push(stmt);
        }
        if let Some(launch) = block.result.as_deref_mut().and_then(launch_opening) {
            block.stmts.extend(self.owners_of(launch));
        }

        for stmt in &mut block.stmts {
            walk_hir_stmt_mut(self, stmt);
        }
        if let Some(result) = &mut block.result {
            self.visit_expr(result);
        }
    }

    /// A result that may name an argument is read past the block that would hold the
    /// owner, so it stays for `own_arg_temps`, which names it around that reader.
    fn visit_expr(&mut self, value: &mut HirExpr) {
        let is_read_further = self.facts.awaited_result_names_an_argument(value);
        match launch_opening(value) {
            Some(launch) if is_read_further => {
                walk_hir_expr_mut(self, &mut launch.call);
                return;
            }
            Some(launch) => {
                let names = self.owners_of(launch);
                if !names.is_empty() {
                    self.yield_after(names, value);
                }
            }
            None => {}
        }
        walk_hir_expr_mut(self, value);
    }
}

/// The launch `stmt` runs before anything else.
fn launch_run_first(stmt: &mut HirStmt) -> Option<&mut HirSpawn> {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(declaration) => launch_opening(declaration.init.as_mut()?),
        HirStmtKind::Return(value) => launch_opening(value.as_mut()?),
        HirStmtKind::Expression(value) => launch_opening(value),
        _ => None,
    }
}

/// The launch `value` runs before anything else: itself, the one it awaits, the one
/// it reads a part of the result of, or the one it stores into a name, which is found
/// without running anything.
fn launch_opening(value: &mut HirExpr) -> Option<&mut HirSpawn> {
    match &mut value.kind {
        HirExprKind::Spawn(launch) => Some(launch),
        HirExprKind::Await(wait) => launch_opening(&mut wait.future),
        HirExprKind::AwaitTimeout(wait) => launch_opening(&mut wait.future),
        HirExprKind::Cast(cast) => launch_opening(&mut cast.expr),
        HirExprKind::Field(read) | HirExprKind::SafeField(read) => {
            launch_opening(&mut read.receiver)
        }
        HirExprKind::Index(read) => launch_opening(&mut read.receiver),
        HirExprKind::TupleAccess { base, .. } => launch_opening(base),
        HirExprKind::Assign(store) => match store.target {
            HirLValue::Local(_) | HirLValue::Param(_) => launch_opening(&mut store.value),
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        },
        _ => None,
    }
}

#[cfg(test)]
#[path = "launched_parts_tests.rs"]
mod tests;
