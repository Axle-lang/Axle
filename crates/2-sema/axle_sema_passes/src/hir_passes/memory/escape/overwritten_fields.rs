//! The class fields some body stores into after their object was built.
//!
//! A container's owned child lives in the arena only while nothing replaces it:
//! a replacement is released by the field-store reclaim with `libc::free`, which
//! an arena block cannot take. The per-body gate counts the stores it sees through
//! the container's own binding, and that cannot see an alias (`let q = p;
//! q.a = …`), a parameter the container was handed to, or a method of the class.
//! This is the program-wide half: a field written anywhere but at its object's
//! construction is *overwritten*, and no container of that class keeps a child in
//! the arena.
//!
//! A write is a construction when it is the first plain store to that field of a
//! constructor's `self`, or of a container `ctor_inline` spliced into the body.
//! Anything else — a second store, a compound update, an address taken, a store
//! through any other receiver — marks the `(class, field)` pair.
//!
//! Over-marking costs a tier and under-marking is a free of an arena block, so a
//! store this walk cannot attribute to a construction marks.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::verdict::{CtorDisposition, FieldSlot, HirFunctionKind};

use axle_hir::expr::{FieldWrite, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

/// The `(declaring class, field index)` pairs written outside construction.
pub(super) struct OverwrittenFields {
    pairs: HashSet<FieldSlot>,
}

impl OverwrittenFields {
    /// Walk every body of `program`, lambdas included.
    pub(super) fn of_program(program: &HirProgram) -> Self {
        let mut pairs = HashSet::new();
        for function in &program.functions {
            let is_constructor = matches!(function.kind, HirFunctionKind::Constructor { .. });
            BodyWrites::new(is_constructor, &mut pairs).visit_block(&function.body);
        }
        for lambda in &program.lambdas {
            BodyWrites::new(false, &mut pairs).visit_block(&lambda.body);
        }
        OverwrittenFields { pairs }
    }

    /// Whether field `index` of `class` is written outside its object's
    /// construction anywhere in the program.
    pub(super) fn holds(&self, class: TypeId, index: u32) -> bool {
        self.pairs.contains(&FieldSlot {
            origin: class,
            index,
        })
    }
}

/// The object a construction store initialises.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Constructed {
    /// The `self` of the constructor being walked.
    SelfObject,
    /// A container `ctor_inline` spliced into the body being walked.
    Spliced(LocalId),
}

/// One body walk marking the stores that are not a construction.
struct BodyWrites<'a> {
    in_constructor: bool,
    spliced: HashSet<LocalId>,
    initialised: HashSet<(Constructed, u32)>,
    pairs: &'a mut HashSet<FieldSlot>,
}

impl<'a> BodyWrites<'a> {
    fn new(in_constructor: bool, pairs: &'a mut HashSet<FieldSlot>) -> Self {
        BodyWrites {
            in_constructor,
            spliced: HashSet::new(),
            initialised: HashSet::new(),
            pairs,
        }
    }

    /// The object a store through `write.receiver` constructs, when it may be one.
    fn constructed_by(&self, write: &FieldWrite<'_>) -> Option<Constructed> {
        match &write.receiver.kind {
            HirExprKind::SelfExpr if self.in_constructor => Some(Constructed::SelfObject),
            HirExprKind::Local(local) if self.spliced.contains(local) => {
                Some(Constructed::Spliced(*local))
            }
            _ => None,
        }
    }

    /// Whether `write` is the first plain store to its field of an object this
    /// body constructs; records it so a second store is not.
    fn is_construction(&mut self, write: &FieldWrite<'_>) -> bool {
        let Some(object) = self.constructed_by(write) else {
            return false;
        };
        write.stored.is_some() && self.initialised.insert((object, write.index))
    }
}

impl HirVisit for BodyWrites<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let spliced = decl.init.as_ref().and_then(HirExpr::alloc_ctor_disposition)
                == Some(CtorDisposition::InlinedAtSite);
            if spliced {
                self.spliced.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(write) = expr.field_write() {
            if !self.is_construction(&write) {
                self.pairs.insert(write.slot());
            }
        }
        walk_hir_expr(self, expr);
    }
}
