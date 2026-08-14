//! Recognition layer for the interprocedural `ContainerSize` chain — the bridge
//! between the HIR and the [`crate::hir_analyses::relational::terms::Term::ContainerSize`] key the
//! difference domain reasons over.
//!
//! Two jobs, both keyed on *recognised length accessors* (a method whose body is
//! `return self.<sizeField>`) so nothing container-specific is hard-coded:
//!   * [`SizeCtx::guard_seeds`] — a guard `i < recv.size()` seeds
//!     `i − ContainerSize(recv) ≤ −1`, the local half of the chain.
//!   * [`SizeCtx::call_effects`] — a call's proven size-effect on a container
//!     argument (from [`crate::hir_analyses::relational::size_effect`]) becomes a [`CsEffect`] the solver
//!     applies to that container's `ContainerSize` term (a shift for an append, a
//!     keep-lower for a non-shrinking read/write). A call the effect analysis
//!     cannot classify contributes nothing, and the solver's wholesale
//!     `ContainerSize` forget at every call keeps that fail-closed.

use std::collections::HashSet;

use axle_hir::{CmpOp, FunctionId, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, LogicOp};
use axle_sema_kernel::relational::{DiffKey, MaxBound};

use crate::hir_analyses::relational::cfg_types::{ArgKeys, CsEffect, FieldKeys};
use crate::hir_analyses::relational::decompose::{is_self, operand_affine, operand_term, place_of};
use crate::hir_analyses::relational::grow::MethodTable;
use crate::hir_analyses::relational::interface;
use crate::hir_analyses::relational::size_effect::{length_accessor_fids, SizeEffect, SizeEffects};
use crate::hir_analyses::relational::terms::{KeyMap, Place, Term};
use crate::hir_analyses::relational::ty_facts::{class_of, int_bits};

/// Peel value-preserving integer casts — the shared
/// [`crate::hir_analyses::relational::decompose::peel_widening_int_cast`], so a
/// size read through a cast and an index read through one are recognised by the
/// same rule.
use crate::hir_analyses::relational::decompose::peel_widening_int_cast as peel_value_preserving_int_cast;

/// The per-program recognition context: which functions are length accessors,
/// and the size-effect summaries, borrowed for the pass's lifetime.
pub(super) struct SizeCtx<'a> {
    accessors: HashSet<FunctionId>,
    /// Per container class, the bit width of its `.size()` accessor's return type
    /// — the width the logical `ContainerSize` fits in. A `recv.get(idx as TP)`
    /// narrowing index cast is value-preserving for an index proven `< size` only
    /// when `TP >= this width`, so [`Self::call_record`] peels the cast under that
    /// gate (a `size : i32` accessor makes `idx as i32` lossless: `idx < size <=
    /// i32::MAX`, but `idx as i16` could truncate).
    size_bits: std::collections::HashMap<axle_hir::TypeId, u32>,
    effects: &'a SizeEffects,
    table: &'a MethodTable,
}

/// How a receiver spells its own fields — the one thing that differs between a
/// `self.helper(...)` call and an `other.helper(...)` one.
#[derive(Clone, Copy)]
enum FieldSpelling {
    /// The caller is a method on the same class: its `self.<f>` is `Field(f)`.
    SelfRooted,
    /// The receiver is a bare place: its `<p>.<f>` is `PlaceField(p, f)`.
    Rooted(Place),
}

impl FieldSpelling {
    /// The term naming the field itself.
    fn own(self, f: u32) -> Term {
        match self {
            FieldSpelling::SelfRooted => Term::Field(f),
            FieldSpelling::Rooted(p) => Term::PlaceField(p, f),
        }
    }

    /// The term naming that field's element count.
    fn len(self, f: u32) -> Term {
        match self {
            FieldSpelling::SelfRooted => Term::FieldLen(f),
            FieldSpelling::Rooted(p) => Term::PlaceFieldLen(p, f),
        }
    }
}

impl<'a> SizeCtx<'a> {
    pub(super) fn build(
        program: &axle_hir::HirProgram,
        effects: &'a SizeEffects,
        table: &'a MethodTable,
    ) -> Self {
        let accessors = length_accessor_fids(program);
        // The `.size()` accessor's return width per class — the `ContainerSize`
        // width the narrowing-cast gate reads.
        let mut size_bits = std::collections::HashMap::new();
        for f in program.iter_user_functions() {
            if let Some(class) = f.kind.class() {
                if accessors.contains(&f.id) {
                    if let Some(bits) = int_bits(&f.return_type) {
                        size_bits.entry(class).or_insert(bits);
                    }
                }
            }
        }
        SizeCtx {
            accessors,
            size_bits,
            effects,
            table,
        }
    }

