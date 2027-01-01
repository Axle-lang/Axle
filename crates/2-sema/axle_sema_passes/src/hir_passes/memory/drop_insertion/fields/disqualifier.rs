//! The whole-program walk that decides which fields stay aliased out.
//!
//! It records every field a body stores into, and disqualifies a field whose
//! value escapes to a binding, an aggregate, a retained argument or a store
//! that moves in a value nothing proves unique. A bare `return self.f` is not an
//! escape on its own, nor is a `return` of what another accessor gave: it makes the
//! function an accessor, and the field is disqualified only where a call to it is kept
//! ([`AccessorViews`]).
//!
//! A `let` that holds a view of a field is the one binding that does not disqualify
//! at once ([`local_views`](super::local_views)): the walk tracks how the local is
//! read, and the solve decides with the stores and releases the function can reach
//! ([`CallerReach`](crate::hir_passes::memory::caller_reach::CallerReach)).
//!
//! Entry: one body at a time, in program order. Exit: the shared sets the solve
//! in `field_plan` reads once the last body is walked.

use std::collections::HashSet;
use std::ptr;
use std::slice;

use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, HirStructInit};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::provenance::{MoveInPremises, Premises};

use crate::hir_passes::memory::caller_reach::{CallSite, SeparateObjects};
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::LiteralSources;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::accessor_views::{AccessorViews, Loan, ViewSource};
use super::whole_values::WholeValues;

/// The whole-program disqualifier: records every field that is stored into,
/// and disqualifies a field whose value is aliased-out or whose store moves
/// in a non-unique value.
pub(super) struct FieldDisqualifier<'a> {
    /// Which struct values the body names a second time, each of which carries
    /// its fields' handles along.
    pub(super) values: WholeValues<'a>,
    /// What a call hands the caller, and the callee conventions behind it.
    pub(super) callees: CalleeReturns<'a>,
    /// What the body knows of a value stored into a field, and of the fields of a
    /// struct literal.
    pub(super) stored_values: MoveInPremises<'a, LiteralSources<'a>>,
    /// Which object a call cannot reach.
    pub(super) separate: &'a SeparateObjects<'a>,
    /// The function being walked: the accessor a bare field return makes it, and the
    /// body whose tail is its result.
    pub(super) walked: &'a HirFunction,
    /// The enum types of the program: a whole read of a field of one, like one
    /// of a buffer of scalars, is a view the solve may keep, where any other
    /// type's is an alias that disqualifies.
    pub(super) enum_types: &'a HashSet<TypeId>,
    /// The locals of this function a destructor synthesiser minted as the copy
    /// of an enum field's value ([`LocalRole::FieldReleaseCopy`]).
    pub(super) release_copies: HashSet<LocalId>,
    /// The locals of this function a `for` loop walks an array under
    /// ([`LocalRole::WalkedArray`]).
    pub(super) walked_arrays: HashSet<LocalId>,
    pub(super) disqualified: &'a mut HashSet<FieldSlot>,
    /// The fields a struct literal filled with a value another name releases.
    pub(super) carried: &'a mut HashSet<FieldSlot>,
    pub(super) stored: &'a mut HashSet<FieldSlot>,
    pub(super) views: &'a mut AccessorViews,
    /// The operands read where they stand, so a view-holding local among them keeps
    /// its view in the function ([`super::local_views`]).
    pub(super) read_in_place: HashSet<*const HirExpr>,
    /// The parts of a struct literal judged where the literal is bound or returned
    /// ([`super::literal_views`]).
    pub(super) judged_parts: HashSet<*const HirExpr>,
}

