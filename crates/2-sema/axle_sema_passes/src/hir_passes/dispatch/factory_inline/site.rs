//! The splice at one call site: `let x = f(args);` becomes the statements the
//! factory's body stands for, in the block that held the `let`.
//!
//! Entry: a block of a function the pass is not itself rewriting. Exit: each
//! eligible `let` rewritten in place, with the statements the shape owes ahead
//! of it or after it inserted beside it.
//!
//! A site is refused, and the refusal filed against the call's node, when the
//! call side fails [`Factory::passing`]: an argument that is neither copied nor
//! bound once into a fresh name.

use std::collections::HashMap;
use std::mem;

use axle_common::Mutability;
use axle_hir_core::ids::{FunctionId, LocalId, MethodId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::FpMode;

use axle_hir::build::{splice_expr, splice_stmts, LocalRename, PositionalArgs};
use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

use axle_sema_decisions::{record, Decision, Outcome, Subject};

use super::super::float_mode::OpenedSite;
use super::shape::{ArgumentPassing, BuiltObject, Factory, FactoryShape, ReturnedAllocation};
use crate::hir_passes::LocalMinter;

/// Rewrites `let x = f(args);` in place wherever `f` is a factory.
pub(super) struct Splicer<'a> {
    pub factories: &'a HashMap<FunctionId, Factory>,
    /// The `(class, slot)` pairs that name a factory, so a method call resolves
    /// while the program's own table is held mutably.
    pub slots: &'a HashMap<(TypeId, MethodId), FunctionId>,
    /// The float mode of the function being walked.
    pub caller_mode: FpMode,
    pub ids: &'a mut NodeIdAllocator,
    /// Mints the caller's locals for the callee's bindings.
    pub minter: &'a mut LocalMinter,
}

/// The statements a spliced site leaves beside its `let`.
struct Insertion {
    before: Vec<HirStmt>,
    after: Vec<HirStmt>,
}

/// The call's arguments, and where `self` reads from among them.
struct CallFrame<'c> {
    args: &'c [HirExpr],
    receiver_at: Option<usize>,
}

impl<'c> CallFrame<'c> {
    fn positional(&self) -> PositionalArgs<'c> {
        let frame = PositionalArgs::new(self.args);
        match self.receiver_at {
            Some(at) => frame.with_receiver_at(at),
            None => frame,
        }
    }
}

impl HirVisitMut for Splicer<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        let old = mem::take(&mut block.stmts);
        let mut rebuilt = Vec::with_capacity(old.len());
        for mut stmt in old {
            match self.try_splice(&mut stmt) {
                Some(insertion) => {
                    rebuilt.extend(insertion.before);
                    rebuilt.push(stmt);
                    rebuilt.extend(insertion.after);
                }
                None => rebuilt.push(stmt),
            }
        }
        block.stmts = rebuilt;
        // Nested blocks (loop, branch and handler bodies) hold sites of their
        // own. What was just inserted holds none: a binding's initialiser is a
        // plain value or a call to a body that is not a factory.
        walk_hir_block_mut(self, block);
    }
}

