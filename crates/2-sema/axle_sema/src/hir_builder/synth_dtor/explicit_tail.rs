//! The tail sema appends to a user-written `drop()`: the release of every owned
//! field the body leaves alone, then the call to the nearest ancestor
//! destructor.
//!
//! Pipeline role: part of [`super::run`], after lowering and before the checks.
//! Entry: each explicit destructor holding the body as the user wrote it. Exit:
//! that body followed by its tail, so the user's code runs first and the fields
//! it never touched are released the way a synthesised destructor releases them.
//!
//! # Which fields the body keeps
//!
//! The body may release a field itself (`drop self.buf;`), name it a second time
//! (`let b = self.buf;`), store over it, or hand it to a callee that keeps it. A
//! field the body names in any such way is left to the body: a release appended
//! after it would free the storage twice, or read a place the ownership check
//! has marked dropped. A field the body only reads *through* (`self.buf[0]`,
//! `self.c.n`, `self.buf.length`, a callee that borrows it) is released by the
//! tail. The doubt runs toward a leak, never a second release.
//!
//! A `return` inside the body leaves before the tail, as it already left before
//! the base call.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue,
    HirProgram, HirStmtKind, HirType, HirTypeDef, NodeIdAllocator, ParamId, TypeId,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::field_cleanup::{field_cleanup_stmts_with_receiver, OwnedField};
use super::plan::{base_dtor_chain_stmt, released_enum_fields_of, DtorFacts};
use super::teardown_set::TeardownSet;
use crate::hir_passes::LocalMinter;

/// What one explicit destructor gains at its end.
pub(super) struct ExplicitTail {
    /// The destructor's index in the program's functions.
    function: usize,
    /// The class the destructor tears down.
    class: TypeId,
    /// The owned fields the body leaves alone, in declaration order.
    fields: Vec<OwnedField>,
    /// The ancestor whose destructor runs last, when the body does not already
    /// end with that call.
    base: Option<TypeId>,
}

impl ExplicitTail {
    /// The tail of every explicit destructor that owes one.
    pub(super) fn of_program(
        program: &HirProgram,
        teardowns: &TeardownSet,
        facts: &DtorFacts<'_>,
        ownership: &OwnershipFacts,
    ) -> Vec<Self> {
        program
            .functions
            .iter()
            .enumerate()
            .filter_map(|(function, f)| {
                let HirFunctionKind::Destructor { class, self_param } = f.kind else {
                    return None;
                };
                let base = teardowns
                    .nearest_base_with_destructor(class)
                    .filter(|base| !ends_with_chain_to(&f.body, *base));
                let fields = released_by_tail(program, teardowns, facts, f, class)
                    .map(|owned| {
                        let kept = FieldsKeptByBody::of(f, self_param, ownership);
                        owned
                            .into_iter()
                            .filter(|field| !kept.contains(&field.index))
                            .collect()
                    })
                    .unwrap_or_default();
                let tail = ExplicitTail {
                    function,
                    class,
                    fields,
                    base,
                };
                (!tail.is_empty()).then_some(tail)
            })
            .collect()
    }

    /// The `(holder, field index)` of every enum field this tail releases by
    /// payload.
    pub(super) fn released_enum_fields(&self) -> impl Iterator<Item = (TypeId, u32)> + '_ {
        released_enum_fields_of(self.class, &self.fields)
    }

    fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.base.is_none()
    }

    /// Append the tail to its destructor's body: the field releases in reverse
    /// declaration order, as a synthesised destructor runs them, then the base
    /// call.
    pub(super) fn append(self, program: &mut HirProgram, ids: &mut NodeIdAllocator) {
        let f = &mut program.functions[self.function];
        let HirFunctionKind::Destructor { class, self_param } = f.kind else {
            return;
        };
        let span = f.span;
        // A trailing statement parked as the block's result would otherwise run
        // after the tail: a field released ahead of the body's last line, which
        // may still read it, and the base destructor ahead of the derived one.
        f.body.settle_result_as_statement(|_| true);
        let mut minter = LocalMinter::for_function(f);
        for field in self.fields.iter().rev() {
            let receiver = HirExpr::new(
                ids.fresh(),
                span,
                HirType::heap_owned_class(class),
                HirExprKind::Param(self_param),
            );
            let release =
                field_cleanup_stmts_with_receiver(ids, &mut minter, receiver, class, span, field);
            f.body.stmts.extend(release);
        }
        if let Some(base) = self.base {
            let chain = base_dtor_chain_stmt(ids, class, self_param, base, span);
            f.body.stmts.push(chain);
        }
        minter.commit_to(f);
    }
}