impl FieldDisqualifier<'_> {
    /// The field whose value escapes to `expr` — an alias the release must
    /// not free out from under. A struct that carries the field escapes it too;
    /// that is asked of every expression, wherever it sits ([`WholeValues`]).
    ///
    /// A call whose result is bound here keeps whatever view it returned.
    ///
    /// Every value `expr` can be is judged, so a field reached through a
    /// branch (`c ? h.data : x`, `a ?? h.f`, a `match` arm) escapes as surely
    /// as a bare read; so does one a call hands back (`same(h.data)`).
    ///
    /// What the value is read out of escapes with it: `k.n = s.head.next` leaves
    /// `k.n` naming storage a store into `s.head` releases.
    fn disqualify_escaping(&mut self, expr: &HirExpr) {
        self.disqualified.extend(self.callees.fields_named_by(expr));
        self.views.bind_result(&self.callees, expr);
        for holder in self.callees.values_enclosing(expr) {
            self.disqualified.extend(holder.whole_field_key());
            self.views.bind_result(&self.callees, holder);
        }
    }

    /// `local` is initialised from `init`. A field read it may hold as a view is judged
    /// by how the local is read; any other makes the local an alias that disqualifies.
    pub(super) fn bind(&mut self, local: LocalId, init: &HirExpr) {
        let viewed = self.field_views(local, init);
        let named = self.callees.fields_named_by(init);
        self.disqualified
            .extend(named.into_iter().filter(|key| !viewed.contains(key)));
        self.views
            .hold_in_local(&self.callees, self.walked.id, local, init);
        self.hold_what_encloses(local, init);
        for key in viewed {
            self.views
                .hold_source_in_local(self.walked.id, local, ViewSource::Field(key));
        }
        self.share_views_of_names(local, init);
        self.bind_literal_parts(local, init);
    }

    /// `binder` names something inside `scrutinee`: it views every field the scrutinee can
    /// be, those it is read out of, and what the names it goes through view already.
    pub(super) fn bind_inside(&mut self, binder: LocalId, scrutinee: &HirExpr) {
        self.views
            .hold_in_local(&self.callees, self.walked.id, binder, scrutinee);
        for key in self.callees.fields_named_by(scrutinee) {
            self.views
                .hold_source_in_local(self.walked.id, binder, ViewSource::Field(key));
        }
        self.hold_what_encloses(binder, scrutinee);
        self.share_views_of_names(binder, scrutinee);
    }

    /// `local` is initialised from `init`: it also views everything `init` is read
    /// out of.
    fn hold_what_encloses(&mut self, local: LocalId, init: &HirExpr) {
        for holder in self.callees.values_enclosing(init) {
            self.views
                .hold_in_local(&self.callees, self.walked.id, local, holder);
            if let Some(key) = holder.whole_field_key() {
                self.views
                    .hold_source_in_local(self.walked.id, local, ViewSource::Inside(key));
            }
        }
    }

    /// Each of `args` is handed to the constructor `ctor`. One it keeps is named by the
    /// object from then on; any other is lent to its body, by the call `site`.
    fn hand_to_constructor(
        &mut self,
        ctor: Option<FunctionId>,
        args: &[HirExpr],
        site: Option<CallSite<'_>>,
    ) {
        for arg in self.callees.facts.constructor_args(ctor, args) {
            match arg.retains() {
                true => self.disqualify_escaping(arg.value),
                false => self.lend_to(ctor.as_ref().map(slice::from_ref), arg.value, site),
            }
        }
    }

    /// `arg` is lent to one of `bodies`, `None` when they are not all known. The field it
    /// was read from or an accessor returned, and those it is read out of, keep what they
    /// hold only where no such body can store into them. `site` is `None` when the call
    /// reaches an object its arguments do not name.
    fn lend_to(
        &mut self,
        bodies: Option<&[FunctionId]>,
        arg: &HirExpr,
        site: Option<CallSite<'_>>,
    ) {
        if arg.ty.is_primitive_or_void() {
            return;
        }
        let mut lent = self.callees.values_named_by(arg);
        lent.extend(self.callees.values_enclosing(arg));
        let Some(bodies) = bodies else {
            for value in lent {
                self.disqualified.extend(value.whole_field_key());
                self.views.bind_result(&self.callees, value);
            }
            return;
        };
        for value in lent {
            let out_of_reach = site.and_then(|site| self.separate.class_out_of_reach(site, value));
            for &callee in bodies {
                let loan = Loan {
                    callee,
                    out_of_reach,
                };
                self.views.lend(&self.callees, loan, value);
            }
        }
    }

    /// A loop reads `iterable` across its iterations, and what `iterable` is read
    /// out of with it. The views outlive the expression, though not the function.
    fn iterate(&mut self, iterable: &HirExpr) {
        self.views
            .iterate_result(&self.callees, self.walked.id, iterable);
        for holder in self.callees.values_enclosing(iterable) {
            self.views
                .iterate_result(&self.callees, self.walked.id, holder);
            if let Some(key) = holder.whole_field_key() {
                self.views.iterate(self.walked.id, ViewSource::Inside(key));
            }
        }
        self.mark_read_in_place(iterable);
    }

    /// A struct literal writes each of its fields as a store does. A field it takes over
    /// is stored a value nothing else owns. One it only carries holds a value whose own
    /// owner keeps releasing it: only that first value is another's, what a later store
    /// puts there is the struct's, so the field is recorded apart from the disqualified
    /// ones.
    ///
    /// Asked with the temps the release side asks the same literal with
    /// (`bindings::value_positions`), so a field that side hands to the
    /// literal is exactly a field this one keeps eligible.
    fn note_literal_fields(&mut self, literal: &HirStructInit) {
        let takeover = self.stored_values.takeover_of(literal);
        let slot = |index| FieldSlot {
            origin: literal.ty,
            index,
        };
        self.stored.extend(takeover.taken().map(slot));
        self.carried.extend(takeover.carried().map(slot));
    }

    /// `expr` leaves the function as its result. Every field it may name makes this
    /// function an accessor of it, whether the field is returned bare, through a call
    /// that hands it back or by another accessor, and so does every field the result is
    /// read out of.
    pub(super) fn escape_through_return(&mut self, expr: &HirExpr) {
        let mut returned = self.callees.values_named_by(expr);
        returned.extend(self.callees.values_enclosing(expr));
        for value in returned {
            self.views
                .record_return(&self.callees, self.walked.id, value);
        }
        self.return_literal_parts(expr);
    }
}

