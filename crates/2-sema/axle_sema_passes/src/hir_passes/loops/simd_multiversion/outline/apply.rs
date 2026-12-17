//! The move itself: the new function `<name>$loop<k>` holding the loop, and the
//! call left where the loop stood.
//!
//! The loop is found before anything is written, so a move either happens
//! whole or leaves the program as it was.

use std::collections::HashSet;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, LocalId, ParamId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SelfAbiKind;

use axle_hir::build::refresh_stmt_ids;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirLocal, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::HirVisitMut;

use super::plan::{LoopMove, Signature};
use super::select::LoopFinder;
use crate::hir_passes::outlining::capture::{self, CaptureMap};
use crate::hir_passes::outlining::scan::Capture;

impl LoopMove {
    /// The first ordinal under which no function named for a loop of `parent`
    /// exists yet.
    ///
    /// A function may be asked for its moves in more than one round, and a name
    /// is what a function is found by: restarting the count would mint a second
    /// `<parent>$loop0` beside the one an earlier round made.
    ///
    /// `taken` is every function name of the program, read once by
    /// [`Self::function_names`] so the answer does not read the whole table once
    /// per function asked. The names a round mints carry their parent's name, so
    /// a snapshot taken before the round is complete for every parent in it.
    pub(super) fn first_free_ordinal(taken: &HashSet<String>, parent: &str) -> usize {
        // Ends: the table holds finitely many names, so some ordinal is free.
        let mut ordinal = 0;
        while taken.contains(naming::outlined_loop(parent, ordinal).as_str()) {
            ordinal += 1;
        }
        ordinal
    }

    /// The name of every function of `program`.
    pub(super) fn function_names(program: &HirProgram) -> HashSet<String> {
        program.functions.iter().map(|f| f.name.clone()).collect()
    }

    /// Move the loop out of the function at `index` into
    /// `<name>$loop<ordinal>`, and leave the call in its place. Returns the new
    /// function's id, or `None` when the loop is not there to move; then nothing
    /// changes.
    #[must_use]
    pub(super) fn apply(
        self,
        program: &mut HirProgram,
        index: usize,
        ordinal: usize,
        ids: &mut NodeIdAllocator,
    ) -> Option<FunctionId> {
        let caller = program.functions.get(index)?;
        LoopFinder::find(&caller.body, self.anchor)?;
        let signature = self.signature(caller, ids)?;
        let seed = self
            .result
            .and_then(|carried| LoopFinder::seed_of(&caller.body, self.anchor, carried));
        let caller_span = caller.span;
        let receiver = caller.receiver_param();
        let shell = self.shell(caller, &signature, ordinal);

        // `find` above searched the positions `take` searches and nothing has
        // moved since: a failed take would strand the shell just pushed.
        let callee = program.push_function(shell);
        let call = self.call_site(callee, signature.args, &signature.returns, caller_span, ids);

        let caller = program
            .functions
            .get_mut(index)
            .expect("the caller was read at this index and push_function appends");
        let moved_loop = LoopFinder::take(&mut caller.body, self.anchor, call)
            .expect("the loop was found with this anchor and the caller body has not moved since");

        let locals = self.split_locals(caller);
        let outlined = program
            .functions
            .get_mut(callee.index())
            .expect("push_function returned this id and appends");
        outlined.body = MovedBody {
            copied: self.copied,
            moved_loop,
            carried: locals.carried.as_ref(),
            carried_start: signature
                .result_param
                .map(|param| carried_start(seed, param)),
            captures: CaptureMap::new(receiver, signature.map),
        }
        .into_block(ids);
        outlined.locals = locals.into_declarations();
        outlined.set_entry_buffer_counts(signature.entry_buffer_counts);
        Some(callee)
    }

    /// The new function before it has a body: the caller's crate, float
    /// contract and id space, the captures as its parameters.
    fn shell(&self, caller: &HirFunction, signature: &Signature, ordinal: usize) -> HirFunction {
        HirFunction {
            name: naming::outlined_loop(&caller.name, ordinal),
            crate_id: caller.crate_id,
            params: signature.params.clone(),
            body: HirBlock::empty(caller.span),
            next_local_id: caller.next_local_id,
            span: caller.span,
            fp_mode: caller.fp_mode,
            return_type: signature.returns.clone(),
            self_abi: match self.captures.first().map(|c| c.capture) {
                Some(Capture::SelfValue) => caller.self_abi,
                Some(Capture::Param(_) | Capture::Local(_)) | None => SelfAbiKind::None,
            },
            split_from: Some(caller.id),
            ..Default::default()
        }
    }

    /// Take out of `caller` the locals the loop declares, and copy the ones
    /// both sides keep an entry for.
    fn split_locals(&self, caller: &mut HirFunction) -> MovedLocals {
        let copied_ids: HashSet<LocalId> = self
            .copied
            .iter()
            .filter_map(HirStmt::as_variable_decl)
            .map(|decl| decl.local)
            .collect();
        let copied = caller
            .locals
            .iter()
            .filter(|l| copied_ids.contains(&l.id))
            .cloned()
            .collect();
        let (moved, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut caller.locals)
            .into_iter()
            .partition(|l| self.declared.contains(&l.id));
        caller.locals = kept;
        MovedLocals {
            moved,
            copied,
            carried: self.result.and_then(|r| caller.local(r).cloned()),
        }
    }