    /// The largest value the container `e` names can report as its logical size,
    /// read off the **return width** of its recognised `.size()` accessor: a size
    /// returned as `i32` cannot exceed `i32::MAX`, because that is the value the
    /// accessor hands back. `None` for a non-container expression or a class with
    /// no recognised accessor — no ceiling then, which only costs a proof.
    ///
    /// This is what makes an index bound by a container also bound by a
    /// *constant*, and a constant bound is the only thing that can discharge the
    /// no-overflow side of the product transfer
    /// ([`crate::hir_analyses::relational::consume::close_products`]).
    pub(super) fn size_ceiling(&self, e: &HirExpr) -> Option<i128> {
        let bits = self.size_bits.get(&class_of(&e.ty)?)?;
        // The accessor returns a *signed* `bits`-wide integer, so its greatest
        // value is `2^(bits-1) − 1`.
        Some((1i128 << (bits - 1)) - 1)
    }

    /// The container place `e` reads the size of, when `e` is `recv.size()` — a
    /// call to a recognised length accessor on a bare-place receiver, seen
    /// through any **value-preserving** integer cast (`recv.size() as i64`). A
    /// size is non-negative and a widening / same-width cast preserves its value
    /// and ordering, so `i < (recv.size() as i64)` bounds `i` exactly as
    /// `i < recv.size()` does — a guard the un-peeled matcher was blind to,
    /// dropping the edge (`dijkstra_heap`'s `size < (h.size() as i64)`). A
    /// *narrowing* cast could truncate the size, so it is left in place and the
    /// call simply goes unrecognised (sound — an edge drops, never a false one).
    fn size_call_place(&self, e: &HirExpr) -> Option<Place> {
        let e = peel_value_preserving_int_cast(e);
        let HirExprKind::Call(c) = &e.kind else {
            return None;
        };
        let fid = call_fid(c, self.table)?;
        if !self.accessors.contains(&fid) {
            return None;
        }
        place_of(c.args.first()?)
    }

    /// The `ContainerSize` difference edges a guard `cond` (holding with truth
    /// value `truth`) proves — recursing `&&`/`||`/`!`, and matching a comparison
    /// `idx < recv.size()` (or its mirror / non-strict form) into
    /// `idx − ContainerSize(recv) ≤ c`.
    pub(super) fn guard_seeds(
        &self,
        cond: &HirExpr,
        truth: bool,
        keys: &mut KeyMap,
        out: &mut Vec<(DiffKey, MaxBound)>,
    ) {
        match &cond.kind {
            HirExprKind::LogicBinary(b) => match (b.op, truth) {
                (LogicOp::And, true) => {
                    self.guard_seeds(&b.lhs, true, keys, out);
                    self.guard_seeds(&b.rhs, true, keys, out);
                }
                (LogicOp::Or, false) => {
                    self.guard_seeds(&b.lhs, false, keys, out);
                    self.guard_seeds(&b.rhs, false, keys, out);
                }
                _ => {}
            },
            HirExprKind::Unary(u) if matches!(u.op, axle_hir::UnaryOp::LogicalNot) => {
                self.guard_seeds(&u.operand, !truth, keys, out);
            }
            HirExprKind::CmpBinary(b) => {
                if let Some(edge) = self.cmp_seed(b.op, &b.lhs, &b.rhs, truth, keys) {
                    out.push(edge);
                }
            }
            _ => {}
        }
    }

