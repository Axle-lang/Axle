//! The whole-program walk that decides which fields stay aliased out.
//!
//! It records every field a body stores into, and disqualifies a field whose
//! value escapes to a binding, an aggregate, a retained argument or a store
//! that moves in a value nothing proves unique. A bare `return self.f` is not an
//! escape on its own: it makes the function an accessor, and the field is
//! disqualified only where a call to it is kept ([`AccessorViews`]).
//!
//! A `let` that holds an accessor's view, or a whole enum or scalar buffer read
//! out of a field of a named holder, is the one binding that does not disqualify
//! at once: the walk
//! tracks how the local is read, and the stores and releases the function can
//! reach ([`FieldWriters`]), and the solve decides.
//!
//! Entry: one body at a time, in program order. Exit: the shared sets the solve
//! in `field_plan` reads once the last body is walked.

use std::collections::HashSet;
use std::ptr;

use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{ExprWrite, HirExpr, HirExprKind, HirLValue, HirMatch, HirStructInit};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::reclaim::{
    ctor_alloc_args, is_fresh_owned_alloc_with, is_safe_move_in, FreshTemps, LiteralTakeover,
};

use crate::hir_passes::memory::caller_reach::FieldWriters;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::LiteralSources;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::accessor_views::AccessorViews;
use super::own_param_moves::OwnParamMoves;
use super::whole_values::WholeValues;

/// The clean move-in temps of a body, read as the temps whose value an enum
/// constructor may take over.
struct CleanTemps<'a> {
    locals: &'a HashSet<LocalId>,
}

impl FreshTemps for CleanTemps<'_> {
    fn is_sole_use_fresh(&self, local: LocalId) -> bool {
        self.locals.contains(&local)
    }
}

/// The whole-program disqualifier: records every field that is stored into,
/// and disqualifies a field whose value is aliased-out or whose store moves
/// in a non-unique value.
pub(super) struct FieldDisqualifier<'a> {
    /// Which struct values the body names a second time, each of which carries
    /// its fields' handles along.
    pub(super) values: WholeValues<'a>,
    /// What a call hands the caller, and the callee conventions behind it.
    pub(super) callees: CalleeReturns<'a>,
    pub(super) clean: &'a HashSet<LocalId>,
    /// What decides which fields a struct literal of this body takes over.
    pub(super) literals: LiteralSources<'a>,
    /// The `own` parameters this body moves in without a second holder.
    pub(super) own_params: &'a OwnParamMoves,
    /// The function being walked: the accessor a bare field return makes it.
    pub(super) function: FunctionId,
    /// Its body, whose tail is the function's result.
    pub(super) body: &'a HirBlock,
    /// The enum types of the program: a whole read of a field of one, like one
    /// of a buffer of scalars, is a view the solve may keep, where any other
    /// type's is an alias that disqualifies.
    pub(super) enum_types: &'a HashSet<TypeId>,
    /// The locals of this function a destructor synthesiser minted as the copy
    /// of an enum field's value ([`LocalRole::FieldReleaseCopy`]).
    pub(super) release_copies: HashSet<LocalId>,
    pub(super) disqualified: &'a mut HashSet<FieldSlot>,
    pub(super) stored: &'a mut HashSet<FieldSlot>,
    pub(super) views: &'a mut AccessorViews,
    /// What each function can store into, read by the same solve.
    pub(super) writers: &'a mut FieldWriters,
    /// The reads of a view-holding local that leave the view in place: the
    /// array an index, a length or a loop reads. Any other read of such a local
    /// lets the view leave the function.
    pub(super) read_in_place: HashSet<*const HirExpr>,
}