impl FieldDisqualifier<'_> {
    /// `true` for the copy a destructor binds so the tag-keyed release of an enum
    /// field has a local to read.
    ///
    /// That copy is the release of the field, not a second holder of its payload:
    /// nothing reads it but the release that follows. The plan is solved again
    /// once the destructors exist, and counting their own copy as an alias would
    /// refuse every enum field the destructor was synthesised for. The copy is
    /// known by the [`LocalRole`] its synthesiser stamped, so an author's local
    /// can never be mistaken for it.
    fn is_release_copy(&self, local: LocalId, init: &HirExpr) -> bool {
        self.release_copies.contains(&local) && matches!(init.kind, HirExprKind::Field(_))
    }
}

impl HirVisit for FieldDisqualifier<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = block.result.as_ref() {
            match ptr::eq(block, &self.walked.body) {
                true => self.escape_through_return(tail),
                false => self.disqualify_escaping(tail),
            }
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.values.file_bulk_copy(stmt);
        self.values.enter_stmt(stmt);
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.escape_through_return(e);
        }
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            // The body also runs on the object being built, which no argument names.
            self.hand_to_constructor(call.base_ctor, &call.args, None);
        }
        if let HirStmtKind::ForOf(each) = &stmt.kind {
            self.iterate(&each.iterable);
        }
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = decl.init.as_ref() {
                if !self.is_release_copy(decl.local, init) {
                    self.bind(decl.local, init);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.values.file(expr);
        self.values.enter(expr);
        self.note_local_reads(expr);
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Field { origin, index, .. } = &a.target {
                let key = FieldSlot {
                    origin: *origin,
                    index: *index,
                };
                self.stored.insert(key);
                // A store whose value is not a unique fresh owner disqualifies
                // it. A value that reads the field itself does not: the old
                // value is snapshotted before the store and released after
                // it, so the read sees a live buffer. The tier is not a
                // concern: the field's `FreeArray` cleanup reads the buffer
                // header at runtime and dispatches libc / `munmap` per value.
                if !self.stored_values.provenance_of(&a.value).moves_in() {
                    self.disqualified.insert(key);
                }
            }
            // A field value moved into ANY target — a longer-lived place or a
            // plain local — is aliased into that location, so the field can no
            // longer be released without dangling the alias.
            self.disqualify_escaping(&a.value);
        }
        if let HirExprKind::Compound(c) = &expr.kind {
            self.disqualify_escaping(&c.value);
        }
        if let HirExprKind::Call(call) = &expr.kind {
            let bodies = self.callees.bodies_run_by(&call.target);
            let site = CallSite {
                function: self.walked,
                args: &call.args,
            };
            for (i, arg) in call.args.iter().enumerate() {
                self.lend_to(bodies.as_deref(), arg, Some(site));
                if self.callees.retains_arg(&call.target, i) {
                    self.disqualify_escaping(arg);
                }
                // A callee may hand its argument back, so a view passed to a
                // call whose result names storage is carried by that result.
                if !expr.ty.is_primitive_or_void() {
                    self.views.bind_result(&self.callees, arg);
                }
            }
        }
        // The result waits in a handle, which anything may await.
        if let HirExprKind::Spawn(launch) = &expr.kind {
            self.views.bind_result(&self.callees, &launch.call);
        }
        if let HirExprKind::StructInit(init) = &expr.kind {
            for fld in &init.fields {
                if !self.take_judged_part(&fld.value) {
                    self.disqualify_escaping(&fld.value);
                }
            }
            self.note_literal_fields(init);
        }
        if let HirExprKind::ArrayInit(elems) = &expr.kind {
            for el in elems {
                self.disqualify_escaping(el);
            }
        }
        if let HirExprKind::ArrayRepeat { value, .. } = &expr.kind {
            self.disqualify_escaping(value);
        }
        if let HirExprKind::EnumCtor { payload, .. } = &expr.kind {
            for p in payload {
                self.disqualify_escaping(p);
            }
        }
        if let Some(args) = expr.allocation_args() {
            let site = CallSite {
                function: self.walked,
                args,
            };
            self.hand_to_constructor(expr.allocation_ctor_fid(), args, Some(site));
        }
        walk_hir_expr(self, expr);
    }
}