    /// A single comparison `lhs OP rhs` (truth-adjusted) between an affine index
    /// and a `recv.size()`, as the edge `idx − ContainerSize(recv) ≤ c`. Only the
    /// strict/non-strict *upper*-bound orientations are modelled (they are what
    /// bounds an index); anything else contributes no edge.
    fn cmp_seed(
        &self,
        op: CmpOp,
        lhs: &HirExpr,
        rhs: &HirExpr,
        truth: bool,
        keys: &mut KeyMap,
    ) -> Option<(DiffKey, MaxBound)> {
        // Normalise to `idx OP size`: the size call is on one side, the index
        // (an affine bare binding) on the other.
        let (idx_e, place, mirrored) = match (self.size_call_place(rhs), self.size_call_place(lhs))
        {
            (Some(p), _) => (lhs, p, false),
            (_, Some(p)) => (rhs, p, true),
            _ => return None,
        };
        let (idx_term, off) = operand_affine(idx_e)?;
        // The effective op when the size sits on the left (`size > idx` ≡ `idx <
        // size`): mirror it.
        let eff_op = if mirrored { mirror(op) } else { op };
        // `idx + off <(=) size` ⟹ `idx − size ≤ (−1 − off) / (−off)`.
        let c: i128 = match (eff_op, truth) {
            (CmpOp::Less, true) | (CmpOp::GreaterEq, false) => -1 - off as i128,
            (CmpOp::LessEq, true) | (CmpOp::Greater, false) => -(off as i128),
            _ => return None,
        };
        let idx_key = keys.intern(idx_term)?;
        let cs_key = keys.intern(Term::ContainerSize(place))?;
        Some((DiffKey::new(idx_key, cs_key), MaxBound(c)))
    }

    /// The per-argument [`ArgKeys`] for the interprocedural entry-fact query,
    /// interned into `keys` so the query rides the solved key space. `None` for
    /// an unresolvable target (indirect / native) — never a query site.
    pub(super) fn call_record(
        &self,
        c: &HirCallExpr,
        keys: &mut KeyMap,
    ) -> Option<(axle_hir::FunctionId, Vec<ArgKeys>, Vec<FieldKeys>)> {
        let callee = call_fid(c, self.table)?;
        // The width the receiver's logical size fits in — the gate for peeling a
        // narrowing index cast `idx as TP` (sound iff `TP >= size width`, so an
        // index proven `< size` cannot truncate). `None` for a non-method / a
        // class with no recognised `.size()` accessor: no narrowing peel then.
        let recv_size_bits = callee_class(c).and_then(|cls| self.size_bits.get(&cls).copied());
        let args = c
            .args
            .iter()
            .map(|arg| {
                let idx = self.index_operand_term(arg, recv_size_bits);
                ArgKeys {
                    own: idx.and_then(|(t, _)| keys.intern(t)),
                    own_via_narrowing_peel: idx.is_some_and(|(_, peeled)| peeled),
                    container_size: place_of(arg).and_then(|p| keys.intern(Term::ContainerSize(p))),
                }
            })
            .collect();
        Some((callee, args, self.receiver_field_keys(c, keys)))
    }

    /// The caller-local keys for the receiver's fields — what lets a callee's
    /// `self.<f>` name storage the caller can also name.
    ///
    /// `keys.get`, never `intern`: this reads facts the caller already tracks
    /// rather than minting a key per field of every receiver at every call
    /// site, which would grow the key space by the width of every class in the
    /// program for facts most of them never state.
    fn receiver_field_keys(&self, c: &HirCallExpr, keys: &KeyMap) -> Vec<FieldKeys> {
        let Some(recv) = c.args.first() else {
            return Vec::new();
        };
        // Two spellings of one storage. A caller that is itself a method on the
        // class calls `self.helper(...)`, and its own `self.<f>` interns as the
        // self-rooted `Field` — never as a place-rooted one, because `self` is
        // not a bare place. That is the shape a container's grow helper is
        // always reached through, so reading only the place-rooted spelling
        // would carry facts for every receiver except the one that matters.
        let spelling = if is_self(recv) {
            FieldSpelling::SelfRooted
        } else {
            match place_of(recv) {
                Some(p) => FieldSpelling::Rooted(p),
                None => return Vec::new(),
            }
        };
        (0..interface::RECEIVER_FIELDS)
            .map(|f| FieldKeys {
                own: keys.get(spelling.own(f)),
                len: keys.get(spelling.len(f)),
            })
            .collect()
    }