impl Splicer<'_> {
    fn callee_of(&self, target: &HirCallTarget) -> Option<FunctionId> {
        target.named_function(|class, method| self.slots.get(&(class, method)).copied())
    }

    /// If `stmt` is `let x = f(args);` for an eligible factory, rewrite its
    /// initialiser to the allocation `f` returns and hand back what goes around
    /// it. Only a site whose callee **is** a factory files anything: a `let`
    /// bound from any other call is not an opportunity this pass refused, it is
    /// one it never had.
    fn try_splice(&mut self, stmt: &mut HirStmt) -> Option<Insertion> {
        let HirStmtKind::VariableDecl(decl) = &mut stmt.kind else {
            return None;
        };
        let bound = decl.local;
        let init = decl.init.as_mut()?;
        let HirExprKind::Call(call) = &init.kind else {
            return None;
        };
        let factories = self.factories;
        let factory = factories.get(&self.callee_of(&call.target)?)?;
        let passing = factory.passing(init.id, &call.args)?;
        let site = OpenedSite {
            pass: "factory_inline",
            node: init.id,
            caller_mode: self.caller_mode,
        };
        if let Err(refusal) = site.keeps_the_floats_of(factory.float_mode) {
            refusal.file();
            return None;
        }
        let (args, bound_args) = self.pass_arguments(&call.args, &passing);
        let frame = CallFrame {
            args: &args,
            receiver_at: factory.receiver_at,
        };
        let (spliced, mut insertion) = match &factory.shape {
            FactoryShape::Returned(returned) => self.splice_returned(returned, &frame),
            FactoryShape::Built(built) => self.splice_built(built, &frame, bound),
        };
        insertion.before.splice(0..0, bound_args);
        let node = init.id;
        record(move || Decision {
            pass: "factory_inline",
            function: None,
            node: Some(node),
            subject: Subject::Inline,
            outcome: Outcome::Applied(Reason::NonRetainingAndCallerDominated),
            detail: "the allocation is now the caller's, where the escape pass decides its tier"
                .into(),
        });
        // `splice_expr` minted a fresh id for the root; adopt it rather than
        // leaving the call's own id on an allocation node.
        init.id = spliced.id;
        init.kind = spliced.kind;
        Some(insertion)
    }

    /// The arguments the body is spliced over, and the bindings that evaluate
    /// the [`ArgumentPassing::Bound`] ones once, in the call's order, ahead of
    /// the body.
    fn pass_arguments(
        &mut self,
        args: &[HirExpr],
        passing: &[ArgumentPassing],
    ) -> (Vec<HirExpr>, Vec<HirStmt>) {
        let mut spliced_over = Vec::with_capacity(args.len());
        let mut bindings = Vec::new();
        for (arg, how) in args.iter().zip(passing) {
            match how {
                ArgumentPassing::Copied => spliced_over.push(arg.clone()),
                ArgumentPassing::Bound => {
                    let (binding, read) = self.bind_argument(arg);
                    bindings.push(binding);
                    spliced_over.push(read);
                }
            }
        }
        (spliced_over, bindings)
    }

    /// `let arg$N = <arg>;` in a fresh local of the caller, and a read of it.
    fn bind_argument(&mut self, arg: &HirExpr) -> (HirStmt, HirExpr) {
        let local = self
            .minter
            .fresh(|id| format!("arg${id}"), arg.ty.clone(), arg.span);
        let binding = HirVariableDecl {
            local,
            name: format!("arg${local}"),
            ty: arg.ty.clone(),
            init: Some(arg.clone()),
            mutability: Mutability::Immutable,
        };
        let read = HirExpr::new(
            self.ids.fresh(),
            arg.span,
            arg.ty.clone(),
            HirExprKind::Local(local),
        );
        let stmt = HirStmt::new(HirStmtKind::VariableDecl(binding), arg.span);
        (stmt, read)
    }

    fn splice_returned(
        &mut self,
        returned: &ReturnedAllocation,
        frame: &CallFrame<'_>,
    ) -> (HirExpr, Insertion) {
        let renamed: Vec<LocalRename> = returned
            .prefix
            .iter()
            .filter_map(|stmt| Some((stmt.as_variable_decl()?, stmt.span)))
            .map(|(decl, span)| LocalRename {
                from: decl.local,
                to: self
                    .minter
                    .fresh(|id| format!("{}${}", decl.name, id), decl.ty.clone(), span),
            })
            .collect();
        let mut positional = frame.positional().with_renamed_locals(&renamed);
        let mut before = splice_stmts(&returned.prefix, &mut positional, self.ids);
        for (stmt, rename) in before.iter_mut().zip(&renamed) {
            if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
                decl.local = rename.to;
            }
        }
        let alloc = splice_expr(&returned.alloc, &mut positional, self.ids);
        (
            alloc,
            Insertion {
                before,
                after: Vec::new(),
            },
        )
    }

    fn splice_built(
        &mut self,
        built: &BuiltObject,
        frame: &CallFrame<'_>,
        bound: LocalId,
    ) -> (HirExpr, Insertion) {
        let renamed = [LocalRename {
            from: built.out,
            to: bound,
        }];
        let mut positional = frame.positional().with_renamed_locals(&renamed);
        let alloc = splice_expr(&built.init, &mut positional, self.ids);
        let after = splice_stmts(&built.lending, &mut positional, self.ids);
        (
            alloc,
            Insertion {
                before: Vec::new(),
                after,
            },
        )
    }
}
