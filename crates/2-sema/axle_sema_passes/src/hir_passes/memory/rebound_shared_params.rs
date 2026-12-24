//! A `Shared<T>` parameter the body stores into is given a binding of its own.
//!
//! A parameter is a borrow of the caller's count: the callee takes no share at
//! entry and releases none at exit. A store `s = share new T(..)` puts a count
//! the callee does own into that slot, and nothing released it. Every rule that
//! settles a strong count across a store is keyed by a local —
//! `refcount_balance`'s alias increment, `drop_insertion`'s release of the
//! displaced count and its scope-exit decrement — and a parameter is none.
//!
//! So the parameter gets the binding an author writes to reach those rules,
//! `var s = s;` at the top of the body, and every naming of it moves onto
//! the binding. The binding aliases the caller's reference, so it takes a share
//! of its own. From its first statement on it holds a count it owns, whichever
//! path stores: a store releases the count it displaces, the exit releases the
//! last one, and the caller's object is raised once and released once.
//!
//! What it costs is one increment and one decrement of the caller's object per
//! call, paid only by a body that stores into a `Shared<T>` parameter.
//!
//! Which bodies are left alone, each keeping a stored count unreleased rather
//! than risking a release nobody raised: a body that is not rewritable
//! ([`HirFunction::is_rewritable_body`]: native, machine, carried, unreached) and
//! the receiver, which is never a counted handle.
//!
//! Entry: after `ownership`, which judged the body as written. Before
//! `param_rc_convention`, which reads the copy into a local as a capture and so
//! keeps the parameter `Consumes`: no count operation may name a `Borrows`
//! parameter. Before `local_nullability`, which stamps the binding from its
//! initialiser. Exit: no strong-refcounted parameter of a rewritable body is
//! stored into, and each one that was is named only by its binding's
//! initialiser.

use std::collections::HashMap;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::build::ParamRename;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_facts::ownership::rc;

use crate::hir_passes::LocalMinter;

/// Bind every `Shared<T>` parameter a rewritable body stores into.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program
        .functions
        .iter_mut()
        .filter(|f| f.is_rewritable_body())
    {
        EntryBindings::bind(f, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

/// One parameter and the local that names it from the top of the body on.
struct EntryBinding {
    param: ParamId,
    local: LocalId,
    name: String,
    ty: HirType,
    span: Span,
}

/// The entry bindings of one function.
struct EntryBindings {
    bindings: Vec<EntryBinding>,
}

impl EntryBindings {
    /// Give each strong-refcounted parameter `f`'s body stores into its binding,
    /// declared first in the body.
    fn bind(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
        let mut minter = LocalMinter::for_function(f);
        let entry = Self::mint(f, &mut minter);
        if entry.bindings.is_empty() {
            return;
        }
        let onto: HashMap<ParamId, LocalId> = entry
            .bindings
            .iter()
            .map(|binding| (binding.param, binding.local))
            .collect();
        ParamRename {
            onto: &onto,
            receiver: None,
        }
        .apply(&mut f.body);
        f.body.stmts.splice(0..0, entry.declarations(ids));
        minter.commit_to(f);
    }

    /// A local for every parameter of a type `refcount_balance` raises that the
    /// body writes, named as the parameter is, since every reading of the
    /// parameter now reads it.
    fn mint(f: &HirFunction, minter: &mut LocalMinter) -> Self {
        let written = f.body.binding_writes().params;
        let receiver = f.receiver_param();
        let bindings = f
            .params
            .iter()
            .filter(|p| rc::is_inc_balanced_shared(&p.ty))
            .filter(|p| written.contains(&p.id) && receiver != Some(p.id))
            .map(|p| EntryBinding {
                param: p.id,
                local: minter.fresh(|_| p.name.clone(), p.ty.clone(), p.span),
                name: p.name.clone(),
                ty: p.ty.clone(),
                span: p.span,
            })
            .collect();
        Self { bindings }
    }

    /// `var s = s;` for each binding, in parameter order.
    fn declarations(&self, ids: &mut NodeIdAllocator) -> Vec<HirStmt> {
        self.bindings
            .iter()
            .map(|binding| {
                let init = HirExpr::new(
                    ids.fresh(),
                    binding.span,
                    binding.ty.clone(),
                    HirExprKind::Param(binding.param),
                );
                let declaration = HirVariableDecl {
                    local: binding.local,
                    name: binding.name.clone(),
                    ty: binding.ty.clone(),
                    init: Some(init),
                    mutability: Mutability::Mutable,
                };
                HirStmt::new(HirStmtKind::VariableDecl(declaration), binding.span)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