    /// The index term an argument names, peeling a **narrowing** integer cast
    /// `X as TP` when the receiver's size fits `TP` bits (`gate = Some(w)`, `TP >=
    /// w`). An index proven `0 <= X < size <= 2^(w-1)` then equals `X as TP`
    /// exactly, so `recv.get(X as i32)` is bounded by the same proof `recv.get(X)`
    /// is — the width-gated peel `dijkstra_heap`'s `h.get(parent as i32)` needs.
    /// A bare term (no cast) is returned as-is; a cast failing the gate drops to
    /// `None` (the box is kept — sound).
    ///
    /// The `bool` says whether the term was reached **through** the narrowing
    /// peel. That is not bookkeeping: it is the premise
    /// `hir_analyses::relational::width_stamp` needs. Peeling under this gate is
    /// the claim `X as TP == X` for any `X` the solver goes on to prove in
    /// range, and a caller that later learns the obligation was discharged has,
    /// at that point, everything needed to say the truncation is
    /// value-preserving. Recomputing the gate there instead would be a second
    /// copy of `tp >= size_bits` — two copies of a width rule that must agree.
    fn index_operand_term(&self, arg: &HirExpr, gate: Option<u32>) -> Option<(Term, bool)> {
        if let Some(t) = operand_term(arg) {
            return Some((t, false));
        }
        // A narrowing cast the bare matcher rejected: `X as TP`, `TP < source`.
        let HirExprKind::Cast(cast) = &arg.kind else {
            return None;
        };
        let (Some(tp), Some(src)) = (int_bits(&arg.ty), int_bits(&cast.expr.ty)) else {
            return None;
        };
        // Only a *narrowing* cast reaches here (widening is value-preserving and
        // already peeled by `operand_term` upstream); gate it on the size width.
        if tp >= src || gate.is_none_or(|w| tp < w) {
            return None;
        }
        operand_term(&cast.expr).map(|t| (t, true))
    }

    /// The `ContainerSize` size-effects a call has: for every bare-place argument
    /// whose callee effect on that parameter is a proven non-shrinking / append,
    /// the `(container_size_key, effect)` the solver re-asserts after forgetting
    /// all `ContainerSize` terms. An `Unknown` effect is omitted — the wholesale
    /// forget then leaves that container's size unproven (fail closed).
    pub(super) fn call_effects(&self, c: &HirCallExpr, keys: &mut KeyMap) -> Vec<(u32, CsEffect)> {
        let Some(fid) = call_fid(c, self.table) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, arg) in c.args.iter().enumerate() {
            let Some(place) = place_of(arg) else {
                continue;
            };
            let eff = match self.effects.effect(fid, i) {
                SizeEffect::AtLeast(k) if k > 0 => CsEffect::Shift(k as i128),
                SizeEffect::AtLeast(_) => CsEffect::KeepLo,
                SizeEffect::Unknown => continue,
            };
            if let Some(cs_key) = keys.intern(Term::ContainerSize(place)) {
                out.push((cs_key, eff));
            }
        }
        out
    }
}

/// The direct `FunctionId` a call resolves to — a free function, or a method via
/// the monomorphised method table.
fn call_fid(c: &HirCallExpr, table: &MethodTable) -> Option<FunctionId> {
    match &c.target {
        HirCallTarget::Function(fid) => Some(*fid),
        HirCallTarget::Method { class, method } => table.get(&(*class, *method)).copied(),
        _ => None,
    }
}

/// The container class a method call's receiver has — the class whose `.size()`
/// width gates a narrowing index-cast peel. `None` for a free-function call
/// (no receiver container).
fn callee_class(c: &HirCallExpr) -> Option<axle_hir::TypeId> {
    match &c.target {
        HirCallTarget::Method { class, .. } => Some(*class),
        _ => None,
    }
}

/// The comparison with its operands swapped (`a < b` ≡ `b > a`).
fn mirror(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Less => CmpOp::Greater,
        CmpOp::LessEq => CmpOp::GreaterEq,
        CmpOp::Greater => CmpOp::Less,
        CmpOp::GreaterEq => CmpOp::LessEq,
        CmpOp::Eq => CmpOp::Eq,
        CmpOp::NotEq => CmpOp::NotEq,
    }
}

#[cfg(test)]
mod tests {
    use super::mirror;
    use axle_hir::CmpOp;

    #[test]
    fn test_mirror_swaps_the_ordering_operators() {
        assert_eq!(mirror(CmpOp::Less), CmpOp::Greater);
        assert_eq!(mirror(CmpOp::Greater), CmpOp::Less);
        assert_eq!(mirror(CmpOp::LessEq), CmpOp::GreaterEq);
        assert_eq!(mirror(CmpOp::GreaterEq), CmpOp::LessEq);
        // (in)equality is symmetric — unchanged.
        assert_eq!(mirror(CmpOp::Eq), CmpOp::Eq);
        assert_eq!(mirror(CmpOp::NotEq), CmpOp::NotEq);
        // Involutive: mirroring twice is the identity for every operator.
        for op in [
            CmpOp::Less,
            CmpOp::LessEq,
            CmpOp::Greater,
            CmpOp::GreaterEq,
            CmpOp::Eq,
            CmpOp::NotEq,
        ] {
            assert_eq!(mirror(mirror(op)), op);
        }
    }
}
