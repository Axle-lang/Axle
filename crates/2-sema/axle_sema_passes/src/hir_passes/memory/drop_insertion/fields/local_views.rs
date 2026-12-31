//! The views a local holds of a field ([`super::disqualifier`]): which reads of a
//! field make one, and which reads of the local keep it in the function.
//!
//! ```text
//!  let p = h.part;          p names the object `h.part` owns
//!        │
//!        ├── p.value, p == null, valueOf(p)     looked at in place: the view stays
//!        ├── p.cells[0], p.cells.length         and so is what it is read out of
//!        ├── let c = p.cells, let q = p         `c` holds the view too, judged in turn
//!        ├── match (p.slot) { Full(c) => … }    and so does what a pattern binds
//!        └── return p, q = p, k.kept = p        the view leaves: the field is left alone
//! ```
//!
//! Entry: an initialiser, or one expression the walk is visiting. Exit: the views and
//! the reads recorded on the walk. A read no row names lets the view leave, which
//! costs a leak and never a release under a live name.

use std::ptr;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{ExprWrite, HirCallExpr, HirExpr, HirExprKind, HirLValue, HirMatch};
use axle_hir::pattern::HirPattern;

use super::disqualifier::FieldDisqualifier;

impl FieldDisqualifier<'_> {
    /// The whole-field reads `init` can be that `local` holds as views: what the field
    /// owns stays the field's.
    ///
    /// The holder must be a name the function does not own the release of
    /// (`h.slot`, not `make().slot`, whose temporary is released at the end of
    /// the statement under the view).
    pub(super) fn field_views(&self, local: LocalId, init: &HirExpr) -> Vec<FieldSlot> {
        let is_walked = self.walked_arrays.contains(&local);
        self.callees
            .values_named_by(init)
            .into_iter()
            .filter(|leaf| is_walked || self.is_viewable(&leaf.ty))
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

    /// Whether a whole field of type `ty` read into a local may be held as a view: an
    /// object, an enum, or a buffer of scalars.
    ///
    /// A buffer whose slots hold pointers is not one. Its slots are released by
    /// the holder's destructor on the strength of the field's shared-slot
    /// proof, which sees stores into the field and not stores through a local
    /// alias of its buffer (`let d = self.items; d[0] = other.obj;`): a view
    /// there would let the destructor release an object another holder keeps. The array
    /// a `for` loop walks is the exception: no source can store through its name
    /// ([`Self::field_views`]).
    pub(super) fn is_viewable(&self, ty: &HirType) -> bool {
        ty.is_scalar_buffer()
            || ty.peel_nullable().is_class_reference()
            || matches!(ty, HirType::User(id) if self.enum_types.contains(id))
    }

    /// The reads of a view-holding local in `expr`: the operands read in place are
    /// marked before they are visited, and any other read of such a local lets the
    /// view leave the function.
    pub(super) fn note_local_reads(&mut self, expr: &HirExpr) {
        for operand in self.operands_read_in_place(expr) {
            self.mark_read_in_place(operand);
        }
        if let HirExprKind::Match(matched) = &expr.kind {
            self.give_views_to_binders(matched);
        }
        if let HirExprKind::Local(local) = &expr.kind {
            if !self.read_in_place.remove(&ptr::from_ref(expr)) {
                self.views.local_escapes(self.walked.id, *local);
            }
        }
    }

    /// `local` is read out of names that hold views themselves (`let c = p.cells`): it
    /// holds the same ones, and is judged by how it is read in turn.
    pub(super) fn share_views_of_names(&mut self, local: LocalId, init: &HirExpr) {
        for leaf in init.value_leaves_through_casts() {
            if !self.is_viewable(&leaf.ty) {
                continue;
            }
            let root = self.mark_read_in_place(leaf);
            if let HirExprKind::Local(name) = root.kind {
                self.views
                    .project_into_binders(self.walked.id, name, &[local]);
            }
        }
    }

    /// `operand` is read where it stands, and so is every value it is read out of: a
    /// view any of them names stays in this function.
    ///
    /// What a slot of pointers holds may be named afterwards (`let k = p.kids[0]`), and
    /// lies inside whatever the buffer is read out of: such a buffer is marked alone.
    ///
    /// Answers the outermost value marked.
    pub(super) fn mark_read_in_place<'e>(&mut self, operand: &'e HirExpr) -> &'e HirExpr {
        let mut at = operand.peel_casts();
        self.read_in_place.insert(ptr::from_ref(at));
        let read = at.ty.peel_nullable();
        if read.is_array() && !read.is_scalar_buffer() {
            return at;
        }
        while let HirExprKind::Field(read) | HirExprKind::SafeField(read) = &at.kind {
            at = read.receiver.peel_casts();
            self.read_in_place.insert(ptr::from_ref(at));
        }
        at
    }

    /// The operands `expr` looks at and drops.
    #[allow(clippy::wildcard_enum_match_arm)] // a kind with no row lets the view leave
    fn operands_read_in_place<'e>(&self, expr: &'e HirExpr) -> Vec<&'e HirExpr> {
        match &expr.kind {
            HirExprKind::Index(read) => vec![&read.receiver],
            HirExprKind::ArrayLen(read) => vec![&read.receiver],
            HirExprKind::CmpBinary(compared) => vec![&compared.lhs, &compared.rhs],
            HirExprKind::Field(read) | HirExprKind::SafeField(read)
                if expr.ty.peel_nullable().is_primitive_or_void() =>
            {
                vec![&read.receiver]
            }
            HirExprKind::Match(matched) if self.is_looked_into(matched) => {
                vec![&matched.scrutinee]
            }
            HirExprKind::Call(call) => self.arguments_only_lent(call, &expr.ty),
            written => match written.write() {
                Some(ExprWrite::Place(HirLValue::Index { receiver, .. })) => vec![receiver],
                _ => Vec::new(),
            },
        }
    }

    /// The arguments `call`, whose result is typed `result`, neither keeps nor hands
    /// back.
    fn arguments_only_lent<'e>(&self, call: &'e HirCallExpr, result: &HirType) -> Vec<&'e HirExpr> {
        let facts = self.callees.facts;
        call.args
            .iter()
            .enumerate()
            .filter(|(position, _)| facts.lends_arg(&call.target, *position, result))
            .map(|(_, arg)| arg)
            .collect()
    }

    /// Whether the scrutinee of `matched` is read where it stands: whatever its patterns
    /// bind in it holds the views it was read through ([`Self::give_views_to_binders`]).
    fn is_looked_into(&self, matched: &HirMatch) -> bool {
        matched.scrutinised_local().is_some() || self.is_viewable(&matched.scrutinee.ty)
    }

    /// Each name a pattern of `matched` binds inside the scrutinee holds a view of what the
    /// scrutinee is, and is judged by how it is read in turn.
    fn give_views_to_binders(&mut self, matched: &HirMatch) {
        let patterns = matched.arms.iter().map(|arm| &arm.pattern);
        for binder in patterns.flat_map(HirPattern::bound_locals) {
            if self.walked.binds_inside_what_it_matches(binder) {
                self.bind_inside(binder, &matched.scrutinee);
            }
        }
    }
}