    /// `f$loopk(args…);`, or `acc = f$loopk(args…, acc);` when the loop
    /// carries an accumulator.
    fn call_site(
        &self,
        callee: FunctionId,
        args: Vec<HirExpr>,
        returns: &HirType,
        span: Span,
        ids: &mut NodeIdAllocator,
    ) -> HirStmt {
        let call = capture::call(callee, args, returns.clone(), span, ids);
        let expr = match self.result {
            Some(r) => HirExpr::new(
                ids.fresh(),
                span,
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(r),
                    value: Box::new(call),
                }),
            ),
            None => call,
        };
        HirStmt::new(HirStmtKind::Expression(expr), span)
    }
}

/// The locals the new function declares.
struct MovedLocals {
    /// Declared by the loop: they leave the caller.
    moved: Vec<HirLocal>,
    /// Wide vectors defined again ahead of the loop. The caller keeps its own
    /// entry, since it still reads the vector after the loop.
    copied: Vec<HirLocal>,
    /// The accumulator carried in and out, which both sides hold.
    carried: Option<HirLocal>,
}

impl MovedLocals {
    fn into_declarations(self) -> Vec<HirLocal> {
        let mut locals = self.moved;
        locals.extend(self.copied);
        locals.extend(self.carried);
        locals
    }
}

/// What the new function's body is assembled from.
struct MovedBody<'l> {
    /// The definitions the loop reads from outside, copied in ahead of it.
    copied: Vec<HirStmt>,
    moved_loop: HirStmt,
    /// The accumulator the loop carries out, returned after it.
    carried: Option<&'l HirLocal>,
    /// What the carried accumulator starts from, when a parameter was made
    /// for it.
    carried_start: Option<HirExprKind>,
    captures: CaptureMap,
}

impl MovedBody<'_> {
    /// `<copied definitions> ; <loop> ; return <carried>`, with the carried
    /// declaration ahead of all of it.
    ///
    /// The moved statements read the caller's ids, so the captures are
    /// rewritten there. The carried declaration names the parameter minted for
    /// it and is written after the rewrite: a capture sharing that id would
    /// take it.
    fn into_block(self, ids: &mut NodeIdAllocator) -> HirBlock {
        let span = self.moved_loop.span;
        let mut stmts: Vec<HirStmt> = self
            .copied
            .into_iter()
            .map(|mut definition| {
                refresh_stmt_ids(&mut definition, ids);
                definition
            })
            .collect();

        stmts.push(self.moved_loop);
        stmts.extend(self.carried.map(|local| return_of(local, span, ids)));

        let mut block = HirBlock::new(stmts, span);

        let mut captures = self.captures;
        captures.visit_block(&mut block);

        let declaration = self
            .carried
            .zip(self.carried_start)
            .map(|(local, start)| declare_carried(local, start, span, ids));
        block.stmts.splice(0..0, declaration);
        block
    }
}

/// What the carried accumulator starts from: the literal the caller declared
/// it with, or the parameter that carries its value in.
fn carried_start(seed: Option<i128>, param: ParamId) -> HirExprKind {
    match seed {
        Some(value) => HirExprKind::IntLiteral(value),
        None => HirExprKind::Param(param),
    }
}

/// `return <local>;`
fn return_of(local: &HirLocal, span: Span, ids: &mut NodeIdAllocator) -> HirStmt {
    let value = HirExpr::new(
        ids.fresh(),
        span,
        local.ty.clone(),
        HirExprKind::Local(local.id),
    );
    HirStmt::new(HirStmtKind::Return(Some(value)), span)
}

/// `let mut <local> = <start>;` — the carried accumulator, declared in the
/// outlined function under the caller's id. `start` is the parameter that
/// carries the value in, or the literal the caller declared it with when
/// nothing ran between that declaration and the loop: a counter whose start
/// the vectoriser reads keeps the literal.
fn declare_carried(
    local: &HirLocal,
    start: HirExprKind,
    span: Span,
    ids: &mut NodeIdAllocator,
) -> HirStmt {
    let init = HirExpr::new(ids.fresh(), span, local.ty.clone(), start);
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: local.id,
            name: local.name.clone(),
            ty: local.ty.clone(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        span,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARENT: &str = "post";
    const FIRST_NAME: &str = "post$loop0";
    const SECOND_NAME: &str = "post$loop1";
    const OTHER_PARENT_NAME: &str = "pre$loop0";

    fn taken(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// A parent with no outlined loop starts at the first ordinal.
    #[test]
    fn test_first_free_ordinal_without_an_earlier_move_starts_at_zero() {
        assert_eq!(LoopMove::first_free_ordinal(&taken(&[]), PARENT), 0);
    }

    /// An earlier round's `post$loop0` is not minted twice.
    #[test]
    fn test_first_free_ordinal_skips_the_names_an_earlier_round_made() {
        let names = taken(&[FIRST_NAME, SECOND_NAME]);

        assert_eq!(LoopMove::first_free_ordinal(&names, PARENT), 2);
    }

    /// Another parent's outlined loop does not take this parent's ordinal.
    #[test]
    fn test_first_free_ordinal_ignores_the_loops_of_another_parent() {
        let names = taken(&[OTHER_PARENT_NAME]);

        assert_eq!(LoopMove::first_free_ordinal(&names, PARENT), 0);
    }
}