/// Whether `body` already ends with the call to `base`'s destructor, which makes
/// a second run of the pass leave it alone.
fn ends_with_chain_to(body: &HirBlock, base: TypeId) -> bool {
    body.stmts
        .last()
        .is_some_and(|s| matches!(&s.kind, HirStmtKind::StackDtor { class: c, .. } if *c == base))
}

/// The cleanup of every owned field of `class` a tail could release, or `None`
/// when the destructor has no body this pass may extend: a native or linked one,
/// whose body is compiled elsewhere, a template body, never emitted, or an
/// abstract instance's.
fn released_by_tail(
    program: &HirProgram,
    teardowns: &TeardownSet,
    facts: &DtorFacts<'_>,
    f: &HirFunction,
    class: TypeId,
) -> Option<Vec<OwnedField>> {
    let compiled_here = !f.is_native && f.link_symbol.is_none() && !f.is_template_body;
    if !compiled_here || program.class_is_abstract_instance(class) {
        return None;
    }
    let fields = match program.type_def(class) {
        HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. } => fields,
        HirTypeDef::Struct { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Alias { .. } => return None,
    };
    Some(facts.owned_fields(class, fields, teardowns.own_fields_from(class)))
}

/// The fields of `self` a destructor body releases, aliases, overwrites or
/// hands to a keeping callee — every whole-field read that is not a read
/// *through* the field.
pub(super) struct FieldsKeptByBody<'a> {
    self_param: ParamId,
    ownership: &'a OwnershipFacts,
    kept: HashSet<u32>,
}

impl<'a> FieldsKeptByBody<'a> {
    pub(super) fn of(
        f: &HirFunction,
        self_param: ParamId,
        ownership: &'a OwnershipFacts,
    ) -> HashSet<u32> {
        let mut finder = FieldsKeptByBody {
            self_param,
            ownership,
            kept: HashSet::new(),
        };
        finder.visit_block(&f.body);
        finder.kept
    }

    fn is_self(&self, expr: &HirExpr) -> bool {
        match &expr.peel_casts().kind {
            HirExprKind::Param(id) => *id == self.self_param,
            HirExprKind::SelfExpr => true,
            _ => false,
        }
    }

    /// The flattened index of `expr` when it reads a whole field of `self`.
    fn self_field(&self, expr: &HirExpr) -> Option<u32> {
        match &expr.peel_casts().kind {
            HirExprKind::Field(field) | HirExprKind::SafeField(field)
                if self.is_self(&field.receiver) =>
            {
                Some(field.index)
            }
            _ => None,
        }
    }

    fn reads_through(&self, receiver: &HirExpr) -> bool {
        self.self_field(receiver).is_some()
    }

    /// The arguments of `call`, each visited unless it is a field of `self` the
    /// callee only borrows.
    fn visit_call_args(&mut self, target: &HirCallTarget, args: &[HirExpr]) {
        if let HirCallTarget::Indirect(callee) = target {
            self.visit_expr(callee);
        }
        for (position, arg) in args.iter().enumerate() {
            let borrowed = self.reads_through(arg) && !self.ownership.retains_arg(target, position);
            if !borrowed {
                self.visit_expr(arg);
            }
        }
    }
}

impl HirVisit for FieldsKeptByBody<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Field(field) | HirExprKind::SafeField(field)
                if self.reads_through(&field.receiver) =>
            {
                return;
            }
            HirExprKind::Index(index) if self.reads_through(&index.receiver) => {
                self.visit_expr(&index.idx);
                return;
            }
            HirExprKind::ArrayLen(len) if self.reads_through(&len.receiver) => return,
            HirExprKind::Call(call) => {
                self.visit_call_args(&call.target, &call.args);
                return;
            }
            _ => {}
        }
        if let Some(index) = self.self_field(expr) {
            self.kept.insert(index);
            return;
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Field { receiver, .. } if self.reads_through(receiver) => {}
            HirLValue::Index { receiver, idx, .. } if self.reads_through(receiver) => {
                self.visit_expr(idx);
            }
            HirLValue::Field {
                receiver, index, ..
            } if self.is_self(receiver) => {
                self.kept.insert(*index);
            }
            _ => walk_hir_lvalue(self, lvalue),
        }
    }
}