impl FieldDisqualifier<'_> {
    /// `true` when storing `value` into the field moves in a value nothing
    /// else owns: what `is_safe_move_in` accepts, an `own` parameter, plus a
    /// call whose callee hands its result over — the shape a helper that
    /// *builds* a field's value takes.
    ///
    /// The producer is read through the casts that only retype it: a nullable
    /// slot's store widens the value (`make(1) as T | null`), and the widening
    /// does not change who owns it.
    fn moves_in_unique_owner(&self, value: &HirExpr) -> bool {
        let producer = value.peel_casts();
        if is_safe_move_in(producer, self.clean) {
            return true;
        }
        if matches!(producer.kind, HirExprKind::EnumCtor { .. }) {
            let temps = CleanTemps { locals: self.clean };
            return is_fresh_owned_alloc_with(producer, &temps);
        }
        if let HirExprKind::Param(id) = &producer.kind {
            return self.own_params.contains(*id);
        }
        self.callees.hands_over_value(producer)
    }

    /// The field whose value escapes to `expr` — an alias the release must
    /// not free out from under. A struct that carries the field escapes it too;
    /// that is asked of every expression, wherever it sits ([`WholeValues`]).
    ///
    /// A call whose result is bound here keeps whatever view it returned.
    ///
    /// Every value `expr` can be is judged, so a field reached through a
    /// branch (`c ? h.data : x`, `a ?? h.f`, a `match` arm) escapes as surely
    /// as a bare read; so does one a call hands back (`same(h.data)`).
    fn disqualify_escaping(&mut self, expr: &HirExpr) {
        self.disqualified.extend(self.callees.fields_named_by(expr));
        self.views.bind_result(&self.callees, expr);
    }

    /// A struct literal writes each of its fields as a store does, and a field
    /// it only carries holds a value whose own owner keeps releasing it: the
    /// slot is not that value's sole reference, so a later store into it must
    /// not release what it displaces (`two.b = new Node()` would free the
    /// carried `named` under its live name).
    ///
    /// Asked with the temps the release side asks the same literal with
    /// (`bindings::value_positions`), so a field that side hands to the
    /// literal is exactly a field this one keeps eligible. The literal is not
    /// recorded as a store: that would make a field only literals write a
    /// candidate, which is eligibility this walk has no proof for.
    fn disqualify_carried_fields(&mut self, literal: &HirStructInit) {
        let takeover = LiteralTakeover::of(literal, &self.literals);
        let carried = takeover.carried.into_iter().map(|index| FieldSlot {
            origin: literal.ty,
            index,
        });
        self.disqualified.extend(carried);
    }

    /// `operand` is read as an array in place — indexed, measured or iterated —
    /// so a view it names stays in this function.
    fn mark_read_in_place(&mut self, operand: &HirExpr) {
        self.read_in_place.insert(ptr::from_ref(operand));
    }

    /// The reads of a view-holding local in `expr`: the three shapes that keep
    /// the view in place are marked before their operand is visited, and every
    /// other read of such a local lets the view leave the function.
    fn note_local_reads(&mut self, expr: &HirExpr) {
        if let HirExprKind::Index(index) = &expr.kind {
            self.mark_read_in_place(&index.receiver);
        }
        if let HirExprKind::ArrayLen(length) = &expr.kind {
            self.mark_read_in_place(&length.receiver);
        }
        if let Some(ExprWrite::Place(HirLValue::Index { receiver, .. })) = expr.kind.write() {
            self.mark_read_in_place(receiver);
        }
        if let HirExprKind::Match(matched) = &expr.kind {
            self.project_scrutinee_into_binders(matched);
        }
        if let HirExprKind::Field(field) = &expr.kind {
            if expr.ty.is_primitive_or_void() {
                self.mark_read_in_place(&field.receiver);
            }
        }
        if let HirExprKind::Call(call) = &expr.kind {
            for (i, arg) in call.args.iter().enumerate() {
                if self.callees.facts.lends_arg(&call.target, i, &expr.ty) {
                    self.mark_read_in_place(arg);
                }
            }
        }
        if let HirExprKind::Local(local) = &expr.kind {
            if !self.read_in_place.remove(&ptr::from_ref(expr)) {
                self.views.local_escapes(self.function, *local);
            }
        }
    }

    /// A `match` over a view-holding local reads its tag in place and hands the
    /// view to each binder, which is judged by how it is read in turn.
    fn project_scrutinee_into_binders(&mut self, matched: &HirMatch) {
        let Some(scrutinee) = matched.scrutinised_local() else {
            return;
        };
        self.mark_read_in_place(&matched.scrutinee);
        let binders: Vec<LocalId> = matched
            .arms
            .iter()
            .flat_map(|arm| arm.pattern.bound_locals())
            .collect();
        self.views
            .project_into_binders(self.function, scrutinee, &binders);
    }

    /// The whole-field reads `init` can be that are bound to a local, and so
    /// held as views: an enum value, whose payload the field still owns, or a
    /// buffer of scalars, which it does too (`let data = self.data;`, read by
    /// index in a hot loop).
    ///
    /// The holder must be a name the function does not own the release of
    /// (`h.slot`, not `make().slot`, whose temporary is released at the end of
    /// the statement under the view).
    fn field_views(&self, init: &HirExpr) -> Vec<FieldSlot> {
        self.callees
            .values_named_by(init)
            .into_iter()
            .filter(|leaf| self.is_viewable(&leaf.ty))
            .filter(|leaf| {
                let HirExprKind::Field(field) = &leaf.kind else {
                    return false;
                };
                matches!(
                    field.receiver.peel_casts().kind,
                    HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::SelfExpr
                )
            })
            .filter_map(HirExpr::whole_field_key)
            .collect()
    }

    /// Whether a whole field of type `ty` read into a local may be held as a
    /// view: what the field owns stays the field's, and the local only reads it.
    ///
    /// A buffer whose slots hold pointers is not one. Its slots are released by
    /// the holder's destructor on the strength of the field's shared-slot
    /// proof, which sees stores into the field and not stores through a local
    /// alias of its buffer (`let d = self.items; d[0] = other.obj;`): a view
    /// there would let the destructor release an object another holder keeps.
    fn is_viewable(&self, ty: &HirType) -> bool {
        ty.is_scalar_buffer() || matches!(ty, HirType::User(id) if self.enum_types.contains(id))
    }

    /// `expr` leaves the function as its result. A field it may name makes this
    /// function an accessor of it, whether the field is returned bare or through
    /// a call that hands it back; a view another accessor gave is kept.
    fn escape_through_return(&mut self, expr: &HirExpr) {
        for key in self.callees.fields_named_by(expr) {
            self.views.record_return(self.function, key);
        }
        self.views.bind_result(&self.callees, expr);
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
            match ptr::eq(block, self.body) {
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
        self.writers.note_stmt(self.function, stmt);
        // The loop reads its iterable across iterations, so a view it walks
        // outlives the expression, though not the function.
        if let HirStmtKind::ForOf(each) = &stmt.kind {
            self.views
                .iterate_result(&self.callees, self.function, &each.iterable);
            self.mark_read_in_place(&each.iterable);
        }
        // `let b = x.f` — b aliases the field's buffer. A call's view it holds
        // is judged by how the local is read and what the function can store.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = decl.init.as_ref() {
                if !self.is_release_copy(decl.local, init) {
                    let viewed = self.field_views(init);
                    self.disqualified.extend(
                        self.callees
                            .fields_named_by(init)
                            .into_iter()
                            .filter(|key| !viewed.contains(key)),
                    );
                    self.views
                        .hold_in_local(&self.callees, self.function, decl.local, init);
                    for key in viewed {
                        self.views
                            .hold_field_in_local(self.function, decl.local, key);
                    }
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.values.file(expr);
        self.values.enter(expr);
        self.writers
            .note_expr(self.function, expr, self.callees.facts);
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
                if !self.moves_in_unique_owner(&a.value) {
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
            for (i, arg) in call.args.iter().enumerate() {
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
        if let HirExprKind::StructInit(init) = &expr.kind {
            for fld in &init.fields {
                self.disqualify_escaping(&fld.value);
            }
            self.disqualify_carried_fields(init);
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
        // A field value moved into a constructor (`h.f = new C(h.f)`) is
        // retained by the new object — an aliasing position that disqualifies
        // the field, exactly like an aggregate operand.
        if let Some(args) = ctor_alloc_args(expr) {
            for a in args {
                self.disqualify_escaping(a);
            }
        }
        walk_hir_expr(self, expr);
    }
}
